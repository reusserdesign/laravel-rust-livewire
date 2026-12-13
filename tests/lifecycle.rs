mod common;

use laravel::testing::prelude::*;
use livewire::Params;
use livewire::testing::{test, test_with};
use serde_json::json;

#[laravel::test(app = common::create)]
async fn mounting_runs_boot_mount_rendering_and_dehydrate_in_order(app: Application) {
    let mut lifecycle = test_with(&app, "lifecycle", Params::new().with("name", "Taylor")).await;

    lifecycle.assert_set("log", json!(["mount:Taylor:true", "rendering", "dehydrate:1"]));
    lifecycle.assert_set("name", "Taylor");
}

#[laravel::test(app = common::create)]
async fn updates_run_hydrate_updating_and_updated_hooks_in_order(app: Application) {
    let mut lifecycle = test_with(&app, "lifecycle", Params::new().with("name", "Taylor")).await;

    lifecycle.call("clear").await;
    lifecycle.set("name", "Abigail").await;
    lifecycle.assert_set(
        "log",
        json!([
            "rendering",
            "dehydrate:1",
            "hydrate",
            "hydrate_name:Taylor",
            "updating:name:\"Abigail\"",
            "updating_name:Abigail:Taylor",
            "updated:name",
            "updated_name:Abigail",
            "rendering",
            "dehydrate:1",
        ]),
    );
}

#[laravel::test(app = common::create)]
async fn nested_paths_reach_the_propertys_hooks_and_the_nested_ones(app: Application) {
    let mut lifecycle = test(&app, "lifecycle").await;

    lifecycle.call("clear").await;
    lifecycle
        .set("form.title", "Hello")
        .await
        .assert_set("form.title", "Hello");
    let log = lifecycle.get("log");
    let log: Vec<&str> = log
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry.as_str())
        .collect();
    assert!(log.contains(&"updated:form.title"), "{log:?}");
    assert!(log.contains(&"updated_form:title:\"Hello\""), "{log:?}");
    assert!(log.contains(&"updated_form_title:Hello"), "{log:?}");
}

#[laravel::test(app = common::create)]
async fn every_update_applies_before_the_first_updated_hook(app: Application) {
    let mut lifecycle = test(&app, "lifecycle").await;

    lifecycle.call("clear").await;
    lifecycle
        .set_many(json!({ "name": "Taylor", "form.title": "Hi" }))
        .await;
    let log = lifecycle.get("log");
    let log: Vec<&str> = log
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry.as_str())
        .collect();
    let last_updating = log.iter().rposition(|entry| entry.starts_with("updating")).unwrap();
    let first_updated = log.iter().position(|entry| entry.starts_with("updated")).unwrap();
    assert!(last_updating < first_updated, "{log:?}");
}

#[laravel::test(app = common::create)]
async fn skipped_fields_reset_on_every_request(app: Application) {
    let mut lifecycle = test(&app, "lifecycle").await;

    lifecycle.call("clear").await;
    lifecycle.refresh().await;
    let log = lifecycle.get("log");
    assert!(
        log.as_array().unwrap().iter().any(|entry| entry == "dehydrate:1"),
        "{log}"
    );
}

#[laravel::test(app = common::create)]
async fn the_exception_hook_may_handle_an_error(app: Application) {
    let mut failing = test(&app, "failing").await;

    failing
        .call("recoverable")
        .await
        .assert_status(200)
        .assert_set("handled", true);
    failing.call("explode").await.assert_status(500);
}

#[laravel::test(app = common::create)]
async fn validation_errors_from_actions_render_with_the_component(app: Application) {
    let mut post = test(&app, "create-post").await;

    post.call("save")
        .await
        .assert_status(200)
        .assert_has_errors(&["title"])
        .assert_has_error_message("title", "The title field is required.")
        .assert_see("The title field is required.")
        .assert_set("saved", false)
        .assert_no_redirect();

    post.set("title", "Hello").await.assert_has_no_errors();
    post.call("save")
        .await
        .assert_has_no_errors()
        .assert_set("saved", true)
        .assert_dispatched("post-created")
        .assert_dispatched_with("post-created", json!({ "title": "Hello" }))
        .assert_redirect("/posts");
}

#[laravel::test(app = common::create)]
async fn validate_only_keeps_the_other_fields_errors(app: Application) {
    let mut post = test(&app, "create-post").await;

    post.call("fail_manually").await.assert_has_errors(&["title"]);
    post.set("title", "A title that is much too long for the rule").await;
    post.assert_has_errors(&["title"])
        .assert_has_error_message("title", "The title field must not be greater than 20 characters.");
    post.set("title", "Fine").await.assert_has_no_errors();
}

#[laravel::test(app = common::create)]
async fn rules_validate_the_properties_as_rules_does(app: Application) {
    let mut post = test(&app, "create-post").await;

    post.set("title", "Hi").await;
    post.call("check").await.assert_has_errors(&["title"]);
    post.set("title", "Hello").await;
    post.call("check").await.assert_has_no_errors();
}

#[laravel::test(app = common::create)]
async fn actions_may_return_a_redirect(app: Application) {
    let mut post = test(&app, "create-post").await;

    post.call("redirect_away").await.assert_redirect("/elsewhere");
    assert!(post.effects()["html"].is_null());
}

#[laravel::test(app = common::create)]
async fn locked_properties_refuse_updates(app: Application) {
    let mut locked = test(&app, "locked").await;

    locked
        .assert_set("id", 42)
        .set("title", "Hello")
        .await
        .assert_set("title", "Hello");
    locked.set("id", 7).await.assert_status(500);
    locked.assert_set("id", 42);
}

#[laravel::test(app = common::create)]
async fn unknown_properties_refuse_updates(app: Application) {
    let mut counter = test(&app, "counter").await;

    counter.set("nope", 1).await.assert_status(500);
}
