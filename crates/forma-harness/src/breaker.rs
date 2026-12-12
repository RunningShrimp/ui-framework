//! 四维熔断器(ai-native §5.3)。
//!
//! 「成功快、失败慢」是 SWE-agent 实证规律:失败任务均值 21 步且持续撞天花板。
//! Harness 的确定性义务是在四维硬阈值上熔断——步数、Token 预算(80% 先警告)、
//! 单轮自愈重试、重复失败指纹(Doom Loop)。触发即回滚到
//! `last_green_checkpoint` 并升级人工(§5.4,exit 6),而不是继续烧预算。
//!
//! 本模块是纯判定引擎:输入当前计数,输出 Continue/Warn/Trip;不读状态文件,
//! 由调用方(任务循环或 `forma breaker` CLI)喂入。阈值可在 `forma.toml`
//! 按任务复杂度微调,但禁止设为无限(§5.3)。

use forma_kernel::FormaError;
use serde::{Deserialize, Serialize};

/// 默认最大执行步数。
pub const DEFAULT_MAX_STEPS: u32 = 25;
/// 默认 Token 预算(输入+输出)。
pub const DEFAULT_MAX_BUDGET_TOKENS: u64 = 120_000;
/// 默认警告阈值(百分比)。
pub const DEFAULT_BUDGET_WARN_PERCENT: u64 = 80;
/// 默认单轮自愈重试上限。
pub const DEFAULT_MAX_SELF_HEAL_RETRIES: u32 = 3;
/// 默认重复失败指纹上限(同一 fingerprint 连续次数)。
pub const DEFAULT_REPEAT_FINGERPRINT_LIMIT: u32 = 2;

/// 四维硬阈值(§5.3 表格)。可在 `forma.toml` 微调,禁止无限。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BreakerLimits {
    /// 最大执行步数。
    pub max_steps: u32,
    /// Token 预算上限。
    pub max_budget_tokens: u64,
    /// 预算警告百分比(达到即 Warn,禁止新增探索)。
    pub budget_warn_percent: u64,
    /// 单轮自愈重试上限。
    pub max_self_heal_retries: u32,
    /// 同一失败指纹连续次数上限。
    pub repeat_fingerprint_limit: u32,
}

impl Default for BreakerLimits {
    fn default() -> Self {
        Self {
            max_steps: DEFAULT_MAX_STEPS,
            max_budget_tokens: DEFAULT_MAX_BUDGET_TOKENS,
            budget_warn_percent: DEFAULT_BUDGET_WARN_PERCENT,
            max_self_heal_retries: DEFAULT_MAX_SELF_HEAL_RETRIES,
            repeat_fingerprint_limit: DEFAULT_REPEAT_FINGERPRINT_LIMIT,
        }
    }
}

impl BreakerLimits {
    /// 构造校验:阈值必须为正且警告百分比 ≤100(§5.3 禁止无限)。
    pub fn validate(&self) -> Result<(), FormaError> {
        if self.max_steps == 0
            || self.max_budget_tokens == 0
            || self.max_self_heal_retries == 0
            || self.repeat_fingerprint_limit == 0
            || self.budget_warn_percent == 0
            || self.budget_warn_percent > 100
        {
            return Err(FormaError::InvalidOperation {
                reason: "breaker limits must be positive and warn percent within 1..=100".into(),
            });
        }
        Ok(())
    }
}

/// 当前任务的四维计数快照。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BreakerInput {
    /// 已执行步数。
    pub steps: u32,
    /// 已消耗 Token。
    pub tokens: u64,
    /// 当前问题的连续自愈重试次数。
    pub self_heals: u32,
    /// 同一失败指纹的连续次数。
    pub repeat_fingerprints: u32,
}

/// 熔断判定结果。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BreakerVerdict {
    /// 四维均在阈值内,继续执行。
    Continue,
    /// 预算达到警告线:禁止新增探索,立刻收尾或升级。
    Warn {
        /// 触发维度。
        dimension: &'static str,
        /// 已用预算百分比(向下取整)。
        percent: u64,
    },
    /// 熔断触发:回滚至 `last_green_checkpoint` 并升级人工。
    Trip {
        /// 触发维度。
        dimension: &'static str,
        /// 确定性动作说明。
        action: &'static str,
    },
}

/// Trip 时的固定动作文案(§5.3)。
pub const TRIP_ACTION: &str = "rollback to last_green_checkpoint + escalate (exit 6)";

/// 判定四维熔断。顺序先严后宽:repeat → self_heal → tokens(≥100%) →
/// steps → tokens(≥警告线) → Continue。
pub fn evaluate(input: &BreakerInput, limits: &BreakerLimits) -> BreakerVerdict {
    if input.repeat_fingerprints >= limits.repeat_fingerprint_limit {
        return BreakerVerdict::Trip {
            dimension: "repeat_fingerprint",
            action: TRIP_ACTION,
        };
    }
    if input.self_heals >= limits.max_self_heal_retries {
        return BreakerVerdict::Trip {
            dimension: "self_heal",
            action: TRIP_ACTION,
        };
    }
    if input.tokens >= limits.max_budget_tokens {
        return BreakerVerdict::Trip {
            dimension: "budget",
            action: TRIP_ACTION,
        };
    }
    if input.steps >= limits.max_steps {
        return BreakerVerdict::Trip {
            dimension: "steps",
            action: TRIP_ACTION,
        };
    }
    if limits.budget_warn_percent < 100 {
        let warn_at = limits.max_budget_tokens * limits.budget_warn_percent / 100;
        if input.tokens >= warn_at {
            let percent = input.tokens * 100 / limits.max_budget_tokens;
            return BreakerVerdict::Warn {
                dimension: "budget",
                percent,
            };
        }
    }
    BreakerVerdict::Continue
}

/// CLI 旗标显式给出的阈值覆盖(未给出的维度保持配置值)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BreakerFlagOverrides {
    /// `--steps` 显式值。
    pub max_steps: Option<u32>,
    /// `--tokens` 显式值。
    pub max_budget_tokens: Option<u64>,
    /// `--budget-warn-percent` 显式值。
    pub budget_warn_percent: Option<u64>,
    /// `--self-heals` 显式值。
    pub max_self_heal_retries: Option<u32>,
    /// `--repeat` 显式值。
    pub repeat_fingerprint_limit: Option<u32>,
}

impl BreakerFlagOverrides {
    /// 把显式旗标覆盖到配置阈值上(旗标胜出,详设 M2)。
    pub fn apply_to(&self, limits: &mut BreakerLimits) {
        if let Some(v) = self.max_steps {
            limits.max_steps = v;
        }
        if let Some(v) = self.max_budget_tokens {
            limits.max_budget_tokens = v;
        }
        if let Some(v) = self.budget_warn_percent {
            limits.budget_warn_percent = v;
        }
        if let Some(v) = self.max_self_heal_retries {
            limits.max_self_heal_retries = v;
        }
        if let Some(v) = self.repeat_fingerprint_limit {
            limits.repeat_fingerprint_limit = v;
        }
    }

    /// 是否有任何旗标显式给出。
    pub fn any(&self) -> bool {
        self.max_steps.is_some()
            || self.max_budget_tokens.is_some()
            || self.budget_warn_percent.is_some()
            || self.max_self_heal_retries.is_some()
            || self.repeat_fingerprint_limit.is_some()
    }
}

impl BreakerLimits {
    /// 配置文件相对路径(仓库级阈值微调,详设 PHASE-8-BREAKER-CONFIG-M2)。
    pub const BREAKER_CONFIG_RELPATH: &str = ".forma/breaker.toml";

    /// 读取 `<repo>/.forma/breaker.toml` 覆盖默认阈值;文件缺失 → 默认值。
    /// 极简 `key = value` 行解析(零新依赖);未知键与非数字值显式报错,
    /// 防拼错静默失效;解析后走 [`validate`](Self::validate)。
    pub fn from_repo(repo: &std::path::Path) -> Result<Self, FormaError> {
        let path = repo.join(Self::BREAKER_CONFIG_RELPATH);
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("breaker config unreadable {}: {e}", path.display()),
                });
            }
        };
        let mut limits = Self::default();
        for (lineno, line) in raw.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let invalid = |why: String| FormaError::InvalidOperation {
                reason: format!("{}:{} {why}", path.display(), lineno + 1),
            };
            let Some((key, value)) = line.split_once('=') else {
                return Err(invalid("expected `key = value`".to_owned()));
            };
            let key = key.trim();
            let value = value.trim();
            let parsed: u64 = value.parse().map_err(|_| {
                invalid(format!(
                    "value `{value}` for `{key}` is not a non-negative integer"
                ))
            })?;
            match key {
                "max_steps" => {
                    limits.max_steps = u32::try_from(parsed)
                        .map_err(|_| invalid(format!("max_steps `{parsed}` exceeds u32")))?
                }
                "max_budget_tokens" => limits.max_budget_tokens = parsed,
                "budget_warn_percent" => limits.budget_warn_percent = parsed,
                "max_self_heal_retries" => {
                    limits.max_self_heal_retries = u32::try_from(parsed).map_err(|_| {
                        invalid(format!("max_self_heal_retries `{parsed}` exceeds u32"))
                    })?
                }
                "repeat_fingerprint_limit" => {
                    limits.repeat_fingerprint_limit = u32::try_from(parsed).map_err(|_| {
                        invalid(format!("repeat_fingerprint_limit `{parsed}` exceeds u32"))
                    })?
                }
                other => return Err(invalid(format!("unknown key `{other}`"))),
            }
        }
        limits.validate()?;
        Ok(limits)
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn repeat_fingerprint_limit_trips_first() {
        let verdict = evaluate(
            &BreakerInput {
                repeat_fingerprints: 2,
                tokens: DEFAULT_MAX_BUDGET_TOKENS,
                ..BreakerInput::default()
            },
            &BreakerLimits::default(),
        );
        assert_eq!(
            verdict,
            BreakerVerdict::Trip {
                dimension: "repeat_fingerprint",
                action: TRIP_ACTION
            }
        );
    }

    #[test]
    fn self_heal_cap_trips() {
        let verdict = evaluate(
            &BreakerInput {
                self_heals: 3,
                ..BreakerInput::default()
            },
            &BreakerLimits::default(),
        );
        assert_eq!(
            verdict,
            BreakerVerdict::Trip {
                dimension: "self_heal",
                action: TRIP_ACTION
            }
        );
    }

    #[test]
    fn token_budget_trips_at_hundred_percent() {
        let verdict = evaluate(
            &BreakerInput {
                tokens: DEFAULT_MAX_BUDGET_TOKENS,
                ..BreakerInput::default()
            },
            &BreakerLimits::default(),
        );
        assert_eq!(
            verdict,
            BreakerVerdict::Trip {
                dimension: "budget",
                action: TRIP_ACTION
            }
        );
    }

    #[test]
    fn steps_cap_trips() {
        let verdict = evaluate(
            &BreakerInput {
                steps: 25,
                ..BreakerInput::default()
            },
            &BreakerLimits::default(),
        );
        assert_eq!(
            verdict,
            BreakerVerdict::Trip {
                dimension: "steps",
                action: TRIP_ACTION
            }
        );
    }

    #[test]
    fn token_budget_warns_at_eighty_percent() {
        let verdict = evaluate(
            &BreakerInput {
                tokens: 100_000,
                ..BreakerInput::default()
            },
            &BreakerLimits::default(),
        );
        assert_eq!(
            verdict,
            BreakerVerdict::Warn {
                dimension: "budget",
                percent: 83
            }
        );
    }

    #[test]
    fn within_all_limits_continues() {
        let verdict = evaluate(
            &BreakerInput {
                steps: 12,
                tokens: 42_300,
                self_heals: 1,
                repeat_fingerprints: 1,
            },
            &BreakerLimits::default(),
        );
        assert_eq!(verdict, BreakerVerdict::Continue);
    }

    #[test]
    fn trip_priority_is_repeat_then_selfheal_then_tokens_then_steps() {
        let all = BreakerInput {
            steps: 25,
            tokens: DEFAULT_MAX_BUDGET_TOKENS,
            self_heals: 3,
            repeat_fingerprints: 2,
        };
        let limits = BreakerLimits::default();
        assert_eq!(
            evaluate(&all, &limits),
            BreakerVerdict::Trip {
                dimension: "repeat_fingerprint",
                action: TRIP_ACTION
            }
        );
        let no_repeat = BreakerInput {
            repeat_fingerprints: 1,
            ..all
        };
        assert_eq!(
            evaluate(&no_repeat, &limits),
            BreakerVerdict::Trip {
                dimension: "self_heal",
                action: TRIP_ACTION
            }
        );
        let no_heal = BreakerInput {
            self_heals: 2,
            ..no_repeat
        };
        assert_eq!(
            evaluate(&no_heal, &limits),
            BreakerVerdict::Trip {
                dimension: "budget",
                action: TRIP_ACTION
            }
        );
        let no_tokens = BreakerInput {
            tokens: 1,
            ..no_heal
        };
        assert_eq!(
            evaluate(&no_tokens, &limits),
            BreakerVerdict::Trip {
                dimension: "steps",
                action: TRIP_ACTION
            }
        );
    }

    #[test]
    fn zero_input_continues_with_defaults() {
        assert_eq!(
            evaluate(&BreakerInput::default(), &BreakerLimits::default()),
            BreakerVerdict::Continue
        );
    }

    #[test]
    fn custom_limits_are_honored() {
        let limits = BreakerLimits {
            max_steps: 10,
            max_budget_tokens: 1_000,
            budget_warn_percent: 50,
            max_self_heal_retries: 1,
            repeat_fingerprint_limit: 1,
        };
        assert!(limits.validate().is_ok());
        assert_eq!(
            evaluate(
                &BreakerInput {
                    steps: 10,
                    ..BreakerInput::default()
                },
                &limits
            ),
            BreakerVerdict::Trip {
                dimension: "steps",
                action: TRIP_ACTION
            }
        );
        assert_eq!(
            evaluate(
                &BreakerInput {
                    steps: 4,
                    tokens: 500,
                    ..BreakerInput::default()
                },
                &limits
            ),
            BreakerVerdict::Warn {
                dimension: "budget",
                percent: 50
            }
        );
    }

    #[test]
    fn non_positive_or_over_percent_limits_are_rejected() {
        let bad = BreakerLimits {
            max_steps: 0,
            ..BreakerLimits::default()
        };
        assert!(bad.validate().is_err());
        let bad_warn = BreakerLimits {
            budget_warn_percent: 101,
            ..BreakerLimits::default()
        };
        assert!(bad_warn.validate().is_err());
    }

    #[test]
    fn flag_overrides_replace_only_given_dimensions() {
        let mut limits = BreakerLimits::default();
        let ov = BreakerFlagOverrides {
            max_steps: Some(5),
            ..BreakerFlagOverrides::default()
        };
        assert!(ov.any());
        ov.apply_to(&mut limits);
        assert_eq!(limits.max_steps, 5);
        assert_eq!(limits.max_budget_tokens, DEFAULT_MAX_BUDGET_TOKENS);
    }

    fn ok<T>(r: Result<T, FormaError>) -> T {
        match r {
            Ok(v) => v,
            Err(e) => panic!("expected ok: {e}"),
        }
    }

    fn wrote(path: &std::path::Path, content: &str) {
        if let Err(e) = std::fs::write(path, content) {
            panic!("write {path:?} failed: {e}");
        }
    }

    fn made_dir(path: &std::path::Path) {
        if let Err(e) = std::fs::create_dir_all(path) {
            panic!("mkdir {path:?} failed: {e}");
        }
    }

    #[test]
    fn missing_config_file_yields_defaults() {
        let dir = std::env::temp_dir().join(format!("breaker-cfg-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        made_dir(&dir);
        assert_eq!(ok(BreakerLimits::from_repo(&dir)), BreakerLimits::default());
    }

    #[test]
    fn config_overrides_apply_and_comments_are_skipped() {
        let dir = std::env::temp_dir().join(format!("breaker-cfg-override-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        made_dir(&dir.join(".forma"));
        wrote(
            &dir.join(".forma/breaker.toml"),
            "# tight budget for探查任务\n\nmax_steps = 7\nmax_budget_tokens = 900\nbudget_warn_percent = 50\nmax_self_heal_retries = 1\nrepeat_fingerprint_limit = 1\n",
        );
        let limits = ok(BreakerLimits::from_repo(&dir));
        assert_eq!(limits.max_steps, 7);
        assert_eq!(limits.max_budget_tokens, 900);
        assert_eq!(limits.budget_warn_percent, 50);
        assert_eq!(limits.max_self_heal_retries, 1);
        assert_eq!(limits.repeat_fingerprint_limit, 1);
    }

    #[test]
    fn unknown_key_and_non_numeric_value_are_rejected() {
        let dir = std::env::temp_dir().join(format!("breaker-cfg-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        made_dir(&dir.join(".forma"));
        wrote(&dir.join(".forma/breaker.toml"), "max_stepz = 5\n");
        assert!(BreakerLimits::from_repo(&dir).is_err());
        wrote(&dir.join(".forma/breaker.toml"), "max_steps = many\n");
        assert!(BreakerLimits::from_repo(&dir).is_err());
        wrote(&dir.join(".forma/breaker.toml"), "max_steps\n");
        assert!(BreakerLimits::from_repo(&dir).is_err());
    }

    #[test]
    fn out_of_range_config_value_fails_validation() {
        let dir = std::env::temp_dir().join(format!("breaker-cfg-range-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        made_dir(&dir.join(".forma"));
        wrote(
            &dir.join(".forma/breaker.toml"),
            "budget_warn_percent = 120\n",
        );
        assert!(BreakerLimits::from_repo(&dir).is_err());
    }
}
