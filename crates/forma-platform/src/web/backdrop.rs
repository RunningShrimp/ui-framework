//! Web 平台合成器背景纯映射(E-M12s,`docs/design/PHASE-5-SHELL-E-M12S-WEB-BACKDROP.md`)。
//!
//! Web 无系统合成器视图,等价物是 CSS `backdrop-filter`;本模块只负责
//! `NativeBackdrop/region/radius → 内联 CSS` 的确定性换算,DOM 接线留下一里程碑。

use forma_kernel::{NativeBackdrop, Rect};

/// 材质 → `backdrop-filter` 值(E-M12s §1,语义对齐 E-M12j macOS 映射)。
#[must_use]
pub fn backdrop_filter(material: NativeBackdrop) -> &'static str {
    match material {
        NativeBackdrop::None => "none",
        NativeBackdrop::Acrylic => "blur(24px) saturate(150%)",
        NativeBackdrop::Mica => "blur(8px)",
    }
}

/// 背景区域 → overlay 内联样式(E-M12s §1):坐标按 CSS 像素直传,
/// 负半径钳 0,数值固定一位小数保证确定性。
#[must_use]
pub fn overlay_style(region: Rect, radius_px: f32, material: NativeBackdrop) -> String {
    let radius = radius_px.max(0.0);
    format!(
        "left:{:.1}px;top:{:.1}px;width:{:.1}px;height:{:.1}px;border-radius:{:.1}px;backdrop-filter:{}",
        region.x,
        region.y,
        region.width,
        region.height,
        radius,
        backdrop_filter(material),
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn backdrop_filter_covers_all_materials() {
        assert_eq!(backdrop_filter(NativeBackdrop::None), "none");
        assert_eq!(
            backdrop_filter(NativeBackdrop::Acrylic),
            "blur(24px) saturate(150%)"
        );
        assert_eq!(backdrop_filter(NativeBackdrop::Mica), "blur(8px)");
    }

    #[test]
    fn overlay_style_is_deterministic_and_clamps_radius() {
        let region = Rect {
            x: 10.0,
            y: 20.0,
            width: 300.0,
            height: 120.0,
        };
        let a = overlay_style(region, 12.0, NativeBackdrop::Mica);
        let b = overlay_style(region, 12.0, NativeBackdrop::Mica);
        assert_eq!(a, b);
        assert!(a.starts_with("left:10.0px;top:20.0px;width:300.0px;height:120.0px"));
        assert!(a.contains("border-radius:12.0px"));
        assert!(a.contains("backdrop-filter:blur(8px)"));
        // 负半径钳 0。
        assert!(overlay_style(region, -4.0, NativeBackdrop::None).contains("border-radius:0.0px"));
        // None 材质显式 none。
        assert!(overlay_style(region, 0.0, NativeBackdrop::None).ends_with("backdrop-filter:none"));
    }
}
