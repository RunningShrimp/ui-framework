//! 检查点的命令层与 Agent 工具面(ai-native §5.2 Level A)。
//!
//! `CheckpointCommand` + [`execute`] 是 **CLI 与 MCP 工具共用的唯一执行体**:
//! `forma checkpoint ...` 与 `forma/checkpoint_*` 工具走同一段 git 语义,
//! 避免命令行与 Agent 面行为漂移。工具风险分级按 kernel [`RiskTier`]:
//! 读类工具 `ReadOnly`,`restore` 为 `ReversibleMutation`(工作树回滚可再回滚)。

use std::path::PathBuf;

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use forma_kernel::extension::{
    AgentToolCall, AgentToolProvider, AgentToolResult, AgentToolSpec, HitlApprovalProof, RiskTier,
    require_hitl_approval,
};
use forma_kernel::{FormaError, PayloadValue};

use crate::git::{GitRepo, ShadowRef};

/// 工具名:创建检查点。
pub const TOOL_CHECKPOINT_CREATE: &str = "forma/checkpoint_create";
/// 工具名:列出会话检查点。
pub const TOOL_CHECKPOINT_LIST: &str = "forma/checkpoint_list";
/// 工具名:恢复工作树到检查点。
pub const TOOL_CHECKPOINT_RESTORE: &str = "forma/checkpoint_restore";
/// 工具名:查看相对检查点的差异摘要。
pub const TOOL_CHECKPOINT_DIFF: &str = "forma/checkpoint_diff";

/// 检查点命令(与 CLI 共享)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckpointCommand {
    /// 在当前跟踪态快照上创建 Shadow Ref(脏树取 stash 快照,净树取 `HEAD`)。
    Create {
        /// 仓库根。
        repo: PathBuf,
        /// 会话 id。
        session: String,
        /// 步数。
        step: u32,
    },
    /// 列出会话检查点。
    List {
        /// 仓库根。
        repo: PathBuf,
        /// 会话 id。
        session: String,
    },
    /// 恢复工作树。
    Restore {
        /// 仓库根。
        repo: PathBuf,
        /// 会话 id。
        session: String,
        /// 步数。
        step: u32,
    },
    /// 差异摘要。
    Diff {
        /// 仓库根。
        repo: PathBuf,
        /// 会话 id。
        session: String,
        /// 步数。
        step: u32,
    },
    /// 整理 base→head 为单原子提交(§5.2 末段)。
    Finalize {
        /// 仓库根。
        repo: PathBuf,
        /// 基线会话 id。
        base_session: String,
        /// 基线步数。
        base_step: u32,
        /// 终点会话 id。
        head_session: String,
        /// 终点步数。
        head_step: u32,
        /// 提交消息。
        message: String,
    },
}

impl CheckpointCommand {
    /// 命令对应的风险分级。
    #[must_use]
    pub const fn risk_tier(&self) -> RiskTier {
        match self {
            Self::Create { .. } | Self::List { .. } | Self::Diff { .. } | Self::Finalize { .. } => {
                RiskTier::ReadOnly
            }
            Self::Restore { .. } => RiskTier::ReversibleMutation,
        }
    }
}

/// 执行命令,返回要展示的文本。
pub fn execute(command: &CheckpointCommand) -> Result<String, FormaError> {
    match command {
        CheckpointCommand::Create {
            repo,
            session,
            step,
        } => {
            let git = GitRepo::new(repo);
            let shadow = git.create_shadow_ref(session, *step)?;
            Ok(format!("created {} -> {}\n", shadow.name, shadow.commit))
        }
        CheckpointCommand::List { repo, session } => {
            let git = GitRepo::new(repo);
            let refs = git.list_shadow_refs(session)?;
            let mut out = String::new();
            for shadow in &refs {
                out.push_str(&format!("{} {}\n", shadow.name, shadow.commit));
            }
            Ok(out)
        }
        CheckpointCommand::Restore {
            repo,
            session,
            step,
        } => {
            let git = GitRepo::new(repo);
            let shadow = find_shadow(&git, session, *step)?;
            git.restore_worktree(&shadow)?;
            Ok(format!("restored {} ({})\n", shadow.name, shadow.commit))
        }
        CheckpointCommand::Diff {
            repo,
            session,
            step,
        } => {
            let git = GitRepo::new(repo);
            let shadow = find_shadow(&git, session, *step)?;
            let mut out = git.diff_stat(&shadow.commit)?;
            if out.is_empty() {
                out.push_str("(no changes against checkpoint)\n");
            }
            Ok(out)
        }
        CheckpointCommand::Finalize {
            repo,
            base_session,
            base_step,
            head_session,
            head_step,
            message,
        } => {
            let git = GitRepo::new(repo);
            let commit =
                git.finalize(base_session, *base_step, head_session, *head_step, message)?;
            Ok(format!("finalized {commit}\n"))
        }
    }
}

/// `GitRepo::finalize` 需要按 session+step 解析 shadow ref;对外暴露的查找入口。
pub fn find_shadow_pub(git: &GitRepo, session: &str, step: u32) -> Result<ShadowRef, FormaError> {
    find_shadow(git, session, step)
}

fn find_shadow(git: &GitRepo, session: &str, step: u32) -> Result<ShadowRef, FormaError> {
    let name = crate::git::shadow_ref_name(session, step)?;
    git.list_shadow_refs(session)?
        .into_iter()
        .find(|shadow| shadow.name == name)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: format!("checkpoint not found: {name}"),
        })
}

/// MCP 工具 provider:把四个检查点命令暴露给 Agent(ai-native §5.2)。
#[derive(Clone, Copy, Debug, Default)]
pub struct CheckpointProvider;

impl CheckpointProvider {
    /// 全部工具名(便于宿主做目录校验)。
    #[must_use]
    pub const fn tool_names() -> [&'static str; 4] {
        [
            TOOL_CHECKPOINT_CREATE,
            TOOL_CHECKPOINT_LIST,
            TOOL_CHECKPOINT_RESTORE,
            TOOL_CHECKPOINT_DIFF,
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
             \"session\":{\"type\":\"string\",\"description\":\"会话 id\"},\
             \"step\":{\"type\":\"integer\",\"minimum\":0}},\
             \"required\":[\"session\"]}",
        ),
        risk_tier,
    }
}

impl AgentToolProvider for CheckpointProvider {
    fn list_tools(&self) -> Vec<AgentToolSpec> {
        vec![
            spec(
                TOOL_CHECKPOINT_CREATE,
                "在当前 HEAD 上创建 Shadow Ref 检查点(refs/forma-checkpoints/<session>/<step>)",
                RiskTier::ReadOnly,
            ),
            spec(
                TOOL_CHECKPOINT_LIST,
                "列出会话的 Shadow Ref 检查点",
                RiskTier::ReadOnly,
            ),
            spec(
                TOOL_CHECKPOINT_RESTORE,
                "把索引与工作树恢复到指定检查点(不移动 HEAD)",
                RiskTier::ReversibleMutation,
            ),
            spec(
                TOOL_CHECKPOINT_DIFF,
                "输出工作树相对检查点的 git diff --stat",
                RiskTier::ReadOnly,
            ),
        ]
    }

    fn execute_tool(
        &self,
        call: &AgentToolCall,
        approval: Option<HitlApprovalProof>,
    ) -> Result<AgentToolResult, FormaError> {
        let command = command_from_call(call)?;
        require_hitl_approval(command.risk_tier(), &call.tool, approval.as_ref())?;
        let text = execute(&command)?;
        Ok(AgentToolResult {
            output: PayloadValue::Str(text),
        })
    }
}

fn command_from_call(call: &AgentToolCall) -> Result<CheckpointCommand, FormaError> {
    let PayloadValue::Map(map) = &call.payload else {
        return Err(invalid("checkpoint tool expects an object payload"));
    };
    let session = string_field(map, "session")?;
    let repo = map
        .get("repo")
        .and_then(|value| match value {
            PayloadValue::Str(path) => Some(PathBuf::from(path)),
            _ => None,
        })
        .unwrap_or_else(|| PathBuf::from("."));
    let step = |required: bool| -> Result<u32, FormaError> {
        match map.get("step") {
            Some(PayloadValue::Num(value)) if *value >= 0.0 && value.fract() == 0.0 => {
                Ok(*value as u32)
            }
            Some(_) => Err(invalid("step must be a non-negative integer")),
            None if required => Err(invalid("missing step")),
            None => Ok(0),
        }
    };
    match call.tool.as_str() {
        TOOL_CHECKPOINT_CREATE => Ok(CheckpointCommand::Create {
            repo,
            session,
            step: step(true)?,
        }),
        TOOL_CHECKPOINT_LIST => Ok(CheckpointCommand::List { repo, session }),
        TOOL_CHECKPOINT_RESTORE => Ok(CheckpointCommand::Restore {
            repo,
            session,
            step: step(true)?,
        }),
        TOOL_CHECKPOINT_DIFF => Ok(CheckpointCommand::Diff {
            repo,
            session,
            step: step(true)?,
        }),
        other => Err(invalid(&format!("unknown checkpoint tool: {other}"))),
    }
}

fn string_field(
    map: &alloc::collections::BTreeMap<String, PayloadValue>,
    key: &str,
) -> Result<String, FormaError> {
    match map.get(key) {
        Some(PayloadValue::Str(value)) if !value.is_empty() => Ok(value.clone()),
        Some(_) => Err(invalid(&format!("{key} must be a non-empty string"))),
        None => Err(invalid(&format!("missing {key}"))),
    }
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
    use std::path::Path;
    use std::process::Command;

    fn temp_repo() -> PathBuf {
        let root = crate::testsupport::unique_temp_dir("forma-cp-tool");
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
        root
    }

    fn commit_file(root: &Path) {
        fs::write(root.join("a.txt"), "one").unwrap();
        for args in [&["add", "."][..], &["commit", "-q", "-m", "c"][..]] {
            let status = Command::new("git")
                .args(args)
                .current_dir(root)
                .status()
                .unwrap();
            assert!(status.success());
        }
    }

    fn payload(root: &Path, session: &str, step: Option<u32>) -> AgentToolCall {
        let mut map = BTreeMap::new();
        map.insert(
            "repo".to_string(),
            PayloadValue::Str(root.display().to_string()),
        );
        map.insert(
            "session".to_string(),
            PayloadValue::Str(session.to_string()),
        );
        if let Some(step) = step {
            map.insert("step".to_string(), PayloadValue::Num(f64::from(step)));
        }
        AgentToolCall {
            tool: String::new(),
            payload: PayloadValue::Map(map),
        }
    }

    fn call(provider: &CheckpointProvider, request: AgentToolCall) -> String {
        let output = provider.execute_tool(&request, None).unwrap();
        let PayloadValue::Str(text) = output.output else {
            panic!("expected string output");
        };
        text
    }

    #[test]
    fn tool_catalog_declares_expected_risk_tiers() {
        let specs = CheckpointProvider.list_tools();
        assert_eq!(specs.len(), 4);
        let by_name = |name: &str| specs.iter().find(|spec| spec.name == name).unwrap();
        assert_eq!(
            by_name(TOOL_CHECKPOINT_CREATE).risk_tier,
            RiskTier::ReadOnly
        );
        assert_eq!(by_name(TOOL_CHECKPOINT_LIST).risk_tier, RiskTier::ReadOnly);
        assert_eq!(by_name(TOOL_CHECKPOINT_DIFF).risk_tier, RiskTier::ReadOnly);
        assert_eq!(
            by_name(TOOL_CHECKPOINT_RESTORE).risk_tier,
            RiskTier::ReversibleMutation
        );
    }

    #[test]
    fn create_then_list_through_tool_interface() {
        let root = temp_repo();
        commit_file(&root);
        let provider = CheckpointProvider;

        let mut create = payload(&root, "s1", Some(1));
        create.tool = TOOL_CHECKPOINT_CREATE.to_string();
        let created = call(&provider, create);
        assert!(created.contains("/s1/001"));

        let mut list = payload(&root, "s1", None);
        list.tool = TOOL_CHECKPOINT_LIST.to_string();
        let listed = call(&provider, list);
        assert_eq!(listed.lines().count(), 1);
    }

    #[test]
    fn missing_session_is_rejected_before_git() {
        let root = temp_repo();
        commit_file(&root);
        let provider = CheckpointProvider;
        let mut request = payload(&root, "s1", Some(1));
        request.tool = TOOL_CHECKPOINT_CREATE.to_string();
        if let PayloadValue::Map(map) = &mut request.payload {
            map.remove("session");
        }
        let error = provider.execute_tool(&request, None).unwrap_err();
        assert!(format!("{error}").contains("missing session"));
    }
}
