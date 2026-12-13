//! `forma verify`:G3 平台绑定探针(验收计划 §4 G3/§11)。
//!
//! 探针读取 forma-design 的平台轴实现(`Platform::profile` 与
//! `forma_design::environment::resolve`),输出每端的实际绑定:DLP 基包、导航形态
//! 阶梯(五档宽度 × 精细/粗指针)、材质档与窗口底板、控件解剖(按钮序/主修饰键/
//! 滚动物理)、焦点环、窗口装饰。`--platform all` 把八端实际绑定与**冻结期望表**
//! 逐项对拍;期望表是验收计划 §5 矩阵在 E1/E2 落地时的机器化快照(独立 Reviewer
//! 2026-12-13/14 复核值),任何漂移即 exit 2,迫使后续改动走 ADR 与计划同步——
//! 即 G3「探针输出与该端预期绑定表逐项一致」的无头判定面。`--json` 输出证据包
//! 格式(§8.4 probes/平台绑定表)。

use std::fmt::Write as _;

use crate::{CliError, EXIT_ARCH_OR_LINT, EXIT_OK};
use forma_design::dlp;
use forma_design::environment::{EnvironmentInput, WindowSizeClass, resolve};
use forma_design::platform::Platform;

/// `forma verify` 配置(`--platform` 必选;`--json` 证据包格式)。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifyConfig {
    /// 平台 token:`all` 或单一平台名。
    pub platform: String,
    /// true 时输出 JSON 证据包。
    pub json: bool,
}

/// 单端探针结果(实际绑定;字符串为 Debug 形态,便于逐项对拍与 JSON 直出)。
struct Probe {
    platform: &'static str,
    dlp_id: &'static str,
    dlp_registered: bool,
    button_order: String,
    modifier: String,
    scroll: String,
    focus: String,
    decoration: String,
    backdrop: String,
    ladder: Vec<(&'static str, String)>,
    nav_compact_coarse: String,
    resolve_dlp_id: String,
    material_tier: String,
}

/// 单字段漂移。
#[derive(Debug)]
struct Mismatch {
    field: String,
    actual: String,
    expected: String,
}

/// 冻结期望表行(§5 矩阵快照;与 platform.rs profile()/navigation_mode() 逐值一致;
/// material 为 `EnvironmentInput::default()` 下 resolve() 的材质档)。
#[derive(Clone)]
struct ExpectedRow {
    platform: &'static str,
    dlp_id: &'static str,
    button_order: &'static str,
    modifier: &'static str,
    scroll: &'static str,
    focus: &'static str,
    decoration: &'static str,
    backdrop: &'static str,
    /// 材质档冻结位(E6-F5:resolve 默认环境八端一致为 Full)。
    material: &'static str,
    ladder: [(&'static str, &'static str); 5],
    nav_compact_coarse: &'static str,
}

/// 八端取值域(§1.1)。
const PLATFORMS: [Platform; 8] = [
    Platform::MacOS,
    Platform::Windows,
    Platform::LinuxGnome,
    Platform::HarmonyPc,
    Platform::Ios,
    Platform::Android,
    Platform::HarmonyMobile,
    Platform::Web,
];

/// 导航阶梯探针序(五档宽度,精细指针;§4.1 轴 1)。
const SIZE_LADDER: [(&str, WindowSizeClass); 5] = [
    ("Compact", WindowSizeClass::Compact),
    ("Medium", WindowSizeClass::Medium),
    ("Expanded", WindowSizeClass::Expanded),
    ("Large", WindowSizeClass::Large),
    ("XLarge", WindowSizeClass::XLarge),
];

/// 冻结期望表(G3 对拍基线;改动任何一格必须先走 ADR 并同步验收计划)。
const EXPECTED: [ExpectedRow; 8] = [
    ExpectedRow {
        platform: "macos",
        dlp_id: "dlp-apple-hig",
        button_order: "PrimaryTrailing",
        modifier: "Cmd",
        scroll: "RubberBand",
        focus: "Glow",
        decoration: "TrafficLeading",
        backdrop: "Acrylic",
        material: "Full",
        ladder: [
            ("Compact", "Collapsed"),
            ("Medium", "Collapsed"),
            ("Expanded", "Rail"),
            ("Large", "Sidebar"),
            ("XLarge", "Sidebar"),
        ],
        nav_compact_coarse: "Collapsed",
    },
    ExpectedRow {
        platform: "windows",
        dlp_id: "dlp-windows-fluent2",
        button_order: "PrimaryTrailing",
        modifier: "Ctrl",
        scroll: "Clamp",
        focus: "DoubleRing",
        decoration: "NativeTrailing",
        backdrop: "Mica",
        material: "Full",
        ladder: [
            ("Compact", "Collapsed"),
            ("Medium", "Collapsed"),
            ("Expanded", "Rail"),
            ("Large", "Sidebar"),
            ("XLarge", "Sidebar"),
        ],
        nav_compact_coarse: "Collapsed",
    },
    ExpectedRow {
        platform: "linux-gnome",
        dlp_id: "dlp-gnome-adwaita",
        button_order: "PrimaryTrailing",
        modifier: "Ctrl",
        scroll: "Clamp",
        focus: "Ring",
        decoration: "NativeTrailing",
        backdrop: "None",
        material: "Full",
        ladder: [
            ("Compact", "Collapsed"),
            ("Medium", "Collapsed"),
            ("Expanded", "Rail"),
            ("Large", "Sidebar"),
            ("XLarge", "Sidebar"),
        ],
        nav_compact_coarse: "Collapsed",
    },
    ExpectedRow {
        platform: "harmonyos-pc",
        dlp_id: "dlp-harmonyos-pc",
        button_order: "PrimaryTrailing",
        modifier: "Ctrl",
        scroll: "Clamp",
        focus: "Ring",
        decoration: "NativeTrailing",
        backdrop: "Acrylic",
        material: "Full",
        ladder: [
            ("Compact", "Collapsed"),
            ("Medium", "Collapsed"),
            ("Expanded", "Rail"),
            ("Large", "Sidebar"),
            ("XLarge", "Sidebar"),
        ],
        nav_compact_coarse: "Collapsed",
    },
    ExpectedRow {
        platform: "ios",
        dlp_id: "dlp-apple-hig",
        button_order: "PrimaryTrailing",
        modifier: "Cmd",
        scroll: "RubberBand",
        focus: "Glow",
        decoration: "None",
        backdrop: "Acrylic",
        material: "Full",
        ladder: [
            ("Compact", "BottomTabs"),
            ("Medium", "BottomTabs"),
            ("Expanded", "Sidebar"),
            ("Large", "Sidebar"),
            ("XLarge", "Sidebar"),
        ],
        nav_compact_coarse: "BottomTabs",
    },
    ExpectedRow {
        platform: "android",
        dlp_id: "dlp-android-m3e",
        button_order: "PrimaryTrailing",
        modifier: "Ctrl",
        scroll: "EdgeGlow",
        focus: "DoubleRing",
        decoration: "None",
        backdrop: "None",
        material: "Full",
        ladder: [
            ("Compact", "BottomTabs"),
            ("Medium", "Rail"),
            ("Expanded", "Sidebar"),
            ("Large", "Sidebar"),
            ("XLarge", "Sidebar"),
        ],
        nav_compact_coarse: "BottomTabs",
    },
    ExpectedRow {
        platform: "harmonyos-mobile",
        dlp_id: "dlp-harmonyos-mobile",
        button_order: "PrimaryTrailing",
        modifier: "Ctrl",
        scroll: "Clamp",
        focus: "Ring",
        decoration: "None",
        backdrop: "Acrylic",
        material: "Full",
        ladder: [
            ("Compact", "BottomTabs"),
            ("Medium", "BottomTabs"),
            ("Expanded", "Sidebar"),
            ("Large", "Sidebar"),
            ("XLarge", "Sidebar"),
        ],
        nav_compact_coarse: "BottomTabs",
    },
    ExpectedRow {
        platform: "web",
        dlp_id: "dlp-web-adaptive",
        button_order: "PrimaryTrailing",
        modifier: "Ctrl",
        scroll: "Clamp",
        focus: "Ring",
        decoration: "None",
        backdrop: "None",
        material: "Full",
        ladder: [
            ("Compact", "Collapsed"),
            ("Medium", "Collapsed"),
            ("Expanded", "Rail"),
            ("Large", "Sidebar"),
            ("XLarge", "Sidebar"),
        ],
        nav_compact_coarse: "BottomTabs",
    },
];

/// 执行 G3 探针并渲染结果(违例端存在时 exit 2)。
///
/// # Errors
/// 平台 token 非法,或 JSON 序列化失败(用法/运行期错误)。
pub fn run(config: &VerifyConfig) -> Result<(String, i32), CliError> {
    let platforms = parse_platform(&config.platform)?;
    let probes: Vec<Probe> = platforms.iter().copied().map(probe_platform).collect();
    let failures: Vec<(usize, Vec<Mismatch>)> = probes
        .iter()
        .enumerate()
        .filter_map(|(index, probe)| {
            let expected = EXPECTED.iter().find(|row| row.platform == probe.platform)?;
            let mismatches = compare(probe, expected);
            (!mismatches.is_empty()).then_some((index, mismatches))
        })
        .collect();
    let code = if failures.is_empty() {
        EXIT_OK
    } else {
        EXIT_ARCH_OR_LINT
    };
    let text = if config.json {
        render_json(&probes, &failures)?
    } else {
        render_plain(&probes, &failures)
    };
    Ok((text, code))
}

/// 解析 `--platform` token:`all` 或单一平台名(含常用别名)。
fn parse_platform(token: &str) -> Result<Vec<Platform>, CliError> {
    if token.eq_ignore_ascii_case("all") {
        return Ok(PLATFORMS.to_vec());
    }
    let lowered = token.to_ascii_lowercase();
    let platform = match lowered.as_str() {
        "macos" => Platform::MacOS,
        "windows" => Platform::Windows,
        "linux-gnome" | "gnome" => Platform::LinuxGnome,
        "harmonyos-pc" | "harmony-pc" => Platform::HarmonyPc,
        "ios" => Platform::Ios,
        "android" => Platform::Android,
        "harmonyos-mobile" | "harmony-mobile" => Platform::HarmonyMobile,
        "web" => Platform::Web,
        _ => {
            return Err(CliError::usage(&format!(
                "unknown --platform value: {token} (valid: all|macos|windows|linux-gnome|harmonyos-pc|ios|android|harmonyos-mobile|web)",
            )));
        }
    };
    Ok(vec![platform])
}

fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::MacOS => "macos",
        Platform::Windows => "windows",
        Platform::LinuxGnome => "linux-gnome",
        Platform::HarmonyPc => "harmonyos-pc",
        Platform::Ios => "ios",
        Platform::Android => "android",
        Platform::HarmonyMobile => "harmonyos-mobile",
        Platform::Web => "web",
    }
}

fn probe_platform(platform: Platform) -> Probe {
    let profile = platform.profile();
    let dlp_registered = dlp::pack(profile.dlp_id).is_some();
    let ladder = SIZE_LADDER
        .iter()
        .map(|(name, class)| {
            (
                *name,
                format!("{:?}", platform.navigation_mode(*class, false)),
            )
        })
        .collect();
    let resolution = resolve(&EnvironmentInput {
        platform,
        ..EnvironmentInput::default()
    });
    Probe {
        platform: platform_name(platform),
        dlp_id: profile.dlp_id,
        dlp_registered,
        button_order: format!("{:?}", profile.anatomy.button_order),
        modifier: format!("{:?}", profile.anatomy.primary_modifier),
        scroll: format!("{:?}", profile.anatomy.scroll_physics),
        focus: format!("{:?}", profile.focus_kind),
        decoration: format!("{:?}", profile.window_decoration),
        backdrop: format!("{:?}", profile.backdrop),
        ladder,
        nav_compact_coarse: format!(
            "{:?}",
            platform.navigation_mode(WindowSizeClass::Compact, true)
        ),
        resolve_dlp_id: resolution.dlp_id.to_owned(),
        material_tier: format!("{:?}", resolution.material_tier),
    }
}

fn compare(probe: &Probe, expected: &ExpectedRow) -> Vec<Mismatch> {
    let mut out = Vec::new();
    if !probe.dlp_registered {
        out.push(Mismatch {
            field: "dlp_registered".to_owned(),
            actual: "false".to_owned(),
            expected: "true".to_owned(),
        });
    }
    push_mismatch(&mut out, "dlp_id", probe.dlp_id, expected.dlp_id);
    push_mismatch(
        &mut out,
        "button_order",
        &probe.button_order,
        expected.button_order,
    );
    push_mismatch(
        &mut out,
        "primary_modifier",
        &probe.modifier,
        expected.modifier,
    );
    push_mismatch(&mut out, "scroll_physics", &probe.scroll, expected.scroll);
    push_mismatch(&mut out, "focus_kind", &probe.focus, expected.focus);
    push_mismatch(
        &mut out,
        "window_decoration",
        &probe.decoration,
        expected.decoration,
    );
    push_mismatch(&mut out, "backdrop", &probe.backdrop, expected.backdrop);
    push_mismatch(
        &mut out,
        "material_tier",
        &probe.material_tier,
        expected.material,
    );
    for ((name, actual), (_, expected_nav)) in probe.ladder.iter().zip(expected.ladder.iter()) {
        let field = format!("navigation:{name}");
        push_mismatch(&mut out, &field, actual, expected_nav);
    }
    push_mismatch(
        &mut out,
        "navigation_compact_coarse",
        &probe.nav_compact_coarse,
        expected.nav_compact_coarse,
    );
    push_mismatch(
        &mut out,
        "resolve_dlp_id",
        &probe.resolve_dlp_id,
        expected.dlp_id,
    );
    out
}

fn push_mismatch(out: &mut Vec<Mismatch>, field: &str, actual: &str, expected: &str) {
    if actual != expected {
        out.push(Mismatch {
            field: field.to_owned(),
            actual: actual.to_owned(),
            expected: expected.to_owned(),
        });
    }
}

fn render_plain(probes: &[Probe], failures: &[(usize, Vec<Mismatch>)]) -> String {
    let mut text = String::new();
    for (index, probe) in probes.iter().enumerate() {
        let _ = writeln!(text, "[{}]", probe.platform);
        let _ = writeln!(
            text,
            "  dlp: {} (registered: {})",
            probe.dlp_id, probe.dlp_registered
        );
        let ladder: Vec<String> = probe
            .ladder
            .iter()
            .map(|(name, nav)| format!("{name}={nav}"))
            .collect();
        let _ = writeln!(
            text,
            "  navigation: {} | compact+coarse: {}",
            ladder.join(" "),
            probe.nav_compact_coarse
        );
        let _ = writeln!(
            text,
            "  anatomy: button={} modifier={} scroll={}",
            probe.button_order, probe.modifier, probe.scroll
        );
        let _ = writeln!(text, "  focus: {}", probe.focus);
        let _ = writeln!(text, "  decoration: {}", probe.decoration);
        let _ = writeln!(text, "  backdrop: {}", probe.backdrop);
        let _ = writeln!(
            text,
            "  resolve(default env): dlp={} material={}",
            probe.resolve_dlp_id, probe.material_tier
        );
        if let Some((_, mismatches)) = failures.iter().find(|(idx, _)| *idx == index) {
            for mismatch in mismatches {
                let _ = writeln!(
                    text,
                    "  MISMATCH {}: actual={} expected={}",
                    mismatch.field, mismatch.actual, mismatch.expected
                );
            }
        }
    }
    let matched = probes.len() - failures.len();
    let _ = writeln!(
        text,
        "verify: {matched}/{} platform bindings match the frozen expectation table (G3)",
        probes.len()
    );
    text
}

fn render_json(probes: &[Probe], failures: &[(usize, Vec<Mismatch>)]) -> Result<String, CliError> {
    let platforms: Vec<serde_json::Value> = probes
        .iter()
        .enumerate()
        .map(|(index, probe)| {
            let mismatches: Vec<serde_json::Value> = failures
                .iter()
                .find(|(idx, _)| *idx == index)
                .map_or_else(Vec::new, |(_, list)| {
                    list.iter()
                        .map(|mismatch| {
                            serde_json::json!({
                                "field": mismatch.field,
                                "actual": mismatch.actual,
                                "expected": mismatch.expected,
                            })
                        })
                        .collect()
                });
            let ladder: Vec<serde_json::Value> = probe
                .ladder
                .iter()
                .map(|(name, nav)| serde_json::json!({ "size_class": name, "mode": nav }))
                .collect();
            serde_json::json!({
                "platform": probe.platform,
                "dlp_id": probe.dlp_id,
                "dlp_registered": probe.dlp_registered,
                "button_order": probe.button_order,
                "primary_modifier": probe.modifier,
                "scroll_physics": probe.scroll,
                "focus_kind": probe.focus,
                "window_decoration": probe.decoration,
                "backdrop": probe.backdrop,
                "navigation_ladder": ladder,
                "navigation_compact_coarse": probe.nav_compact_coarse,
                "resolve_dlp_id": probe.resolve_dlp_id,
                "material_tier": probe.material_tier,
                "mismatches": mismatches,
            })
        })
        .collect();
    let matched = probes.len() - failures.len();
    let document = serde_json::json!({
        "gate": "g3-platform-binding",
        "matched": matched,
        "total": probes.len(),
        "pass": failures.is_empty(),
        "platforms": platforms,
    });
    serde_json::to_string(&document)
        .map_err(|error| CliError::runtime(format!("verify json render failed: {error}")))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    use crate::EXIT_RUNTIME;
    #[test]
    fn all_eight_platforms_match_frozen_table() {
        let config = VerifyConfig {
            platform: "all".to_owned(),
            json: false,
        };
        let (text, code) = run(&config).expect("run");
        assert_eq!(code, EXIT_OK);
        assert!(
            text.contains("verify: 8/8 platform bindings match"),
            "{text}"
        );
    }

    #[test]
    fn single_platform_reports_binding() {
        let config = VerifyConfig {
            platform: "macos".to_owned(),
            json: false,
        };
        let (text, code) = run(&config).expect("run");
        assert_eq!(code, EXIT_OK);
        assert!(text.contains("dlp-apple-hig"), "{text}");
        assert!(text.contains("Cmd"), "{text}");
        assert!(text.contains("verify: 1/1"), "{text}");
    }

    #[test]
    fn json_mode_embeds_evidence_fields() {
        let config = VerifyConfig {
            platform: "web".to_owned(),
            json: true,
        };
        let (text, code) = run(&config).expect("run");
        assert_eq!(code, EXIT_OK);
        assert!(text.contains("\"dlp-web-adaptive\""), "{text}");
        assert!(text.contains("\"gate\":\"g3-platform-binding\""), "{text}");
    }

    #[test]
    fn unknown_platform_token_is_usage_error() {
        let config = VerifyConfig {
            platform: "Amiga".to_owned(),
            json: false,
        };
        let error = run(&config).expect_err("usage error");
        assert_eq!(error.code, EXIT_RUNTIME);
        assert!(error.message.contains("all|macos"), "{}", error.message);
    }

    #[test]
    fn compare_flags_frozen_table_drift() {
        let probe = probe_platform(Platform::Windows);
        let mut drifted = EXPECTED
            .iter()
            .find(|row| row.platform == "windows")
            .expect("windows row")
            .clone();
        // 把 Windows 双环焦点环换成 Apple 外晕,模拟期望表被改坏一格。
        drifted.focus = "Glow";
        let mismatches = compare(&probe, &drifted);
        assert_eq!(mismatches.len(), 1, "{mismatches:?}");
        assert_eq!(mismatches[0].field, "focus_kind");
        assert_eq!(mismatches[0].expected, "Glow");
        assert_eq!(mismatches[0].actual, "DoubleRing");
    }
}
