//! Re-exports of pure `core` deterministic floating-point helpers from `forma-kernel`.

pub(crate) use forma_kernel::math::{
    ceil_f32, cos_f32, exp_f32, floor_f32, round_f32, round_f64, sin_f32, sqrt_f32,
};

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
