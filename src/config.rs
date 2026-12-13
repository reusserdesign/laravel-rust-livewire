//! The package's settings, after `config/livewire.php`, read from the environment.
//!
//! ```ini
//! LIVEWIRE_PREFIX=/livewire
//! LIVEWIRE_LAYOUT=layouts.app
//! LIVEWIRE_TEMPORARY_FILE_UPLOAD_MAX_SIZE=12288
//! ```

use std::time::Duration;

use laravel::config::Env;

/// The package's settings. Each field reads an environment variable; an application changes
/// them in code with `config.section_mut::<LivewireConfig>()` in `with_config`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LivewireConfig {
    /// The path the endpoints live under: the update endpoint at `{prefix}/update`, the script at
    /// `{prefix}/livewire.js`, and uploads at `{prefix}/upload-file`. `LIVEWIRE_PREFIX` sets it;
    /// it defaults to `/livewire`.
    pub prefix: String,
    /// Replaces the URL of livewire.js in the script tag, such as a CDN copy.
    /// `LIVEWIRE_ASSET_URL` sets it.
    pub asset_url: Option<String>,
    /// Adds Livewire's styles and script to every HTML page that renders a component and doesn't
    /// include them already. `LIVEWIRE_INJECT_ASSETS` sets it; it is on unless set.
    pub inject_assets: bool,
    /// Serves the CSP-safe build of livewire.js, which evaluates expressions without `eval`.
    /// `LIVEWIRE_CSP_SAFE` sets it.
    pub csp_safe: bool,
    /// Where component views live: a component named `posts.create` renders the view
    /// `{view_path}.posts.create`. `LIVEWIRE_VIEW_PATH` sets it; it defaults to `livewire`, that
    /// is `resources/views/livewire`.
    pub view_path: String,
    /// The view full-page components render inside, as `component_layout`. `LIVEWIRE_LAYOUT`
    /// sets it; it defaults to `layouts.app`. A minimal built-in layout stands in when the view
    /// doesn't exist.
    pub layout: String,
    /// The view lazy components render until they load, as `component_placeholder`.
    /// `LIVEWIRE_COMPONENT_PLACEHOLDER` sets it.
    pub placeholder: Option<String>,
    /// Where `make:livewire` writes components, relative to the application's base path.
    /// `LIVEWIRE_CLASS_PATH` sets it; it defaults to `src/livewire`.
    pub class_path: String,
    /// Renders a component that redirects, as `render_on_redirect`.
    /// `LIVEWIRE_RENDER_ON_REDIRECT` sets it.
    pub render_on_redirect: bool,
    /// Shows `wire:navigate`'s progress bar. `LIVEWIRE_NAVIGATE_SHOW_PROGRESS_BAR` sets it; it
    /// is on unless set.
    pub show_progress_bar: bool,
    /// Colors `wire:navigate`'s progress bar. `LIVEWIRE_NAVIGATE_PROGRESS_BAR_COLOR` sets it; it
    /// defaults to `#2299dd`.
    pub progress_bar_color: String,
    /// Stored in every snapshot; changing it on deploy makes pages rendered by an older release
    /// reload instead of sending stale snapshots. `LIVEWIRE_RELEASE_TOKEN` sets it; it defaults
    /// to `a`.
    pub release_token: String,
    /// What a single update request may carry.
    pub payload: PayloadLimits,
    /// Temporary file uploads.
    pub uploads: UploadConfig,
}

/// Limits on update requests, as `livewire.payload`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadLimits {
    /// The largest request body in bytes. `LIVEWIRE_PAYLOAD_MAX_SIZE` sets it; it defaults to
    /// 1 MiB. Zero turns the check off.
    pub max_size: usize,
    /// The deepest dotted property path an update may set. `LIVEWIRE_PAYLOAD_MAX_NESTING_DEPTH`
    /// sets it; it defaults to 10.
    pub max_nesting_depth: usize,
    /// The most actions one component update may call. `LIVEWIRE_PAYLOAD_MAX_CALLS` sets it; it
    /// defaults to 50.
    pub max_calls: usize,
    /// The most components one request may update. `LIVEWIRE_PAYLOAD_MAX_COMPONENTS` sets it; it
    /// defaults to 200.
    pub max_components: usize,
}

/// Temporary file uploads, as `livewire.temporary_file_upload`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadConfig {
    /// The storage disk that holds uploads until a component stores them.
    /// `LIVEWIRE_TEMPORARY_FILE_UPLOAD_DISK` sets it; unset uses the default disk.
    pub disk: Option<String>,
    /// The directory on the disk that holds them. `LIVEWIRE_TEMPORARY_FILE_UPLOAD_DIRECTORY` sets
    /// it; it defaults to `livewire-tmp`.
    pub directory: String,
    /// The largest upload in kilobytes, as the default `max:12288` rule.
    /// `LIVEWIRE_TEMPORARY_FILE_UPLOAD_MAX_SIZE` sets it.
    pub max_size: u64,
    /// How long a signed upload URL stays valid. `LIVEWIRE_TEMPORARY_FILE_UPLOAD_MAX_UPLOAD_TIME`
    /// sets it in minutes; it defaults to 5.
    pub max_upload_time: Duration,
    /// Deletes temporary uploads older than a day whenever an upload finishes.
    /// `LIVEWIRE_TEMPORARY_FILE_UPLOAD_CLEANUP` sets it; it is on unless set.
    pub cleanup: bool,
    /// The extensions whose uploads may be previewed through a temporary URL.
    pub preview_mimes: Vec<String>,
}

impl LivewireConfig {
    /// The settings in `env`, with Livewire's defaults for the ones it doesn't set.
    #[must_use]
    pub fn from_env(env: &Env) -> Self {
        let string = |key: &str, default: &str| {
            env.get::<String>(key)
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| default.to_owned())
        };
        let optional = |key: &str| env.get::<String>(key).filter(|value| !value.is_empty());
        let flag = |key: &str, default: bool| {
            env.get::<String>(key).map_or(default, |value| {
                matches!(value.trim().to_ascii_lowercase().as_str(), "1" | "true" | "on" | "yes")
            })
        };
        let number = |key: &str, default: u64| {
            env.get::<String>(key)
                .and_then(|value| value.trim().parse::<u64>().ok())
                .unwrap_or(default)
        };
        let size = |key: &str, default: usize| usize::try_from(number(key, default as u64)).unwrap_or(default);

        Self {
            prefix: normalize_prefix(&string("LIVEWIRE_PREFIX", "/livewire")),
            asset_url: optional("LIVEWIRE_ASSET_URL"),
            inject_assets: flag("LIVEWIRE_INJECT_ASSETS", true),
            csp_safe: flag("LIVEWIRE_CSP_SAFE", false),
            view_path: string("LIVEWIRE_VIEW_PATH", "livewire").trim_matches('.').to_owned(),
            layout: string("LIVEWIRE_LAYOUT", "layouts.app"),
            placeholder: optional("LIVEWIRE_COMPONENT_PLACEHOLDER"),
            class_path: string("LIVEWIRE_CLASS_PATH", "src/livewire")
                .trim_end_matches('/')
                .to_owned(),
            render_on_redirect: flag("LIVEWIRE_RENDER_ON_REDIRECT", false),
            show_progress_bar: flag("LIVEWIRE_NAVIGATE_SHOW_PROGRESS_BAR", true),
            progress_bar_color: string("LIVEWIRE_NAVIGATE_PROGRESS_BAR_COLOR", "#2299dd"),
            release_token: string("LIVEWIRE_RELEASE_TOKEN", "a"),
            payload: PayloadLimits {
                max_size: size("LIVEWIRE_PAYLOAD_MAX_SIZE", 1024 * 1024),
                max_nesting_depth: size("LIVEWIRE_PAYLOAD_MAX_NESTING_DEPTH", 10),
                max_calls: size("LIVEWIRE_PAYLOAD_MAX_CALLS", 50),
                max_components: size("LIVEWIRE_PAYLOAD_MAX_COMPONENTS", 200),
            },
            uploads: UploadConfig {
                disk: optional("LIVEWIRE_TEMPORARY_FILE_UPLOAD_DISK"),
                directory: {
                    let directory = string("LIVEWIRE_TEMPORARY_FILE_UPLOAD_DIRECTORY", "livewire-tmp");
                    let directory = directory.trim_matches('/');
                    if directory.is_empty() {
                        "livewire-tmp".to_owned()
                    } else {
                        directory.to_owned()
                    }
                },
                max_size: number("LIVEWIRE_TEMPORARY_FILE_UPLOAD_MAX_SIZE", 12288),
                max_upload_time: Duration::from_secs(
                    number("LIVEWIRE_TEMPORARY_FILE_UPLOAD_MAX_UPLOAD_TIME", 5).max(1) * 60,
                ),
                cleanup: flag("LIVEWIRE_TEMPORARY_FILE_UPLOAD_CLEANUP", true),
                preview_mimes: [
                    "png", "gif", "bmp", "svg", "wav", "mp4", "mov", "avi", "wmv", "mp3", "m4a", "jpg", "jpeg", "mpga",
                    "webp", "wma",
                ]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            },
        }
    }
}

impl Default for LivewireConfig {
    fn default() -> Self {
        Self::from_env(&Env::from_iter(std::iter::empty::<(&str, &str)>()))
    }
}

/// A prefix with one leading slash and none trailing; the root path falls back to `/livewire`.
pub(crate) fn normalize_prefix(prefix: &str) -> String {
    let trimmed = prefix.trim().trim_matches('/');
    if trimmed.is_empty() {
        "/livewire".to_owned()
    } else {
        format!("/{trimmed}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_from_the_environment_with_livewires_defaults() {
        let config = LivewireConfig::from_env(&Env::from_iter([
            ("LIVEWIRE_PREFIX", "wire/"),
            ("LIVEWIRE_INJECT_ASSETS", "false"),
            ("LIVEWIRE_PAYLOAD_MAX_CALLS", "3"),
            ("LIVEWIRE_TEMPORARY_FILE_UPLOAD_DIRECTORY", "/uploads/"),
        ]));

        assert_eq!(config.prefix, "/wire");
        assert!(!config.inject_assets);
        assert_eq!(config.payload.max_calls, 3);
        assert_eq!(config.payload.max_components, 200);
        assert_eq!(config.uploads.directory, "uploads");
        assert_eq!(config.uploads.max_upload_time, Duration::from_secs(300));
        assert_eq!(config.layout, "layouts.app");
        assert_eq!(LivewireConfig::default().prefix, "/livewire");
    }
}
