//! `forma size-report`: inspect binary & embedded font asset sizes against budgets.
//!
//! Scans standard `target/release` and `target/release-small` artifacts (or an explicit
//! `--path <binary>`) and classifies each artifact into compile-time size tiers.

use std::path::{Path, PathBuf};

use forma_kernel::FormaError;
use serde::Serialize;

/// MCU / Embedded binary size ceiling (`1 MiB`).
pub const BUDGET_MCU_BYTES: u64 = 1024 * 1024;
/// Minimal Desktop binary size ceiling (`4 MiB`).
pub const BUDGET_MINIMAL_DESKTOP_BYTES: u64 = 4 * 1024 * 1024;
/// Full Workbench binary size ceiling (`16 MiB`).
pub const BUDGET_FULL_WORKBENCH_BYTES: u64 = 16 * 1024 * 1024;

/// Standard workspace binaries inspected when `--path` is omitted.
pub const DEFAULT_BINARIES: &[&str] = &["forma-embedded-demo", "forma-workbench", "forma"];

/// Standard embedded font asset paths relative to the repository root.
pub const DEFAULT_FONT_ASSETS: &[&str] = &[
    "crates/forma-text/assets/NotoSans-Regular.ttf",
    "crates/forma-text/assets/NotoSansSC-Regular.otf",
];

/// Binary size budget classification tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BudgetTier {
    /// `< 1 MiB` (`MCU/Embedded`).
    McuEmbedded,
    /// `< 4 MiB` (`Minimal Desktop`).
    MinimalDesktop,
    /// `< 16 MiB` (`Full Workbench`).
    FullWorkbench,
    /// `>= 16 MiB` (`Over Budget`).
    OverBudget,
}

impl BudgetTier {
    /// Classify a byte count into a budget tier.
    #[must_use]
    pub fn classify(bytes: u64) -> Self {
        if bytes < BUDGET_MCU_BYTES {
            Self::McuEmbedded
        } else if bytes < BUDGET_MINIMAL_DESKTOP_BYTES {
            Self::MinimalDesktop
        } else if bytes < BUDGET_FULL_WORKBENCH_BYTES {
            Self::FullWorkbench
        } else {
            Self::OverBudget
        }
    }

    /// Human-readable tier label.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::McuEmbedded => "MCU/Embedded (< 1 MiB)",
            Self::MinimalDesktop => "Minimal Desktop (< 4 MiB)",
            Self::FullWorkbench => "Full Workbench (< 16 MiB)",
            Self::OverBudget => "Over Budget (>= 16 MiB)",
        }
    }
}

/// Configuration for `forma size-report`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SizeReportConfig {
    /// Optional explicit binary path to measure.
    pub path: Option<PathBuf>,
    /// Repository root used to resolve default binaries and font assets.
    pub repo_root: PathBuf,
    /// Emit structured JSON output instead of text table.
    pub json: bool,
}

/// Size entry for a single binary or asset file.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileSizeEntry {
    /// Display name (binary or asset filename).
    pub name: String,
    /// Build profile (`release`, `release-small`, `explicit`, or `asset`).
    pub profile: String,
    /// Filesystem path that was measured.
    pub path: String,
    /// Exact byte size.
    pub bytes: u64,
    /// Size in mebibytes (`bytes / 1_048_576`).
    pub mib: f64,
    /// Budget tier classification.
    pub tier: BudgetTier,
}

/// Comparison between `release` and `release-small` for a single binary.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProfileComparison {
    /// Binary name.
    pub name: String,
    /// `release` profile size in bytes.
    pub release_bytes: u64,
    /// `release-small` profile size in bytes.
    pub release_small_bytes: u64,
    /// Bytes saved (`release - release-small`, negative if larger).
    pub saved_bytes: i64,
    /// Savings percentage relative to `release`.
    pub savings_pct: f64,
}

/// Complete size report payload.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SizeReport {
    /// Measured binary entries.
    pub binaries: Vec<FileSizeEntry>,
    /// Measured embedded font asset entries.
    pub font_assets: Vec<FileSizeEntry>,
    /// Total embedded font asset bytes.
    pub total_font_bytes: u64,
    /// Profile comparisons when both `release` and `release-small` exist.
    pub comparisons: Vec<ProfileComparison>,
}

/// Convert bytes to MiB (`1024 * 1024`).
#[must_use]
pub fn bytes_to_mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// Compute savings percentage between `baseline` and `candidate`.
#[must_use]
pub fn savings_percent(baseline: u64, candidate: u64) -> f64 {
    if baseline == 0 {
        return 0.0;
    }
    (baseline as f64 - candidate as f64) * 100.0 / baseline as f64
}

fn measure_file(name: &str, profile: &str, path: &Path) -> Result<FileSizeEntry, FormaError> {
    let meta = std::fs::metadata(path).map_err(|e| FormaError::InvalidOperation {
        reason: format!("failed to stat `{}`: {e}", path.display()),
    })?;
    let bytes = meta.len();
    Ok(FileSizeEntry {
        name: name.to_owned(),
        profile: profile.to_owned(),
        path: path.display().to_string(),
        bytes,
        mib: bytes_to_mib(bytes),
        tier: BudgetTier::classify(bytes),
    })
}

/// Collect binary and font asset measurements according to `config`.
pub fn run_size_report(config: &SizeReportConfig) -> Result<SizeReport, FormaError> {
    let root = if config.repo_root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        config.repo_root.as_path()
    };

    let mut binaries = Vec::new();
    let mut comparisons = Vec::new();

    if let Some(ref explicit) = config.path {
        let name = explicit.file_name().map_or_else(
            || explicit.display().to_string(),
            |s| s.to_string_lossy().into_owned(),
        );
        binaries.push(measure_file(&name, "explicit", explicit)?);
    } else {
        for &bin in DEFAULT_BINARIES {
            let release_path = root.join("target").join("release").join(bin);
            let small_path = root.join("target").join("release-small").join(bin);
            let rel_entry = if release_path.is_file() {
                let entry = measure_file(bin, "release", &release_path)?;
                let b = entry.bytes;
                binaries.push(entry);
                Some(b)
            } else {
                None
            };
            let small_entry = if small_path.is_file() {
                let entry = measure_file(bin, "release-small", &small_path)?;
                let b = entry.bytes;
                binaries.push(entry);
                Some(b)
            } else {
                None
            };
            if let (Some(r), Some(s)) = (rel_entry, small_entry) {
                comparisons.push(ProfileComparison {
                    name: bin.to_owned(),
                    release_bytes: r,
                    release_small_bytes: s,
                    saved_bytes: r as i64 - s as i64,
                    savings_pct: savings_percent(r, s),
                });
            }
        }
    }

    let mut font_assets = Vec::new();
    let mut total_font_bytes = 0_u64;
    for &rel_path in DEFAULT_FONT_ASSETS {
        let full = root.join(rel_path);
        if full.is_file() {
            let name = full
                .file_name()
                .map_or_else(|| rel_path.to_owned(), |s| s.to_string_lossy().into_owned());
            let entry = measure_file(&name, "asset", &full)?;
            total_font_bytes = total_font_bytes.saturating_add(entry.bytes);
            font_assets.push(entry);
        }
    }

    Ok(SizeReport {
        binaries,
        font_assets,
        total_font_bytes,
        comparisons,
    })
}

/// Render a human-readable size report table.
#[must_use]
pub fn render_text(report: &SizeReport) -> String {
    let mut out = String::from("FormaUI Size Report\n");
    out.push_str("===================\n\nBinaries:\n");
    if report.binaries.is_empty() {
        out.push_str("  (no built binaries found in target/release or target/release-small)\n");
    } else {
        out.push_str(&format!(
            "  {:<22} {:<14} {:>12} {:>9}  {}\n",
            "Binary", "Profile", "Bytes", "MiB", "Budget Tier"
        ));
        for entry in &report.binaries {
            out.push_str(&format!(
                "  {:<22} {:<14} {:>12} {:>9.3}  {}\n",
                entry.name,
                entry.profile,
                entry.bytes,
                entry.mib,
                entry.tier.label()
            ));
        }
    }

    if !report.comparisons.is_empty() {
        out.push_str("\nProfile Savings (release -> release-small):\n");
        for cmp in &report.comparisons {
            out.push_str(&format!(
                "  {:<22} {:>12} -> {:>12}  saved {:+} B ({:+.2}%)\n",
                cmp.name,
                cmp.release_bytes,
                cmp.release_small_bytes,
                cmp.saved_bytes,
                cmp.savings_pct
            ));
        }
    }

    out.push_str("\nEmbedded Font Assets:\n");
    if report.font_assets.is_empty() {
        out.push_str("  (no embedded font assets found)\n");
    } else {
        for asset in &report.font_assets {
            out.push_str(&format!(
                "  {:<26} {:>12} B ({:.3} MiB)\n",
                asset.name, asset.bytes, asset.mib
            ));
        }
        out.push_str(&format!(
            "  {:<26} {:>12} B ({:.3} MiB)\n",
            "Total Embedded Fonts",
            report.total_font_bytes,
            bytes_to_mib(report.total_font_bytes)
        ));
    }

    out
}

/// Render the size report as pretty JSON.
pub fn render_json(report: &SizeReport) -> Result<String, FormaError> {
    serde_json::to_string_pretty(report).map_err(|e| FormaError::InvalidOperation {
        reason: format!("failed to serialize size report: {e}"),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn budget_tier_classifies_boundaries_accurately() {
        assert_eq!(BudgetTier::classify(0), BudgetTier::McuEmbedded);
        assert_eq!(
            BudgetTier::classify(BUDGET_MCU_BYTES - 1),
            BudgetTier::McuEmbedded
        );
        assert_eq!(
            BudgetTier::classify(BUDGET_MCU_BYTES),
            BudgetTier::MinimalDesktop
        );
        assert_eq!(
            BudgetTier::classify(BUDGET_MINIMAL_DESKTOP_BYTES - 1),
            BudgetTier::MinimalDesktop
        );
        assert_eq!(
            BudgetTier::classify(BUDGET_MINIMAL_DESKTOP_BYTES),
            BudgetTier::FullWorkbench
        );
        assert_eq!(
            BudgetTier::classify(BUDGET_FULL_WORKBENCH_BYTES - 1),
            BudgetTier::FullWorkbench
        );
        assert_eq!(
            BudgetTier::classify(BUDGET_FULL_WORKBENCH_BYTES),
            BudgetTier::OverBudget
        );
    }

    #[test]
    fn savings_percent_handles_zero_reduction_and_growth() {
        assert_eq!(savings_percent(0, 100), 0.0);
        assert!((savings_percent(1000, 750) - 25.0).abs() < 1e-6);
        assert!((savings_percent(1000, 1200) + 20.0).abs() < 1e-6);
    }

    #[test]
    fn render_text_and_json_include_binaries_savings_and_fonts() {
        let report = SizeReport {
            binaries: vec![
                FileSizeEntry {
                    name: "forma-embedded-demo".into(),
                    profile: "release".into(),
                    path: "target/release/forma-embedded-demo".into(),
                    bytes: 624_976,
                    mib: bytes_to_mib(624_976),
                    tier: BudgetTier::classify(624_976),
                },
                FileSizeEntry {
                    name: "forma-workbench".into(),
                    profile: "release-small".into(),
                    path: "target/release-small/forma-workbench".into(),
                    bytes: 3_500_000,
                    mib: bytes_to_mib(3_500_000),
                    tier: BudgetTier::classify(3_500_000),
                },
            ],
            font_assets: vec![FileSizeEntry {
                name: "NotoSans-Regular.ttf".into(),
                profile: "asset".into(),
                path: "crates/forma-text/assets/NotoSans-Regular.ttf".into(),
                bytes: 621_572,
                mib: bytes_to_mib(621_572),
                tier: BudgetTier::classify(621_572),
            }],
            total_font_bytes: 621_572,
            comparisons: vec![ProfileComparison {
                name: "forma-workbench".into(),
                release_bytes: 10_000_000,
                release_small_bytes: 3_500_000,
                saved_bytes: 6_500_000,
                savings_pct: savings_percent(10_000_000, 3_500_000),
            }],
        };

        let text = render_text(&report);
        assert!(text.contains("forma-embedded-demo"));
        assert!(text.contains("MCU/Embedded (< 1 MiB)"));
        assert!(text.contains("Minimal Desktop (< 4 MiB)"));
        assert!(text.contains("+65.00%"));
        assert!(text.contains("NotoSans-Regular.ttf"));

        let json = render_json(&report).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["total_font_bytes"], 621_572);
        assert_eq!(parsed["comparisons"][0]["saved_bytes"], 6_500_000);
    }

    #[test]
    fn explicit_missing_path_returns_error() {
        let cfg = SizeReportConfig {
            path: Some(PathBuf::from("/nonexistent/forma-missing-bin")),
            repo_root: PathBuf::from("."),
            json: false,
        };
        assert!(run_size_report(&cfg).is_err());
    }
}
