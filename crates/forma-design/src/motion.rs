//! 统一弹簧物理动效求解辅助(platform-dlp §3.3 第三支柱 / §5 EI-05)。
//!
//! 规范数据模型([`SpringSpec`]、[`Springs`]、[`MotionPhysicsTable`])
//! 已上收至 `forma-kernel`;本模块重导出并按 orphan rule 提供无 `std`
//! 依赖的解析求解自由函数。

pub use forma_kernel::{MotionPhysicsTable, SpringSpec, Springs};

/// 由 ζ、k 构造 [`SpringSpec`](便于阅读与测试)。
#[must_use]
pub fn spring_spec(damping_ratio: f32, stiffness: f32) -> SpringSpec {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let damping_milli =
        crate::math::round_f32(damping_ratio * 1000.0).clamp(0.0, f32::from(u16::MAX)) as u16;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let stiffness = crate::math::round_f32(stiffness).clamp(0.0, f32::from(u16::MAX)) as u16;
    SpringSpec {
        damping_milli,
        stiffness,
    }
}

/// 无阻尼角频率 ω₀ = √k。
#[must_use]
pub fn omega(spec: SpringSpec) -> f32 {
    crate::math::sqrt_f32(f32::from(spec.stiffness).max(0.0))
}

/// 单位阶跃响应在 `t` 秒时的取值(0 → 1;ζ<1 时可超过 1)。
///
/// 解析解(m=1):ζ<1 欠阻尼;ζ=1 临界阻尼;ζ>1 过阻尼。
#[must_use]
pub fn sample(spec: SpringSpec, t_seconds: f32) -> f32 {
    if t_seconds <= 0.0 {
        return 0.0;
    }
    let w = omega(spec);
    if w <= f32::EPSILON {
        return 1.0;
    }
    let zeta = spec.damping_ratio().max(0.0);
    let value = if zeta < 1.0 {
        let omega_d = w * crate::math::sqrt_f32(1.0 - zeta * zeta);
        let decay = crate::math::exp_f32(-zeta * w * t_seconds);
        1.0 - decay
            * (crate::math::cos_f32(omega_d * t_seconds)
                + (zeta * w / omega_d) * crate::math::sin_f32(omega_d * t_seconds))
    } else if (zeta - 1.0).abs() <= f32::EPSILON {
        let decay = crate::math::exp_f32(-w * t_seconds);
        1.0 - decay * (1.0 + w * t_seconds)
    } else {
        let root = crate::math::sqrt_f32(zeta * zeta - 1.0);
        let r1 = -w * (zeta - root);
        let r2 = -w * (zeta + root);
        let c1 = r2 / (r2 - r1);
        let c2 = -r1 / (r2 - r1);
        1.0 + c1 * crate::math::exp_f32(r1 * t_seconds) + c2 * crate::math::exp_f32(r2 * t_seconds)
    };
    value.max(0.0)
}

/// 视觉稳定时长(毫秒):包络衰减到 ±0.1% 的 4/(ζω₀) 估计,至少 1ms。
#[must_use]
pub fn duration_ms(spec: SpringSpec) -> u16 {
    let w = omega(spec);
    let zeta = spec.damping_ratio().max(0.01);
    let seconds = 4.0 / (zeta * w);
    let ms = (seconds * 1000.0).clamp(1.0, f32::from(u16::MAX));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let ms = crate::math::round_f32(ms) as u16;
    ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_response_starts_at_zero_and_settles_to_one() {
        let spring = spring_spec(0.8, 400.0);
        assert_eq!(sample(spring, 0.0), 0.0);
        assert!((sample(spring, 2.0) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn underdamped_spatial_spring_overshoots() {
        let spring = spring_spec(0.6, 800.0);
        let peak = (1..200)
            .map(|i| sample(spring, i as f32 * 0.002))
            .fold(0.0_f32, f32::max);
        assert!(
            peak > 1.0,
            "underdamped spring should overshoot, peak={peak}"
        );
    }

    #[test]
    fn critically_damped_effects_never_overshoot() {
        for spec in [
            MotionPhysicsTable::liquid_glass().effects,
            MotionPhysicsTable::material3_expressive().effects,
            MotionPhysicsTable::fluent().effects,
            MotionPhysicsTable::web().effects,
        ] {
            for spring in [spec.fast, spec.default, spec.slow] {
                let peak = (1..300)
                    .map(|i| sample(spring, i as f32 * 0.002))
                    .fold(0.0_f32, f32::max);
                assert!(peak <= 1.0 + 1e-3, "effects spring overshot: {peak}");
            }
        }
    }

    #[test]
    fn all_presets_validate_effects_critical_damping() {
        for table in [
            MotionPhysicsTable::liquid_glass(),
            MotionPhysicsTable::material3_expressive(),
            MotionPhysicsTable::fluent(),
            MotionPhysicsTable::web(),
        ] {
            assert!(table.validate().is_ok());
        }
    }

    #[test]
    fn effects_with_subcritical_damping_is_rejected() {
        let mut table = MotionPhysicsTable::liquid_glass();
        table.effects.fast = spring_spec(0.8, 600.0);
        assert!(table.validate().is_err());
    }

    #[test]
    fn reduced_motion_disables_spatial_and_fastens_effects() {
        let table = MotionPhysicsTable::liquid_glass();
        assert_eq!(table.effective(true, true), None);
        assert_eq!(table.effective(true, false), Some(table.spatial.default));
        assert_eq!(table.effective(false, true), Some(table.effects.fast));
        assert_eq!(table.effective(false, false), Some(table.effects.default));
    }

    #[test]
    fn duration_estimate_is_positive_and_ordered() {
        let table = MotionPhysicsTable::liquid_glass();
        let fast = duration_ms(table.spatial.fast);
        let default = duration_ms(table.spatial.default);
        let slow = duration_ms(table.spatial.slow);
        assert!(fast > 0 && fast <= default && default <= slow);
    }
}
