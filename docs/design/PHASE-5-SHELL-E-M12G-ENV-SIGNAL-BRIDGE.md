# E-M12g:环境信号订阅桥接推送(壳层)

规范锚点:`docs/architecture/platform-design-languages-and-capability-map.md` §5.2(OsShellBridge
契约第 7 方法)、自适应架构规范 §6.1(环境信号:主题/语言/对比度)。提交 8aff6dd(E-M12f)之后。

## 契约现状(内核 M1 占位)
- `EnvSignalSink { attached: bool }`(extension.rs:248):订阅接收槽占位,M2 接 winit 事件循环。
- `OsShellBridge::subscribe_environment_signals(&self, sink: EnvSignalSink)`(extension.rs:273)。

## 最小设计(只通管线,同 E-M12f 模式)
1. `ShellRuntime` 增 `env_signals_subscribed: bool`(订阅是无参数幂等意图,无载荷可挂起——
   挂起即"尚未订阅"本身,不需要 Option)。
2. 公开 `subscribe_environment_signals(&mut self)`:
   - 桥接在位 → `bridge.subscribe_environment_signals(EnvSignalSink { attached: true })`,
     置位标记;
   - 无桥接 → 仅置位标记(意图已记录),返回 `()`(无平台结果可透传;订阅成败由 sink
     回调在 M2 落地)。
3. `set_bridge` 补订阅:此前已置位且桥接新到位时,补发一次(幂等,平台侧天然去重)。

## 测试(3 行为)
- `environment_signals_subscribed_with_attached_sink_when_bridge_present`:在位订阅收到
  `attached: true` 恰一次。
- `environment_signals_intent_recorded_without_bridge`:无桥接调用不 panic 且标记置位,
  桥接为空。
- `environment_signals_subscribed_on_late_bridge`:先无桥接订阅,后 `set_bridge`,桥接恰收到
  一次 `attached: true`。
