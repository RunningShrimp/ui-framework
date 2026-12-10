# PHASE-5 SHELL · E-M12i 环境信号载荷与应用路径

规范锚点:`platform-design-languages-and-adaptive-architecture.md` §6.1(`subscribe_environment_signals(sink)`;接收槽 M1 占位)、§5(四轴自适应环境)。前置:AX-M17(内核 `AdaptiveEnvironment` 为环境轴唯一持有者,`validate()` 越界拒绝)。

## 1. 问题

`EnvSignalSink { attached: bool }` 只承载"已订阅"事实,平台→运行时没有可传递的信号载荷;环境切换目前只能由宿主整体调用 `set_adaptive_environment` 覆盖,系统级单轴变化(深色模式切换、系统字号缩放、减少动效)没有轻量通道。

## 2. 设计

### 2.1 内核:`EnvironmentSignal` 载荷枚举(extension.rs)

```rust
pub enum EnvironmentSignal {
    /// 系统(DLP 之外的宿主)字号缩放变化,值为原始倍率。
    TextScaleChanged(f32),
    /// 系统对比度/高对比度模式变化。
    ContrastModeChanged(ContrastMode),
    /// 系统减少动效开关变化(EI-05)。
    ReducedMotionChanged(bool),
    /// 合成器材质透明度策略变化(0.0..=1.0,越大越实)。
    GlassOpacityChanged(f32),
}
```

只覆盖轴 4(用户偏好轴)。轴 1/2/3(platform/dlp/pointer)属宿主装配期决策,不来自运行中 OS 信号。

### 2.2 应用语义:`apply_to`

```rust
impl EnvironmentSignal {
    pub fn apply_to(self, env: &mut AdaptiveEnvironment) -> Result<(), FormaError>
}
```

按变体写对应轴后调 `AdaptiveEnvironment::validate()`——越界**拒绝**且**不产生半写入**(先校验待写入值,再写轴;与 `validate` 现行"拒绝不夹取"口径一致)。注意:校验对象是单轴新值,不读环境其余轴,故 `ContrastModeChanged`/`ReducedMotionChanged` 恒成功。

### 2.3 引擎:`apply_environment_signal`

`FrameEngine::apply_environment_signal(&mut self, signal) -> Result<(), FormaError>` = `signal.apply_to(&mut self.adaptive_env)`。不触发布局失效:文本缩放经既有 `text_style_at_scale` 路径在下一帧读 `adaptive_env` 自然生效(与 AX-M17 `set_adaptive_environment` 同口径)。

### 2.4 壳层:`deliver_environment_signal`

引擎是**每窗口**持有(`WindowRuntime.engine`),而环境是全局偏好——`ShellRuntime::deliver_environment_signal(&mut self, signal) -> Result<(), FormaError>` 把信号**广播到全部打开窗口**:先用临时 `AdaptiveEnvironment::default()` 做一次 `apply_to` 预校验(越界即整体拒绝、任何窗口不动),通过后对每个窗口 `apply_environment_signal`。平台后端(winit/NSDistributedObserver,M2 实装)收到系统事件后调用本方法;这是平台→运行时方向,与 E-M12e–h 的运行时→平台推送方向互补,无桥接参与、无挂起语义。

## 3. 测试(行为化)

- kernel:`apply_to_patches_requested_axis_and_keeps_others`(逐变体验证单轴生效、其余轴不动)、`apply_to_rejects_out_of_range_values`(text_scale=9.0 / glass_opacity=1.5 → InvalidOperation,且原值不被破坏)。
- engine:`environment_signal_updates_adaptive_environment`。
- shell:`delivered_environment_signal_reaches_engine`(deliver 后 `engine.adaptive_environment()` 可见)。

## 4. 非目标

平台侧事件源实装(NSNotificationCenter/winit)、`EnvSignalSink` 契约改造(M2 随 winit 接入再议)、多信号批量应用。
