//! `forma/set_adaptive_env` handler with single-path resolution (`SPEC-02-R3.4`).
//!
//! Guarantees:
//! - Unknown DLP IDs return explicit `Err(FormaError::InvalidOperation)` (no silent
//!   fallback to default theme).
//! - Platform is preserved from the engine's existing environment (or updated explicitly
//!   via `platform`), never silently pinned to macOS via `..EnvironmentInput::default()`.

use std::collections::BTreeMap;

use forma_design::environment::{
    ActiveInputMode, EnvironmentInput, GpuTier, resolve as resolve_environment,
};
use forma_design::platform::Platform;
use forma_design::{Theme, material_tier};
use forma_kernel::{
    AdaptiveEnvironment, ColorScheme, ContrastMode, FormaError, NodeId, PointerPrecision,
    SurfaceRole,
};
use forma_runtime::{PayloadValue, Size};

use crate::AxContext;
use crate::use_cases::{as_map, denied, untrusted};

const ENV_FIELDS: [&str; 9] = [
    "window_size",
    "pointer",
    "text_scale",
    "contrast_mode",
    "color_scheme",
    "glass_opacity",
    "reduced_motion",
    "dlp",
    "platform",
];

fn env_fields_hint() -> &'static str {
    "window_size, pointer, text_scale, contrast_mode, color_scheme, glass_opacity, reduced_motion, dlp, platform"
}

fn env_number(value: Option<&PayloadValue>, field: &str) -> Result<f32, FormaError> {
    match value {
        Some(PayloadValue::Num(v)) if v.is_finite() => Ok(*v as f32),
        Some(_) => Err(denied(format!(
            "`{field}` must be a finite number (got {})",
            env_fields_hint()
        ))),
        None => Err(denied(format!("missing `{field}`"))),
    }
}

fn parse_pointer(value: &PayloadValue) -> Result<PointerPrecision, FormaError> {
    match value {
        PayloadValue::Str(name) => match name.as_str() {
            "fine" => Ok(PointerPrecision::Fine),
            "coarse" => Ok(PointerPrecision::Coarse),
            "none" => Ok(PointerPrecision::None),
            other => Err(denied(format!(
                "unknown pointer `{other}` (expected fine|coarse|none)"
            ))),
        },
        _ => Err(denied("`pointer` must be a string: fine|coarse|none")),
    }
}

fn parse_contrast_mode(value: &PayloadValue) -> Result<ContrastMode, FormaError> {
    match value {
        PayloadValue::Str(name) => match name.as_str() {
            "standard" => Ok(ContrastMode::Standard),
            "high" => Ok(ContrastMode::High),
            "forced_colors" => Ok(ContrastMode::ForcedColors),
            other => Err(denied(format!(
                "unknown contrast_mode `{other}` (expected standard|high|forced_colors)"
            ))),
        },
        _ => Err(denied(
            "`contrast_mode` must be a string: standard|high|forced_colors",
        )),
    }
}

fn parse_color_scheme(value: &PayloadValue) -> Result<ColorScheme, FormaError> {
    match value {
        PayloadValue::Str(name) => match name.as_str() {
            "light" => Ok(ColorScheme::Light),
            "dark" => Ok(ColorScheme::Dark),
            other => Err(denied(format!(
                "unknown color_scheme `{other}` (expected light|dark)"
            ))),
        },
        _ => Err(denied("`color_scheme` must be a string: light|dark")),
    }
}

fn color_scheme_name(scheme: ColorScheme) -> &'static str {
    match scheme {
        ColorScheme::Light => "light",
        ColorScheme::Dark => "dark",
    }
}

fn parse_platform(raw: &str) -> Result<Platform, FormaError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "macos" | "mac" => Ok(Platform::MacOS),
        "windows" | "win32" => Ok(Platform::Windows),
        "linux" | "linux_gnome" | "linux-gnome" | "gnome" => Ok(Platform::LinuxGnome),
        "harmonyos_pc" | "harmonyos-pc" | "harmony_pc" => Ok(Platform::HarmonyPc),
        "ios" => Ok(Platform::Ios),
        "android" => Ok(Platform::Android),
        "harmonyos_mobile" | "harmonyos-mobile" | "harmony_mobile" | "harmonyos" => {
            Ok(Platform::HarmonyMobile)
        }
        "web" => Ok(Platform::Web),
        other => Err(FormaError::InvalidOperation {
            reason: format!("unknown platform `{other}`"),
        }),
    }
}

fn platform_name(platform: Platform) -> &'static str {
    match platform {
        Platform::MacOS => "macos",
        Platform::Windows => "windows",
        Platform::LinuxGnome => "linux_gnome",
        Platform::HarmonyPc => "harmonyos_pc",
        Platform::Ios => "ios",
        Platform::Android => "android",
        Platform::HarmonyMobile => "harmonyos_mobile",
        Platform::Web => "web",
    }
}

fn pointer_name(pointer: PointerPrecision) -> &'static str {
    match pointer {
        PointerPrecision::Fine => "fine",
        PointerPrecision::Coarse => "coarse",
        PointerPrecision::None => "none",
    }
}

fn contrast_mode_name(mode: ContrastMode) -> &'static str {
    match mode {
        ContrastMode::Standard => "standard",
        ContrastMode::High => "high",
        ContrastMode::ForcedColors => "forced_colors",
    }
}

fn environment_payload(env: &AdaptiveEnvironment) -> PayloadValue {
    PayloadValue::Map(BTreeMap::from([
        (
            "platform".to_string(),
            PayloadValue::Str(env.platform.clone()),
        ),
        ("dlp".to_string(), PayloadValue::Str(env.dlp.clone())),
        (
            "pointer".to_string(),
            PayloadValue::Str(pointer_name(env.primary_pointer).to_string()),
        ),
        (
            "text_scale".to_string(),
            PayloadValue::Num(f64::from(env.text_scale)),
        ),
        (
            "contrast_mode".to_string(),
            PayloadValue::Str(contrast_mode_name(env.contrast_mode).to_string()),
        ),
        (
            "color_scheme".to_string(),
            PayloadValue::Str(color_scheme_name(env.color_scheme).to_string()),
        ),
        (
            "reduced_motion".to_string(),
            PayloadValue::Bool(env.reduced_motion),
        ),
        (
            "glass_opacity".to_string(),
            PayloadValue::Num(f64::from(env.glass_opacity)),
        ),
    ]))
}

/// Build an explicit `EnvironmentInput` preserving the host platform from `env`.
fn environment_input(
    env: &AdaptiveEnvironment,
    window_width: f32,
    platform: Platform,
) -> EnvironmentInput {
    let hover_capable = matches!(env.primary_pointer, PointerPrecision::Fine);
    EnvironmentInput {
        window_width_dp: window_width.max(0.0) as u32,
        pointer: env.primary_pointer,
        hover_capable,
        keyboard_attached: hover_capable,
        input_mode: match env.primary_pointer {
            PointerPrecision::Coarse => ActiveInputMode::Touch,
            PointerPrecision::Fine | PointerPrecision::None => ActiveInputMode::Pointer,
        },
        text_scale: env.text_scale,
        contrast: env.contrast_mode,
        reduced_motion: env.reduced_motion,
        reduced_transparency: false,
        glass_opacity: env.glass_opacity,
        power_saver: false,
        window_focused: true,
        gpu_tier: GpuTier::Standard,
        locale: "en",
        platform,
    }
}

fn resolve_host_platform(raw: &str) -> Result<Platform, FormaError> {
    if raw.trim().is_empty() {
        Ok(Platform::default())
    } else {
        parse_platform(raw)
    }
}

fn resolve_theme(
    dlp_id: &str,
    fallback_id: &str,
    env: &AdaptiveEnvironment,
    platform: Platform,
) -> Result<Theme, FormaError> {
    let target = if dlp_id.is_empty() {
        fallback_id
    } else {
        dlp_id
    };
    if Theme::by_id(target, env.color_scheme, env.contrast_mode).is_none() {
        return Err(FormaError::InvalidOperation {
            reason: format!("unknown DLP pack `{target}`"),
        });
    }
    let mut effective = env.clone();
    if effective.dlp.is_empty() {
        effective.dlp = target.to_string();
    }
    Ok(Theme::for_environment(platform, &effective))
}

/// `forma/set_adaptive_env`: validate atomically, resolve via `forma-design`, and apply.
pub(crate) fn set_adaptive_env(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    for key in map.keys() {
        if !ENV_FIELDS.contains(&key.as_str()) {
            return Err(denied(format!(
                "unknown field `{key}` (expected one of {})",
                env_fields_hint()
            )));
        }
    }
    if map.is_empty() {
        return Err(denied(format!(
            "pass at least one of {}",
            env_fields_hint()
        )));
    }
    let previous = ctx.engine.adaptive_environment();
    let mut next = previous.clone();
    let mut window = None;
    if let Some(value) = map.get("window_size") {
        let PayloadValue::Map(size) = value else {
            return Err(denied(
                "`window_size` must be an object with numeric `width` and `height`",
            ));
        };
        let width = env_number(size.get("width"), "window_size.width")?;
        let height = env_number(size.get("height"), "window_size.height")?;
        if width <= 0.0 || height <= 0.0 {
            return Err(denied("`window_size` must be positive"));
        }
        window = Some(Size { width, height });
    }
    if let Some(value) = map.get("pointer") {
        next.primary_pointer = parse_pointer(value)?;
    }
    if let Some(value) = map.get("text_scale") {
        next.text_scale = env_number(Some(value), "text_scale")?;
    }
    if let Some(value) = map.get("contrast_mode") {
        next.contrast_mode = parse_contrast_mode(value)?;
    }
    if let Some(value) = map.get("color_scheme") {
        next.color_scheme = parse_color_scheme(value)?;
    }
    if let Some(value) = map.get("glass_opacity") {
        next.glass_opacity = env_number(Some(value), "glass_opacity")?;
    }
    if let Some(value) = map.get("reduced_motion") {
        let PayloadValue::Bool(flag) = value else {
            return Err(denied("`reduced_motion` must be a boolean"));
        };
        next.reduced_motion = *flag;
    }
    if let Some(value) = map.get("platform") {
        let PayloadValue::Str(raw) = value else {
            return Err(denied("`platform` must be a non-empty string"));
        };
        if raw.trim().is_empty() {
            return Err(denied("`platform` must be a non-empty string"));
        }
        let parsed = parse_platform(raw)?;
        next.platform = platform_name(parsed).to_string();
    }
    if let Some(value) = map.get("dlp") {
        let PayloadValue::Str(dlp) = value else {
            return Err(denied("`dlp` must be a non-empty string"));
        };
        if dlp.trim().is_empty() {
            return Err(denied("`dlp` must be a non-empty string"));
        }
        next.dlp = dlp.clone();
    }
    if let Err(err) = next.validate() {
        return Err(denied(format!(
            "invalid adaptive environment ({err}); nothing was applied"
        )));
    }

    let platform = resolve_host_platform(&next.platform)?;
    let target_width = window.map_or_else(|| ctx.engine.viewport().width, |s| s.width);
    let resolution = resolve_environment(&environment_input(&next, target_width, platform));
    let theme = resolve_theme(next.dlp.as_str(), resolution.dlp_id, &next, platform)?;

    // All validation passed; mutate engine state only now.
    if let Some(window) = window {
        ctx.engine.set_viewport(window)?;
    }
    ctx.engine.set_adaptive_environment(next.clone())?;
    let tier = material_tier(&next);
    let roles: Vec<(NodeId, SurfaceRole)> = ctx.engine.surface_role_entries();
    for (node, role) in roles {
        let design_role = match role {
            SurfaceRole::Canvas => forma_design::SurfaceRole::Canvas,
            SurfaceRole::Elevated => forma_design::SurfaceRole::Elevated,
            SurfaceRole::Chrome => forma_design::SurfaceRole::Chrome,
            SurfaceRole::Transient => forma_design::SurfaceRole::Transient,
            SurfaceRole::Scrim => forma_design::SurfaceRole::Scrim,
        };
        let material = theme.resolve_material(design_role, tier);
        ctx.engine.bind_surface_material(node, Some(material));
    }
    let tokens = theme.tokens_for_tier(tier);
    let tokens_changed = ctx.engine.resolved_tokens() != Some(tokens);
    ctx.engine.set_resolved_tokens(tokens);
    let report = ctx.engine.tick(ctx.graph, ctx.root)?;
    let viewport = ctx.engine.viewport();
    let relayout = report.layout_passes > 0;
    let resolved_dlp_id = if next.dlp.is_empty() {
        resolution.dlp_id
    } else {
        next.dlp.as_str()
    };
    let mut out = untrusted(format!(
        "adaptive env applied: platform={:?}, pointer={}, text_scale={:.2}, contrast_mode={}, \
color_scheme={}, glass_opacity={:.2}, reduced_motion={}, dlp={:?}; window={}x{}; relayout={relayout}; resolved: \
size_class={:?}, min_hit_target_dp={}, min_hit_gap_dp={}, motion_ms={}, material_tier={:?}, \
navigation_mode={:?}, dlp_id={resolved_dlp_id}",
        platform,
        pointer_name(next.primary_pointer),
        next.text_scale,
        contrast_mode_name(next.contrast_mode),
        color_scheme_name(next.color_scheme),
        next.glass_opacity,
        next.reduced_motion,
        next.dlp,
        viewport.width,
        viewport.height,
        resolution.size_class,
        resolution.min_hit_target_dp,
        resolution.min_hit_gap_dp,
        resolution.motion_ms,
        resolution.material_tier,
        resolution.navigation_mode,
    ));
    out.insert("environment".to_string(), environment_payload(&next));
    out.insert("previous".to_string(), environment_payload(&previous));
    out.insert(
        "tokens".to_string(),
        PayloadValue::Map(BTreeMap::from([
            (
                "material_tier".to_string(),
                PayloadValue::Str(format!("{tier:?}")),
            ),
            (
                "surface_border_width".to_string(),
                PayloadValue::Num(f64::from(
                    ctx.engine
                        .resolved_tokens()
                        .map_or(0, |tokens| tokens.surface_border_width),
                )),
            ),
            ("changed".to_string(), PayloadValue::Bool(tokens_changed)),
        ])),
    );
    out.insert(
        "resolution".to_string(),
        PayloadValue::Map(BTreeMap::from([
            (
                "platform".to_string(),
                PayloadValue::Str(platform_name(platform).to_string()),
            ),
            (
                "size_class".to_string(),
                PayloadValue::Str(format!("{:?}", resolution.size_class)),
            ),
            (
                "min_hit_target_dp".to_string(),
                PayloadValue::Num(f64::from(resolution.min_hit_target_dp)),
            ),
            (
                "min_hit_gap_dp".to_string(),
                PayloadValue::Num(f64::from(resolution.min_hit_gap_dp)),
            ),
            (
                "motion_ms".to_string(),
                PayloadValue::Num(f64::from(resolution.motion_ms)),
            ),
            (
                "material_tier".to_string(),
                PayloadValue::Str(format!("{:?}", resolution.material_tier)),
            ),
            (
                "navigation_mode".to_string(),
                PayloadValue::Str(format!("{:?}", resolution.navigation_mode)),
            ),
            (
                "content_clamp".to_string(),
                PayloadValue::Bool(resolution.content_clamp),
            ),
            (
                "dlp_id".to_string(),
                PayloadValue::Str(resolved_dlp_id.to_string()),
            ),
        ])),
    );
    out.insert(
        "viewport".to_string(),
        PayloadValue::Map(BTreeMap::from([
            (
                "width".to_string(),
                PayloadValue::Num(f64::from(viewport.width)),
            ),
            (
                "height".to_string(),
                PayloadValue::Num(f64::from(viewport.height)),
            ),
        ])),
    );
    out.insert("relayout".to_string(), PayloadValue::Bool(relayout));
    Ok(PayloadValue::Map(out))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{AgentActionDispatcher, AgentActionSpec};
    use forma_kernel::{ReactiveGraph, Role};
    use forma_runtime::{FrameEngine, HitlLedger};

    struct NullActions;
    impl AgentActionDispatcher for NullActions {
        fn describe(&self, _: &str) -> Option<AgentActionSpec> {
            None
        }
        fn invoke(&mut self, _: &str, _: &PayloadValue) -> Result<PayloadValue, FormaError> {
            Ok(PayloadValue::Null)
        }
    }

    fn run(
        engine: &mut FrameEngine,
        root: NodeId,
        payload: PayloadValue,
    ) -> Result<PayloadValue, FormaError> {
        let graph = ReactiveGraph::new();
        let mut hitl = HitlLedger::new();
        let mut actions = NullActions;
        let mut ctx = AxContext {
            graph: &graph,
            engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        set_adaptive_env(&mut ctx, &payload)
    }

    #[test]
    fn unknown_dlp_returns_invalid_operation_without_mutating_state() {
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let root = engine.create_node();
        engine.register_ax(root, Role::Button, "OK").unwrap();
        let before_env = engine.adaptive_environment();
        let before_tokens = engine.resolved_tokens();

        let err = run(
            &mut engine,
            root,
            PayloadValue::Map(BTreeMap::from([(
                "dlp".to_string(),
                PayloadValue::Str("dlp-no-such-pack".into()),
            )])),
        )
        .unwrap_err();
        assert!(
            matches!(err, FormaError::InvalidOperation { ref reason } if reason.contains("dlp-no-such-pack")),
            "{err:?}"
        );
        assert_eq!(engine.adaptive_environment(), before_env);
        assert_eq!(engine.resolved_tokens(), before_tokens);

        run(
            &mut engine,
            root,
            PayloadValue::Map(BTreeMap::from([(
                "dlp".to_string(),
                PayloadValue::Str("dlp-cjk".into()),
            )])),
        )
        .unwrap();
        assert_eq!(
            engine.resolved_tokens(),
            Some(
                Theme::by_id("cjk", ColorScheme::Light, ContrastMode::Standard)
                    .unwrap()
                    .resolved_tokens()
            )
        );
    }

    #[test]
    fn switching_env_preserves_existing_platform_instead_of_pinning_macos() {
        let mut engine = FrameEngine::new(Size {
            width: 1280.0,
            height: 720.0,
        });
        let root = engine.create_node();
        engine.register_ax(root, Role::Button, "OK").unwrap();
        engine
            .set_adaptive_environment(AdaptiveEnvironment {
                platform: "windows".to_string(),
                ..AdaptiveEnvironment::default()
            })
            .unwrap();

        let out = run(
            &mut engine,
            root,
            PayloadValue::Map(BTreeMap::from([(
                "text_scale".to_string(),
                PayloadValue::Num(1.25),
            )])),
        )
        .unwrap();
        let PayloadValue::Map(map) = out else {
            panic!("expected map");
        };
        let PayloadValue::Map(res) = map.get("resolution").unwrap() else {
            panic!("expected resolution map");
        };
        assert_eq!(
            res.get("platform"),
            Some(&PayloadValue::Str("windows".to_string()))
        );
        assert_eq!(
            res.get("dlp_id"),
            Some(&PayloadValue::Str("dlp-windows-fluent2".to_string()))
        );
        assert_eq!(engine.adaptive_environment().platform, "windows");
    }

    #[test]
    fn color_scheme_switches_tokens_and_rejects_unknown_value() {
        let mut engine = FrameEngine::new(Size {
            width: 320.0,
            height: 240.0,
        });
        let root = engine.create_node();
        engine.register_ax(root, Role::Button, "OK").unwrap();

        run(
            &mut engine,
            root,
            PayloadValue::Map(BTreeMap::from([(
                "color_scheme".to_string(),
                PayloadValue::Str("light".into()),
            )])),
        )
        .unwrap();
        assert_eq!(
            engine.adaptive_environment().color_scheme,
            ColorScheme::Light
        );
        let light_bg = engine
            .resolved_tokens()
            .unwrap()
            .get(forma_kernel::ColorRole::Background);

        let dark_out = run(
            &mut engine,
            root,
            PayloadValue::Map(BTreeMap::from([(
                "color_scheme".to_string(),
                PayloadValue::Str("dark".into()),
            )])),
        )
        .unwrap();
        assert_eq!(
            engine.adaptive_environment().color_scheme,
            ColorScheme::Dark
        );
        let dark_bg = engine
            .resolved_tokens()
            .unwrap()
            .get(forma_kernel::ColorRole::Background);
        assert_ne!(light_bg, dark_bg);
        let PayloadValue::Map(map) = dark_out else {
            panic!("expected map");
        };
        let PayloadValue::Map(env_map) = map.get("environment").unwrap() else {
            panic!("expected environment map");
        };
        assert_eq!(
            env_map.get("color_scheme"),
            Some(&PayloadValue::Str("dark".into()))
        );

        let before = engine.adaptive_environment();
        let before_tokens = engine.resolved_tokens();
        let err = run(
            &mut engine,
            root,
            PayloadValue::Map(BTreeMap::from([(
                "color_scheme".to_string(),
                PayloadValue::Str("sepia".into()),
            )])),
        )
        .unwrap_err();
        assert!(err.to_string().contains("color_scheme"), "{err:?}");
        assert_eq!(engine.adaptive_environment(), before);
        assert_eq!(engine.resolved_tokens(), before_tokens);

        let non_str = run(
            &mut engine,
            root,
            PayloadValue::Map(BTreeMap::from([(
                "color_scheme".to_string(),
                PayloadValue::Bool(true),
            )])),
        )
        .unwrap_err();
        assert!(non_str.to_string().contains("color_scheme"), "{non_str:?}");
        assert_eq!(engine.adaptive_environment(), before);
    }
}
