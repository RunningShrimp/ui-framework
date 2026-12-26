# PHASE-5-SHELL · E-M12y Web 环境信号监听与去重

## 1. 背景
E-M12x(faa159d)落了 `MediaQueries → EnvironmentSignal` 纯映射;浏览器侧的
监听与「变化才发」去重留作本切片。macOS 侧(E-M12l)由 `diff_snapshot`
主线程泵承担同职。

## 2. 设计
`forma-shell-web/src/env_signals.rs` 新增 `EnvSignalMonitor`:

- `last: Option<MediaQueries>`(None=首拍);`pub fn poll(&mut self,
  current: MediaQueries) -> Vec<EnvironmentSignal>`。
- **首拍**:与 macOS `diff_snapshot` 口径一致——非标准态才产信号
  (复用 `signals_from`,标准态空表),记 `last`。
- **后续拍**:仅变化的轴产信号。逐轴判定:
  - `reduced_motion` 变化 → `ReducedMotionChanged`;
  - `text_scale` 变化 → `TextScaleChanged`;
  - 对比轴按**有效对比**判定:effective = forced ? Forced : (high ? High
    : Standard);effective 变化才产 `ContrastModeChanged`(forced 恒真时
    high 抖动不产信号——强裁决已生效,弱轴变化是噪声)。
- 不产 `GlassOpacityChanged`(E-M12x 口径延续)。
- **纯函数无 wasm 门控**(宿主可测);DOM `addEventListener` 挂接属
  `web_surface` 运行时接线,本切片提供 poll 核心,wasm 侧只把
  `MediaQueryList.matches` 快照喂进 poll(接线随 M7 Web 窗口里程碑)。

## 3. 测试
1. `first_poll_reports_non_standard_axes`:首拍非标准态产信号;标准态空表。
2. `unchanged_poll_emits_nothing`:同值连拍空表(去重)。
3. `forced_active_swallows_high_contrast_flip`:forced 恒真、high 抖动
   → 无信号;forced 撤销才产 `ContrastModeChanged(Standard)`。
4. `text_scale_change_reports_only_that_axis`:仅缩放变化时只产
   TextScaleChanged。

## 4. 非目标
- `addEventListener` 事件循环接线(需 web_surface 回调通道,随 M7);
- macOS 侧(diff_snapshot 已承担同职)。
