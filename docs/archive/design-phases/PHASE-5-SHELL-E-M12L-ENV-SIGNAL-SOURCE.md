# PHASE-5 · E-M12l macOS 环境信号平台源(NSWorkspace 轮询)

规范锚点:platform-design-languages §5.2(平台桥双向通道)、core-engine §4.7(自适应环境四轴)。

## 1. 现状

- E-M12i 已落地 `EnvironmentSignal` 四变体与 `ShellRuntime::deliver_environment_signal`(预校验后广播全部窗口引擎);E-M12g 已落地 `subscribe_environment_signals` 桥接订阅。
- 订阅是"运行时 → 平台"的下行意图;"平台 → 运行时"的上行信号源(系统无障碍偏好变化)尚无实现。

## 2. 设计

### 2.1 信号源选择

AppKit 暴露三个同步读取的偏好开关(`NSWorkspace.sharedWorkspace()`,特性 `NSWorkspace`):

| AppKit 开关 | EnvironmentSignal 映射 |
| --- | --- |
| `accessibilityDisplayShouldIncreaseContrast` | `ContrastModeChanged`(true→ForcedColors,false→Standard) |
| `accessibilityDisplayShouldReduceMotion` | `ReducedMotionChanged`(原值) |
| `accessibilityDisplayShouldReduceTransparency` | `GlassOpacityChanged`(true→0.0,false→0.6(与 AdaptiveEnvironment 默认一致)) |

TextScale 无对应 NSWorkspace 开关(系统字号属 UserDefaults 域),本里程碑不覆盖,作废口径留待后续 ADR。
选择**轮询 + diff**而非 distributed 通知观察:通知需要 unsafe 回调桥与驻留观察者,轮询在既有主线程泵循环(`drain_into`)内即可完成,零新增 unsafe 面。

### 2.2 契约扩展(内核,带默认实现的可加方法)

`OsShellBridge` 新增带默认实现的 `take_environment_signals(&self) -> Vec<EnvironmentSignal> { Vec::new() }`:
对既有实现(Recording/Headless 测试桩)零破坏;macOS 桥覆写返回平台轮询产出。

### 2.3 macOS 桥

- `signal_cache: Mutex<Option<SignalSnapshot>>`(上次快照,None=未轮询过);
- `pending_signals: Mutex<Vec<EnvironmentSignal>>`;
- `drain_environment_signals_if_main()`:主线程读 `ffi::read_accessibility_snapshot(mtm) -> SignalSnapshot { contrast, reduce_motion, reduce_transparency }`,经**纯函数** `diff_snapshot(cache, snap) -> (Vec<EnvironmentSignal>, SignalSnapshot)` 产出增量入队;首次轮询也产出(把系统现状灌进引擎,语义=订阅即对齐);
- `take_environment_signals()` 一次性取走队列;
- `drain_into` 末尾追加信号泵。

### 2.4 运行时泵

`ShellRuntime::pump_environment_signals() -> usize`:取走桥接信号逐条 `deliver_environment_signal`(复用预校验+广播路径),返回条数;无桥接返回 0。

### 2.5 测试取舍

- 纯函数 `diff_snapshot` 全覆盖(首拍产 3 条/不变产 0/单轴变化只产该轴);
- `pump_environment_signals` 用本地桩桥验证透传与返回值;
- 真实 `NSWorkspace.sharedWorkspace()` 调用留在 `harness=false` 集成测试 `backdrop.rs` 同款门控内(main-thread 人工验收),自动化不触 AppKit(线程前提不成立,SIGABRT)。

## 3. 门禁

fmt/clippy -D warnings/全测试/no_std 线/macOS 77x+/podman Linux 同量级,双平台串行。
