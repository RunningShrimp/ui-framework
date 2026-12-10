# PHASE-5-SHELL-IME-BRIDGE · ShellRuntime → OsShellBridge 的 IME CaretRect 推送

日期:2026-12-10(Round 131,基于 HEAD `6439c17`)。规范锚点:core-engine §5.2 `OsShellBridge` 契约、§4.4(每帧焦点文本域 CaretRect 上报对齐系统输入法候选窗)。

## 背景

E-M12 已在引擎侧提供 `FrameEngine::focused_caret_rect() -> Option<(NodeId, Rect)>`,但全 workspace 无任何 `OsShellBridge` 实现方,引擎产出的 CaretRect 无人消费。本里程碑把 **runtime 侧推送管线**打通;平台 SDK 落地(macOS/Win32/Web)仍留后续桥接里程碑。

## 设计

1. `ShellRuntime<S>` 新增字段 `bridge: Option<Arc<dyn forma_kernel::OsShellBridge>>` 与 `set_bridge(bridge)`(对象安全 trait,Send+Sync;红线:仅 L1 壳层持有,不进 kernel)。
2. `WindowRuntime` 新增 `last_ime: Option<Rect>`;每窗口去重。
3. 推送时机:runtime 内所有引擎 tick 出口(`pump` 的重绘 tick 与 `tick_with_inputs`)之后,调用 `engine.focused_caret_rect()`:
   - `Some((_, rect))` 且 `rect != last_ime` → `bridge.update_ime_caret_rect(rect)`,更新 `last_ime`;
   - `None`(焦点移出/无光标)且 `last_ime.is_some()` → 视为 IME 应隐藏。契约方法只收 `Rect` 不收 `None`,以"推送一个零矩形 + last_ime 清空"表达 `Rect::ZERO`,并记录于 trait 文档口径之外的本设计(平台实现方按零矩形隐藏候选窗)。
4. 无 bridge 时整条管线零开销跳过。

## 测试(行为化命名)

- `ime_caret_rect_pushed_to_bridge_on_tick`:焦点文本域 tick 后 bridge 收到矩形;
- `ime_caret_rect_not_repushed_when_unchanged`:连续两次同矩形 tick 只推一次;
- `ime_caret_rect_zero_pushed_when_focus_lost`:焦点移出文本域后收到零矩形。

## 非目标

- macOS `setImeCandidateOrigin` / Win32 `ImmSetCandidateWindow` / Web 隐藏 input 的真实 SDK 实现;
- 其余 6 个契约方法(sync_window_chrome 等)的接线。
