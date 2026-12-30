//! Self-hosted FormaUI multi-platform Widgetbook workbench (`SPEC-04-R3`).
//!
//! Built with zero HTML/CSS/JS using `forma-rust-dsl` real widgets, embedding a persistent
//! isolated `PreviewViewport` that hosts both `Forma-Rust` and `Forma-TS` stories live.

#![forbid(unsafe_code)]

pub mod addons;
pub mod catalog;
#[cfg(feature = "full-showcase")]
pub mod kits;
pub mod knobs;
pub mod preview;
#[cfg(feature = "full-showcase")]
mod preview_wave8b;
#[cfg(feature = "full-showcase")]
mod preview_wave8c;
#[cfg(feature = "full-showcase")]
mod preview_wave8d;
pub mod router;
pub mod ui;

pub use addons::{
    ALL_PLATFORMS, AddonState, AlignmentAddon, AlignmentOption, BrandMode, BrandStrategyAddon,
    CyberpunkWorkbenchStyle, DeviceFrameAddon, DevicePreset, InspectorFlags, InspectorOverlayAddon,
    LayoutGuidesAddon, LocaleAddon, LocaleOption, PlatformDlpAddon, SUNSET_DTCG_JSON,
    TextScaleAddon, ThemeMode, ThemeModeAddon, WorkbenchAddon, ZoomPanAddon, default_host_platform,
    load_sunset_dtcg_pack, parse_platform, platform_slug,
};
pub use catalog::{DefaultCatalog, FrontendKind, UseCaseCatalog, UseCaseEntry};
pub use knobs::{KnobSpec, KnobState, KnobValue};
pub use preview::{OverlayEntry, PreviewViewport};
pub use router::RouterState;
pub use ui::{WORKBENCH_HEIGHT, WORKBENCH_WIDTH, WorkbenchApp};

use std::fmt::Write as _;
use std::path::Path;

use forma_kernel::FormaError;
use forma_rust_dsl::widgets::CORE_WIDGET_META;

impl WorkbenchApp {
    /// Register dynamically loaded font bytes on both the workbench shell and isolated preview
    /// engines, marking caches dirty and refreshing both so the font takes effect on the next frame.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `data` is empty, or propagates render/sync errors.
    pub fn register_font_bytes(&mut self, data: Vec<u8>) -> Result<(), FormaError> {
        if data.is_empty() {
            return Err(FormaError::InvalidOperation {
                reason: String::from("font bytes must not be empty"),
            });
        }
        self.shell_engine.register_font_data(data.clone());
        self.preview.register_font_data(data);
        self.preview.render()?;
        self.sync_shell()
    }
}

/// Export deterministic `llms-api.md` and per-component `components/<id>/SKILL.md` files
/// directly from [`CORE_WIDGET_META`] (`SPEC-V2-05-R5`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if creating directories or writing files fails.
pub fn export_llms_cache(out_dir: &Path) -> Result<usize, FormaError> {
    let io_err = |msg: String| FormaError::InvalidOperation { reason: msg };
    std::fs::create_dir_all(out_dir)
        .map_err(|e| io_err(format!("create {}: {e}", out_dir.display())))?;

    let mut api_md = String::from(
        "# FormaUI Core Widget API (`CORE_WIDGET_META`)\n\n\
Generated deterministically by `forma-workbench --export-llms`.\n\n\
| ID | Category | Role | Props | Summary |\n\
| --- | --- | --- | --- | --- |\n",
    );
    for meta in CORE_WIDGET_META {
        let props = meta
            .props
            .iter()
            .map(|p| p.name)
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            api_md,
            "| `{}` | {} | `{:?}` | {} | {} |",
            meta.id, meta.category, meta.role, props, meta.summary
        );
    }

    let api_path = out_dir.join("llms-api.md");
    std::fs::write(&api_path, api_md.as_bytes())
        .map_err(|e| io_err(format!("write {}: {e}", api_path.display())))?;

    let components_root = out_dir.join("components");
    for meta in CORE_WIDGET_META {
        let dir = components_root.join(meta.id);
        std::fs::create_dir_all(&dir)
            .map_err(|e| io_err(format!("create {}: {e}", dir.display())))?;

        let mut skill = format!(
            "# {}\n\n\
- **ID**: `{}`\n\
- **Tier**: {}\n\
- **Category**: {}\n\
- **Role**: `{:?}`\n\
- **Summary**: {}\n\n\
## Snippet\n\n\
```rust\n{}\n```\n",
            meta.id, meta.id, meta.tier, meta.category, meta.role, meta.summary, meta.snippet
        );

        skill.push_str("\n## Props\n\n");
        if meta.props.is_empty() {
            skill.push_str("- (none)\n");
        } else {
            for prop in meta.props {
                let _ = writeln!(
                    skill,
                    "- `{}` (`{:?}`, default `{}`): {}",
                    prop.name, prop.kind, prop.default_repr, prop.summary
                );
            }
        }

        skill.push_str("\n## Slots\n\n");
        if meta.slots.is_empty() {
            skill.push_str("- (none)\n");
        } else {
            for slot in meta.slots {
                let req = if slot.required {
                    "required"
                } else {
                    "optional"
                };
                let _ = writeln!(skill, "- `{}` ({req}): {}", slot.name, slot.accepts);
            }
        }

        skill.push_str("\n## Parts\n\n");
        if meta.parts.is_empty() {
            skill.push_str("- (none)\n");
        } else {
            for part in meta.parts {
                let _ = writeln!(skill, "- `{}`: {}", part.id, part.summary);
            }
        }

        skill.push_str("\n## Behavior Probes\n\n");
        if meta.probes.is_empty() {
            skill.push_str("- (none)\n");
        } else {
            for probe in meta.probes {
                let _ = writeln!(
                    skill,
                    "- `{}`: `{}` -> `{}`",
                    probe.id, probe.trigger, probe.expected_state
                );
            }
        }

        let skill_path = dir.join("SKILL.md");
        std::fs::write(&skill_path, skill.as_bytes())
            .map_err(|e| io_err(format!("write {}: {e}", skill_path.display())))?;
    }

    Ok(CORE_WIDGET_META.len())
}
