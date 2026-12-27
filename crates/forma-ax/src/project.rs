//! 多协议动作投影:从单一 [`UiActionRegistry`] 生成 MCP / WebMCP / HMAF / AppFunctions / App Intents。

use forma_kernel::RiskTier;
use serde_json::{Value, json};

use crate::actions::UiActionRegistry;

/// 投影为 MCP `tools/list` 兼容 JSON 数组。
#[must_use]
pub fn project_mcp_tools(registry: &UiActionRegistry) -> Value {
    let tools: Vec<Value> = registry
        .catalog()
        .into_iter()
        .map(|(name, description, risk)| {
            json!({
                "name": name,
                "description": description,
                "inputSchema": { "type": "object", "properties": {} },
                "annotations": {
                    "readOnlyHint": risk == RiskTier::ReadOnly,
                    "destructiveHint": risk.requires_hitl(),
                }
            })
        })
        .collect();
    json!({ "tools": tools })
}

/// 投影为 W3C WebMCP 注册脚本(`navigator.modelContext.registerTool(...)`)。
#[must_use]
pub fn project_webmcp_script(registry: &UiActionRegistry) -> String {
    let mut out = String::new();
    for (name, description, risk) in registry.catalog() {
        let entry = json!({
            "name": name,
            "description": description,
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": {
                "readOnlyHint": risk == RiskTier::ReadOnly,
                "destructiveHint": risk.requires_hitl(),
            }
        });
        let encoded = serde_json::to_string(&entry).unwrap_or_else(|_| "{}".to_owned());
        out.push_str(&format!(
            "navigator.modelContext.registerTool({encoded});\n"
        ));
    }
    out
}

/// 投影为鸿蒙 NEXT HMAF `insight_intent.json` 声明清单。
#[must_use]
pub fn project_harmony_hmaf_intents(registry: &UiActionRegistry, bundle_name: &str) -> Value {
    let intents: Vec<Value> = registry
        .catalog()
        .into_iter()
        .map(|(name, description, risk)| {
            json!({
                "intentName": name,
                "domain": "FormaUI",
                "intentVersion": "1.0.0",
                "displayName": description,
                "srcEntry": format!("{bundle_name}/entry"),
                "requiresUserConfirmation": risk.requires_hitl(),
            })
        })
        .collect();
    json!({
        "bundleName": bundle_name,
        "insightIntents": intents,
    })
}

/// 投影为 Android AppFunctions 元数据 JSON。
#[must_use]
pub fn project_android_app_functions(registry: &UiActionRegistry, package_name: &str) -> Value {
    let functions: Vec<Value> = registry
        .catalog()
        .into_iter()
        .map(|(name, description, risk)| {
            json!({
                "functionId": format!("{package_name}.{name}"),
                "description": description,
                "isEnabledByDefault": !risk.requires_hitl(),
                "parameters": [],
                "riskTier": risk_label(risk),
            })
        })
        .collect();
    json!({
        "packageName": package_name,
        "appFunctions": functions,
    })
}

/// 投影为 Apple App Intents 清单 JSON。
#[must_use]
pub fn project_apple_app_intents(registry: &UiActionRegistry, app_name: &str) -> Value {
    let intents: Vec<Value> = registry
        .catalog()
        .into_iter()
        .map(|(name, description, risk)| {
            json!({
                "identifier": format!("{app_name}.{name}"),
                "title": name,
                "description": description,
                "openAppWhenRun": false,
                "requiresConfirmation": risk.requires_hitl(),
                "isReadOnly": risk == RiskTier::ReadOnly,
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
    }
}
