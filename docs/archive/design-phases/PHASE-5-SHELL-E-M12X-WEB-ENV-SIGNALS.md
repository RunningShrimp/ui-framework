# PHASE-5-SHELL · E-M12x Web 环境信号纯映射切片

## 1. 背景
E-M12l(macOS 环境信号源,`e99f210`)之后,Web 平台尚无环境信号来源。Web 没有等价的
系统级开关总线,规范锚点是 `ai-native §5.2` 上行通道与 `core-engine §3.5`
`AdaptiveEnvironment` 四轴:浏览器以 **媒体查询**(matchMedia)暴露同语义信号——
`prefers-reduced-motion` / `prefers-contrast` / `forced-colors` / 根字号缩放。

## 2. 设计(最小可测切片)
`crates/forma-shell-web/src/env_signals.rs`,模块不加 `cfg(wasm32)` 门控(宿主可测,
与 `backdrop.rs` 同口径):

- `pub struct MediaQueries { reduced_motion: bool, forced_colors: bool, high_contrast: bool, text_scale: f32 }`
  ——对一组 `matchMedia("(prefers-…)")` 结果的**快照**,构造函数
  `MediaQueries::new(reduced_motion, forced_colors, high_contrast)`(text_scale 另设,
  缺省 1.0 由 `with_text_scale` 链式覆盖)。纯数据,不触 DOM。
- `pub fn signals_from(mq: &MediaQueries) -> Vec<forma_kernel::EnvironmentSignal>`
  纯映射:
  - `prefers-reduced-motion` → `EnvironmentSignal::ReducedMotionChanged(true)`
  - `forced-colors` 优先于 `prefers-contrast`(系统接管是更强裁决,与
    `ContrastMode::ForcedColors` 语义一致;两者皆真只发 ForcedColors)
  - 非标准对比(`forced_colors || high_contrast`)才发
    `ContrastModeChanged`,标准态不占事件带宽
  - `text_scale != 1.0` 才发 `TextScaleChanged`
  - 不发 `GlassOpacityChanged`(浏览器合成器无玻璃材质轴,宁缺勿错,与
    E-M12v 口径一致)
- **变化检测留白**:本切片输出快照全量信号;浏览器侧 `change` 监听去重属
  `web_surface.rs` 的 wasm 路径,留非目标。

## 3. 测试
1. 全关快照 → 空信号表(标准态不占带宽)。
2. 仅 reduced_motion → 恰一条 `ReducedMotionChanged(true)`。
3. forced+contrast 同开 → 恰一条 `ContrastModeChanged(ForcedColors)`(强裁决吞弱信号)。
4. 仅 high_contrast → 恰一条 `ContrastModeChanged(High)`。
5. text_scale 1.25 → 恰一条 `TextScaleChanged(1.25)`;1.0 → 无。

## 4. 非目标
- `web_surface.rs` 的 wasm 侧 matchMedia 监听与去重(需浏览器会话)。
- `GlassOpacityChanged` 映射(无浏览器语义)。
- 根字号缩放的探测实现(快照入参已抽象)。
