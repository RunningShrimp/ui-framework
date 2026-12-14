# PHASE-11 · 验收应用 E9-M2 详设(F2 编辑区 / F5 全键盘 / F6 自适应矩阵)

- 状态:已裁决(2026-12-14)
- 依据:验收计划 §3 F2/F5/F6 行、PHASE-11-ACCEPTANCE-APP-E9-M1.md 里程碑表、core-engine 文本栈 M8.2–M8.4 与 E-M2 键盘语义、platform-dlp §4.1/§4.2 四轴裁决
- 范围:M2 仅无头验证。F2 的真机输入法(中日韩各一)与 F5 的键盘 E2E 真机腿属运行级,归 E10/阶段四;本详设声明无头部分不冒充运行证据。

## 1. 框架底座(已核实,零新增外部依赖)

| 能力 | 引擎/设计层现状 | M2 用法 |
|---|---|---|
| IME 组合 | `FrameEngine::{begin,update,commit,cancel}_composition_to_focus`(engine.rs:1939–1968) | app 直驱:begin→update 预编辑→commit 提交,断言叶文本与撤销栈 |
| 文本编辑 | `apply_text_key_to_focus`(M8.2)、`undo_text`/`redo_text`/`can_undo_text`(M8.3,Merge 连续插入)、`focused_caret_rect` | Home/End/方向键驱 caret;undo/redo 断言内容回退与重放 |
| 全键盘 | `tick_with_inputs` P0 键盘语义:Tab/Shift+Tab 走 `focus_step`(文档序聚焦环),Enter/Space 激活,EI-07 破坏性 Enter 计入 `blocked_actions` | Tab 序列收集焦点名断言循环+反向;Enter 落破坏性按钮断言拦截 |
| 自适应 | `forma_design::environment::resolve(EnvironmentInput) -> AdaptiveResolution`(确定性五级仲裁链) | 15 宽度断点 ×4 输入模态 ×3 对比度=180 格矩阵回归 + 工作台外壳随 resolution 变形 |

## 2. 交付物(全部在 forma-acceptance-app 内,不改框架)

1. `src/editor.rs`(F2):`EditorReport{committed,preedit_applied,undo_restored,redo_reapplied,caret_end}` + `run_editor_scenario()`;挂载 RichEditor「变更详情」+保存按钮,聚焦编辑叶 → IME 组合(预编辑→提交「你好」)→ undo 回「初始说明」→ redo 重放;Home/End 驱 caret。确定性:两次运行报告逐字段相等。
2. `src/keyboard.rs`(F5):`FocusReport{visited,backward,destructive_blocked,ring_rgba}` + `run_keyboard_scenario()`;对 M1 工作台视图逐 Tab 收集焦点名,断言文档序循环包裹(visited 首尾同名、长度=可聚焦数+1)、Shift+Tab 反向、Enter 在「回滚删除」上被 EI-07 拦截(`TickReport.blocked_actions==1`)、焦点环色取自令牌(`focus_ring_color_for`)。
3. `src/adaptive.rs`(F6):`WIDTHS`(15 断点:0/320/599/600/720/839/840/1000/1199/1200/1400/1599/1600/1920/2560)、`MODES`(Pointer/Touch/Keyboard/Gamepad)、`CONTRASTS`(Standard/High/ForcedColors);`matrix_report(platform)` = 180 格 `resolve()` 回归(每格跑两遍比对一致 + 命中热区 48/24 + 高对比⇒HighContrast 材质且动效归零 + size_class 对拍 `from_width`);`workbench_shell(model,resolution)` 外壳:BottomTabs/Collapsed 底部标签排,Sidebar/Rail 侧栏排;300% 字号夹取与 reduced_motion 归零断言。
4. `lib.rs` 挂三模块;不动 M1 已交付的 workbench/actions/headless 行为(既有 16 测试不回退)。

## 3. 门禁与流程

- 红基线:实现前 `cargo test -p forma-acceptance-app -- editor/keyboard/adaptive` 三过滤器均 0 测试(留档 /tmp/e9m2_red_baseline.log)。
- 定向:`cargo test -p forma-acceptance-app`(M1 16 + M2 新增)全绿;fmt/clippy --workspace -D warnings;arch-lint(依赖面不变,23 crates)。
- 全量门禁:先提交后跑 scripts/gate.sh(GATES_EXIT=0);独立 Reviewer 复核;计划 :204 在 M3 前不翻转(E9 未全闭)。

## 4. 风险与边界

- RichEditor 叶文本经 mount 注册进 `leaf_texts`(mount.rs 既有测试背书);编辑 API 直调引擎,不经治理门(编辑是本地可逆操作,F3/F4 治理面已由 M1 覆盖)。
- focus_step 只收 interactive 且非 DISABLED 节点(kernel accesskit 定义);工作台审计行非交互,不进环。
- F6 矩阵是 `resolve()` 纯函数回归,不渲染;材质/动效断言依据 environment.rs 仲裁链(P1 高对比优先)。

## 5. 验证级别

| 层级 | 状态 |
|---|---|
| 无头编辑事务/键盘遍历/矩阵回归(本 M2) | 本轮落地,测试为证 |
| 真机 IME(中日韩)/真机键盘 E2E | 留 E10/阶段四,不伪造证据 |

## 6. 备案(E9-M2 Reviewer R2 裁决:defer-with-note,E9 关账前引擎跟进)

1. **undo/redo/backspace `*_to_focus` 不解析叶节点**:实现当轮发现 `undo_text_to_focus`/`redo_text_to_focus`(engine.rs:1997/:2005)与 `backspace_to_focus`(:1979)只取 `ax.focus()` 直调,不经 `text_edit_target`(:1785)解析容器焦点到文本叶;同族 `apply_text_key_to_focus`(:1553)与 `begin/update/commit/insert_*_to_focus`(:1939–1976)全部解析。M8.4 详设把 `*_to_focus` 定义为「按当前焦点分发」,`text_edit_target` doc 自述「否则容器焦点下编辑静默无效」——属引擎一致性缺陷。三函数在实现当轮零调用方、零测试,故 M2 场景改用 `undo_text(leaf)`/`redo_text(leaf)` 公开 API 直调。**处置:已在 E9-M2 修复轮将三处 wrapper 改为 `focus().and_then(|n| self.text_edit_target(n))`,并补引擎回归测试 `undo_text_to_focus_resolves_container_focus_to_leaf`(undo/redo/backspace 三链路容器焦点下沉)。**
2. **environment.rs resolve doc 注释夸大**:原注释「强制/高对比 → HighContrast 材质,动效归零」中「动效归零」与实现(:203,`motion_ms` 只随 `reduced_motion`)及规范 EI-05(platform-design-languages §5.1:动效归零由 Reduced Motion 触发)不符;既有测试 `forced_contrast_overrides_material_and_motion` 同时设 ForcedColors 与 reduced_motion,掩盖了语义。**处置:doc 注释已改为「P1:强制/高对比 → HighContrast 材质;动效归零仅由 Reduced Motion 触发(EI-05)」,测试更名 `forced_contrast_sets_high_contrast_and_reduced_motion_zeroes_motion`。**

## 7. 实测记录

- 红基线:/tmp/e9m2_red_baseline.log(2026-12-14 15:16)——`cargo test -p forma-acceptance-app -- editor`、`-- keyboard`、`-- adaptive` 三过滤器各 0 tests。
- 定向:`cargo test -p forma-acceptance-app` = 22 passed / 0 failed(M1 16 + editor 2 + keyboard 1 + adaptive 3);修复轮另加引擎测试 `undo_text_to_focus_resolves_container_focus_to_leaf`。
- 全量门禁:be3e8ec 后 scripts/gate.sh → /tmp/e9m2_gates.log(1777 行 109967B,sha256=bf04db17331c717b0a68e5f7bdcfaa07212fea160412f79ede2456ed50f5af19):1776 行 `RESULT: PASS`,1777 行 `GATES_EXIT=0`;12 步全 PASS(fmt:2 / clippy:5 / workspace test:1677 / arch-lint:1680 / g3 verify:1747 / g2 reproducible:1756 / snapshot-a11y:1760 / agents:1762 / check:1769 / metrics:1771 / injection:1773 / checkpoint drill:1775)。
- Reviewer:e9m2-reviewer 独立复核(/tmp/e9m2_review.log):首轮 verdict=needs_revision(sha256=20512fea786155f585e28450546931f1f10ec67e4a40a583201e1878cfcf7a03,R1–R4);修复提交 2a5bbf8 后复核轮 verdict=**pass**、findings 空,日志更新后 sha256=394b89744c3d41780c926a4e67f7102e88298cc9f741dab4e8ec87ff2cc0fb82(82 行),修复轮门禁 /tmp/e9m2_gates2.log(1808 行 113364B,sha256=bdda751328c30a385340d0cff000043db985210975d7d6ee0ed98f55e13be3cf):1808 行 `RESULT: PASS`、1809 行 `GATES_EXIT=0`。验收计划 E9 行待 M3 后 E9 全闭时统一翻转。