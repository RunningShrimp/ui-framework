//! 环境裁决 → 令牌/材质解析(core-engine §5.2 `resolve_tokens` / `resolve_material`
//! 与 platform-design-languages §6.2 降级阶梯的落点)。
//!
//! 字面色绑定([`fill_role_of_literal`] / [`ink_role_of_literal`])是把既有字面色用法
//! 接到语义角色上的迁移入口:前端写入字面色时顺带登记它对应的角色,引擎此后按
//! 角色从当前令牌集取色(E-M8 详设 §2.2)。
//!
//! 规范契约的 `env` 形参在这里拆成两步:环境 → 材质档位 → 令牌集。档位有两条
//! 阶梯——内核环境只承载对比度这一根轴 4 输入([`material_tier`]),设计层环境
//! 输入承载完整四轴(`crate::environment::resolve`)——两条阶梯产出同一个
//! [`MaterialTier`],解析函数只吃档位,所以两条路径得到同一份令牌。

use crate::dlp::{DesignLanguagePack, ExtendedColors, Tokens, high_contrast_tokens};
use crate::primitives::MaterialTier;
use forma_kernel::extension::{AdaptiveEnvironment, COLOR_ROLE_COUNT};
use forma_kernel::{ColorRole, ContrastMode, ResolvedMaterial, ResolvedTokenSet, SurfaceRole};

fn is_dark_background(bg: [u8; 4]) -> bool {
    let luma = 0.2126 * f32::from(bg[0]) + 0.7152 * f32::from(bg[1]) + 0.0722 * f32::from(bg[2]);
    luma < 128.0
}

/// 把令牌表与扩展语义色投影成内核的 13 角色解析令牌集(描边宽度为 0,ADR-021)。
#[must_use]
pub fn tokens_to_resolved_with_ext(tokens: &Tokens, ext: &ExtendedColors) -> ResolvedTokenSet {
    let c = tokens.colors;
    ResolvedTokenSet::from_colors([
        c.background,
        c.surface,
        c.elevated,
        c.text,
        c.text_muted,
        c.accent,
        c.on_accent,
        c.danger,
        c.border,
        c.focus_ring,
        ext.success,
        ext.warning,
        ext.info,
    ])
}

/// 把令牌表投影成内核的 13 角色解析令牌集(反馈色按背景极性取 `ExtendedColors` 默认值,描边宽度为 0)。
#[must_use]
pub fn tokens_to_resolved(tokens: &Tokens) -> ResolvedTokenSet {
    let ext = if is_dark_background(tokens.colors.background) {
        ExtendedColors::dark_default()
    } else {
        ExtendedColors::light_default()
    };
    tokens_to_resolved_with_ext(tokens, &ext)
}

/// 内核环境的材质档位(规范 §6.2 轴 4 降级阶梯的 CPU 管线子集):
/// 1. `High` / `ForcedColors` → 高对比安全态;
/// 2. `glass_opacity == 0.0`(ultraclear = 用户关透明,等价 reduced
///    transparency)→ `Solid`,表面强制不透明;
/// 3. 其余 → `Full`。
#[must_use]
pub fn material_tier(env: &AdaptiveEnvironment) -> MaterialTier {
    if matches!(
        env.contrast_mode,
        ContrastMode::High | ContrastMode::ForcedColors
    ) {
        return MaterialTier::HighContrast;
    }
    if env.glass_opacity == 0.0 {
        return MaterialTier::Solid;
    }
    MaterialTier::Full
}

/// 将材质档位投影到最小内核环境(供统一 `DesignLanguagePack` 契约调用)。
fn env_for_tier(tier: MaterialTier) -> AdaptiveEnvironment {
    match tier {
        MaterialTier::HighContrast => AdaptiveEnvironment {
            contrast_mode: ContrastMode::High,
            ..AdaptiveEnvironment::default()
        },
        MaterialTier::Solid => AdaptiveEnvironment {
            glass_opacity: 0.0,
            ..AdaptiveEnvironment::default()
        },
        MaterialTier::Full | MaterialTier::Balanced => AdaptiveEnvironment::default(),
    }
}

/// 按材质档位解析包的令牌集(规范 §6.2 降级底线)。
#[must_use]
pub fn resolve_tokens(pack: &dyn DesignLanguagePack, tier: MaterialTier) -> ResolvedTokenSet {
    let raw = pack.resolve_tokens(&env_for_tier(tier));
    match tier {
        MaterialTier::HighContrast => {
            let system = high_contrast_tokens();
            let mut resolved = tokens_to_resolved(&system);
            resolved.surface_border_width = system.border_width.max(2);
            enforce_level3(resolved)
        }
        MaterialTier::Solid => {
            let mut colors = [[0, 0, 0, 255]; COLOR_ROLE_COUNT];
            for role in ColorRole::ALL {
                let mut rgba = raw.get(role);
                if matches!(
                    role,
                    ColorRole::Background | ColorRole::Surface | ColorRole::Elevated
                ) {
                    rgba[3] = 255;
                }
                colors[role.index()] = rgba;
            }
            ResolvedTokenSet::from_colors(colors)
        }
        MaterialTier::Full | MaterialTier::Balanced => raw,
    }
}

/// L3 高对比安全态强制(core-engine §6.2 `HighContrastSafe`)。
///
/// 所有角色 alpha 置 255(零透明),描边宽度只抬不降(下限 2,「强制 2px
/// 描边」)。这是 [`resolve_tokens_from`] HighContrast 档的单一出口,系统包
/// 与第三方包同路。
#[must_use]
pub fn enforce_level3(tokens: ResolvedTokenSet) -> ResolvedTokenSet {
    let mut colors = [[0, 0, 0, 255]; COLOR_ROLE_COUNT];
    for role in ColorRole::ALL {
        let mut rgba = tokens.get(role);
        rgba[3] = 255;
        colors[role.index()] = rgba;
    }
    let mut resolved = ResolvedTokenSet::from_colors(colors);
    resolved.surface_border_width = tokens.surface_border_width.max(2);
    resolved
}

/// [`resolve_tokens`] 的令牌表入参版:`base` 是包在满档下的令牌表。
///
/// - `HighContrast`:任何包都落到系统高对比调色板(`HighContrastPack` 的令牌),
///   并带上它的描边宽度;经 [`enforce_level3`] 收口(零透明 + 描边下限 2)。
/// - `Solid`:包自身令牌,但三个表面角色强制不透明。
/// - `Full` / `Balanced`:包自身令牌(平面色管线里两档同色)。
#[must_use]
pub fn resolve_tokens_from(base: &Tokens, tier: MaterialTier) -> ResolvedTokenSet {
    match tier {
        MaterialTier::HighContrast => {
            let system = high_contrast_tokens();
            let mut resolved = tokens_to_resolved(&system);
            resolved.surface_border_width = system.border_width;
            enforce_level3(resolved)
        }
        MaterialTier::Solid => {
            let plain = tokens_to_resolved(base);
            let mut colors = [[0, 0, 0, 0]; COLOR_ROLE_COUNT];
            for role in ColorRole::ALL {
                let mut rgba = plain.get(role);
                if matches!(
                    role,
                    ColorRole::Background | ColorRole::Surface | ColorRole::Elevated
                ) {
                    rgba[3] = 255;
                }
                colors[role.index()] = rgba;
            }
            ResolvedTokenSet::from_colors(colors)
        }
        MaterialTier::Full | MaterialTier::Balanced => tokens_to_resolved(base),
    }
}

/// 按表面角色与材质档位解析材质。描边只在高对比档下出现在浮层类表面
/// (规范 §6.2:Elevated「纯色 + 2px 高对比实边框」、Transient「不透明高对比
/// 浮层 + 明显外描边」);Chrome 的高对比「分割线」是分隔件,不在这里出。
#[must_use]
pub fn resolve_material(
    pack: &dyn DesignLanguagePack,
    role: SurfaceRole,
    tier: MaterialTier,
) -> ResolvedMaterial {
    let border = match (tier, role) {
        (MaterialTier::HighContrast, SurfaceRole::Elevated | SurfaceRole::Transient) => {
            let mut border = high_contrast_tokens().colors.border;
            border[3] = 255;
            Some(border)
        }
        _ => None,
    };
    let mut color = pack.resolve_material(role, &env_for_tier(tier)).color;
    // L3 零透明:高对比档下材质实色不透明(规范 §6.2 HighContrastSafe)。
    if tier == MaterialTier::HighContrast {
        let hc = high_contrast_tokens().colors;
        color = match role {
            SurfaceRole::Canvas => hc.background,
            SurfaceRole::Elevated => hc.elevated,
            SurfaceRole::Chrome | SurfaceRole::Transient | SurfaceRole::Scrim => hc.surface,
        };
        color[3] = 255;
    }
    ResolvedMaterial { color, border }
}

/// 材质档位 → 系统合成器背景映射(平台规范 L246「OS 挂钩 + 引擎回退」、
/// L487「失焦/节能→中性纯色;高对比→实色」)。Full/Balanced 走常驻底板
/// `Mica`;Solid/HighContrast 回退实色即 `None`。`solid_supported == false`
/// 表示宿主连实色回退都不可用(过渡帧),此时宁可无背景不可错背景。
#[must_use]
pub fn backdrop_for_material(
    tier: MaterialTier,
    solid_supported: bool,
) -> forma_kernel::NativeBackdrop {
    match (tier, solid_supported) {
        (MaterialTier::Full | MaterialTier::Balanced, true) => forma_kernel::NativeBackdrop::Mica,
        _ => forma_kernel::NativeBackdrop::None,
    }
}

/// EI-02 自适应 Scrim 遮罩不透明度上限(实现护栏,非规范常量):
/// 遮罩再浓也不能掩埋被保护的内容本身。
pub const SCRIM_ALPHA_CEILING: f32 = 0.8;

/// 采样桥接(EI02-LOOP-M1):把内核 `RenderBackend::sample_luminance_stats`
/// 的实测对比度直接接入 scrim 决策,语义与 [`scrim_alpha_for`] 逐位一致
/// (取 `stats.contrast` 为 measured Lc)。
///
/// # 参数
/// - `stats`:渲染后端回读的区域亮度统计(EI-02 护栏数据源);
/// - `target_lc` / `base_alpha`:语义同 [`scrim_alpha_for`]。
#[must_use]
pub fn scrim_alpha_from_stats(
    stats: forma_kernel::LuminanceStats,
    target_lc: f32,
    base_alpha: f32,
) -> f32 {
    scrim_alpha_for(stats.contrast, target_lc, base_alpha)
}

/// 自适应 Scrim 决策(EI-02,platform §4 L352「按差额注入」):
///
/// - 达标 → 原样返回 `base_alpha`,不加雾;
/// - 未达标 → `base + (上限 - base) × deficit_ratio`,clamp 到 `[0, 上限]`;
/// - 对比度不可测(`measured_lc <= 0` 或 `target_lc <= 0`)→ 返回上限:
///   EI-02 是可读性红线,不可测时宁可过保护;
/// - `base_alpha < 0` 按 0 处理。纯函数、确定性;实测值采样见
///   `RenderBackend::sample_luminance_stats`,桥接见 [`scrim_alpha_from_stats`]。
#[must_use]
pub fn scrim_alpha_for(measured_lc: f32, target_lc: f32, base_alpha: f32) -> f32 {
    if measured_lc <= 0.0 || target_lc <= 0.0 {
        return SCRIM_ALPHA_CEILING;
    }
    if measured_lc >= target_lc {
        return base_alpha.max(0.0);
    }
    let deficit_ratio = (target_lc - measured_lc) / target_lc;
    let base = base_alpha.max(0.0);
    (base + (SCRIM_ALPHA_CEILING - base) * deficit_ratio).clamp(0.0, SCRIM_ALPHA_CEILING)
}

/// 字面色对应的语义角色:仅当它与令牌表里某个颜色逐字节相等时才绑定。
/// 自定义字面色不等于任何令牌色,于是不会被绑定,也就不随环境切换而变。
///
/// 底色与墨色必须分开推断。同一个字节值可以同时等于两个令牌:默认包的
/// `on_accent`、`surface`、`elevated` 同为纯白,纯白作底色时应绑表面、
/// 作强调底上的墨色时应绑 `OnAccent`——单一顺序无法区分这两种用法。
#[must_use]
pub fn fill_role_of_literal(tokens: &Tokens, rgba: [u8; 4]) -> Option<ColorRole> {
    const FILL_ORDER: [ColorRole; 8] = [
        ColorRole::Background,
        ColorRole::Surface,
        ColorRole::Elevated,
        ColorRole::Accent,
        ColorRole::Danger,
        ColorRole::Border,
        ColorRole::FocusRing,
        ColorRole::Text,
    ];
    let resolved = tokens_to_resolved(tokens);
    FILL_ORDER
        .into_iter()
        .find(|role| resolved.get(*role) == rgba)
}

/// 墨色推断所在的底色上下文。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FillBinding {
    /// 底色未绘制(透明或未设)。
    None,
    /// 底色已绑定到某个语义角色。
    Role(ColorRole),
    /// 底色是自定义字面色:墨色不做推断。
    Custom,
}

/// 字面墨色对应的语义角色:仅当它与令牌表里某个颜色逐字节相等时才绑定。
///
/// 落在强调/危险底上的墨色先与 `on_accent` 比对(落在别的底上时纯白不推断,
/// 因为无法判断它是不是「底色上的反色」);其余情况按正文 → 次要文字 … 的
/// 顺序取首个匹配。底色是自定义字面色时不推断。
#[must_use]
pub fn ink_role_of_literal(
    tokens: &Tokens,
    rgba: [u8; 4],
    on_fill: FillBinding,
) -> Option<ColorRole> {
    if on_fill == FillBinding::Custom {
        return None;
    }
    let resolved = tokens_to_resolved(tokens);
    if matches!(
        on_fill,
        FillBinding::Role(ColorRole::Accent | ColorRole::Danger)
    ) && resolved.get(ColorRole::OnAccent) == rgba
    {
        return Some(ColorRole::OnAccent);
    }
    // 表面三角色是底色,墨色永不绑到它们:底色未知时的纯白保持字面值。
    const INK_ORDER: [ColorRole; 6] = [
        ColorRole::Text,
        ColorRole::TextMuted,
        ColorRole::Accent,
        ColorRole::Danger,
        ColorRole::Border,
        ColorRole::FocusRing,
    ];
    INK_ORDER
        .into_iter()
        .find(|role| resolved.get(*role) == rgba)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::dlp::{CjkPack, DefaultPack, HighContrastPack, M3ExpressivePack, pack};
    use crate::environment::{EnvironmentInput, resolve};
    use crate::primitives::{MaterialTier, SurfaceRole};
    use forma_kernel::extension::{AdaptiveEnvironment, ContrastMode};
    use forma_kernel::{ColorRole, ResolvedTokenSet};

    use super::*;

    #[test]
    fn tokens_to_resolved_carries_every_role() {
        let c = DefaultPack.tokens().colors;
        let resolved = tokens_to_resolved(&DefaultPack.tokens());
        assert_eq!(resolved.get(ColorRole::Background), c.background);
        assert_eq!(resolved.get(ColorRole::Surface), c.surface);
        assert_eq!(resolved.get(ColorRole::Elevated), c.elevated);
        assert_eq!(resolved.get(ColorRole::Text), c.text);
        assert_eq!(resolved.get(ColorRole::TextMuted), c.text_muted);
        assert_eq!(resolved.get(ColorRole::Accent), c.accent);
        assert_eq!(resolved.get(ColorRole::OnAccent), c.on_accent);
        assert_eq!(resolved.get(ColorRole::Danger), c.danger);
        assert_eq!(resolved.get(ColorRole::Border), c.border);
        assert_eq!(resolved.get(ColorRole::FocusRing), c.focus_ring);
        assert_eq!(
            resolved.get(ColorRole::Success),
            ExtendedColors::light_default().success
        );
        assert_eq!(
            resolved.get(ColorRole::Warning),
            ExtendedColors::light_default().warning
        );
        assert_eq!(
            resolved.get(ColorRole::Info),
            ExtendedColors::light_default().info
        );
        assert_eq!(resolved.surface_border_width, 0);
    }

    #[test]
    fn tokens_to_resolved_with_ext_uses_ext_info() {
        let mut ext = ExtendedColors::light_default();
        ext.info = [10, 20, 30, 255];
        let resolved = tokens_to_resolved_with_ext(&DefaultPack.tokens(), &ext);
        assert_eq!(resolved.get(ColorRole::Info), [10, 20, 30, 255]);
    }

    #[test]
    fn full_and_balanced_tiers_map_to_mica_backdrop() {
        use forma_kernel::NativeBackdrop;
        assert_eq!(
            backdrop_for_material(MaterialTier::Full, true),
            NativeBackdrop::Mica
        );
        assert_eq!(
            backdrop_for_material(MaterialTier::Balanced, true),
            NativeBackdrop::Mica
        );
    }

    #[test]
    fn solid_and_high_contrast_tiers_fall_back_to_none() {
        use forma_kernel::NativeBackdrop;
        assert_eq!(
            backdrop_for_material(MaterialTier::Solid, true),
            NativeBackdrop::None
        );
        assert_eq!(
            backdrop_for_material(MaterialTier::HighContrast, true),
            NativeBackdrop::None
        );
    }

    #[test]
    fn missing_solid_fallback_suppresses_every_backdrop() {
        use forma_kernel::NativeBackdrop;
        assert_eq!(
            backdrop_for_material(MaterialTier::Full, false),
            NativeBackdrop::None
        );
        assert_eq!(
            backdrop_for_material(MaterialTier::Balanced, false),
            NativeBackdrop::None
        );
    }

    #[test]
    fn high_contrast_tier_yields_system_palette_for_every_pack() {
        let system = tokens_to_resolved(&HighContrastPack.tokens());
        for id in [
            "dlp-default",
            "dlp-cjk",
            "dlp-android-m3e",
            "dlp-high-contrast",
            "dlp-apple-hig",
            "dlp-windows-fluent2",
            "dlp-gnome-adwaita",
            "dlp-harmonyos-pc",
            "dlp-harmonyos-mobile",
            "dlp-web-adaptive",
        ] {
            let p = pack(id).expect("内置包 id 必须可解析");
            let resolved = resolve_tokens(p, MaterialTier::HighContrast);
            for role in ColorRole::ALL {
                assert_eq!(resolved.get(role), system.get(role), "{id} {}", role.name());
            }
            assert_eq!(resolved.surface_border_width, 2, "{id}");
        }
        assert_ne!(
            resolve_tokens(&DefaultPack, MaterialTier::Full),
            resolve_tokens(&DefaultPack, MaterialTier::HighContrast)
        );
    }

    #[test]
    fn solid_tier_forces_opaque_surfaces() {
        let base = Tokens {
            colors: crate::dlp::Colors {
                background: [250, 250, 250, 120],
                surface: [255, 255, 255, 0],
                elevated: [255, 255, 255, 200],
                ..DefaultPack.tokens().colors
            },
            ..DefaultPack.tokens()
        };
        let solid = resolve_tokens_from(&base, MaterialTier::Solid);
        assert_eq!(solid.get(ColorRole::Background), [250, 250, 250, 255]);
        assert_eq!(solid.get(ColorRole::Surface), [255, 255, 255, 255]);
        assert_eq!(solid.get(ColorRole::Elevated), [255, 255, 255, 255]);
        assert_eq!(solid.surface_border_width, 0);
        let full = resolve_tokens_from(&base, MaterialTier::Full);
        assert_eq!(full.get(ColorRole::Surface), [255, 255, 255, 0]);
    }

    #[test]
    fn high_contrast_material_borders_elevated_and_transient_only() {
        for (role, bordered) in [
            (SurfaceRole::Canvas, false),
            (SurfaceRole::Elevated, true),
            (SurfaceRole::Chrome, false),
            (SurfaceRole::Transient, true),
            (SurfaceRole::Scrim, false),
        ] {
            let hc = resolve_material(&DefaultPack, role, MaterialTier::HighContrast);
            assert_eq!(hc.border.is_some(), bordered, "{role:?}");
            assert_eq!(hc.border, bordered.then_some([255, 255, 255, 255]));
            assert_eq!(
                resolve_material(&DefaultPack, role, MaterialTier::Full).border,
                None
            );
            assert_eq!(
                resolve_material(&DefaultPack, role, MaterialTier::Solid).border,
                None
            );
        }
        assert_eq!(
            resolve_material(
                &DefaultPack,
                SurfaceRole::Elevated,
                MaterialTier::HighContrast
            )
            .color,
            [32, 32, 32, 255]
        );
    }

    #[test]
    fn fill_role_binds_surfaces_and_fills_before_inks() {
        let t = DefaultPack.tokens();
        assert_eq!(
            fill_role_of_literal(&t, t.colors.accent),
            Some(ColorRole::Accent)
        );
        assert_eq!(
            fill_role_of_literal(&t, t.colors.danger),
            Some(ColorRole::Danger)
        );
        assert_eq!(
            fill_role_of_literal(&t, t.colors.background),
            Some(ColorRole::Background)
        );
        // 表面与浮层同为纯白:取填充顺序里的首个。
        assert_eq!(t.colors.surface, t.colors.elevated);
        assert_eq!(
            fill_role_of_literal(&t, [255, 255, 255, 255]),
            Some(ColorRole::Surface)
        );
        assert_eq!(fill_role_of_literal(&t, [1, 2, 3, 255]), None);
        assert_eq!(fill_role_of_literal(&t, [59, 130, 246, 254]), None);
    }

    #[test]
    fn ink_role_separates_on_accent_from_surface_white() {
        let t = DefaultPack.tokens();
        // 同一个纯白:作底色是表面,作强调底上的墨色是 OnAccent。
        assert_eq!(t.colors.on_accent, [255, 255, 255, 255]);
        assert_eq!(
            ink_role_of_literal(&t, t.colors.on_accent, FillBinding::Role(ColorRole::Accent)),
            Some(ColorRole::OnAccent)
        );
        assert_eq!(
            ink_role_of_literal(&t, t.colors.text, FillBinding::None),
            Some(ColorRole::Text)
        );
        assert_eq!(
            ink_role_of_literal(
                &t,
                t.colors.text_muted,
                FillBinding::Role(ColorRole::Surface)
            ),
            Some(ColorRole::TextMuted)
        );
    }

    #[test]
    fn ink_role_is_not_inferred_without_a_known_fill() {
        let t = DefaultPack.tokens();
        // 自定义底色上的墨色不推断;底色未知时纯白也不推断。
        assert_eq!(
            ink_role_of_literal(&t, t.colors.text, FillBinding::Custom),
            None
        );
        assert_eq!(
            ink_role_of_literal(&t, [255, 255, 255, 255], FillBinding::None),
            None
        );
        assert_eq!(
            ink_role_of_literal(
                &t,
                [255, 255, 255, 255],
                FillBinding::Role(ColorRole::Surface)
            ),
            None
        );
        assert_eq!(
            ink_role_of_literal(&t, [1, 2, 3, 255], FillBinding::None),
            None
        );
    }

    #[test]
    fn ultraclear_glass_opacity_falls_to_solid_tier() {
        let env = AdaptiveEnvironment {
            glass_opacity: 0.0,
            ..AdaptiveEnvironment::default()
        };
        assert_eq!(material_tier(&env), MaterialTier::Solid);
        let tinted = AdaptiveEnvironment {
            glass_opacity: 0.35,
            ..AdaptiveEnvironment::default()
        };
        assert_eq!(material_tier(&tinted), MaterialTier::Full);
        // 高对比优先于玻璃滑块:两条轴同时走极端仍落安全态。
        let forced = AdaptiveEnvironment {
            glass_opacity: 0.0,
            contrast_mode: ContrastMode::High,
            ..AdaptiveEnvironment::default()
        };
        assert_eq!(material_tier(&forced), MaterialTier::HighContrast);
    }

    #[test]
    fn kernel_and_design_ladders_agree_on_the_contrast_axis() {
        for (mode, expected) in [
            (ContrastMode::Standard, MaterialTier::Full),
            (ContrastMode::High, MaterialTier::HighContrast),
            (ContrastMode::ForcedColors, MaterialTier::HighContrast),
        ] {
            let kernel_tier = material_tier(&AdaptiveEnvironment {
                contrast_mode: mode,
                ..AdaptiveEnvironment::default()
            });
            let design_tier = resolve(&EnvironmentInput {
                contrast: mode,
                ..EnvironmentInput::default()
            })
            .material_tier;
            assert_eq!(kernel_tier, expected);
            assert_eq!(design_tier, expected);
        }
    }

    #[test]
    fn full_tier_keeps_each_pack_identity() {
        let by_fn: ResolvedTokenSet = resolve_tokens(&CjkPack, MaterialTier::Full);
        assert_eq!(by_fn, tokens_to_resolved(&CjkPack.tokens()));
        assert_eq!(
            resolve_tokens(&M3ExpressivePack, MaterialTier::Balanced).get(ColorRole::Accent),
            [103, 80, 164, 255]
        );
    }

    #[test]
    fn level3_forces_opaque_on_every_role() {
        let mut colors = [[10, 20, 30, 128]; COLOR_ROLE_COUNT];
        // 背景给一个已不透明的值,确认不会被改坏。
        colors[ColorRole::Background.index()] = [1, 2, 3, 255];
        let enforced = enforce_level3(ResolvedTokenSet::from_colors(colors));
        for role in ColorRole::ALL {
            assert_eq!(enforced.get(role)[3], 255, "{role:?}");
        }
        // RGB 通道保留。
        assert_eq!(enforced.get(ColorRole::Text)[0], 10);
    }

    #[test]
    fn level3_border_at_least_two_only_raises() {
        let colors = [[0, 0, 0, 255]; COLOR_ROLE_COUNT];
        let raised = enforce_level3(ResolvedTokenSet::from_colors(colors));
        assert_eq!(raised.surface_border_width, 2);
        let mut wider = ResolvedTokenSet::from_colors(colors);
        wider.surface_border_width = 3;
        assert_eq!(enforce_level3(wider).surface_border_width, 3);
    }

    #[test]
    fn high_contrast_resolution_is_opaque_for_every_pack() {
        let packs: [&dyn crate::dlp::DesignLanguagePack; 4] =
            [&DefaultPack, &CjkPack, &M3ExpressivePack, &HighContrastPack];
        for pack in packs {
            let resolved = resolve_tokens(pack, MaterialTier::HighContrast);
            for role in ColorRole::ALL {
                assert_eq!(resolved.get(role)[3], 255, "{:?} {role:?}", pack.id());
            }
            assert!(resolved.surface_border_width >= 2);
            for role in SurfaceRole::ALL {
                let m = resolve_material(pack, role, MaterialTier::HighContrast);
                assert_eq!(m.color[3], 255, "{:?} {role:?}", pack.id());
                if let Some(border) = m.border {
                    assert_eq!(border[3], 255, "{:?} {role:?} border", pack.id());
                }
            }
        }
    }

    #[test]
    fn solid_keeps_non_surface_alpha() {
        let mut tokens = DefaultPack.tokens();
        tokens.colors.text = [9, 9, 9, 128];
        let resolved = resolve_tokens_from(&tokens, MaterialTier::Solid);
        assert_eq!(resolved.get(ColorRole::Text)[3], 128);
        assert_eq!(resolved.get(ColorRole::Background)[3], 255);
    }
}

#[cfg(test)]
mod scrim_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::{SCRIM_ALPHA_CEILING, scrim_alpha_for, scrim_alpha_from_stats};

    #[test]
    fn meets_target_keeps_base_alpha() {
        assert!((scrim_alpha_for(75.0, 75.0, 0.0) - 0.0).abs() < f32::EPSILON);
        assert!((scrim_alpha_for(80.0, 75.0, 0.2) - 0.2).abs() < 1e-6);
    }

    #[test]
    fn deficit_proportional_gain_l048_to_target075() {
        // 样例(L320):实测 48、目标 75 → 明显加雾;60 的缺口小,雾更少。
        let at48 = scrim_alpha_for(48.0, 75.0, 0.0);
        let at60 = scrim_alpha_for(60.0, 75.0, 0.0);
        assert!(at48 > at60, "larger deficit must gain more scrim");
        // 差额比例 27/75 → alpha ≈ 0.36(0.8 × deficit),并留精确值护栏。
        assert!((at48 - 0.8 * 27.0 / 75.0).abs() < 1e-4);
    }

    #[test]
    fn gain_monotonic_in_deficit_and_capped() {
        let mut prev = -1.0;
        for measured in [70.0, 60.0, 48.0, 20.0, 1.0] {
            let a = scrim_alpha_for(measured, 75.0, 0.1);
            assert!(a > prev, "monotonic in deficit at {measured}");
            assert!(a <= SCRIM_ALPHA_CEILING);
            prev = a;
        }
    }

    #[test]
    fn stats_bridge_matches_direct_decision() {
        // 桥接必须与直接决策逐位一致(同一纯函数的不同入口)。
        let s = forma_kernel::LuminanceStats {
            mean: 0.5,
            contrast: 48.0,
        };
        assert!(
            (scrim_alpha_from_stats(s, 75.0, 0.2) - scrim_alpha_for(48.0, 75.0, 0.2)).abs() < 1e-6
        );
    }

    #[test]
    fn unmeasurable_backdrop_falls_to_ceiling() {
        assert!((scrim_alpha_for(0.0, 75.0, 0.0) - SCRIM_ALPHA_CEILING).abs() < f32::EPSILON);
        assert!((scrim_alpha_for(48.0, 0.0, 0.0) - SCRIM_ALPHA_CEILING).abs() < f32::EPSILON);
        // 负 base 按零处理:达标时返回 0 而不是负值。
        assert!((scrim_alpha_for(90.0, 75.0, -0.3).abs()) < f32::EPSILON);
    }
}
