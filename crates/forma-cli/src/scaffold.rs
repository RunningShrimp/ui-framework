//! `forma new <name> [--template desktop|hmi|agent-tool] [--with-ts] [--dir <path>]`:
//! scaffold a starter FormaUI app with valid DTCG 2025.10 tokens and `.forma/llms-cache/` stub.

use std::fs;
use std::path::{Path, PathBuf};

use clap::{Args, Parser};

use crate::{CliError, EXIT_IO, EXIT_USAGE};

/// CLI arguments for `forma new` (`clap` derive).
#[derive(Args, Clone, Debug, PartialEq, Eq)]
pub struct NewArgs {
    /// Crate/application name.
    pub name: String,
    /// Target directory to initialize (defaults to `<name>`).
    #[arg(long)]
    pub dir: Option<PathBuf>,
    /// Template flavor (`desktop`, `hmi`, or `agent-tool`).
    #[arg(long, default_value = "desktop")]
    pub template: String,
    /// Also emit a starter Forma-TS `src/app.ts` counter stub.
    #[arg(long)]
    pub with_ts: bool,
}

/// Project template selected by `forma new --template`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ScaffoldTemplate {
    /// Cross-platform desktop starter using `ViewContext` + `MountedApp`.
    #[default]
    Desktop,
    /// Embedded / industrial HMI starter with high-contrast dark tokens and zero motion.
    Hmi,
    /// Agent-friendly tool starter with explicit semantic roles and command stubs.
    AgentTool,
}

impl ScaffoldTemplate {
    /// Stable CLI identifier for this template.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Hmi => "hmi",
            Self::AgentTool => "agent-tool",
        }
    }

    /// Parse `--template` value (`desktop`, `hmi`, or `agent-tool`).
    pub fn parse(raw: &str) -> Result<Self, CliError> {
        match raw {
            "desktop" => Ok(Self::Desktop),
            "hmi" => Ok(Self::Hmi),
            "agent-tool" => Ok(Self::AgentTool),
            other => Err(CliError::usage(format!(
                "unknown template `{other}` (expected desktop, hmi, or agent-tool)"
            ))),
        }
    }
}

/// Configuration for `forma new`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScaffoldConfig {
    /// Crate/application name.
    pub name: String,
    /// Target directory to initialize.
    pub dir: PathBuf,
    /// Template flavor (`desktop`, `hmi`, `agent-tool`).
    pub template: ScaffoldTemplate,
    /// Also emit a starter Forma-TS `src/app.ts` counter stub.
    pub with_ts: bool,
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

/// Generate a starter FormaUI project (`Cargo.toml`, `src/main.rs`, `tokens.dtcg.json`,
/// `AGENTS.md`, `.forma/llms-cache/README.md`, and optional `src/app.ts`).
pub fn run_scaffold(cfg: &ScaffoldConfig) -> Result<String, CliError> {
    validate_app_name(&cfg.name)?;
    ensure_empty_dir(&cfg.dir)?;

    let src_dir = cfg.dir.join("src");
    let llms_dir = cfg.dir.join(".forma").join("llms-cache");
    for dir in [&src_dir, &llms_dir] {
        fs::create_dir_all(dir).map_err(|e| {
            CliError::new(
                EXIT_IO,
                format!("failed to create `{}`: {e}", dir.display()),
            )
        })?;
    }

    let cargo_toml = format!(
        "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2024\"\nlicense = \"MIT OR Apache-2.0\"\n\n[dependencies]\nforma-kernel = {{ path = \"../crates/forma-kernel\" }}\nforma-layout = {{ path = \"../crates/forma-layout\" }}\nforma-rust-dsl = {{ path = \"../crates/forma-rust-dsl\" }}\n",
        cfg.name
    );
    let main_rs = template_main_rs(cfg.template);
    let dtcg_json = template_dtcg_json(&cfg.name, cfg.template);
    let agents_md = format!(
        "# {} Agent Guide\n\nStarter FormaUI application (`{}`, MIT OR Apache-2.0).\n\n## Workflow\n\n1. Build: `cargo build`\n2. Headless semantic tests: `cargo test`\n3. Cross-DLP audit: `forma test --matrix-dlp --json`\n\n## Rules\n\n- Every interactive node must carry a `Role` and non-empty `AccessibleName`.\n- Edit design tokens in `tokens.dtcg.json` (W3C DTCG 2025.10).\n- Keep library code free of `unwrap()`/`expect()` and `unsafe`.\n",
        cfg.name,
        cfg.template.as_str()
    );
    let llms_readme = format!(
        "# `.forma/llms-cache` ({})\n\nLocal cache of component `SKILL.md` and `llms-api.md` files synchronized with your lockfile.\n\n- Populate component docs with `forma dev --workbench --export-llms .forma/llms-cache`.\n- Recipe docs are written here automatically by `forma add <recipe>`.\n",
        cfg.name
    );

    let mut files: Vec<(PathBuf, String)> = vec![
        (cfg.dir.join("Cargo.toml"), cargo_toml),
        (src_dir.join("main.rs"), main_rs.to_owned()),
        (cfg.dir.join("tokens.dtcg.json"), dtcg_json),
        (cfg.dir.join("AGENTS.md"), agents_md),
        (llms_dir.join("README.md"), llms_readme),
    ];
    if cfg.with_ts {
        files.push((src_dir.join("app.ts"), template_app_ts(&cfg.name)));
    }

    let mut summary = format!(
        "scaffolded `{}` ({}) at {}\n",
        cfg.name,
        cfg.template.as_str(),
        cfg.dir.display()
    );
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

fn template_main_rs(template: ScaffoldTemplate) -> &'static str {
    match template {
        ScaffoldTemplate::Desktop => {
            r#"//! Starter FormaUI desktop application using `ViewContext` + `MountedApp::mount`.

use forma_kernel::ReactiveGraph;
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
            title("FormaUI Desktop"),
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
        width: 480.0,
        height: 320.0,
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
    use forma_kernel::Role;

    use super::*;

    #[test]
    fn increment_button_updates_counter() {
        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph.clone());
        let count = cx.signal(0_i32).expect("signal");
        let view_count = count.clone();
        let mut app = TestApp::new(Size { width: 480.0, height: 320.0 }, graph, move || {
            let value = view_count.get().unwrap_or(0);
            let mut root = Element::new(Role::Generic, "app-root");
            root.width = Some(480.0);
            root.height = Some(320.0);
            root.children
                .push(View::Text(Text::new(format!("Count: {value}"))));
            root.children
                .push(Button::new("Increment").action("inc").into());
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
"#
        }
        ScaffoldTemplate::Hmi => {
            r#"//! Starter FormaUI embedded/HMI application (high contrast, reduced motion).

use forma_kernel::ReactiveGraph;
use forma_layout::Size;
use forma_rust_dsl::prelude::*;

fn build_view(cx: &ViewContext, active: Binding<bool>) -> Result<View, FormaError> {
    let status = if active.get()? { "ONLINE" } else { "STANDBY" };
    let toggle = active.clone();
    let on_toggle = Modifier::new().on_click(cx, move || {
        let _ = toggle.update(|v| *v = !*v);
    });
    Ok(column(
        16.0,
        (
            title("HMI Panel"),
            text(format!("System status: {status}")),
            button("Toggle Power", on_toggle),
        ),
    ))
}

fn main() -> Result<(), FormaError> {
    let graph = ReactiveGraph::new();
    let cx = ViewContext::new(graph);
    let active = cx.signal(false)?;
    let engine = FrameEngine::new(Size {
        width: 800.0,
        height: 480.0,
    });
    let view_cx = cx.clone();
    let view_active = active.clone();
    let mut app = MountedApp::mount(engine, cx, move || {
        build_view(&view_cx, view_active.clone())
    })?;
    let _ = app.tick(&[])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use forma_kernel::Role;

    use super::*;

    #[test]
    fn toggle_power_switches_hmi_state() {
        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph.clone());
        let active = cx.signal(false).expect("signal");
        let view_active = active.clone();
        let mut app = TestApp::new(Size { width: 800.0, height: 480.0 }, graph, move || {
            let status = if view_active.get().unwrap_or(false) {
                "ONLINE"
            } else {
                "STANDBY"
            };
            let mut root = Element::new(Role::Generic, "hmi-root");
            root.width = Some(800.0);
            root.height = Some(480.0);
            root.children
                .push(View::Text(Text::new(format!("Status: {status}"))));
            root.children
                .push(Button::new("Toggle Power").action("toggle").into());
            View::Element(root)
        })
        .expect("mount");
        let toggle = active.clone();
        app.on_action("toggle", move || {
            let _ = toggle.update(|v| *v = !*v);
        });
        app.click_label("Toggle Power").expect("click");
        assert!(active.get().expect("read"));
    }
}
"#
        }
        ScaffoldTemplate::AgentTool => {
            r#"//! Starter FormaUI agent-tool application with explicit semantic roles and actions.

use forma_kernel::ReactiveGraph;
use forma_layout::Size;
use forma_rust_dsl::prelude::*;

fn build_view(cx: &ViewContext, runs: Binding<i32>) -> Result<View, FormaError> {
    let count = runs.get()?;
    let trigger = runs.clone();
    let on_run = Modifier::new().on_click(cx, move || {
        let _ = trigger.update(|v| *v += 1);
    });
    Ok(column(
        12.0,
        (
            title("Agent Tool"),
            text(format!("Completed runs: {count}")),
            button("Run Audit", on_run),
        ),
    ))
}

fn main() -> Result<(), FormaError> {
    let graph = ReactiveGraph::new();
    let cx = ViewContext::new(graph);
    let runs = cx.signal(0_i32)?;
    let engine = FrameEngine::new(Size {
        width: 640.0,
        height: 480.0,
    });
    let view_cx = cx.clone();
    let view_runs = runs.clone();
    let mut app = MountedApp::mount(engine, cx, move || {
        build_view(&view_cx, view_runs.clone())
    })?;
    let _ = app.tick(&[])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use forma_kernel::Role;

    use super::*;

    #[test]
    fn run_audit_increments_completed_runs() {
        let graph = ReactiveGraph::new();
        let cx = ViewContext::new(graph.clone());
        let runs = cx.signal(0_i32).expect("signal");
        let view_runs = runs.clone();
        let mut app = TestApp::new(Size { width: 640.0, height: 480.0 }, graph, move || {
            let count = view_runs.get().unwrap_or(0);
            let mut root = Element::new(Role::Generic, "agent-root");
            root.width = Some(640.0);
            root.height = Some(480.0);
            root.children
                .push(View::Text(Text::new(format!("Completed runs: {count}"))));
            root.children
                .push(Button::new("Run Audit").action("run_audit").into());
            View::Element(root)
        })
        .expect("mount");
        let trigger = runs.clone();
        app.on_action("run_audit", move || {
            let _ = trigger.update(|v| *v += 1);
        });
        app.click_label("Run Audit").expect("click");
        assert_eq!(runs.get().expect("read"), 1);
    }
}
"#
        }
    }
}

fn template_dtcg_json(name: &str, template: ScaffoldTemplate) -> String {
    let (accent_light, accent_dark, focus_kind, focus_width, radius_md) = match template {
        ScaffoldTemplate::Desktop => ("#2563eb", "#60a5fa", "ring", "2px", "8px"),
        ScaffoldTemplate::Hmi => ("#0284c7", "#38bdf8", "double-ring", "3px", "4px"),
        ScaffoldTemplate::AgentTool => ("#4f46e5", "#818cf8", "ring", "2px", "6px"),
    };
    format!(
        r##"{{
  "$id": "{name}-tokens",
  "color": {{
    "light": {{
      "background": {{ "$type": "color", "$value": "#f8fafc" }},
      "surface": {{ "$type": "color", "$value": "#ffffff" }},
      "elevated": {{ "$type": "color", "$value": "#f1f5f9" }},
      "text": {{ "$type": "color", "$value": "#0f172a" }},
      "text_muted": {{ "$type": "color", "$value": "#475569" }},
      "accent": {{ "$type": "color", "$value": "{accent_light}" }},
      "on_accent": {{ "$type": "color", "$value": "#ffffff" }},
      "danger": {{ "$type": "color", "$value": "#dc2626" }},
      "border": {{ "$type": "color", "$value": "#cbd5e1" }},
      "focus_ring": {{ "$type": "color", "$value": "{accent_light}" }},
      "surface_container": {{ "$type": "color", "$value": "#e2e8f0" }},
      "outline": {{ "$type": "color", "$value": "#94a3b8" }},
      "warning": {{ "$type": "color", "$value": "#d97706" }},
      "success": {{ "$type": "color", "$value": "#16a34a" }},
      "info": {{ "$type": "color", "$value": "#0284c7" }},
      "scrim": {{ "$type": "color", "$value": "#00000052" }},
      "shadow": {{ "$type": "color", "$value": "#00000020" }}
    }},
    "dark": {{
      "background": {{ "$type": "color", "$value": "#0a0c10" }},
      "surface": {{ "$type": "color", "$value": "#141820" }},
      "elevated": {{ "$type": "color", "$value": "#202632" }},
      "text": {{ "$type": "color", "$value": "#f4f7fc" }},
      "text_muted": {{ "$type": "color", "$value": "#bcc6d6" }},
      "accent": {{ "$type": "color", "$value": "{accent_dark}" }},
      "on_accent": {{ "$type": "color", "$value": "#080c12" }},
      "danger": {{ "$type": "color", "$value": "#f87171" }},
      "border": {{ "$type": "color", "$value": "#5c6c82" }},
      "focus_ring": {{ "$type": "color", "$value": "#facc15" }},
      "surface_container": {{ "$type": "color", "$value": "#27272a" }},
      "outline": {{ "$type": "color", "$value": "#71717a" }},
      "warning": {{ "$type": "color", "$value": "#f59e0b" }},
      "success": {{ "$type": "color", "$value": "#22c55e" }},
      "info": {{ "$type": "color", "$value": "#38bdf8" }},
      "scrim": {{ "$type": "color", "$value": "#0000008c" }},
      "shadow": {{ "$type": "color", "$value": "#0000006e" }}
    }}
  }},
  "spacing": {{
    "xs": {{ "$type": "dimension", "$value": "4px" }},
    "sm": {{ "$type": "dimension", "$value": "8px" }},
    "md": {{ "$type": "dimension", "$value": "12px" }},
    "lg": {{ "$type": "dimension", "$value": "20px" }}
  }},
  "radius": {{
    "sm": {{ "$type": "dimension", "$value": "4px" }},
    "md": {{ "$type": "dimension", "$value": "{radius_md}" }},
    "lg": {{ "$type": "dimension", "$value": "12px" }},
    "pill": {{ "$type": "dimension", "$value": "999px" }}
  }},
  "border": {{
    "width": {{ "$type": "dimension", "$value": "1px" }}
  }},
  "focus": {{
    "kind": {{ "$type": "string", "$value": "{focus_kind}" }},
    "width": {{ "$type": "dimension", "$value": "{focus_width}" }}
  }}
}}
"##
    )
}

fn template_app_ts(name: &str) -> String {
    format!(
        r#"// Starter Forma-TS counter module for `{name}`.
// Hot-reload (JS-compatible subset) with `forma dev --attach-port <PORT>` or `--attach unix://<PATH>`.

const count = FormaTS.signal(0, "count");

const app = FormaTS.defineView({{
  render: () =>
    FormaTS.column(
      {{ name: "{name}", role: "application", gap: 12, padding: 16 }},
      FormaTS.text(`Count: ${{count.get()}}`),
      FormaTS.button("Increment", () => {{
        count.set(count.get() + 1);
      }}),
    ),
}});

if (app.mount() < 0) {{
  throw new Error(forma.lastError());
}}
"#
    )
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

/// Convert parsed [`NewArgs`] into [`ScaffoldConfig`].
pub fn config_from_args(parsed: NewArgs) -> Result<ScaffoldConfig, CliError> {
    validate_app_name(&parsed.name)?;
    let template = ScaffoldTemplate::parse(&parsed.template)?;
    let dir = parsed.dir.unwrap_or_else(|| PathBuf::from(&parsed.name));
    Ok(ScaffoldConfig {
        name: parsed.name,
        dir,
        template,
        with_ts: parsed.with_ts,
    })
}

/// Parse `forma new` CLI arguments via `clap`.
pub fn parse_args(args: &[String]) -> Result<ScaffoldConfig, CliError> {
    #[derive(Parser)]
    #[command(no_binary_name = true)]
    struct Wrapper {
        #[command(flatten)]
        args: NewArgs,
    }

    if args.is_empty() {
        return Err(CliError::new(
            EXIT_USAGE,
            "usage: forma new <name> [--template desktop|hmi|agent-tool] [--with-ts] [--dir <path>]",
        ));
    }
    let parsed = Wrapper::try_parse_from(args)
        .map_err(|err| CliError::usage(err.to_string().trim_end().to_owned()))?;
    config_from_args(parsed.args)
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
            template: ScaffoldTemplate::Desktop,
            with_ts: false,
        };
        let out = run_scaffold(&cfg).unwrap();
        assert!(out.contains("Cargo.toml"));
        assert!(dir.join("Cargo.toml").exists());
        assert!(dir.join("src/main.rs").exists());
        assert!(dir.join("tokens.dtcg.json").exists());
        assert!(dir.join(".forma/llms-cache/README.md").exists());
        assert!(!dir.join("src/app.ts").exists());
        let agents = fs::read_to_string(dir.join("AGENTS.md")).unwrap();
        assert!(agents.len() < 1200);
        assert!(run_scaffold(&cfg).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scaffolds_desktop_hmi_and_agent_templates_with_dtcg_and_llms_stub() {
        for (template, with_ts) in [
            (ScaffoldTemplate::Desktop, false),
            (ScaffoldTemplate::Hmi, false),
            (ScaffoldTemplate::AgentTool, true),
        ] {
            let dir = temp_dir(template.as_str());
            let cfg = ScaffoldConfig {
                name: format!("app-{}", template.as_str()),
                dir: dir.clone(),
                template,
                with_ts,
            };
            let out = run_scaffold(&cfg).unwrap();
            assert!(out.contains("tokens.dtcg.json"), "{out}");
            assert!(out.contains(".forma/llms-cache/README.md"), "{out}");
            let dtcg_raw = fs::read_to_string(dir.join("tokens.dtcg.json")).unwrap();
            let spec = forma_design::load_dtcg_json(&dtcg_raw).unwrap();
            assert!(!spec.id.is_empty());
            assert_ne!(spec.light.colors.background, spec.dark.colors.background);
            assert!(dir.join(".forma/llms-cache/README.md").exists());
            assert_eq!(dir.join("src/app.ts").exists(), with_ts);
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn parse_args_handles_template_and_with_ts() {
        let cfg = parse_args(&[
            "my-agent".into(),
            "--template".into(),
            "agent-tool".into(),
            "--with-ts".into(),
            "--dir".into(),
            "/tmp/my-agent".into(),
        ])
        .unwrap();
        assert_eq!(cfg.name, "my-agent");
        assert_eq!(cfg.template, ScaffoldTemplate::AgentTool);
        assert!(cfg.with_ts);
        assert_eq!(cfg.dir, PathBuf::from("/tmp/my-agent"));

        let err = parse_args(&["my-app".into(), "--template".into(), "bogus".into()]).unwrap_err();
        assert_eq!(err.code, EXIT_USAGE);
    }

    #[test]
    fn generated_templates_avoid_view_button_and_emit_real_forma_ts() {
        for template in [
            ScaffoldTemplate::Desktop,
            ScaffoldTemplate::Hmi,
            ScaffoldTemplate::AgentTool,
        ] {
            let dir = temp_dir(&format!("api-{}", template.as_str()));
            let cfg = ScaffoldConfig {
                name: format!("api-{}", template.as_str()),
                dir: dir.clone(),
                template,
                with_ts: true,
            };
            run_scaffold(&cfg).unwrap();
            let main_rs = fs::read_to_string(dir.join("src/main.rs")).unwrap();
            assert!(!main_rs.contains("View::Button"), "{main_rs}");
            assert!(main_rs.contains(".into()"), "{main_rs}");
            assert!(
                !main_rs.contains("use forma_kernel::{ReactiveGraph, Role};"),
                "{main_rs}"
            );
            let readme = fs::read_to_string(dir.join(".forma/llms-cache/README.md")).unwrap();
            assert!(
                readme.contains("--export-llms .forma/llms-cache"),
                "{readme}"
            );
            let app_ts = fs::read_to_string(dir.join("src/app.ts")).unwrap();
            assert!(app_ts.contains("signal(0"), "{app_ts}");
            assert!(app_ts.contains(".get()"), "{app_ts}");
            assert!(app_ts.contains(".set("), "{app_ts}");
            assert!(app_ts.contains("column("), "{app_ts}");
            assert!(app_ts.contains("text("), "{app_ts}");
            assert!(app_ts.contains("button("), "{app_ts}");
            assert!(app_ts.contains("mount()"), "{app_ts}");
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
