//! Pure `core` floating-point math and WCAG/APCA contrast helpers for `no_std`.
//!
//! `f32::sqrt` and `f32::powf` live in `std`, not `core`. Keeping a single
//! deterministic implementation here lets `forma-kernel` (`no_std`) and upper
//! layers (`forma-design`, `forma-ax`) share identical contrast math without drift.

/// Largest magnitude where `f64` can still hold a fractional part (`2^52`).
const F64_INT_LIMIT: f64 = 4_503_599_627_370_496.0;

/// Round `x` to the nearest integer in pure `core` (matching `f64::round`).
#[inline]
fn round_f64(x: f64) -> f64 {
    if !x.is_finite() || x.abs() >= F64_INT_LIMIT {
        return x;
    }
    #[allow(clippy::cast_possible_truncation)]
    let floor = |v: f64| -> f64 {
        let t = v as i64 as f64;
        if v < t { t - 1.0 } else { t }
    };
    if x >= 0.0 {
        floor(x + 0.5)
    } else {
        -floor(-x + 0.5)
    }
}

/// Natural exponential `e^x` in pure `core` (`f64` intermediate for `f32` precision).
#[inline]
fn exp_f32(x: f32) -> f32 {
    let xf = f64::from(x);
    if xf.is_nan() {
        return f32::NAN;
    }
    if xf > 88.722_839 {
        return f32::INFINITY;
    }
    if xf < -103.972_08 {
        return 0.0;
    }
    let k = round_f64(xf * core::f64::consts::LOG2_E);
    let r = xf - k * core::f64::consts::LN_2;
    // Degree-7 Taylor polynomial covers |r| <= ln(2)/2 to < 1e-10.
    let p = 1.0
        + r * (1.0
            + r * (0.5
                + r * (1.0 / 6.0
                    + r * (1.0 / 24.0
                        + r * (1.0 / 120.0 + r * (1.0 / 720.0 + r * (1.0 / 5040.0)))))));
    #[allow(clippy::cast_possible_truncation)]
    let ki = k as i64;
    let scale = if (-1022..=1023).contains(&ki) {
        f64::from_bits(((ki + 1023) as u64) << 52)
    } else if ki < -1022 {
        return 0.0;
    } else {
        return f32::INFINITY;
    };
    (p * scale) as f32
}

/// Natural logarithm `ln(x)` in pure `core` (`f64` intermediate for `f32` precision).
#[inline]
fn ln_f32(x: f32) -> f32 {
    if x < 0.0 || x.is_nan() {
        return f32::NAN;
    }
    if x == 0.0 {
        return f32::NEG_INFINITY;
    }
    if x.is_infinite() {
        return f32::INFINITY;
    }
    let bits = f64::from(x).to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i64 - 1023;
    let mant = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    // Shift into [sqrt(0.5), sqrt(2)] for fast convergence of the atanh series.
    let (m, e) = if mant > core::f64::consts::SQRT_2 {
        (mant * 0.5, exp + 1)
    } else {
        (mant, exp)
    };
    let t = (m - 1.0) / (m + 1.0);
    let t2 = t * t;
    let series = t
        * (1.0
            + t2 * (1.0 / 3.0
                + t2 * (1.0 / 5.0
                    + t2 * (1.0 / 7.0
                        + t2 * (1.0 / 9.0 + t2 * (1.0 / 11.0 + t2 * (1.0 / 13.0)))))));
    (2.0 * series + (e as f64) * core::f64::consts::LN_2) as f32
}

/// Raise non-negative `base` to `exp` in pure `core`.
#[inline]
fn powf_f32(base: f32, exp: f32) -> f32 {
    if base.is_nan() || exp.is_nan() {
        return f32::NAN;
    }
    if exp == 0.0 {
        return 1.0;
    }
    if base < 0.0 {
        return f32::NAN;
    }
    if base == 0.0 {
        return if exp > 0.0 { 0.0 } else { f32::INFINITY };
    }
    if base == 1.0 {
        return 1.0;
    }
    if base.is_infinite() {
        return if exp > 0.0 { f32::INFINITY } else { 0.0 };
    }
    exp_f32(exp * ln_f32(base))
}

/// Square root in pure `core` (returns `NaN` for negative or `NaN` inputs).
#[must_use]
#[inline]
pub fn sqrt_f32(x: f32) -> f32 {
    if x.is_nan() || x < 0.0 {
        return f32::NAN;
    }
    if x == 0.0 || x.is_infinite() {
        return x;
    }
    // Promote to f64 so every positive f32 subnormal is normal during Newton iteration.
    let xf = f64::from(x);
    let mut g = f64::from_bits((xf.to_bits() >> 1) + 0x1ff8_0000_0000_0000);
    for _ in 0..4 {
        g = 0.5 * (g + xf / g);
    }
    g as f32
}

/// Raise `x` to the sRGB gamma exponent `2.4` in pure `core`.
#[must_use]
#[inline]
pub fn pow_2_4(x: f32) -> f32 {
    powf_f32(x, 2.4)
}

/// Convert an 8-bit sRGB channel to linear light using the WCAG 2.1 threshold `0.04045`.
#[must_use]
#[inline]
pub fn srgb_channel_linear(c: u8) -> f32 {
    let s = f32::from(c) / 255.0;
    if s <= 0.040_45 {
        s / 12.92
    } else {
        pow_2_4((s + 0.055) / 1.055)
    }
}

/// WCAG 2.1 relative luminance for non-premultiplied RGBA8 (alpha ignored).
#[must_use]
#[inline]
pub fn relative_luminance(rgba: [u8; 4]) -> f32 {
    0.212_6 * srgb_channel_linear(rgba[0])
        + 0.715_2 * srgb_channel_linear(rgba[1])
        + 0.072_2 * srgb_channel_linear(rgba[2])
}

/// WCAG 2.x relative luminance contrast ratio (`1.0..=21.0`), ignoring alpha.
///
/// Spec reference: ai-native §5.2 EI-02 / EI-04 contrast thresholds.
#[must_use]
pub fn contrast_ratio(a: [u8; 4], b: [u8; 4]) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// APCA-W3 0.0.98G-4g luminance contrast (`Lc`, ~`-108..+106`).
///
/// Positive values indicate dark text on a light background; negative values
/// indicate light text on a dark background. Spec reference: `SPEC-03-R3.4` / `EI-02`.
#[must_use]
pub fn apca_lc(text: [u8; 4], bg: [u8; 4]) -> f32 {
    const NORM_BG: f32 = 0.56;
    const NORM_TXT: f32 = 0.57;
    const REV_TXT: f32 = 0.62;
    const REV_BG: f32 = 0.65;
    const SCALE_BOW: f32 = 1.14;
    const SCALE_WOB: f32 = 1.14;
    const LO_CLIP: f32 = 0.1;
    const LO_OFFSET: f32 = 0.027;
    const BLK_THRS: f32 = 0.022;
    const BLK_CLAMP: f32 = 1.414;

    let srgb_to_y = |rgba: [u8; 4]| -> f32 {
        let ch = |v: u8| pow_2_4(f32::from(v) / 255.0);
        0.212_672_9 * ch(rgba[0]) + 0.715_152_2 * ch(rgba[1]) + 0.072_175_0 * ch(rgba[2])
    };
    let soft_clamp = |y: f32| -> f32 {
        if y < BLK_THRS {
            y + powf_f32(BLK_THRS - y, BLK_CLAMP)
        } else {
            y
        }
    };

    let y_txt = soft_clamp(srgb_to_y(text));
    let y_bg = soft_clamp(srgb_to_y(bg));
    if (y_bg - y_txt).abs() < 0.0005 {
        return 0.0;
    }
    let sapc = if y_bg > y_txt {
        (powf_f32(y_bg, NORM_BG) - powf_f32(y_txt, NORM_TXT)) * SCALE_BOW
    } else {
        (powf_f32(y_bg, REV_BG) - powf_f32(y_txt, REV_TXT)) * SCALE_WOB
    };
    if sapc.abs() < LO_CLIP {
        0.0
    } else if sapc > 0.0 {
        (sapc - LO_OFFSET) * 100.0
    } else {
        (sapc + LO_OFFSET) * 100.0
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn sqrt_f32_handles_edge_values_safely() {
        assert_eq!(sqrt_f32(0.0), 0.0);
        assert_eq!(sqrt_f32(-0.0), -0.0);
        assert_eq!(sqrt_f32(f32::INFINITY), f32::INFINITY);
        assert!(sqrt_f32(-1.0).is_nan());
        assert!(sqrt_f32(f32::NAN).is_nan());
        assert!((sqrt_f32(9.0) - 3.0).abs() < 1e-6);
    }

    #[test]
    fn pow_2_4_handles_edge_values_safely() {
        assert_eq!(pow_2_4(0.0), 0.0);
        assert_eq!(pow_2_4(1.0), 1.0);
        assert_eq!(pow_2_4(f32::INFINITY), f32::INFINITY);
        assert!(pow_2_4(-0.5).is_nan());
        assert!(pow_2_4(f32::NAN).is_nan());
    }

    #[cfg(feature = "std")]
    #[test]
    fn sqrt_and_pow_2_4_match_std_within_tolerance() {
        for base in [
            0.040_46_f32,
            0.04,
            0.1,
            0.25,
            0.5,
            0.75,
            0.9,
            1.0,
            1.054_0,
            255.0,
            1e-4,
            65_536.0,
        ] {
            let expected = base.sqrt();
            assert!(
                (sqrt_f32(base) - expected).abs() <= expected * 1e-6,
                "sqrt_f32({base}) = {} vs {expected}",
                sqrt_f32(base)
            );
        }
        for base in [0.04_f32, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0] {
            let expected = base.powf(2.4);
            assert!(
                (pow_2_4(base) - expected).abs() <= expected * 1e-5,
                "pow_2_4({base}) = {} vs {expected}",
                pow_2_4(base)
            );
        }
    }

    #[test]
    fn contrast_ratio_matches_wcag_reference_pairs() {
        let black = [0, 0, 0, 255];
        let white = [255, 255, 255, 255];
        let gray = [119, 119, 119, 255];
        assert!((contrast_ratio(black, white) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(white, white) - 1.0).abs() < f32::EPSILON);
        assert!((contrast_ratio(gray, white) - contrast_ratio(white, gray)).abs() < f32::EPSILON);
    }

    #[test]
    fn apca_lc_matches_reference_polarities_and_zero() {
        let black = [0, 0, 0, 255];
        let white = [255, 255, 255, 255];
        let gray = [128, 128, 128, 255];
        let bow = apca_lc(black, white);
        let wob = apca_lc(white, black);
        assert!((bow - 106.04).abs() < 0.5, "black-on-white Lc={bow}");
        assert!((wob - -107.88).abs() < 0.5, "white-on-black Lc={wob}");
        assert_eq!(apca_lc(gray, gray), 0.0);
    }
}
