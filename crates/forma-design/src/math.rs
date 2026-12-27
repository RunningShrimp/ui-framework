//! Pure `core` deterministic floating-point helpers for `no_std` builds.

/// Largest magnitude where `f32` can still have a fractional part (`2^23`).
const F32_INT_LIMIT: f32 = 8_388_608.0;
/// Largest magnitude where `f64` can still have a fractional part (`2^52`).
const F64_INT_LIMIT: f64 = 4_503_599_627_370_496.0;

#[inline]
pub(crate) fn floor_f32(x: f32) -> f32 {
    if !x.is_finite() || x.abs() >= F32_INT_LIMIT {
        return x;
    }
    #[allow(clippy::cast_possible_truncation)]
    let t = x as i32 as f32;
    if x < t { t - 1.0 } else { t }
}

#[inline]
pub(crate) fn ceil_f32(x: f32) -> f32 {
    -floor_f32(-x)
}

#[inline]
pub(crate) fn round_f32(x: f32) -> f32 {
    if !x.is_finite() || x.abs() >= F32_INT_LIMIT {
        return x;
    }
    if x >= 0.0 {
        floor_f32(x + 0.5)
    } else {
        ceil_f32(x - 0.5)
    }
}

#[inline]
pub(crate) fn round_f64(x: f64) -> f64 {
    if !x.is_finite() || x.abs() >= F64_INT_LIMIT {
        return x;
    }
    let floor = |v: f64| -> f64 {
        #[allow(clippy::cast_possible_truncation)]
        let t = v as i64 as f64;
        if v < t { t - 1.0 } else { t }
    };
    if x >= 0.0 {
        floor(x + 0.5)
    } else {
        -floor(-x + 0.5)
    }
}

#[inline]
pub(crate) fn powi_f64(mut base: f64, exp: i32) -> f64 {
    if exp == 0 {
        return 1.0;
    }
    let neg = exp < 0;
    let mut n = exp.unsigned_abs();
    let mut acc = 1.0;
    while n > 0 {
        if n & 1 == 1 {
            acc *= base;
        }
        n >>= 1;
        if n > 0 {
            base *= base;
        }
    }
    if neg { 1.0 / acc } else { acc }
}

#[inline]
pub(crate) fn sqrt_f32(x: f32) -> f32 {
    if x <= 0.0 {
        return if x == 0.0 { 0.0 } else { f32::NAN };
    }
    if !x.is_finite() {
        return x;
    }
    let xf = f64::from(x);
    let mut g = f64::from_bits((xf.to_bits() >> 1) + 0x1ff8_0000_0000_0000);
    g = 0.5 * (g + xf / g);
    g = 0.5 * (g + xf / g);
    g = 0.5 * (g + xf / g);
    g = 0.5 * (g + xf / g);
    g as f32
}

#[inline]
pub(crate) fn exp_f32(x: f32) -> f32 {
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
    let inv_ln2 = core::f64::consts::LOG2_E;
    let ln2 = core::f64::consts::LN_2;
    let k = round_f64(xf * inv_ln2);
    let r = xf - k * ln2;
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

#[inline]
pub(crate) fn ln_f32(x: f32) -> f32 {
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
    // Shift into [sqrt(0.5), sqrt(2)] for fast convergence of atanh series.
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

#[inline]
pub(crate) fn powf_f32(base: f32, exp: f32) -> f32 {
    if exp == 0.0 {
        return 1.0;
    }
    if base <= 0.0 {
        return 0.0;
    }
    if base == 1.0 {
        return 1.0;
    }
    exp_f32(exp * ln_f32(base))
}

#[inline]
fn reduce_angle(x: f32) -> f64 {
    let xf = f64::from(x);
    let tau = core::f64::consts::TAU;
    let k = round_f64(xf / tau);
    xf - k * tau
}

#[inline]
pub(crate) fn sin_f32(x: f32) -> f32 {
    if !x.is_finite() {
        return f32::NAN;
    }
    let mut r = reduce_angle(x);
    let half_pi = core::f64::consts::FRAC_PI_2;
    if r > half_pi {
        r = core::f64::consts::PI - r;
    } else if r < -half_pi {
        r = -core::f64::consts::PI - r;
    }
    let r2 = r * r;
    (r * (1.0
        + r2 * (-1.0 / 6.0
            + r2 * (1.0 / 120.0
                + r2 * (-1.0 / 5040.0 + r2 * (1.0 / 362_880.0 + r2 * (-1.0 / 39_916_800.0)))))))
        as f32
}

#[inline]
pub(crate) fn cos_f32(x: f32) -> f32 {
    sin_f32(x + core::f32::consts::FRAC_PI_2)
}

#[inline]
pub(crate) fn pow_f32(base: f32, exp: f32) -> f32 {
    if base <= 0.0 {
        return 0.0;
    }
    exp_f32(exp * ln_f32(base))
}

#[inline]
pub(crate) fn srgb_linearize(v: f32) -> f32 {
    let c = v.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        pow_f32((c + 0.055) / 1.055, 2.4)
    }
}

#[inline]
pub(crate) fn srgb_compand(linear: f32) -> f32 {
    let c = linear.clamp(0.0, 1.0);
    if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * pow_f32(c, 1.0 / 2.4) - 0.055
    }
}
