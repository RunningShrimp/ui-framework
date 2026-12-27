//! 多协议动作投影:从单一 [`CommandRegistry`] / [`UiActionRegistry`] 生成 MCP / WebMCP / HMAF / AppFunctions / App Intents。

use forma_kernel::command::CommandRegistry;
use forma_kernel::{AgentToolSpec, RiskTier};
use serde_json::{Value, json};

use crate::actions::UiActionRegistry;

/// 从 [`CommandRegistry`] 投影为 MCP `tools/list` 兼容 JSON 对象。
#[must_use]
pub fn project_mcp_tools_for_commands(commands: &CommandRegistry) -> Value {
    project_mcp_tools_specs(&commands.project_agent_tools())
}

/// 投影为 MCP `tools/list` 兼容 JSON 数组。
#[must_use]
pub fn project_mcp_tools(registry: &UiActionRegistry) -> Value {
    project_mcp_tools_for_commands(registry.commands())
}

fn project_mcp_tools_specs(specs: &[AgentToolSpec]) -> Value {
    let tools: Vec<Value> = specs
        .iter()
        .map(|spec| {
            json!({
                "name": spec.name,
                "description": spec.description,
                "inputSchema": { "type": "object", "properties": {} },
                "annotations": {
                    "readOnlyHint": spec.risk_tier == RiskTier::ReadOnly,
                    "destructiveHint": spec.risk_tier.requires_hitl(),
                }
            })
        })
        .collect();
    json!({ "tools": tools })
}

/// 从 [`CommandRegistry`] 投影为 W3C WebMCP 注册脚本(`navigator.modelContext.registerTool(...)`)。
#[must_use]
pub fn project_webmcp_script_for_commands(commands: &CommandRegistry) -> String {
    project_webmcp_script_specs(&commands.project_agent_tools())
}

/// 投影为 W3C WebMCP 注册脚本(`navigator.modelContext.registerTool(...)`)。
#[must_use]
pub fn project_webmcp_script(registry: &UiActionRegistry) -> String {
    project_webmcp_script_for_commands(registry.commands())
}

fn project_webmcp_script_specs(specs: &[AgentToolSpec]) -> String {
    let mut out = String::new();
    for spec in specs {
        let entry = json!({
            "name": spec.name,
            "description": spec.description,
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": {
                "readOnlyHint": spec.risk_tier == RiskTier::ReadOnly,
                "destructiveHint": spec.risk_tier.requires_hitl(),
            }
        });
        let encoded = serde_json::to_string(&entry).unwrap_or_else(|_| "{}".to_owned());
        out.push_str(&format!(
            "navigator.modelContext.registerTool({encoded});\n"
        ));
    }
    out
}

/// 从 [`CommandRegistry`] 投影为鸿蒙 NEXT HMAF `insight_intent.json` 声明清单。
#[must_use]
pub fn project_harmony_hmaf_intents_for_commands(
    commands: &CommandRegistry,
    bundle_name: &str,
) -> Value {
    project_harmony_hmaf_intents_specs(&commands.project_agent_tools(), bundle_name)
}

/// 投影为鸿蒙 NEXT HMAF `insight_intent.json` 声明清单。
#[must_use]
pub fn project_harmony_hmaf_intents(registry: &UiActionRegistry, bundle_name: &str) -> Value {
    project_harmony_hmaf_intents_for_commands(registry.commands(), bundle_name)
}

fn project_harmony_hmaf_intents_specs(specs: &[AgentToolSpec], bundle_name: &str) -> Value {
    let intents: Vec<Value> = specs
        .iter()
        .map(|spec| {
            json!({
                "intentName": spec.name,
                "domain": "FormaUI",
                "intentVersion": "1.0.0",
                "displayName": spec.description,
                "srcEntry": format!("{bundle_name}/entry"),
                "requiresUserConfirmation": spec.risk_tier.requires_hitl(),
            })
        })
        .collect();
    json!({
        "bundleName": bundle_name,
        "insightIntents": intents,
    })
}

/// 从 [`CommandRegistry`] 投影为 Android AppFunctions 元数据 JSON。
#[must_use]
pub fn project_android_app_functions_for_commands(
    commands: &CommandRegistry,
    package_name: &str,
) -> Value {
    project_android_app_functions_specs(&commands.project_agent_tools(), package_name)
}

/// 投影为 Android AppFunctions 元数据 JSON。
#[must_use]
pub fn project_android_app_functions(registry: &UiActionRegistry, package_name: &str) -> Value {
    project_android_app_functions_for_commands(registry.commands(), package_name)
}

fn project_android_app_functions_specs(specs: &[AgentToolSpec], package_name: &str) -> Value {
    let functions: Vec<Value> = specs
        .iter()
        .map(|spec| {
            json!({
                "functionId": format!("{package_name}.{}", spec.name),
                "description": spec.description,
                "isEnabledByDefault": !spec.risk_tier.requires_hitl(),
                "parameters": [],
                "riskTier": risk_label(spec.risk_tier),
            })
        })
        .collect();
    json!({
        "packageName": package_name,
        "appFunctions": functions,
    })
}

/// 从 [`CommandRegistry`] 投影为 Apple App Intents 清单 JSON。
#[must_use]
pub fn project_apple_app_intents_for_commands(commands: &CommandRegistry, app_name: &str) -> Value {
    project_apple_app_intents_specs(&commands.project_agent_tools(), app_name)
}

/// 投影为 Apple App Intents 清单 JSON。
#[must_use]
pub fn project_apple_app_intents(registry: &UiActionRegistry, app_name: &str) -> Value {
    project_apple_app_intents_for_commands(registry.commands(), app_name)
}

fn project_apple_app_intents_specs(specs: &[AgentToolSpec], app_name: &str) -> Value {
    let intents: Vec<Value> = specs
        .iter()
        .map(|spec| {
            json!({
                "identifier": format!("{app_name}.{}", spec.name),
                "title": spec.name,
                "description": spec.description,
                "openAppWhenRun": false,
                "requiresConfirmation": spec.risk_tier.requires_hitl(),
                "isReadOnly": spec.risk_tier == RiskTier::ReadOnly,
            })
        })
        .collect();
    json!({
        "appName": app_name,
        "intents": intents,
    })
}

const fn risk_label(risk: RiskTier) -> &'static str {
    match risk {
        RiskTier::ReadOnly => "read_only",
        RiskTier::ReversibleMutation => "reversible_mutation",
        RiskTier::Destructive => "destructive",
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::cell::RefCell;
    use std::rc::Rc;

    use forma_kernel::PayloadValue;

    use super::*;

    fn sample_registry() -> UiActionRegistry {
        let mut reg = UiActionRegistry::new();
        let noop: crate::ActionHandler =
            Rc::new(RefCell::new(|_: &PayloadValue| Ok(PayloadValue::Null)));
        reg.register(
            "status",
            "Read status",
            RiskTier::ReadOnly,
            Rc::clone(&noop),
        )
        .unwrap();
        reg.register(
            "save",
            "Save document",
            RiskTier::ReversibleMutation,
            Rc::clone(&noop),
        )
        .unwrap();
        reg.register("wipe", "Delete all data", RiskTier::Destructive, noop)
            .unwrap();
        reg
    }

    #[test]
    fn projects_all_five_protocol_manifests_from_single_registry() {
        let reg = sample_registry();

        let mcp = project_mcp_tools(&reg);
        let tools = mcp["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 3);
        let wipe_mcp = tools.iter().find(|t| t["name"] == "wipe").unwrap();
        assert_eq!(wipe_mcp["annotations"]["destructiveHint"], true);

        let webmcp = project_webmcp_script(&reg);
        assert!(webmcp.contains("navigator.modelContext.registerTool("));
        assert!(webmcp.contains("\"wipe\""));

        let hmaf = project_harmony_hmaf_intents(&reg, "com.forma.app");
        let intents = hmaf["insightIntents"].as_array().unwrap();
        assert_eq!(intents.len(), 3);
        assert!(
            intents.iter().find(|i| i["intentName"] == "wipe").unwrap()["requiresUserConfirmation"]
                .as_bool()
                .unwrap()
        );

        let android = project_android_app_functions(&reg, "com.forma.app");
        assert_eq!(android["appFunctions"].as_array().unwrap().len(), 3);

        let apple = project_apple_app_intents(&reg, "FormaApp");
        let apple_intents = apple["intents"].as_array().unwrap();
        assert_eq!(apple_intents.len(), 3);
        assert!(
            apple_intents.iter().find(|i| i["title"] == "wipe").unwrap()["requiresConfirmation"]
                .as_bool()
                .unwrap()
        );

        let commands = reg.commands();
        assert_eq!(project_mcp_tools_for_commands(commands), mcp);
        assert_eq!(project_webmcp_script_for_commands(commands), webmcp);
        assert_eq!(
            project_harmony_hmaf_intents_for_commands(commands, "com.forma.app"),
            hmaf
        );
        assert_eq!(
            project_android_app_functions_for_commands(commands, "com.forma.app"),
            android
        );
        assert_eq!(
            project_apple_app_intents_for_commands(commands, "FormaApp"),
            apple
        );
    }
}
