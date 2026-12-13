//! livewire.js, its styles, and the middleware that adds them to pages and mounts the components
//! a page's view asked for.

use laravel::axum::body::Body;
use laravel::axum::http::{Request as HttpRequest, Response as HttpResponse};
use laravel::container::Inject;
use laravel::http::{Middleware, Next, Request, Response, StatusCode, header};

use crate::manager::LivewireManager;
use crate::render::escape;

/// livewire.js, as Livewire's PHP package ships it in `dist/`: the official client, unchanged,
/// under its MIT license in `dist/LICENSE.md`.
const LIVEWIRE_JS: &str = include_str!("../dist/livewire.js");
const LIVEWIRE_MIN_JS: &str = include_str!("../dist/livewire.min.js");
const LIVEWIRE_CSP_JS: &str = include_str!("../dist/livewire.csp.js");
const LIVEWIRE_CSP_MIN_JS: &str = include_str!("../dist/livewire.csp.min.js");
const LIVEWIRE_MIN_JS_MAP: &str = include_str!("../dist/livewire.min.js.map");
const LIVEWIRE_CSP_MIN_JS_MAP: &str = include_str!("../dist/livewire.csp.min.js.map");
const MANIFEST: &str = include_str!("../dist/manifest.json");

/// The build hash from `dist/manifest.json`, which versions the script's URL.
pub(crate) fn asset_version() -> String {
    serde_json::from_str::<serde_json::Value>(MANIFEST)
        .ok()
        .and_then(|manifest| manifest.get("/livewire.js")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| "dev".to_owned())
}

impl LivewireManager {
    /// The build to serve: minified unless `APP_DEBUG` is on, and CSP-safe when
    /// `LIVEWIRE_CSP_SAFE` is on.
    fn script(&self) -> (&'static str, &'static str) {
        match (self.0.config.csp_safe, self.0.debug) {
            (true, true) => ("livewire.csp.js", LIVEWIRE_CSP_JS),
            (true, false) => ("livewire.csp.min.js", LIVEWIRE_CSP_MIN_JS),
            (false, true) => ("livewire.js", LIVEWIRE_JS),
            (false, false) => ("livewire.min.js", LIVEWIRE_MIN_JS),
        }
    }

    /// The URL of livewire.js, with its build hash for cache busting.
    #[must_use]
    pub fn script_url(&self) -> String {
        let url = self.0.config.asset_url.clone().unwrap_or_else(|| {
            let file = if self.0.debug { "livewire.js" } else { "livewire.min.js" };
            format!("{}/{file}", self.0.config.prefix)
        });
        let url = url.trim_end_matches('/');
        let separator = if url.contains('?') { '&' } else { '?' };
        let mut version = self.0.asset_hash.clone();
        if self.0.config.csp_safe {
            version.push_str("-csp");
        }
        format!("{url}{separator}id={version}")
    }

    /// The path of the update endpoint.
    #[must_use]
    pub fn update_uri(&self) -> String {
        format!("{}/update", self.0.config.prefix)
    }

    /// Livewire's styles, as `@livewireStyles`.
    #[must_use]
    pub fn styles(&self) -> String {
        let color = escape(&self.0.config.progress_bar_color);
        [
            "<!-- Livewire Styles --><style>",
            r"[wire\:loading][wire\:loading], [wire\:loading\.delay][wire\:loading\.delay], [wire\:loading\.list-item][wire\:loading\.list-item], [wire\:loading\.inline-block][wire\:loading\.inline-block], [wire\:loading\.inline][wire\:loading\.inline], [wire\:loading\.block][wire\:loading\.block], [wire\:loading\.flex][wire\:loading\.flex], [wire\:loading\.table][wire\:loading\.table], [wire\:loading\.grid][wire\:loading\.grid], [wire\:loading\.inline-flex][wire\:loading\.inline-flex] {display: none;}",
            r"[wire\:loading\.delay\.none][wire\:loading\.delay\.none], [wire\:loading\.delay\.shortest][wire\:loading\.delay\.shortest], [wire\:loading\.delay\.shorter][wire\:loading\.delay\.shorter], [wire\:loading\.delay\.short][wire\:loading\.delay\.short], [wire\:loading\.delay\.default][wire\:loading\.delay\.default], [wire\:loading\.delay\.long][wire\:loading\.delay\.long], [wire\:loading\.delay\.longer][wire\:loading\.delay\.longer], [wire\:loading\.delay\.longest][wire\:loading\.delay\.longest] {display: none;}",
            r"[wire\:offline][wire\:offline] {display: none;}",
            r"[wire\:dirty]:not(textarea):not(input):not(select) {display: none;}",
            &format!(":root {{--livewire-progress-bar-color: {color};}}"),
            r#"[x-cloak="x-cloak"], [x-cloak=""] {display: none !important;}"#,
            r#"[wire\:cloak="wire:cloak"], [wire\:cloak=""] {display: none !important;}"#,
            "dialog#livewire-error::backdrop {background-color: rgba(0, 0, 0, .6);}",
            "</style>",
        ]
        .concat()
    }

    /// The script tag that loads livewire.js, as `@livewireScripts`. `csrf` is the session's
    /// CSRF token, which the client sends with every update.
    #[must_use]
    pub fn scripts(&self, csrf: &str) -> String {
        let progress = if self.0.config.show_progress_bar {
            ""
        } else {
            " data-no-progress-bar"
        };
        let label = if self.0.debug {
            "<!-- Livewire Scripts -->\n"
        } else {
            ""
        };
        let nonce = laravel::view::csp_nonce()
            .map(|nonce| format!(r#" nonce="{}""#, escape(&nonce)))
            .unwrap_or_default();
        format!(
            r#"{label}<script src="{src}"{nonce}{progress} data-csrf="{csrf}" data-module-url="{module}" data-update-uri="{update}"></script>"#,
            src = escape(&self.script_url()),
            csrf = escape(csrf),
            module = escape(&self.0.config.prefix),
            update = escape(&self.update_uri()),
        )
    }

    /// The configuration script for applications that bundle livewire.js themselves, as
    /// `@livewireScriptConfig`.
    #[must_use]
    pub fn script_config(&self, csrf: &str) -> String {
        let progress = if self.0.config.show_progress_bar {
            ""
        } else {
            "data-no-progress-bar"
        };
        let nonce = laravel::view::csp_nonce().unwrap_or_default();
        let config = serde_json::json!({
            "csrf": csrf,
            "uri": self.update_uri(),
            "moduleUrl": self.0.config.prefix,
            "progressBar": progress,
            "nonce": nonce,
        });
        let nonce_attribute = if nonce.is_empty() {
            String::new()
        } else {
            format!(r#" nonce="{}""#, escape(&nonce))
        };
        format!(
            r#"<script{nonce_attribute} data-navigate-once="true">window.livewireScriptConfig = {config};</script>"#
        )
    }

    fn serve(&self, request: &Request, name: &str, body: &'static str, content_type: &'static str) -> Response {
        let etag = format!("\"{}-{name}\"", self.0.asset_hash);
        if request.header(header::IF_NONE_MATCH) == Some(etag.as_str()) {
            return Response::new(()).with_status(StatusCode::NOT_MODIFIED);
        }
        let cache = if request
            .uri()
            .query()
            .is_some_and(|query| query.split('&').any(|pair| pair.starts_with("id=")))
        {
            "public, max-age=31536000"
        } else {
            "public, max-age=3600"
        };
        Response::new(body)
            .with_header(header::CONTENT_TYPE, content_type)
            .with_header(header::ETAG, etag)
            .with_header(header::CACHE_CONTROL, cache)
    }
}

const JAVASCRIPT: &str = "application/javascript; charset=utf-8";

/// `GET {prefix}/livewire.js`: livewire.js, minified unless `APP_DEBUG` is on.
pub async fn script(manager: Inject<LivewireManager>, request: Request) -> Response {
    let (name, body) = manager.script();
    manager.serve(&request, name, body, JAVASCRIPT)
}

/// `GET {prefix}/livewire.min.js`: the same script, at the path production pages load.
pub async fn script_min(manager: Inject<LivewireManager>, request: Request) -> Response {
    let (name, body) = manager.script();
    manager.serve(&request, name, body, JAVASCRIPT)
}

/// `GET {prefix}/livewire.min.js.map`: the minified script's source map.
pub async fn source_map(manager: Inject<LivewireManager>, request: Request) -> Response {
    manager.serve(&request, "livewire.min.js.map", LIVEWIRE_MIN_JS_MAP, "application/json")
}

/// `GET {prefix}/livewire.csp.min.js.map`: the CSP-safe script's source map.
pub async fn csp_source_map(manager: Inject<LivewireManager>, request: Request) -> Response {
    manager.serve(
        &request,
        "livewire.csp.min.js.map",
        LIVEWIRE_CSP_MIN_JS_MAP,
        "application/json",
    )
}

/// The `web` middleware that mounts the components a page's view asked for with
/// `livewire(..)`, and adds Livewire's styles and script to HTML pages that render a component,
/// as `inject_assets` does. The provider adds it to the `web` group.
#[derive(Debug, Clone)]
pub struct LivewireMiddleware {
    pub(crate) manager: LivewireManager,
}

impl Middleware for LivewireMiddleware {
    async fn handle(&self, request: Request, next: Next) -> laravel::Result<Response> {
        if request.header("x-livewire").is_some() {
            return Ok(next.run(request).await);
        }
        let (parts, body) = request.into_http().into_parts();
        let shadow = Request::from_http(HttpRequest::from_parts(parts.clone(), Body::empty()));
        let request = Request::from_http(HttpRequest::from_parts(parts, body));

        let response = next.run(request).await;
        let is_html = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("text/html"));
        if !is_html {
            return Ok(response);
        }

        let (mut parts, body) = response.into_http().into_parts();
        let bytes = laravel::axum::body::to_bytes(body, usize::MAX)
            .await
            .map_err(|error| laravel::Error::msg(format!("livewire: the page couldn't be read: {error}")))?;
        let Ok(mut html) = String::from_utf8(bytes.to_vec()) else {
            return Ok(Response::from_http(HttpResponse::from_parts(parts, Body::from(bytes))));
        };

        if crate::render::has_markers(&html) {
            html = self.manager.mount_markers(&shadow, &html).await?;
        }
        if self.manager.0.config.inject_assets {
            html = self.manager.inject(&html);
        }
        parts.headers.remove(header::CONTENT_LENGTH);
        Ok(Response::from_http(HttpResponse::from_parts(parts, Body::from(html))))
    }
}

impl LivewireManager {
    /// Puts the styles before `</head>` and the script before `</body>`, in a page that renders a
    /// component and doesn't load them already.
    pub(crate) fn inject(&self, html: &str) -> String {
        let lower = html.to_ascii_lowercase();
        if !html.contains("wire:snapshot") || !lower.contains("</html>") {
            return html.to_owned();
        }
        if html.contains("data-update-uri") || html.contains("livewireScriptConfig") {
            return html.to_owned();
        }
        let token = laravel::session::csrf_token().unwrap_or_default();
        let styles = self.styles();
        let scripts = self.scripts(&token);

        let mut out = html.to_owned();
        match find_close(&out.to_ascii_lowercase(), "</head") {
            Some(at) => out.insert_str(at, &styles),
            None => out.insert_str(0, &styles),
        }
        match find_close(&out.to_ascii_lowercase(), "</body") {
            Some(at) => out.insert_str(at, &scripts),
            None => out.push_str(&scripts),
        }
        out
    }
}

/// Where a closing tag such as `</head>` starts, allowing whitespace before its `>`.
fn find_close(lower: &str, tag: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = lower[from..].find(tag) {
        let at = from + found;
        let rest = lower[at + tag.len()..].trim_start();
        if rest.starts_with('>') {
            return Some(at);
        }
        from = at + tag.len();
    }
    None
}
