//! Worktree 池与任务租约的 MCP 工具面(ai-native §5.1 L1 + §5.2 Level C)。
//!
//! 与检查点工具同构:工具只做 payload 解码与风险分级,git/状态语义在
//! [`crate::worktree`] 与 [`crate::lease`] 的单一实现里。

use std::path::PathBuf;

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use forma_kernel::extension::{
    AgentToolCall, AgentToolProvider, AgentToolResult, AgentToolSpec, HitlApprovalProof, RiskTier,
    require_hitl_approval,
};
use forma_kernel::{FormaError, PayloadValue};

use crate::lease::LeaseManager;
use crate::worktree::WorktreePool;

/// 工具名:领取任务工作树。
pub const TOOL_WORKTREE_ACQUIRE: &str = "forma/worktree_acquire";
/// 工具名:列出池内工作树。
pub const TOOL_WORKTREE_LIST: &str = "forma/worktree_list";
/// 工具名:释放任务工作树(含临时分支)。
pub const TOOL_WORKTREE_RELEASE: &str = "forma/worktree_release";
/// 工具名:续期任务租约。
pub const TOOL_LEASE_RENEW: &str = "forma/lease_renew";

/// Worktree + 租约工具 provider。
#[derive(Clone, Copy, Debug, Default)]
pub struct WorktreeProvider;

impl WorktreeProvider {
    /// 全部工具名。
    #[must_use]
    pub const fn tool_names() -> [&'static str; 4] {
        [
            TOOL_WORKTREE_ACQUIRE,
            TOOL_WORKTREE_LIST,
            TOOL_WORKTREE_RELEASE,
            TOOL_LEASE_RENEW,
        ]
    }
}

fn spec(name: &str, description: &str, risk_tier: RiskTier) -> AgentToolSpec {
    AgentToolSpec {
        name: name.to_string(),
        description: description.to_string(),
        input_schema: String::from(
            "{\"type\":\"object\",\"properties\":{\
             \"repo\":{\"type\":\"string\",\"description\":\"仓库根,缺省当前目录\"},\
             \"task\":{\"type\":\"string\",\"description\":\"任务 id([a-z0-9-]) \"},\
             \"step\":{\"type\":\"integer\",\"minimum\":0},\
             \"tokens\":{\"type\":\"integer\",\"minimum\":0}},\
             \"required\":[\"task\"]}",
        ),
        risk_tier,
    }
}

impl AgentToolProvider for WorktreeProvider {
    fn list_tools(&self) -> Vec<AgentToolSpec> {
        vec![
            spec(
                TOOL_WORKTREE_ACQUIRE,
                "为任务创建独占 git worktree(.forma/worktrees/<task>)与分支 agent/<task>",
                RiskTier::ReversibleMutation,
            ),
            spec(
                TOOL_WORKTREE_LIST,
                "列出池内的任务工作树",
                RiskTier::ReadOnly,
            ),
            spec(
                TOOL_WORKTREE_RELEASE,
                "销毁任务 worktree 与分支(未提交内容会丢弃,先打检查点)",
                RiskTier::Destructive,
            ),
            spec(
                TOOL_LEASE_RENEW,
                "续期任务租约(默认 +5 分钟)并记录步数/token 消耗",
                RiskTier::ReversibleMutation,
            ),
        ]
    }

    fn execute_tool(
        &self,
        call: &AgentToolCall,
        approval: Option<HitlApprovalProof>,
    ) -> Result<AgentToolResult, FormaError> {
        let risk = match call.tool.as_str() {
            TOOL_WORKTREE_ACQUIRE | TOOL_LEASE_RENEW => RiskTier::ReversibleMutation,
            TOOL_WORKTREE_LIST => RiskTier::ReadOnly,
            TOOL_WORKTREE_RELEASE => RiskTier::Destructive,
            other => {
                return Err(FormaError::InvalidOperation {
                    reason: format!("unknown worktree tool: {other}"),
                });
            }
        };
        require_hitl_approval(risk, &call.tool, approval.as_ref())?;
        let (repo, task) = parse_fields(&call.payload)?;
        let text = match call.tool.as_str() {
            TOOL_WORKTREE_ACQUIRE => {
                let entry = WorktreePool::new(&repo).acquire(&task)?;
                format!(
                    "acquired {} at {} ({})\n",
                    entry.task_id,
                    entry.path.display(),
                    entry.branch
                )
            }
            TOOL_WORKTREE_LIST => {
                let entries = WorktreePool::new(&repo).list()?;
                let mut out = String::new();
                for entry in &entries {
                    out.push_str(&format!(
                        "{} {} {}\n",
                        entry.task_id,
                        entry.path.display(),
                        entry.branch
                    ));
                }
                out
            }
            TOOL_WORKTREE_RELEASE => {
                let released = WorktreePool::new(&repo).release(&task)?;
                format!("released {task}: {released}\n")
            }
            _ => {
                let (step, tokens) = parse_progress(&call.payload);
                let now_ms = now_ms();
                let lease = LeaseManager::new(crate::lease::LeaseStore::in_repo(&repo))
                    .renew(&task, now_ms, step, tokens)?;
                format!(
                    "renewed {} until {} (step {}, tokens {})\n",
                    lease.task_id, lease.lease_expires_at_ms, lease.step_count, lease.token_spent
                )
            }
        };
        Ok(AgentToolResult {
            output: PayloadValue::Str(text),
        })
    }
}

fn parse_fields(payload: &PayloadValue) -> Result<(PathBuf, String), FormaError> {
    let PayloadValue::Map(map) = payload else {
        return Err(invalid("worktree tool expects an object payload"));
    };
    let repo = map
        .get("repo")
        .and_then(|value| match value {
            PayloadValue::Str(path) => Some(PathBuf::from(path)),
            _ => None,
        })
        .unwrap_or_else(|| PathBuf::from("."));
    let task = match map.get("task") {
        Some(PayloadValue::Str(task)) if !task.is_empty() => task.clone(),
        _ => return Err(invalid("missing task")),
    };
    Ok((repo, task))
}

fn parse_progress(payload: &PayloadValue) -> (u32, u64) {
    let PayloadValue::Map(map) = payload else {
        return (0, 0);
    };
    let number = |key: &str| match map.get(key) {
        Some(PayloadValue::Num(value)) if *value >= 0.0 => *value as u64,
        _ => 0,
    };
    (number("step") as u32, number("tokens"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn invalid(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::process::Command;

    fn temp_repo() -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("forma-wt-tools-{unique}"));
        fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .args(args)
                .current_dir(&root)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "tools@example.invalid"]);
        git(&["config", "user.name", "Tools"]);
        fs::write(root.join("a.txt"), "one").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "c"]);
        root
    }

    fn call(tool: &str, repo: &std::path::Path, task: &str) -> AgentToolCall {
        let mut map = BTreeMap::new();
        map.insert(
            "repo".to_string(),
            PayloadValue::Str(repo.display().to_string()),
        );
        map.insert("task".to_string(), PayloadValue::Str(task.to_string()));
        AgentToolCall {
            tool: tool.to_string(),
            payload: PayloadValue::Map(map),
        }
    }

    #[test]
    fn catalog_declares_destructive_release_and_readonly_list() {
        let specs = WorktreeProvider.list_tools();
        assert_eq!(specs.len(), 4);
        let by_name = |name: &str| specs.iter().find(|spec| spec.name == name).unwrap();
        assert_eq!(by_name(TOOL_WORKTREE_LIST).risk_tier, RiskTier::ReadOnly);
        assert_eq!(
            by_name(TOOL_WORKTREE_ACQUIRE).risk_tier,
            RiskTier::ReversibleMutation
        );
        assert_eq!(
            by_name(TOOL_WORKTREE_RELEASE).risk_tier,
            RiskTier::Destructive
        );
    }

    #[test]
    fn acquire_then_list_through_tool_interface() {
        let repo = temp_repo();
        let provider = WorktreeProvider;
        let acquired = provider
            .execute_tool(&call(TOOL_WORKTREE_ACQUIRE, &repo, "task-a"), None)
            .unwrap();
        assert!(
            matches!(acquired.output, PayloadValue::Str(ref text) if text.contains("acquired"))
        );
        let listed = provider
            .execute_tool(&call(TOOL_WORKTREE_LIST, &repo, "task-a"), None)
            .unwrap();
        assert!(matches!(listed.output, PayloadValue::Str(ref text) if text.contains("task-a")));
    }

    #[test]
    fn release_without_hitl_proof_is_rejected() {
        let repo = temp_repo();
        let provider = WorktreeProvider;
        provider
            .execute_tool(&call(TOOL_WORKTREE_ACQUIRE, &repo, "task-a"), None)
            .unwrap();
        let error = provider
            .execute_tool(&call(TOOL_WORKTREE_RELEASE, &repo, "task-a"), None)
            .unwrap_err();
        assert!(format!("{error}").contains("HITL"));
    }
}
