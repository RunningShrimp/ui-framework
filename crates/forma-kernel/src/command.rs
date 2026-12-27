//! 统一命令注册表与单源投影(Wave 11A L0 基元,SPEC-V2-01 §3.3.1 / SPEC-V2-05)。
//!
//! 将键盘快捷键元数据([`KeyChord`])与 Agent 工具([`AgentToolSpec`])收敛到
//! 单一 [`CommandRegistry`] 真相源;
//! `RiskTier::Destructive` 在 [`CommandRegistry::invoke`] 中无条件先于 `enabled` 校验
//! 执行 HITL 闸门,避免未授权调用探测禁用状态。
//!
//! 仅依赖 `core` + `alloc`,零外部依赖,公共 API 不返回借用生命周期。

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::error::FormaError;
use crate::events::{InputSource, Key};
use crate::extension::{
    AgentToolSpec, HitlApprovalProof, PayloadValue, RiskTier, require_hitl_approval,
};
use crate::hitl::HitlLedger;
use crate::id::NodeId;
use crate::reactive::{Memo, ReactiveContext};

/// FNV-1a 64-bit 偏移基数。
const FNV1A_64_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64-bit 质数。
const FNV1A_64_PRIME: u64 = 0x0100_0000_01b3;

/// 稳定命令标识(由命令名经 FNV-1a 64-bit 确定性派生,`Copy` 值句柄)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CommandId(pub u64);

impl CommandId {
    /// 通过 FNV-1a 64-bit 哈希由命令名构造确定性 [`CommandId`]。
    #[must_use]
    pub const fn from_name(name: &str) -> Self {
        let bytes = name.as_bytes();
        let mut hash = FNV1A_64_OFFSET_BASIS;
        let mut i = 0;
        while i < bytes.len() {
            hash ^= bytes[i] as u64;
            hash = hash.wrapping_mul(FNV1A_64_PRIME);
            i += 1;
        }
        Self(hash)
    }

    /// 返回底层原始 `u64` 哈希值。
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// 平台无关快捷键组合(`primary` 对应 macOS Cmd / 其他平台 Ctrl)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct KeyChord {
    /// 主修饰键(macOS Cmd / Windows・Linux Ctrl)。
    pub primary: bool,
    /// Shift 修饰键。
    pub shift: bool,
    /// Alt/Option 修饰键。
    pub alt: bool,
    /// 目标键位。
    pub key: Key,
}

/// 命令注册元数据规格(菜单、面板、快捷键与 Agent 工具的单一真相源)。
#[derive(Clone)]
pub struct CommandSpec {
    /// 稳定命令标识。
    pub id: CommandId,
    /// 机器可读唯一命令名(例如 `"file.save"`)。
    pub name: String,
    /// 人类可读标题。
    pub title: String,
    /// 命令描述(用于 Agent 工具 Schema 等)。
    pub description: String,
    /// 可选 JSON Schema 文本(`None` 时投影为 `"{}"`)。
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
#[derive(Clone, Debug, PartialEq)]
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

/// 统一命令注册表:集中管理命令元数据、HITL 闸门与 Agent 工具投影。
pub struct CommandRegistry {
    entries: BTreeMap<CommandId, CommandEntry>,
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
            entries: BTreeMap::new(),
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
        if self.entries.contains_key(&spec.id) {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "command '{}' (id={}) already registered",
                    spec.name, spec.id.0
                ),
            });
        }
        let id = spec.id;
        self.entries.insert(
            id,
            CommandEntry {
                spec,
                handler: Box::new(handler),
            },
        );
        self.order.push(id);
        Ok(())
    }

    /// 注销指定命令并清理其在投影顺序中的记录。
    pub fn unregister(&mut self, id: &CommandId) -> bool {
        if self.entries.remove(id).is_none() {
            return false;
        }
        self.order.retain(|existing| existing != id);
        true
    }

    /// 查询命令当前是否可用。
    pub fn is_enabled(&self, id: &CommandId, ctx: &ReactiveContext) -> Result<bool, FormaError> {
        let entry = self
            .entries
            .get(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("command id={} not found", id.0),
            })?;
        match &entry.spec.enabled {
            Some(memo) => memo.get(ctx),
            None => Ok(true),
        }
    }

    /// 调用指定命令(**不含**一次性台账核销)。
    ///
    /// **安全提示**:生产调用方(尤其是处理 [`RiskTier::Destructive`] 命令或
    /// Agent/MCP 工具的宿主)应优先使用 [`CommandRegistry::invoke_with_ledger`],
    /// 避免绕过 [`HitlLedger::redeem`] 的一次性证明核销与重放防护。
    ///
    /// 校验顺序:查找条目 → `RiskTier::Destructive` 无条件执行 HITL 审批校验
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
        let entry = self
            .entries
            .get_mut(id)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("command id={} not found", id.0),
            })?;

        // 必须在读取 enabled 之前执行,避免未授权 Agent 通过错误差异推断命令状态。
        require_hitl_approval(
            entry.spec.risk_tier,
            &entry.spec.name,
            cmd_ctx.approval.as_ref(),
        )?;

        if entry.spec.risk_tier == RiskTier::Destructive
            && let Some(ledger) = ledger
        {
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

    /// 投影为只读 Agent 工具规格列表(按注册顺序)。
    #[must_use]
    pub fn project_agent_tools(&self) -> Vec<AgentToolSpec> {
        self.order
            .iter()
            .filter_map(|id| self.entries.get(id))
            .map(|entry| AgentToolSpec {
                name: entry.spec.name.clone(),
                description: entry.spec.description.clone(),
                input_schema: entry
                    .spec
                    .input_schema
                    .clone()
                    .unwrap_or_else(|| String::from("{}")),
                risk_tier: entry.spec.risk_tier,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use alloc::rc::Rc;
    use alloc::string::String;
    use core::cell::Cell;

    use super::*;
    use crate::reactive::ReactiveGraph;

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
    fn command_id_from_name_is_deterministic_fnv1a() {
        let a1 = CommandId::from_name("file.save");
        let a2 = CommandId::from_name("file.save");
        let b = CommandId::from_name("file.open");
        assert_eq!(a1, a2);
        assert_eq!(a1.raw(), a2.raw());
        assert_ne!(a1, b);
        assert_eq!(CommandId::from_name("").raw(), 0xcbf2_9ce4_8422_2325);
    }

    #[test]
    fn command_registry_projects_single_source_and_tracks_enabled_memo() {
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

        let tools = reg.project_agent_tools();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "file.save");
        assert_eq!(tools[0].description, "Save the active document");
        assert_eq!(tools[0].risk_tier, RiskTier::ReversibleMutation);
        assert_eq!(tools[0].input_schema, r#"{"type":"object"}"#);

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

        // Issue valid proof via HitlLedger for the wrong tool -> still rejected.
        let mut ledger = HitlLedger::new();
        let wrong_req = ledger.request_approval("other.tool").unwrap();
        let wrong_proof = ledger.confirm(wrong_req, InputSource::Human).unwrap();
        let err_wrong = reg
            .invoke(&id, &ctx, base_ctx(InputSource::Agent, Some(wrong_proof)))
            .unwrap_err();
        assert_eq!(
            err_wrong,
            FormaError::HitlApprovalRequired {
                tool: String::from("workspace.delete"),
            }
        );

        // Issue valid proof for workspace.delete while disabled -> now leaks InvalidOperation.
        let req = ledger.request_approval("workspace.delete").unwrap();
        let proof = ledger.confirm(req, InputSource::Human).unwrap();
        let err_disabled = reg
            .invoke(&id, &ctx, base_ctx(InputSource::Agent, Some(proof.clone())))
            .unwrap_err();
        assert!(matches!(err_disabled, FormaError::InvalidOperation { .. }));
        assert_eq!(runs.get(), 0);

        // Enable command and invoke with valid proof -> succeeds.
        enabled_sig.set(true).unwrap();
        let out = reg
            .invoke(&id, &ctx, base_ctx(InputSource::Agent, Some(proof)))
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
        assert!(reg.project_agent_tools().is_empty());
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
        let err_wrong = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(other_proof.clone())),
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
            ledger.is_outstanding(other_proof.serial()),
            "wrong-command call must not burn a valid proof issued for another tool"
        );
        assert_eq!(runs.get(), 0);

        // 3. Valid proof redeems even before enabled check (no probing with reusable proof).
        let req_disabled = ledger.request_approval("workspace.delete").unwrap();
        let disabled_proof = ledger.confirm(req_disabled, InputSource::Human).unwrap();
        let err_disabled = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(disabled_proof.clone())),
                &mut ledger,
            )
            .unwrap_err();
        assert!(matches!(err_disabled, FormaError::InvalidOperation { .. }));
        assert!(!ledger.is_outstanding(disabled_proof.serial()));
        assert_eq!(runs.get(), 0);

        // 4. Enable command: valid proof executes exactly once; replay MUST fail.
        enabled_sig.set(true).unwrap();
        let req = ledger.request_approval("workspace.delete").unwrap();
        let proof = ledger.confirm(req, InputSource::Human).unwrap();
        let out = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(proof.clone())),
                &mut ledger,
            )
            .unwrap();
        assert_eq!(out, PayloadValue::Num(1.0));
        assert_eq!(runs.get(), 1);
        assert!(!ledger.is_outstanding(proof.serial()));

        let replay = reg
            .invoke_with_ledger(
                &id,
                &ctx,
                base_ctx(InputSource::Agent, Some(proof)),
                &mut ledger,
            )
            .unwrap_err();
        assert!(matches!(replay, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(runs.get(), 1);
    }
}
