//! UI 动作注册面:把前端声明的 UI-as-API 行动(`agentAction`)桥接为
//! [`AgentActionDispatcher`](crate::AgentActionDispatcher)(Forma-Rust M4 宿主接线)。
//!
//! 前端(Forma-Rust / Forma-TS)只产出 `Mounted.agent_actions` 元数据;宿主把它们
//! 注册进本注册表,再由 [`AxServer`](crate::AxServer) 的 `forma/invoke_agent_action`
//! 统一分发。`Destructive` 动作在工具面先挂 HITL 审批,不会走到处理器。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use forma_kernel::{FormaError, PayloadValue, RiskTier};

use crate::{AgentActionDispatcher, AgentActionSpec};

/// 动作处理器:接收调用参数,返回执行结果。
pub type ActionHandler = Rc<RefCell<dyn FnMut(&PayloadValue) -> Result<PayloadValue, FormaError>>>;

struct UiAction {
    description: String,
    risk: RiskTier,
    handler: ActionHandler,
}

/// UI-as-API 动作注册表(宿主侧):实现 [`AgentActionDispatcher`]。
#[derive(Default)]
pub struct UiActionRegistry {
    entries: BTreeMap<String, UiAction>,
}

impl UiActionRegistry {
    /// 空注册表。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 注册/替换一个动作(同名替换处理器,与前端"更新期重建"语义一致)。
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
        self.entries.insert(
            name,
            UiAction {
                description: description.into(),
                risk,
                handler,
            },
        );
        Ok(())
    }

    /// 注销一个动作(前端更新时移除旧声明)。
    pub fn unregister(&mut self, name: &str) {
        self.entries.remove(name);
    }

    /// 已注册动作数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 宿主视角动作清单(`(name, description, risk)`),用于生成 MCP 工具目录文档。
    #[must_use]
    pub fn catalog(&self) -> Vec<(String, String, RiskTier)> {
        self.entries
            .iter()
            .map(|(name, action)| (name.clone(), action.description.clone(), action.risk))
            .collect()
    }
}

impl AgentActionDispatcher for UiActionRegistry {
    fn describe(&self, action: &str) -> Option<AgentActionSpec> {
        self.entries.get(action).map(|entry| AgentActionSpec {
            action: action.into(),
            risk: entry.risk,
        })
    }

    fn invoke(&mut self, action: &str, payload: &PayloadValue) -> Result<PayloadValue, FormaError> {
        let entry = self
            .entries
            .get(action)
            .ok_or_else(|| denied(format!("action `{action}` is not registered")))?;
        // 契约:Destructive 由工具面先挂 HITL;直接调用视为缺审批凭据。
        if entry.risk.requires_hitl() {
            return Err(FormaError::HitlApprovalRequired {
                tool: action.into(),
            });
        }
        (entry.handler.borrow_mut())(payload)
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
}
