#![allow(dead_code)]

use laravel::foundation::ApplicationBuilder;
use laravel::http::{Redirect, Request};
use laravel::testing::prelude::*;
use laravel::validation::{Rule, Rules, Validate};
use livewire::{Livewire, Params, Render, TemporaryUpload, Wire};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"))
        .with_envs([("APP_URL", "http://localhost")])
        .with_providers(|providers| {
            providers.add(Livewire::new().components(components()));
        })
        .with_routing(|routing, _| {
            routing.web(|route| {
                route.view("/welcome", "welcome");
                route.view("/plain", "plain");
                livewire::route(route, "/counter", "counter");
                livewire::route(route, "/posts/{post}", "show-post");
                livewire::route(route, "/guarded", "guarded");
                route.get("/mounted", async |request: Request| -> laravel::Result<String> {
                    let manager = livewire::manager().await?;
                    manager.mount(&request, "counter", Params::new().with("count", 3)).await
                });
            });
        })
}

pub fn create() -> Application {
    configure().create()
}

pub fn components() -> Vec<livewire::Definition> {
    vec![
        livewire::define::<Counter>("counter"),
        livewire::define::<CreatePost>("create-post"),
        livewire::define::<Lifecycle>("lifecycle"),
        livewire::define::<Inline>("inline"),
        livewire::define::<Parent>("parent"),
        livewire::define::<Item>("item"),
        livewire::define::<Toggle>("toggle"),
        livewire::define::<Listener>("listener"),
        livewire::define::<Locked>("locked"),
        livewire::define::<ShowPost>("show-post"),
        livewire::define::<Guarded>("guarded"),
        livewire::define::<Failing>("failing"),
        livewire::define::<LazyCard>("lazy-card"),
        livewire::define::<Uploader>("uploader"),
        livewire::define::<Dynamic>("dynamic"),
        livewire::define_with("seeded", || Counter { count: 10 }),
    ]
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Counter {
    pub count: i64,
}

#[livewire::component]
impl Counter {
    pub fn increment(&mut self) {
        self.count += 1;
    }

    pub fn add(&mut self, by: i64) -> i64 {
        self.count += by;
        self.count
    }

    pub async fn reset_to(&mut self, wire: &mut Wire, value: Option<i64>) {
        self.count = value.unwrap_or_default();
        wire.js("console.log('reset')");
    }

    #[renderless]
    pub fn ping(&self) -> &'static str {
        "pong"
    }

    #[computed]
    fn double(&self) -> i64 {
        self.count * 2
    }

    fn helper(&mut self) {
        self.count = 1000;
    }
}

#[derive(Debug, Default, Serialize, Deserialize, Validate, livewire::Properties)]
pub struct CreatePost {
    #[validate(required, max_length(20))]
    pub title: String,
    pub saved: bool,
}

#[livewire::component]
impl CreatePost {
    pub async fn save(&mut self, wire: &mut Wire) -> laravel::Result<()> {
        wire.validate(self).await?;
        self.saved = true;
        wire.dispatch("post-created", json!({ "title": self.title }));
        wire.redirect("/posts");
        Ok(())
    }

    pub async fn check(&mut self, wire: &mut Wire) -> laravel::Result<()> {
        let rules = Rules::new().field("title", [Rule::required(), Rule::min_length(3)]);
        wire.validate_rules(self, &rules).await
    }

    pub async fn updated_title(&mut self, wire: &mut Wire) -> laravel::Result<()> {
        wire.validate_only(self, "title").await
    }

    pub fn fail_manually(&mut self, wire: &mut Wire) {
        wire.add_error("title", "Pick another title.");
    }

    pub fn redirect_away(&mut self) -> Redirect {
        Redirect::to("/elsewhere")
    }
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Lifecycle {
    pub log: Vec<String>,
    pub name: String,
    pub form: Form,
    #[serde(skip)]
    pub transient: i64,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Form {
    pub title: String,
}

#[livewire::component(template = r#"<div>{{ log|join(",") }}</div>"#)]
impl Lifecycle {
    pub fn boot(&mut self) {
        self.transient += 1;
    }

    pub fn mount(&mut self, name: Option<String>, wire: &Wire) {
        self.log
            .push(format!("mount:{}:{}", name.unwrap_or_default(), wire.is_mounting()));
    }

    pub fn hydrate(&mut self) {
        self.log.push("hydrate".into());
    }

    pub fn hydrate_name(&mut self, value: String) {
        self.log.push(format!("hydrate_name:{value}"));
    }

    pub fn updating(&mut self, path: String, value: Value) {
        self.log.push(format!("updating:{path}:{value}"));
    }

    pub fn updating_name(&mut self, value: String) {
        self.log.push(format!("updating_name:{value}:{}", self.name));
    }

    pub fn updated(&mut self, path: &str) {
        self.log.push(format!("updated:{path}"));
    }

    pub fn updated_name(&mut self, value: String) {
        self.log.push(format!("updated_name:{value}"));
    }

    pub fn updated_form(&mut self, value: Value, key: String) {
        self.log.push(format!("updated_form:{key}:{value}"));
    }

    pub fn updated_form_title(&mut self, value: String) {
        self.log.push(format!("updated_form_title:{value}"));
    }

    pub fn rendering(&mut self) {
        self.log.push("rendering".into());
    }

    pub fn dehydrate(&mut self) {
        self.log.push(format!("dehydrate:{}", self.transient));
    }

    pub fn clear(&mut self) {
        self.log.clear();
    }
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Inline {
    pub greeting: String,
}

#[livewire::component]
impl Inline {
    pub fn mount(&mut self) {
        self.greeting = "Hello".into();
    }

    pub fn render(&self) -> Render {
        livewire::template(
            r#"<section><p>{{ greeting }}, {{ name }}!</p><a href="{{ url("/home") }}">Home</a></section>"#,
        )
        .with("name", "Taylor")
    }
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Parent {
    pub label: String,
    pub parent_count: i64,
    pub items: Vec<i64>,
}

#[livewire::component]
impl Parent {
    pub fn mount(&mut self) {
        self.label = "A".into();
        self.parent_count = 5;
        self.items = vec![1, 2];
    }

    pub fn rename(&mut self, label: String) {
        self.label = label;
    }

    pub fn add_item(&mut self) {
        self.items.push(3);
    }
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Item {
    pub label: i64,
}

#[livewire::component]
impl Item {}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Toggle {
    pub open: bool,
}

#[livewire::component]
impl Toggle {}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Listener {
    pub heard: Vec<String>,
}

#[livewire::component(template = r#"<div>{{ heard|length }}</div>"#)]
impl Listener {
    #[on("post-created", "post-updated")]
    pub fn remember(&mut self, title: String) {
        self.heard.push(title);
    }

    #[on("bulk")]
    pub fn remember_all(&mut self, payload: Value) {
        self.heard.push(payload.to_string());
    }
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Locked {
    #[locked]
    pub id: i64,
    pub title: String,
}

#[livewire::component(template = r#"<div>{{ id }}: {{ title }}</div>"#)]
impl Locked {
    pub fn mount(&mut self) {
        self.id = 42;
    }
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct ShowPost {
    pub post: i64,
}

#[livewire::component(template = r#"<article>Post {{ post }}</article>"#, layout = "layouts.app")]
impl ShowPost {
    fn title(&self) -> String {
        format!("Post {}", self.post)
    }
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Guarded {}

#[livewire::component(template = "<div>Secret</div>", title = "Guarded")]
impl Guarded {
    pub fn mount(&mut self, wire: &mut Wire) {
        wire.redirect("/login");
    }
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Failing {
    pub handled: bool,
}

#[livewire::component(template = "<div>{{ handled }}</div>")]
impl Failing {
    pub fn explode(&mut self) -> laravel::Result<()> {
        Err(laravel::Error::msg("boom"))
    }

    pub fn recoverable(&mut self) -> laravel::Result<()> {
        Err(laravel::abort_with(409, "recoverable"))
    }

    pub fn exception(&mut self, error: &laravel::Error) -> laravel::Result<()> {
        if error.status() == 409 {
            self.handled = true;
            return Ok(());
        }
        Err(error.clone())
    }
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct LazyCard {
    pub title: String,
}

#[livewire::component(lazy, template = "<div>Card {{ title }}</div>")]
impl LazyCard {
    pub fn mount(&mut self, title: String) {
        self.title = title.to_uppercase();
    }

    pub fn placeholder(&self) -> Render {
        livewire::view("lazy-placeholder")
    }
}

#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct Uploader {
    pub photo: Option<TemporaryUpload>,
    pub photos: Vec<TemporaryUpload>,
    pub stored: Option<String>,
}

#[livewire::component(template = r#"<div>{{ photo or "none" }}</div>"#)]
impl Uploader {
    pub async fn save(&mut self) -> laravel::Result<()> {
        if let Some(photo) = &self.photo {
            self.stored = Some(photo.store_as("photos", "avatar.png").await?);
        }
        Ok(())
    }

    pub async fn describe(&self) -> laravel::Result<String> {
        match &self.photo {
            Some(photo) => Ok(format!(
                "{} {} {}",
                photo.client_name().await?,
                photo.size().await?,
                photo.extension().await?
            )),
            None => Ok(String::new()),
        }
    }
}

/// A component that implements `Component` itself, as packages such as Volt do.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Dynamic {
    pub total: i64,
}

impl livewire::Component for Dynamic {
    fn state(&self) -> laravel::Result<livewire::State> {
        Ok(json!({ "total": self.total }).as_object().cloned().unwrap_or_default())
    }

    fn restore(&mut self, state: livewire::State) -> laravel::Result<()> {
        self.total = state.get("total").and_then(Value::as_i64).unwrap_or_default();
        Ok(())
    }

    async fn call<'a>(
        &'a mut self,
        method: &'a str,
        cx: livewire::Invocation<'a>,
    ) -> laravel::Result<livewire::Called> {
        match method {
            "add" => {
                let amount: i64 = cx.args.decode(0, "amount")?;
                self.total += amount;
                Ok(livewire::Called::Returned(json!(self.total)))
            }
            _ => Ok(livewire::Called::NotFound),
        }
    }

    async fn render<'a>(&'a mut self, _cx: livewire::Invocation<'a>) -> laravel::Result<Render> {
        Ok(livewire::template("<div>Total {{ total }}</div>"))
    }
}
