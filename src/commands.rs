//! `make:livewire`, and the helpers it shares with generators of other packages, such as Volt's
//! `make:volt`.

use std::fs;
use std::path::{Path, PathBuf};

use laravel::console::{Console, clap};

use crate::config::LivewireConfig;

/// The names a generated component goes by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names {
    /// The component's name, such as `posts.create`.
    pub name: String,
    /// The Rust type, such as `PostsCreate`.
    pub type_name: String,
    /// The Rust module, such as `posts_create`.
    pub module: String,
    /// The view's path below the views directory, without the extension, such as
    /// `posts/create`.
    pub view: String,
}

impl Names {
    /// The names for what a developer typed: `posts.create`, `posts/create`, or `PostsCreate`.
    ///
    /// # Errors
    ///
    /// Fails when the input has no letters, or characters a name can't hold.
    pub fn parse(input: &str) -> laravel::Result<Self> {
        let mut name = String::new();
        let mut previous_lower = false;
        for character in input.trim().chars() {
            match character {
                '/' | '\\' | '.' => {
                    name.push('.');
                    previous_lower = false;
                }
                '_' | ' ' | '-' => {
                    name.push('-');
                    previous_lower = false;
                }
                upper if upper.is_ascii_uppercase() => {
                    if previous_lower {
                        name.push('-');
                    }
                    name.push(upper.to_ascii_lowercase());
                    previous_lower = false;
                }
                other if other.is_ascii_alphanumeric() => {
                    name.push(other);
                    previous_lower = true;
                }
                other => {
                    return Err(laravel::Error::msg(format!(
                        "`{input}` isn't a valid component name: it has `{other}`. Use a name like `posts.create`."
                    )));
                }
            }
        }
        let name = name
            .split('.')
            .map(|part| part.trim_matches('-'))
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(".");
        if !name.chars().next().is_some_and(|first| first.is_ascii_alphabetic()) {
            return Err(laravel::Error::msg(format!(
                "`{input}` isn't a valid component name. Use a name like `posts.create`."
            )));
        }
        let words: Vec<&str> = name.split(['.', '-']).filter(|word| !word.is_empty()).collect();
        let type_name = words
            .iter()
            .map(|word| {
                let mut characters = word.chars();
                characters
                    .next()
                    .map(|first| first.to_ascii_uppercase().to_string() + characters.as_str())
                    .unwrap_or_default()
            })
            .collect();
        let module = words.join("_");
        let view = name.replace('.', "/");
        Ok(Self {
            name,
            type_name,
            module,
            view,
        })
    }
}

/// Writes `contents` to `path`, refusing to overwrite unless `force`. Returns whether it wrote.
///
/// # Errors
///
/// Fails when the file can't be written.
pub fn write_file(
    console: &mut Console,
    base: &Path,
    path: &str,
    contents: &str,
    force: bool,
) -> laravel::Result<bool> {
    let file = base.join(path);
    if file.exists() && !force {
        console.error(format!("`{path}` already exists. Use --force to overwrite it."));
        return Ok(false);
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&file, contents)?;
    console.success(format!("Created `{path}`."));
    Ok(true)
}

/// Declares `module` in `{directory}/mod.rs`, and adds `definition` to its `components()` list,
/// creating the file when it's missing.
///
/// # Errors
///
/// Fails when the file can't be read or written.
pub fn register(base: &Path, directory: &str, module: &str, definition: &str) -> laravel::Result<()> {
    let file = base.join(directory).join("mod.rs");
    let existing = fs::read_to_string(&file).unwrap_or_else(|_| {
        "//! The application's Livewire components. `make:livewire` adds each new one here.\n\n\
         /// Every component, for `livewire::Livewire::new().components(crate::livewire::components())`.\n\
         pub fn components() -> Vec<livewire::Definition> {\n    vec![\n    ]\n}\n"
            .to_owned()
    });

    let mut lines: Vec<String> = existing.lines().map(str::to_owned).collect();
    let declaration = format!("pub mod {module};");
    if !lines.iter().any(|line| line.trim() == declaration) {
        let modules: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.starts_with("pub mod ") || line.starts_with("mod "))
            .map(|(index, _)| index)
            .collect();
        let at = modules
            .iter()
            .find(|index| lines[**index].as_str() > declaration.as_str())
            .copied()
            .or_else(|| modules.last().map(|last| last + 1));
        match at {
            Some(at) => lines.insert(at, declaration),
            None => {
                let after_docs = lines.iter().take_while(|line| line.starts_with("//!")).count();
                lines.insert(after_docs, String::new());
                lines.insert(after_docs + 1, declaration);
            }
        }
    }

    let entry = format!("        {definition},");
    if !lines.iter().any(|line| line.trim() == entry.trim()) {
        let start = lines
            .iter()
            .position(|line| line.contains("fn components()"))
            .ok_or_else(|| laravel::Error::msg(format!("`{}` has no `components()` function", file.display())))?;
        let open = (start..lines.len())
            .find(|index| lines[*index].contains("vec!["))
            .ok_or_else(|| {
                laravel::Error::msg(format!(
                    "`components()` in `{}` doesn't return a `vec![]`",
                    file.display()
                ))
            })?;
        let close = (open + 1..lines.len())
            .find(|index| lines[*index].trim_start().starts_with(']'))
            .ok_or_else(|| {
                laravel::Error::msg(format!(
                    "`components()` in `{}` doesn't close its `vec![]`",
                    file.display()
                ))
            })?;
        lines.insert(close, entry);
    }

    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&file, format!("{}\n", lines.join("\n")))?;
    Ok(())
}

/// Notes what the application still has to do for the generated module to compile and load.
pub fn next_steps(console: &mut Console, base: &Path, directory: &str) {
    let module = directory.trim_start_matches("src/").replace('/', "::");
    let lib = fs::read_to_string(base.join("src/lib.rs")).unwrap_or_default();
    let root = module.split("::").next().unwrap_or_default().to_owned();
    let declared = lib.lines().any(|line| {
        let line = line.trim().trim_start_matches("pub ");
        line == format!("mod {root};") || line == format!("mod {root} {{")
    });
    if !declared {
        console.note(
            "Next",
            format!("Add `pub mod {root};` to src/lib.rs so the new module compiles."),
        );
    }
    console.note(
        "Register",
        format!(
            "Add `livewire::Livewire::new().components(crate::{module}::components())` to the providers in src/app.rs."
        ),
    );
}

fn base_path() -> PathBuf {
    laravel::config().app.base_path.clone()
}

/// Create a new Livewire component.
#[derive(clap::Parser)]
#[command(name = "make:livewire", visible_alias = "livewire:make")]
pub struct MakeLivewire {
    /// The component's name, such as `posts.create`.
    name: String,
    /// Put the template in the component instead of a view.
    #[arg(long)]
    inline: bool,
    /// Also write a test for the component.
    #[arg(long)]
    test: bool,
    /// Overwrite files that exist.
    #[arg(long)]
    force: bool,
}

#[laravel::console::command]
impl MakeLivewire {
    async fn handle(self, console: &mut Console) -> laravel::Result<u8> {
        let config = laravel::config().section::<LivewireConfig>().clone();
        let names = Names::parse(&self.name)?;
        let base = base_path();
        let directory = config.class_path.clone();

        let component = component_source(&names, self.inline);
        let component_path = format!("{directory}/{}.rs", names.module);
        if !write_file(console, &base, &component_path, &component, self.force)? {
            return Ok(1);
        }
        if !self.inline {
            let view_path = format!(
                "resources/views/{}/{}.html",
                config.view_path.replace('.', "/"),
                names.view
            );
            write_file(console, &base, &view_path, VIEW, self.force)?;
        }
        if self.test {
            let test_path = format!("tests/livewire_{}.rs", names.module);
            write_file(console, &base, &test_path, &test_source(&names), self.force)?;
        }
        register(
            &base,
            &directory,
            &names.module,
            &format!(
                "livewire::define::<{}::{}>(\"{}\")",
                names.module, names.type_name, names.name
            ),
        )?;
        next_steps(console, &base, &directory);
        Ok(0)
    }
}

const VIEW: &str = "<div>\n    {# Simplicity is the ultimate sophistication. #}\n</div>\n";

fn component_source(names: &Names, inline: bool) -> String {
    let attribute = if inline {
        "#[livewire::component(template = r#\"\n    <div>\n        {# Simplicity is the ultimate sophistication. #}\n    </div>\n\"#)]".to_owned()
    } else {
        "#[livewire::component]".to_owned()
    };
    format!(
        r#"use serde::{{Deserialize, Serialize}};

/// The `{name}` component.
#[derive(Debug, Default, Serialize, Deserialize, livewire::Properties)]
pub struct {ty} {{}}

{attribute}
impl {ty} {{
    pub fn mount(&mut self) {{}}
}}
"#,
        name = names.name,
        ty = names.type_name,
    )
}

fn test_source(names: &Names) -> String {
    format!(
        r#"use laravel::testing::prelude::*;

#[laravel::test]
async fn the_{module}_component_renders(app: Application) {{
    livewire::testing::test(&app, "{name}").await.assert_status(200);
}}
"#,
        module = names.module,
        name = names.name,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_from_dotted_slashed_or_studly_input() {
        let names = Names::parse("posts.create").unwrap();
        assert_eq!(names.type_name, "PostsCreate");
        assert_eq!(names.module, "posts_create");
        assert_eq!(names.view, "posts/create");

        assert_eq!(Names::parse("Posts/CreateForm").unwrap().name, "posts.create-form");
        assert_eq!(Names::parse("ShowPost").unwrap().type_name, "ShowPost");
        assert!(Names::parse("1st").is_err());
        assert!(Names::parse("bad name!").is_err());
    }
}
