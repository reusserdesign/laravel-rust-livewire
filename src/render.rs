//! What a component renders, and the markup helpers that turn its HTML into a component the
//! browser knows: the root element's attributes, and the markers that stand for child
//! components until they mount.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use laravel::view::Html;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::snapshot::Signer;

/// What a component renders: the view named after it, another view, an inline template, or
/// HTML it built itself. A component's `render` method returns one, or anything that converts
/// into one.
///
/// ```ignore
/// pub fn render(&self) -> Render {
///     livewire::view("livewire.posts.index").with("heading", "Posts")
/// }
/// ```
///
/// Views and templates receive the component's properties, its computed values, and `errors`,
/// with the data given here added over them.
#[derive(Debug, Clone, Default)]
pub enum Render {
    /// The view named after the component, such as `livewire.posts.create` for `posts.create`.
    #[default]
    Default,
    /// A view, by name. An empty name is the view named after the component.
    View {
        /// The view's name.
        name: String,
        /// Data the view receives besides the component's.
        data: Map<String, Value>,
        /// Markup the view displays unescaped.
        markup: Vec<(String, Html)>,
    },
    /// An inline template, in the views' Jinja syntax, as a `render()` method that returns a
    /// Blade string.
    Template {
        /// The template's source.
        source: String,
        /// Data the template receives besides the component's.
        data: Map<String, Value>,
        /// Markup the template displays unescaped.
        markup: Vec<(String, Html)>,
    },
    /// HTML, rendered already.
    Html(String),
}

/// Renders the view `name`, as `return view('...')` does in a component's `render` method.
pub fn view(name: impl Into<String>) -> Render {
    Render::View {
        name: name.into(),
        data: Map::new(),
        markup: Vec::new(),
    }
}

/// Renders an inline template, in the views' Jinja syntax, with the component's data:
///
/// ```ignore
/// pub fn render(&self) -> Render {
///     livewire::template(r#"<div>{{ count }} <button wire:click="increment">+</button></div>"#)
/// }
/// ```
pub fn template(source: impl Into<String>) -> Render {
    Render::Template {
        source: source.into(),
        data: Map::new(),
        markup: Vec::new(),
    }
}

impl Render {
    /// Gives the view or template a value under `key`.
    ///
    /// # Panics
    ///
    /// Panics when the value doesn't serialize to JSON.
    #[must_use]
    #[track_caller]
    pub fn with(mut self, key: impl Into<String>, value: impl Serialize) -> Self {
        let value = serde_json::to_value(value).expect("view data serializes to JSON");
        match &mut self {
            Self::View { data, .. } | Self::Template { data, .. } => {
                data.insert(key.into(), value);
            }
            Self::Default => {
                let mut data = Map::new();
                data.insert(key.into(), value);
                return Self::View {
                    name: String::new(),
                    data,
                    markup: Vec::new(),
                };
            }
            Self::Html(_) => {}
        }
        self
    }

    /// Gives the view or template markup under `key`, which it displays unescaped.
    #[must_use]
    pub fn with_html(mut self, key: impl Into<String>, html: Html) -> Self {
        match &mut self {
            Self::View { markup, .. } | Self::Template { markup, .. } => markup.push((key.into(), html)),
            Self::Default => {
                return Self::View {
                    name: String::new(),
                    data: Map::new(),
                    markup: vec![(key.into(), html)],
                };
            }
            Self::Html(_) => {}
        }
        self
    }
}

impl From<Html> for Render {
    fn from(html: Html) -> Self {
        Self::Html(html.into_string())
    }
}

impl From<laravel::view::View> for Render {
    /// A view built with `laravel::view::view`. Its name and data carry over; markup given with
    /// `with_html` doesn't, so give it to [`Render::with_html`] instead.
    fn from(built: laravel::view::View) -> Self {
        let data = serde_json::to_value(built.data())
            .ok()
            .and_then(|value| value.as_object().cloned())
            .unwrap_or_default();
        Self::View {
            name: built.name().to_owned(),
            data,
            markup: Vec::new(),
        }
    }
}

/// Escapes text for an HTML attribute value or text node.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#039;"),
            other => out.push(other),
        }
    }
    out
}

/// Where the root element's tag name ends in `markup`, as the end of `<div` in `  <div class>`:
/// the first element at the start of the markup or of a line, as Livewire finds it.
fn root_tag_end(markup: &str) -> Option<usize> {
    let bytes = markup.as_bytes();
    let mut index = 0;
    let mut line_start = true;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'\n' {
            line_start = true;
            index += 1;
            continue;
        }
        if byte.is_ascii_whitespace() {
            index += 1;
            continue;
        }
        if line_start && byte == b'<' {
            let name_start = index + 1;
            let mut end = name_start;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'-') {
                end += 1;
            }
            if end > name_start {
                return Some(end);
            }
        }
        line_start = false;
        index += 1;
    }
    None
}

/// Adds attributes to the root element of `markup`, as `Utils::insertAttributesIntoHtmlRoot`.
pub(crate) fn insert_attributes(markup: &str, attributes: &[(&str, &str)]) -> laravel::Result<String> {
    let Some(at) = root_tag_end(markup) else {
        return Err(laravel::Error::msg(
            "livewire: encountered a component without a root tag; wrap the view in a single root element, such as <div>",
        ));
    };
    let mut added = String::new();
    for (name, value) in attributes {
        added.push(' ');
        added.push_str(name);
        added.push_str("=\"");
        added.push_str(&escape(value));
        added.push('"');
    }
    Ok(format!("{}{}{}", &markup[..at], added, &markup[at..]))
}

/// The name of the first element in `markup`, or `div`.
pub(crate) fn first_tag(markup: &str) -> String {
    root_tag_end(markup)
        .and_then(|end| {
            let start = markup[..end].rfind('<')? + 1;
            Some(markup[start..end].to_owned())
        })
        .filter(|tag| !tag.is_empty())
        .unwrap_or_else(|| "div".to_owned())
}

const MARKER_OPEN: &str = "<!--[livewire:";
const MARKER_CLOSE: &str = "]-->";

/// A child component a view asked for, which mounts after the view renders.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mount {
    pub name: String,
    pub params: Map<String, Value>,
    pub key: Option<String>,
}

/// The marker that stands for a component in a rendered view until it mounts: the component's
/// name and parameters, signed so the page's other content can't forge one.
pub(crate) fn marker(signer: &Signer, mount: &Mount) -> String {
    let payload = json!({ "n": mount.name, "p": mount.params, "k": mount.key }).to_string();
    let encoded = URL_SAFE_NO_PAD.encode(payload.as_bytes());
    let signature = signer.mac(&[b"livewire-mount:", encoded.as_bytes()]);
    format!("{MARKER_OPEN}{encoded}:{signature}{MARKER_CLOSE}")
}

/// Splits rendered HTML into its text and the components its markers stand for, in order.
pub(crate) enum Piece {
    Text(String),
    Mount(Mount),
}

pub(crate) fn has_markers(html: &str) -> bool {
    html.contains(MARKER_OPEN)
}

pub(crate) fn pieces(signer: &Signer, html: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find(MARKER_OPEN) {
        let after = &rest[start + MARKER_OPEN.len()..];
        let Some(end) = after.find(MARKER_CLOSE) else { break };
        let body = &after[..end];
        let parsed = body.split_once(':').and_then(|(encoded, signature)| {
            if !signer.verify(&[b"livewire-mount:", encoded.as_bytes()], signature) {
                return None;
            }
            let bytes = URL_SAFE_NO_PAD.decode(encoded).ok()?;
            let value: Value = serde_json::from_slice(&bytes).ok()?;
            Some(Mount {
                name: value.get("n")?.as_str()?.to_owned(),
                params: value.get("p").and_then(Value::as_object).cloned().unwrap_or_default(),
                key: value.get("k").and_then(Value::as_str).map(str::to_owned),
            })
        });
        match parsed {
            Some(mount) => {
                pieces.push(Piece::Text(rest[..start].to_owned()));
                pieces.push(Piece::Mount(mount));
            }
            None => pieces.push(Piece::Text(
                rest[..start + MARKER_OPEN.len() + end + MARKER_CLOSE.len()].to_owned(),
            )),
        }
        rest = &after[end + MARKER_CLOSE.len()..];
    }
    pieces.push(Piece::Text(rest.to_owned()));
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_go_on_the_root_element() {
        let html = insert_attributes("\n  <div class=\"a\">Hi <span>x</span></div>", &[("wire:id", "abc\"")]).unwrap();
        assert_eq!(
            html,
            "\n  <div wire:id=\"abc&quot;\" class=\"a\">Hi <span>x</span></div>"
        );
        assert!(insert_attributes("just text", &[("a", "b")]).is_err());
        assert_eq!(first_tag("<section>x</section>"), "section");
        assert_eq!(first_tag("text"), "div");
    }

    #[test]
    fn markers_round_trip_and_reject_forgeries() {
        let signer = Signer::new(b"key".to_vec());
        let mount = Mount {
            name: "counter".into(),
            params: json!({ "count": 3 }).as_object().cloned().unwrap(),
            key: Some("k1".into()),
        };
        let html = format!("<p>{}</p>{}", marker(&signer, &mount), "<!--[livewire:abc:def]-->");
        let found: Vec<_> = pieces(&signer, &html)
            .into_iter()
            .filter_map(|piece| match piece {
                Piece::Mount(mount) => Some(mount),
                Piece::Text(_) => None,
            })
            .collect();
        assert_eq!(found, vec![mount]);
    }
}
