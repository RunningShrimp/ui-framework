//! Pure `core` deterministic floating-point helpers for the embedded rasterizer.

/// Largest magnitude where `f32` can still have a fractional part (`2^23`).
const F32_INT_LIMIT: f32 = 8_388_608.0;

#[inline]
pub(crate) fn min_f32(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

#[inline]
pub(crate) fn max_f32(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

#[inline]
pub(crate) fn clamp_f32(x: f32, lo: f32, hi: f32) -> f32 {
    min_f32(max_f32(x, lo), hi)
}

#[inline]
pub(crate) fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub(crate) fn mul_add_f32(a: f32, b: f32, c: f32) -> f32 {
    a * b + c
}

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
pub(crate) fn hypot_f32(x: f32, y: f32) -> f32 {
    let ax = x.abs();
    let ay = y.abs();
    let hi = max_f32(ax, ay);
    let lo = min_f32(ax, ay);
    if hi == 0.0 {
        return 0.0;
    }
    if !hi.is_finite() {
        return f32::INFINITY;
    }
    let r = lo / hi;
    hi * sqrt_f32(mul_add_f32(r, r, 1.0))
}

/// Multiplies two 2D affine matrices `[a, b, c, d, e, f]`.
#[inline]
pub(crate) fn mul_affine(lhs: [f64; 6], rhs: [f64; 6]) -> [f64; 6] {
    [
        lhs[0] * rhs[0] + lhs[2] * rhs[1],
        lhs[1] * rhs[0] + lhs[3] * rhs[1],
        lhs[0] * rhs[2] + lhs[2] * rhs[3],
        lhs[1] * rhs[2] + lhs[3] * rhs[3],
        lhs[0] * rhs[4] + lhs[2] * rhs[5] + lhs[4],
        lhs[1] * rhs[4] + lhs[3] * rhs[5] + lhs[5],
    ]
}

/// Inverts a 2D affine matrix; returns `None` if singular.
#[inline]
pub(crate) fn inv_affine(m: [f64; 6]) -> Option<[f64; 6]> {
    let det = m[0] * m[3] - m[1] * m[2];
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    Some([
        m[3] * inv,
        -m[1] * inv,
        -m[2] * inv,
        m[0] * inv,
        (m[2] * m[5] - m[3] * m[4]) * inv,
        (m[1] * m[4] - m[0] * m[5]) * inv,
    ])
}

/// Transforms a point `(x, y)` by a 2D affine matrix `[a, b, c, d, e, f]`.
#[inline]
pub(crate) fn transform_point(m: [f64; 6], x: f32, y: f32) -> (f32, f32) {
    let xf = f64::from(x);
    let yf = f64::from(y);
    (
        (m[0] * xf + m[2] * yf + m[4]) as f32,
        (m[1] * xf + m[3] * yf + m[5]) as f32,
    )
}

#[inline]
pub(crate) fn is_identity_affine(m: [f64; 6]) -> bool {
    (m[0] - 1.0).abs() < 1e-9
        && m[1].abs() < 1e-9
        && m[2].abs() < 1e-9
        && (m[3] - 1.0).abs() < 1e-9
        && m[4].abs() < 1e-9
        && m[5].abs() < 1e-9
}
