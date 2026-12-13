//! Testing components, after `Livewire::test()`: [`test`] mounts a component and returns a
//! [`Testable`] that drives it over the real endpoints and wire protocol.
//!
//! ```ignore
//! #[laravel::test(app = create)]
//! async fn creating_a_post(app: Application) {
//!     let mut post = livewire::testing::test(&app, "posts.create").await;
//!
//!     post.call("save").await.assert_has_errors(&["title"]);
//!     post.set("title", "Hello").await.call("save").await;
//!     post.assert_has_no_errors()
//!         .assert_dispatched("post-created")
//!         .assert_redirect("/posts");
//! }
//! ```
//!
//! Enable the `testing` feature in your dev-dependencies to use it.

use laravel::Application;
use laravel::http::StatusCode;
use laravel::http::client::Attachment;
use laravel::testing::{MakesHttpRequests, TestResponse};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::Params;

/// Mounts the component registered as `name` and returns a [`Testable`] for it.
///
/// # Panics
///
/// Panics when the component fails to mount.
pub async fn test<'a>(app: &'a Application, name: &str) -> Testable<'a> {
    test_with(app, name, Params::new()).await
}

/// Mounts the component registered as `name` with mount parameters.
///
/// # Panics
///
/// Panics when the component fails to mount.
pub async fn test_with<'a>(app: &'a Application, name: &str, params: Params) -> Testable<'a> {
    let manager = manager_of(app).await;
    let uri = format!("{}/testing/mount", manager.config().prefix);
    let response = app
        .post(&uri)
        .header("sec-fetch-site", "same-origin")
        .json(json!({ "name": name, "params": params.0 }))
        .await;
    if !response.status().is_success() {
        panic!(
            "mounting `{name}` failed with {}: {}",
            response.status(),
            response.text()
        );
    }
    let body = response.json();
    let snapshot = body["snapshot"].clone();
    Testable {
        app,
        prefix: manager.config().prefix.clone(),
        name: name.to_owned(),
        html: body["html"].as_str().unwrap_or_default().to_owned(),
        snapshot_raw: snapshot.to_string(),
        snapshot,
        effects: body["effects"].clone(),
        last: Some(response),
        status: StatusCode::OK,
        checked: true,
    }
}

async fn manager_of(app: &Application) -> crate::LivewireManager {
    app.scope(async || crate::manager().await)
        .await
        .expect("the application registers the Livewire provider")
}

/// A mounted component under test. Its steps send the requests livewire.js would send, and its
/// assertions read the response, the snapshot, and the effects.
///
/// A step whose request fails, such as an action that returns an error, keeps the component as
/// it was; assert the status with [`assert_status`](Self::assert_status). An unchecked failure
/// panics at the next step.
pub struct Testable<'a> {
    app: &'a Application,
    prefix: String,
    name: String,
    html: String,
    snapshot: Value,
    snapshot_raw: String,
    effects: Value,
    last: Option<TestResponse>,
    status: StatusCode,
    checked: bool,
}

impl std::fmt::Debug for Testable<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Testable")
            .field("name", &self.name)
            .field("snapshot", &self.snapshot)
            .field("effects", &self.effects)
            .finish_non_exhaustive()
    }
}

impl Testable<'_> {
    /// Sets a property, as `wire:model` does.
    pub async fn set(&mut self, property: &str, value: impl Serialize) -> &mut Self {
        let mut updates = Map::new();
        updates.insert(property.to_owned(), json!(value));
        self.send(Value::Object(updates), Vec::new()).await
    }

    /// Sets several properties in one update, from an object of paths and values.
    pub async fn set_many(&mut self, values: impl Serialize) -> &mut Self {
        self.send(json!(values), Vec::new()).await
    }

    /// Flips a boolean property, as `$toggle` does.
    pub async fn toggle(&mut self, property: &str) -> &mut Self {
        self.send(json!({}), vec![call("$toggle", vec![json!(property)])]).await
    }

    /// Calls an action without arguments, as `wire:click="save"` does.
    pub async fn call(&mut self, method: &str) -> &mut Self {
        self.send(json!({}), vec![call(method, Vec::new())]).await
    }

    /// Calls an action with arguments, as `wire:click="add(5)"` does.
    pub async fn call_with(&mut self, method: &str, args: impl Serialize) -> &mut Self {
        let args = match json!(args) {
            Value::Array(args) => args,
            Value::Null => Vec::new(),
            other => vec![other],
        };
        self.send(json!({}), vec![call(method, args)]).await
    }

    /// Renders the component again, as `$refresh` does.
    pub async fn refresh(&mut self) -> &mut Self {
        self.send(json!({}), vec![call("$refresh", Vec::new())]).await
    }

    /// Dispatches an event to the component, as another component's `dispatch` would reach its
    /// listener.
    pub async fn dispatch(&mut self, event: &str, params: impl Serialize) -> &mut Self {
        let params = match json!(params) {
            Value::Null => json!([]),
            value @ (Value::Array(_) | Value::Object(_)) => value,
            other => json!([other]),
        };
        self.send(json!({}), vec![call("__dispatch", vec![json!(event), params])])
            .await
    }

    /// Uploads files to a property, as `wire:model` on a file input does: it asks for a signed
    /// URL, posts the files to it, and finishes the upload.
    pub async fn upload(&mut self, property: &str, files: Vec<Attachment>) -> &mut Self {
        let multiple = files.len() > 1 || self.get(property).is_array();
        self.send(
            json!({}),
            vec![call("_startUpload", vec![json!(property), json!([]), json!(multiple)])],
        )
        .await;
        let url = self
            .dispatches()
            .into_iter()
            .find(|event| event["name"] == "upload:generatedSignedUrl")
            .and_then(|event| event["params"]["url"].as_str().map(str::to_owned));
        let Some(url) = url else {
            panic!("`_startUpload` on `{}` didn't dispatch a signed URL", self.name);
        };
        let path = url.find("://").map_or(url.as_str(), |scheme| {
            let rest = &url[scheme + 3..];
            rest.find('/').map_or("/", |slash| &rest[slash..])
        });
        let mut request = self
            .app
            .post(path)
            .header("sec-fetch-site", "same-origin")
            .header("accept", "application/json");
        for file in files {
            request = request.attach("files[]", file);
        }
        let response = request.await;
        if !response.status().is_success() {
            let errors = response.text();
            self.send(
                json!({}),
                vec![call(
                    "_uploadErrored",
                    vec![json!(property), json!(errors), json!(multiple)],
                )],
            )
            .await;
            return self;
        }
        let paths = response.json()["paths"].clone();
        self.send(
            json!({}),
            vec![call("_finishUpload", vec![json!(property), paths, json!(multiple)])],
        )
        .await
    }

    async fn send(&mut self, updates: Value, calls: Vec<Value>) -> &mut Self {
        if !self.checked {
            panic!(
                "a step on `{}` failed with {}, and no assertion checked it",
                self.name, self.status
            );
        }
        let body = json!({
            "components": [{ "snapshot": self.snapshot_raw, "updates": updates, "calls": calls }],
        });
        let mut request = self
            .app
            .post(format!("{}/update", self.prefix))
            .header("x-livewire", "1")
            .header("sec-fetch-site", "same-origin")
            .json(body);
        if let Some(last) = &self.last {
            request = request.with_cookies_from(last);
        }
        let response = request.await;
        self.status = response.status();
        if response.status().is_success() {
            let payload = response.json();
            let component = &payload["components"][0];
            self.snapshot_raw = component["snapshot"].as_str().unwrap_or_default().to_owned();
            self.snapshot = serde_json::from_str(&self.snapshot_raw).unwrap_or(Value::Null);
            self.effects = component["effects"].clone();
            if let Some(html) = self.effects["html"].as_str() {
                self.html = html.to_owned();
            }
            self.checked = true;
        } else {
            self.effects = Value::Null;
            self.checked = false;
        }
        self.last = Some(response);
        self
    }

    /// The component's current HTML.
    #[must_use]
    pub fn html(&self) -> &str {
        &self.html
    }

    /// The component's ID.
    #[must_use]
    pub fn id(&self) -> &str {
        self.snapshot["memo"]["id"].as_str().unwrap_or_default()
    }

    /// A property's value, with dots for nested paths, as the browser sees it.
    #[must_use]
    pub fn get(&self, property: &str) -> Value {
        let data = crate::state::strip(&self.snapshot["data"]);
        let segments: Vec<&str> = property.split('.').collect();
        crate::state::get_path(&data, &segments).cloned().unwrap_or(Value::Null)
    }

    /// The effects of the last step, such as `dispatches`, `redirect`, and `returns`.
    #[must_use]
    pub const fn effects(&self) -> &Value {
        &self.effects
    }

    /// The last response.
    #[must_use]
    pub const fn response(&self) -> Option<&TestResponse> {
        self.last.as_ref()
    }

    fn dispatches(&self) -> Vec<Value> {
        self.effects["dispatches"].as_array().cloned().unwrap_or_default()
    }

    fn errors(&self) -> Map<String, Value> {
        self.snapshot["memo"]["errors"].as_object().cloned().unwrap_or_default()
    }

    /// Asserts the last step's response status, and marks a failed step as checked.
    #[track_caller]
    pub fn assert_status(&mut self, status: u16) -> &mut Self {
        assert_eq!(
            self.status.as_u16(),
            status,
            "expected `{}` to respond with {status}, got {}: {}",
            self.name,
            self.status,
            self.last.as_ref().map(TestResponse::text).unwrap_or_default()
        );
        self.checked = true;
        self
    }

    /// Asserts the last step was forbidden.
    #[track_caller]
    pub fn assert_forbidden(&mut self) -> &mut Self {
        self.assert_status(403)
    }

    /// Asserts the last step was unauthorized.
    #[track_caller]
    pub fn assert_unauthorized(&mut self) -> &mut Self {
        self.assert_status(401)
    }

    /// Asserts the last step wasn't found.
    #[track_caller]
    pub fn assert_not_found(&mut self) -> &mut Self {
        self.assert_status(404)
    }

    /// Asserts the HTML contains `text`, escaped as a view escapes it.
    #[track_caller]
    pub fn assert_see(&mut self, text: &str) -> &mut Self {
        let escaped = crate::render::escape(text);
        assert!(
            self.html.contains(&escaped),
            "expected `{}` to show `{text}`:\n{}",
            self.name,
            self.html
        );
        self
    }

    /// Asserts the HTML doesn't contain `text`.
    #[track_caller]
    pub fn assert_dont_see(&mut self, text: &str) -> &mut Self {
        let escaped = crate::render::escape(text);
        assert!(
            !self.html.contains(&escaped),
            "expected `{}` not to show `{text}`:\n{}",
            self.name,
            self.html
        );
        self
    }

    /// Asserts the HTML contains `markup` as it is.
    #[track_caller]
    pub fn assert_see_html(&mut self, markup: &str) -> &mut Self {
        assert!(
            self.html.contains(markup),
            "expected `{}` to contain `{markup}`:\n{}",
            self.name,
            self.html
        );
        self
    }

    /// Asserts the HTML contains `texts` in order.
    #[track_caller]
    pub fn assert_see_in_order(&mut self, texts: &[&str]) -> &mut Self {
        let mut from = 0;
        for text in texts {
            let escaped = crate::render::escape(text);
            match self.html[from..].find(&escaped) {
                Some(at) => from += at + escaped.len(),
                None => panic!(
                    "expected `{}` to show `{text}` after what came before:\n{}",
                    self.name, self.html
                ),
            }
        }
        self
    }

    /// Asserts a property's value.
    #[track_caller]
    pub fn assert_set(&mut self, property: &str, expected: impl Serialize) -> &mut Self {
        let expected = json!(expected);
        let actual = self.get(property);
        assert!(
            same(&actual, &expected),
            "expected `{}`.{property} to be {expected}, got {actual}",
            self.name
        );
        self
    }

    /// Asserts a property doesn't have a value.
    #[track_caller]
    pub fn assert_not_set(&mut self, property: &str, unexpected: impl Serialize) -> &mut Self {
        let unexpected = json!(unexpected);
        let actual = self.get(property);
        assert!(
            !same(&actual, &unexpected),
            "expected `{}`.{property} not to be {unexpected}",
            self.name
        );
        self
    }

    /// Asserts how many items a list or object property holds.
    #[track_caller]
    pub fn assert_count(&mut self, property: &str, count: usize) -> &mut Self {
        let actual = match self.get(property) {
            Value::Array(list) => list.len(),
            Value::Object(map) => map.len(),
            other => panic!("expected `{}`.{property} to be a list, got {other}", self.name),
        };
        assert_eq!(
            actual, count,
            "expected `{}`.{property} to hold {count} items",
            self.name
        );
        self
    }

    /// Asserts the last step dispatched an event.
    #[track_caller]
    pub fn assert_dispatched(&mut self, event: &str) -> &mut Self {
        assert!(
            self.dispatches().iter().any(|dispatched| dispatched["name"] == event),
            "expected `{}` to dispatch `{event}`, got {:?}",
            self.name,
            self.dispatches()
        );
        self
    }

    /// Asserts the last step dispatched an event with these parameters.
    #[track_caller]
    pub fn assert_dispatched_with(&mut self, event: &str, params: impl Serialize) -> &mut Self {
        let params = json!(params);
        assert!(
            self.dispatches()
                .iter()
                .any(|dispatched| dispatched["name"] == event && same(&dispatched["params"], &params)),
            "expected `{}` to dispatch `{event}` with {params}, got {:?}",
            self.name,
            self.dispatches()
        );
        self
    }

    /// Asserts the last step dispatched an event to the components registered as `component`.
    #[track_caller]
    pub fn assert_dispatched_to(&mut self, component: &str, event: &str) -> &mut Self {
        assert!(
            self.dispatches()
                .iter()
                .any(|dispatched| dispatched["name"] == event && dispatched["component"] == component),
            "expected `{}` to dispatch `{event}` to `{component}`, got {:?}",
            self.name,
            self.dispatches()
        );
        self
    }

    /// Asserts the last step didn't dispatch an event.
    #[track_caller]
    pub fn assert_not_dispatched(&mut self, event: &str) -> &mut Self {
        assert!(
            !self.dispatches().iter().any(|dispatched| dispatched["name"] == event),
            "expected `{}` not to dispatch `{event}`",
            self.name
        );
        self
    }

    /// Asserts the component redirects to `url`.
    #[track_caller]
    pub fn assert_redirect(&mut self, url: &str) -> &mut Self {
        let actual = self.effects["redirect"].as_str().unwrap_or_default();
        assert!(
            actual == url || actual.ends_with(url),
            "expected `{}` to redirect to `{url}`, got `{actual}`",
            self.name
        );
        self
    }

    /// Asserts the component doesn't redirect.
    #[track_caller]
    pub fn assert_no_redirect(&mut self) -> &mut Self {
        assert!(
            self.effects["redirect"].is_null(),
            "expected `{}` not to redirect, got {}",
            self.name,
            self.effects["redirect"]
        );
        self
    }

    /// Asserts every field in `fields` has a validation error.
    #[track_caller]
    pub fn assert_has_errors(&mut self, fields: &[&str]) -> &mut Self {
        let errors = self.errors();
        assert!(!errors.is_empty(), "expected `{}` to have validation errors", self.name);
        for field in fields {
            assert!(
                errors.contains_key(*field),
                "expected `{}` to have an error on `{field}`, got {:?}",
                self.name,
                errors.keys().collect::<Vec<_>>()
            );
        }
        self
    }

    /// Asserts a field has a validation error with this message.
    #[track_caller]
    pub fn assert_has_error_message(&mut self, field: &str, message: &str) -> &mut Self {
        let errors = self.errors();
        let messages = errors.get(field).and_then(Value::as_array).cloned().unwrap_or_default();
        assert!(
            messages.iter().any(|candidate| candidate == message),
            "expected `{}` to have the error `{message}` on `{field}`, got {messages:?}",
            self.name
        );
        self
    }

    /// Asserts the component has no validation errors.
    #[track_caller]
    pub fn assert_has_no_errors(&mut self) -> &mut Self {
        let errors = self.errors();
        assert!(
            errors.is_empty(),
            "expected `{}` to have no validation errors, got {errors:?}",
            self.name
        );
        self
    }

    /// Asserts the last action returned `expected`.
    #[track_caller]
    pub fn assert_returned(&mut self, expected: impl Serialize) -> &mut Self {
        let expected = json!(expected);
        let actual = self.effects["returns"]
            .as_array()
            .and_then(|returns| returns.last())
            .cloned();
        assert!(
            actual.as_ref().is_some_and(|actual| same(actual, &expected)),
            "expected `{}` to return {expected}, got {actual:?}",
            self.name
        );
        self
    }

    /// Asserts the last step ran a JavaScript expression in the browser.
    #[track_caller]
    pub fn assert_js(&mut self, expression: &str) -> &mut Self {
        let ran = self.effects["xjs"]
            .as_array()
            .is_some_and(|calls| calls.iter().any(|call| call["expression"] == expression));
        assert!(
            ran,
            "expected `{}` to run `{expression}`, got {}",
            self.name, self.effects["xjs"]
        );
        self
    }
}

fn call(method: &str, params: Vec<Value>) -> Value {
    json!({ "method": method, "params": params, "metadata": {} })
}

/// Whether two JSON values are equal, comparing numbers by value.
fn same(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| same(value, other)))
        }
        _ => actual == expected,
    }
}
