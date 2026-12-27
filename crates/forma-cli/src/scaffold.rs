//! `forma new <name> [--dir <path>]`: scaffold a starter FormaUI Rust app.

use std::fs;
use std::path::{Path, PathBuf};

use crate::{CliError, EXIT_IO, EXIT_USAGE};

/// Configuration for `forma new`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScaffoldConfig {
    /// Crate/application name.
    pub name: String,
    /// Target directory to initialize.
    pub dir: PathBuf,
}

/// Validate that `name` is a safe ASCII crate identifier without path traversal.
pub fn validate_app_name(name: &str) -> Result<(), CliError> {
    if name.is_empty() {
        return Err(CliError::usage("app name must not be empty"));
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err(CliError::usage(format!(
            "app name `{name}` must not contain path separators or `..`"
        )));
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err(CliError::usage("app name must not be empty"));
    };
    if !first.is_ascii_alphabetic() {
        return Err(CliError::usage(format!(
            "app name `{name}` must start with an ASCII letter"
        )));
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
        return Err(CliError::usage(format!(
            "app name `{name}` may only contain ASCII letters, digits, `-` and `_`"
        )));
    }
    Ok(())
}

/// Generate a starter FormaUI project (`Cargo.toml`, `src/main.rs`, `AGENTS.md`).
pub fn run_scaffold(cfg: &ScaffoldConfig) -> Result<String, CliError> {
    validate_app_name(&cfg.name)?;
    ensure_empty_dir(&cfg.dir)?;
    let src_dir = cfg.dir.join("src");
    fs::create_dir_all(&src_dir).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("failed to create `{}`: {e}", src_dir.display()),
        )
    })?;

    let cargo_toml = format!(
        "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2024\"\nlicense = \"MIT OR Apache-2.0\"\n\n[dependencies]\nforma-kernel = {{ path = \"../crates/forma-kernel\" }}\nforma-layout = {{ path = \"../crates/forma-layout\" }}\nforma-rust-dsl = {{ path = \"../crates/forma-rust-dsl\" }}\n",
        cfg.name
    );
    let main_rs = r#"//! Starter FormaUI application using `ViewContext` + `MountedApp::mount` + `TestApp`.

use forma_kernel::{ReactiveGraph, Role};
use forma_layout::Size;
use forma_rust_dsl::prelude::*;

fn build_view(cx: &ViewContext, count: Binding<i32>) -> Result<View, FormaError> {
    let value = count.get()?;
    let inc = count.clone();
    let on_inc = Modifier::new().on_click(cx, move || {
        let _ = inc.update(|v| *v += 1);
    });
    Ok(column(
        12.0,
        (
            title("FormaUI Starter"),
            text(format!("Count: {value}")),
            button("Increment", on_inc),
        ),
    ))
}

fn main() -> Result<(), FormaError> {
    let graph = ReactiveGraph::new();
    let cx = ViewContext::new(graph);
    let count = cx.signal(0_i32)?;
    let engine = FrameEngine::new(Size {
        width: 320.0,
        height: 240.0,
    });
    let view_cx = cx.clone();
    let view_count = count.clone();
    let mut app = MountedApp::mount(engine, cx, move || {
        build_view(&view_cx, view_count.clone())
    })?;
    let _ = app.tick(&[])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn increment_button_updates_counter() {
        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph.clone());
        let count = cx.signal(0_i32).expect("signal");
        let view_count = count.clone();
        let mut app = TestApp::new(Size { width: 320.0, height: 240.0 }, graph, move || {
            let value = view_count.get().unwrap_or(0);
            let mut root = Element::new(Role::Generic, "app-root");
            root.width = Some(320.0);
            root.height = Some(240.0);
            root.children
                .push(View::Text(Text::new(format!("Count: {value}"))));
            root.children
                .push(View::Button(Button::new("Increment").action("inc")));
            View::Element(root)
        })
        .expect("mount");
        let inc = count.clone();
        app.on_action("inc", move || {
            let _ = inc.update(|v| *v += 1);
        });
        app.click_label("Increment").expect("click");
        assert_eq!(count.get().expect("read"), 1);
    }
}
"#;
    let agents_md = format!(
        "# {} Agent Guide\n\nStarter FormaUI application (MIT OR Apache-2.0).\n\n## Workflow\n\n1. Build: `cargo build`\n2. Headless semantic tests: `cargo test`\n3. Ergonomics audit: `forma test --json`\n\n## Rules\n\n- Every interactive node must carry a `Role` and non-empty `AccessibleName`.\n- Prefer `MountedApp` + `TestApp` over manual engine boilerplate.\n- Keep library code free of `unwrap()`/`expect()` and `unsafe`.\n",
        cfg.name
    );

    let files = [
        (cfg.dir.join("Cargo.toml"), cargo_toml.as_str()),
        (src_dir.join("main.rs"), main_rs),
        (cfg.dir.join("AGENTS.md"), agents_md.as_str()),
    ];
    let mut summary = format!("scaffolded `{}` at {}\n", cfg.name, cfg.dir.display());
    for (path, content) in files {
        fs::write(&path, content).map_err(|e| {
            CliError::new(
                EXIT_IO,
                format!("failed to write `{}`: {e}", path.display()),
            )
        })?;
        summary.push_str(&format!("  created {}\n", path.display()));
    }
    Ok(summary)
}

fn ensure_empty_dir(dir: &Path) -> Result<(), CliError> {
    if !dir.exists() {
        return Ok(());
    }
    if !dir.is_dir() {
        return Err(CliError::new(
            EXIT_IO,
            format!("target `{}` exists and is not a directory", dir.display()),
        ));
    }
    let mut entries = fs::read_dir(dir)
        .map_err(|e| CliError::new(EXIT_IO, format!("failed to read `{}`: {e}", dir.display())))?;
    if entries.next().is_some() {
        return Err(CliError::new(
            EXIT_IO,
            format!("target directory `{}` is not empty", dir.display()),
        ));
    }
    Ok(())
}

/// Parse `forma new` CLI arguments.
pub fn parse_args(args: &[String]) -> Result<ScaffoldConfig, CliError> {
    let Some(name) = args.first().map(String::as_str) else {
        return Err(CliError::new(
            EXIT_USAGE,
            "usage: forma new <name> [--dir <path>]",
        ));
    };
    validate_app_name(name)?;
    let mut dir = PathBuf::from(name);
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--dir" => {
                i += 1;
                let raw = args
                    .get(i)
                    .ok_or_else(|| CliError::usage("--dir requires a value"))?;
                dir = PathBuf::from(raw);
            }
            other => return Err(CliError::usage(format!("unknown new flag `{other}`"))),
        }
        i += 1;
    }
    Ok(ScaffoldConfig {
        name: name.to_owned(),
        dir,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("forma-scaffold-{tag}-{nanos}"))
    }

    #[test]
    fn rejects_invalid_app_names() {
        for bad in ["", "../bad", "123bad", "a/b", "foo bar"] {
            assert!(
                validate_app_name(bad).is_err(),
                "expected reject for `{bad}`"
            );
        }
        assert!(validate_app_name("my_app-1").is_ok());
    }

    #[test]
    fn scaffolds_starter_project_and_refuses_non_empty_dir() {
        let dir = temp_dir("ok");
        let cfg = ScaffoldConfig {
            name: "hello-forma".to_owned(),
            dir: dir.clone(),
        };
        let out = run_scaffold(&cfg).unwrap();
        assert!(out.contains("Cargo.toml"));
        assert!(dir.join("Cargo.toml").exists());
        assert!(dir.join("src/main.rs").exists());
        let agents = fs::read_to_string(dir.join("AGENTS.md")).unwrap();
        assert!(agents.len() < 1200);
        assert!(run_scaffold(&cfg).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
