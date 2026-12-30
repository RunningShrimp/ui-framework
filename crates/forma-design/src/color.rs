//! W3C DTCG 2025.10 色彩空间转换与 CSS Color 4 色域映射(纯 `no_std`)。
//!
//! 支持 `srgb`、`srgb-linear`、`display-p3`、`oklab`、`oklch` 五种色彩空间，
//! 并对超 sRGB 色域的颜色执行 CSS Color 4 二分彩度缩减(`epsilon = 0.001`,
//! `JND = 0.02`)后编码为非预乘 RGBA8。

use alloc::format;
use alloc::string::String;

use forma_kernel::FormaError;

use crate::math::{atan2_f32, cbrt_f32, cos_f32, powf_f32, round_f32, sin_f32, sqrt_f32};

/// CSS Color 4 OKLab Just Noticeable Difference threshold.
const JND: f32 = 0.02;
/// CSS Color 4 binary-search termination epsilon.
const EPSILON: f32 = 0.001;
/// Safe finite chroma ceiling preventing overflow in cubic OKLab-to-RGB expansion.
const MAX_CHROMA: f32 = 2.0;
/// Hard iteration cap ensuring binary search always terminates.
const MAX_GAMUT_ITERATIONS: usize = 32;

#[inline]
fn srgb_to_linear(c: f32) -> f32 {
    let a = c.abs();
    let v = if a <= 0.040_45 {
        a / 12.92
    } else {
        powf_f32((a + 0.055) / 1.055, 2.4)
    };
    if c.is_sign_negative() { -v } else { v }
}

#[inline]
fn linear_to_srgb(c: f32) -> f32 {
    let a = c.abs();
    let v = if a <= 0.003_130_8 {
        a * 12.92
    } else {
        1.055 * powf_f32(a, 1.0 / 2.4) - 0.055
    };
    if c.is_sign_negative() { -v } else { v }
}

#[inline]
fn linear_p3_to_linear_srgb(r: f32, g: f32, b: f32) -> [f32; 3] {
    [
        1.224_940_1 * r - 0.224_940_1 * g,
        -0.042_056_9 * r + 1.042_056_9 * g,
        -0.019_637_6 * r - 0.078_636_1 * g + 1.098_273_7 * b,
    ]
}

#[inline]
fn linear_srgb_to_linear_p3(r: f32, g: f32, b: f32) -> [f32; 3] {
    [
        0.822_462_1 * r + 0.177_538 * g,
        0.033_194_1 * r + 0.966_805_8 * g,
        0.017_082_7 * r + 0.072_397_4 * g + 0.910_519_9 * b,
    ]
}

#[inline]
fn display_p3_to_linear_srgb(r: f32, g: f32, b: f32) -> [f32; 3] {
    let lr = srgb_to_linear(r);
    let lg = srgb_to_linear(g);
    let lb = srgb_to_linear(b);
    linear_p3_to_linear_srgb(lr, lg, lb)
}

/// DTCG 2025.10 / wide-gamut color space tag (`SPEC-V4-06-R2`).
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum ColorSpace {
    /// Gamma-encoded sRGB.
    Srgb,
    /// Linear-light sRGB (unclamped).
    SrgbLinear,
    /// Gamma-encoded Display P3.
    DisplayP3,
    /// Unclamped extended linear Display P3 (SDR white = `1.0`, HDR `> 1.0`, out-of-sRGB `< 0.0`).
    ExtendedLinear,
}

/// Unclamped wide-gamut / HDR floating-point color (`SPEC-V4-06-R2`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WideColor {
    /// Color space interpretation of `(r, g, b)`.
    pub space: ColorSpace,
    /// First channel (unclamped finite float).
    pub r: f32,
    /// Second channel (unclamped finite float).
    pub g: f32,
    /// Third channel (unclamped finite float).
    pub b: f32,
    /// Straight alpha in `0.0..=1.0`.
    pub alpha: f32,
}

impl WideColor {
    /// Converts to unclamped extended linear Display P3 `[r, g, b, alpha]`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if any input or output component is non-finite.
    pub fn to_extended_linear_p3(self) -> Result<[f32; 4], FormaError> {
        if !self.r.is_finite()
            || !self.g.is_finite()
            || !self.b.is_finite()
            || !self.alpha.is_finite()
        {
            return Err(FormaError::InvalidOperation {
                reason: String::from("WideColor contains non-finite component or alpha"),
            });
        }
        let rgb = match self.space {
            ColorSpace::Srgb => linear_srgb_to_linear_p3(
                srgb_to_linear(self.r),
                srgb_to_linear(self.g),
                srgb_to_linear(self.b),
            ),
            ColorSpace::SrgbLinear => linear_srgb_to_linear_p3(self.r, self.g, self.b),
            ColorSpace::DisplayP3 => [
                srgb_to_linear(self.r),
                srgb_to_linear(self.g),
                srgb_to_linear(self.b),
            ],
            ColorSpace::ExtendedLinear => [self.r, self.g, self.b],
        };
        if rgb.iter().any(|v| !v.is_finite()) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("WideColor produced non-finite extended linear P3 output"),
            });
        }
        Ok([rgb[0], rgb[1], rgb[2], self.alpha.clamp(0.0, 1.0)])
    }

    /// Gamut-maps to non-premultiplied sRGB RGBA8 via CSS Color 4 OKLCH chroma reduction.
    ///
    /// Note: unlike legacy [`parse_dtcg_color_space`] for `"srgb-linear"` (which hard-clamps
    /// channels to `[0.0, 1.0]`), this routes `SrgbLinear` through OKLCH gamut mapping
    /// consistently with `DisplayP3` and `ExtendedLinear`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if any input or intermediate value is non-finite.
    pub fn to_srgb_rgba8(self) -> Result<[u8; 4], FormaError> {
        if !self.r.is_finite()
            || !self.g.is_finite()
            || !self.b.is_finite()
            || !self.alpha.is_finite()
        {
            return Err(FormaError::InvalidOperation {
                reason: String::from("WideColor contains non-finite component or alpha"),
            });
        }
        let lin_srgb = match self.space {
            ColorSpace::Srgb => [
                srgb_to_linear(self.r),
                srgb_to_linear(self.g),
                srgb_to_linear(self.b),
            ],
            ColorSpace::SrgbLinear => [self.r, self.g, self.b],
            ColorSpace::DisplayP3 => display_p3_to_linear_srgb(self.r, self.g, self.b),
            ColorSpace::ExtendedLinear => linear_p3_to_linear_srgb(self.r, self.g, self.b),
        };
        let mapped = gamut_map_linear_srgb(lin_srgb)?;
        let srgb = [
            linear_to_srgb(mapped[0]),
            linear_to_srgb(mapped[1]),
            linear_to_srgb(mapped[2]),
        ];
        if srgb.iter().any(|v| !v.is_finite()) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("WideColor produced non-finite sRGB output"),
            });
        }
        Ok([
            encode_u8(srgb[0]),
            encode_u8(srgb[1]),
            encode_u8(srgb[2]),
            encode_u8(self.alpha),
        ])
    }
}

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
    let (space, [r, g, b]) = match color_space {
        "srgb" => (ColorSpace::Srgb, [c0, c1, c2]),
        "srgb-linear" => (ColorSpace::SrgbLinear, [c0, c1, c2]),
        "display-p3" => (ColorSpace::DisplayP3, [c0, c1, c2]),
        "extended-linear" | "display-p3-linear" => (ColorSpace::ExtendedLinear, [c0, c1, c2]),
        "oklab" => {
            let lin_srgb = oklab_to_linear_srgb(c0, c1, c2);
            let lin_p3 = linear_srgb_to_linear_p3(lin_srgb[0], lin_srgb[1], lin_srgb[2]);
            (ColorSpace::ExtendedLinear, lin_p3)
        }
        "oklch" => {
            let h = c2.to_radians();
            let lin_srgb = oklab_to_linear_srgb(c0, c1 * cos_f32(h), c1 * sin_f32(h));
            let lin_p3 = linear_srgb_to_linear_p3(lin_srgb[0], lin_srgb[1], lin_srgb[2]);
            (ColorSpace::ExtendedLinear, lin_p3)
        }
        other => {
            return Err(FormaError::InvalidOperation {
                reason: format!("DTCG unsupported colorSpace `{other}`"),
            });
        }
    };
    if !r.is_finite() || !g.is_finite() || !b.is_finite() {
        return Err(FormaError::InvalidOperation {
            reason: format!("DTCG wide color `{color_space}` produced non-finite output"),
        });
    }
    Ok(WideColor {
        space,
        r,
        g,
        b,
        alpha: clamped_alpha,
    })
}

#[inline]
fn oklab_to_linear_srgb(l: f32, a: f32, b: f32) -> [f32; 3] {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;
    [
        4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3,
        -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3,
        -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
    ]
}

#[inline]
fn linear_srgb_to_oklab(r: f32, g: f32, b: f32) -> [f32; 3] {
    let l = 0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_993 * b;
    let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_95 * b;
    let s = 0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b;
    let l_ = cbrt_f32(l);
    let m_ = cbrt_f32(m);
    let s_ = cbrt_f32(s);
    [
        0.210_454_26 * l_ + 0.793_617_8 * m_ - 0.004_072_047 * s_,
        1.977_998_5 * l_ - 2.428_592_2 * m_ + 0.450_593_7 * s_,
        0.025_904_037 * l_ + 0.782_771_77 * m_ - 0.808_675_77 * s_,
    ]
}

#[inline]
fn in_srgb_gamut(rgb: [f32; 3]) -> bool {
    (0.0..=1.0).contains(&rgb[0]) && (0.0..=1.0).contains(&rgb[1]) && (0.0..=1.0).contains(&rgb[2])
}

#[inline]
fn clip_rgb(rgb: [f32; 3]) -> [f32; 3] {
    let clip = |v: f32| {
        if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }
    };
    [clip(rgb[0]), clip(rgb[1]), clip(rgb[2])]
}

#[inline]
fn delta_e_ok(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dl = a[0] - b[0];
    let da = a[1] - b[1];
    let db = a[2] - b[2];
    sqrt_f32(dl * dl + da * da + db * db)
}

/// CSS Color 4 binary-search chroma reduction from OKLCH into linear sRGB gamut.
fn gamut_map_oklch_to_linear_srgb(l: f32, c: f32, h_rad: f32) -> Result<[f32; 3], FormaError> {
    if !l.is_finite() || !c.is_finite() || !h_rad.is_finite() {
        return Err(FormaError::InvalidOperation {
            reason: String::from("DTCG color produced non-finite OKLCH intermediate"),
        });
    }
    if l >= 1.0 {
        return Ok([1.0, 1.0, 1.0]);
    }
    if l <= 0.0 {
        return Ok([0.0, 0.0, 0.0]);
    }
    let cos_h = cos_f32(h_rad);
    let sin_h = sin_f32(h_rad);
    let chroma_max = c.clamp(0.0, MAX_CHROMA);
    let initial = oklab_to_linear_srgb(l, chroma_max * cos_h, chroma_max * sin_h);
    if initial.iter().any(|v| !v.is_finite()) {
        return Err(FormaError::InvalidOperation {
            reason: String::from("DTCG color produced non-finite linear RGB intermediate"),
        });
    }
    if in_srgb_gamut(initial) {
        return Ok(initial);
    }

    let mut min = 0.0_f32;
    let mut max = chroma_max;
    let mut min_in_gamut = true;
    let mut clipped = clip_rgb(initial);

    for _ in 0..MAX_GAMUT_ITERATIONS {
        if max - min <= EPSILON {
            break;
        }
        let chroma = (min + max) * 0.5;
        let cur_ok = [l, chroma * cos_h, chroma * sin_h];
        let current = oklab_to_linear_srgb(cur_ok[0], cur_ok[1], cur_ok[2]);
        if current.iter().any(|v| !v.is_finite()) {
            max = chroma;
            continue;
        }
        if min_in_gamut && in_srgb_gamut(current) {
            min = chroma;
            continue;
        }
        clipped = clip_rgb(current);
        let e = delta_e_ok(
            cur_ok,
            linear_srgb_to_oklab(clipped[0], clipped[1], clipped[2]),
        );
        if e < JND {
            if JND - e < EPSILON {
                return Ok(clipped);
            }
            min_in_gamut = false;
            min = chroma;
        } else {
            max = chroma;
        }
    }
    Ok(clipped)
}

fn gamut_map_linear_srgb(rgb: [f32; 3]) -> Result<[f32; 3], FormaError> {
    if rgb.iter().any(|v| !v.is_finite()) {
        return Err(FormaError::InvalidOperation {
            reason: String::from("DTCG color produced non-finite linear RGB intermediate"),
        });
    }
    if in_srgb_gamut(rgb) {
        return Ok(rgb);
    }
    let ok = linear_srgb_to_oklab(rgb[0], rgb[1], rgb[2]);
    let c = sqrt_f32(ok[1] * ok[1] + ok[2] * ok[2]);
    let h = atan2_f32(ok[2], ok[1]);
    gamut_map_oklch_to_linear_srgb(ok[0], c, h)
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
            let lin = gamut_map_oklch_to_linear_srgb(c0, c, h)?;
            [
                linear_to_srgb(lin[0]),
                linear_to_srgb(lin[1]),
                linear_to_srgb(lin[2]),
            ]
        }
        "oklch" => {
            let lin = gamut_map_oklch_to_linear_srgb(c0, c1, c2.to_radians())?;
            [
                linear_to_srgb(lin[0]),
                linear_to_srgb(lin[1]),
                linear_to_srgb(lin[2]),
            ]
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
