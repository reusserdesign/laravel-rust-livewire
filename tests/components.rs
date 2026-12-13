mod common;

use laravel::testing::prelude::*;
use livewire::Params;
use livewire::testing::{test, test_with};
use serde_json::json;

#[laravel::test(app = common::create)]
async fn a_component_renders_with_its_snapshot(app: Application) {
    let mut counter = test(&app, "counter").await;

    counter
        .assert_see("Count: 0")
        .assert_see("Double: 0")
        .assert_see_html(r#"wire:click="increment""#)
        .assert_set("count", 0);
    assert!(counter.html().contains("wire:snapshot="));
    assert!(counter.html().contains("wire:effects="));
    assert!(counter.html().contains(&format!(r#"wire:id="{}""#, counter.id())));
    assert!(counter.html().contains(r#"wire:name="counter""#));
}

#[laravel::test(app = common::create)]
async fn actions_change_properties_and_render_again(app: Application) {
    let mut counter = test(&app, "counter").await;

    counter
        .call("increment")
        .await
        .assert_set("count", 1)
        .assert_see("Count: 1");
    counter.call("increment").await.assert_see("Double: 4");
    counter
        .call_with("add", [5])
        .await
        .assert_set("count", 7)
        .assert_returned(7);
}

#[laravel::test(app = common::create)]
async fn mount_parameters_fill_matching_properties(app: Application) {
    let mut counter = test_with(&app, "counter", Params::new().with("count", 5)).await;
    counter.assert_set("count", 5).assert_see("Double: 10");

    let mut seeded = test(&app, "seeded").await;
    seeded.assert_set("count", 10);
}

#[laravel::test(app = common::create)]
async fn properties_update_from_the_browser_with_form_text_converted(app: Application) {
    let mut counter = test(&app, "counter").await;

    counter
        .set("count", "12")
        .await
        .assert_set("count", 12)
        .assert_see("Count: 12");
    counter.set("count", 3).await.assert_set("count", 3);
}

#[laravel::test(app = common::create)]
async fn optional_arguments_take_none_and_actions_reach_the_wire(app: Application) {
    let mut counter = test_with(&app, "counter", Params::new().with("count", 4)).await;

    counter
        .call("reset_to")
        .await
        .assert_set("count", 0)
        .assert_js("console.log('reset')");
    counter.call_with("reset_to", [9]).await.assert_set("count", 9);
}

#[laravel::test(app = common::create)]
async fn renderless_actions_keep_the_html(app: Application) {
    let mut counter = test(&app, "counter").await;

    counter.call("ping").await.assert_returned("pong");
    assert!(counter.effects()["html"].is_null());
}

#[laravel::test(app = common::create)]
async fn only_public_actions_may_be_called(app: Application) {
    let mut counter = test(&app, "counter").await;

    counter.call("helper").await.assert_status(500);
    counter.call("double").await.assert_status(500);
    counter.call("mount").await.assert_status(500);
    counter.call("missing").await.assert_status(500).assert_set("count", 0);
}

#[laravel::test(app = common::create)]
async fn magic_actions_set_toggle_and_refresh(app: Application) {
    let mut toggle = test(&app, "toggle").await;

    toggle
        .assert_see("Closed")
        .toggle("open")
        .await
        .assert_set("open", true)
        .assert_see("Open");
    toggle.refresh().await.assert_see("Open");

    let mut counter = test(&app, "counter").await;
    let snapshot = counter.html().to_owned();
    assert!(!snapshot.is_empty());
    counter
        .call_with("$set", json!(["count", 8]))
        .await
        .assert_set("count", 8);
}

#[laravel::test(app = common::create)]
async fn inline_templates_render_with_laravels_helpers(app: Application) {
    let mut inline = test(&app, "inline").await;

    inline
        .assert_see("Hello, Taylor!")
        .assert_see_html(r#"href="http://localhost/home""#)
        .assert_see_html("<section wire:snapshot=");
}

#[laravel::test(app = common::create)]
async fn components_that_implement_the_trait_themselves_work(app: Application) {
    let mut dynamic = test(&app, "dynamic").await;

    dynamic.assert_see("Total 0");
    dynamic
        .call_with("add", [4])
        .await
        .assert_set("total", 4)
        .assert_returned(4)
        .assert_see("Total 4");
}

#[laravel::test(app = common::create)]
async fn entangle_names_the_component(app: Application) {
    let mut toggle = test(&app, "toggle").await;
    let id = toggle.id().to_owned();

    toggle.assert_see_html(&format!(
        "window.Livewire.find(&#039;{id}&#039;).entangle(&#039;open&#039;)"
    ));
}
