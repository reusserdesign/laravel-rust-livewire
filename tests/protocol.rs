mod common;

use laravel::testing::prelude::*;
use livewire::testing::test;
use serde_json::{Value, json};

fn update_body(snapshot: &str, updates: Value, calls: Value) -> Value {
    json!({ "components": [{ "snapshot": snapshot, "updates": updates, "calls": calls }] })
}

async fn snapshot_of(app: &Application, name: &str) -> String {
    let response = app
        .post("/livewire/testing/mount")
        .header("sec-fetch-site", "same-origin")
        .json(json!({ "name": name }))
        .await;
    response.assert_ok();
    response.json()["snapshot"].to_string()
}

#[laravel::test(app = common::create)]
async fn the_update_endpoint_answers_livewire_js(app: Application) {
    let snapshot = snapshot_of(&app, "counter").await;

    let response = app
        .post("/livewire/update")
        .header("x-livewire", "1")
        .header("sec-fetch-site", "same-origin")
        .json(update_body(
            &snapshot,
            json!({}),
            json!([{ "method": "increment", "params": [], "metadata": {} }]),
        ))
        .await;

    response.assert_ok();
    let body = response.json();
    assert_eq!(body["assets"], json!([]));
    let component = &body["components"][0];
    let updated: Value = serde_json::from_str(component["snapshot"].as_str().unwrap()).unwrap();
    assert_eq!(updated["data"]["count"], 1);
    assert_eq!(updated["memo"]["name"], "counter");
    assert!(component["effects"]["html"].as_str().unwrap().contains("Count: 1"));
    assert_eq!(component["effects"]["returns"], json!([null]));
}

#[laravel::test(app = common::create)]
async fn requests_without_the_livewire_header_or_json_are_not_found(app: Application) {
    let snapshot = snapshot_of(&app, "counter").await;

    app.post("/livewire/update")
        .header("sec-fetch-site", "same-origin")
        .json(update_body(&snapshot, json!({}), json!([])))
        .await
        .assert_not_found();

    app.post("/livewire/update")
        .header("x-livewire", "1")
        .header("sec-fetch-site", "same-origin")
        .form(json!({ "components": "x" }))
        .await
        .assert_not_found();

    app.post("/livewire/update")
        .header("x-livewire", "1")
        .header("sec-fetch-site", "same-origin")
        .json(json!({ "components": [] }))
        .await
        .assert_not_found();
}

#[laravel::test(app = common::create)]
async fn a_tampered_snapshot_gets_a_419(app: Application) {
    let snapshot = snapshot_of(&app, "counter").await;
    let tampered = snapshot.replace("\"count\":0", "\"count\":99");
    assert_ne!(snapshot, tampered);

    app.post("/livewire/update")
        .header("x-livewire", "1")
        .header("sec-fetch-site", "same-origin")
        .json(update_body(&tampered, json!({}), json!([])))
        .await
        .assert_status(419)
        .assert_error::<livewire::CorruptPayload>();

    app.post("/livewire/update")
        .header("x-livewire", "1")
        .header("sec-fetch-site", "same-origin")
        .json(update_body("{\"data\":{}}", json!({}), json!([])))
        .await
        .assert_status(419);
}

#[laravel::test(app = common::create)]
async fn the_snapshot_survives_the_browser_reordering_its_json(app: Application) {
    let snapshot = snapshot_of(&app, "counter").await;
    let parsed: Value = serde_json::from_str(&snapshot).unwrap();
    let reordered = format!(
        r#"{{"checksum":{},"memo":{},"data":{}}}"#,
        parsed["checksum"], parsed["memo"], parsed["data"]
    );

    app.post("/livewire/update")
        .header("x-livewire", "1")
        .header("sec-fetch-site", "same-origin")
        .json(update_body(&reordered, json!({ "count": 2 }), json!([])))
        .await
        .assert_ok();
}

#[laravel::test]
async fn payload_limits_are_enforced() {
    let app = common::configure()
        .with_envs([
            ("LIVEWIRE_PAYLOAD_MAX_CALLS", "1"),
            ("LIVEWIRE_PAYLOAD_MAX_COMPONENTS", "1"),
            ("LIVEWIRE_PAYLOAD_MAX_NESTING_DEPTH", "2"),
        ])
        .create();
    let snapshot = snapshot_of(&app, "lifecycle").await;
    let send = |body: Value| {
        app.post("/livewire/update")
            .header("x-livewire", "1")
            .header("sec-fetch-site", "same-origin")
            .json(body)
    };

    let call = json!({ "method": "$refresh", "params": [], "metadata": {} });
    send(update_body(&snapshot, json!({}), json!([call, call])))
        .await
        .assert_status(422)
        .assert_error::<livewire::PayloadLimit>();

    let component = json!({ "snapshot": snapshot, "updates": {}, "calls": [] });
    send(json!({ "components": [component, component] }))
        .await
        .assert_status(422);

    send(update_body(&snapshot, json!({ "form.title.deep": "x" }), json!([])))
        .await
        .assert_status(422);

    send(update_body(&snapshot, json!({ "form.title": "x" }), json!([])))
        .await
        .assert_ok();
}

#[laravel::test]
async fn oversized_bodies_get_a_413() {
    let app = common::configure()
        .with_envs([("LIVEWIRE_PAYLOAD_MAX_SIZE", "64")])
        .create();
    let snapshot = snapshot_of(&app, "counter").await;

    app.post("/livewire/update")
        .header("x-livewire", "1")
        .header("sec-fetch-site", "same-origin")
        .json(update_body(&snapshot, json!({}), json!([])))
        .await
        .assert_status(413);
}

#[laravel::test(app = common::create)]
async fn the_testing_endpoint_exists_only_in_the_testing_environment(app: Application) {
    app.post("/livewire/testing/mount")
        .header("sec-fetch-site", "same-origin")
        .json(json!({ "name": "counter" }))
        .await
        .assert_ok();

    let local = common::configure().with_envs([("APP_ENV", "local")]).create();
    local
        .post("/livewire/testing/mount")
        .header("sec-fetch-site", "same-origin")
        .json(json!({ "name": "counter" }))
        .await
        .assert_not_found();
}

#[laravel::test(app = common::create)]
async fn unknown_components_are_not_found(app: Application) {
    app.post("/livewire/testing/mount")
        .header("sec-fetch-site", "same-origin")
        .json(json!({ "name": "missing" }))
        .await
        .assert_not_found()
        .assert_error::<livewire::ComponentNotFound>();
}

#[laravel::test(app = common::create)]
async fn the_browser_cant_name_a_temporary_upload(app: Application) {
    let mut uploader = test(&app, "uploader").await;

    uploader
        .set("photo", "livewire-file:someone-elses.bin")
        .await
        .assert_status(419);
}
