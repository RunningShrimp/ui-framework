# Phase 6 · 双前端对拍 M3：键盘焦点与激活契约

> 位置:`docs/design/PHASE-6-PARITY-M3-KEYBOARD.md`(实现级设计)
> 上游:PHASE-6-PARITY-M1-CONTRACT.md(声明面)、PHASE-6-PARITY-M2.md(行为面)、
> PHASE-5-SHELL-M6(键盘输入面)、core-engine §2.2-4(键盘导航/焦点管理)。

## 1. 目标

把「同一棵组件树 + 同一输入序列 → 同一焦点行为」变成可回归契约:
Forma-TS(QuickJS 宿主)与 Forma-Rust(DSL)侧,`Tab`/`Shift+Tab` 的焦点遍历
顺序一致,`Enter`/`Space` 的键盘激活都派发到当前焦点节点。

## 2. 契约面

| 输入序列 | 两侧一致的可观测结果 |
| --- | --- |
| `Tab`(第一次) | 焦点落在文档序第一个可交互节点 |
| `Tab`(第二次) | 焦点推进到下一个可交互节点 |
| `Enter` | 焦点节点收到一次 `Click`(`EventPhase::Target`) |
| `Shift+Tab` | 焦点回退到上一个可交互节点 |

判据取「焦点节点语义身份(Role, Name)」与「监听器命中计数」,不比较 NodeId 数值
(两侧树构建顺序不同,NodeId 不可跨端比较)。

## 3. 实现要点

- `forma-runtime-ts`:新增 `TsRuntime::engine_mut()` 访问器,宿主可对引擎做只读外的
  诊断/订阅操作(本次用于在 B 按钮上挂 `Click` 监听;与 `engine()` 对称)。
- 对拍测试只经公开 API:`tick_with_inputs(&[EngineInput{ event_type: KeyDown,
  key: Some(Key::Tab|Enter), shift }])` 驱动,不直接调 `focus_step`,
  保证「输入面 → P0 → 焦点」整条链路被覆盖。

## 4. 范围外(后续里程碑)

- JS 侧 `forma.bind(handle, event, callback)` 事件绑定 API(需要 QuickJS 回调
  静默期/重入约束设计,单列 M6);
- 焦点环像素对拍(引擎侧已有 `focus_ring_color`,像素面可后续纳入);
- 方向键/网格导航(当前只有文档序 Tab 链)。

## 5. 验收

- `cargo test -p forma-parity`:8 测试全绿(新增 `keyboard_focus_traversal_and_activation_match_on_both_frontends`);
- workspace 四门禁(fmt/clippy/test/no_std)+ podman Linux 交叉验证 + wasm 构建保持全绿。
