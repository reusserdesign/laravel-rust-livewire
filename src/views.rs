//! The template functions the package adds to every view: `livewire(..)`, `livewire_styles()`,
//! `livewire_scripts()`, `livewire_script_config()`, and `entangle(..)`.

use laravel::view::minijinja::value::Kwargs;
use laravel::view::minijinja::{Environment, Error, ErrorKind, State, Value};
use serde_json::Map;

use crate::manager::LivewireManager;
use crate::render::{Mount, marker};

fn failed(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidOperation, message.into())
}

fn to_json(value: &Value) -> Result<serde_json::Value, Error> {
    serde_json::to_value(value).map_err(|error| failed(format!("livewire: a parameter can't be serialized: {error}")))
}

pub(crate) fn configure(environment: &mut Environment<'static>, manager: &LivewireManager) {
    let mounting = manager.clone();
    environment.add_function(
        "livewire",
        move |name: &str, params: Option<Value>, kwargs: Kwargs| -> Result<Value, Error> {
            let mut map = Map::new();
            if let Some(params) = params.filter(|params| !params.is_none() && !params.is_undefined()) {
                match to_json(&params)? {
                    serde_json::Value::Object(given) => map.extend(given),
                    _ => {
                        return Err(failed(format!(
                            "livewire: the parameters of `{name}` must be a map, as livewire(\"{name}\", {{\"key\": value}})"
                        )));
                    }
                }
            }
            for key in kwargs.args().map(str::to_owned).collect::<Vec<_>>() {
                let value: Value = kwargs.get(&key)?;
                map.insert(key, to_json(&value)?);
            }
            let key = map.shift_remove("key").map(|key| match key {
                serde_json::Value::String(text) => text,
                other => other.to_string(),
            });
            let mount = Mount {
                name: name.to_owned(),
                params: map,
                key,
            };
            Ok(Value::from_safe_string(marker(&mounting.0.signer, &mount)))
        },
    );

    let styles = manager.clone();
    environment.add_function("livewire_styles", move || Value::from_safe_string(styles.styles()));

    let scripts = manager.clone();
    environment.add_function("livewire_scripts", move || {
        let token = laravel::session::csrf_token().unwrap_or_default();
        Value::from_safe_string(scripts.scripts(&token))
    });

    let config = manager.clone();
    environment.add_function("livewire_script_config", move || {
        let token = laravel::session::csrf_token().unwrap_or_default();
        Value::from_safe_string(config.script_config(&token))
    });

    environment.add_function(
        "entangle",
        |state: &State, property: &str, live: Option<bool>| -> Result<Value, Error> {
            let id = state
                .lookup("__livewire")
                .and_then(|component| component.get_attr("id").ok())
                .filter(|id| !id.is_undefined() && !id.is_none())
                .ok_or_else(|| failed("livewire: `entangle()` works only inside a component's view"))?;
            let property = serde_json::Value::String(property.to_owned()).to_string();
            let property = property.trim_matches('"').replace('\'', "\\'");
            let mut out = format!("window.Livewire.find('{id}').entangle('{property}')");
            if live == Some(true) {
                out.push_str(".live");
            }
            Ok(Value::from(out))
        },
    );

    environment.add_function(
        "livewire_inline",
        |state: &State, source: &str| -> Result<Value, Error> {
            let context: Vec<(String, Value)> = state
                .known_variables()
                .into_iter()
                .filter(|name| name != "__livewire_source")
                .filter_map(|name| state.lookup(&name).map(|value| (name.into_owned(), value)))
                .collect();
            let rendered = state.env().render_str(source, Value::from_iter(context))?;
            Ok(Value::from_safe_string(rendered))
        },
    );
}
