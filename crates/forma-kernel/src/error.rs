//! 内核统一错误类型(语义变体对齐 core-engine §4.1/§4.2/§6.1 与 §5.2 HITL;
//! 治理规范 §2.5 `FormaDiagnosticEnvelope` 为 CLI 层 JSON 信封,不在 kernel 范围)。

use alloc::vec::Vec;
use core::fmt;

use crate::schedule::FramePhase;

/// FormaUI 内核统一错误(变体命名对齐规范 §3.3/§4.1 词汇)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormaError {
    /// 句柄指向已回收或代际过期的树节点。
    StaleNode,
    /// 目标节点或作用域已被 `dispose`,句柄失效。
    Disposed,
    /// 树操作会构成环(把祖先插入到其后代之下)。
    NodeCycle,
    /// 响应式链路成环,或重入深度超过 [`crate::reactive::MAX_REACTIVE_DEPTH`](规范 §4.2)。
    /// `cycle` 为依赖环节点链(规范 §4.2/§6.1:熔断必须输出完整依赖环路径);
    /// 元素为反应式图槽位序号,序列首尾相接即闭环。
    ReactiveCycleDetected {
        /// 环路径槽位序号(入口节点在最前,最后一位回到入口)。
        cycle: Vec<u32>,
    },
    /// Memo/Effect 计算失败:闭包返回 Err,或 panic 被 std 隔离(§6.1 ErrorBoundary 精神)。
    ReactiveComputeFailed,
    /// 违反帧状态机重入守卫(§4.1:渲染期禁写 Signal、布局期禁增删节点)。
    GuardViolation(FramePhase),
    /// 帧相位跳跃或倒退(§4.1 严格单向状态机)。
    PhaseSkipped {
        /// 状态机期望的下一个相位。
        expected: FramePhase,
        /// 实际请求推进到的相位。
        got: FramePhase,
    },
    /// 单帧布局重排超过 `MAX_LAYOUT_PASSES`(§4.1 P3)。
    LayoutThrash {
        /// 熔断时已执行的轮数上限。
        passes: u32,
    },
    /// 子节点插入位置越界。
    InsertIndexOutOfBounds {
        /// 请求的位置索引。
        index: u32,
        /// 目标父节点当前的子节点数。
        child_count: u32,
    },
    /// `RiskTier::Destructive` 调用缺失有效 HITL 审批证明
    /// (core-engine §5.2/§6.3:审批盾仅接受人类真实输入签发的一次性证明)。
    HitlApprovalRequired {
        /// 被拒绝调用的工具名。
        tool: alloc::string::String,
    },
    /// 扩展调用被最小权限沙箱拒绝(core-engine §2.2-5:注册校验 / ACL / 令牌校验)。
    CapabilityDenied {
        /// 被拒绝的扩展名。
        extension: alloc::string::String,
        /// 拒绝原因(诊断用)。
        reason: alloc::string::String,
    },
    /// 事务句柄已淘汰或处于终态,不可再推进(core-engine §2.2-6 TransactionLog)。
    TransactionStale {
        /// 该事务关联的检查点。
        checkpoint: crate::determinism::CheckpointId,
    },
    /// `InputSource::Agent` 合成输入命中审批盾保护节点,被内核 100% 拦截
    /// (core-engine §6.3/EI-07:审批盾确认按钮屏蔽一切 Agent/MCP 合成点击)。
    SyntheticInputBlocked {
        /// 审批盾保护的命中节点。
        node: crate::id::NodeId,
    },
    /// 事件监听表达到上限 [`crate::events::MAX_EVENT_LISTENERS`](实现护栏,防监听泄漏)。
    ListenerLimitReached {
        /// 当前上限值。
        limit: u32,
    },
    /// P2 语义校验失败:交互角色节点缺少非空 `AccessibleName`
    /// (core-engine §4.1 P2 行 L267)。
    MissingAccessibleName {
        /// 未通过校验的节点。
        node: crate::id::NodeId,
    },
    /// HITL 待决审批队列达到上限(上限 `MAX_PENDING_APPROVALS` 定义于 `forma-runtime`)
    /// (实现护栏:人类长期不响应时熔断新请求,不静默淘汰在决请求)。
    ApprovalQueueFull {
        /// 当前上限值。
        limit: u32,
    },
    /// 通用操作失败(桥接层/编码器等非内核语义错误;诊断用原因)。
    InvalidOperation {
        /// 失败原因(人类可读,不参与匹配)。
        reason: alloc::string::String,
    },
    /// 操作系统原生 API 错误(保留原始平台错误码,如 Win32 `CommDlgExtendedError`)。
    Platform {
        /// 平台错误码(如 `FNERR_BUFFERTOOSMALL = 0x3003`)。
        code: u32,
        /// 人类可读诊断信息。
        message: alloc::string::String,
    },
}

impl fmt::Display for FormaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StaleNode => write!(f, "stale node handle (recycled or generation mismatch)"),
            Self::Disposed => write!(f, "node or owner already disposed"),
            Self::NodeCycle => write!(f, "tree insert would create a cycle"),
            Self::ReactiveCycleDetected { cycle } => {
                write!(f, "reactive cycle detected: ")?;
                for (i, slot) in cycle.iter().enumerate() {
                    if i > 0 {
                        write!(f, " -> ")?;
                    }
                    write!(f, "#{slot}")?;
                }
                write!(f, " (depth or flush rounds > MAX_REACTIVE_DEPTH)")
            }
            Self::ReactiveComputeFailed => write!(f, "reactive computation failed"),
            Self::GuardViolation(phase) => write!(f, "frame guard violation during {phase:?}"),
            Self::PhaseSkipped { expected, got } => {
                write!(f, "frame phase skipped: expected {expected:?}, got {got:?}")
            }
            Self::LayoutThrash { passes } => {
                write!(f, "layout thrash: {passes} passes without convergence")
            }
            Self::InsertIndexOutOfBounds { index, child_count } => {
                write!(
                    f,
                    "insert index {index} out of bounds (child_count={child_count})"
                )
            }
            Self::HitlApprovalRequired { tool } => {
                write!(
                    f,
                    "destructive tool '{tool}' requires a valid HITL approval proof"
                )
            }
            Self::CapabilityDenied { extension, reason } => {
                write!(f, "extension '{extension}' denied by sandbox: {reason}")
            }
            Self::TransactionStale { checkpoint } => {
                write!(
                    f,
                    "transaction checkpoint {} is stale or already closed",
                    checkpoint.0
                )
            }
            Self::SyntheticInputBlocked { node } => write!(
                f,
                "synthetic input from InputSource::Agent blocked by approval shield at node #{}",
                node.index
            ),
            Self::ListenerLimitReached { limit } => {
                write!(f, "event listener table full (limit={limit})")
            }
            Self::MissingAccessibleName { node } => write!(
                f,
                "interactive node #{} (generation {}) lacks a non-empty AccessibleName (P2)",
                node.index, node.generation
            ),
            Self::InvalidOperation { reason } => write!(f, "invalid operation: {reason}"),
            Self::Platform { code, message } => {
                write!(f, "platform error (0x{code:04x}): {message}")
            }
            Self::ApprovalQueueFull { limit } => {
                write!(f, "HITL pending approval queue full (limit={limit})")
            }
        }
    }
}

impl core::error::Error for FormaError {}
