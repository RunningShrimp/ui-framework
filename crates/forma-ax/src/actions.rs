//! UI 动作注册面:把前端声明的 UI-as-API 行动(`agentAction`)桥接为
//! [`AgentActionDispatcher`](crate::AgentActionDispatcher)(Forma-Rust M4 宿主接线)。
//!
//! 前端(Forma-Rust / Forma-TS)只产出 `Mounted.agent_actions` 元数据;宿主把它们
//! 注册进本注册表,再由 [`AxServer`](crate::AxServer) 的 `forma/invoke_agent_action`
//! 统一分发。`Destructive` 动作在工具面先挂 HITL 审批,不会走到处理器。

use std::cell::RefCell;
use std::rc::Rc;

use forma_kernel::command::{
    CommandContext, CommandHandler, CommandId, CommandOutcome, CommandRegistry, CommandSpec,
};
use forma_kernel::{
    FormaError, HitlApprovalProof, HitlLedger, InputSource, PayloadValue, ReactiveGraph, RiskTier,
};

use crate::{AgentActionDispatcher, AgentActionSpec};

/// 动作处理器:接收调用参数,返回执行结果。
pub type ActionHandler = Rc<RefCell<dyn FnMut(&PayloadValue) -> Result<PayloadValue, FormaError>>>;

struct ClosureCommandHandler(ActionHandler);

impl CommandHandler for ClosureCommandHandler {
    fn execute(&mut self, ctx: &CommandContext) -> Result<CommandOutcome, FormaError> {
        let out = (self.0.borrow_mut())(&ctx.payload)?;
        Ok(CommandOutcome::Done(out))
    }
}

/// UI-as-API 动作注册表(宿主侧):以 [`CommandRegistry`] 为单一真相源,
/// 实现 [`AgentActionDispatcher`]。
pub struct UiActionRegistry {
    registry: CommandRegistry,
    rgraph: ReactiveGraph,
}

impl Default for UiActionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl UiActionRegistry {
    /// 空注册表。
    #[must_use]
    pub fn new() -> Self {
        Self {
            registry: CommandRegistry::new(),
            rgraph: ReactiveGraph::new(),
        }
    }

    /// 包装既有 [`CommandRegistry`],直接复用同一命令注册表而无需重复注册。
    ///
    /// 若命令附带响应式 `enabled` 备忘,请确保与调用图匹配。
    #[must_use]
    pub fn from_commands(commands: CommandRegistry) -> Self {
        Self {
            registry: commands,
            rgraph: ReactiveGraph::new(),
        }
    }

    /// 返回底层 [`CommandRegistry`] 只读引用(供多协议投影共享)。
    #[must_use]
    pub fn commands(&self) -> &CommandRegistry {
        &self.registry
    }

    /// 注册/替换一个动作(同名先注销再注册,与前端"更新期重建"语义一致)。
    ///
    /// # Errors
    /// 名称为空 → [`FormaError::CapabilityDenied`]。
    pub fn register(
        &mut self,
        name: impl Into<String>,
        description: impl Into<String>,
        risk: RiskTier,
        handler: ActionHandler,
    ) -> Result<(), FormaError> {
        let name = name.into();
        if name.is_empty() {
            return Err(denied("action name must not be empty"));
        }
        let id = CommandId::from_name(&name);
        // Preserves duplicate-register replace semantics over CommandRegistry's insert-once guard.
        self.registry.unregister(&id);
        let spec = CommandSpec {
            id,
            title: name.clone(),
            name,
            description: description.into(),
            input_schema: None,
            category: None,
            shortcut: None,
            risk_tier: risk,
            enabled: None,
            disabled_reason: None,
            supports_undo: false,
        };
        self.registry.register(spec, ClosureCommandHandler(handler))
    }

    /// 注销一个动作(前端更新时移除旧声明)。
    pub fn unregister(&mut self, name: &str) {
        self.registry.unregister(&CommandId::from_name(name));
    }

    /// 已注册动作数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.registry.project_agent_tools().len()
    }

    /// 是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.registry.project_agent_tools().is_empty()
    }

    /// 宿主视角动作清单(`(name, description, risk)`),用于生成 MCP 工具目录文档。
    #[must_use]
    pub fn catalog(&self) -> Vec<(String, String, RiskTier)> {
        self.registry
            .project_agent_tools()
            .into_iter()
            .map(|tool| (tool.name, tool.description, tool.risk_tier))
            .collect()
    }

    /// 带可选一次性 HITL 审批证明调用动作;对 [`RiskTier::Destructive`] 强制经
    /// [`HitlLedger::redeem`] 核销(防重放)。
    ///
    /// # Errors
    /// - 动作未注册 → [`FormaError::CapabilityDenied`]
    /// - 破坏性动作缺少/重放/工具不匹配的证明 → [`FormaError::HitlApprovalRequired`]
    /// - 处理器执行失败 → 原样返回 [`FormaError`]
    pub fn invoke_with_proof(
        &mut self,
        action: &str,
        payload: &PayloadValue,
        proof: Option<HitlApprovalProof>,
        ledger: &mut HitlLedger,
    ) -> Result<PayloadValue, FormaError> {
        if !self.contains_action(action) {
            return Err(denied(format!("action `{action}` is not registered")));
        }
        let id = CommandId::from_name(action);
        let rctx = self.rgraph.context();
        let cmd_ctx = CommandContext {
            source: InputSource::Agent,
            approval: proof,
            payload: payload.clone(),
            target_node: None,
        };
        self.registry
            .invoke_with_ledger(&id, &rctx, cmd_ctx, ledger)
    }

    fn contains_action(&self, action: &str) -> bool {
        self.registry
            .project_agent_tools()
            .iter()
            .any(|tool| tool.name == action)
    }
}

impl AgentActionDispatcher for UiActionRegistry {
    fn describe(&self, action: &str) -> Option<AgentActionSpec> {
        self.registry
            .project_agent_tools()
            .into_iter()
            .find(|tool| tool.name == action)
            .map(|tool| AgentActionSpec {
                action: tool.name,
                risk: tool.risk_tier,
            })
    }

    fn invoke(&mut self, action: &str, payload: &PayloadValue) -> Result<PayloadValue, FormaError> {
        if !self.contains_action(action) {
            return Err(denied(format!("action `{action}` is not registered")));
        }
        let id = CommandId::from_name(action);
        let rctx = self.rgraph.context();
        let cmd_ctx = CommandContext {
            source: InputSource::Agent,
            approval: None,
            payload: payload.clone(),
            target_node: None,
        };
        // CommandRegistry::invoke unconditionally enforces HITL before enabled/handler execution.
        self.registry.invoke(&id, &rctx, cmd_ctx)
    }
}

fn denied(reason: impl Into<String>) -> FormaError {
    FormaError::CapabilityDenied {
        extension: "forma-ui".into(),
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::cell::Cell;

    use super::*;

    fn handler_incrementing(counter: Rc<Cell<u32>>) -> ActionHandler {
        Rc::new(RefCell::new(move |_payload: &PayloadValue| {
            counter.set(counter.get() + 1);
            Ok(PayloadValue::Num(f64::from(counter.get())))
        }))
    }

    #[test]
    fn register_then_describe_reports_name_and_risk() {
        let counter = Rc::new(Cell::new(0));
        let mut registry = UiActionRegistry::new();
        registry
            .register(
                "increment",
                "add one",
                RiskTier::ReversibleMutation,
                handler_incrementing(counter),
            )
            .unwrap();
        let spec = registry.describe("increment").unwrap();
        assert_eq!(spec.action, "increment");
        assert_eq!(spec.risk, RiskTier::ReversibleMutation);
        assert_eq!(registry.len(), 1);
    }

    #[test]
    fn invoke_runs_handler_and_returns_value() {
        let counter = Rc::new(Cell::new(0));
        let mut registry = UiActionRegistry::new();
        registry
            .register(
                "increment",
                "add one",
                RiskTier::ReversibleMutation,
                handler_incrementing(counter.clone()),
            )
            .unwrap();
        let out = registry.invoke("increment", &PayloadValue::Null).unwrap();
        assert_eq!(out, PayloadValue::Num(1.0));
        assert_eq!(counter.get(), 1);
    }

    #[test]
    fn duplicate_register_replaces_handler() {
        let first = Rc::new(Cell::new(0));
        let second = Rc::new(Cell::new(0));
        let mut registry = UiActionRegistry::new();
        registry
            .register(
                "act",
                "v1",
                RiskTier::ReadOnly,
                handler_incrementing(first.clone()),
            )
            .unwrap();
        registry
            .register(
                "act",
                "v2",
                RiskTier::ReadOnly,
                handler_incrementing(second.clone()),
            )
            .unwrap();
        registry.invoke("act", &PayloadValue::Null).unwrap();
        assert_eq!(first.get(), 0);
        assert_eq!(second.get(), 1);
        let catalog = registry.catalog();
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].1, "v2");
    }

    #[test]
    fn destructive_invoke_is_refused_without_hitl() {
        let counter = Rc::new(Cell::new(0));
        let mut registry = UiActionRegistry::new();
        registry
            .register(
                "wipe",
                "destructive",
                RiskTier::Destructive,
                handler_incrementing(counter.clone()),
            )
            .unwrap();
        let err = registry.invoke("wipe", &PayloadValue::Null).unwrap_err();
        assert_eq!(
            err,
            FormaError::HitlApprovalRequired {
                tool: "wipe".into()
            }
        );
        assert_eq!(counter.get(), 0);
    }

    #[test]
    fn unregistered_action_is_unknown() {
        let registry = UiActionRegistry::new();
        assert!(registry.describe("nope").is_none());
        let mut registry = registry;
        assert!(registry.invoke("nope", &PayloadValue::Null).is_err());
    }

    #[test]
    fn empty_name_is_denied() {
        let mut registry = UiActionRegistry::new();
        let err = registry
            .register(
                "",
                "x",
                RiskTier::ReadOnly,
                handler_incrementing(Rc::new(Cell::new(0))),
            )
            .unwrap_err();
        assert_eq!(
            err,
            FormaError::CapabilityDenied {
                extension: "forma-ui".into(),
                reason: "action name must not be empty".into()
            }
        );
    }

    #[test]
    fn destructive_invoke_with_proof_redeems_hitl_ledger_once() {
        use forma_kernel::{HitlLedger, InputSource};

        let counter = Rc::new(Cell::new(0));
        let mut registry = UiActionRegistry::new();
        registry
            .register(
                "wipe",
                "destructive wipe",
                RiskTier::Destructive,
                handler_incrementing(counter.clone()),
            )
            .unwrap();
        let mut ledger = HitlLedger::new();

        // Missing proof is rejected and handler does not run.
        let err = registry
            .invoke_with_proof("wipe", &PayloadValue::Null, None, &mut ledger)
            .unwrap_err();
        assert_eq!(
            err,
            FormaError::HitlApprovalRequired {
                tool: "wipe".into()
            }
        );
        assert_eq!(counter.get(), 0);

        // Valid human-confirmed proof executes exactly once.
        let req = ledger.request_approval("wipe").unwrap();
        let proof = ledger.confirm(req, InputSource::Human).unwrap();
        let out = registry
            .invoke_with_proof(
                "wipe",
                &PayloadValue::Null,
                Some(proof.clone()),
                &mut ledger,
            )
            .unwrap();
        assert_eq!(out, PayloadValue::Num(1.0));
        assert_eq!(counter.get(), 1);
        assert!(!ledger.is_outstanding(proof.serial()));

        // Replaying the same proof fails.
        let replay = registry
            .invoke_with_proof("wipe", &PayloadValue::Null, Some(proof), &mut ledger)
            .unwrap_err();
        assert!(matches!(replay, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(counter.get(), 1);
    }

    #[test]
    fn from_commands_projects_and_dispatches_shared_registry() {
        use forma_kernel::command::{
            CommandContext, CommandHandler, CommandId, CommandOutcome, CommandRegistry, CommandSpec,
        };

        struct PingHandler;

        impl CommandHandler for PingHandler {
            fn execute(&mut self, _ctx: &CommandContext) -> Result<CommandOutcome, FormaError> {
                Ok(CommandOutcome::Done(PayloadValue::Str("pong".into())))
            }
        }

        let mut commands = CommandRegistry::new();
        commands
            .register(
                CommandSpec {
                    id: CommandId::from_name("ping"),
                    name: "ping".into(),
                    title: "Ping".into(),
                    description: "Health ping".into(),
                    input_schema: None,
                    category: None,
                    shortcut: None,
                    risk_tier: RiskTier::ReadOnly,
                    enabled: None,
                    disabled_reason: None,
                    supports_undo: false,
                },
                PingHandler,
            )
            .unwrap();

        let mut registry = UiActionRegistry::from_commands(commands);
        let spec = registry.describe("ping").unwrap();
        assert_eq!(spec.action, "ping");
        assert_eq!(spec.risk, RiskTier::ReadOnly);

        let catalog = registry.catalog();
        assert_eq!(
            catalog,
            vec![("ping".into(), "Health ping".into(), RiskTier::ReadOnly)]
        );
        assert_eq!(
            registry.commands().project_agent_tools().len(),
            1,
            "shared CommandRegistry must be exposed"
        );

        let out = registry.invoke("ping", &PayloadValue::Null).unwrap();
        assert_eq!(out, PayloadValue::Str("pong".into()));
    }
}
