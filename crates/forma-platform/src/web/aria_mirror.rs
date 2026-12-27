//! DOM / ARIA 语义镜像辅助模块(`SPEC-04-R2`)。
//!
//! 将内核 [`AccessibilityTree`] 映射为浏览器可遍历的 DOM/ARIA 快照条目;
//! 纯映射与增量 diff 逻辑可在任意宿主测试,`wasm32` 下额外提供 [`sync_aria_dom`]
//! 原地增量修补隐藏容器。

use std::collections::{BTreeMap, BTreeSet};

use forma_kernel::{AccessibilityTree, AxStates, NodeId, Role};

/// 单条 ARIA 语义镜像节点。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AriaMirrorNode {
    /// 内核节点 ID 字符串(`index:generation`)。
    pub id: String,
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
        Role::Text => "text",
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
        nodes.push(AriaMirrorNode {
            id: format!("{}:{}", node_id.index, node_id.generation),
            role: role_to_aria(entry.role),
            label: entry.name.clone(),
            focused: focus == Some(node_id) || entry.states.intersects(AxStates::FOCUSED),
            disabled: entry.states.intersects(AxStates::DISABLED),
            checked,
        });
    }
    nodes
}

/// ARIA DOM 增量修补指令(宿主可测,避免全量重建容器 DOM)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AriaDomPatch {
    /// 在目标索引位置插入新节点。
    Insert {
        /// 目标节点列表索引。
        index: usize,
        /// 待插入节点数据。
        node: AriaMirrorNode,
    },
    /// 原地更新既有节点的属性。
    Update {
        /// 更新后的节点数据。
        node: AriaMirrorNode,
    },
    /// 移除不再存在的节点。
    Remove {
        /// 被移除节点的 `data-forma-id`。
        id: String,
    },
}

/// 计算前后两帧 ARIA 镜像快照之间的键控最小变更集(纯函数,宿主可测)。
#[must_use]
pub fn diff_aria_mirror(prev: &[AriaMirrorNode], next: &[AriaMirrorNode]) -> Vec<AriaDomPatch> {
    let prev_map: BTreeMap<&str, &AriaMirrorNode> =
        prev.iter().map(|node| (node.id.as_str(), node)).collect();
    let next_ids: BTreeSet<&str> = next.iter().map(|node| node.id.as_str()).collect();

    let mut patches = Vec::new();
    for node in prev {
        if !next_ids.contains(node.id.as_str()) {
            patches.push(AriaDomPatch::Remove {
                id: node.id.clone(),
            });
        }
    }
    for (index, node) in next.iter().enumerate() {
        match prev_map.get(node.id.as_str()) {
            None => patches.push(AriaDomPatch::Insert {
                index,
                node: node.clone(),
            }),
            Some(old) if **old != *node => {
                patches.push(AriaDomPatch::Update { node: node.clone() })
            }
            Some(_) => {}
        }
    }
    patches
}

/// 将单条镜像节点属性幂等写入 DOM 元素,并清理已失效的可选属性。
#[cfg(target_arch = "wasm32")]
fn apply_aria_attributes(el: &web_sys::Element, node: &AriaMirrorNode) {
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

    let desired_ids: BTreeSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    let mut existing: BTreeMap<String, web_sys::Element> = BTreeMap::new();
    let mut to_remove: Vec<web_sys::Node> = Vec::new();

    let mut cur = container.first_child();
    while let Some(child) = cur {
        let next = child.next_sibling();
        match child.clone().dyn_into::<web_sys::Element>() {
            Ok(el) => match el.get_attribute("data-forma-id") {
                Some(id) if desired_ids.contains(id.as_str()) && !existing.contains_key(&id) => {
                    existing.insert(id, el);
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
        if let Some(el) = existing.get(&node.id) {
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
    fn diff_aria_mirror_emits_no_patches_when_unchanged() {
        let node = AriaMirrorNode {
            id: "1:0".to_owned(),
            role: "button",
            label: "保存".to_owned(),
            focused: true,
            disabled: false,
            checked: None,
        };
        let patches = diff_aria_mirror(std::slice::from_ref(&node), std::slice::from_ref(&node));
        assert!(patches.is_empty());
    }

    #[test]
    fn diff_aria_mirror_detects_remove_update_and_insert() {
        let prev = vec![
            AriaMirrorNode {
                id: "1:0".to_owned(),
                role: "button",
                label: "旧按钮".to_owned(),
                focused: false,
                disabled: false,
                checked: None,
            },
            AriaMirrorNode {
                id: "2:0".to_owned(),
                role: "checkbox",
                label: "同意".to_owned(),
                focused: false,
                disabled: false,
                checked: Some(false),
            },
        ];
        let updated_chk = AriaMirrorNode {
            id: "2:0".to_owned(),
            role: "checkbox",
            label: "同意".to_owned(),
            focused: true,
            disabled: false,
            checked: Some(true),
        };
        let inserted = AriaMirrorNode {
            id: "3:0".to_owned(),
            role: "status",
            label: "已保存".to_owned(),
            focused: false,
            disabled: false,
            checked: None,
        };
        let next = vec![updated_chk.clone(), inserted.clone()];
        let patches = diff_aria_mirror(&prev, &next);
        assert_eq!(
            patches,
            vec![
                AriaDomPatch::Remove {
                    id: "1:0".to_owned()
                },
                AriaDomPatch::Update { node: updated_chk },
                AriaDomPatch::Insert {
                    index: 1,
                    node: inserted
                },
            ]
        );
    }
}
