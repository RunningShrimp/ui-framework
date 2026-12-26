//! 组件工作台的预览宿主，见 docs/design/COMPONENT-EXPLORER.md。

mod cases;

use forma_design::{
    ContrastMode, DefaultPack, EnvironmentInput, Platform, contrast_ratio, pack_spec, resolve,
    resolve_tokens_from,
};
use forma_kernel::{ColorRole, ReactiveGraph};
use forma_layout::Size;
use forma_render::CpuBackend;
use forma_rust_dsl::{Align, Justify, prelude::*};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

const TARGETS: [(&str, Platform); 8] = [
    ("macos", Platform::MacOS),
    ("windows", Platform::Windows),
    ("linux", Platform::LinuxGnome),
    ("harmony-pc", Platform::HarmonyPc),
    ("ios", Platform::Ios),
    ("android", Platform::Android),
    ("harmony-mobile", Platform::HarmonyMobile),
    ("web", Platform::Web),
];

/// 单次预览快照，像素和语义取自同一帧（core-engine §4.1）。
#[cfg_attr(target_arch = "wasm32", wasm_bindgen(getter_with_clone))]
pub struct Preview {
    /// 非预乘 RGBA8。
    pub rgba: Vec<u8>,
    /// 平台设计包 ID（platform-dlp §3.3）。
    pub pack_id: String,
    /// 导航裁决（platform-dlp §4.1）。
    pub navigation: String,
    /// 有效强调色（platform-dlp §6.2）。
    pub accent: String,
    /// 交互节点的语义与状态（core-engine §4.1 P7）。
    pub semantics: String,
}

/// 在独立的图和引擎中渲染，防止用例之间共享可变状态（组件工作台首个切片）。
#[cfg_attr(target_arch = "wasm32", wasm_bindgen)]
pub fn render(
    target: &str,
    component: &str,
    alternate: bool,
    label: &str,
    width: u16,
    accent: Option<u32>,
    forced: bool,
) -> Result<Preview, String> {
    let platform = TARGETS
        .iter()
        .find(|(id, _)| *id == target)
        .ok_or("Unknown platform")?
        .1;
    if !(320..=1200).contains(&width) || label.trim().is_empty() || label.chars().count() > 32 {
        return Err("Expected 320–1200 dp and a label of 1–32 characters".into());
    }
    let env = resolve(&EnvironmentInput {
        platform,
        window_width_dp: u32::from(width),
        contrast: if forced {
            ContrastMode::ForcedColors
        } else {
            ContrastMode::Standard
        },
        ..EnvironmentInput::default()
    });
    let mut tokens = pack_spec(env.dlp_id)
        .ok_or("Missing platform pack")?
        .tokens();
    if let Some(rgb) = accent {
        let [_, r, g, b] = rgb.to_be_bytes();
        tokens.colors.accent = [r, g, b, 255];
        let black = [0, 0, 0, 255];
        let white = [255; 4];
        let ratio = |ink| contrast_ratio(ink, tokens.colors.accent);
        tokens.colors.on_accent = if ratio(black) > ratio(white) {
            black
        } else {
            white
        };
    }
    let palette = resolve_tokens_from(&tokens, env.material_tier);
    let [r, g, b, _] = palette.get(ColorRole::Accent);
    let width_dp = f32::from(width);
    let height = 224;
    let mut engine = FrameEngine::new(Size {
        width: width_dp,
        height: f32::from(height),
    });
    engine.set_backend(Box::new(CpuBackend::new(width, height)));
    engine.set_resolved_tokens(palette);
    let error = |err: FormaError| err.to_string();
    // DSL 以基准色匹配语义角色，实际像素由引擎中的当前调色板决定。
    let roles = DefaultPack.tokens().colors;
    let case = cases::story(component, label.trim(), alternate, roles).map_err(error)?;
    let root = Element::column(0.0)
        .width(width_dp)
        .height(f32::from(height))
        .align(Align::Center)
        .justify(Justify::Center)
        .fill(roles.background)
        .push(case);
    let mounted = mount(&mut engine, None, &root.into()).map_err(error)?;
    sync_semantics(&mut engine, &mounted.semantics).map_err(error)?;
    engine
        .tick(&ReactiveGraph::new(), mounted.root)
        .map_err(error)?;
    let semantics = engine
        .ax()
        .entries()
        .filter(|(_, node)| node.role.is_interactive() || node.role == Role::Dialog)
        .map(|(_, node)| {
            format!(
                "{:?} · {} · 0x{:02X}",
                node.role,
                node.name,
                node.states.bits()
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Preview {
        rgba: engine.capture_rgba().map_err(error)?.rgba,
        pack_id: env.dlp_id.to_owned(),
        navigation: format!("{:?}", env.navigation_mode),
        accent: format!("#{r:02X}{g:02X}{b:02X}"),
        semantics,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn platform_previews_render_the_registered_accent() {
        for (id, platform) in TARGETS {
            let frame = render(id, "Button", false, "Publish", 360, None, false).unwrap();
            let accent = pack_spec(platform.profile().dlp_id)
                .unwrap()
                .tokens()
                .colors
                .accent;
            assert!(frame.rgba.as_chunks::<4>().0.contains(&accent), "{id}");
        }
    }

    #[test]
    fn custom_accent_changes_pixels_without_changing_semantics() {
        let preview = |color| render("web", "Button", false, "Save", 360, color, false).unwrap();
        let a = preview(None);
        let b = preview(Some(0x932765));
        assert!(b.rgba.as_chunks::<4>().0.contains(&[147, 39, 101, 255]));
        assert_eq!(a.semantics, b.semantics);
    }

    #[test]
    fn empty_input_is_visible_when_surface_matches_the_canvas() {
        for forced in [false, true] {
            let frame = render("android", "Input", true, "Project", 360, None, forced).unwrap();
            let pixels = frame.rgba.as_chunks::<4>().0;
            assert!(pixels.iter().any(|p| p != &pixels[0]));
        }
    }

    #[test]
    fn forced_colors_override_the_brand_palette() {
        let preview = |color| render("ios", "Button", false, "Save", 360, color, true).unwrap();
        assert_eq!(preview(None).rgba, preview(Some(0xffee11)).rgba);
    }
}
