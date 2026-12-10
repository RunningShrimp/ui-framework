# AX-M5 · 人体工学审计 `audit_ergonomics`（M1）

> 规范锚点：`platform-design-languages-and-adaptive-architecture.md` §5.1（EI-01~08 红线表）；
> `core-engine-and-ergonomic-api.md` §2.2（L6 `audit_ergonomics` 工具）、§4.1 P4（Ergonomic Guard）；
> `ai-native-harness-and-governance.md` §2.3（工具族 1 观测面）。

## 1. 目标与边界

Agent 在无头 CI 中一键体检当前 UI 的人体工学违例，输出精确到 `NodeId` 的结构化告警，
作为「错误即 Prompt」的自愈输入。

**M1 只做确定性、纯函数式检查**：基于 `FrameEngine` 的既有状态（语义树、最终布局、
颜色表、叶子文本、焦点环），不新增运行时埋点、不改帧循环。

| 不变量 | M1 落地 | 说明 |
| --- | --- | --- |
| EI-01 | ✅ 目标尺寸 + 相邻间距 | 精密指针下限 24×24；粗指针下限 48dp。**更正(2026-12-10,AX-M17)**:原文「`Coarse`(44)由参数 `min_target_px` 传入」作废——44 是 iOS HIG 的数,规范 EI-01 定的是 Coarse ≥ 48dp;且工具未传参时下限默认跟随环境主指针(Coarse 48 / 其余 24),传参仍优先 |
| EI-02 | ✅ WCAG 2.2 对比度（文本/大文本） | APCA `Lc` 与玻璃采样列后续 |
| EI-03 | ✅ 行高比 ≥ 1.4 | 行宽钳制已由 `forma-layout::ContentClamp` 承担（EI-03 另一半） |
| EI-04 | ✅ 焦点环 2px 固定 + 环对比 ≥ 3:1 | 键盘可达性由 `focus_step` 覆盖 |
| EI-05 | ⏳ | 动效弹簧求解器未实现 |
| EI-06 | ⏳ | 同心圆角/safe-area 未接 |
| EI-07 | ⏳（仅静态审计） | 更正（2026-12-10，原文「`ActionTrigger(intent)` 未实现」已作废）：意图模型与运行时守卫已落地——E-M6 内核级 Enter/Space 拦截、AX-M10 意图镜像、AX-M15 补丁面。本工具的静态审计仍不做：引擎没有「表单默认提交按钮」的概念，`FORMA_EI07_DESTRUCTIVE_DEFAULT_ENTER` 无从判定 |
| EI-08 | ✅ 非空名回归检查 | 注册期已强制，审计兜底 |

## 2. 数据来源

- `AccessibilityTree::entries()`：交互性（`Role::is_interactive`）、禁用位、名字。
- `LayoutCacheTable::final_layout(NodeId)`：最终矩形（逻辑像素）。
- `FrameEngine::colors`：节点填充色/文字色；背景取最近带色的祖先。
- `FrameEngine::leaf_texts`：`font_size`、`line_height_px`。
- `FrameEngine::focus_ring_color` 与 `ax.focus()`。

## 3. 规则

- **EI-01**：非禁用交互节点 `w ≥ min && h ≥ min`（默认 24，`Coarse` 传 44）；
  同一父节点下相邻交互子节点的矩形间距 `< min_gap(8)` 即违例；矩形重叠直接违例。
- **EI-02**：文本叶子节点，`contrast(text_color, nearest_bg) ≥ 4.5`；字号 ≥ 24px 时阈值 3.0。
  找不到背景色时跳过（无法判定，不误报）。
- **EI-03**：`line_height_px / font_size ≥ 1.4`（未显式设置行高时用字体度量默认，跳过）。
- **EI-04**：焦点节点存在时，`contrast(focus_ring_color, fill) ≥ 3.0`；环宽固定 2px。
- **EI-08**：语义条目 `name` 为空即违例。

## 4. 接口与工具

```text
ErgonomicsReport { checked: u32, violations: Vec<ErgonomicsViolation> }
ErgonomicsViolation { invariant: &'static str, node: NodeId, message: String }
pub fn audit(engine: &FrameEngine) -> ErgonomicsReport            // 默认 24/8
pub fn audit_with(engine: &FrameEngine, min_target_px: f32) -> …   // Coarse 传 48(EI-01)
```

MCP 工具：`forma/audit_ergonomics`，参数 `{ "min_target_px": 24 }`（可选），
返回 `{ checked, violations: [{ invariant, node: {index, generation}, message }] }`。

## 5. 验收

- 单元测试：目标过小 → EI-01；低对比文本 → EI-02；行高过小 → EI-03；
  健康树（默认 DLP 颜色 + 24×24 按钮）→ 0 违例。
- 门禁：`cargo test --workspace` + podman Linux + 四门禁照旧。
- 范围外：APCA、EI-05/06/07、5 DLP × 3 宽度矩阵仿真（列 `audit_ergonomics` M2）。
