# 对拍 M4 · 文本编辑行为面契约

> 对应规范:`docs/architecture/core-engine-and-ergonomic-api.md` §5.1(行为等价)、§7.2(文本编辑 API);
> 前置:对拍 M1(语义/补丁/像素)、M2(滚动/焦点/审批盾)、M3(键盘焦点与激活)。
> 本轮把「同构」从**交互行为**推进到**文本编辑状态**。

## 1. 范围

两条前端在**同一棵树 + 同一输入序列**下,文本编辑的**状态面**必须一致:

| 断言语义 | Forma-TS(QuickJS) | Forma-Rust(DSL) |
| --- | --- | --- |
| 内容 | `engine.leaf_texts[id].content` | 同左(共用引擎) |
| 光标索引 | `engine.caret[id]` | 同左 |
| 选区锚点 | `engine.text_edit_anchor[id]` | 同左 |
| 光标几何 | `engine.caret_rects[id]` | 同左 |

输入序列:`光标→2` → 插入「中」→ 退格 → `ArrowLeft` → `Shift+ArrowRight` → 插入「Z」。
期望终态:内容 `aZ`(选区被替换)、左右光标/锚点一致。

## 2. 用例

`crates/forma-parity/tests/parity_m4_text.rs::text_editing_state_matches_on_both_frontends`

- 两侧同树:TS `createNode("input", { name:"昵称", value:"ab" })` vs Rust `Input::new("昵称","ab")`;
- 通过 `Role::TextInput` 容器下的**文本叶子**(行容器 + 值文本两段结构)定位编辑节点;
- 序列执行后逐项断言内容/光标/锚点/光标矩形。

## 3. 本轮发现并修复的缺陷

**Forma-TS `input` 的可见文本取错了字段**:`bridge.rs` 的 `create_node("input")`
把子文本设为 `label`(= 无障碍名 `name`),而 Forma-Rust `Input::to_element`
子文本是 `value`。结果 TS 显示「昵称」、Rust 显示「ab」——语义面测试
(Forma-TS M8 / Forma-Rust M8)只比较 `Role/Name/States` 未暴露此差异,
编辑行为对拍第一帧即命中。

修复:桥接层区分「可见文本」与「无障碍名」——

```rust
let display = if kind == "input" { props.value.clone().unwrap_or_default() } else { label.clone() };
```

## 4. 已知限制(记录在案,不阻塞)

- **光标矩形纵向 1px 差异(已作废)**:TS `input` 子文本未显式高度,Rust 文本叶行高 20
  在 32 高容器内垂直落位不同(TS y=19.0 / Rust y=20.0);x/宽/高一致。
  M4 断言曾按「x/宽/高逐亚像素一致,y 允许 ≤1px」执行。
  **作废原因**:差异不来自行盒,而来自 Forma-Rust `Input` 容器缺少交叉轴居中对齐,
  值文本被拉伸填满;[对拍 M11](PHASE-3-PARITY-M11-TYPOGRAPHY-SINGLE-SOURCE.md) §2.4
  把两侧控件对齐同源后,光标四个分量逐亚像素一致,断言已收紧为 0.01。
- 整幅像素对拍继续限定在 M1 的 Title 文本(两端文本叶可用宽度不同会带来亚像素字形位移)。

## 5. 门禁

`cargo fmt --all --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、
`cargo test --workspace`(macOS + podman Linux)、`cargo build -p forma-kernel --no-default-features`。
