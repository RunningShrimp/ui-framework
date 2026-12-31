//! Wide-gamut / HDR floating-point color representation and CSS Color 4 gamut mapping (`no_std`).
//!
//! Promoted from `forma-design` (L2) to `forma-kernel` (L0) so L1 `forma-render` and L3
//! `forma-runtime` share a single [`WideColor`] SSOT without violating `ADR-018`.

use alloc::string::String;

use crate::FormaError;
use crate::math::{atan2_f32, cbrt_f32, cos_f32, powf_f32, round_f32, sin_f32, sqrt_f32};

const JND: f32 = 0.02;
const EPSILON: f32 = 0.001;
const MAX_CHROMA: f32 = 2.0;
const MAX_GAMUT_ITERATIONS: usize = 32;

/// Extended sRGB transfer function (EOTF), sign-preserving for out-of-gamut values.
#[must_use]
pub fn srgb_to_linear(c: f32) -> f32 {
    let a = c.abs();
    let v = if a <= 0.040_45 {
        a / 12.92
    } else {
        powf_f32((a + 0.055) / 1.055, 2.4)
    };
    if c.is_sign_negative() { -v } else { v }
}

/// Extended sRGB inverse transfer function (OETF), sign-preserving for out-of-gamut values.
#[must_use]
pub fn linear_to_srgb(c: f32) -> f32 {
    let a = c.abs();
    let v = if a <= 0.003_130_8 {
        a * 12.92
    } else {
        1.055 * powf_f32(a, 1.0 / 2.4) - 0.055
    };
    if c.is_sign_negative() { -v } else { v }
}

/// Convert linear Display P3 RGB to linear sRGB.
#[must_use]
pub fn linear_p3_to_linear_srgb(r: f32, g: f32, b: f32) -> [f32; 3] {
    [
        1.224_940_1 * r - 0.224_940_1 * g,
        -0.042_056_9 * r + 1.042_056_9 * g,
        -0.019_637_6 * r - 0.078_636_1 * g + 1.098_273_7 * b,
    ]
}

/// Convert linear sRGB to linear Display P3.
#[must_use]
pub fn linear_srgb_to_linear_p3(r: f32, g: f32, b: f32) -> [f32; 3] {
    [
        0.822_462_1 * r + 0.177_538 * g,
        0.033_194_1 * r + 0.966_805_8 * g,
        0.017_082_7 * r + 0.072_397_4 * g + 0.910_519_9 * b,
    ]
}

/// Convert gamma-encoded Display P3 RGB to linear sRGB.
#[must_use]
pub fn display_p3_to_linear_srgb(r: f32, g: f32, b: f32) -> [f32; 3] {
    linear_p3_to_linear_srgb(srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b))
}

#[inline]
fn encode_u8(v: f32) -> u8 {
    round_f32(v.clamp(0.0, 1.0) * 255.0).clamp(0.0, 255.0) as u8
}

fn oklab_to_linear_srgb(l: f32, a: f32, b: f32) -> [f32; 3] {
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
    [
        4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3,
        -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3,
        -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3,
    ]
}

fn linear_srgb_to_oklab(r: f32, g: f32, b: f32) -> [f32; 3] {
    let l_ = cbrt_f32(0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_993 * b);
    let m_ = cbrt_f32(0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_95 * b);
    let s_ = cbrt_f32(0.088_302_46 * r + 0.281_718_84 * g + 0.629_978_7 * b);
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
    let clip = |v: f32| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    [clip(rgb[0]), clip(rgb[1]), clip(rgb[2])]
}

#[inline]
fn delta_e_ok(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (dl, da, db) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    sqrt_f32(dl * dl + da * da + db * db)
}

/// CSS Color 4 binary-search chroma reduction from OKLCH into linear sRGB gamut.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if inputs or initial RGB conversion are non-finite.
pub fn gamut_map_oklch_to_linear_srgb(l: f32, c: f32, h_rad: f32) -> Result<[f32; 3], FormaError> {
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
    let (cos_h, sin_h) = (cos_f32(h_rad), sin_f32(h_rad));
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
    let (mut min, mut max, mut min_in_gamut) = (0.0_f32, chroma_max, true);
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

/// Gamut-map linear sRGB into `[0.0, 1.0]` linear sRGB via CSS Color 4 OKLCH chroma reduction.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if any input or intermediate value is non-finite.
pub fn gamut_map_linear_srgb(rgb: [f32; 3]) -> Result<[f32; 3], FormaError> {
    if rgb.iter().any(|v| !v.is_finite()) {
        return Err(FormaError::InvalidOperation {
            reason: String::from("DTCG color produced non-finite linear RGB intermediate"),
        });
    }
    if in_srgb_gamut(rgb) {
        return Ok(rgb);
    }
    let ok = linear_srgb_to_oklab(rgb[0], rgb[1], rgb[2]);
    gamut_map_oklch_to_linear_srgb(
        ok[0],
        sqrt_f32(ok[1] * ok[1] + ok[2] * ok[2]),
        atan2_f32(ok[2], ok[1]),
    )
}

/// DTCG 2025.10 / wide-gamut color space tag (`SPEC-V4-06-R2`, `SPEC-V5-06-R2`).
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

/// Unclamped wide-gamut / HDR floating-point color (`SPEC-V4-06-R2`, `SPEC-V5-06-R2`).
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
    /// Construct an extended-linear Display P3 color from OKLab coordinates.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if any input or converted component is non-finite.
    pub fn from_oklab(l: f32, a: f32, b: f32, alpha: f32) -> Result<Self, FormaError> {
        if !l.is_finite() || !a.is_finite() || !b.is_finite() || !alpha.is_finite() {
            return Err(FormaError::InvalidOperation {
                reason: String::from("WideColor OKLab contains non-finite component or alpha"),
            });
        }
        let lin_srgb = oklab_to_linear_srgb(l, a, b);
        let lin_p3 = linear_srgb_to_linear_p3(lin_srgb[0], lin_srgb[1], lin_srgb[2]);
        if lin_p3.iter().any(|v| !v.is_finite()) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("WideColor OKLab produced non-finite output"),
            });
        }
        Ok(Self {
            space: ColorSpace::ExtendedLinear,
            r: lin_p3[0],
            g: lin_p3[1],
            b: lin_p3[2],
            alpha: alpha.clamp(0.0, 1.0),
        })
    }

    /// Construct an extended-linear Display P3 color from OKLCH (`h_deg` in degrees).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if any input or converted component is non-finite.
    pub fn from_oklch(l: f32, c: f32, h_deg: f32, alpha: f32) -> Result<Self, FormaError> {
        if !l.is_finite() || !c.is_finite() || !h_deg.is_finite() || !alpha.is_finite() {
            return Err(FormaError::InvalidOperation {
                reason: String::from("WideColor OKLCH contains non-finite component or alpha"),
            });
        }
        let h = h_deg.to_radians();
        Self::from_oklab(l, c * cos_f32(h), c * sin_f32(h), alpha)
    }

    /// Gamut-map OKLCH (`h_rad` in radians) directly to non-premultiplied sRGB RGBA8.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if any input or intermediate value is non-finite.
    pub fn gamut_map_oklch_to_srgb_rgba8(
        l: f32,
        c: f32,
        h_rad: f32,
        alpha: f32,
    ) -> Result<[u8; 4], FormaError> {
        let lin = gamut_map_oklch_to_linear_srgb(l, c, h_rad)?;
        let srgb = [
            linear_to_srgb(lin[0]),
            linear_to_srgb(lin[1]),
            linear_to_srgb(lin[2]),
        ];
        if srgb.iter().any(|v| !v.is_finite()) || !alpha.is_finite() {
            return Err(FormaError::InvalidOperation {
                reason: String::from("WideColor OKLCH produced non-finite sRGB output"),
            });
        }
        Ok([
            encode_u8(srgb[0]),
            encode_u8(srgb[1]),
            encode_u8(srgb[2]),
            encode_u8(alpha),
        ])
    }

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
