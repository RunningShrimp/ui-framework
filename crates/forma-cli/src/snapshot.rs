//! `forma snapshot-a11y`:确定性可访问性结构快照(E8;PHASE-10-VERIFY-E8-M1 §3)。
//!
//! 从引擎语义/布局/样式投影一棵**规范化**结构树:遍历按文档序、字段按
//! `serde_json` BTreeMap 字典序、摘要为 canonical JSON 的 SHA-256——同一
//! 引擎状态恒同一字节输出,可作提交基线比对结构与语义漂移。

use std::path::{Path, PathBuf};

use forma_ax::journal::sha256_hex;
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, NodeId};
use serde_json::{Map, Value};

use crate::{CliError, EXIT_OK, EXIT_RUNTIME};

/// 快照产物:规范化树、摘要与节点计数(结构等价口径:不含布局浮点)。
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// 快照来源场景标识。
    pub scene: String,
    /// 规范化语义结构树(字段字典序)。
    pub tree: Value,
    /// canonical JSON 树字节的 SHA-256 十六进制摘要。
    pub sha256: String,
    /// 参与快照的语义节点数。
    pub node_count: u32,
}

impl Snapshot {
    /// 序列化为落盘/比对用的完整 JSON(字段字典序稳定)。
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut root = Map::new();
        root.insert("scene".to_owned(), Value::String(self.scene.clone()));
        root.insert("tree".to_owned(), self.tree.clone());
        root.insert("sha256".to_owned(), Value::String(self.sha256.clone()));
        root.insert("version".to_owned(), Value::from(1));
        root.insert("node_count".to_owned(), Value::from(self.node_count));
        Value::Object(root).to_string()
    }

    /// 与期望快照比对;返回差异行(空 = 一致)。
    #[must_use]
    pub fn diff_against(&self, expected: &Snapshot) -> Vec<String> {
        let mut diff = Vec::new();
        if self.sha256 != expected.sha256 {
            diff.push(format!(
                "sha256 drifted: expected {} got {}",
                expected.sha256, self.sha256
            ));
            if let Some(path) = first_diff_path(&expected.tree, &self.tree, "/tree") {
                diff.push(format!("first drift at {path}"));
            }
        }
        if self.node_count != expected.node_count {
            diff.push(format!(
                "node_count drifted: expected {} got {}",
                expected.node_count, self.node_count
            ));
        }
        diff
    }
}

/// 对引擎当前语义态投影快照(`root` 为场景根)。
///
/// # Errors
///
/// 树遍历失败(子节点查询错误)时透传 [`FormaError`]。
pub fn snapshot_a11y(
    engine: &FrameEngine,
    root: NodeId,
    scene: &str,
) -> Result<Snapshot, FormaError> {
    let tree = project_node(engine, root)?;
    let node_count = u32::try_from(count_nodes(&tree)).unwrap_or(u32::MAX);
    let digest = digest_input(&tree, scene, node_count);
    Ok(Snapshot {
        scene: scene.to_owned(),
        sha256: sha256_hex(digest.as_bytes()),
        tree,
        node_count,
    })
}

/// 摘要输入:除 sha256 外的完整规范 JSON(version/scene/node_count/tree)。
fn digest_input(tree: &Value, scene: &str, node_count: u32) -> String {
    let mut input = Map::new();
    input.insert("node_count".to_owned(), Value::from(u64::from(node_count)));
    input.insert("scene".to_owned(), Value::String(scene.to_owned()));
    input.insert("tree".to_owned(), tree.clone());
    input.insert("version".to_owned(), Value::from(1));
    Value::Object(input).to_string()
}

/// 单节点投影:语义三元组 + 布局盒 + 规范化子树(文档序)。
fn project_node(engine: &FrameEngine, node: NodeId) -> Result<Value, FormaError> {
    let mut object = Map::new();
    object.insert(
        "name".to_owned(),
        Value::String(engine.ax.name(node)?.to_owned()),
    );
    object.insert(
        "role".to_owned(),
        Value::String(format!("{:?}", engine.ax.role(node)?)),
    );
    object.insert(
        "states".to_owned(),
        Value::from(states_words(engine.ax.states(node)?)),
    );
    let mut children = Vec::new();
    for child in engine.tree.children(node)? {
        children.push(project_node(engine, child)?);
    }
    object.insert("children".to_owned(), Value::Array(children));
    Ok(Value::Object(object))
}

/// 在两棵树间找首个差异路径(对象按字典序键、数组按下标;叶子不等即报)。
fn first_diff_path(expected: &Value, actual: &Value, path: &str) -> Option<String> {
    if expected == actual {
        return None;
    }
    if let (Some(expected_object), Some(actual_object)) = (expected.as_object(), actual.as_object())
    {
        let mut keys: Vec<&String> = expected_object.keys().chain(actual_object.keys()).collect();
        keys.sort();
        keys.dedup();
        for key in keys {
            let child_path = format!("{path}/{key}");
            let expected_child = expected_object.get(key).unwrap_or(&Value::Null);
            let actual_child = actual_object.get(key).unwrap_or(&Value::Null);
            if let Some(found) = first_diff_path(expected_child, actual_child, &child_path) {
                return Some(found);
            }
        }
        return Some(path.to_owned());
    }
    if let (Some(expected_items), Some(actual_items)) = (expected.as_array(), actual.as_array()) {
        let len = expected_items.len().max(actual_items.len());
        for index in 0..len {
            let child_path = format!("{path}/[{index}]");
            let expected_child = expected_items.get(index).unwrap_or(&Value::Null);
            let actual_child = actual_items.get(index).unwrap_or(&Value::Null);
            if let Some(found) = first_diff_path(expected_child, actual_child, &child_path) {
                return Some(found);
            }
        }
        return Some(path.to_owned());
    }
    Some(path.to_owned())
}

/// 状态位 → 稳定词表(位名序,见 `AxStates` 定义)。
fn states_words(states: forma_kernel::accesskit::AxStates) -> Vec<&'static str> {
    let mut words = Vec::new();
    let table = [
        (forma_kernel::accesskit::AxStates::FOCUSED, "FOCUSED"),
        (forma_kernel::accesskit::AxStates::DISABLED, "DISABLED"),
        (forma_kernel::accesskit::AxStates::CHECKED, "CHECKED"),
        (forma_kernel::accesskit::AxStates::EXPANDED, "EXPANDED"),
        (forma_kernel::accesskit::AxStates::SELECTED, "SELECTED"),
        (forma_kernel::accesskit::AxStates::REQUIRED, "REQUIRED"),
        (forma_kernel::accesskit::AxStates::READONLY, "READONLY"),
        (
            forma_kernel::accesskit::AxStates::MULTISELECTABLE,
            "MULTISELECTABLE",
        ),
    ];
    for (bit, word) in table {
        if states.intersects(bit) {
            words.push(word);
        }
    }
    words
}

/// 递归计数节点(含自身)。
fn count_nodes(tree: &Value) -> usize {
    let mut total = 1;
    if let Some(children) = tree.get("children").and_then(Value::as_array) {
        for child in children {
            total += count_nodes(child);
        }
    }
    total
}

/// `snapshot-a11y` 子命令:投影 + 可选 `--out` 落盘 + 可选 `--expect` 比对。
///
/// 返回面向用户的报告文本与退出码(漂移/基线缺失 = [`crate::EXIT_RUNTIME`])。
///
/// # Errors
///
/// 场景投影失败或文件 IO 失败时透传 [`CliError`]。
pub fn run(
    engine: &FrameEngine,
    root: NodeId,
    scene: &str,
    out: Option<PathBuf>,
    expect: Option<PathBuf>,
) -> Result<(String, i32), CliError> {
    let snapshot = snapshot_a11y(engine, root, scene)?;
    let mut text = format!(
        "snapshot-a11y: {} nodes sha256={}\n",
        snapshot.node_count, snapshot.sha256
    );
    if let Some(path) = &out {
        write_snapshot(path, &snapshot)?;
        text.push_str(&format!("written: {}\n", path.display()));
    }
    let code = if let Some(path) = &expect {
        let expected = read_snapshot(path)?;
        let diff = snapshot.diff_against(&expected);
        if diff.is_empty() {
            text.push_str("expect: match\n");
            EXIT_OK
        } else {
            for line in &diff {
                text.push_str(line);
                text.push('\n');
            }
            text.push_str("expect: DRIFT\n");
            EXIT_RUNTIME
        }
    } else {
        EXIT_OK
    };
    Ok((text, code))
}

/// 快照 JSON 落盘(父目录须已存在)。
fn write_snapshot(path: &Path, snapshot: &Snapshot) -> Result<(), CliError> {
    std::fs::write(path, snapshot.to_json())
        .map_err(|e| CliError::usage(&format!("cannot write {}: {e}", path.display())))
}

/// 读取期望快照并解析;缺失/损坏按工具判负语义报 [`crate::EXIT_RUNTIME`] 族错误。
fn read_snapshot(path: &Path) -> Result<Snapshot, CliError> {
    let raw = std::fs::read_to_string(path).map_err(|e| {
        CliError::usage(&format!(
            "baseline missing or unreadable {}: {e}",
            path.display()
        ))
    })?;
    let value: Value = serde_json::from_str(&raw)
        .map_err(|e| CliError::usage(&format!("baseline malformed {}: {e}", path.display())))?;
    let tree = value.get("tree").cloned().ok_or_else(|| {
        CliError::usage(&format!("baseline missing tree field: {}", path.display()))
    })?;
    let sha256 = value
        .get("sha256")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            CliError::usage(&format!(
                "baseline missing sha256 field: {}",
                path.display()
            ))
        })?
        .to_owned();
    let node_count = value
        .get("node_count")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            CliError::usage(&format!(
                "baseline missing node_count field: {}",
                path.display()
            ))
        })?;
    let scene = value
        .get("scene")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    // E8-F1:期望文件自身自洽校验——重算 tree/scene/node_count 的摘要并与存储
    // sha256 对拍;基线被改而未同步哈希(手工合并/误编辑/位翻转)在此即红,
    // 防止「内容篡改 + 哈希字段不动」静默假绿。
    let node_count = u32::try_from(node_count).unwrap_or(u32::MAX);
    let recomputed = sha256_hex(digest_input(&tree, &scene, node_count).as_bytes());
    if recomputed != sha256 {
        return Err(CliError::usage(&format!(
            "baseline corrupt (stored sha256 {} != recomputed {}): {}",
            sha256,
            recomputed,
            path.display()
        )));
    }
    Ok(Snapshot {
        scene,
        tree,
        sha256,
        node_count,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::demo::{VIEWPORT_HEIGHT, VIEWPORT_WIDTH, build_demo_scene, tick_scene};
    use forma_layout::Size;

    fn demo_engine() -> (FrameEngine, crate::demo::DemoScene) {
        let mut engine = FrameEngine::new(Size {
            width: VIEWPORT_WIDTH,
            height: VIEWPORT_HEIGHT,
        });
        let scene = build_demo_scene(&mut engine).unwrap();
        tick_scene(&mut engine, scene.root).unwrap();
        (engine, scene)
    }

    #[test]
    fn snapshot_is_deterministic_and_counts_nodes() {
        let (engine, scene) = demo_engine();
        let first = snapshot_a11y(&engine, scene.root, "forma-demo").unwrap();
        let second = snapshot_a11y(&engine, scene.root, "forma-demo").unwrap();
        assert_eq!(first, second);
        assert_eq!(first.node_count, 9);
        assert_eq!(first.sha256.len(), 64);
    }

    #[test]
    fn states_projection_lists_checked_bit() {
        let (engine, scene) = demo_engine();
        let snap = snapshot_a11y(&engine, scene.root, "forma-demo").unwrap();
        let raw = snap.to_json();
        assert!(raw.contains("\"CHECKED\""));
        assert!(raw.contains("\"demo-option\""));
    }

    #[test]
    fn diff_reports_hash_drift_only() {
        let (engine, scene) = demo_engine();
        let snap = snapshot_a11y(&engine, scene.root, "forma-demo").unwrap();
        let mut expected = snap.clone();
        expected.sha256 = "0".repeat(64);
        let diff = snap.diff_against(&expected);
        assert_eq!(diff.len(), 1);
        assert!(diff[0].starts_with("sha256 drifted"));
    }

    #[test]
    fn run_expect_mismatch_exits_runtime() {
        let (engine, scene) = demo_engine();
        let dir = std::env::temp_dir().join("forma-e8-snapshot-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let baseline = dir.join("baseline.json");
        let (_text, code) = run(&engine, scene.root, "forma-demo", None, None).unwrap();
        assert_eq!(code, EXIT_OK);
        // 写入真实基线:先 --out 落盘再 --expect 比对一致。
        let (_t, code_out) = run(
            &engine,
            scene.root,
            "forma-demo",
            Some(baseline.clone()),
            None,
        )
        .unwrap();
        assert_eq!(code_out, EXIT_OK);
        let (_t2, code_match) = run(
            &engine,
            scene.root,
            "forma-demo",
            None,
            Some(baseline.clone()),
        )
        .unwrap();
        assert_eq!(code_match, EXIT_OK);
        // E8-F1:篡改摘要字段 → 自洽校验红(corrupt, Err 族 exit 1)。
        let mut raw = std::fs::read_to_string(&baseline).unwrap();
        raw = raw.replace("\"sha256\":\"", "\"sha256\":\"0000");
        std::fs::write(&baseline, raw).unwrap();
        let outcome_hash = run(
            &engine,
            scene.root,
            "forma-demo",
            None,
            Some(baseline.clone()),
        );
        assert!(matches!(&outcome_hash, Err(e) if e.code == EXIT_RUNTIME));
        // 内容漂移且哈希自洽重算 → diff 路径 exit 1(漂移检测本身可用)。
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&baseline).unwrap()).unwrap();
        {
            let object = value.as_object_mut().unwrap();
            let scene_name = object
                .get("scene")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown")
                .to_owned();
            let node_count = object
                .get("node_count")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            let tree = object.get_mut("tree").unwrap();
            let header = tree
                .get_mut("children")
                .unwrap()
                .as_array_mut()
                .unwrap()
                .first_mut()
                .unwrap()
                .as_object_mut()
                .unwrap();
            header.insert(
                "name".to_owned(),
                serde_json::Value::String("demo-header-x".to_owned()),
            );
            let digest = digest_input(
                tree,
                &scene_name,
                u32::try_from(node_count).unwrap_or(u32::MAX),
            );
            object.insert(
                "sha256".to_owned(),
                serde_json::Value::String(sha256_hex(digest.as_bytes())),
            );
        }
        std::fs::write(&baseline, value.to_string()).unwrap();
        let (_t3, code_drift) =
            run(&engine, scene.root, "forma-demo", None, Some(baseline)).unwrap();
        assert_eq!(code_drift, EXIT_RUNTIME);
        // 缺失基线 → 同族错误。
        let outcome_missing = run(
            &engine,
            scene.root,
            "forma-demo",
            None,
            Some(dir.join("absent.json")),
        );
        assert!(matches!(&outcome_missing, Err(e) if e.code == EXIT_RUNTIME));
    }

    #[test]
    fn tampered_baseline_content_reports_corrupt() {
        // E8-F1 回归:改 tree 内容但不动 sha256 字段 → 不得静默 match。
        let (engine, scene) = demo_engine();
        let dir = std::env::temp_dir().join("forma-e8-snapshot-corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let baseline = dir.join("baseline.json");
        run(
            &engine,
            scene.root,
            "forma-demo",
            Some(baseline.clone()),
            None,
        )
        .unwrap();
        let mut raw = std::fs::read_to_string(&baseline).unwrap();
        raw = raw.replace("demo-header", "tampered-header");
        std::fs::write(&baseline, raw).unwrap();
        let outcome = run(&engine, scene.root, "forma-demo", None, Some(baseline));
        assert!(
            matches!(&outcome, Err(e) if e.code == EXIT_RUNTIME),
            "内容篡改必须被自洽校验拦截: {outcome:?}"
        );
    }
}
