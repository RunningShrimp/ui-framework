//! 扩展注册表:注册 + 版本兼容检查 + CapabilityToken 校验 + Trait 对象分发
//! (core-engine §2.2-5;受控服务与 AI 工具的统一挂载点)。
//!
//! 沙箱边界(最小权限,§5.1/§5.2):
//! - 注册期:清单版本必须可解析、内核 ABI 兼容要求按「同主版本 + minor 不超前」
//!   校验、重名拒绝、`on_register` 失败不落表;
//! - 运行期:受控调用必须出示注册时签发的 [`CapabilityToken`](`grant_id` 与
//!   签发刻度双匹配),ACL 按 `manifest.capabilities` 白名单放行。
//!
//! 偏差注记(红线 4):查询一律返回 Clone 值,不返回借用生命周期;
//! `ServicePlugin::invoke` 的 op 级能力覆盖由插件实现自证(契约注释),注册表
//! 只强制令牌身份与存在性。

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::FormaError;
use crate::determinism::CheckpointId;
use crate::extension::{
    AgentToolCall, AgentToolProvider, AgentToolResult, CapabilityToken, ExtensionManifest,
    HitlApprovalProof, PluginRegisterContext, RiskTier, ServicePlugin, require_hitl_approval,
};
use crate::transaction::{TransactionHandle, TransactionLog, TransactionRecord};

/// 内核 ABI 版本(扩展声明的兼容要求按同主版本 + minor 不超前校验)。
pub const KERNEL_ABI: Version = Version {
    major: 1,
    minor: 0,
    patch: 0,
};

/// 语义版本(`Copy`;零依赖手写解析,不引 semver crate)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    /// 主版本(不兼容变更递增)。
    pub major: u32,
    /// 次版本(向后兼容新增)。
    pub minor: u32,
    /// 修订号。
    pub patch: u32,
}

impl Version {
    /// 解析 `major.minor.patch`;段数或数字非法返回 `None`。
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        let mut parts = s.split('.');
        let major = parts.next()?.parse::<u32>().ok()?;
        let minor = parts.next()?.parse::<u32>().ok()?;
        let patch = parts.next()?.parse::<u32>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    /// 自身(提供方)是否满足 `required`(需求方):同主版本且需求 minor 不超前。
    #[must_use]
    pub const fn is_compatible_with(&self, required: &Self) -> bool {
        self.major == required.major && required.minor <= self.minor
    }
}

/// 注册表条目(含 Trait 对象;不对外导出,查询走 Clone 访问器)。
struct RegistryEntry {
    manifest: ExtensionManifest,
    token: CapabilityToken,
    plugin: Rc<RefCell<dyn ServicePlugin>>,
    tools: Option<Rc<RefCell<dyn AgentToolProvider>>>,
}

/// 扩展注册表(core-engine §2.2-5)。
///
/// 同时持有 [`TransactionLog`](crate::transaction::TransactionLog):
/// `ReversibleMutation` 工具调用在执行前自动开立事务(§6.3-3),全内核单一
/// 虚拟时钟保证审计刻度与检查点链一致。
pub struct ExtensionRegistry {
    entries: BTreeMap<String, RegistryEntry>,
    log: TransactionLog,
    next_grant: u64,
}

impl ExtensionRegistry {
    /// 从指定虚拟刻度起步(回放注入起点)。
    #[must_use]
    pub fn new(start_ns: u64) -> Self {
        Self {
            entries: BTreeMap::new(),
            log: TransactionLog::new(start_ns),
            next_grant: 0,
        }
    }

    /// 当前虚拟刻度(纳秒)。
    #[must_use]
    pub fn tick_ns(&self) -> u64 {
        self.log.tick_ns()
    }

    /// 事务日志全部记录快照(红线 4:Clone 值,不返回借用)。
    #[must_use]
    pub fn transaction_records(&self) -> Vec<TransactionRecord> {
        self.log.records()
    }

    /// 撤销横幅候选检查点(旧→新序)。
    #[must_use]
    pub fn undoable_checkpoints(&self) -> Vec<CheckpointId> {
        self.log.undoable_checkpoints()
    }

    /// 注册扩展:校验版本语义与 ABI 兼容、重名与 `on_register` 结果,通过后
    /// 签发 [`CapabilityToken`]。`tools` 为可选项(仅工具型扩展提供)。
    pub fn register(
        &mut self,
        plugin: Rc<RefCell<dyn ServicePlugin>>,
        tools: Option<Rc<RefCell<dyn AgentToolProvider>>>,
        required_kernel: &Version,
    ) -> Result<CapabilityToken, FormaError> {
        let manifest = plugin.borrow().manifest();
        let name = manifest.name.clone();

        // 清单版本必须可解析;ABI 兼容按扩展声明的要求校验。
        // 扩展自身版本号(manifest.version)仅要求良构,不参与兼容判定。
        if Version::parse(&manifest.version).is_none() {
            return Err(denied(&name, "malformed version string"));
        }
        if !KERNEL_ABI.is_compatible_with(required_kernel) {
            return Err(denied(
                &name,
                &format!(
                    "kernel abi {KERNEL_ABI:?} incompatible with required {required_kernel:?}"
                ),
            ));
        }
        if self.entries.contains_key(&name) {
            return Err(denied(&name, "duplicate extension name"));
        }

        let ctx = PluginRegisterContext {
            registry_size: self.entries.len() as u32,
        };
        plugin
            .borrow_mut()
            .on_register(&ctx)
            .map_err(|err| FormaError::CapabilityDenied {
                extension: name.clone(),
                reason: format!("on_register failed: {err}"),
            })?;

        let token = CapabilityToken {
            grant_id: self.next_grant,
            issued_tick_ns: self.log.tick_ns(),
        };
        self.next_grant += 1;
        self.entries.insert(
            name,
            RegistryEntry {
                manifest,
                token,
                plugin,
                tools,
            },
        );
        Ok(token)
    }

    /// 扩展清单快照。
    #[must_use]
    pub fn manifest_of(&self, name: &str) -> Option<ExtensionManifest> {
        self.entries.get(name).map(|e| e.manifest.clone())
    }

    /// 扩展的注册时令牌(供调用方保存后出示)。
    pub fn capability_token_of(&self, name: &str) -> Result<CapabilityToken, FormaError> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| denied(name, "not registered"))?;
        Ok(entry.token)
    }

    /// ACL 校验:`cap` 必须出现在扩展清单 capabilities 白名单中(§5.2)。
    pub fn check_capability(&self, name: &str, cap: &str) -> Result<(), FormaError> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| denied(name, "not registered"))?;
        if entry.manifest.capabilities.iter().any(|c| c == cap) {
            Ok(())
        } else {
            Err(denied(name, &format!("capability '{cap}' not granted")))
        }
    }

    /// 令牌身份校验:`grant_id` 与签发刻度双匹配,防伪造/转用(§5.1)。
    pub fn validate_token(&self, name: &str, cap: &CapabilityToken) -> Result<(), FormaError> {
        let entry = self
            .entries
            .get(name)
            .ok_or_else(|| denied(name, "not registered"))?;
        if entry.token.grant_id != cap.grant_id || entry.token.issued_tick_ns != cap.issued_tick_ns
        {
            return Err(denied(name, "capability token mismatch"));
        }
        Ok(())
    }

    /// 受控服务调用:校验令牌身份后分发给扩展插件(§2.2-5 Trait 对象分发)。
    pub fn invoke_service(
        &mut self,
        name: &str,
        cap: &CapabilityToken,
        op: &str,
        payload: crate::extension::PayloadValue,
    ) -> Result<crate::extension::PayloadValue, FormaError> {
        self.validate_token(name, cap)?;
        let plugin = {
            let entry = self
                .entries
                .get(name)
                .ok_or_else(|| denied(name, "not registered"))?;
            entry.plugin.clone()
        };
        plugin.borrow().invoke(cap, op, payload)
    }

    /// 受控工具执行(§5.2/§6.3):风险分级查表 → HITL 强制闸 →
    /// `ReversibleMutation` 自动开立事务并在成功后提交、失败后回滚标记。
    ///
    /// 返回值不含检查点;调用方经 [`Self::transaction_records`] /
    /// [`Self::undoable_checkpoints`] 查账(撤销横幅数据源)。
    pub fn execute_tool(
        &mut self,
        name: &str,
        call: &AgentToolCall,
        approval: Option<&HitlApprovalProof>,
    ) -> Result<AgentToolResult, FormaError> {
        let provider = {
            let entry = self
                .entries
                .get(name)
                .ok_or_else(|| denied(name, "not registered"))?;
            entry
                .tools
                .as_ref()
                .ok_or_else(|| denied(name, "no tool provider registered"))?
                .clone()
        };

        let spec = {
            let tools = provider.borrow().list_tools();
            tools
                .iter()
                .find(|t| t.name == call.tool)
                .cloned()
                .ok_or_else(|| denied(name, &format!("unknown tool '{}'", call.tool)))?
        };
        require_hitl_approval(spec.risk_tier, &spec.name, approval)?;

        if spec.risk_tier == RiskTier::ReversibleMutation {
            let handle: TransactionHandle = self.log.begin_reversible(name, &spec.name)?;
            let outcome = provider.borrow().execute_tool(call, approval.cloned());
            match outcome {
                Ok(result) => {
                    self.log.commit(handle)?;
                    Ok(result)
                }
                Err(err) => {
                    self.log.rollback(handle)?;
                    Err(err)
                }
            }
        } else {
            provider.borrow().execute_tool(call, approval.cloned())
        }
    }
}

/// 沙箱拒绝错误的统一构造点(单一变体,reason 表达具体闸门)。
fn denied(extension: &str, reason: &str) -> FormaError {
    FormaError::CapabilityDenied {
        extension: String::from(extension),
        reason: String::from(reason),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use alloc::vec;

    use crate::extension::{AgentToolSpec, PayloadValue};
    use crate::transaction::TxState;

    use super::*;

    fn manifest(name: &str, version: &str, capabilities: &[&str]) -> ExtensionManifest {
        ExtensionManifest {
            name: String::from(name),
            version: String::from(version),
            capabilities: capabilities.iter().map(|c| String::from(*c)).collect(),
        }
    }

    struct StubPlugin {
        manifest: ExtensionManifest,
        fail_register: bool,
    }

    impl ServicePlugin for StubPlugin {
        fn manifest(&self) -> ExtensionManifest {
            self.manifest.clone()
        }

        fn on_register(&mut self, _ctx: &PluginRegisterContext) -> Result<(), FormaError> {
            if self.fail_register {
                Err(FormaError::ReactiveComputeFailed)
            } else {
                Ok(())
            }
        }

        fn invoke(
            &self,
            _cap: &CapabilityToken,
            _op: &str,
            payload: PayloadValue,
        ) -> Result<PayloadValue, FormaError> {
            Ok(payload)
        }
    }

    struct StubTools {
        specs: Vec<AgentToolSpec>,
        fail: bool,
    }

    impl AgentToolProvider for StubTools {
        fn list_tools(&self) -> Vec<AgentToolSpec> {
            self.specs.clone()
        }

        fn execute_tool(
            &self,
            call: &AgentToolCall,
            _approval: Option<HitlApprovalProof>,
        ) -> Result<AgentToolResult, FormaError> {
            if self.fail {
                Err(FormaError::ReactiveComputeFailed)
            } else {
                Ok(AgentToolResult {
                    output: call.payload.clone(),
                })
            }
        }
    }

    fn plugin(name: &str, version: &str) -> Rc<RefCell<dyn ServicePlugin>> {
        Rc::new(RefCell::new(StubPlugin {
            manifest: manifest(name, version, &[]),
            fail_register: false,
        }))
    }

    fn tool_spec(name: &str, risk: RiskTier) -> AgentToolSpec {
        AgentToolSpec {
            name: String::from(name),
            description: String::from("stub"),
            input_schema: String::from("{}"),
            risk_tier: risk,
        }
    }

    fn tools(specs: Vec<AgentToolSpec>, fail: bool) -> Rc<RefCell<dyn AgentToolProvider>> {
        Rc::new(RefCell::new(StubTools { specs, fail }))
    }

    #[test]
    fn register_issues_distinct_grant_tokens() {
        let mut registry = ExtensionRegistry::new(0);
        let token_a = registry
            .register(plugin("a", "1.0.0"), None, &KERNEL_ABI)
            .unwrap();
        let token_b = registry
            .register(plugin("b", "1.2.0"), None, &KERNEL_ABI)
            .unwrap();

        assert_ne!(token_a.grant_id, token_b.grant_id);
        assert_eq!(token_a.issued_tick_ns, 0);
    }

    #[test]
    fn duplicate_name_is_rejected_and_original_entry_kept() {
        let mut registry = ExtensionRegistry::new(0);
        registry
            .register(plugin("a", "1.0.0"), None, &KERNEL_ABI)
            .unwrap();

        let err = registry
            .register(plugin("a", "1.1.0"), None, &KERNEL_ABI)
            .expect_err("重名必须被拒绝");
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
        assert_eq!(registry.manifest_of("a").unwrap().version, "1.0.0");
    }

    #[test]
    fn malformed_version_is_rejected() {
        let mut registry = ExtensionRegistry::new(0);
        let err = registry
            .register(plugin("a", "1.x"), None, &KERNEL_ABI)
            .expect_err("非法版本串必须被拒绝");
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
        assert!(registry.manifest_of("a").is_none());
    }

    #[test]
    fn incompatible_kernel_requirement_is_rejected() {
        let mut registry = ExtensionRegistry::new(0);
        let required = Version {
            major: 2,
            minor: 0,
            patch: 0,
        };
        let err = registry
            .register(plugin("a", "1.0.0"), None, &required)
            .expect_err("跨主版本要求必须被拒绝");
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
    }

    #[test]
    fn failed_on_register_does_not_insert_entry() {
        let mut registry = ExtensionRegistry::new(0);
        let failing = Rc::new(RefCell::new(StubPlugin {
            manifest: manifest("a", "1.0.0", &[]),
            fail_register: true,
        }));
        let err = registry
            .register(failing, None, &KERNEL_ABI)
            .expect_err("on_register 失败必须被拒绝");
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
        assert!(registry.manifest_of("a").is_none());
    }

    #[test]
    fn foreign_token_is_rejected_by_sandbox() {
        let mut registry = ExtensionRegistry::new(0);
        registry
            .register(plugin("a", "1.0.0"), None, &KERNEL_ABI)
            .unwrap();
        let token_b = registry
            .register(plugin("b", "1.0.0"), None, &KERNEL_ABI)
            .unwrap();

        let err = registry
            .invoke_service("a", &token_b, "any.op", PayloadValue::Null)
            .expect_err("他扩展令牌必须被拒绝");
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
    }

    #[test]
    fn unlisted_capability_is_denied_by_acl() {
        let manifest = manifest("a", "1.0.0", &["render.readback"]);
        let mut registry = ExtensionRegistry::new(0);
        registry
            .register(
                Rc::new(RefCell::new(StubPlugin {
                    manifest,
                    fail_register: false,
                })),
                None,
                &KERNEL_ABI,
            )
            .unwrap();

        registry.check_capability("a", "render.readback").unwrap();
        let err = registry
            .check_capability("a", "shell.menu")
            .expect_err("白名单外能力必须被拒绝");
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
    }

    #[test]
    fn reversible_tool_call_logs_committed_checkpoint() {
        let mut registry = ExtensionRegistry::new(0);
        registry
            .register(
                plugin("a", "1.0.0"),
                Some(tools(
                    vec![tool_spec("set_color", RiskTier::ReversibleMutation)],
                    false,
                )),
                &KERNEL_ABI,
            )
            .unwrap();

        let call = AgentToolCall {
            tool: String::from("set_color"),
            payload: PayloadValue::Str(String::from("red")),
        };
        let result = registry.execute_tool("a", &call, None).unwrap();
        assert_eq!(result.output, PayloadValue::Str(String::from("red")));

        let records = registry.transaction_records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].state, TxState::Committed);
        assert_eq!(records[0].op, "set_color");
        assert_eq!(registry.undoable_checkpoints(), vec![CheckpointId(0)]);
    }

    #[test]
    fn destructive_tool_without_proof_requires_hitl_and_logs_nothing() {
        let mut registry = ExtensionRegistry::new(0);
        registry
            .register(
                plugin("a", "1.0.0"),
                Some(tools(
                    vec![tool_spec("delete_project", RiskTier::Destructive)],
                    false,
                )),
                &KERNEL_ABI,
            )
            .unwrap();

        let call = AgentToolCall {
            tool: String::from("delete_project"),
            payload: PayloadValue::Null,
        };
        let err = registry
            .execute_tool("a", &call, None)
            .expect_err("缺失 HITL 证明必须被拒绝");
        assert!(matches!(err, FormaError::HitlApprovalRequired { .. }));
        assert!(registry.transaction_records().is_empty());
    }

    #[test]
    fn reversible_tool_failure_rolls_back_log_entry() {
        let mut registry = ExtensionRegistry::new(0);
        registry
            .register(
                plugin("a", "1.0.0"),
                Some(tools(
                    vec![tool_spec("set_color", RiskTier::ReversibleMutation)],
                    true,
                )),
                &KERNEL_ABI,
            )
            .unwrap();

        let call = AgentToolCall {
            tool: String::from("set_color"),
            payload: PayloadValue::Null,
        };
        assert!(registry.execute_tool("a", &call, None).is_err());

        let records = registry.transaction_records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].state, TxState::RolledBack);
        assert!(registry.undoable_checkpoints().is_empty());
    }
}
