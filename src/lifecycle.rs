//! A component's life: mounting it, hydrating it from a snapshot, applying the browser's updates
//! and calls, rendering it, and dehydrating it into a snapshot again, in the order Livewire's PHP
//! lifecycle does.

use std::collections::BTreeMap;

use laravel::http::Request;
use laravel::session::Session;
use laravel::validation::InvalidInput;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::component::{Args, BoxFuture, Called, DynComponent, Invocation, Lazy, State};
use crate::manager::{EventHandlerNotFound, LivewireManager, LockedProperty, MethodNotFound, PropertyNotFound};
use crate::render::{Piece, Render, first_tag, insert_attributes, pieces};
use crate::snapshot::{CorruptPayload, PayloadLimit, Snapshot};
use crate::state::{dehydrate, get_path, set_path, snake, strip};
use crate::wire::{Child, Wire};

/// A component's first render.
pub(crate) struct Mounted {
    pub html: String,
    pub id: String,
    pub snapshot: Snapshot,
    pub effects: Map<String, Value>,
    pub redirect: Option<String>,
    pub layout: Option<String>,
    pub title: Option<String>,
}

/// One component's part of an update request.
#[derive(Debug, Deserialize)]
pub(crate) struct ComponentPayload {
    #[serde(default)]
    pub snapshot: String,
    #[serde(default)]
    pub updates: Value,
    #[serde(default)]
    pub calls: Vec<CallPayload>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CallPayload {
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub params: Vec<Value>,
    #[serde(default)]
    pub metadata: Map<String, Value>,
}

type Component = Box<dyn DynComponent>;

impl LivewireManager {
    fn new_wire(&self, request: &Request, name: &str, id: String) -> Wire {
        Wire {
            id,
            name: name.to_owned(),
            render_on_redirect: self.0.config.render_on_redirect,
            session: request.extension::<Session>().cloned(),
            ..Wire::default()
        }
    }

    /// Mounts a component and renders it for the first time.
    pub(crate) fn mount_component<'a>(
        &'a self,
        request: &'a Request,
        name: &'a str,
        mut params: Map<String, Value>,
        key: Option<String>,
        parent: Option<(String, String)>,
    ) -> BoxFuture<'a, laravel::Result<Mounted>> {
        Box::pin(async move {
            let definition = self.definition(name)?;
            let mut component = (definition.new)();
            let mut wire = self.new_wire(request, name, crate::new_id());
            wire.mounting = true;
            wire.parent = parent;

            let lazy = self.wants_lazy(component.lazy(), &mut params);
            let html = if lazy == Lazy::No {
                self.run_mount(&mut component, &mut wire, request, params).await?;
                let html = self
                    .render(&mut component, &mut wire, request, Some("<div></div>"))
                    .await?
                    .unwrap_or_default();
                self.run_dehydrate(&mut component, &mut wire, request).await?;
                html
            } else {
                wire.lazy_mounting = true;
                wire.lazy_isolated = true;
                self.placeholder(&mut component, &mut wire, request, &params, lazy == Lazy::OnLoad)
                    .await?
            };

            let (snapshot, effects) = self.snapshot(&*component, &wire, request)?;
            let effects_json = Value::Object(effects.clone()).to_string();
            let encoded = snapshot.encode();
            let mut attributes = vec![
                ("wire:snapshot", encoded.as_str()),
                ("wire:effects", effects_json.as_str()),
            ];
            if let Some(key) = &key {
                attributes.push(("wire:key", key.as_str()));
            }
            let html = insert_attributes(&html, &attributes)?;

            Ok(Mounted {
                html,
                id: wire.id.clone(),
                snapshot,
                effects,
                redirect: wire.redirect.clone(),
                layout: component.layout(),
                title: component.title(),
            })
        })
    }

    /// Assigns mount parameters that match properties, then runs `boot`, `mount`, and `booted`.
    pub(crate) async fn run_mount(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        params: Map<String, Value>,
    ) -> laravel::Result<()> {
        let mut state = component.state()?;
        let mut assigned = false;
        for (key, value) in &params {
            if let Some(current) = state.get(key) {
                let value = coerce(current, value.clone());
                state.insert(key.clone(), value);
                assigned = true;
            }
        }
        if assigned {
            component.restore(state)?;
        }

        self.run_hook(component, wire, request, "boot", Args::None).await?;
        self.run_hook(component, wire, request, "mount", Args::Named(params))
            .await?;
        self.run_hook(component, wire, request, "booted", Args::None).await?;
        Ok(())
    }

    /// Runs a hook through the component's error handling.
    pub(crate) async fn run_hook(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        hook: &str,
        args: Args,
    ) -> laravel::Result<()> {
        let result = component
            .hook(
                hook,
                Invocation {
                    wire: &mut *wire,
                    request,
                    args,
                    error: None,
                },
            )
            .await;
        self.guard(component, wire, request, result).await.map(|_| ())
    }

    /// Passes an error from a hook or an action through the component's error handling:
    /// validation failures become the component's errors, and an `exception` hook may handle the
    /// rest. It returns the error that should fail the request.
    pub(crate) async fn guard<T>(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        result: laravel::Result<T>,
    ) -> laravel::Result<Option<T>> {
        let error = match result {
            Ok(value) => return Ok(Some(value)),
            Err(error) => error,
        };
        if let Some(invalid) = error.downcast_ref::<InvalidInput>() {
            wire.errors = invalid.clone();
            return Ok(None);
        }
        let handled = component
            .hook(
                "exception",
                Invocation {
                    wire: &mut *wire,
                    request,
                    args: Args::None,
                    error: Some(&error),
                },
            )
            .await;
        match handled {
            Ok(true) => Ok(None),
            Ok(false) => Err(error),
            Err(failure) => {
                if let Some(invalid) = failure.downcast_ref::<InvalidInput>() {
                    wire.errors = invalid.clone();
                    return Ok(None);
                }
                Err(failure)
            }
        }
    }

    async fn run_dehydrate(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
    ) -> laravel::Result<()> {
        self.run_hook(component, wire, request, "dehydrate", Args::None).await?;
        let state = component.state()?;
        for (property, value) in state {
            let hook = format!("dehydrate_{}", snake(&property));
            self.run_hook(component, wire, request, &hook, Args::Positional(vec![value]))
                .await?;
        }
        Ok(())
    }

    async fn run_hydrate(&self, component: &mut Component, wire: &mut Wire, request: &Request) -> laravel::Result<()> {
        self.run_hook(component, wire, request, "boot", Args::None).await?;
        self.run_hook(component, wire, request, "hydrate", Args::None).await?;
        let state = component.state()?;
        for (property, value) in state {
            let hook = format!("hydrate_{}", snake(&property));
            self.run_hook(component, wire, request, &hook, Args::Positional(vec![value]))
                .await?;
        }
        self.run_hook(component, wire, request, "booted", Args::None).await?;
        Ok(())
    }

    /// Dehydrates a component's properties and collects its memo and effects.
    pub(crate) fn snapshot(
        &self,
        component: &dyn DynComponent,
        wire: &Wire,
        request: &Request,
    ) -> laravel::Result<(Snapshot, Map<String, Value>)> {
        let state = component.state()?;
        let data: Map<String, Value> = state
            .iter()
            .map(|(key, value)| (key.clone(), dehydrate(value)))
            .collect();

        let mut kept = wire.children.clone();
        if wire.skip_render && !wire.mounting {
            // The browser keeps the children it has, so the memo keeps them too.
            kept = wire.previous_children.clone();
            kept.extend(wire.children.clone());
        }
        let children: Map<String, Value> = kept
            .into_iter()
            .map(|(key, child)| (key, json!([child.tag, child.id])))
            .collect();

        let mut memo = Map::new();
        memo.insert("id".into(), Value::String(wire.id.clone()));
        memo.insert("name".into(), Value::String(wire.name.clone()));
        let (path, method) = if wire.mounting {
            (
                request.path().trim_start_matches('/').to_owned(),
                request.method().as_str().to_owned(),
            )
        } else {
            (String::new(), "GET".to_owned())
        };
        memo.insert("path".into(), Value::String(path));
        memo.insert("method".into(), Value::String(method));
        memo.insert("release".into(), Value::String(self.0.config.release_token.clone()));
        memo.insert("children".into(), Value::Object(children));
        memo.insert("scripts".into(), json!([]));
        memo.insert("assets".into(), json!([]));
        memo.insert("errors".into(), Value::Object(wire.errors_memo(&state)));
        memo.insert("locale".into(), Value::String("en".into()));
        if let Some((id, key)) = &wire.parent {
            memo.insert("parent".into(), json!([id, key]));
        }
        if wire.lazy_mounting {
            memo.insert("lazyLoaded".into(), Value::Bool(false));
            memo.insert("lazyIsolated".into(), Value::Bool(wire.lazy_isolated));
        } else if wire.lazy_hydrating || wire.lazy_loaded {
            memo.insert("lazyLoaded".into(), Value::Bool(true));
        }

        let mut effects = Map::new();
        if (wire.mounting && !wire.lazy_mounting) || wire.lazy_hydrating {
            let mut listeners: Vec<String> = component.listeners().into_iter().map(|(event, _)| event).collect();
            listeners.sort();
            listeners.dedup();
            if !listeners.is_empty() {
                effects.insert("listeners".into(), json!(listeners));
            }
        }
        if !wire.dispatches.is_empty() {
            effects.insert(
                "dispatches".into(),
                Value::Array(wire.dispatches.iter().map(crate::wire::Event::serialize).collect()),
            );
        }
        if !wire.js.is_empty() {
            effects.insert("xjs".into(), Value::Array(wire.js.clone()));
        }
        if let Some(redirect) = &wire.redirect {
            effects.insert("redirect".into(), Value::String(redirect.clone()));
            if wire.redirect_navigate {
                effects.insert("redirectUsingNavigate".into(), Value::Bool(true));
            }
        }

        Ok((self.0.signer.sign(data, memo), effects))
    }

    /// Hydrates a component from its snapshot, applies the browser's updates and calls, renders
    /// it, and dehydrates it again, as `HandleComponents::update` does.
    pub(crate) async fn update(&self, request: &Request, payload: ComponentPayload) -> laravel::Result<Value> {
        let snapshot = self.0.signer.parse(&payload.snapshot)?;
        let name = snapshot.name().to_owned();
        let definition = self.definition(&name)?;
        let mut component = (definition.new)();
        let mut wire = self.new_wire(request, &name, snapshot.id().to_owned());
        self.restore(&mut component, &mut wire, &snapshot)?;

        if !wire.lazy_hydrating {
            self.run_hydrate(&mut component, &mut wire, request).await?;
        }

        let updates = ordered_updates(&payload.updates)?;
        self.apply_updates(&mut component, &mut wire, request, updates).await?;

        let returns = self
            .call_methods(&mut component, &mut wire, request, payload.calls)
            .await?;

        let html = self.render(&mut component, &mut wire, request, None).await?;
        self.run_dehydrate(&mut component, &mut wire, request).await?;
        let (snapshot, mut effects) = self.snapshot(&*component, &wire, request)?;
        if let Some(html) = html {
            effects.insert("html".into(), Value::String(html));
        }
        effects.insert("returns".into(), Value::Array(returns));

        Ok(json!({ "snapshot": snapshot.encode(), "effects": effects }))
    }

    /// Sets a component's properties and memo from a verified snapshot.
    fn restore(&self, component: &mut Component, wire: &mut Wire, snapshot: &Snapshot) -> laravel::Result<()> {
        let state: State = snapshot
            .data
            .iter()
            .map(|(key, value)| (key.clone(), strip(value)))
            .collect();
        component.restore(state)?;

        if let Some(Value::Object(errors)) = snapshot.memo.get("errors") {
            let mut fields: Vec<&String> = errors.keys().collect();
            fields.sort();
            for field in fields {
                if let Some(Value::Array(messages)) = errors.get(field) {
                    for message in messages.iter().filter_map(Value::as_str) {
                        wire.errors.add(field.clone(), message);
                    }
                }
            }
        }
        if let Some(Value::Object(children)) = snapshot.memo.get("children") {
            for (key, pair) in children {
                let (Some(tag), Some(id)) = (pair.get(0).and_then(Value::as_str), pair.get(1).and_then(Value::as_str))
                else {
                    continue;
                };
                if !valid_tag(tag) || !valid_id(id) {
                    return Err(laravel::Error::msg("livewire: invalid child component in the snapshot"));
                }
                wire.previous_children.insert(
                    key.clone(),
                    Child {
                        tag: tag.to_owned(),
                        id: id.to_owned(),
                    },
                );
            }
        }
        if let Some(Value::Array(parent)) = snapshot.memo.get("parent")
            && let (Some(id), Some(key)) = (
                parent.first().and_then(Value::as_str),
                parent.get(1).and_then(Value::as_str),
            )
        {
            wire.parent = Some((id.to_owned(), key.to_owned()));
        }
        match snapshot.memo.get("lazyLoaded") {
            Some(Value::Bool(true)) => wire.lazy_loaded = true,
            Some(Value::Bool(false)) => wire.lazy_hydrating = true,
            _ => {}
        }
        Ok(())
    }

    /// Sets the properties the browser changed, running the `updating` hooks before each and the
    /// `updated` hooks after all of them.
    pub(crate) async fn apply_updates(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        updates: Vec<(String, Value)>,
    ) -> laravel::Result<()> {
        let mut finished = Vec::new();
        for (path, value) in updates {
            let segments: Vec<String> = path.split('.').map(str::to_owned).collect();
            let max = self.0.config.payload.max_nesting_depth;
            if max > 0 && segments.len() > max {
                return Err(PayloadLimit {
                    limit: "property nesting depth",
                    actual: segments.len(),
                    max,
                }
                .into());
            }
            let property = segments[0].clone();
            let state = component.state()?;
            if !state.contains_key(&property) {
                return Err(PropertyNotFound {
                    property,
                    component: wire.name.clone(),
                }
                .into());
            }
            if component.locked().contains(&property) {
                return Err(LockedProperty { property }.into());
            }
            if crate::uploads::mentions_upload(&value) {
                // Only the server names temporary uploads, through the upload steps.
                return Err(CorruptPayload.into());
            }
            self.update_property(component, wire, request, &segments, value).await?;
            finished.push(segments);
        }
        for segments in finished {
            self.finish_update(component, wire, request, &segments).await?;
        }
        Ok(())
    }

    /// The names of the property-specific hooks for a path, with the key each receives: the
    /// property's own (`updated_form`, with `title` for `form.title`) and the nested path's
    /// (`updated_form_title`, with `title`).
    fn property_hooks(prefix: &str, segments: &[String]) -> Vec<(String, Value)> {
        let property = snake(&segments[0]);
        let mut hooks = Vec::new();
        let after_first = if segments.len() > 1 {
            Value::String(segments[1..].join("."))
        } else {
            Value::Null
        };
        hooks.push((format!("{prefix}_{property}"), after_first));
        if segments.len() > 1 {
            let nested: Vec<String> = segments[1..].iter().map(|segment| snake(segment)).collect();
            let after_last = Value::String(segments[segments.len() - 1].clone());
            hooks.push((format!("{prefix}_{property}_{}", nested.join("_")), after_last));
        }
        hooks
    }

    pub(crate) async fn update_property(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        segments: &[String],
        value: Value,
    ) -> laravel::Result<()> {
        let path = segments.join(".");
        self.run_hook(
            component,
            wire,
            request,
            "updating",
            Args::Positional(vec![Value::String(path), value.clone()]),
        )
        .await?;
        for (hook, key) in Self::property_hooks("updating", segments) {
            self.run_hook(
                component,
                wire,
                request,
                &hook,
                Args::Positional(vec![value.clone(), key]),
            )
            .await?;
        }

        let mut tree = Value::Object(component.state()?);
        let refs: Vec<&str> = segments.iter().map(String::as_str).collect();
        let value = match get_path(&tree, &refs) {
            Some(current) => coerce(current, value),
            None => value,
        };
        set_path(&mut tree, &refs, value.clone())?;
        let Value::Object(state) = tree else {
            unreachable!("the state is an object")
        };
        let restored = component.restore(state.clone());
        if let Err(error) = restored {
            // Text from a form input may stand for a number or a boolean the property holds.
            let Value::String(text) = &value else {
                return Err(error);
            };
            let mut fixed = false;
            for candidate in crate::state::text_candidates(text) {
                let mut tree = Value::Object(state.clone());
                set_path(&mut tree, &refs, candidate)?;
                let Value::Object(candidate_state) = tree else { continue };
                if component.restore(candidate_state).is_ok() {
                    fixed = true;
                    break;
                }
            }
            if !fixed {
                return Err(error);
            }
        }
        Ok(())
    }

    pub(crate) async fn finish_update(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        segments: &[String],
    ) -> laravel::Result<()> {
        let state = Value::Object(component.state()?);
        let refs: Vec<&str> = segments.iter().map(String::as_str).collect();
        let current = get_path(&state, &refs).cloned().unwrap_or(Value::Null);
        self.run_hook(
            component,
            wire,
            request,
            "updated",
            Args::Positional(vec![Value::String(segments.join(".")), current.clone()]),
        )
        .await?;
        for (hook, key) in Self::property_hooks("updated", segments) {
            self.run_hook(
                component,
                wire,
                request,
                &hook,
                Args::Positional(vec![current.clone(), key]),
            )
            .await?;
        }
        Ok(())
    }

    /// Runs the actions the browser called, in order, and returns their return values, as
    /// `HandleComponents::callMethods` does.
    async fn call_methods(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        calls: Vec<CallPayload>,
    ) -> laravel::Result<Vec<Value>> {
        let max = self.0.config.payload.max_calls;
        if max > 0 && calls.len() > max {
            return Err(PayloadLimit {
                limit: "number of calls",
                actual: calls.len(),
                max,
            }
            .into());
        }
        let mut renderless = !calls.is_empty();
        let mut returns = Vec::with_capacity(calls.len());
        for call in calls {
            let flagged = call.metadata.get("renderless").and_then(Value::as_bool) == Some(true);
            if !(flagged || call.method == "_startUpload" || component.renderless(&call.method)) {
                renderless = false;
            }
            let result = self.call(component, wire, request, call).await;
            let value = self.guard(component, wire, request, result).await?;
            returns.push(value.unwrap_or(Value::Null));
        }
        if renderless {
            wire.skip_render = true;
        }
        Ok(returns)
    }

    /// Runs one call: a magic action, an event listener, an upload step, or one of the
    /// component's own actions.
    async fn call(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        call: CallPayload,
    ) -> laravel::Result<Value> {
        let text = |index: usize| {
            call.params
                .get(index)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        match call.method.as_str() {
            "$refresh" | "$commit" | "$sync" => return Ok(Value::Null),
            "$set" => {
                if call.params.len() < 2 {
                    return Err(laravel::Error::msg("livewire: $set needs a property and a value"));
                }
                let path = text(0);
                self.apply_updates(component, wire, request, vec![(path, call.params[1].clone())])
                    .await?;
                return Ok(Value::Null);
            }
            "$toggle" => {
                let path = text(0);
                if path.is_empty() {
                    return Err(laravel::Error::msg("livewire: $toggle needs a property"));
                }
                let state = Value::Object(component.state()?);
                let refs: Vec<&str> = path.split('.').collect();
                let on = get_path(&state, &refs).and_then(Value::as_bool).unwrap_or(false);
                self.apply_updates(component, wire, request, vec![(path, Value::Bool(!on))])
                    .await?;
                return Ok(Value::Null);
            }
            "__dispatch" => return self.dispatch_to_listener(component, wire, request, &call.params).await,
            "__lazyLoad" => {
                self.lazy_load(component, wire, request, &call.params).await?;
                return Ok(Value::Null);
            }
            "_startUpload" | "_finishUpload" | "_uploadErrored" | "_removeUpload" => {
                return self
                    .upload_action(component, wire, request, &call.method, &call.params)
                    .await;
            }
            _ => {}
        }

        if wire.lazy_hydrating {
            // A lazy component that hasn't loaded has no state to act on yet.
            return Ok(Value::Null);
        }
        if call.method.is_empty() || call.method.starts_with('$') || call.method.starts_with("__") {
            return Err(MethodNotFound {
                method: call.method,
                component: wire.name.clone(),
            }
            .into());
        }

        let called = component
            .call(
                &call.method,
                Invocation {
                    wire: &mut *wire,
                    request,
                    args: Args::Positional(call.params.clone()),
                    error: None,
                },
            )
            .await?;
        match called {
            Called::Returned(value) => Ok(value),
            Called::NotFound => Err(MethodNotFound {
                method: call.method,
                component: wire.name.clone(),
            }
            .into()),
        }
    }

    /// Runs the action that listens for an event, as `SupportEvents` handles `__dispatch`.
    async fn dispatch_to_listener(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        params: &[Value],
    ) -> laravel::Result<Value> {
        let event = params
            .first()
            .and_then(Value::as_str)
            .ok_or_else(|| laravel::Error::msg("livewire: __dispatch needs an event name"))?
            .to_owned();
        let Some((_, method)) = component.listeners().into_iter().find(|(name, _)| *name == event) else {
            return Err(EventHandlerNotFound {
                event,
                component: wire.name.clone(),
            }
            .into());
        };
        if method == "$refresh" {
            return Ok(Value::Null);
        }
        let args = match params.get(1) {
            Some(Value::Array(values)) => Args::Positional(values.clone()),
            Some(Value::Object(values)) => Args::Named(values.clone()),
            _ => Args::None,
        };
        let called = component
            .call(
                &method,
                Invocation {
                    wire: &mut *wire,
                    request,
                    args,
                    error: None,
                },
            )
            .await?;
        match called {
            Called::Returned(value) => Ok(value),
            Called::NotFound => Err(EventHandlerNotFound {
                event,
                component: wire.name.clone(),
            }
            .into()),
        }
    }

    /// Renders a component's HTML and marks its root element with the component's ID and name,
    /// as `HandleComponents::render` does. A component that skips its render returns `fallback`,
    /// or `None` to leave the browser's HTML as it is.
    pub(crate) async fn render(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
        fallback: Option<&str>,
    ) -> laravel::Result<Option<String>> {
        if wire.skip_render {
            let Some(fallback) = fallback else {
                return Ok(None);
            };
            return insert_attributes(fallback, &[("wire:id", &wire.id), ("wire:name", &wire.name)]).map(Some);
        }

        self.run_hook(component, wire, request, "rendering", Args::None).await?;

        wire.children = BTreeMap::new();
        wire.key_counter = 0;

        let data = self.view_data(component, wire, request).await?;
        let render = component
            .render(Invocation {
                wire: &mut *wire,
                request,
                args: Args::None,
                error: None,
            })
            .await?;
        let html = self
            .render_html(&wire.name, render, data)
            .map_err(|error| error.context(format!("livewire: rendering {}", wire.name)))?;
        let html = self.mount_children(request, wire, html).await?;
        let html = insert_attributes(&html, &[("wire:id", &wire.id), ("wire:name", &wire.name)])?;

        self.run_hook(
            component,
            wire,
            request,
            "rendered",
            Args::Positional(vec![Value::String(html.clone())]),
        )
        .await?;

        Ok(Some(html))
    }

    /// The data a component's view receives: its properties, its computed values, its errors,
    /// and its identity for helpers such as `entangle`.
    async fn view_data(
        &self,
        component: &mut Component,
        wire: &mut Wire,
        request: &Request,
    ) -> laravel::Result<Map<String, Value>> {
        let mut data = component.state()?;
        let computed = component
            .computed(Invocation {
                wire: &mut *wire,
                request,
                args: Args::None,
                error: None,
            })
            .await;
        if let Some(computed) = self.guard(component, wire, request, computed).await? {
            data.extend(computed);
        }
        let errors: Map<String, Value> = wire
            .errors
            .errors()
            .iter()
            .map(|(field, messages)| (field.clone(), json!(messages)))
            .collect();
        data.insert("errors".into(), Value::Object(errors));
        data.insert("__livewire".into(), json!({ "id": wire.id, "name": wire.name }));
        Ok(data)
    }

    /// Renders what a component returned from `render` with its data.
    pub(crate) fn render_html(
        &self,
        name: &str,
        render: Render,
        mut data: Map<String, Value>,
    ) -> laravel::Result<String> {
        match render {
            Render::Html(html) => Ok(html),
            Render::Default => Ok(laravel::view::view(self.view_for(name), data).render()?.into_string()),
            Render::View {
                name: view,
                data: extra,
                markup,
            } => {
                data.extend(extra);
                let view = if view.is_empty() { self.view_for(name) } else { view };
                let mut built = laravel::view::view(view, data);
                for (key, html) in markup {
                    built = built.with_html(key, html);
                }
                Ok(built.render()?.into_string())
            }
            Render::Template {
                source,
                data: extra,
                markup,
            } => {
                data.extend(extra);
                data.insert("__livewire_source".into(), Value::String(source));
                let mut built = laravel::view::view("livewire::inline", data);
                for (key, html) in markup {
                    built = built.with_html(key, html);
                }
                Ok(built.render()?.into_string())
            }
        }
    }

    /// Mounts the child components a component's view asked for, as `@livewire()` and
    /// `<livewire:name />` do, in place of their markers. A child the browser already has
    /// renders as a stub, and keeps its own state.
    async fn mount_children(&self, request: &Request, wire: &mut Wire, html: String) -> laravel::Result<String> {
        if !crate::render::has_markers(&html) {
            return Ok(html);
        }
        let mut out = String::with_capacity(html.len());
        for piece in pieces(&self.0.signer, &html) {
            match piece {
                Piece::Text(text) => out.push_str(&text),
                Piece::Mount(mount) => {
                    let key = mount.key.clone().unwrap_or_else(|| {
                        let key = format!("lw-{:08x}-{}", crc32(wire.name.as_bytes()), wire.key_counter);
                        wire.key_counter += 1;
                        key
                    });
                    if let Some(previous) = wire.previous_children.get(&key).cloned() {
                        out.push_str(&format!(
                            r#"<{tag} wire:id="{id}" wire:name="{name}" wire:key="{key}"></{tag}>"#,
                            tag = previous.tag,
                            id = previous.id,
                            name = crate::render::escape(&mount.name),
                            key = crate::render::escape(&key),
                        ));
                        wire.children.insert(key, previous);
                        continue;
                    }
                    let mounted = self
                        .mount_component(
                            request,
                            &mount.name,
                            mount.params,
                            Some(key.clone()),
                            Some((wire.id.clone(), key.clone())),
                        )
                        .await?;
                    wire.children.insert(
                        key,
                        Child {
                            tag: first_tag(&mounted.html),
                            id: mounted.id,
                        },
                    );
                    out.push_str(&mounted.html);
                }
            }
        }
        Ok(out)
    }

    /// Mounts the components a page's view asked for in place of their markers, outside any
    /// component.
    pub(crate) async fn mount_markers(&self, request: &Request, html: &str) -> laravel::Result<String> {
        let mut out = String::with_capacity(html.len());
        for piece in pieces(&self.0.signer, html) {
            match piece {
                Piece::Text(text) => out.push_str(&text),
                Piece::Mount(mount) => {
                    let mounted = self
                        .mount_component(request, &mount.name, mount.params, mount.key, None)
                        .await?;
                    out.push_str(&mounted.html);
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn corrupt() -> laravel::Error {
        CorruptPayload.into()
    }
}

/// A value converted to the type a property holds now, as PHP casts text from a form input to
/// an `int` property: text becomes a number or a boolean where the property holds one.
pub(crate) fn coerce(current: &Value, value: Value) -> Value {
    let Value::String(text) = &value else {
        return value;
    };
    let trimmed = text.trim();
    match current {
        Value::Number(_) => {
            if trimmed.is_empty() {
                return value;
            }
            if let Ok(integer) = trimmed.parse::<i64>() {
                return json!(integer);
            }
            if let Ok(float) = trimmed.parse::<f64>()
                && let Some(number) = serde_json::Number::from_f64(float)
            {
                return Value::Number(number);
            }
            value
        }
        Value::Bool(_) => match trimmed {
            "1" | "true" | "on" => Value::Bool(true),
            "0" | "false" | "off" | "" => Value::Bool(false),
            _ => value,
        },
        _ => value,
    }
}

/// The members of the updates object, in order.
fn ordered_updates(updates: &Value) -> laravel::Result<Vec<(String, Value)>> {
    match updates {
        Value::Null => Ok(Vec::new()),
        Value::Array(list) if list.is_empty() => Ok(Vec::new()),
        Value::Object(map) => {
            if map.keys().any(String::is_empty) {
                return Err(LivewireManager::corrupt());
            }
            Ok(map.iter().map(|(key, value)| (key.clone(), value.clone())).collect())
        }
        _ => Err(LivewireManager::corrupt()),
    }
}

fn valid_tag(tag: &str) -> bool {
    tag.chars().next().is_some_and(|first| first.is_ascii_alphabetic())
        && tag
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
}

/// CRC-32 (IEEE), for the keys of children that name none.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_ieee_checksum() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn form_text_becomes_the_type_a_property_holds() {
        assert_eq!(coerce(&json!(0), json!("5")), json!(5));
        assert_eq!(coerce(&json!(0.5), json!("1.5")), json!(1.5));
        assert_eq!(coerce(&json!(false), json!("1")), json!(true));
        assert_eq!(coerce(&json!("a"), json!("5")), json!("5"));
    }

    #[test]
    fn updates_keep_their_order() {
        let updates = serde_json::from_str::<Value>(r#"{"b": 1, "a": 2}"#).unwrap();
        let ordered = ordered_updates(&updates).unwrap();
        let keys: Vec<&str> = ordered.iter().map(|(key, _)| key.as_str()).collect();
        assert_eq!(keys, ["b", "a"]);
    }
}
