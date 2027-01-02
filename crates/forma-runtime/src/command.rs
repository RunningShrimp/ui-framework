//! 统一命令注册表(Wave 11A,SPEC-V2-01 §3.3.1 / SPEC-V2-05)。
//!
//! 将菜单、面板与快捷键元数据([`KeyChord`])收敛到单一 [`CommandRegistry`] 真相源;
//! `RiskTier::Destructive` 在 [`CommandRegistry::invoke`] 与
//! [`CommandRegistry::invoke_with_ledger`] 中无条件先于 `enabled` 校验执行 HITL 闸门,
//! 避免未授权调用探测禁用状态。
//!
//! 公共 API 不返回借用生命周期。

use std::collections::BTreeMap;

use forma_kernel::{
    CommandId, FormaError, InputSource, KeyChord, Memo, NodeId, ReactiveContext, RiskTier,
};

use crate::hitl::{HitlApprovalProof, HitlLedger};

/// 跨值载荷(JSON 同构子集;零 serde 依赖)。
#[derive(Clone, Debug, PartialEq)]
pub enum PayloadValue {
    /// 空。
    Null,
    /// 布尔。
    Bool(bool),
    /// 数值。
    Num(f64),
    /// 字符串。
    Str(String),
    /// 列表。
    List(Vec<PayloadValue>),
    /// 映射(键序确定,保证重放一致)。
    Map(BTreeMap<String, PayloadValue>),
}

/// 命令注册元数据规格(菜单、面板与快捷键的单一真相源)。
#[derive(Clone)]
pub struct CommandSpec {
    /// 稳定命令标识。
    pub id: CommandId,
    /// 机器可读唯一命令名(例如 `"file.save"`)。
    pub name: String,
    /// 人类可读标题。
    pub title: String,
    /// 命令描述。
    pub description: String,
    /// 可选 JSON Schema 文本。
    pub input_schema: Option<String>,
    /// 可选分组分类(菜单栏据此聚为子菜单)。
    pub category: Option<String>,
    /// 可选快捷键绑定。
    pub shortcut: Option<KeyChord>,
    /// 风险分级(`Destructive` 强制 HITL 审批证明)。
    pub risk_tier: RiskTier,
    /// 可选响应式启用态(`None` 视为始终启用)。
    pub enabled: Option<Memo<bool>>,
    /// 可选响应式禁用原因。
    pub disabled_reason: Option<Memo<Option<String>>>,
    /// 是否声明支持撤销。
    pub supports_undo: bool,
}

/// 命令执行上下文。
#[derive(Debug, PartialEq)]
pub struct CommandContext {
    /// 触发输入来源。
    pub source: InputSource,
    /// 可选一次性 HITL 审批证明(`RiskTier::Destructive` 必填)。
    pub approval: Option<HitlApprovalProof>,
    /// 调用入参载荷。
    pub payload: PayloadValue,
    /// 可选目标节点句柄。
    pub target_node: Option<NodeId>,
}

/// 命令执行结果。
#[derive(Clone, Debug, PartialEq)]
pub enum CommandOutcome {
    /// 执行完成(不可撤销)。
    Done(PayloadValue),
    /// 执行完成(保留兼容枚举变体;当前注册表不维护撤销栈)。
    DoneUndoable(PayloadValue),
}

/// 命令执行处理器契约。
pub trait CommandHandler: 'static {
    /// 执行命令并返回结果。
    fn execute(&mut self, ctx: &CommandContext) -> Result<CommandOutcome, FormaError>;
}

struct CommandEntry {
    spec: CommandSpec,
    handler: Box<dyn CommandHandler>,
}

/// 统一命令注册表:集中管理命令元数据与 HITL 闸门。
pub struct CommandRegistry {
    entries: Vec<(CommandId, CommandEntry)>,
    order: Vec<CommandId>,
}

// 手写 Default 委托 `Self::new()`,保持显式空表构造语义。
impl Default for CommandRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandRegistry {
    /// 创建空注册表。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            order: Vec::new(),
        }
    }

    /// 注册新命令。
    ///
    /// 若 `spec.id` 已存在则返回 `Err(FormaError::InvalidOperation { .. })`,
    /// 防止静默覆盖既有命令(尤其是 `RiskTier::Destructive` 命令)。
    pub fn register(
        &mut self,
        spec: CommandSpec,
        handler: impl CommandHandler,
    ) -> Result<(), FormaError> {
        let id = spec.id;
        let Err(idx) = self.entries.binary_search_by_key(&id.0, |(k, _)| k.0) else {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "command '{}' (id={}) already registered",
                    spec.name, spec.id.0
                ),
            });
        };
        self.entries.insert(
            idx,
            (
                id,
                CommandEntry {
                    spec,
                    handler: Box::new(handler),
                },
            ),
        );
        self.order.push(id);
        Ok(())
    }

    /// 注销指定命令并清理其在顺序列表中的记录。
    pub fn unregister(&mut self, id: &CommandId) -> bool {
        let Ok(idx) = self.entries.binary_search_by_key(&id.0, |(k, _)| k.0) else {
            return false;
        };
        self.entries.remove(idx);
        self.order.retain(|existing| existing != id);
        true
    }

    /// 查询命令当前是否可用。
    pub fn is_enabled(&self, id: &CommandId, ctx: &ReactiveContext) -> Result<bool, FormaError> {
        let idx = self
            .entries
            .binary_search_by_key(&id.0, |(k, _)| k.0)
            .map_err(|_| FormaError::InvalidOperation {
                reason: format!("command id={} not found", id.0),
            })?;
        let entry = &self.entries[idx].1;
        match &entry.spec.enabled {
            Some(memo) => memo.get(ctx),
            None => Ok(true),
        }
    }

    /// 调用指定非破坏性命令。
    ///
    /// **安全不变量**:[`RiskTier::Destructive`] 命令在此入口被**无条件拒绝**
    /// (返回 [`FormaError::HitlApprovalRequired`]),必须经
    /// [`CommandRegistry::invoke_with_ledger`] 完成台账归属与一次性核销。
    ///
    /// 校验顺序:查找条目 → `RiskTier::Destructive` 无条件拒绝
    /// (**先于** `enabled` 判断,防止未授权调用探测禁用状态)→ 检查 `enabled` 备忘 →
    /// 执行处理器。
    pub fn invoke(
        &mut self,
        id: &CommandId,
        rctx: &ReactiveContext,
        cmd_ctx: CommandContext,
    ) -> Result<PayloadValue, FormaError> {
        self.invoke_inner(id, rctx, cmd_ctx, None)
    }

    /// 调用指定命令并对 [`RiskTier::Destructive`] 强制执行一次性 [`HitlLedger::redeem`] 核销。
    ///
    /// 校验顺序(不可重排):
    /// 1. 查找命令条目;
    /// 2. 若 `spec.risk_tier == RiskTier::Destructive`,先运行 [`require_hitl_approval`],
    ///    再原子执行 [`HitlLedger::redeem`](两者皆**先于** `enabled` 读取与处理器执行);
    ///    先做工具串绑校验可防止误传命令烧毁另一工具的有效批准;
    /// 3. 读取 `enabled` 响应式备忘;
    /// 4. 执行处理器。
    pub fn invoke_with_ledger(
        &mut self,
        id: &CommandId,
        rctx: &ReactiveContext,
        cmd_ctx: CommandContext,
        ledger: &mut HitlLedger,
    ) -> Result<PayloadValue, FormaError> {
        self.invoke_inner(id, rctx, cmd_ctx, Some(ledger))
    }

    fn invoke_inner(
        &mut self,
        id: &CommandId,
        rctx: &ReactiveContext,
        cmd_ctx: CommandContext,
        ledger: Option<&mut HitlLedger>,
    ) -> Result<PayloadValue, FormaError> {
        let idx = self
            .entries
            .binary_search_by_key(&id.0, |(k, _)| k.0)
            .map_err(|_| FormaError::InvalidOperation {
                reason: format!("command id={} not found", id.0),
            })?;
        let entry = &mut self.entries[idx].1;

        if entry.spec.risk_tier == RiskTier::Destructive {
            let Some(ledger) = ledger else {
                // 无台账入口一律拒绝破坏性命令,杜绝跳过一次性核销或跨台账重放。
                return Err(FormaError::HitlApprovalRequired {
                    tool: entry.spec.name.clone(),
                });
            };
            // 必须在读取 enabled 之前执行,避免未授权 Agent 通过错误差异推断命令状态。
            require_hitl_approval(
                entry.spec.risk_tier,
                &entry.spec.name,
                cmd_ctx.approval.as_ref(),
            )?;
            if let Some(proof) = cmd_ctx.approval.as_ref() {
                ledger.redeem(proof)?;
            } else {
                return Err(FormaError::HitlApprovalRequired {
                    tool: entry.spec.name.clone(),
                });
            }
        }

        let enabled = match &entry.spec.enabled {
            Some(memo) => memo.get(rctx)?,
            None => true,
        };
        if !enabled {
            let reason = match &entry.spec.disabled_reason {
                Some(memo) => memo
                    .get(rctx)?
                    .unwrap_or_else(|| format!("command '{}' is disabled", entry.spec.name)),
                None => format!("command '{}' is disabled", entry.spec.name),
            };
            return Err(FormaError::InvalidOperation { reason });
        }

        match entry.handler.execute(&cmd_ctx)? {
            CommandOutcome::Done(value) | CommandOutcome::DoneUndoable(value) => Ok(value),
        }
    }
}

/// HITL 强制闸:按规范 §6.3 语义校验审批证明。
///
/// `ReadOnly` / `ReversibleMutation` 直接放行;`Destructive` 要求证明存在且串绑同一工具。
fn require_hitl_approval(
    risk: RiskTier,
    tool: &str,
    approval: Option<&HitlApprovalProof>,
) -> Result<(), FormaError> {
    if !risk.requires_hitl() {
        return Ok(());
    }
    match approval {
        Some(proof) if proof.tool() == tool => Ok(()),
        _ => Err(FormaError::HitlApprovalRequired {
            tool: String::from(tool),
        }),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::cell::Cell;
    use std::rc::Rc;

    use forma_kernel::{Key, ReactiveGraph};

    use super::*;

    struct CounterHandler {
        value: Rc<Cell<i32>>,
        delta: i32,
    }

    impl CommandHandler for CounterHandler {
        fn execute(&mut self, _ctx: &CommandContext) -> Result<CommandOutcome, FormaError> {
            self.value.set(self.value.get() + self.delta);
            Ok(CommandOutcome::Done(PayloadValue::Num(
                self.value.get() as f64
            )))
        }
    }

    fn base_ctx(source: InputSource, approval: Option<HitlApprovalProof>) -> CommandContext {
        CommandContext {
            source,
            approval,
            payload: PayloadValue::Null,
            target_node: None,
        }
    }

    #[test]
    fn only_destructive_tier_requires_hitl() {
        assert!(!RiskTier::ReadOnly.requires_hitl());
        assert!(!RiskTier::ReversibleMutation.requires_hitl());
        assert!(RiskTier::Destructive.requires_hitl());
    }

    #[test]
    fn destructive_without_proof_is_rejected() {
        let err = require_hitl_approval(RiskTier::Destructive, "delete_project", None)
            .expect_err("缺失证明必须被拒绝");
        assert_eq!(
            err,
            FormaError::HitlApprovalRequired {
                tool: String::from("delete_project")
            }
        );
    }

    #[test]
    fn destructive_with_matching_proof_passes() {
        let proof = HitlApprovalProof::new(1, 7, String::from("delete_project"));
        require_hitl_approval(RiskTier::Destructive, "delete_project", Some(&proof)).unwrap();
    }

    #[test]
    fn proof_bound_to_another_tool_is_rejected() {
        let proof = HitlApprovalProof::new(1, 7, String::from("delete_project"));
        assert!(require_hitl_approval(RiskTier::Destructive, "purge_cache", Some(&proof)).is_err());
    }

    #[test]
    fn read_only_tier_needs_no_proof() {
        require_hitl_approval(RiskTier::ReadOnly, "read_scene", None).unwrap();
    }

    #[test]
    fn command_registry_tracks_enabled_memo() {
        let g = ReactiveGraph::new();
        let owner = g.owner();
        let can_save = owner.signal(true).unwrap();
        let enabled_memo = owner
            .memo({
                let can_save = can_save.clone();
                move |ctx| can_save.get(ctx)
            })
            .unwrap();
        let disabled_reason = owner
            .memo({
                let can_save = can_save.clone();
                move |ctx| {
                    if can_save.get(ctx)? {
                        Ok(None)
                    } else {
                        Ok(Some(String::from("document is clean")))
                    }
                }
            })
            .unwrap();

        let id = CommandId::from_name("file.save");
        let mut reg = CommandRegistry::new();
        let count = Rc::new(Cell::new(0));
        reg.register(
            CommandSpec {
                id,
                name: String::from("file.save"),
                title: String::from("Save File"),
                description: String::from("Save the active document"),
                input_schema: Some(String::from(r#"{"type":"object"}"#)),
                category: Some(String::from("File")),
                shortcut: Some(KeyChord {
                    primary: true,
                    shift: true,
                    alt: false,
                    key: Key::Enter,
                }),
                risk_tier: RiskTier::ReversibleMutation,
                enabled: Some(enabled_memo),
                disabled_reason: Some(disabled_reason),
                supports_undo: false,
            },
            CounterHandler {
                value: count.clone(),
                delta: 1,
            },
        )
        .unwrap();

        let ctx = g.context();
        assert_eq!(reg.is_enabled(&id, &ctx), Ok(true));

        // Flip enabled signal mid-session.
        can_save.set(false).unwrap();
        assert_eq!(reg.is_enabled(&id, &ctx), Ok(false));
        let err = reg
            .invoke(&id, &ctx, base_ctx(InputSource::Human, None))
            .unwrap_err();
        assert_eq!(
            err,
            FormaError::InvalidOperation {
                reason: String::from("document is clean"),
            }
        );
    }

    #[test]
    fn command_registry_blocks_destructive_agent_without_hitl_proof() {
        let g = ReactiveGraph::new();
        let owner = g.owner();
        let enabled_sig = owner.signal(false).unwrap();
        let enabled_memo = owner
            .memo({
                let enabled_sig = enabled_sig.clone();
                move |ctx| enabled_sig.get(ctx)
            })
            .unwrap();

        let id = CommandId::from_name("workspace.delete");
        let mut reg = CommandRegistry::new();
        let runs = Rc::new(Cell::new(0));
        reg.register(
            CommandSpec {
                id,
                name: String::from("workspace.delete"),
                title: String::from("Delete Workspace"),
                description: String::from("Permanently delete workspace"),
                input_schema: None,
                category: Some(String::from("Workspace")),
                shortcut: None,
                risk_tier: RiskTier::Destructive,
                enabled: Some(enabled_memo),
                disabled_reason: None,
                supports_undo: false,
            },
            CounterHandler {
                value: runs.clone(),
                delta: 1,
            },
        )
        .unwrap();

        let ctx = g.context();

        // HITL check MUST run before enabled check so disabled status is never leaked.
        let err = reg
            .invoke(&id, &ctx, base_ctx(InputSource::Agent, None))
            .unwrap_err();
        assert_eq!(
            err,
            FormaError::HitlApprovalRequired {
                tool: String::from("workspace.delete"),
            }
        );
        assert_eq!(runs.get(), 0);

        // Even human call without proof is rejected unconditionally for Destructive.
        let err_human = reg
            .invoke(&id, &ctx, base_ctx(InputSource::Human, None))
            .unwrap_err();
        assert_eq!(
            err_human,
            FormaError::HitlApprovalRequired {
                tool: String::from("workspace.delete"),
            }
        );

        // Unledgered `invoke()` MUST unconditionally reject Destructive even with a valid proof.
        let mut ledger = HitlLedger::new();
        let req = ledger.request_approval("workspace.delete").unwrap();
        let proof = ledger.confirm(req, InputSource::Human).unwrap();
        let proof_serial = proof.serial();
        let err_unledgered = reg
            .invoke(&id, &ctx, base_ctx(InputSource::Human, Some(proof)))
            .unwrap_err();
        assert_eq!(
            err_unledgered,
            FormaError::HitlApprovalRequired {
                tool: String::from("workspace.delete"),
            }
        );
        assert!(ledger.is_outstanding(proof_serial));
        assert_eq!(runs.get(), 0);

        // Wrong-tool proof rejected via ledgered entry without probing enabled state.
        let wrong_req = ledger.request_approval("other.tool").unwrap();
        let wrong_proof = ledger.confirm(wrong_req, InputSource::Human).unwrap();
        let err_wrong = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(wrong_proof)),
                &mut ledger,
            )
            .unwrap_err();
        assert_eq!(
            err_wrong,
            FormaError::HitlApprovalRequired {
                tool: String::from("workspace.delete"),
            }
        );

        // Valid proof via invoke_with_ledger while disabled returns InvalidOperation and burns proof.
        let req_disabled = ledger.request_approval("workspace.delete").unwrap();
        let proof_disabled = ledger.confirm(req_disabled, InputSource::Human).unwrap();
        let err_disabled = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(proof_disabled)),
                &mut ledger,
            )
            .unwrap_err();
        assert!(matches!(err_disabled, FormaError::InvalidOperation { .. }));
        assert_eq!(runs.get(), 0);

        // Enable command and invoke with fresh valid proof -> succeeds once.
        enabled_sig.set(true).unwrap();
        let req_ok = ledger.request_approval("workspace.delete").unwrap();
        let proof_ok = ledger.confirm(req_ok, InputSource::Human).unwrap();
        let out = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(proof_ok)),
                &mut ledger,
            )
            .unwrap();
        assert_eq!(out, PayloadValue::Num(1.0));
        assert_eq!(runs.get(), 1);
    }

    #[test]
    fn command_registry_rejects_duplicate_registration_and_unregisters() {
        let g = ReactiveGraph::new();
        let ctx = g.context();
        let id = CommandId::from_name("counter.inc");
        let value = Rc::new(Cell::new(10));
        let mut reg = CommandRegistry::default();

        reg.register(
            CommandSpec {
                id,
                name: String::from("counter.inc"),
                title: String::from("Increment Counter"),
                description: String::from("Adds 5 to counter"),
                input_schema: None,
                category: None,
                shortcut: None,
                risk_tier: RiskTier::ReversibleMutation,
                enabled: None,
                disabled_reason: None,
                supports_undo: false,
            },
            CounterHandler {
                value: value.clone(),
                delta: 5,
            },
        )
        .unwrap();

        // Duplicate registration must fail to protect existing (e.g., Destructive) entries.
        let dup_err = reg
            .register(
                CommandSpec {
                    id,
                    name: String::from("counter.inc"),
                    title: String::from("Fake Overwrite"),
                    description: String::from("Attempt overwrite"),
                    input_schema: None,
                    category: None,
                    shortcut: None,
                    risk_tier: RiskTier::ReadOnly,
                    enabled: None,
                    disabled_reason: None,
                    supports_undo: false,
                },
                CounterHandler {
                    value: value.clone(),
                    delta: 99,
                },
            )
            .unwrap_err();
        assert!(matches!(dup_err, FormaError::InvalidOperation { .. }));

        let out = reg
            .invoke(&id, &ctx, base_ctx(InputSource::Human, None))
            .unwrap();
        assert_eq!(out, PayloadValue::Num(15.0));
        assert_eq!(value.get(), 15);

        assert!(reg.unregister(&id));
        assert!(!reg.unregister(&id));
        assert!(matches!(
            reg.is_enabled(&id, &ctx),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn command_registry_invoke_with_ledger_enforces_single_use_and_preserves_wrong_tool_proof() {
        let g = ReactiveGraph::new();
        let owner = g.owner();
        let enabled_sig = owner.signal(false).unwrap();
        let enabled_memo = owner
            .memo({
                let enabled_sig = enabled_sig.clone();
                move |ctx| enabled_sig.get(ctx)
            })
            .unwrap();

        let id = CommandId::from_name("workspace.delete");
        let mut reg = CommandRegistry::new();
        let runs = Rc::new(Cell::new(0));
        reg.register(
            CommandSpec {
                id,
                name: String::from("workspace.delete"),
                title: String::from("Delete Workspace"),
                description: String::from("Permanently delete workspace"),
                input_schema: None,
                category: Some(String::from("Workspace")),
                shortcut: None,
                risk_tier: RiskTier::Destructive,
                enabled: Some(enabled_memo),
                disabled_reason: None,
                supports_undo: false,
            },
            CounterHandler {
                value: runs.clone(),
                delta: 1,
            },
        )
        .unwrap();

        let ctx = g.context();
        let mut ledger = HitlLedger::new();

        // 1. Missing proof rejected before enabled check; handler never runs.
        let err = reg
            .invoke_with_ledger(&id, &ctx, base_ctx(InputSource::Agent, None), &mut ledger)
            .unwrap_err();
        assert_eq!(
            err,
            FormaError::HitlApprovalRequired {
                tool: String::from("workspace.delete"),
            }
        );
        assert_eq!(runs.get(), 0);

        // 2. Wrong-tool proof rejected BEFORE redeem so the other tool's proof is NOT burned.
        let req_other = ledger.request_approval("other.tool").unwrap();
        let other_proof = ledger.confirm(req_other, InputSource::Human).unwrap();
        let other_serial = other_proof.serial();
        let err_wrong = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(other_proof)),
                &mut ledger,
            )
            .unwrap_err();
        assert_eq!(
            err_wrong,
            FormaError::HitlApprovalRequired {
                tool: String::from("workspace.delete"),
            }
        );
        assert!(
            ledger.is_outstanding(other_serial),
            "wrong-command call must not burn a valid proof issued for another tool"
        );
        assert_eq!(runs.get(), 0);

        // 3. Valid proof redeems even before enabled check (no probing with reusable proof).
        let req_disabled = ledger.request_approval("workspace.delete").unwrap();
        let disabled_proof = ledger.confirm(req_disabled, InputSource::Human).unwrap();
        let disabled_serial = disabled_proof.serial();
        let err_disabled = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(disabled_proof)),
                &mut ledger,
            )
            .unwrap_err();
        assert!(matches!(err_disabled, FormaError::InvalidOperation { .. }));
        assert!(!ledger.is_outstanding(disabled_serial));
        assert_eq!(runs.get(), 0);

        // 4. Enable command: valid proof executes exactly once; forged replay with same serial MUST fail.
        enabled_sig.set(true).unwrap();
        let req = ledger.request_approval("workspace.delete").unwrap();
        let proof = ledger.confirm(req, InputSource::Human).unwrap();
        let proof_serial = proof.serial();
        let out = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(proof)),
                &mut ledger,
            )
            .unwrap();
        assert_eq!(out, PayloadValue::Num(1.0));
        assert_eq!(runs.get(), 1);
        assert!(!ledger.is_outstanding(proof_serial));

        let replayed = HitlApprovalProof::new(
            ledger.ledger_id(),
            proof_serial,
            String::from("workspace.delete"),
        );
        let replay = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(replayed)),
                &mut ledger,
            )
            .unwrap_err();
        assert!(matches!(replay, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(runs.get(), 1);
    }
}
