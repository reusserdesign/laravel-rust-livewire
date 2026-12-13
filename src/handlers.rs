//! The update endpoint, full-page components, and the endpoint `livewire::testing` mounts
//! components through.

use laravel::container::Inject;
use laravel::http::{Json, Redirect, Request, Response, StatusCode, header};
use laravel::routing::{Route, Router};
use laravel::view::Html;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::lifecycle::ComponentPayload;
use crate::manager::LivewireManager;
use crate::snapshot::PayloadLimit;

#[derive(Debug, Deserialize)]
struct UpdateRequest {
    #[serde(default)]
    components: Vec<ComponentPayload>,
}

fn not_found() -> laravel::Error {
    laravel::abort(StatusCode::NOT_FOUND)
}

/// `POST {prefix}/update`: updates each component the browser sent and returns their new
/// snapshots and effects, as `HandleRequests::handleUpdate` does. livewire.js always sends the
/// `X-Livewire` header and a JSON body; a request without them gets a `404`, so a scanner gets no
/// sign that the endpoint exists.
pub async fn update(manager: Inject<LivewireManager>, mut request: Request) -> laravel::Result<Response> {
    let is_json = request
        .header(header::CONTENT_TYPE)
        .is_some_and(|value| value.to_ascii_lowercase().contains("json"));
    if request.header("x-livewire").is_none() || !is_json {
        return Err(not_found());
    }
    let max = manager.0.config.payload.max_size;
    let declared = request
        .header(header::CONTENT_LENGTH)
        .and_then(|value| value.parse::<usize>().ok());
    if max > 0 && declared.is_some_and(|length| length > max) {
        return Err(too_large(declared.unwrap_or_default(), max));
    }
    request.load_input().await?;
    let body = request.content().cloned().unwrap_or_default();
    if max > 0 && body.len() > max {
        return Err(too_large(body.len(), max));
    }

    let payload: UpdateRequest = serde_json::from_slice(&body).map_err(|_| not_found())?;
    if payload.components.is_empty() || payload.components.iter().any(|component| component.snapshot.is_empty()) {
        return Err(not_found());
    }
    let max_components = manager.0.config.payload.max_components;
    if max_components > 0 && payload.components.len() > max_components {
        return Err(PayloadLimit {
            limit: "number of components",
            actual: payload.components.len(),
            max: max_components,
        }
        .into());
    }

    let mut responses = Vec::with_capacity(payload.components.len());
    for component in payload.components {
        responses.push(manager.update(&request, component).await?);
    }

    Ok(Response::new(Json(json!({ "components": responses, "assets": [] }))))
}

fn too_large(actual: usize, max: usize) -> laravel::Error {
    laravel::abort_with(
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("livewire: the request's payload size ({actual}) exceeds the limit of {max}"),
    )
}

#[derive(Debug, Deserialize)]
struct TestMount {
    name: String,
    #[serde(default)]
    params: Map<String, Value>,
}

/// `POST {prefix}/testing/mount`: mounts a component for `livewire::testing`, in the `testing`
/// environment only, and returns what the browser would receive.
pub async fn testing_mount(manager: Inject<LivewireManager>, mut request: Request) -> laravel::Result<Response> {
    request.load_input().await?;
    let body = request.content().cloned().unwrap_or_default();
    let mount: TestMount = serde_json::from_slice(&body)
        .map_err(|error| laravel::abort_with(StatusCode::BAD_REQUEST, error.to_string()))?;
    let mounted = manager
        .mount_component(&request, &mount.name, mount.params, None, None)
        .await?;
    let snapshot: Value = serde_json::from_str(&mounted.snapshot.encode()).unwrap_or(Value::Null);
    Ok(Response::new(Json(json!({
        "html": mounted.html,
        "snapshot": snapshot,
        "effects": mounted.effects,
    }))))
}

/// Registers a full-page component at `uri`, as `Route::livewire()` does. The route's
/// parameters are the component's mount parameters:
///
/// ```ignore
/// livewire::route(route, "/posts/{post}", "posts.show");
/// ```
pub fn route<'r>(router: &'r mut Router, uri: &str, name: &str) -> &'r mut Route {
    let name = name.to_owned();
    router.get(uri, move |manager: Inject<LivewireManager>, request: Request| {
        let name = name.clone();
        async move { manager.page(&request, &name).await }
    })
}

impl LivewireManager {
    /// Renders the component registered as `name` as a full page, inside its layout, with the
    /// route's parameters as its mount parameters.
    ///
    /// # Errors
    ///
    /// Fails as [`mount`](Self::mount) does, or when the layout fails to render.
    pub async fn page(&self, request: &Request, name: &str) -> laravel::Result<Response> {
        let mut params = Map::new();
        if let Some(route) = request.current_route() {
            for parameter in route_parameters(route.uri()) {
                if let Some(value) = request.route(&parameter) {
                    params.insert(parameter, Value::String(value.to_owned()));
                }
            }
        }

        let mounted = self.mount_component(request, name, params, None, None).await?;
        if let Some(url) = mounted.redirect {
            return Ok(Response::new(Redirect::to(url)));
        }

        let mut layout = mounted.layout.unwrap_or_else(|| self.0.config.layout.clone());
        if layout.is_empty() || !laravel::view::exists(&layout) {
            layout = "livewire::layout".to_owned();
        }
        let view =
            laravel::view::view(layout, json!({ "title": mounted.title })).with_html("slot", Html::raw(mounted.html));
        Ok(Response::new(view))
    }
}

/// The names of a route URI's parameters, such as `post` in `/posts/{post}` and `slug` in
/// `/posts/{post:slug}`.
fn route_parameters(uri: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = uri;
    while let Some(start) = rest.find('{') {
        let Some(end) = rest[start..].find('}') else { break };
        let inner = &rest[start + 1..start + end];
        let name = inner.trim_start_matches('*').trim_end_matches('?');
        let name = name.split(':').next().unwrap_or_default();
        if !name.is_empty() {
            names.push(name.to_owned());
        }
        rest = &rest[start + end + 1..];
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_parameters_are_named() {
        assert_eq!(
            route_parameters("/posts/{post}/comments/{comment?}"),
            ["post", "comment"]
        );
        assert_eq!(route_parameters("/files/{*path}"), ["path"]);
        assert_eq!(route_parameters("/posts/{post:slug}"), ["post"]);
        assert!(route_parameters("/counter").is_empty());
    }
}
