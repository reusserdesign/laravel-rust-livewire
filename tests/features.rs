mod common;

use laravel::http::client::Attachment;
use laravel::testing::prelude::*;
use livewire::Params;
use livewire::testing::{test, test_with};
use serde_json::{Value, json};

fn snapshot_in(html: &str, name: &str) -> Value {
    let marker = format!("wire:name=\"{name}\"");
    let start = html.find(&marker).expect("the component is in the page");
    let element_start = html[..start].rfind('<').unwrap();
    let element = &html[element_start..];
    let attribute = element.find("wire:snapshot=\"").unwrap() + "wire:snapshot=\"".len();
    let end = element[attribute..].find('"').unwrap();
    let encoded = &element[attribute..attribute + end];
    let decoded = encoded
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    serde_json::from_str(&decoded).unwrap()
}

#[laravel::test(app = common::create)]
async fn children_mount_inside_their_parent_with_keys(app: Application) {
    let mut parent = test(&app, "parent").await;

    parent
        .assert_see("Parent A")
        .assert_see("Count: 5")
        .assert_see("Item 1")
        .assert_see("Item 2");
    let html = parent.html().to_owned();
    assert!(html.contains(r#"wire:key="item-1""#), "{html}");
    assert!(html.contains(r#"wire:key="item-2""#), "{html}");

    let counter = snapshot_in(&html, "counter");
    assert_eq!(counter["memo"]["parent"][0], parent.id());
    assert_eq!(counter["data"]["count"], 5);
}

#[laravel::test(app = common::create)]
async fn children_keep_their_state_when_the_parent_renders_again(app: Application) {
    let mut parent = test(&app, "parent").await;
    let first = parent.html().to_owned();
    let item_one = snapshot_in(&first, "item");
    let child_id = item_one["memo"]["id"].as_str().unwrap().to_owned();

    parent.call_with("rename", ["B"]).await.assert_see("Parent B");
    let html = parent.html().to_owned();
    assert!(
        html.contains(&format!(
            r#"<li wire:id="{child_id}" wire:name="item" wire:key="item-1"></li>"#
        )),
        "{html}"
    );
    assert!(!html.contains("Item 1"), "the child renders as a stub: {html}");

    parent.call("add_item").await.assert_see("Item 3");
}

#[laravel::test(app = common::create)]
async fn events_reach_their_listeners_by_name_or_in_order(app: Application) {
    let mut listener = test(&app, "listener").await;

    listener.dispatch("post-created", json!({ "title": "Hello" })).await;
    listener.dispatch("post-updated", ["World"]).await;
    listener.assert_set("heard", json!(["Hello", "World"])).assert_see("2");

    listener.dispatch("bulk", json!({ "a": 1, "b": 2 })).await;
    assert_eq!(listener.get("heard")[2], json!(r#"{"a":1,"b":2}"#));

    listener.dispatch("unknown", ()).await.assert_status(500);
}

#[laravel::test(app = common::create)]
async fn listeners_are_announced_when_the_component_mounts(app: Application) {
    let response = app
        .post("/livewire/testing/mount")
        .header("sec-fetch-site", "same-origin")
        .json(json!({ "name": "listener" }))
        .await;

    assert_eq!(
        response.json()["effects"]["listeners"],
        json!(["bulk", "post-created", "post-updated"])
    );
}

#[laravel::test(app = common::create)]
async fn lazy_components_render_a_placeholder_and_load_when_asked(app: Application) {
    let mut card = test_with(&app, "lazy-card", Params::new().with("title", "news")).await;

    card.assert_see("Loading...").assert_dont_see("Card");
    let html = card.html().to_owned();
    assert!(html.contains("x-intersect=\"$wire.__lazyLoad("), "{html}");
    let start = html.find("__lazyLoad(&#039;").unwrap() + "__lazyLoad(&#039;".len();
    let end = html[start..].find("&#039;").unwrap();
    let payload = html[start..start + end].to_owned();

    card.call_with("__lazyLoad", [payload.clone()])
        .await
        .assert_see("Card NEWS")
        .assert_set("title", "NEWS");

    let mut forged = test_with(&app, "lazy-card", Params::new().with("title", "news")).await;
    forged.call_with("__lazyLoad", ["e30="]).await.assert_status(419);
}

#[laravel::test(app = common::create)]
async fn the_lazy_parameter_turns_laziness_on_or_off(app: Application) {
    let mut eager = test_with(&app, "lazy-card", Params::new().with("title", "a").with("lazy", false)).await;
    eager.assert_see("Card A");

    let mut deferred = test_with(&app, "counter", Params::new().with("lazy", "on-load")).await;
    assert!(
        deferred.html().contains("x-init=\"$wire.__lazyLoad("),
        "{}",
        deferred.html()
    );
    deferred.assert_dont_see("Count");
}

#[laravel::test(app = common::create)]
async fn views_mount_components_and_get_livewires_assets(app: Application) {
    let response = app.get("/welcome").await;

    response
        .assert_ok()
        .assert_see("Count: 7")
        .assert_see_html("wire:snapshot=")
        .assert_see_html("<!-- Livewire Styles -->")
        .assert_see_html(r#"data-update-uri="/livewire/update""#)
        .assert_see_html(".js?id=");
    let html = response.text();
    assert!(html.find("Livewire Styles").unwrap() < html.find("</head>").unwrap());
    assert!(html.find("data-update-uri").unwrap() < html.find("</body>").unwrap());
    assert!(!html.contains("<!--[livewire:"), "{html}");
}

#[laravel::test(app = common::create)]
async fn pages_without_components_are_left_alone(app: Application) {
    app.get("/plain")
        .await
        .assert_ok()
        .assert_dont_see_html("Livewire Styles")
        .assert_dont_see_html("data-update-uri");
}

#[laravel::test]
async fn asset_injection_can_be_turned_off() {
    let app = common::configure()
        .with_envs([("LIVEWIRE_INJECT_ASSETS", "false")])
        .create();

    app.get("/welcome")
        .await
        .assert_ok()
        .assert_see("Count: 7")
        .assert_dont_see_html("data-update-uri");
}

#[laravel::test(app = common::create)]
async fn full_page_components_render_in_their_layout(app: Application) {
    app.get("/counter")
        .await
        .assert_ok()
        .assert_see_html("<main>")
        .assert_see("Count: 0")
        .assert_see_html("<title>App</title>")
        .assert_see_html("data-update-uri");

    app.get("/posts/12")
        .await
        .assert_ok()
        .assert_see("Post 12")
        .assert_see_html("<title>Post 12</title>");
}

#[laravel::test(app = common::create)]
async fn a_page_that_redirects_while_mounting_redirects(app: Application) {
    app.get("/guarded").await.assert_redirect_to("/login");
}

#[laravel::test]
async fn pages_fall_back_to_the_built_in_layout() {
    let app = common::configure()
        .with_envs([("LIVEWIRE_LAYOUT", "layouts.missing")])
        .create();

    app.get("/counter")
        .await
        .assert_ok()
        .assert_see_html("<meta name=\"csrf-token\"")
        .assert_see("Count: 0")
        .assert_see_html("data-update-uri");
}

#[laravel::test(app = common::create)]
async fn handlers_may_mount_components_themselves(app: Application) {
    app.get("/mounted")
        .await
        .assert_ok()
        .assert_see("Count: 3")
        .assert_see_html("wire:snapshot=");
}

#[laravel::test(app = common::create)]
async fn the_script_is_served_with_cache_headers(app: Application) {
    let response = app.get("/livewire/livewire.min.js?id=abc").await;
    response
        .assert_ok()
        .assert_header("content-type", "application/javascript; charset=utf-8")
        .assert_header("cache-control", "public, max-age=31536000");
    let etag = response.header("etag").unwrap().to_owned();

    app.get("/livewire/livewire.js")
        .await
        .assert_ok()
        .assert_header("cache-control", "public, max-age=3600");
    app.get("/livewire/livewire.min.js")
        .header("if-none-match", &etag)
        .await
        .assert_status(304);
    app.get("/livewire/livewire.min.js.map").await.assert_ok();
}

#[laravel::test(app = common::create)]
async fn files_upload_to_a_signed_url_and_land_in_a_property(app: Application) {
    laravel::storage::fake("local").unwrap();
    let mut uploader = test(&app, "uploader").await;

    uploader
        .upload(
            "photo",
            vec![Attachment::from_data(&b"\x89PNG\r\n\x1a\nimage"[..], "avatar.png")],
        )
        .await
        .assert_status(200)
        .assert_dispatched("upload:finished");
    let photo = uploader.get("photo");
    assert!(photo.as_str().unwrap().starts_with("livewire-file:"), "{photo}");

    uploader.call("describe").await.assert_returned("avatar.png 13 png");
    uploader.call("save").await.assert_set("stored", "photos/avatar.png");

    let filename = photo.as_str().unwrap().trim_start_matches("livewire-file:").to_owned();
    uploader
        .call_with("_removeUpload", json!(["photo", filename]))
        .await
        .assert_set("photo", Value::Null)
        .assert_dispatched("upload:removed");
}

#[laravel::test(app = common::create)]
async fn uploads_need_a_valid_signature(app: Application) {
    app.post("/livewire/upload-file")
        .header("sec-fetch-site", "same-origin")
        .attach("files[]", Attachment::from_data(&b"data"[..], "a.txt"))
        .await
        .assert_status(401);
}

#[laravel::test(app = common::create)]
async fn finishing_an_upload_with_a_forged_reference_is_forbidden(app: Application) {
    let mut uploader = test(&app, "uploader").await;

    uploader
        .call_with("_finishUpload", json!(["photo", ["deadbeef:file.bin"], false]))
        .await
        .assert_status(403);
}

#[laravel::test(app = common::create)]
async fn failed_uploads_become_errors(app: Application) {
    let mut uploader = test(&app, "uploader").await;

    uploader
        .call_with(
            "_uploadErrored",
            json!([
                "photo",
                r#"{"errors":{"files.0":["The files.0 field must be an image."]}}"#,
                false
            ]),
        )
        .await
        .assert_has_error_message("photo", "The photo field must be an image.")
        .assert_dispatched("upload:errored");
}
