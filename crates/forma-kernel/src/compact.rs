//! @eN 紧凑快照渲染器(core-engine §6.3.1 L516 / §7.3 L760)。
//!
//! 内核级 P7 消费基元:从 [`AccessibilityTree`] 投影出强制紧凑的语义快照——
//! 仅输出交互节点、语义标题与语义容器锚点,`NodeId` 压缩为 `@e1..@eN` 短引用,
//! 默认受节点上限 [`MAX_COMPACT_NODES`] 与 token 预算 [`MAX_COMPACT_TOKENS`]
//! 双重熔断,截断时附带按 `NodeId` 钻取的精确提示;[`CompactProjector`]
//! 维护上一快照以产出相对增量 [`CompactDiff`](L516:后续轮次默认仅增量 Diff)。
//!
//! 布局派生字段 `hit_rect` 属 L1/L2 数据,内核镜像不含:投影时由上层经
//! [`render_compact_with`] 的矩形提供者注入(策略留在内核——仅交互角色取矩形)。

use crate::accesskit::{AccessibilityTree, AxStates, Role};
use crate::events::ActionIntent;
use crate::id::NodeId;
use alloc::string::String;
use alloc::vec::Vec;

/// 单快照默认节点上限(L516:默认 `150` 节点)。
pub const MAX_COMPACT_NODES: u32 = 150;

/// 单快照默认 token 预算(L516:`≤ 2,500 Tokens`)。
pub const MAX_COMPACT_TOKENS: u32 = 2500;

/// 确定性 token 估算:每 [`CHARS_PER_TOKEN`] 字符折 1 token(上取整)。
pub const CHARS_PER_TOKEN: usize = 4;

/// 快照中的单个锚点条目。
///
/// `eid` 为本次快照内的短引用编号(1 起);`node` 是反查真相源(SSOT)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompactEntry {
    /// 本快照内短引用编号 `@eN`(从 1 递增)。
    pub eid: u32,
    /// 对应语义树节点(SSOT 反查键)。
    pub node: NodeId,
    /// 语义角色。
    pub role: Role,
    /// 可访问名。
    pub name: String,
    /// 状态位掩码。
    pub states: AxStates,
    /// 动作意图(§7.3 L773:非默认值渲染为 `intent:` 键)。
    pub intent: ActionIntent,
    /// 命中矩形 `[x, y, w, h]`(逻辑像素取整,相对根节点;§7.3 L773)。
    /// 仅交互角色携带;无布局或非交互角色为 `None`。
    pub hit_rect: Option<[i32; 4]>,
    /// 是否可聚焦:交互角色且未禁用。
    pub focusable: bool,
}

/// 一次投影输出:全量快照 + 相对上一快照的增量(首轮 `None`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Projection {
    /// 本次紧凑快照。
    pub snapshot: CompactSnapshot,
    /// 相对上一快照的增量 Diff;首轮投影为 `None`。
    pub diff: Option<CompactDiff>,
}

/// 紧凑快照(§7.3 形制)。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CompactSnapshot {
    /// 入选锚点(按 `NodeId` 全序,eid 连续)。
    pub nodes: Vec<CompactEntry>,
    /// 语义树全部注册节点数(表头 `共 sel/total 节点` 的分母)。
    pub total_registered: u32,
    /// 实际入选节点数(分母见 [`CompactSnapshot::total_registered`])。
    pub selected: u32,
    /// 是否因节点上限或 token 预算截断。
    pub truncated: bool,
    /// 截断时的按 `NodeId` 定向钻取提示。
    pub drill_hint: Option<String>,
}

/// 相对上一快照的增量 Diff(以 `NodeId` 为键)。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CompactDiff {
    /// 新增锚点(next 侧条目,含新 eid)。
    pub added: Vec<CompactEntry>,
    /// 移除锚点(仅存反查键与语义,不再占用 eid)。
    pub removed: Vec<(NodeId, Role, String)>,
    /// 内容变更锚点(next 侧条目)。
    pub changed: Vec<CompactEntry>,
}

/// @eN 紧凑投影器:维护上一快照,P7 轮次默认产出增量 Diff。
#[derive(Clone, Debug, Default)]
pub struct CompactProjector {
    last: Option<CompactSnapshot>,
}

/// 语义容器角色:自带结构语义,是 `@eN` 下钻与 landmark 的落点
/// (core-engine §7.3 L770–772 样例的 `listbox` / `option` 条目)。
///
/// `Generic` / `Text` / `Image` 不属于此列:样例的 `共 6/38 节点` 不含静态文本
/// 与图片,`Generic` 没有结构语义(放进来等于全量倾倒,违背 §6.3.1)。
fn is_semantic_container(role: Role) -> bool {
    matches!(
        role,
        Role::List | Role::ListItem | Role::Navigation | Role::TabPanel | Role::Dialog
    )
}

/// 语义锚点过滤(L516:仅输出交互节点、语义标题与关键状态文本;
/// §7.3 样例另含 `listbox` / `option` 语义容器条目)。
fn is_anchor(role: Role) -> bool {
    role.is_interactive() || role == Role::Heading || is_semantic_container(role)
}

/// YAML 形制中的名称转义(引号与反斜杠)。
fn escape_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch == '"' || ch == '\\' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// 渲染单个条目为 §7.3 YAML 形制体(`"@eN": { ... }`,不含缩进与项目符)。
fn format_entry_body(entry: &CompactEntry) -> String {
    let mut line = alloc::format!(
        "\"@e{}\": {{ role: {}, name: \"{}\"",
        entry.eid,
        entry.role,
        escape_name(&entry.name)
    );
    // 非默认意图紧跟 name(§7.3 L773 的键序:role → name → intent → hit_rect)。
    match entry.intent {
        ActionIntent::Primary => {}
        ActionIntent::Secondary => line.push_str(", intent: secondary"),
        ActionIntent::Destructive => line.push_str(", intent: destructive"),
    }
    if let Some([x, y, w, h]) = entry.hit_rect {
        line.push_str(&alloc::format!(", hit_rect: [{x}, {y}, {w}, {h}]"));
    }
    if entry.focusable {
        line.push_str(", focusable: true");
    }
    // 关键状态文本:固定顺序输出非默认位(确定性渲染)。
    const ORDERED: [(AxStates, &str); 8] = [
        (AxStates::DISABLED, "disabled"),
        (AxStates::FOCUSED, "focused"),
        (AxStates::CHECKED, "checked"),
        (AxStates::EXPANDED, "expanded"),
        (AxStates::SELECTED, "selected"),
        (AxStates::REQUIRED, "required"),
        (AxStates::READONLY, "readonly"),
        (AxStates::MULTISELECTABLE, "multiselectable"),
    ];
    for (bit, label) in ORDERED {
        if entry.states.intersects(bit) {
            line.push_str(", ");
            line.push_str(label);
            line.push_str(": true");
        }
    }
    line.push_str(" }");
    line
}

/// 渲染单个条目为 §7.3 YAML 形制行(含两空格缩进与项目符)。
fn format_entry(entry: &CompactEntry) -> String {
    alloc::format!("  - {}", format_entry_body(entry))
}

/// 确定性 token 估算:总字符数除以 [`CHARS_PER_TOKEN`] 上取整。
fn estimate_tokens(text: &str) -> u32 {
    let chars = text.chars().count() as u32;
    chars.div_ceil(CHARS_PER_TOKEN as u32)
}

/// 表头行(`共 sel/total 节点`):渲染与 token 预算共用同一份文本。
fn header_line(selected: u32, total_registered: u32) -> String {
    alloc::format!(
        "nodes: # 仅输出交互与语义锚点(共 {selected}/{total_registered} 节点;如需展开请按 NodeId 查询)\n"
    )
}

/// 截断时追加的钻取提示行(含 `# ` 前缀与换行)。
fn drill_hint_line(next_node: NodeId) -> String {
    alloc::format!("# {}\n", drill_hint(next_node))
}

impl CompactSnapshot {
    /// 渲染为 §7.3 YAML 形制文本(表头含 `共 sel/total 节点` 与钻取提示)。
    pub fn render(&self) -> String {
        let mut out = header_line(self.selected, self.total_registered);
        for entry in &self.nodes {
            out.push_str(&format_entry(entry));
            out.push('\n');
        }
        if let Some(hint) = &self.drill_hint {
            out.push_str("# ");
            out.push_str(hint);
            out.push('\n');
        }
        out
    }

    /// 确定性 token 估算(渲染文本按 [`CHARS_PER_TOKEN`] 折算)。
    pub fn token_estimate(&self) -> u32 {
        estimate_tokens(&self.render())
    }
}

/// 从语义树投影一次紧凑快照(不带布局矩形)。
///
/// 等价于 [`render_compact_with`] 传入恒 `None` 的矩形提供者。
pub fn render_compact(tree: &AccessibilityTree) -> CompactSnapshot {
    render_compact_with(tree, |_| None)
}

/// 从语义树投影一次紧凑快照,交互锚点的 `hit_rect` 取自 `rect_of`。
///
/// 矩形策略留在内核:仅交互角色向 `rect_of` 取值,`Heading` 与语义容器永不携带。
/// 双重熔断:节点数超过 [`MAX_COMPACT_NODES`] 或累计 token 超过
/// [`MAX_COMPACT_TOKENS`] 即截断并记录首个落选节点作为钻取提示。
pub fn render_compact_with(
    tree: &AccessibilityTree,
    mut rect_of: impl FnMut(NodeId) -> Option<[i32; 4]>,
) -> CompactSnapshot {
    let mut snapshot = CompactSnapshot {
        total_registered: tree.len() as u32,
        ..CompactSnapshot::default()
    };
    let mut rendered = String::new();
    for (node, entry) in tree.entries() {
        if !is_anchor(entry.role) {
            continue;
        }
        let eid = snapshot.selected + 1;
        if eid > MAX_COMPACT_NODES {
            snapshot.truncated = true;
            snapshot.drill_hint = Some(drill_hint(node));
            break;
        }
        let interactive = entry.role.is_interactive();
        let candidate = CompactEntry {
            eid,
            node,
            role: entry.role,
            name: entry.name,
            states: entry.states,
            intent: entry.intent,
            hit_rect: if interactive { rect_of(node) } else { None },
            focusable: interactive && !entry.states.intersects(AxStates::DISABLED),
        };
        let line = format_entry(&candidate);
        rendered.push_str(&line);
        rendered.push('\n');
        // 预算按发布文本计:条目正文 + 表头 + (截断时的)钻取提示行。
        let overhead = estimate_tokens(&header_line(eid, snapshot.total_registered))
            + estimate_tokens(&drill_hint_line(node));
        if estimate_tokens(&rendered) + overhead > MAX_COMPACT_TOKENS {
            snapshot.truncated = true;
            snapshot.drill_hint = Some(drill_hint(node));
            break;
        }
        snapshot.selected = eid;
        snapshot.nodes.push(candidate);
    }
    snapshot
}

/// 截断钻取提示(L516:按子树 `NodeId` 的精确查询提示)。
fn drill_hint(next_node: NodeId) -> String {
    alloc::format!(
        "已截断:达到节点上限或 token 预算;请按 NodeId(index={},generation={})定向钻取",
        next_node.index,
        next_node.generation
    )
}

impl CompactProjector {
    /// 投影一轮(不带布局矩形):首轮返回全量快照;后续返回相对上一轮的增量 Diff。
    pub fn snapshot(&mut self, tree: &AccessibilityTree) -> Projection {
        self.snapshot_with(tree, |_| None)
    }

    /// 投影一轮,交互锚点矩形取自 `rect_of`(规则同 [`render_compact_with`])。
    pub fn snapshot_with(
        &mut self,
        tree: &AccessibilityTree,
        rect_of: impl FnMut(NodeId) -> Option<[i32; 4]>,
    ) -> Projection {
        let current = render_compact_with(tree, rect_of);
        let diff = self.last.as_ref().map(|last| render_diff(last, &current));
        self.last = Some(current.clone());
        Projection {
            snapshot: current,
            diff,
        }
    }
}

/// 渲染两份快照的增量 Diff(键:`NodeId`)。
///
/// `changed` 携带 next 侧条目(新 eid);`removed` 仅保留反查键与语义。
pub fn render_diff(prev: &CompactSnapshot, next: &CompactSnapshot) -> CompactDiff {
    let mut diff = CompactDiff::default();
    let mut prev_iter = prev.nodes.iter().peekable();
    for entry in &next.nodes {
        while let Some(p) = prev_iter.peek() {
            match p.node.cmp(&entry.node) {
                core::cmp::Ordering::Less => {
                    diff.removed.push((p.node, p.role, p.name.clone()));
                    prev_iter.next();
                }
                core::cmp::Ordering::Equal => {
                    if p != &entry {
                        diff.changed.push(entry.clone());
                    }
                    prev_iter.next();
                    break;
                }
                core::cmp::Ordering::Greater => break,
            }
        }
        if prev_iter.peek().map(|p| p.node) != Some(entry.node) {
            // 未命中相等项:next 有 prev 无 → 新增。
            let matched = prev.nodes.iter().any(|p| p.node == entry.node);
            if !matched {
                diff.added.push(entry.clone());
            }
        }
    }
    for p in prev_iter {
        diff.removed.push((p.node, p.role, p.name.clone()));
    }
    diff
}

impl CompactDiff {
    /// 渲染为 `+ / - / ~` 前缀的增量文本(确定性顺序)。
    pub fn render(&self) -> String {
        let mut out = String::new();
        for entry in &self.added {
            out.push_str("+ ");
            out.push_str(&format_entry_body(entry));
            out.push('\n');
        }
        for (node, role, name) in &self.removed {
            out.push_str(&alloc::format!(
                "- #{}(generation {}) {} \"{}\"\n",
                node.index,
                node.generation,
                role,
                escape_name(name)
            ));
        }
        for entry in &self.changed {
            out.push_str("~ ");
            out.push_str(&format_entry_body(entry));
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    fn node(index: u32) -> NodeId {
        NodeId {
            index,
            generation: 0,
        }
    }

    #[test]
    fn only_interactive_and_headings_are_anchored() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "归档".to_string())
            .unwrap();
        tree.register(node(2), Role::Text, "说明文字".to_string())
            .unwrap();
        tree.register(node(3), Role::Generic, "容器".to_string())
            .unwrap();
        tree.register(node(4), Role::Heading, "工作区项目".to_string())
            .unwrap();
        let snapshot = render_compact(&tree);
        assert_eq!(snapshot.total_registered, 4);
        assert_eq!(snapshot.selected, 2);
        assert!(snapshot.nodes.iter().all(|e| is_anchor(e.role)));
        assert!(!snapshot.truncated);
    }

    // AX-M12:语义容器角色进锚点(§7.3 样例的 listbox/option),静态文本与图片不进。
    #[test]
    fn semantic_containers_are_anchors() {
        let mut tree = AccessibilityTree::default();
        for (index, role, name) in [
            (1, Role::List, "项目列表"),
            (2, Role::ListItem, "FormaUI Core"),
            (3, Role::Navigation, "主导航"),
            (4, Role::TabPanel, "详情页"),
            (5, Role::Dialog, "确认删除"),
            (6, Role::Generic, "容器"),
            (7, Role::Text, "说明文字"),
            (8, Role::Image, "封面"),
        ] {
            tree.register(node(index), role, name.to_string()).unwrap();
        }
        let snapshot = render_compact(&tree);
        assert_eq!(snapshot.total_registered, 8);
        assert_eq!(snapshot.selected, 5, "Generic/Text/Image 不进锚点");
        let roles: Vec<Role> = snapshot.nodes.iter().map(|entry| entry.role).collect();
        assert_eq!(
            roles,
            [
                Role::List,
                Role::ListItem,
                Role::Navigation,
                Role::TabPanel,
                Role::Dialog,
            ]
        );
        assert!(snapshot.nodes.iter().all(|entry| !entry.focusable));
    }

    // AX-M12 §3.1:矩形与可聚焦仍只属于交互角色;列表项的 selected 位随条目输出。
    #[test]
    fn semantic_containers_never_carry_hit_rect() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::List, "项目列表".to_string())
            .unwrap();
        tree.register(node(2), Role::ListItem, "FormaUI Core".to_string())
            .unwrap();
        tree.register(node(3), Role::Button, "归档".to_string())
            .unwrap();
        tree.update_states(node(2), AxStates::SELECTED).unwrap();
        let mut asked = Vec::new();
        let rendered = render_compact_with(&tree, |n| {
            asked.push(n);
            Some([0, 0, 1, 1])
        })
        .render();
        // 矩形策略不变:只有交互角色向提供者取值。
        assert_eq!(asked, vec![node(3)]);
        assert!(rendered.contains("\"@e1\": { role: list, name: \"项目列表\" }"));
        assert!(
            rendered
                .contains("\"@e2\": { role: list_item, name: \"FormaUI Core\", selected: true }")
        );
    }

    #[test]
    fn eid_assignment_is_sequential_by_node_order() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(3), Role::Button, "b".to_string())
            .unwrap();
        tree.register(node(1), Role::Heading, "h".to_string())
            .unwrap();
        let snapshot = render_compact(&tree);
        assert_eq!(snapshot.nodes[0].eid, 1);
        assert_eq!(snapshot.nodes[0].name, "h");
        assert_eq!(snapshot.nodes[1].eid, 2);
        assert_eq!(snapshot.nodes[1].name, "b");
    }

    #[test]
    fn focusable_is_interactive_and_not_disabled() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "ok".to_string())
            .unwrap();
        tree.update_states(node(1), AxStates::DISABLED).unwrap();
        tree.register(node(2), Role::Heading, "标题".to_string())
            .unwrap();
        let snapshot = render_compact(&tree);
        assert!(!snapshot.nodes[0].focusable);
        assert!(!snapshot.nodes[1].focusable);
        let rendered = snapshot.render();
        assert!(rendered.contains("disabled: true"));
        assert!(!rendered.contains("focusable: true"));
    }

    #[test]
    fn render_matches_spec_sample_shape() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Heading, "工作区项目".to_string())
            .unwrap();
        tree.register(node(2), Role::TextInput, "搜索项目".to_string())
            .unwrap();
        let rendered = render_compact(&tree).render();
        assert!(rendered.contains("\"@e1\": { role: heading, name: \"工作区项目\" }"));
        assert!(rendered.contains("focusable: true"));
        assert!(rendered.contains("共 2/2 节点"));
    }

    /// 经唯一写入口(帧末批量发布)声明意图。
    fn publish_intents(tree: &mut AccessibilityTree, intents: &[(NodeId, ActionIntent)]) {
        let map: alloc::collections::BTreeMap<NodeId, ActionIntent> =
            intents.iter().copied().collect();
        tree.sync_action_intents(&map);
    }

    #[test]
    fn non_default_intent_is_rendered_after_name() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "归档项目".to_string())
            .unwrap();
        tree.register(node(2), Role::Button, "取消".to_string())
            .unwrap();
        tree.register(node(3), Role::Button, "保存".to_string())
            .unwrap();
        publish_intents(
            &mut tree,
            &[
                (node(1), ActionIntent::Destructive),
                (node(2), ActionIntent::Secondary),
            ],
        );
        let rendered = render_compact(&tree).render();
        assert!(rendered.contains(
            "\"@e1\": { role: button, name: \"归档项目\", intent: destructive, focusable: true }"
        ));
        assert!(rendered.contains("name: \"取消\", intent: secondary, focusable: true"));
        assert!(rendered.contains("\"@e3\": { role: button, name: \"保存\", focusable: true }"));
    }

    #[test]
    fn intent_change_appears_in_diff() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "删除".to_string())
            .unwrap();
        let prev = render_compact(&tree);
        publish_intents(&mut tree, &[(node(1), ActionIntent::Destructive)]);
        let next = render_compact(&tree);
        let diff = render_diff(&prev, &next);
        assert_eq!(diff.changed.len(), 1);
        assert!(diff.added.is_empty() && diff.removed.is_empty());
        assert!(diff.render().contains(
            "~ \"@e1\": { role: button, name: \"删除\", intent: destructive, focusable: true }"
        ));
    }

    #[test]
    fn hit_rect_rendered_after_intent_for_interactive_roles() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "归档项目".to_string())
            .unwrap();
        publish_intents(&mut tree, &[(node(1), ActionIntent::Destructive)]);
        let rendered = render_compact_with(&tree, |_| Some([340, 128, 168, 36])).render();
        assert!(rendered.contains(
            "\"@e1\": { role: button, name: \"归档项目\", intent: destructive, hit_rect: [340, 128, 168, 36], focusable: true }"
        ));
    }

    #[test]
    fn heading_never_carries_hit_rect() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Heading, "工作区项目".to_string())
            .unwrap();
        tree.register(node(2), Role::Button, "确定".to_string())
            .unwrap();
        let mut asked = Vec::new();
        let snapshot = render_compact_with(&tree, |n| {
            asked.push(n);
            Some([0, 0, 1, 1])
        });
        // 矩形策略在内核:只有交互角色向提供者取值。
        assert_eq!(asked, vec![node(2)]);
        assert_eq!(snapshot.nodes[0].hit_rect, None);
        assert_eq!(snapshot.nodes[1].hit_rect, Some([0, 0, 1, 1]));
    }

    #[test]
    fn hit_rect_change_appears_in_diff() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "删除".to_string())
            .unwrap();
        let prev = render_compact_with(&tree, |_| Some([0, 0, 10, 10]));
        let next = render_compact_with(&tree, |_| Some([0, 20, 10, 10]));
        let diff = render_diff(&prev, &next);
        assert_eq!(diff.changed.len(), 1);
        assert!(diff.added.is_empty() && diff.removed.is_empty());
        assert!(diff.render().contains(
            "~ \"@e1\": { role: button, name: \"删除\", hit_rect: [0, 20, 10, 10], focusable: true }"
        ));
    }

    #[test]
    fn rects_count_against_token_budget() {
        let mut tree = AccessibilityTree::default();
        for i in 0..MAX_COMPACT_NODES {
            tree.register(node(i), Role::Button, alloc::format!("按钮{i}"))
                .unwrap();
        }
        // 不带矩形:150 条装得下;带矩形后每条约多 7 个估算 token,预算先于节点上限熔断。
        assert_eq!(render_compact(&tree).selected, MAX_COMPACT_NODES);
        let snapshot = render_compact_with(&tree, |_| Some([12, 34, 100, 40]));
        assert!(snapshot.truncated);
        assert!(snapshot.selected < MAX_COMPACT_NODES);
        assert!(snapshot.token_estimate() <= MAX_COMPACT_TOKENS);
        assert!(snapshot.nodes.iter().all(|e| e.hit_rect.is_some()));
    }

    #[test]
    fn projector_snapshot_with_tracks_rect_changes() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "删除".to_string())
            .unwrap();
        let mut projector = CompactProjector::default();
        let first = projector.snapshot_with(&tree, |_| Some([0, 0, 10, 10]));
        assert!(first.diff.is_none());
        let second = projector.snapshot_with(&tree, |_| Some([0, 20, 10, 10]));
        let diff = second.diff.expect("次轮携带 Diff 槽位");
        assert_eq!(diff.changed.len(), 1);
    }

    #[test]
    fn node_cap_truncates_with_drill_down_hint() {
        let mut tree = AccessibilityTree::default();
        for i in 0..(MAX_COMPACT_NODES + 10) {
            tree.register(node(i), Role::Heading, alloc::format!("标题{i}"))
                .unwrap();
        }
        let snapshot = render_compact(&tree);
        assert_eq!(snapshot.selected, MAX_COMPACT_NODES);
        assert!(snapshot.truncated);
        let hint = snapshot
            .drill_hint
            .clone()
            .expect("truncated snapshot carries hint");
        // 首个落选节点是 node(150)(0..150 已占满 150 个名额)。
        assert!(hint.contains("index=150"));
        assert_eq!(
            snapshot.token_estimate(),
            snapshot.render().chars().count().div_ceil(CHARS_PER_TOKEN) as u32
        );
    }

    #[test]
    fn token_budget_truncates_before_node_cap() {
        let mut tree = AccessibilityTree::default();
        // 每行约 2020 字符 ≈ 506 token;5 条 ≈ 2530 token 超预算 → 第 5 条截断。
        let long_name = "字".repeat(2000);
        for i in 0..5 {
            tree.register(node(i), Role::Heading, long_name.clone())
                .unwrap();
        }
        let snapshot = render_compact(&tree);
        assert!(snapshot.selected < 5);
        assert!(snapshot.truncated);
        assert!(snapshot.token_estimate() <= MAX_COMPACT_TOKENS);
    }

    #[test]
    fn diff_reports_added_removed_changed() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Heading, "h".to_string())
            .unwrap();
        tree.register(node(2), Role::Button, "旧按钮".to_string())
            .unwrap();
        let prev = render_compact(&tree);
        tree.unregister(node(2)).unwrap();
        tree.register(node(3), Role::Button, "新按钮".to_string())
            .unwrap();
        tree.update_name(node(1), "新标题".to_string()).unwrap();
        let next = render_compact(&tree);
        let diff = render_diff(&prev, &next);
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].name, "新按钮");
        assert_eq!(diff.removed.len(), 1);
        assert_eq!(diff.removed[0].0, node(2));
        assert_eq!(diff.changed.len(), 1);
        assert_eq!(diff.changed[0].name, "新标题");
        let text = diff.render();
        assert!(text.starts_with("+ \"@e2\": { role: button, name: \"新按钮\", focusable: true }"));
        assert!(text.contains("- #2(generation 0) button \"旧按钮\""));
        assert!(text.contains("~ \"@e1\": { role: heading, name: \"新标题\" }"));
    }

    #[test]
    fn identical_snapshots_yield_empty_diff() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "b".to_string())
            .unwrap();
        let prev = render_compact(&tree);
        let next = render_compact(&tree);
        let diff = render_diff(&prev, &next);
        assert!(diff.added.is_empty() && diff.removed.is_empty() && diff.changed.is_empty());
        assert!(diff.render().is_empty());
    }

    #[test]
    fn projector_emits_full_then_incremental() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "b".to_string())
            .unwrap();
        let mut projector = CompactProjector::default();
        let first = projector.snapshot(&tree);
        assert!(first.diff.is_none());
        assert_eq!(first.snapshot.selected, 1);
        tree.register(node(2), Role::Heading, "h".to_string())
            .unwrap();
        let second = projector.snapshot(&tree);
        let diff = second.diff.expect("second projection carries diff");
        assert_eq!(diff.added.len(), 1);
        assert_eq!(second.snapshot.selected, second.snapshot.nodes.len() as u32);
    }
}
