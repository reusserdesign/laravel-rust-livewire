//! Lazy components: a placeholder first, and the component once the browser asks for it, as
//! `#[Lazy]` and `lazy` do.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use laravel::http::Request;
use serde_json::{Map, Value, json};

use crate::component::{Args, DynComponent, Invocation, Lazy};
use crate::manager::LivewireManager;
use crate::render::insert_attributes;
use crate::snapshot::canonical;
use crate::wire::Wire;

type Component = Box<dyn DynComponent>;

impl LivewireManager {
    /// Whether a mount renders a placeholder, from its `lazy` or `defer` parameter or the
    /// component's own setting, and whether it loads with the page rather than when visible. It
    /// removes those parameters.
    pub(crate) fn wants_lazy(&self, component: Lazy, params: &mut Map<String, Value>) -> Lazy {
        let mut explicit = None;
        if let Some(value) = params.shift_remove("lazy") {
            explicit = Some(match value {
                Value::Bool(true) => Lazy::OnVisible,
                Value::String(text) if text == "on-load" => Lazy::OnLoad,
                Value::String(text) if !text.is_empty() && text != "false" => Lazy::OnVisible,
                _ => Lazy::No,
            });
        }
        if let Some(value) = params.shift_remove("defer")
            && value != Value::Bool(false)
        {
            explicit = Some(Lazy::OnLoad);
        }
        explicit.unwrap_or(component)
    }

    fn lazy_checksum(&self, component: &str, params: &Value) -> String {
        let payload = canonical(&json!({ "component": component, "params": params }));
        self.0.signer.mac(&[b"livewire-lazy:", payload.as_bytes()])
    }

    /// Renders a lazy component's placeholder, which loads the component with
    /// `$wire.__lazyLoad` when it scrolls into view, or right away when it loads with the page.
    pub(crate) async fn placeholder(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        params: &Map<String, Value>,
        on_load: bool,
    ) -> laravel::Result<String> {
        let params = Value::Object(params.clone());
        let payload = json!({
            "component": wire.name,
            "params": params,
            "checksum": self.lazy_checksum(&wire.name, &params),
        });
        let encoded = STANDARD.encode(payload.to_string());

        let render = component
            .placeholder(Invocation {
                wire: &mut *wire,
                request,
                args: Args::None,
                error: None,
            })
            .await?;
        let markup = match render {
            Some(render) => self.render_html(&wire.name, render, Map::new())?,
            None => match &self.0.config.placeholder {
                Some(view) => self.render_html(&wire.name, crate::render::view(view.clone()), Map::new())?,
                None => "<div></div>".to_owned(),
            },
        };
        wire.skip_render = true;
        let attribute = if on_load { "x-init" } else { "x-intersect" };
        let load = format!("$wire.__lazyLoad('{encoded}')");
        insert_attributes(
            &markup,
            &[(attribute, &load), ("wire:id", &wire.id), ("wire:name", &wire.name)],
        )
    }

    /// Mounts a lazy component when the browser asks, as `SupportLazyLoading` handles
    /// `__lazyLoad`.
    pub(crate) async fn lazy_load(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        params: &[Value],
    ) -> laravel::Result<()> {
        if wire.lazy_loaded || !wire.lazy_hydrating {
            return Ok(());
        }
        let corrupt = Self::corrupt;
        let encoded = params.first().and_then(Value::as_str).ok_or_else(corrupt)?;
        let bytes = STANDARD.decode(encoded).map_err(|_| corrupt())?;
        let Ok(Value::Object(root)) = serde_json::from_slice::<Value>(&bytes) else {
            return Err(corrupt());
        };
        let name = root.get("component").and_then(Value::as_str).unwrap_or_default();
        let checksum = root.get("checksum").and_then(Value::as_str).unwrap_or_default();
        let mount_params = root.get("params").cloned().unwrap_or(Value::Null);
        let expected = self.lazy_checksum(name, &mount_params);
        if name != wire.name || !bool::from(subtle::ConstantTimeEq::ct_eq(expected.as_bytes(), checksum.as_bytes())) {
            return Err(corrupt());
        }
        let mount_params = mount_params.as_object().cloned().unwrap_or_default();
        self.run_mount(component, wire, request, mount_params).await
    }
}
