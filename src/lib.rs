//! Full-stack components for [Laravel for Rust](https://github.com/laravel/rust-framework), after
//! [Laravel Livewire](https://github.com/livewire/livewire): Rust structs whose properties are kept
//! in sync with the browser, whose methods the browser calls, and whose views render again on
//! every change, without writing JavaScript.
//!
//! The package speaks Livewire's own wire protocol (signed snapshots, the update endpoint,
//! effects), so the official livewire.js client drives it as it drives a PHP application.
//!
//! A component is a struct whose serde fields are its properties, and an `impl` block marked
//! `#[livewire::component]` whose `pub` methods are its actions:
//!
//! ```ignore
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Default, Serialize, Deserialize, livewire::Properties)]
//! pub struct Counter {
//!     pub count: i64,
//! }
//!
//! #[livewire::component]
//! impl Counter {
//!     pub fn increment(&mut self) {
//!         self.count += 1;
//!     }
//! }
//! ```
//!
//! ```html
//! <!-- resources/views/livewire/counter.html -->
//! <div>
//!     <h1>{{ count }}</h1>
//!     <button wire:click="increment">+</button>
//! </div>
//! ```
//!
//! Register components with the [`Livewire`] provider in `src/app.rs`, then render them in any
//! view with `{{ livewire("counter") }}`, or serve them as pages with [`route`]:
//!
//! ```ignore
//! Application::configure()
//!     .with_providers(|providers| {
//!         providers.add(livewire::Livewire::new().component(livewire::define::<Counter>("counter")));
//!     })
//!     .with_routing(|routing, _| {
//!         routing.web(|route| {
//!             livewire::route(route, "/counter", "counter");
//!         });
//!     })
//! ```

mod assets;
pub mod commands;
mod component;
mod config;
mod handlers;
mod lazy;
mod lifecycle;
mod manager;
mod render;
mod snapshot;
mod state;
mod uploads;
mod views;
mod wire;

#[cfg(feature = "testing")]
pub mod testing;

use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;

pub use assets::{LivewireMiddleware, csp_source_map, script, script_min, source_map};
pub use component::{
    Args, Called, Component, Definition, Invocation, Lazy, Params, Properties, State, define, define_with,
};
pub use config::{LivewireConfig, PayloadLimits, UploadConfig};
pub use handlers::{route, testing_mount, update};
pub use livewire_macros::{Properties, component};
pub use manager::{
    ComponentNotFound, EventHandlerNotFound, LivewireManager, LockedProperty, MethodNotFound, PropertyNotFound, manager,
};
pub use render::{Render, template, view};
pub use snapshot::{CorruptPayload, PayloadLimit};
pub use uploads::{TemporaryUpload, preview_file, upload_file};
pub use wire::{Event, Wire};

/// The Livewire service provider, and the components it registers. Install it in `src/app.rs`:
///
/// ```ignore
/// Application::configure().with_providers(|providers| {
///     providers.add(livewire::Livewire::new().components(crate::livewire::components()));
/// })
/// ```
///
/// It registers the update, script, and upload endpoints, the template functions, the `web`
/// middleware that mounts components in pages and injects Livewire's assets, and the
/// `make:livewire` command.
#[derive(Debug, Clone, Default)]
pub struct Livewire {
    components: Vec<Definition>,
}

impl Livewire {
    /// The provider, with no components yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a component.
    #[must_use]
    pub fn component(mut self, definition: Definition) -> Self {
        self.components.push(definition);
        self
    }

    /// Registers components, such as the list `make:livewire` keeps in `src/livewire/mod.rs`.
    #[must_use]
    pub fn components(mut self, definitions: impl IntoIterator<Item = Definition>) -> Self {
        self.components.extend(definitions);
        self
    }
}

impl ServiceProvider for Livewire {
    fn config(&self, config: &mut Config, env: &Env) {
        config.set(LivewireConfig::from_env(env));
    }

    fn register(&self, app: &mut Registrar) {
        let config = app.config().section::<LivewireConfig>().clone();
        let app_config = app.config();
        let key = laravel::crypt::Encrypter::from_config(&app_config.app)
            .map(|encrypter| encrypter.key().to_vec())
            .unwrap_or_else(|_| app_config.app.key.clone().unwrap_or_default().into_bytes());
        let debug = app_config.app.debug;
        let testing = app_config.app.env.to_string() == "testing";

        let mut components = std::collections::BTreeMap::new();
        for definition in &self.components {
            if !valid_name(&definition.name) {
                tracing::error!(
                    component = definition.name,
                    "livewire: a component name must be lowercase words separated by dots or dashes, such as \"posts.create-form\""
                );
                continue;
            }
            if components.insert(definition.name.clone(), definition.clone()).is_some() {
                tracing::warn!(
                    component = definition.name,
                    "livewire: two components have the same name; the last one wins"
                );
            }
        }

        let manager = LivewireManager::new(config.clone(), key, debug, components);
        app.instance(manager.clone());

        app.views().namespace("livewire", laravel::embed!("resources/views"));
        let functions = manager.clone();
        app.views()
            .minijinja(move |environment| views::configure(environment, &functions));

        let prefix = config.prefix.clone();
        app.routing().routes(move |route| {
            route.get(&format!("{prefix}/livewire.js"), script);
            route.get(&format!("{prefix}/livewire.min.js"), script_min);
            route.get(&format!("{prefix}/livewire.min.js.map"), source_map);
            route.get(&format!("{prefix}/livewire.csp.min.js.map"), csp_source_map);
        });

        let prefix = config.prefix.clone();
        let upload_limit = usize::try_from(
            config
                .uploads
                .max_size
                .saturating_mul(1024 * 10)
                .saturating_add(1 << 20),
        )
        .unwrap_or(usize::MAX);
        app.routing().web(move |route| {
            route.post(&format!("{prefix}/update"), update);
            route
                .post(&format!("{prefix}/upload-file"), upload_file)
                .middleware(laravel::http::middleware::LimitUploads::bytes(upload_limit));
            route.get(&format!("{prefix}/preview-file/{{filename}}"), preview_file);
            if testing {
                route.post(&format!("{prefix}/testing/mount"), testing_mount);
            }
        });

        let middleware = LivewireMiddleware { manager };
        app.middleware().web(move |web| {
            web.append(middleware);
        });

        app.commands().add::<commands::MakeLivewire>();
    }
}

/// Whether a component name is lowercase words separated by dots, dashes, or underscores.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('.').all(|part| {
            part.chars()
                .next()
                .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
                && part.chars().all(|character| {
                    character.is_ascii_lowercase() || character.is_ascii_digit() || matches!(character, '-' | '_')
                })
        })
}

/// A random component ID, as `str()->random(20)`.
pub(crate) fn new_id() -> String {
    laravel::str::random(20)
}

#[doc(hidden)]
pub mod __private {
    //! What `#[livewire::component]` expands to. Not public API.

    pub use laravel;
    pub use serde;
    use serde::Serialize;
    use serde::de::DeserializeOwned;
    use serde_json::Value;

    pub use crate::component::State;
    use crate::component::{Args, Called, Params};
    use crate::wire::Wire;

    pub fn to_state<T: Serialize>(component: &T) -> laravel::Result<State> {
        crate::state::plain_object(component)
    }

    pub fn from_state<T: DeserializeOwned>(state: State) -> laravel::Result<T> {
        crate::state::decode_state(state)
    }

    pub fn to_value<T: Serialize + ?Sized>(value: &T) -> laravel::Result<Value> {
        serde_json::to_value(value).map_err(|error| laravel::Error::msg(format!("livewire: {error}")))
    }

    /// An argument by position, or by name; with `single`, a lone parameter receives every
    /// named argument as one object when none has its name.
    pub fn arg<T: DeserializeOwned>(args: &Args, index: usize, name: &str, single: bool) -> laravel::Result<T> {
        let value = match args {
            Args::None => Value::Null,
            Args::Positional(values) => values.get(index).cloned().unwrap_or(Value::Null),
            Args::Named(values) => match values.get(name) {
                Some(value) => value.clone(),
                None if single && !values.is_empty() => Value::Object(values.clone()),
                None => Value::Null,
            },
        };
        crate::state::decode_lenient(value).map_err(|error| {
            laravel::Error::msg(format!(
                "livewire: the argument `{name}` doesn't fit its parameter: {error}"
            ))
        })
    }

    pub fn params(args: &Args) -> Params {
        match args {
            Args::Named(values) => Params(values.clone()),
            _ => Params::default(),
        }
    }

    pub fn error(error: Option<&laravel::Error>) -> laravel::Result<laravel::Error> {
        error
            .cloned()
            .ok_or_else(|| laravel::Error::msg("livewire: only the `exception` hook receives an error"))
    }

    pub fn returned<T: Serialize>(value: T) -> laravel::Result<Called> {
        Ok(Called::Returned(to_value(&value)?))
    }

    /// An action that returned a redirect: the browser follows it after the update.
    pub fn redirected(wire: &mut Wire, redirect: laravel::http::Redirect) -> laravel::Result<Called> {
        let response = laravel::http::Response::new(redirect);
        if let Some(location) = response
            .headers()
            .get(laravel::http::header::LOCATION)
            .and_then(|value| value.to_str().ok())
        {
            wire.redirect(location.to_owned());
        }
        Ok(Called::Returned(Value::Null))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn component_names_are_lowercase_words() {
        assert!(super::valid_name("counter"));
        assert!(super::valid_name("posts.create-form"));
        assert!(!super::valid_name("Posts"));
        assert!(!super::valid_name("posts..create"));
        assert!(!super::valid_name(""));
    }
}
