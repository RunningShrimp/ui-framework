//! `forma trailer` —— §6.1 Commit Trailer 遥测契约生成端(PHASE-8-TRAILER-M1)。
//!
//! 聚合端是 [`crate::metrics::parse_trailers`];生成端在此,两者共用同一契约字段,
//! `render_trailer → parse_trailers` 往返一致是唯一验收口径。确定性输出:同一输入
//! 恒同一字节序列,便于 Harness 在生成最终 Commit 时自动附加。

/// 工具名(信封 `tool` 字段)。
pub const TRAILER_TOOL_NAME: &str = "forma/trailer";

use std::path::Path;

use crate::CliError;

/// `--version` 缺省值(与 §6.1 示例对齐;非配置,变更须同步详设)。
pub const TRAILER_DEFAULT_VERSION: &str = "0.4.2";

/// `--audit-matrix` 缺省值。
pub const TRAILER_DEFAULT_AUDIT_MATRIX: &str = "none";

/// `--reviewer` 缺省值。
pub const TRAILER_DEFAULT_REVIEWER: &str = "pending";

/// trailer 输入(§6.1 契约字段;必填四项 + 可覆盖缺省五项)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrailerInput {
    /// 会话 id,须以 `sess-` 开头。
    pub session: String,
    /// 基座模型 id,非空且不含空白。
    pub model: String,
    /// Harness 步数。
    pub steps: u64,
    /// Harness 累计 token。
    pub tokens: u64,
    /// 自愈次数(缺省 0)。
    pub self_heals: u64,
    /// 门禁矩阵摘要,如 `ci-40-passed`(缺省 `none`)。
    pub audit_matrix: String,
    /// 评审结论,如 `passed-1st-round`(缺省 `pending`)。
    pub reviewer: String,
    /// forma-harness 版本号(缺省 [`TRAILER_DEFAULT_VERSION`],渲染时加 `forma-harness@` 前缀)。
    pub version: String,
}

impl Default for TrailerInput {
    fn default() -> Self {
        Self {
            session: String::new(),
            model: String::new(),
            steps: 0,
            tokens: 0,
            self_heals: 0,
            audit_matrix: TRAILER_DEFAULT_AUDIT_MATRIX.to_owned(),
            reviewer: TRAILER_DEFAULT_REVIEWER.to_owned(),
            version: TRAILER_DEFAULT_VERSION.to_owned(),
        }
    }
}

/// 渲染为 §6.1 契约 trailer 文本(末尾不带换行)。
///
/// 字段顺序固定;`Agent-Authored: true` 恒为常量——本 CLI 产物即 AI 提交。
pub fn render_trailer(input: &TrailerInput) -> String {
    format!(
        "Forma-Agent-Session: {session}\nAgent-Authored: true\nAgent-Model: {model}\n\
Harness-Version: forma-harness@{version}\nHarness-Steps: {steps}\nHarness-Tokens: {tokens}\n\
Harness-Self-Heals: {self_heals}\nHarness-Audit-Matrix: {audit_matrix}\nReviewer-Agent: {reviewer}",
        session = input.session,
        model = input.model,
        version = input.version,
        steps = input.steps,
        tokens = input.tokens,
        self_heals = input.self_heals,
        audit_matrix = input.audit_matrix,
        reviewer = input.reviewer,
    )
}

/// 校验输入;返回第一个违例原因(通过则 `None`)。
pub fn validate(input: &TrailerInput) -> Option<String> {
    if !input.session.starts_with("sess-") || input.session.len() <= 5 {
        return Some("session must be non-empty and start with 'sess-'".into());
    }
    if input.model.is_empty() || input.model.split_whitespace().count() != 1 {
        return Some("model must be non-empty with no whitespace".into());
    }
    if input.audit_matrix.contains('\n') || input.reviewer.contains('\n') {
        return Some("audit-matrix and reviewer must be single-line".into());
    }
    None
}

/// §6.1 幂等守卫键:文件已含此行即视为已附加过 Trailer。
pub const TRAILER_SESSION_KEY: &str = "Forma-Agent-Session:";

/// 把渲染好的 Trailer 块追加进 commit message 文件(PHASE-8-TRAILER-APPEND-M1)。
/// 幂等:已含 [`TRAILER_SESSION_KEY`] 时报错退出且不改文件;否则空行接续追加。
/// 返回 (stdout 摘要, 退出码 0)。
pub fn append_trailer(path: &Path, input: &TrailerInput) -> Result<(String, i32), CliError> {
    let mut next = std::fs::read_to_string(path)
        .map_err(|e| CliError::runtime(format!("cannot read {}: {e}", path.display())))?;
    if next.contains(TRAILER_SESSION_KEY) {
        return Err(CliError::runtime(format!(
            "{} already carries a Forma trailer ({}); refusing to append twice",
            path.display(),
            TRAILER_SESSION_KEY
        )));
    }
    if let Some(violation) = validate(input) {
        return Err(CliError::runtime(violation));
    }
    let block = render_trailer(input);
    if !next.ends_with('\n') {
        next.push('\n');
    }
    next.push('\n');
    next.push_str(&block);
    next.push('\n');
    std::fs::write(path, &next)
        .map_err(|e| CliError::runtime(format!("cannot write {}: {e}", path.display())))?;
    Ok((
        format!(
            "trailer: appended to {} ({} chars)",
            path.display(),
            block.chars().count()
        ),
        crate::EXIT_OK,
    ))
}

/// 诊断信封 JSON(`tool:"forma/trailer"`,`exit_code:0`,载荷 `trailer` 全文)。
pub fn render_json(input: &TrailerInput) -> String {
    let payload = serde_json::json!({
        "schema_version": "1.0",
        "tool": TRAILER_TOOL_NAME,
        "mode": "render",
        "status": "ok",
        "exit_code": 0,
        "truncated": false,
        "token_estimate": render_trailer(input).chars().count() / 4,
        "trailer": render_trailer(input),
    });
    serde_json::to_string_pretty(&payload).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn sample() -> TrailerInput {
        TrailerInput {
            session: "sess-20261212-9a4f".into(),
            model: "glm-5.3-flash".into(),
            steps: 9,
            tokens: 31_400,
            self_heals: 1,
            audit_matrix: "ci-40-passed".into(),
            reviewer: "passed-1st-round".into(),
            version: "0.4.2".into(),
        }
    }

    #[test]
    fn render_matches_contract_example_line_for_line() {
        let expected = "Forma-Agent-Session: sess-20261212-9a4f\n\
Agent-Authored: true\nAgent-Model: glm-5.3-flash\n\
Harness-Version: forma-harness@0.4.2\nHarness-Steps: 9\nHarness-Tokens: 31400\n\
Harness-Self-Heals: 1\nHarness-Audit-Matrix: ci-40-passed\n\
Reviewer-Agent: passed-1st-round";
        assert_eq!(render_trailer(&sample()), expected);
    }

    #[test]
    fn render_parses_back_to_identical_telemetry_record() {
        let text = render_trailer(&sample());
        let rec = crate::metrics::parse_trailers(&text);
        assert_eq!(rec.session.as_deref(), Some("sess-20261212-9a4f"));
        assert!(rec.agent_authored);
        assert_eq!(rec.steps, Some(9));
        assert_eq!(rec.tokens, Some(31_400));
        assert_eq!(rec.self_heals, Some(1));
        assert_eq!(rec.audit_passed, Some(40));
    }

    #[test]
    fn defaults_fill_optional_fields() {
        let input = TrailerInput {
            session: "sess-1".into(),
            model: "m1".into(),
            ..TrailerInput::default()
        };
        let text = render_trailer(&input);
        assert!(text.contains("Harness-Self-Heals: 0"));
        assert!(text.contains("Harness-Audit-Matrix: none"));
        assert!(text.contains("Reviewer-Agent: pending"));
        assert!(text.contains("forma-harness@0.4.2"));
        assert!(validate(&input).is_none());
    }

    #[test]
    fn validation_rejects_bad_session() {
        let mut input = sample();
        input.session = "no-prefix".into();
        assert_eq!(
            validate(&input).as_deref(),
            Some("session must be non-empty and start with 'sess-'")
        );
    }

    #[test]
    fn validation_rejects_model_with_whitespace() {
        let mut input = sample();
        input.model = "two words".into();
        assert!(validate(&input).is_some());
    }

    #[test]
    fn validation_rejects_multiline_optional_fields() {
        let mut input = sample();
        input.reviewer = "passed\ninjected".into();
        assert!(validate(&input).is_some());
    }

    #[test]
    fn render_is_deterministic_byte_for_byte() {
        assert_eq!(render_trailer(&sample()), render_trailer(&sample()));
    }

    fn unique_temp_dir(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("forma-trailer-append-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn append_produces_blank_line_separated_tail() {
        let dir = unique_temp_dir("ok");
        let path = dir.join("msg.txt");
        std::fs::write(&path, "feat: demo subject\n\nbody line.").unwrap();
        let (out, code) = append_trailer(&path, &sample()).unwrap();
        assert_eq!(code, crate::EXIT_OK);
        assert!(out.contains("appended to"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.ends_with(&format!(".\n\n{}\n", render_trailer(&sample()))));
        // 聚合契约不变:附加结果可被 parse_trailers 解析。
        let rec = crate::metrics::parse_trailers(&text);
        assert_eq!(rec.session.as_deref(), Some("sess-20261212-9a4f"));
    }

    #[test]
    fn append_is_idempotent_and_refuses_second_pass() {
        let dir = unique_temp_dir("idem");
        let path = dir.join("msg.txt");
        std::fs::write(&path, "feat: demo.\n").unwrap();
        append_trailer(&path, &sample()).unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let err = append_trailer(&path, &sample()).unwrap_err();
        assert_eq!(err.code, crate::EXIT_RUNTIME);
        assert!(err.message.contains("already carries a Forma trailer"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn append_rejects_invalid_input_without_touching_file() {
        let dir = unique_temp_dir("invalid");
        let path = dir.join("msg.txt");
        std::fs::write(&path, "feat: demo.\n").unwrap();
        let mut bad = sample();
        bad.session = "no-prefix".into();
        let err = append_trailer(&path, &bad).unwrap_err();
        assert_eq!(err.code, crate::EXIT_RUNTIME);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "feat: demo.\n");
    }

    #[test]
    fn json_envelope_carries_trailer_payload() {
        let json = render_json(&sample());
        assert!(json.contains("forma/trailer"));
        assert!(json.contains("\"exit_code\": 0"));
        assert!(json.contains("Forma-Agent-Session: sess-20261212-9a4f"));
    }
}
