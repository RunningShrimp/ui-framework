//! `forma export-ohos-intents`: emit HarmonyOS NEXT HMAF `insight_intent.json`
//! from a JSON command manifest (`SPEC-V3-03-R4`, `SPEC-V3-03-AC5`).
//!
//! Mirrors the exact output schema and validation invariants of
//! `forma_platform::harmonyos::intents::generate_insight_intents_json` without adding
//! a forbidden `forma-cli -> forma-platform` dependency edge (`ADR-018`).

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use clap::Args;
use forma_kernel::CommandId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CliError, EXIT_IO, EXIT_OK};

/// Output filename written inside `--out`.
pub const INSIGHT_INTENT_FILENAME: &str = "insight_intent.json";

/// CLI arguments for `forma export-ohos-intents`.
#[derive(Args, Debug, Clone)]
pub struct ExportOhosIntentsArgs {
    /// Path to a JSON command manifest (`{"commands":[...]}`).
    #[arg(long = "manifest", value_name = "PATH")]
    pub manifest: PathBuf,
    /// Output directory where `insight_intent.json` is written.
    #[arg(long = "out", value_name = "DIR")]
    pub out: PathBuf,
}

/// Risk tier for exported HMAF intents (`High` and `Destructive` force `require_hitl: true`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IntentRiskTier {
    /// Read-only observation.
    ReadOnly,
    /// Reversible state mutation.
    ReversibleMutation,
    /// High-risk action (mandatory human confirmation).
    High,
    /// Destructive/irreversible action (mandatory human confirmation).
    Destructive,
}

impl IntentRiskTier {
    /// Whether this tier requires mandatory human-in-the-loop confirmation (`require_hitl`).
    #[must_use]
    pub const fn requires_hitl(self) -> bool {
        matches!(self, Self::High | Self::Destructive)
    }
}

#[derive(Debug, Deserialize)]
struct CommandManifest {
    commands: Vec<ManifestCommand>,
}

#[derive(Debug, Deserialize)]
struct ManifestCommand {
    #[serde(alias = "id")]
    command_id: Option<u64>,
    #[serde(alias = "command_name")]
    name: String,
    intent_name: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
    category: Option<String>,
    risk_tier: IntentRiskTier,
    input_schema: Option<Value>,
}

#[derive(Debug, Serialize)]
struct InsightIntentDocument {
    #[serde(rename = "insightIntents")]
    insight_intents: Vec<InsightIntentEntry>,
}

#[derive(Debug, Serialize)]
struct InsightIntentEntry {
    #[serde(rename = "intentName")]
    intent_name: String,
    #[serde(rename = "intentVersion")]
    intent_version: &'static str,
    #[serde(rename = "command_id")]
    command_id: u64,
    #[serde(rename = "commandName")]
    command_name: String,
    title: String,
    description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    category: Option<String>,
    #[serde(rename = "riskTier")]
    risk_tier: IntentRiskTier,
    #[serde(rename = "require_hitl")]
    require_hitl: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    parameters: Option<Value>,
}

/// Execute `forma export-ohos-intents --manifest <path> --out <dir>`.
pub fn run_export_ohos_intents(args: &ExportOhosIntentsArgs) -> Result<(String, i32), CliError> {
    let raw = fs::read_to_string(&args.manifest).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("failed to read manifest `{}`: {e}", args.manifest.display()),
        )
    })?;
    let (json, count) = generate_insight_intents_from_manifest(&raw)?;
    fs::create_dir_all(&args.out).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("failed to create `{}`: {e}", args.out.display()),
        )
    })?;
    let out_path = args.out.join(INSIGHT_INTENT_FILENAME);
    fs::write(&out_path, json).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("failed to write `{}`: {e}", out_path.display()),
        )
    })?;
    Ok((
        format!(
            "export-ohos-intents -> `{}` ({count} intents)\n",
            out_path.display()
        ),
        EXIT_OK,
    ))
}

/// Parse a JSON command manifest and render deterministic HMAF `insight_intent.json`.
pub fn generate_insight_intents_from_manifest(raw: &str) -> Result<(String, usize), CliError> {
    let manifest: CommandManifest = serde_json::from_str(raw)
        .map_err(|e| CliError::usage(format!("invalid command manifest JSON: {e}")))?;

    let mut seen_ids = BTreeSet::new();
    let mut seen_names = BTreeSet::new();
    let mut entries = Vec::with_capacity(manifest.commands.len());

    for cmd in manifest.commands {
        let command_name = cmd.name;
        if command_name.trim().is_empty() {
            return Err(CliError::usage(
                "command_name and intent_name must not be empty",
            ));
        }
        let intent_name = cmd
            .intent_name
            .unwrap_or_else(|| intent_name_from_command(&command_name));
        if intent_name.trim().is_empty() {
            return Err(CliError::usage(
                "command_name and intent_name must not be empty",
            ));
        }
        let command_id = cmd
            .command_id
            .unwrap_or_else(|| CommandId::from_name(&command_name).0);
        if !seen_ids.insert(command_id) {
            return Err(CliError::usage(format!(
                "duplicate command_id: {command_id}"
            )));
        }
        if !seen_names.insert(intent_name.clone()) {
            return Err(CliError::usage(format!(
                "duplicate intent_name: {intent_name}"
            )));
        }
        let parameters = parse_parameters_schema(&intent_name, cmd.input_schema)?;
        let require_hitl = cmd.risk_tier.requires_hitl();
        entries.push(InsightIntentEntry {
            intent_name,
            intent_version: "1.0.0",
            command_id,
            command_name,
            title: cmd.title,
            description: cmd.description,
            category: cmd.category,
            risk_tier: cmd.risk_tier,
            require_hitl,
            parameters,
        });
    }

    let count = entries.len();
    let doc = InsightIntentDocument {
        insight_intents: entries,
    };
    let mut json = serde_json::to_string_pretty(&doc)
        .map_err(|e| CliError::usage(format!("failed to serialize insight intents: {e}")))?;
    json.push('\n');
    Ok((json, count))
}

fn parse_parameters_schema(
    intent_name: &str,
    schema: Option<Value>,
) -> Result<Option<Value>, CliError> {
    let Some(value) = schema else {
        return Ok(None);
    };
    match value {
        Value::Object(_) => Ok(Some(value)),
        Value::String(text) => {
            let parsed: Value = serde_json::from_str(text.trim()).map_err(|_| {
                CliError::usage(format!(
                    "intent '{intent_name}' input_schema must be a JSON object"
                ))
            })?;
            if parsed.is_object() {
                Ok(Some(parsed))
            } else {
                Err(CliError::usage(format!(
                    "intent '{intent_name}' input_schema must be a JSON object"
                )))
            }
        }
        _ => Err(CliError::usage(format!(
            "intent '{intent_name}' input_schema must be a JSON object"
        ))),
    }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::{EXIT_USAGE, run_with_status};

    #[test]
    fn export_ohos_intents_sets_require_hitl_for_high_risk_commands() {
        let dir =
            std::env::temp_dir().join(format!("forma-ohos-intents-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let manifest_path = dir.join("commands.json");
        let out_dir = dir.join("profile");

        let manifest = r#"{
  "commands": [
    {
      "name": "doc.open",
      "title": "Open \"Doc\"",
      "description": "Open a document",
      "category": "Document",
      "risk_tier": "read_only",
      "input_schema": "{\"type\":\"object\"}"
    },
    {
      "name": "account.transfer",
      "title": "Transfer Funds",
      "description": "High-risk transfer",
      "risk_tier": "high",
      "require_hitl": false
    },
    {
      "name": "workspace.delete",
      "title": "Delete Workspace",
      "description": "Permanently delete workspace",
      "category": "Workspace",
      "risk_tier": "destructive",
      "require_hitl": false,
      "input_schema": { "type": "object" }
    }
  ]
}"#;
        fs::write(&manifest_path, manifest).unwrap();

        let (stdout, code) = run_with_status(&[
            "export-ohos-intents".into(),
            "--manifest".into(),
            manifest_path.to_string_lossy().into_owned(),
            "--out".into(),
            out_dir.to_string_lossy().into_owned(),
        ])
        .unwrap();
        assert_eq!(code, EXIT_OK);
        assert!(stdout.contains("3 intents"), "{stdout}");

        let output_text = fs::read_to_string(out_dir.join(INSIGHT_INTENT_FILENAME)).unwrap();
        let doc: Value = serde_json::from_str(&output_text).unwrap();
        let intents = doc["insightIntents"].as_array().unwrap();
        assert_eq!(intents.len(), 3);

        assert_eq!(intents[0]["intentName"], "DocOpen");
        assert_eq!(intents[0]["command_id"], CommandId::from_name("doc.open").0);
        assert_eq!(intents[0]["title"], "Open \"Doc\"");
        assert_eq!(intents[0]["riskTier"], "read_only");
        assert_eq!(intents[0]["require_hitl"], false);
        assert_eq!(intents[0]["parameters"]["type"], "object");

        assert_eq!(intents[1]["intentName"], "AccountTransfer");
        assert_eq!(intents[1]["riskTier"], "high");
        assert_eq!(intents[1]["require_hitl"], true);

        assert_eq!(intents[2]["intentName"], "WorkspaceDelete");
        assert_eq!(intents[2]["riskTier"], "destructive");
        assert_eq!(intents[2]["require_hitl"], true);
        assert_eq!(intents[2]["parameters"]["type"], "object");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_ohos_intents_rejects_duplicates_empty_names_and_bad_schema() {
        let dup = r#"{"commands":[
            {"command_id": 42, "name": "a.one", "risk_tier": "read_only"},
            {"command_id": 42, "name": "a.two", "risk_tier": "read_only"}
        ]}"#;
        assert_eq!(
            generate_insight_intents_from_manifest(dup)
                .unwrap_err()
                .code,
            EXIT_USAGE
        );

        let empty = r#"{"commands":[{"name": "   ", "risk_tier": "read_only"}]}"#;
        assert_eq!(
            generate_insight_intents_from_manifest(empty)
                .unwrap_err()
                .code,
            EXIT_USAGE
        );

        let bad_schema =
            r#"{"commands":[{"name": "a.one", "risk_tier": "read_only", "input_schema": "bad"}]}"#;
        assert_eq!(
            generate_insight_intents_from_manifest(bad_schema)
                .unwrap_err()
                .code,
            EXIT_USAGE
        );

        let bad_tier = r#"{"commands":[{"name": "a.one", "risk_tier": "unknown"}]}"#;
        assert_eq!(
            generate_insight_intents_from_manifest(bad_tier)
                .unwrap_err()
                .code,
            EXIT_USAGE
        );

        let dup_intent_name = r#"{"commands":[
            {"command_id": 1, "name": "a.one", "intent_name": "SharedIntent", "risk_tier": "read_only"},
            {"command_id": 2, "name": "a.two", "intent_name": "SharedIntent", "risk_tier": "read_only"}
        ]}"#;
        assert_eq!(
            generate_insight_intents_from_manifest(dup_intent_name)
                .unwrap_err()
                .code,
            EXIT_USAGE
        );

        let array_schema =
            r#"{"commands":[{"name": "a.one", "risk_tier": "read_only", "input_schema": [1, 2]}]}"#;
        assert_eq!(
            generate_insight_intents_from_manifest(array_schema)
                .unwrap_err()
                .code,
            EXIT_USAGE
        );

        let punctuation_only = r#"{"commands":[{"name": "...", "risk_tier": "read_only"}]}"#;
        assert_eq!(
            generate_insight_intents_from_manifest(punctuation_only)
                .unwrap_err()
                .code,
            EXIT_USAGE
        );
    }
}
