//! W3C DTCG 2025.10 色彩空间转换与 CSS Color 4 色域映射(纯 `no_std`)。
//!
//! 支持 `srgb`、`srgb-linear`、`display-p3`、`oklab`、`oklch` 五种色彩空间，
//! 并对超 sRGB 色域的颜色执行 CSS Color 4 二分彩度缩减(`epsilon = 0.001`,
//! `JND = 0.02`)后编码为非预乘 RGBA8。

use alloc::format;

use forma_kernel::FormaError;
use forma_kernel::color::{display_p3_to_linear_srgb, gamut_map_linear_srgb, linear_to_srgb};
use forma_kernel::math::{atan2_f32, round_f32, sqrt_f32};
pub use forma_kernel::{ColorSpace, WideColor};

/// Parses a DTCG 2025.10 structured color without clamping Display P3 / HDR floats to sRGB8 (`SPEC-V4-06-R2`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `components.len() != 3`, any component/alpha or
/// converted intermediate is non-finite, or `color_space` is unsupported.
pub fn parse_dtcg_wide_color(
    color_space: &str,
    components: &[f32],
    alpha: f32,
) -> Result<WideColor, FormaError> {
    if components.len() != 3 {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "DTCG wide color `{color_space}` expects 3 components, got {}",
                components.len()
            ),
        });
    }
    if !alpha.is_finite() || components.iter().any(|c| !c.is_finite()) {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "DTCG wide color `{color_space}` contains non-finite component or alpha"
            ),
        });
    }
    let [c0, c1, c2] = [components[0], components[1], components[2]];
    let clamped_alpha = alpha.clamp(0.0, 1.0);
    let out = match color_space {
        "srgb" => WideColor {
            space: ColorSpace::Srgb,
            r: c0,
            g: c1,
            b: c2,
            alpha: clamped_alpha,
        },
        "srgb-linear" => WideColor {
            space: ColorSpace::SrgbLinear,
            r: c0,
            g: c1,
            b: c2,
            alpha: clamped_alpha,
        },
        "display-p3" => WideColor {
            space: ColorSpace::DisplayP3,
            r: c0,
            g: c1,
            b: c2,
            alpha: clamped_alpha,
        },
        "extended-linear" | "display-p3-linear" => WideColor {
            space: ColorSpace::ExtendedLinear,
            r: c0,
            g: c1,
            b: c2,
            alpha: clamped_alpha,
        },
        "oklab" => WideColor::from_oklab(c0, c1, c2, clamped_alpha)?,
        "oklch" => WideColor::from_oklch(c0, c1, c2, clamped_alpha)?,
        other => {
            return Err(FormaError::InvalidOperation {
                reason: format!("DTCG unsupported colorSpace `{other}`"),
            });
        }
    };
    if !out.r.is_finite() || !out.g.is_finite() || !out.b.is_finite() {
        return Err(FormaError::InvalidOperation {
            reason: format!("DTCG wide color `{color_space}` produced non-finite output"),
        });
    }
    Ok(out)
}

#[inline]
fn encode_u8(v: f32) -> u8 {
    round_f32(v.clamp(0.0, 1.0) * 255.0).clamp(0.0, 255.0) as u8
}

/// 将 DTCG 2025.10 结构化颜色对象分量转换为非预乘 sRGB RGBA8。
///
/// # Errors
///
/// 未知 `color_space`、分量数不为 3 或出现非有限浮点值时返回
/// [`FormaError::InvalidOperation`]。
pub fn parse_dtcg_color_space(
    color_space: &str,
    components: &[f32],
    alpha: f32,
) -> Result<[u8; 4], FormaError> {
    if components.len() != 3 {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "DTCG color `{color_space}` expects 3 components, got {}",
                components.len()
            ),
        });
    }
    if !alpha.is_finite() || components.iter().any(|c| !c.is_finite()) {
        return Err(FormaError::InvalidOperation {
            reason: format!("DTCG color `{color_space}` contains non-finite component or alpha"),
        });
    }

    let [c0, c1, c2] = [components[0], components[1], components[2]];
    let srgb = match color_space {
        "srgb" => [c0.clamp(0.0, 1.0), c1.clamp(0.0, 1.0), c2.clamp(0.0, 1.0)],
        "srgb-linear" => [
            linear_to_srgb(c0.clamp(0.0, 1.0)),
            linear_to_srgb(c1.clamp(0.0, 1.0)),
            linear_to_srgb(c2.clamp(0.0, 1.0)),
        ],
        "display-p3" => {
            let lin = gamut_map_linear_srgb(display_p3_to_linear_srgb(c0, c1, c2))?;
            [
                linear_to_srgb(lin[0]),
                linear_to_srgb(lin[1]),
                linear_to_srgb(lin[2]),
            ]
        }
        "oklab" => {
            let c = sqrt_f32(c1 * c1 + c2 * c2);
            let h = atan2_f32(c2, c1);
            return WideColor::gamut_map_oklch_to_srgb_rgba8(c0, c, h, alpha);
        }
        "oklch" => {
            return WideColor::gamut_map_oklch_to_srgb_rgba8(c0, c1, c2.to_radians(), alpha);
        }
        other => {
            return Err(FormaError::InvalidOperation {
                reason: format!("DTCG unsupported colorSpace `{other}`"),
            });
        }
    };

    if srgb.iter().any(|v| !v.is_finite()) {
        return Err(FormaError::InvalidOperation {
            reason: format!("DTCG color `{color_space}` produced non-finite sRGB output"),
        });
    }

    Ok([
        encode_u8(srgb[0]),
        encode_u8(srgb[1]),
        encode_u8(srgb[2]),
        encode_u8(alpha),
    ])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn oklch_out_of_gamut_and_display_p3_map_to_finite_srgb() {
        let blue = parse_dtcg_color_space("oklch", &[0.62, 0.40, 255.0], 1.0)
            .expect("oklch color should map cleanly");
        assert!(
            blue[2] > blue[0] && blue[2] > blue[1],
            "expected blue dominance for hue 255, got {blue:?}"
        );
        assert_eq!(blue[3], 255);

        let p3_red = parse_dtcg_color_space("display-p3", &[1.0, 0.0, 0.0], 1.0)
            .expect("display-p3 red should map cleanly");
        assert!(
            p3_red[0] >= 240 && p3_red[0] > p3_red[1] && p3_red[0] > p3_red[2],
            "expected in-gamut red dominance, got {p3_red:?}"
        );
        assert_eq!(p3_red[3], 255);

        let err = parse_dtcg_color_space("unknown-space", &[0.5, 0.5, 0.5], 1.0);
        assert!(matches!(err, Err(FormaError::InvalidOperation { .. })));
    }

    #[test]
    fn srgb_linear_and_oklab_roundtrip_primaries() {
        assert_eq!(
            parse_dtcg_color_space("srgb", &[0.0, 0.5, 1.0], 0.5).unwrap(),
            [0, 128, 255, 128]
        );
        let lin_mid = parse_dtcg_color_space("srgb-linear", &[0.214, 0.214, 0.214], 1.0).unwrap();
        assert!((i16::from(lin_mid[0]) - 127).abs() <= 2);

        let ok_white = parse_dtcg_color_space("oklab", &[1.0, 0.0, 0.0], 1.0).unwrap();
        assert_eq!(ok_white, [255, 255, 255, 255]);
        let ok_black = parse_dtcg_color_space("oklab", &[0.0, 0.0, 0.0], 1.0).unwrap();
        assert_eq!(ok_black, [0, 0, 0, 255]);

        assert!(matches!(
            parse_dtcg_color_space("srgb", &[0.0, 0.0], 1.0),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_dtcg_color_space("srgb", &[f32::NAN, 0.0, 0.0], 1.0),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn extreme_finite_inputs_terminate_without_hanging_or_silent_black() {
        let oklab_extreme = parse_dtcg_color_space("oklab", &[0.5, 1e20, 1e20], 1.0);
        assert!(matches!(
            oklab_extreme,
            Err(FormaError::InvalidOperation { .. })
        ));

        let p3_extreme = parse_dtcg_color_space("display-p3", &[1e20, 0.0, 0.0], 1.0);
        match p3_extreme {
            Err(FormaError::InvalidOperation { .. }) => {}
            Ok(rgba) => {
                assert_ne!(
                    rgba,
                    [0, 0, 0, 255],
                    "display-p3 extreme red must not silently become black"
                );
            }
            Err(other) => panic!("unexpected error variant: {other:?}"),
        }

        let oklch_extreme = parse_dtcg_color_space("oklch", &[0.5, f32::MAX, 255.0], 1.0);
        match oklch_extreme {
            Err(FormaError::InvalidOperation { .. }) => {}
            Ok(rgba) => assert_eq!(rgba[3], 255),
            Err(other) => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[test]
    fn design_preserves_display_p3_floats() {
        let p3 = parse_dtcg_wide_color("display-p3", &[1.0, 0.25, 0.0], 0.8)
            .expect("display-p3 wide color");
        assert_eq!(
            p3,
            WideColor {
                space: ColorSpace::DisplayP3,
                r: 1.0,
                g: 0.25,
                b: 0.0,
                alpha: 0.8,
            }
        );

        let hdr = parse_dtcg_wide_color("extended-linear", &[1.8, 0.5, 0.2], 1.5)
            .expect("extended-linear wide color");
        assert_eq!(hdr.space, ColorSpace::ExtendedLinear);
        assert_eq!(hdr.r, 1.8);
        assert_eq!(hdr.g, 0.5);
        assert_eq!(hdr.b, 0.2);
        assert_eq!(hdr.alpha, 1.0);

        let hdr_p3_alias = parse_dtcg_wide_color("display-p3-linear", &[1.4, -0.1, 0.2], 0.5)
            .expect("display-p3-linear alias");
        assert_eq!(hdr_p3_alias.space, ColorSpace::ExtendedLinear);
        assert_eq!(hdr_p3_alias.r, 1.4);
        assert_eq!(hdr_p3_alias.g, -0.1);

        let srgb_raw = parse_dtcg_wide_color("srgb", &[0.2, 0.4, 0.6], 0.9).expect("srgb raw");
        assert_eq!(srgb_raw.space, ColorSpace::Srgb);
        assert_eq!(srgb_raw.r, 0.2);

        let srgb_lin =
            parse_dtcg_wide_color("srgb-linear", &[1.5, -0.2, 0.5], 1.0).expect("srgb-linear raw");
        assert_eq!(srgb_lin.space, ColorSpace::SrgbLinear);
        assert_eq!(srgb_lin.r, 1.5);
        assert_eq!(srgb_lin.g, -0.2);

        // Extreme finite oklab must fail instead of leaking Inf/NaN.
        assert!(matches!(
            parse_dtcg_wide_color("oklab", &[0.5, 1e20, 1e20], 1.0),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_dtcg_wide_color("oklch", &[0.5, f32::MAX, 255.0], 1.0),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_dtcg_wide_color("display-p3", &[1.0, 0.0], 1.0),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_dtcg_wide_color("display-p3", &[f32::NAN, 0.0, 0.0], 1.0),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            parse_dtcg_wide_color("unknown", &[0.1, 0.2, 0.3], 1.0),
            Err(FormaError::InvalidOperation { .. })
        ));

        let lin_p3 = hdr.to_extended_linear_p3().expect("hdr p3");
        assert_eq!(lin_p3, [1.8, 0.5, 0.2, 1.0]);

        // Linear sRGB pure red maps via inverse CSS Color 4 matrix to linear P3 (~0.822, ~0.033, ~0.017).
        let red_srgb = WideColor {
            space: ColorSpace::SrgbLinear,
            r: 1.0,
            g: 0.0,
            b: 0.0,
            alpha: 1.0,
        };
        let red_p3 = red_srgb.to_extended_linear_p3().expect("red linear p3");
        assert!((red_p3[0] - 0.822_462_1).abs() < 1e-5);
        assert!((red_p3[1] - 0.033_194_1).abs() < 1e-5);
        assert!((red_p3[2] - 0.017_082_7).abs() < 1e-5);
        assert_eq!(red_p3[3], 1.0);

        // Legacy `parse_dtcg_color_space("srgb-linear", ...)` hard-clamps to [0, 1],
        // whereas `WideColor::to_srgb_rgba8` routes through CSS Color 4 OKLCH gamut mapping.
        let legacy = parse_dtcg_color_space("srgb-linear", &[1.5, 0.0, 0.0], 1.0).unwrap();
        assert_eq!(legacy, [255, 0, 0, 255]);
        let gamut_mapped = srgb_lin.to_srgb_rgba8().unwrap();
        assert_eq!(gamut_mapped[3], 255);
        assert!(gamut_mapped[0] > gamut_mapped[1] && gamut_mapped[0] > gamut_mapped[2]);
    }
}
