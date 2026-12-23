# Livewire for Laravel for Rust

Full-stack components for [Laravel for Rust](https://github.com/laravel/rust-framework), after [Laravel Livewire](https://github.com/livewire/livewire): Rust structs whose properties are kept in sync with the browser, whose methods the browser calls, and whose views render again on every change, without writing JavaScript.

The package speaks Livewire's own wire protocol (signed snapshots, the update endpoint, effects), so the official `livewire.js` client (v4.4.11, MIT, vendored unchanged in `dist/`) drives it as it drives a PHP application: `wire:click`, `wire:model` and its modifiers, `wire:submit`, `wire:loading`, `wire:poll`, `wire:navigate`, `$wire`, Alpine, events, and file uploads all work.

## Install

```toml
[dependencies]
laravel-rust-livewire = "0.5"
serde = { version = "1", features = ["derive"] }

[dev-dependencies]
laravel-rust-livewire = { version = "0.5", features = ["testing"] }
```

The crate imports as `livewire`. It needs `laravel-rust` 0.5 with its `minijinja` feature (on by default) and Rust 1.99.

Write a component: a struct whose serde fields are its properties, and an `impl` block marked `#[livewire::component]` whose `pub` methods are its actions.

```rust
// src/livewire/counter.rs
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Counter {
    pub count: i64,
}

#[livewire::component]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }
}
```

```html
<!-- resources/views/livewire/counter.html -->
<div>
    <h1>{{ count }}</h1>
    <button wire:click="increment">+</button>
</div>
```

Register it with the provider in `src/app.rs`:

```rust
Application::configure()
    .with_providers(|providers| {
        providers.add(livewire::Livewire::new().components(crate::livewire::components()));
    })
```

where `components()` returns a `Vec<livewire::Definition>` such as `livewire::define::<Counter>("counter")` (`make:livewire` keeps the list for you). Render it in any view of the `web` group, or serve it as a page:

```html
{{ livewire("counter") }}
{{ livewire("counter", count=5, key=post.id) }}
```

```rust
.with_routing(|routing, _| {
    routing.web(|route| {
        livewire::route(route, "/counter", "counter");
        livewire::route(route, "/posts/{post}", "posts.show"); // route parameters become mount parameters
    });
})
```

A handler may also mount one itself with `livewire::manager().await?.mount(&request, "counter", Params::new()).await?`. The styles and script are injected into every HTML page that renders a component; call `{{ livewire_styles() }}` and `{{ livewire_scripts() }}` (or `{{ livewire_script_config() }}` when you bundle `livewire.js` yourself) to place them by hand.

## Components

| Livewire | Here |
| --- | --- |
| Public properties | The struct's serde fields: every key it serializes to is a property, named as serde names it, so validation errors line up with `wire:model`. `#[serde(skip)]` fields aren't properties; they start from their default on every request and keep what `boot` sets, as protected properties do. Text from form inputs becomes a number or a boolean where the property holds one. |
| `#[Locked]` | `#[locked]` on a field, with `#[derive(livewire::Properties)]` |
| Actions | `pub` methods, sync or `async`. `wire:click="add(5)"` calls `add`. Parameters are deserialized from the browser's arguments; a `&mut Wire` parameter receives the component's wire and a `&Request` parameter the request. Return nothing, a value (sent back as `returns`), a `Redirect`, or a `Result` of those. Private methods are never callable. |
| `render()` / view | A `render` method returning `livewire::view(name)`, `livewire::template(source)` (inline, in the views' Jinja syntax), or `Html`; or `#[livewire::component(view = "...")]` / `(template = "...")`; else the view `livewire.<name>`. Views receive the properties, the computed values, and `errors`. |
| `#[Computed]` | `#[computed]` methods, sync or `async`, read in the view by name |
| `mount`, `boot`, `booted`, `hydrate`, `dehydrate`, `updating`, `updated`, `rendering`, `rendered`, `exception` | Methods with those names. `mount` receives mount parameters by parameter name (or all of them as `Params`); parameters matching a property are assigned before it runs. `updating_title` / `updated_title`, `hydrate_title` / `dehydrate_title`, and nested `updated_form_title` (with `updated_form` receiving the nested key) run by name. `exception` takes the `&laravel::Error`; return `Ok(())` to handle it. |
| `$this->validate()`, `validateOnly()`, `addError()`, `resetErrorBag()` | `wire.validate(self)` with the struct's `#[derive(Validate)]` rules (as `#[Validate]` properties), `wire.validate_rules(self, &rules)` for `Rules` built in code (as `rules()`), `wire.validate_only`, `wire.add_error`, `wire.reset_error_bag`. Propagate the error with `?` and the component renders with its errors; `{{ error("title") }}` and `errors` read them in its view. |
| `$this->dispatch()`, `#[On]` | `wire.dispatch(name, params)` with `.to`, `.self_only`, `.to_ref`, `.el`; an object sends named parameters, a list positional ones. `#[on("post-created")]` on an action makes it a listener; named parameters reach it by parameter name. |
| `redirect()`, `redirectRoute()`, `redirectIntended()`, `navigate: true` | `wire.redirect`, `wire.redirect_route(handler, params)`, `wire.redirect_intended`, `wire.redirect_navigate` |
| `skipRender()`, `js()`, `#[Renderless]`, `@entangle` | `wire.skip_render()`, `wire.js(expr)`, `#[renderless]`, `{{ entangle("open") }}` |
| `$refresh`, `$set`, `$toggle`, `$commit` | Supported |
| `#[Lazy]`, `lazy`, `defer`, `placeholder()` | `#[livewire::component(lazy)]` (or `lazy = "on-load"`), the `lazy` / `defer` mount parameters, a `placeholder` method, or `LIVEWIRE_COMPONENT_PLACEHOLDER` |
| `#[Layout]`, `#[Title]` | `#[livewire::component(layout = "...", title = "...")]`, or a `title(&self)` method. The layout prints `{{ slot }}` and reads `title`. |
| `WithFileUploads`, `TemporaryUploadedFile` | `Option<TemporaryUpload>` and `Vec<TemporaryUpload>` properties: signed upload URLs, `store` / `store_as` / `store_on` a disk, `temporary_url` previews, removal, cleanup after a day. |
| Nested components | `{{ livewire("name", ...) }}` in a component's view. Children keep their own state: on the parent's updates they render as stubs, as in PHP. |
| Dynamic components | Implement `livewire::Component` yourself (`state`, `restore`, `call`, `render`, and the hooks you need) to keep a component's state and actions somewhere other than a struct's fields and methods, as Volt's functional components do. |
| Synthesizers | serde: any property type that serializes and deserializes works, including your own. |

`Wire` also has `id()`, `name()`, `is_mounting()`, `session()`, `errors()`, `has_error()`, `first_error()`, and `set_errors()`. A unit test may build one with `Wire::new("counter")` to call a component's methods directly.

## Configuration

| Variable | Default | |
| --- | --- | --- |
| `LIVEWIRE_PREFIX` | `/livewire` | Path of the endpoints |
| `LIVEWIRE_ASSET_URL` | | Serve `livewire.js` from elsewhere, such as a CDN |
| `LIVEWIRE_INJECT_ASSETS` | `true` | |
| `LIVEWIRE_CSP_SAFE` | `false` | Serve the CSP-safe build |
| `LIVEWIRE_VIEW_PATH` | `livewire` | Where component views live, as dotted view names |
| `LIVEWIRE_LAYOUT` | `layouts.app` | Full-page layout; a minimal built-in one is used when the view is missing |
| `LIVEWIRE_COMPONENT_PLACEHOLDER` | | View lazy components show while they load |
| `LIVEWIRE_CLASS_PATH` | `src/livewire` | Where `make:livewire` writes components |
| `LIVEWIRE_RENDER_ON_REDIRECT` | `false` | |
| `LIVEWIRE_NAVIGATE_SHOW_PROGRESS_BAR`, `LIVEWIRE_NAVIGATE_PROGRESS_BAR_COLOR` | `true`, `#2299dd` | |
| `LIVEWIRE_RELEASE_TOKEN` | `a` | |
| `LIVEWIRE_PAYLOAD_MAX_SIZE`, `_MAX_NESTING_DEPTH`, `_MAX_CALLS`, `_MAX_COMPONENTS` | `1048576`, `10`, `50`, `200` | Update request limits |
| `LIVEWIRE_TEMPORARY_FILE_UPLOAD_DISK` | default disk | |
| `LIVEWIRE_TEMPORARY_FILE_UPLOAD_DIRECTORY` | `livewire-tmp` | |
| `LIVEWIRE_TEMPORARY_FILE_UPLOAD_MAX_SIZE` | `12288` | Kilobytes |
| `LIVEWIRE_TEMPORARY_FILE_UPLOAD_MAX_UPLOAD_TIME` | `5` | Minutes a signed upload URL lasts |
| `LIVEWIRE_TEMPORARY_FILE_UPLOAD_CLEANUP` | `true` | |

Change them in code with `config.section_mut::<livewire::LivewireConfig>()` in `with_config`. Snapshots are signed with HMAC-SHA256 under `APP_KEY`, as in PHP; a tampered snapshot gets a `419`, and `livewire.js` offers to reload the page.

## Routes and commands

| Method | URI | |
| --- | --- | --- |
| POST | `/livewire/update` | `web` group (session, CSRF). Requires `X-Livewire` and a JSON body, else `404`. |
| GET | `/livewire/livewire.js`, `/livewire/livewire.min.js` | No middleware |
| GET | `/livewire/livewire.min.js.map`, `/livewire/livewire.csp.min.js.map` | |
| POST | `/livewire/upload-file` | Signed |
| GET | `/livewire/preview-file/{filename}` | Signed |
| POST | `/livewire/testing/mount` | Only when `APP_ENV=testing`, for `livewire::testing` |

The provider also adds `LivewireMiddleware` to the `web` group, which mounts the components a page's view asked for and injects the assets.

`cargo run -- make:livewire posts.create` (alias `livewire:make`) writes `src/livewire/posts_create.rs`, `resources/views/livewire/posts/create.html`, declares the module in `src/livewire/mod.rs`, and adds `livewire::define::<posts_create::PostsCreate>("posts.create")` to its `components()`. `--inline` puts the template in the component, `--test` adds a test, `--force` overwrites.

## Differences from PHP

- Rust has no Blade: views are the framework's Jinja templates. `@livewire('x', [...])` and `<livewire:x />` are `{{ livewire("x", param=value) }}`; `@error` is `{% if error("field") %}`; `$slot` in layouts is `{{ slot }}`. A view's `livewire(..)` leaves a signed marker that the component replaces once the view has rendered, since templates render synchronously and components mount asynchronously; components therefore mount in views rendered by a component or by a route of the `web` group.
- Rust has no attributes on properties or reflection, so `#[Locked]`, `#[Computed]`, `#[Lazy]`, `#[Layout]`, `#[Title]`, `#[On]`, and `#[Renderless]` become the `Properties` derive and `#[livewire::component]`'s options and method attributes, and lifecycle hooks are found by method name at compile time. `#[Validate]` is the framework's own `#[derive(Validate)]`.
- Properties are whatever serde makes of the struct, which replaces Livewire's synthesizers. The checksum covers a canonical form of the snapshot (sorted keys, numbers as JavaScript writes them), so it holds after the browser parses and writes the JSON again.
- Endpoints live under `/livewire` (Livewire 3's paths) rather than Livewire 4's `/livewire-{hash}`; set `LIVEWIRE_PREFIX` to change it.
- Temporary uploads are references the browser can't forge: an update that names one is refused, and only the upload steps set them. They aren't the framework's `UploadedFile`, so validate their size and type with `size()` and `mime_type()`; the upload endpoint enforces `LIVEWIRE_TEMPORARY_FILE_UPLOAD_MAX_SIZE`.
- Not ported: islands, slots, reactive props (`#[Reactive]`), `wire:model` on child components (`#[Modelable]`), form objects as a separate type (a nested struct with its own fields works), `#[Url]` query-string binding, streaming, file downloads, S3 direct uploads, pagination, persistent middleware, and single/multi-file component compilation (see [laravel-rust-volt](https://github.com/reusserdesign/laravel-rust-volt) for single-definition components).

## Testing

With the `testing` feature, `livewire::testing` mirrors `Livewire::test()`, driving the real endpoints over the wire protocol:

```rust
#[laravel::test]
async fn creating_a_post(app: Application) {
    let mut post = livewire::testing::test(&app, "posts.create").await;

    post.call("save").await.assert_has_errors(&["title"]);
    post.set("title", "Hello").await.call("save").await;
    post.assert_has_no_errors()
        .assert_dispatched_with("post-created", json!({ "title": "Hello" }))
        .assert_redirect("/posts");
}
```

It offers `test_with` (mount parameters), `set`, `set_many`, `toggle`, `call`, `call_with`, `refresh`, `dispatch`, `upload`, and `assert_see`, `assert_dont_see`, `assert_see_html`, `assert_see_in_order`, `assert_set`, `assert_not_set`, `assert_count`, `assert_dispatched`, `assert_dispatched_with`, `assert_dispatched_to`, `assert_not_dispatched`, `assert_redirect`, `assert_no_redirect`, `assert_has_errors`, `assert_has_error_message`, `assert_has_no_errors`, `assert_returned`, `assert_js`, and `assert_status` (`assert_forbidden`, ...). A failed step that no status assertion checks fails the next step.

Run the package's own tests with:

```shell
cargo test --all-features
```

## License

MIT. `livewire.js` in `dist/` is Livewire's, under its MIT license in `dist/LICENSE.md`.
