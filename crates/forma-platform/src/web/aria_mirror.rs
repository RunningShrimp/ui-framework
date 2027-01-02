//! DOM / ARIA 语义镜像辅助模块(`SPEC-04-R2`)。
//!
//! 将内核 [`AccessibilityTree`] 映射为浏览器可遍历的 DOM/ARIA 快照条目;
//! 纯映射逻辑可在任意宿主测试,`wasm32` 下额外提供 [`sync_aria_dom`]
//! 原地增量修补隐藏容器。

use forma_kernel::{AccessibilityTree, AxRelation, AxStates, LiveRegion, NodeId, RiskTier, Role};

/// 单条 ARIA 语义镜像节点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AriaMirrorNode {
    /// 内核节点 ID 字符串(`index:generation`,写入 `data-forma-id`)。
    pub id: String,
    /// DOM 元素唯一 `id` 属性(`forma-ax-{index}-{generation}`,供 ARIA IDREF 引用)。
    pub dom_id: String,
    /// ARIA `role` 属性值。
    pub role: &'static str,
    /// ARIA `aria-label` 可读名称。
    pub label: String,
    /// 是否处于聚焦状态。
    pub focused: bool,
    /// 是否禁用。
    pub disabled: bool,
    /// 复选/开关/单选的选中状态(`None` 表示不适用)。
    pub checked: Option<bool>,
    /// 实时播报策略(`aria-live`)。
    pub live_region: LiveRegion,
    /// `aria-labelledby` 引用的目标 `dom_id`。
    pub labelled_by: Option<String>,
    /// `aria-controls` 引用的目标 `dom_id`。
    pub controls: Option<String>,
    /// `aria-describedby` 引用的目标 `dom_id`。
    pub described_by: Option<String>,
    /// `aria-errormessage` 引用的目标 `dom_id`。
    pub error_message: Option<String>,
    /// Agent 工具动作元数据(`(name, description, risk)`)。
    pub agent_actions: Vec<(String, String, RiskTier)>,
}

fn node_dom_id(node_id: NodeId) -> String {
    format!("forma-ax-{}-{}", node_id.index, node_id.generation)
}

#[cfg(any(target_arch = "wasm32", test))]
fn format_agent_actions_csv(actions: &[(String, String, RiskTier)]) -> String {
    let mut tokens: Vec<String> = actions
        .iter()
        .map(|(name, _, risk)| {
            let tier = match risk {
                RiskTier::ReadOnly => "read_only",
                RiskTier::ReversibleMutation => "reversible",
                RiskTier::Destructive => "destructive",
            };
            format!("{name}:{tier}")
        })
        .collect();
    for i in 1..tokens.len() {
        let mut j = i;
        while j > 0 && tokens[j - 1] > tokens[j] {
            tokens.swap(j - 1, j);
            j -= 1;
        }
    }
    tokens.join(",")
}

/// Parses `"index:generation"` from `data-forma-id` and validates the target node is still live.
#[must_use]
pub fn resolve_aria_action(
    node_id_str: &str,
    tree: &AccessibilityTree,
    action: forma_runtime::AxAction,
) -> Option<(NodeId, forma_runtime::AxAction)> {
    let (idx_s, gen_s) = node_id_str.split_once(':')?;
    let node = NodeId {
        index: idx_s.parse::<u32>().ok()?,
        generation: gen_s.parse::<u32>().ok()?,
    };
    tree.is_registered(node).then_some((node, action))
}

/// 将内核 [`Role`] 映射为标准 ARIA 角色字符串。
#[must_use]
pub const fn role_to_aria(role: Role) -> &'static str {
    match role {
        Role::Button => "button",
        Role::TextInput => "textbox",
        Role::Switch => "switch",
        Role::Checkbox => "checkbox",
        Role::Radio => "radio",
        Role::Link => "link",
        Role::Slider => "slider",
        Role::Tab => "tab",
        Role::TabPanel => "tabpanel",
        Role::Dialog => "dialog",
        Role::Image => "img",
        Role::Text => "paragraph",
        Role::Heading => "heading",
        Role::List => "listbox",
        Role::ListItem => "option",
        Role::Navigation => "navigation",
        Role::Generic => "group",
        Role::ProgressBar => "progressbar",
        Role::Alert => "alert",
        Role::Menu => "menu",
        Role::MenuItem => "menuitem",
        Role::Tree => "tree",
        Role::Grid => "grid",
        Role::ComboBox => "combobox",
        Role::Tooltip => "tooltip",
        Role::TabList => "tablist",
        Role::Status => "status",
    }
}

/// 从内核 [`AccessibilityTree`] 生成完整的 ARIA 镜像快照(纯函数,宿主可测)。
#[must_use]
pub fn build_aria_mirror(tree: &AccessibilityTree, focus: Option<NodeId>) -> Vec<AriaMirrorNode> {
    let mut nodes = Vec::new();
    for (node_id, entry) in tree.entries() {
        let checked = matches!(entry.role, Role::Checkbox | Role::Radio | Role::Switch)
            .then_some(entry.states.intersects(AxStates::CHECKED));
        let mut labelled_by = None;
        let mut controls = None;
        let mut described_by = None;
        let mut error_message = None;
        for (rel, target) in tree.relations_of(node_id) {
            let target_dom = node_dom_id(target);
            match rel {
                AxRelation::LabelledBy => labelled_by = Some(target_dom),
                AxRelation::Controls => controls = Some(target_dom),
                AxRelation::DescribedBy => described_by = Some(target_dom),
                AxRelation::ErrorMessage => error_message = Some(target_dom),
            }
        }
        let agent_actions = tree
            .agent_actions(node_id)
            .into_iter()
            .map(|a| (a.name, a.description, a.risk))
            .collect();
        nodes.push(AriaMirrorNode {
            id: format!("{}:{}", node_id.index, node_id.generation),
            dom_id: node_dom_id(node_id),
            role: role_to_aria(entry.role),
            label: entry.name.clone(),
            focused: focus == Some(node_id) || entry.states.intersects(AxStates::FOCUSED),
            disabled: entry.states.intersects(AxStates::DISABLED),
            checked,
            live_region: tree.live_region(node_id),
            labelled_by,
            controls,
            described_by,
            error_message,
            agent_actions,
        });
    }
    nodes
}

/// 将单条镜像节点属性幂等写入 DOM 元素,并清理已失效的可选属性。
#[cfg(target_arch = "wasm32")]
fn apply_aria_attributes(el: &web_sys::Element, node: &AriaMirrorNode) {
    let _ = el.set_attribute("id", &node.dom_id);
    let _ = el.set_attribute("data-forma-id", &node.id);
    let _ = el.set_attribute("role", node.role);
    let _ = el.set_attribute("aria-label", &node.label);
    if node.disabled {
        let _ = el.set_attribute("aria-disabled", "true");
    } else {
        let _ = el.remove_attribute("aria-disabled");
    }
    if let Some(checked) = node.checked {
        let _ = el.set_attribute("aria-checked", if checked { "true" } else { "false" });
    } else {
        let _ = el.remove_attribute("aria-checked");
    }
    match node.live_region {
        LiveRegion::Off => {
            let _ = el.remove_attribute("aria-live");
        }
        LiveRegion::Polite => {
            let _ = el.set_attribute("aria-live", "polite");
        }
        LiveRegion::Assertive => {
            let _ = el.set_attribute("aria-live", "assertive");
        }
    }
    for (attr, val) in [
        ("aria-labelledby", node.labelled_by.as_deref()),
        ("aria-controls", node.controls.as_deref()),
        ("aria-describedby", node.described_by.as_deref()),
        ("aria-errormessage", node.error_message.as_deref()),
    ] {
        if let Some(idref) = val {
            let _ = el.set_attribute(attr, idref);
        } else {
            let _ = el.remove_attribute(attr);
        }
    }
    if node.agent_actions.is_empty() {
        let _ = el.remove_attribute("data-forma-agent-actions");
    } else {
        let _ = el.set_attribute(
            "data-forma-agent-actions",
            &format_agent_actions_csv(&node.agent_actions),
        );
    }
    if node.focused {
        let _ = el.set_attribute("tabindex", "0");
        let _ = el.set_attribute("data-forma-focused", "true");
    } else {
        let _ = el.set_attribute("tabindex", "-1");
        let _ = el.remove_attribute("data-forma-focused");
    }
}

/// 将 ARIA 镜像节点按键控 diff 增量同步写入 DOM 容器元素(`wasm32` 目标)。
///
/// 通过 `first_child`/`next_sibling` 复用现有 `data-forma-id` 元素,
/// 避免 `set_inner_html("")` 破坏读屏器焦点与虚拟光标。
#[cfg(target_arch = "wasm32")]
pub fn sync_aria_dom(
    document: &web_sys::Document,
    container: &web_sys::Element,
    nodes: &[AriaMirrorNode],
) -> Result<(), forma_kernel::FormaError> {
    use wasm_bindgen::JsCast;

    #[inline(never)]
    fn find_aria_id(keys: &[String], key: &str) -> Result<usize, usize> {
        keys.binary_search_by(|k| k.as_str().cmp(key))
    }

    let mut desired_ids: Vec<&str> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let id = node.id.as_str();
        if let Err(idx) = desired_ids.binary_search(&id) {
            desired_ids.insert(idx, id);
        }
    }
    let mut existing_keys: Vec<String> = Vec::new();
    let mut existing_els: Vec<web_sys::Element> = Vec::new();
    let mut to_remove: Vec<web_sys::Node> = Vec::new();

    let mut cur = container.first_child();
    while let Some(child) = cur {
        let next = child.next_sibling();
        match child.clone().dyn_into::<web_sys::Element>() {
            Ok(el) => match el.get_attribute("data-forma-id") {
                Some(id) if desired_ids.binary_search(&id.as_str()).is_ok() => {
                    if let Err(idx) = find_aria_id(&existing_keys, &id) {
                        existing_keys.insert(idx, id);
                        existing_els.insert(idx, el);
                    } else {
                        to_remove.push(child);
                    }
                }
                _ => to_remove.push(child),
            },
            Err(_) => to_remove.push(child),
        }
        cur = next;
    }

    for stale in to_remove {
        let _ = container.remove_child(&stale);
    }

    for node in nodes {
        if let Ok(idx) = find_aria_id(&existing_keys, &node.id)
            && let Some(el) = existing_els.get(idx)
        {
            apply_aria_attributes(el, node);
        } else {
            let el = document.create_element("div").map_err(|_| {
                forma_kernel::FormaError::InvalidOperation {
                    reason: "创建 ARIA 镜像节点失败".to_owned(),
                }
            })?;
            apply_aria_attributes(&el, node);
            container.append_child(&el).map_err(|_| {
                forma_kernel::FormaError::InvalidOperation {
                    reason: "挂载 ARIA 镜像节点失败".to_owned(),
                }
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn aria_mirror_captures_roles_labels_focus_and_checked_state() {
        let mut tree = AccessibilityTree::default();
        let btn = NodeId {
            index: 1,
            generation: 0,
        };
        let chk = NodeId {
            index: 2,
            generation: 0,
        };
        tree.register(btn, Role::Button, "保存").unwrap();
        tree.register(chk, Role::Checkbox, "同意").unwrap();
        tree.update_states(chk, AxStates::CHECKED).unwrap();

        let mirror = build_aria_mirror(&tree, Some(btn));
        assert_eq!(mirror.len(), 2);
        assert_eq!(mirror[0].role, "button");
        assert_eq!(mirror[0].label, "保存");
        assert!(mirror[0].focused);
        assert_eq!(mirror[0].checked, None);

        assert_eq!(mirror[1].role, "checkbox");
        assert_eq!(mirror[1].label, "同意");
        assert!(!mirror[1].focused);
        assert_eq!(mirror[1].checked, Some(true));
    }

    #[test]
    fn role_to_aria_maps_text_to_valid_wai_aria_role() {
        assert_eq!(role_to_aria(Role::Text), "paragraph");
        assert_ne!(role_to_aria(Role::Text), "text");
    }

    #[test]
    fn aria_mirror_propagates_live_relations_agent_actions_and_validates_reverse_action() {
        let mut tree = AccessibilityTree::default();
        let btn = NodeId {
            index: 1,
            generation: 2,
        };
        let lbl = NodeId {
            index: 2,
            generation: 2,
        };
        let ctrl = NodeId {
            index: 3,
            generation: 2,
        };
        let desc = NodeId {
            index: 4,
            generation: 2,
        };
        let err = NodeId {
            index: 5,
            generation: 2,
        };
        for (id, role, name) in [
            (btn, Role::Button, "Submit"),
            (lbl, Role::Text, "Title"),
            (ctrl, Role::TabPanel, "Panel"),
            (desc, Role::Text, "Hint"),
            (err, Role::Text, "Err"),
        ] {
            tree.register(id, role, name).unwrap();
        }
        tree.set_live_region(btn, Some(LiveRegion::Assertive));
        tree.set_relation(btn, AxRelation::LabelledBy, Some(lbl))
            .unwrap();
        tree.set_relation(btn, AxRelation::Controls, Some(ctrl))
            .unwrap();
        tree.set_relation(btn, AxRelation::DescribedBy, Some(desc))
            .unwrap();
        tree.set_relation(btn, AxRelation::ErrorMessage, Some(err))
            .unwrap();
        tree.set_agent_actions(
            btn,
            vec![
                forma_kernel::AxAgentAction {
                    name: String::from("zeta"),
                    description: String::from("z"),
                    risk: RiskTier::Destructive,
                },
                forma_kernel::AxAgentAction {
                    name: String::from("alpha"),
                    description: String::from("a"),
                    risk: RiskTier::ReadOnly,
                },
            ],
        );

        let mirror = build_aria_mirror(&tree, Some(btn));
        let m_btn = mirror.iter().find(|n| n.id == "1:2").unwrap();
        assert_eq!(m_btn.dom_id, "forma-ax-1-2");
        assert_eq!(m_btn.live_region, LiveRegion::Assertive);
        assert_eq!(m_btn.labelled_by.as_deref(), Some("forma-ax-2-2"));
        assert_eq!(m_btn.controls.as_deref(), Some("forma-ax-3-2"));
        assert_eq!(m_btn.described_by.as_deref(), Some("forma-ax-4-2"));
        assert_eq!(m_btn.error_message.as_deref(), Some("forma-ax-5-2"));
        assert_eq!(
            format_agent_actions_csv(&m_btn.agent_actions),
            "alpha:read_only,zeta:destructive"
        );
        assert_eq!(
            resolve_aria_action("1:2", &tree, forma_runtime::AxAction::Press),
            Some((btn, forma_runtime::AxAction::Press))
        );
        assert_eq!(
            resolve_aria_action("99:2", &tree, forma_runtime::AxAction::Press),
            None
        );
        assert_eq!(
            resolve_aria_action("1:99", &tree, forma_runtime::AxAction::Press),
            None
        );
    }
}
