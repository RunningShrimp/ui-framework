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
pub(crate) fn cbrt_f32(x: f32) -> f32 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    let neg = x < 0.0;
    let mut ax = f64::from(x.abs());
    let mut scale_back = 1.0_f64;
    if ax < f64::MIN_POSITIVE {
        // Normalize subnormals by 2^54 (exact cube: 2^18).
        ax *= 18_014_398_509_481_984.0;
        scale_back = 1.0 / 262_144.0;
    }
    let mut g = f64::from_bits(ax.to_bits() / 3 + 0x2aa0_0000_0000_0000);
    // 5 Newton steps achieve full f64 precision from the exponent-based guess.
    g = (2.0 * g + ax / (g * g)) / 3.0;
    g = (2.0 * g + ax / (g * g)) / 3.0;
    g = (2.0 * g + ax / (g * g)) / 3.0;
    g = (2.0 * g + ax / (g * g)) / 3.0;
    g = (2.0 * g + ax / (g * g)) / 3.0;
    let res = (g * scale_back) as f32;
    if neg { -res } else { res }
}

#[inline]
pub(crate) fn atan2_f32(y: f32, x: f32) -> f32 {
    if y.is_nan() || x.is_nan() {
        return f32::NAN;
    }
    if x == 0.0 {
        return if y > 0.0 {
            core::f32::consts::FRAC_PI_2
        } else if y < 0.0 {
            -core::f32::consts::FRAC_PI_2
        } else {
            0.0
        };
    }
    if y == 0.0 {
        return if x.is_sign_negative() {
            core::f32::consts::PI
        } else {
            0.0
        };
    }
    if !x.is_finite() || !y.is_finite() {
        return match (y.is_infinite(), x.is_infinite()) {
            (true, true) => {
                let q = if x.is_sign_negative() {
                    3.0 * core::f32::consts::FRAC_PI_4
                } else {
                    core::f32::consts::FRAC_PI_4
                };
                if y.is_sign_negative() { -q } else { q }
            }
            (true, false) => {
                if y.is_sign_negative() {
                    -core::f32::consts::FRAC_PI_2
                } else {
                    core::f32::consts::FRAC_PI_2
                }
            }
            (false, true) => {
                let q = if x.is_sign_negative() {
                    core::f32::consts::PI
                } else {
                    0.0
                };
                if y.is_sign_negative() { -q } else { q }
            }
            (false, false) => 0.0,
        };
    }
    let ay = f64::from(y.abs());
    let ax = f64::from(x.abs());
    let swap = ay > ax;
    let t = if swap { ax / ay } else { ay / ax };
    // Reduce [0, 1] via pi/6 shift so |u| <= tan(pi/12) ≈ 0.268.
    const TAN_PI_12: f64 = 0.267_949_192_431_122_7;
    const SQRT_3: f64 = 1.732_050_807_568_877_2;
    const FRAC_PI_6: f64 = core::f64::consts::FRAC_PI_6;
    let (u, offset) = if t > TAN_PI_12 {
        ((SQRT_3 * t - 1.0) / (SQRT_3 + t), FRAC_PI_6)
    } else {
        (t, 0.0)
    };
    let u2 = u * u;
    let mut a = offset
        + u * (1.0
            + u2 * (-1.0 / 3.0
                + u2 * (1.0 / 5.0 + u2 * (-1.0 / 7.0 + u2 * (1.0 / 9.0 + u2 * (-1.0 / 11.0))))));
    if swap {
        a = core::f64::consts::FRAC_PI_2 - a;
    }
    if x < 0.0 {
        a = core::f64::consts::PI - a;
    }
    if y < 0.0 {
        a = -a;
    }
    a as f32
}
