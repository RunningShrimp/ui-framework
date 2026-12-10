//! `forma inspect`:CLI 侧一次性导出紧凑语义快照或增量 Diff(ai-native §7.4 L257)。
//!
//! M1 数据源是内置确定性示例场景(与 [`crate::bench`] 的引擎装配同构,不装渲染
//! 后端——inspect 只读语义面);`--root` 的 `@eN` 下钻留 M2(需要 dev 会话解析面)。

use forma_engine::FrameEngine;
use forma_kernel::compact::{CompactProjector, MAX_COMPACT_NODES, render_compact_from};
use forma_kernel::{FormaError, InsertPos, ReactiveGraph, Role};
use forma_layout::Size;

/// 引擎视口(与 bench 一致;无渲染后端,只影响布局)。
const VIEWPORT_W: f32 = 320.0;
const VIEWPORT_H: f32 = 480.0;

/// `forma inspect` 配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InspectConfig {
    /// 第二轮投影前切换首项状态,输出增量 Diff 而非全量快照。
    pub diff: bool,
    /// 列表项数(决定场景规模,`1..=MAX_COMPACT_NODES`;规范样例 80)。
    pub max_nodes: usize,
}

impl Default for InspectConfig {
    fn default() -> Self {
        Self {
            diff: false,
            max_nodes: 80,
        }
    }
}

/// 构建示例场景并跑一帧:根列 + List 容器 + items 个 ListItem。
pub(crate) fn build_scene(engine: &mut FrameEngine, items: usize) -> Result<NodeIds, FormaError> {
    let root = engine.tree.create_node();
    let list = engine.tree.create_node();
    engine.tree.insert_child(root, list, InsertPos::Append)?;

    let mut first_item = None;
    for index in 0..items {
        let item = engine.tree.create_node();
        engine.tree.insert_child(list, item, InsertPos::Append)?;
        engine
            .ax
            .register(item, Role::ListItem, format!("第 {} 项", index + 1))?;
        first_item.get_or_insert(item);
    }
    Ok(NodeIds {
        root,
        list,
        first_item,
    })
}

/// 场景里的关键节点。
pub(crate) struct NodeIds {
    pub(crate) root: forma_kernel::NodeId,
    pub(crate) list: forma_kernel::NodeId,
    pub(crate) first_item: Option<forma_kernel::NodeId>,
}

/// 执行一次 inspect,返回要打印的紧凑快照或增量 Diff 文本。
pub fn run_inspect(config: &InspectConfig) -> Result<String, FormaError> {
    let mut engine = FrameEngine::new(Size {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
    });
    let scene = build_scene(&mut engine, config.max_nodes)?;
    engine.ax.register(scene.list, Role::List, "示例列表")?;
    let graph = ReactiveGraph::new();
    engine.tick(&graph, scene.root)?;

    if config.diff {
        let mut projector = CompactProjector::default();
        let _ =
            projector.snapshot_from(&engine.tree, &engine.ax, None, |node| engine.hit_rect(node));
        if let Some(item) = scene.first_item {
            engine
                .ax
                .update_states(item, forma_kernel::accesskit::AxStates::CHECKED)?;
        }
        let projection =
            projector.snapshot_from(&engine.tree, &engine.ax, None, |node| engine.hit_rect(node));
        Ok(projection
            .diff
            .map(|diff| diff.render())
            .unwrap_or_else(|| String::from("no changes")))
    } else {
        let snapshot =
            render_compact_from(&engine.tree, &engine.ax, None, |node| engine.hit_rect(node));
        Ok(snapshot.render())
    }
}

/// 校验 `--max-nodes`(规范样例 80,内核上限 [`MAX_COMPACT_NODES`])。
pub fn validate(config: &InspectConfig) -> Result<(), String> {
    if config.max_nodes == 0
        || config.max_nodes > usize::try_from(MAX_COMPACT_NODES).unwrap_or(usize::MAX)
    {
        return Err(format!(
            "--max-nodes must be between 1 and {MAX_COMPACT_NODES}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn max_nodes_out_of_range_is_rejected() {
        assert!(
            validate(&InspectConfig {
                diff: false,
                max_nodes: 0,
            })
            .is_err()
        );
        assert!(
            validate(&InspectConfig {
                diff: false,
                max_nodes: 151,
            })
            .is_err()
        );
        assert!(validate(&InspectConfig::default()).is_ok());
    }

    #[test]
    fn compact_output_contains_list_anchor_and_counts() {
        let output = run_inspect(&InspectConfig {
            diff: false,
            max_nodes: 4,
        })
        .unwrap();
        assert!(output.contains("role: listbox"));
        assert!(output.contains("role: option"));
        assert!(output.contains("count: 4"));
        assert!(output.contains("\"第 1 项\""));
    }

    #[test]
    fn diff_output_marks_first_item_state_change() {
        let output = run_inspect(&InspectConfig {
            diff: true,
            max_nodes: 4,
        })
        .unwrap();
        assert!(output.contains("checked"));
        assert!(output.contains("@"));
    }
}
