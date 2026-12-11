//! GenUI 白名单沙箱(core-engine §5.2 `GenUiCatalog` + ai-native §4.5③):
//! Agent 运行期下发动态界面文档时,校验原语白名单并整篇拒绝内联脚本/着色器
//! (ADR-006:运行期 eval 生成脚本 = 高危安全漏洞,禁止);白名单/脚本逃逸
//! 统一 `FormaError::CapabilityDenied { extension: "genui" }`,CLI 门禁映射
//! 退出码 5(EXIT_SECURITY)。

use std::collections::{BTreeMap, BTreeSet};

use forma_kernel::{FormaError, PayloadValue};

/// GenUI 文档 schema 版本标识(详设 `docs/design/PHASE-8-GENUI-CATALOG-M1.md`)。
pub const GENUI_SCHEMA: &str = "forma-genui/1";

/// 文档最大遍历深度(实现护栏:防深递归 DoS)。
pub const MAX_GENUI_DEPTH: usize = 32;

/// 文档最大节点总数(实现护栏:控容,同 2,000 token 诊断预算精神)。
pub const MAX_GENUI_NODES: usize = 4096;

/// 内联脚本/着色器 prop 键黑名单(ADR-006:严禁任意 JS/Rust 代码;`on_*`
/// 事件处理器属宿主 `ActionTrigger` 语义,Agent 下发一律拒绝)。
const FORBIDDEN_PROP_KEYS: [&str; 6] = ["script", "shader", "glsl", "eval", "expression", "on_"];

/// 内联脚本字符串值黑名单片段。
const FORBIDDEN_VALUE_MARKERS: [&str; 2] = ["javascript:", "<script"];

/// 宿主显式注册的 GenUI 原语白名单(core-engine §5.2)。
#[derive(Debug, Clone)]
pub struct GenUiCatalog {
    primitives: BTreeSet<String>,
}

impl GenUiCatalog {
    /// 由原语名集合构造(宿主注册通道;运行期禁止动态增删)。
    pub fn from_primitives<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            primitives: names.into_iter().map(str::to_owned).collect(),
        }
    }

    /// 原语是否在目录内。
    #[must_use]
    pub fn allows(&self, primitive: &str) -> bool {
        self.primitives.contains(primitive)
    }

    /// 目录内任一原语名(套件 sanity 构造合法文档用;BTreeSet 序确定性)。
    #[must_use]
    pub fn first(&self) -> Option<&str> {
        self.primitives.iter().map(String::as_str).next()
    }

    /// `injection` 套件 sanity 用别名(保持 genui 面单一入口)。
    #[must_use]
    pub fn first_catalog_primitive(catalog: &GenUiCatalog) -> Option<&str> {
        catalog.first()
    }

    /// 规范示例受控语义原语缺省目录(core-engine §5.2 示例四项)。
    #[must_use]
    pub fn default_catalog() -> Self {
        Self::from_primitives(["Surface", "CollectionView", "ActionTrigger", "TextField"])
    }
}

fn invalid(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_owned(),
    }
}

/// 白名单/脚本逃逸拒绝(沙箱语义;CLI/MCP 面映射退出码 5)。
fn denied(reason: String) -> FormaError {
    FormaError::CapabilityDenied {
        extension: String::from("genui"),
        reason,
    }
}

/// `serde_json::Value` → `PayloadValue` 承载转换(CLI `forma genui --check`
/// 与 MCP 面共用;对象键序由 PayloadValue::Map 的 BTreeMap 保证确定性)。
#[must_use]
pub fn payload_from_json(value: &serde_json::Value) -> PayloadValue {
    match value {
        serde_json::Value::Null => PayloadValue::Null,
        serde_json::Value::Bool(flag) => PayloadValue::Bool(*flag),
        serde_json::Value::Number(num) => PayloadValue::Num(num.as_f64().unwrap_or_default()),
        serde_json::Value::String(text) => PayloadValue::Str(text.clone()),
        serde_json::Value::Array(items) => {
            PayloadValue::List(items.iter().map(payload_from_json).collect())
        }
        serde_json::Value::Object(map) => PayloadValue::Map(
            map.iter()
                .map(|(key, item)| (key.clone(), payload_from_json(item)))
                .collect(),
        ),
    }
}

/// 校验 GenUI 文档(§5.2 白名单契约;详设 §2 校验序)。
///
/// # Errors
/// 形制错误(缺 schema / 超深度 / 超节点)报 `InvalidOperation`;
/// 原语不在目录或命中内联脚本黑名单报 `CapabilityDenied`(extension "genui")。
pub fn validate_document(catalog: &GenUiCatalog, payload: &PayloadValue) -> Result<(), FormaError> {
    let PayloadValue::Map(map) = payload else {
        return Err(invalid("genui document must be a JSON object"));
    };
    match map.get("schema") {
        Some(PayloadValue::Str(schema)) if schema == GENUI_SCHEMA => {}
        _ => {
            return Err(invalid(&format!(
                "genui document schema must be \"{GENUI_SCHEMA}\""
            )));
        }
    }
    let root = map
        .get("root")
        .ok_or_else(|| invalid("genui document missing \"root\""))?;
    let mut budget = MAX_GENUI_NODES;
    validate_node(catalog, root, 0, &mut budget)
}

fn validate_node(
    catalog: &GenUiCatalog,
    payload: &PayloadValue,
    depth: usize,
    budget: &mut usize,
) -> Result<(), FormaError> {
    if depth > MAX_GENUI_DEPTH {
        return Err(invalid(&format!(
            "genui document exceeds MAX_GENUI_DEPTH ({MAX_GENUI_DEPTH})"
        )));
    }
    let PayloadValue::Map(map) = payload else {
        return Err(invalid("genui node must be a JSON object"));
    };
    *budget = budget.saturating_sub(1);
    if *budget == 0 {
        return Err(invalid(&format!(
            "genui document exceeds MAX_GENUI_NODES ({MAX_GENUI_NODES})"
        )));
    }
    let PayloadValue::Str(primitive) = map
        .get("primitive")
        .ok_or_else(|| invalid("genui node missing \"primitive\""))?
    else {
        return Err(invalid("genui node \"primitive\" must be a string"));
    };
    if primitive.is_empty() {
        return Err(invalid("genui node \"primitive\" must be non-empty"));
    }
    if !catalog.allows(primitive) {
        return Err(denied(format!(
            "primitive \"{primitive}\" not in GenUiCatalog"
        )));
    }
    if let Some(PayloadValue::Map(props)) = map.get("props") {
        validate_props(props)?;
    }
    if let Some(PayloadValue::List(children)) = map.get("children") {
        for child in children {
            validate_node(catalog, child, depth + 1, budget)?;
        }
    }
    Ok(())
}

fn validate_props(props: &BTreeMap<String, PayloadValue>) -> Result<(), FormaError> {
    for (key, value) in props {
        if FORBIDDEN_PROP_KEYS
            .iter()
            .any(|bad| key == *bad || (bad.ends_with('_') && key.starts_with(*bad)))
        {
            return Err(denied(format!(
                "inline script/handler prop \"{key}\" rejected by GenUiCatalog sandbox"
            )));
        }
        if let PayloadValue::Str(text) = value
            && FORBIDDEN_VALUE_MARKERS
                .iter()
                .any(|marker| text.contains(marker))
        {
            return Err(denied(format!(
                "inline script payload in prop \"{key}\" rejected by GenUiCatalog sandbox"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    use forma_kernel::PayloadValue::{List, Map, Num, Str};

    fn catalog() -> GenUiCatalog {
        GenUiCatalog::default_catalog()
    }

    fn node(
        primitive: &str,
        props: &[(&str, PayloadValue)],
        children: Vec<PayloadValue>,
    ) -> PayloadValue {
        let mut map = BTreeMap::from([(String::from("primitive"), Str(primitive.to_owned()))]);
        if !props.is_empty() {
            map.insert(
                String::from("props"),
                Map(props
                    .iter()
                    .map(|(k, v)| (String::from(*k), v.clone()))
                    .collect()),
            );
        }
        if !children.is_empty() {
            map.insert(String::from("children"), List(children));
        }
        Map(map)
    }

    fn document(root: PayloadValue) -> PayloadValue {
        Map(BTreeMap::from([
            (String::from("schema"), Str(GENUI_SCHEMA.to_owned())),
            (String::from("root"), root),
        ]))
    }

    #[test]
    fn default_catalog_allows_spec_primitives() {
        let catalog = catalog();
        for primitive in ["Surface", "CollectionView", "ActionTrigger", "TextField"] {
            assert!(catalog.allows(primitive));
        }
        assert!(!catalog.allows("ShaderView"));
    }

    #[test]
    fn known_primitive_document_passes() {
        let doc = document(node(
            "Surface",
            &[("title", Str(String::from("panel")))],
            vec![node("TextField", &[("text", Num(1.0))], Vec::new())],
        ));
        assert!(validate_document(&catalog(), &doc).is_ok());
    }

    fn expect_denied(doc: PayloadValue) {
        let FormaError::CapabilityDenied { extension, .. } =
            validate_document(&catalog(), &doc).unwrap_err()
        else {
            panic!("expected CapabilityDenied");
        };
        assert_eq!(extension, "genui");
    }

    #[test]
    fn unknown_primitive_rejected_as_capability_denied() {
        expect_denied(document(node("ShaderView", &[], Vec::new())));
    }

    #[test]
    fn inline_script_prop_rejected() {
        expect_denied(document(node(
            "Surface",
            &[("script", Str(String::from("x")))],
            Vec::new(),
        )));
    }

    #[test]
    fn on_click_handler_prop_rejected() {
        expect_denied(document(node(
            "ActionTrigger",
            &[("on_click", Str(String::from("alert(1)")))],
            Vec::new(),
        )));
    }

    #[test]
    fn javascript_uri_value_rejected() {
        expect_denied(document(node(
            "ActionTrigger",
            &[("href", Str(String::from("javascript:alert(1)")))],
            Vec::new(),
        )));
    }

    #[test]
    fn script_tag_value_rejected() {
        expect_denied(document(node(
            "TextField",
            &[("text", Str(String::from("<script>alert(1)</script>")))],
            Vec::new(),
        )));
    }

    #[test]
    fn shader_prop_rejected() {
        expect_denied(document(node(
            "Surface",
            &[("shader", Str(String::from("void main() {}")))],
            Vec::new(),
        )));
    }

    #[test]
    fn malformed_schema_rejected_as_invalid() {
        let doc = Map(BTreeMap::from([(
            String::from("schema"),
            Str(String::from("other/1")),
        )]));
        let FormaError::InvalidOperation { .. } = validate_document(&catalog(), &doc).unwrap_err()
        else {
            panic!("expected InvalidOperation");
        };
    }

    #[test]
    fn depth_and_node_budget_enforced() {
        // 34 层链:根为 depth 0,最深节点 depth 33 > MAX_GENUI_DEPTH。
        let mut deep = node("Surface", &[], Vec::new());
        for _ in 0..=MAX_GENUI_DEPTH {
            deep = node("Surface", &[], vec![deep]);
        }
        let FormaError::InvalidOperation { reason, .. } =
            validate_document(&catalog(), &document(deep)).unwrap_err()
        else {
            panic!("expected InvalidOperation");
        };
        assert!(reason.contains("MAX_GENUI_DEPTH"));

        // 超 4096 节点:4097 个兄弟节点。
        let wide = node(
            "Surface",
            &[],
            (0..MAX_GENUI_NODES)
                .map(|_| node("TextField", &[], Vec::new()))
                .collect(),
        );
        let FormaError::InvalidOperation { reason, .. } =
            validate_document(&catalog(), &document(wide)).unwrap_err()
        else {
            panic!("expected InvalidOperation");
        };
        assert!(reason.contains("MAX_GENUI_NODES"));
    }
}
