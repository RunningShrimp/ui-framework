//! 统一弹簧物理动效数据模型与无 `std` 解析求解辅助(platform-dlp §3.3 第三支柱 / §5 EI-05)。
//!
//! 规范数据模型([`SpringSpec`]、[`Springs`]、[`MotionPhysicsTable`])
//! 归属 L2 设计层(`forma-design`)并在此定义;同时提供解析阶跃响应求解函数。

use alloc::string::String;

use forma_kernel::FormaError;

/// 弹簧参数(质量 m = 1;platform-dlp §3.3 第三支柱 / §5 EI-05)。
///
/// 参数以千分比整数存储(`damping_milli`,如 0.84 → 840),保证 `Tokens`
/// 仍是 `Eq + Hash` 且 DLP 预设可为 `const`;求解时再转 f32。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SpringSpec {
    /// 阻尼比 ζ 的千分比(840 = 0.84;ζ<1 允许过冲,=1 临界,>1 过阻尼)。
    pub damping_milli: u16,
    /// 刚度 k(ω₀ = √k)。
    pub stiffness: u16,
}

impl SpringSpec {
    /// 常量构造(千分比),供 DLP 预设使用。
    #[must_use]
    pub const fn from_milli(damping_milli: u16, stiffness: u16) -> Self {
        Self {
            damping_milli,
            stiffness,
        }
    }

    /// 阻尼比 ζ。
    #[must_use]
    pub fn damping_ratio(&self) -> f32 {
        f32::from(self.damping_milli) / 1000.0
    }

    /// 是否为临界/过阻尼(Effects 弹簧要求 ζ ≥ 1.0)。
    #[must_use]
    pub const fn is_critically_damped(&self) -> bool {
        self.damping_milli >= 1000
    }
}

/// 一组三档弹簧(fast/default/slow;platform-dlp §3.3)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Springs {
    /// 快速档(交互反馈)。
    pub fast: SpringSpec,
    /// 默认档(页面/组件过渡)。
    pub default: SpringSpec,
    /// 慢速档(强调/大面积形变)。
    pub slow: SpringSpec,
}

/// 统一物理弹簧契约(platform-dlp §3.3 / §5 EI-05):空间与效果各三档。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MotionPhysicsTable {
    /// 空间弹簧(位置/尺寸/缩放/旋转/圆角,允许过冲)。
    pub spatial: Springs,
    /// 效果弹簧(颜色/透明度/阴影,强制 ζ≥1.0)。
    pub effects: Springs,
}

impl Default for MotionPhysicsTable {
    fn default() -> Self {
        Self::web()
    }
}

impl MotionPhysicsTable {
    /// Apple Liquid Glass 预设(空间轻过冲,效果临界阻尼)。
    #[must_use]
    pub const fn liquid_glass() -> Self {
        Self {
            spatial: Springs {
                fast: SpringSpec::from_milli(840, 520),
                default: SpringSpec::from_milli(860, 380),
                slow: SpringSpec::from_milli(900, 260),
            },
            effects: Springs {
                fast: SpringSpec::from_milli(1000, 600),
                default: SpringSpec::from_milli(1000, 420),
                slow: SpringSpec::from_milli(1000, 300),
            },
        }
    }

    /// Android M3 Expressive 预设(空间允许明显过冲 ζ=0.6)。
    #[must_use]
    pub const fn material3_expressive() -> Self {
        Self {
            spatial: Springs {
                fast: SpringSpec::from_milli(600, 800),
                default: SpringSpec::from_milli(700, 450),
                slow: SpringSpec::from_milli(800, 220),
            },
            effects: Springs {
                fast: SpringSpec::from_milli(1000, 700),
                default: SpringSpec::from_milli(1000, 480),
                slow: SpringSpec::from_milli(1000, 320),
            },
        }
    }

    /// Windows Fluent 预设(克制动效,少过冲)。
    #[must_use]
    pub const fn fluent() -> Self {
        Self {
            spatial: Springs {
                fast: SpringSpec::from_milli(900, 500),
                default: SpringSpec::from_milli(940, 360),
                slow: SpringSpec::from_milli(1000, 240),
            },
            effects: Springs {
                fast: SpringSpec::from_milli(1000, 550),
                default: SpringSpec::from_milli(1000, 400),
                slow: SpringSpec::from_milli(1000, 280),
            },
        }
    }

    /// GNOME / Web 预设(轻量流畅,近临界)。
    #[must_use]
    pub const fn web() -> Self {
        Self {
            spatial: Springs {
                fast: SpringSpec::from_milli(950, 550),
                default: SpringSpec::from_milli(980, 380),
                slow: SpringSpec::from_milli(1000, 250),
            },
            effects: Springs {
                fast: SpringSpec::from_milli(1000, 600),
                default: SpringSpec::from_milli(1000, 420),
                slow: SpringSpec::from_milli(1000, 300),
            },
        }
    }

    /// 校验 EI-05 约束:Effects 三档必须 ζ≥1.0(禁止颜色/透明度过冲闪烁)。
    pub fn validate(&self) -> Result<(), FormaError> {
        for spec in [self.effects.fast, self.effects.default, self.effects.slow] {
            if !spec.is_critically_damped() {
                return Err(FormaError::InvalidOperation {
                    reason: String::from(
                        "Effects spring must be critically damped (damping_ratio >= 1.0)",
                    ),
                });
            }
        }
        Ok(())
    }

    /// 按 `Reduced Motion` 降级并选择弹簧(§5 EI-05):
    /// 空间位移归零(返回 `None` 表示瞬时完成);效果降级为 fast 档。
    #[must_use]
    pub fn effective(&self, spatial: bool, reduced_motion: bool) -> Option<SpringSpec> {
        if spatial {
            if reduced_motion {
                None
            } else {
                Some(self.spatial.default)
            }
        } else if reduced_motion {
            Some(self.effects.fast)
        } else {
            Some(self.effects.default)
        }
    }
}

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
    fn motion_physics_presets_validate_and_reject_subcritical_effects() {
        for table in [
            MotionPhysicsTable::liquid_glass(),
            MotionPhysicsTable::material3_expressive(),
            MotionPhysicsTable::fluent(),
            MotionPhysicsTable::web(),
        ] {
            assert!(table.validate().is_ok());
            assert_eq!(table.effective(true, true), None);
            assert_eq!(table.effective(true, false), Some(table.spatial.default));
            assert_eq!(table.effective(false, true), Some(table.effects.fast));
            assert_eq!(table.effective(false, false), Some(table.effects.default));
        }
        assert_eq!(MotionPhysicsTable::default(), MotionPhysicsTable::web());

        let mut bad = MotionPhysicsTable::liquid_glass();
        bad.effects.default = SpringSpec::from_milli(950, 400);
        assert!(matches!(
            bad.validate(),
            Err(FormaError::InvalidOperation { .. })
        ));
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
