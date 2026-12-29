//! 纯 Rust HMAF `insight_intent.json` 生成器(`SPEC-V3-03-R4`)。
//!
//! 将 `CommandRegistry` 动作元数据([`forma_runtime::CommandSpec`])确定性投射为
//! HarmonyOS 小艺意图框架(HMAF) `insight_intent.json`,对高风险与破坏性命令
//! 强制写入 `"require_hitl": true`(零新增外部依赖,零 `unsafe`)。

use std::collections::BTreeSet;
use std::fmt::Write as _;

use forma_kernel::{FormaError, RiskTier};
use forma_runtime::CommandSpec;

/// HMAF 意图风险分级(高风险与破坏性操作强制 `require_hitl: true`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IntentRiskTier {
    /// 只读观测。
    ReadOnly,
    /// 可逆变更。
    ReversibleMutation,
    /// 高风险操作(强制人工确认)。
    High,
    /// 破坏性/不可逆操作(强制人工确认)。
    Destructive,
}

impl IntentRiskTier {
    /// 是否强制人工审批确认(`require_hitl`)。
    #[must_use]
    pub const fn requires_hitl(self) -> bool {
        matches!(self, Self::High | Self::Destructive)
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::ReversibleMutation => "reversible_mutation",
            Self::High => "high",
            Self::Destructive => "destructive",
        }
    }
}

impl From<RiskTier> for IntentRiskTier {
    fn from(value: RiskTier) -> Self {
        match value {
            RiskTier::ReadOnly => Self::ReadOnly,
            RiskTier::ReversibleMutation => Self::ReversibleMutation,
            RiskTier::Destructive => Self::Destructive,
        }
    }
}

/// 单条 HMAF Insight Intent 描述(从 [`CommandSpec`] 投影)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InsightIntentDescriptor {
    /// 绑定命令稳定 ID(`CommandId::0`)。
    pub command_id: u64,
    /// 机器可读命令名(例如 `"file.save"`)。
    pub command_name: String,
    /// HMAF 意图名(例如 `"SaveDocument"`)。
    pub intent_name: String,
    /// 人类可读标题。
    pub title: String,
    /// 意图功能说明。
    pub description: String,
    /// 可选分类标签。
    pub category: Option<String>,
    /// 风险分级(`High` / `Destructive` 强制 `require_hitl: true`)。
    pub risk_tier: IntentRiskTier,
    /// 可选参数 JSON Schema 对象文本。
    pub input_schema_json: Option<String>,
}

impl InsightIntentDescriptor {
    /// 从 [`forma_runtime::CommandSpec`] 直接构造 HMAF 意图描述。
    #[must_use]
    pub fn from_command_spec(spec: &CommandSpec) -> Self {
        Self {
            command_id: spec.id.0,
            command_name: spec.name.clone(),
            intent_name: intent_name_from_command(&spec.name),
            title: spec.title.clone(),
            description: spec.description.clone(),
            category: spec.category.clone(),
            risk_tier: IntentRiskTier::from(spec.risk_tier),
            input_schema_json: spec.input_schema.clone(),
        }
    }

    /// 构造带显式风险等级(如 [`IntentRiskTier::High`])的意图描述。
    #[must_use]
    pub fn with_risk_tier(mut self, tier: IntentRiskTier) -> Self {
        self.risk_tier = tier;
        self
    }
}

/// 将意图描述列表确定性序列化为 HMAF `insight_intent.json` 文本。
///
/// # Errors
/// 命令名/意图名为空、存在重复 `command_id` 或重复 `intent_name`、或 `input_schema_json`
/// 非对象文本时返回 [`FormaError::InvalidOperation`]。
pub fn generate_insight_intents_json(
    descriptors: &[InsightIntentDescriptor],
) -> Result<String, FormaError> {
    let mut seen_ids = BTreeSet::new();
    let mut seen_names = BTreeSet::new();
    for item in descriptors {
        if item.command_name.trim().is_empty() || item.intent_name.trim().is_empty() {
            return Err(invalid_intent("command_name 与 intent_name 不可为空"));
        }
        if !seen_ids.insert(item.command_id) {
            return Err(invalid_intent(format!(
                "重复的 command_id: {}",
                item.command_id
            )));
        }
        if !seen_names.insert(item.intent_name.as_str()) {
            return Err(invalid_intent(format!(
                "重复的 intent_name: {}",
                item.intent_name
            )));
        }
        if let Some(ref schema) = item.input_schema_json {
            let trimmed = schema.trim();
            if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
                return Err(invalid_intent(format!(
                    "意图 '{}' 的 input_schema_json 必须是 JSON 对象",
                    item.intent_name
                )));
            }
        }
    }

    let mut out = String::from("{\n  \"insightIntents\": [");
    if !descriptors.is_empty() {
        out.push('\n');
    }
    for (idx, item) in descriptors.iter().enumerate() {
        let require_hitl = item.risk_tier.requires_hitl();
        out.push_str("    {\n");
        write_kv_str(&mut out, "intentName", &item.intent_name, true);
        write_kv_str(&mut out, "intentVersion", "1.0.0", true);
        let _ = writeln!(out, "      \"command_id\": {},", item.command_id);
        write_kv_str(&mut out, "commandName", &item.command_name, true);
        write_kv_str(&mut out, "title", &item.title, true);
        write_kv_str(&mut out, "description", &item.description, true);
        if let Some(ref category) = item.category {
            write_kv_str(&mut out, "category", category, true);
        }
        write_kv_str(&mut out, "riskTier", item.risk_tier.as_str(), true);
        let has_schema = item.input_schema_json.is_some();
        let _ = writeln!(
            out,
            "      \"require_hitl\": {require_hitl}{}",
            if has_schema { "," } else { "" }
        );
        if let Some(ref schema) = item.input_schema_json {
            let _ = writeln!(out, "      \"parameters\": {}", schema.trim());
        }
        out.push_str("    }");
        if idx + 1 < descriptors.len() {
            out.push(',');
        }
        out.push('\n');
    }
    if !descriptors.is_empty() {
        out.push_str("  ");
    }
    out.push_str("]\n}\n");
    Ok(out)
}

fn intent_name_from_command(command_name: &str) -> String {
    let mut out = String::new();
    for seg in command_name.split(['.', '_', '-', ' ']) {
        let mut chars = seg.chars();
        if let Some(first) = chars.next() {
            for ch in first.to_uppercase() {
                out.push(ch);
            }
            out.push_str(chars.as_str());
        }
    }
    out
}

fn write_kv_str(out: &mut String, key: &str, value: &str, trailing_comma: bool) {
    out.push_str("      \"");
    push_json_escaped(out, key);
    out.push_str("\": \"");
    push_json_escaped(out, value);
    out.push('"');
    if trailing_comma {
        out.push(',');
    }
    out.push('\n');
}

fn push_json_escaped(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
}

fn invalid_intent(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::CommandId;

    use super::*;

    #[test]
    fn export_ohos_intents_sets_require_hitl_for_high_risk_commands() {
        let read_spec = CommandSpec {
            id: CommandId::from_name("doc.open"),
            name: "doc.open".to_owned(),
            title: "Open \"Doc\"".to_owned(),
            description: "Open a document".to_owned(),
            input_schema: Some(r#"{"type":"object"}"#.to_owned()),
            category: Some("Document".to_owned()),
            shortcut: None,
            risk_tier: RiskTier::ReadOnly,
            enabled: None,
            disabled_reason: None,
            supports_undo: false,
        };
        let high_spec = CommandSpec {
            id: CommandId::from_name("account.transfer"),
            name: "account.transfer".to_owned(),
            title: "Transfer Funds".to_owned(),
            description: "High-risk transfer".to_owned(),
            input_schema: None,
            category: None,
            shortcut: None,
            risk_tier: RiskTier::ReversibleMutation,
            enabled: None,
            disabled_reason: None,
            supports_undo: false,
        };
        let delete_spec = CommandSpec {
            id: CommandId::from_name("workspace.delete"),
            name: "workspace.delete".to_owned(),
            title: "Delete Workspace".to_owned(),
            description: "Permanently delete workspace".to_owned(),
            input_schema: None,
            category: Some("Workspace".to_owned()),
            shortcut: None,
            risk_tier: RiskTier::Destructive,
            enabled: None,
            disabled_reason: None,
            supports_undo: false,
        };

        let items = [
            InsightIntentDescriptor::from_command_spec(&read_spec),
            InsightIntentDescriptor::from_command_spec(&high_spec)
                .with_risk_tier(IntentRiskTier::High),
            InsightIntentDescriptor::from_command_spec(&delete_spec),
        ];
        let json = generate_insight_intents_json(&items).unwrap();
        assert!(json.contains("\"intentName\": \"DocOpen\""));
        assert!(json.contains("\"title\": \"Open \\\"Doc\\\"\""));
        assert!(json.contains(&format!("\"command_id\": {}", read_spec.id.0)));
        assert!(json.contains("\"riskTier\": \"read_only\""));
        assert!(json.contains("\"require_hitl\": false"));
        assert!(json.contains("\"riskTier\": \"high\""));
        assert!(json.contains("\"riskTier\": \"destructive\""));
        assert_eq!(json.matches("\"require_hitl\": true").count(), 2);

        // Duplicate IDs or bad schema must be rejected.
        assert!(generate_insight_intents_json(&[items[0].clone(), items[0].clone()]).is_err());
        let mut bad_schema = items[0].clone();
        bad_schema.input_schema_json = Some("not-json".to_owned());
        assert!(generate_insight_intents_json(&[bad_schema]).is_err());
    }
}
