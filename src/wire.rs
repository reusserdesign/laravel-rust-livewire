//! [`Wire`], what a component's actions and hooks use to talk to the browser: events, redirects,
//! JavaScript, validation errors, and rendering.

use std::collections::BTreeMap;

use laravel::routing::RouteHandler;
use laravel::session::Session;
use laravel::url::RouteParams;
use laravel::validation::{InvalidInput, Rules, Validate, ValidationError};
use serde::Serialize;
use serde_json::{Map, Value, json};

/// A component's identity and the effects its actions queue for the browser, as the methods of
/// Livewire's `Component` base class do in PHP: dispatched events, redirects, JavaScript to run,
/// and validation errors.
///
/// A component's methods receive it by taking a `&mut Wire` (or `&Wire`) parameter:
///
/// ```ignore
/// pub async fn save(&mut self, wire: &mut Wire) -> laravel::Result<()> {
///     wire.validate(self).await?;
///     wire.dispatch("post-created", json!({ "title": self.title }));
///     wire.redirect("/posts");
///     Ok(())
/// }
/// ```
#[derive(Debug, Default)]
pub struct Wire {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) mounting: bool,
    pub(crate) errors: InvalidInput,
    pub(crate) dispatches: Vec<Event>,
    pub(crate) js: Vec<Value>,
    pub(crate) redirect: Option<String>,
    pub(crate) redirect_navigate: bool,
    pub(crate) skip_render: bool,
    pub(crate) render_on_redirect: bool,
    pub(crate) session: Option<Session>,

    pub(crate) children: BTreeMap<String, Child>,
    pub(crate) previous_children: BTreeMap<String, Child>,
    pub(crate) parent: Option<(String, String)>,
    pub(crate) key_counter: usize,

    pub(crate) lazy_mounting: bool,
    pub(crate) lazy_hydrating: bool,
    pub(crate) lazy_loaded: bool,
    pub(crate) lazy_isolated: bool,
}

/// A child component the browser holds: its root tag and its ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Child {
    pub tag: String,
    pub id: String,
}

impl Wire {
    /// A wire for a component that isn't handling a request, such as one a unit test builds to
    /// call its methods directly.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: crate::new_id(),
            name: name.into(),
            ..Self::default()
        }
    }

    /// The component's ID, which the browser uses to address it.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The name the component is registered under.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the component is mounting, rather than handling an update from the browser.
    #[must_use]
    pub const fn is_mounting(&self) -> bool {
        self.mounting
    }

    /// Dispatches a browser event that other components, and Alpine, may listen for, as
    /// `$this->dispatch()` does. Parameters that serialize to an object are sent by name, a list
    /// in order, and `()` sends none:
    ///
    /// ```
    /// # let mut wire = livewire::Wire::new("posts.create");
    /// wire.dispatch("post-created", serde_json::json!({ "title": "Hello" }));
    /// wire.dispatch("refresh", ()).to("dashboard");
    /// ```
    ///
    /// Chain [`to`](Event::to), [`self_only`](Event::self_only), or [`to_ref`](Event::to_ref) on
    /// the returned event to choose who receives it.
    pub fn dispatch(&mut self, name: impl Into<String>, params: impl Serialize) -> &mut Event {
        let params = match serde_json::to_value(params).unwrap_or(Value::Null) {
            Value::Null => Value::Array(Vec::new()),
            value @ (Value::Array(_) | Value::Object(_)) => value,
            scalar => Value::Array(vec![scalar]),
        };
        self.dispatches.push(Event {
            name: name.into(),
            params,
            self_only: false,
            component: None,
            to_ref: None,
            el: None,
        });
        self.dispatches.last_mut().expect("an event was just pushed")
    }

    /// The events dispatched during this request.
    #[must_use]
    pub fn dispatched(&self) -> &[Event] {
        &self.dispatches
    }

    /// Runs a JavaScript expression in the browser after the update, as `$this->js()` does.
    /// `$wire` is in scope.
    pub fn js(&mut self, expression: impl Into<String>) {
        self.js_with(expression, ());
    }

    /// Runs a JavaScript expression with parameters, which it reads as `$wire` reads its own.
    pub fn js_with(&mut self, expression: impl Into<String>, params: impl Serialize) {
        let params = match serde_json::to_value(params).unwrap_or(Value::Null) {
            Value::Null => Value::Array(Vec::new()),
            Value::Array(values) => Value::Array(values),
            other => Value::Array(vec![other]),
        };
        self.js
            .push(json!({ "expression": expression.into(), "params": params }));
    }

    /// Sends the browser to `url` once the update finishes. Unless `LIVEWIRE_RENDER_ON_REDIRECT`
    /// is on, the component doesn't render again.
    pub fn redirect(&mut self, url: impl Into<String>) {
        self.redirect = Some(url.into());
        self.redirect_navigate = false;
        if !self.render_on_redirect {
            self.skip_render = true;
        }
    }

    /// Redirects like [`redirect`](Self::redirect), with `wire:navigate`'s page visit, as
    /// `redirect($url, navigate: true)`.
    pub fn redirect_navigate(&mut self, url: impl Into<String>) {
        self.redirect(url);
        self.redirect_navigate = true;
    }

    /// Redirects to the route that `handler` handles, as `redirectRoute()` does.
    ///
    /// # Errors
    ///
    /// Fails when the handler handles no route, or the parameters don't fit it.
    #[track_caller]
    pub fn redirect_route<H: RouteHandler<T>, T>(
        &mut self,
        handler: H,
        parameters: impl RouteParams,
    ) -> laravel::Result<()> {
        let url = laravel::url::route(handler, parameters)?;
        self.redirect(url);
        Ok(())
    }

    /// Redirects to the URL the session stored as intended, such as the page a guest tried to
    /// reach before logging in, or to `fallback`, as `redirectIntended()` does.
    pub fn redirect_intended(&mut self, fallback: impl Into<String>) {
        let intended = self
            .session
            .as_ref()
            .and_then(|session| session.pull::<String>("url.intended"))
            .filter(|url| !url.is_empty());
        self.redirect(intended.unwrap_or_else(|| fallback.into()));
    }

    /// The URL the component redirects to, if it does.
    #[must_use]
    pub fn redirected_to(&self) -> Option<&str> {
        self.redirect.as_deref()
    }

    /// Keeps the browser's HTML as it is after this update, as `$this->skipRender()` does.
    /// Properties still sync.
    pub fn skip_render(&mut self) {
        self.skip_render = true;
    }

    /// The session of the request, on routes in the `web` group.
    #[must_use]
    pub const fn session(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    /// The component's validation errors.
    #[must_use]
    pub const fn errors(&self) -> &InvalidInput {
        &self.errors
    }

    /// Whether `field` has a validation error.
    #[must_use]
    pub fn has_error(&self, field: &str) -> bool {
        self.errors
            .errors()
            .get(field)
            .is_some_and(|messages| !messages.is_empty())
    }

    /// Whether any field has a validation error.
    #[must_use]
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// The first validation error of `field`.
    #[must_use]
    pub fn first_error(&self, field: &str) -> Option<&str> {
        self.errors
            .errors()
            .get(field)
            .and_then(|messages| messages.first())
            .map(String::as_str)
    }

    /// Adds a validation error to `field`, as `addError()` does.
    pub fn add_error(&mut self, field: impl Into<String>, message: impl Into<String>) {
        self.errors.add(field, message);
    }

    /// Replaces the component's validation errors.
    pub fn set_errors(&mut self, errors: InvalidInput) {
        self.errors = errors;
    }

    /// Clears the validation errors of `fields`, or of every field when `fields` is empty, as
    /// `resetErrorBag()` does.
    pub fn reset_error_bag(&mut self, fields: &[&str]) {
        if fields.is_empty() {
            self.errors = InvalidInput::new();
            return;
        }
        let mut kept = InvalidInput::new();
        for (field, messages) in self.errors.errors() {
            if fields.contains(&field.as_str()) {
                continue;
            }
            for message in messages {
                kept.add(field.clone(), message.clone());
            }
        }
        self.errors = kept;
    }

    /// [`reset_error_bag`](Self::reset_error_bag), as `resetValidation()`.
    pub fn reset_validation(&mut self, fields: &[&str]) {
        self.reset_error_bag(fields);
    }

    /// Validates `component` against the rules its `#[derive(Validate)]` declares, as
    /// `$this->validate()` validates `#[Validate]` properties. On failure the errors become the
    /// component's, and the returned error, propagated with `?`, stops the action and renders
    /// the component with them.
    ///
    /// # Errors
    ///
    /// Fails with the field errors (a `422`), or with the error of a rule that couldn't run.
    pub async fn validate<T: Validate + Sync>(&mut self, component: &T) -> laravel::Result<()> {
        let result = component.validate().await;
        self.finish(result, None)
    }

    /// Validates one field of `component`, as `validateOnly()` does: it replaces that field's
    /// errors and keeps every other field's.
    ///
    /// # Errors
    ///
    /// Fails as [`validate`](Self::validate) does, for `field`'s errors alone.
    pub async fn validate_only<T: Validate + Sync>(&mut self, component: &T, field: &str) -> laravel::Result<()> {
        let result = component.validate().await;
        self.finish(result, Some(field))
    }

    /// Validates `component`'s properties against `rules`, as `$this->validate()` validates a
    /// component's `rules()`.
    ///
    /// # Errors
    ///
    /// Fails as [`validate`](Self::validate) does.
    pub async fn validate_rules(&mut self, component: &impl Serialize, rules: &Rules) -> laravel::Result<()> {
        let input = crate::state::plain_object(component)?;
        let result = rules.validate(&input).await;
        self.finish(result, None)
    }

    /// Validates one field of `component` against `rules`, as `validateOnly()` does.
    ///
    /// # Errors
    ///
    /// Fails as [`validate_only`](Self::validate_only) does.
    pub async fn validate_only_rules(
        &mut self,
        component: &impl Serialize,
        rules: &Rules,
        field: &str,
    ) -> laravel::Result<()> {
        let input = crate::state::plain_object(component)?;
        let result = rules.validate(&input).await;
        self.finish(result, Some(field))
    }

    fn finish(&mut self, result: Result<(), ValidationError>, only: Option<&str>) -> laravel::Result<()> {
        let failed = match result {
            Ok(()) => InvalidInput::new(),
            Err(ValidationError::Invalid(errors)) => errors,
            Err(ValidationError::Failed(error)) => return Err(error),
        };
        let Some(field) = only else {
            self.errors = failed.clone();
            return if failed.is_empty() { Ok(()) } else { Err(failed.into()) };
        };

        self.reset_error_bag(&[field]);
        let nested = format!("{field}.");
        let mut own = InvalidInput::new();
        for (name, messages) in failed.errors() {
            if name == field || name.starts_with(&nested) {
                for message in messages {
                    own.add(name.clone(), message.clone());
                    self.errors.add(name.clone(), message.clone());
                }
            }
        }
        if own.is_empty() { Ok(()) } else { Err(own.into()) }
    }

    /// The memo's errors: each field's messages, for the snapshot.
    pub(crate) fn errors_memo(&self, properties: &Map<String, Value>) -> Map<String, Value> {
        let mut memo = Map::new();
        for (field, messages) in self.errors.errors() {
            let first = field.split('.').next().unwrap_or_default();
            if !properties.contains_key(first) {
                continue;
            }
            memo.insert(field.clone(), json!(messages));
        }
        memo
    }
}

/// A browser event a component dispatched. By default every component on the page that listens
/// for it receives it, and so does `window`, where Alpine listens with `x-on:name.window`.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    name: String,
    params: Value,
    self_only: bool,
    component: Option<String>,
    to_ref: Option<String>,
    el: Option<String>,
}

impl Event {
    /// The event's name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The event's parameters: a list, or an object of named ones.
    #[must_use]
    pub const fn params(&self) -> &Value {
        &self.params
    }

    /// Sends the event only to the component that dispatched it, as `->self()`.
    pub fn self_only(&mut self) -> &mut Self {
        self.self_only = true;
        self
    }

    /// Sends the event only to components registered as `name`, as `->to()`.
    pub fn to(&mut self, name: impl Into<String>) -> &mut Self {
        self.component = Some(name.into());
        self
    }

    /// Sends the event only to the child component with `wire:ref="name"`, as `->ref()`.
    pub fn to_ref(&mut self, name: impl Into<String>) -> &mut Self {
        self.to_ref = Some(name.into());
        self
    }

    /// Sends the event only to the elements a CSS selector matches, as `->el()`.
    pub fn el(&mut self, selector: impl Into<String>) -> &mut Self {
        self.el = Some(selector.into());
        self
    }

    /// Whether the event goes only to the component that dispatched it.
    #[must_use]
    pub const fn is_self_only(&self) -> bool {
        self.self_only
    }

    /// The component name the event goes to, if it names one.
    #[must_use]
    pub fn component(&self) -> Option<&str> {
        self.component.as_deref()
    }

    /// The event as the `dispatches` effect carries it.
    pub(crate) fn serialize(&self) -> Value {
        let mut out = Map::new();
        out.insert("name".into(), Value::String(self.name.clone()));
        out.insert("params".into(), self.params.clone());
        if self.self_only {
            out.insert("self".into(), Value::Bool(true));
        }
        if let Some(component) = &self.component {
            out.insert("component".into(), Value::String(component.clone()));
        }
        if let Some(name) = &self.to_ref {
            out.insert("ref".into(), Value::String(name.clone()));
        }
        if let Some(selector) = &self.el {
            out.insert("el".into(), Value::String(selector.clone()));
        }
        Value::Object(out)
    }
}
