use std::path::{Path, PathBuf};

use laravel::testing::prelude::*;
use livewire::Livewire;

/// An application whose base path is a fresh temporary directory, so generators write there.
fn app(name: &str) -> (Application, PathBuf) {
    let base = std::env::temp_dir().join(format!("laravel-livewire-generators-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("src")).unwrap();
    std::fs::write(base.join("src/lib.rs"), "pub mod app;\n").unwrap();

    let app = Application::configure()
        .for_testing(base.to_str().unwrap())
        .with_providers(|providers| {
            providers.add(Livewire::new());
        })
        .create();
    (app, base)
}

fn read(base: &Path, path: &str) -> String {
    std::fs::read_to_string(base.join(path)).unwrap_or_else(|error| panic!("can't read `{path}`: {error}"))
}

#[laravel::test]
async fn make_livewire_writes_a_component_a_view_and_registers_it() {
    let (app, base) = app("component");

    app.command("make:livewire posts.create")
        .await
        .assert_successful()
        .assert_error_output_contains("Created `src/livewire/posts_create.rs`.")
        .assert_error_output_contains("Created `resources/views/livewire/posts/create.html`.")
        .assert_error_output_contains("Add `pub mod livewire;` to src/lib.rs");

    let component = read(&base, "src/livewire/posts_create.rs");
    assert!(component.contains("pub struct PostsCreate {}"), "{component}");
    assert!(
        component.contains("#[livewire::component]\nimpl PostsCreate"),
        "{component}"
    );
    assert!(read(&base, "resources/views/livewire/posts/create.html").starts_with("<div>"));

    let module = read(&base, "src/livewire/mod.rs");
    assert!(module.contains("pub mod posts_create;"), "{module}");
    assert!(
        module.contains("        livewire::define::<posts_create::PostsCreate>(\"posts.create\"),"),
        "{module}"
    );

    app.command("make:livewire Counter --inline --test")
        .await
        .assert_successful();
    let module = read(&base, "src/livewire/mod.rs");
    assert!(module.find("pub mod counter;").unwrap() < module.find("pub mod posts_create;").unwrap());
    assert!(module.contains("livewire::define::<counter::Counter>(\"counter\"),"));
    assert!(read(&base, "src/livewire/counter.rs").contains("#[livewire::component(template = r#\""));
    assert!(!base.join("resources/views/livewire/counter.html").exists());
    assert!(read(&base, "tests/livewire_counter.rs").contains("livewire::testing::test(&app, \"counter\")"));

    app.command("make:livewire posts.create")
        .await
        .assert_exit_code(1)
        .assert_error_output_contains("already exists");
    app.command("make:livewire posts.create --force")
        .await
        .assert_successful();
    let module = read(&base, "src/livewire/mod.rs");
    assert_eq!(module.matches("posts_create::PostsCreate").count(), 1, "{module}");
}

#[laravel::test]
async fn livewire_make_is_an_alias() {
    let (app, base) = app("alias");
    std::fs::write(base.join("src/lib.rs"), "pub mod livewire;\n").unwrap();

    app.command("livewire:make show-post")
        .await
        .assert_successful()
        .assert_error_output_missing("Add `pub mod livewire;`");
    assert!(read(&base, "src/livewire/show_post.rs").contains("pub struct ShowPost {}"));
}
