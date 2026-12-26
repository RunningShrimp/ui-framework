# E-M12n · macOS 桥接 AccessKit 更新队列(M2)

规范锚点:`platform-design-languages` §3.4(OS 壳层委托)、§5.2(桥接线程模型)、`ai-native-harness` §5(无障碍输出);ADR-008(macOS 受控 `unsafe` 破例区)。

## 1. 现状

- `ShellRuntime`(runtime.rs:261/298/348)每帧把内核 ax 快照序列化为 `AccessKitTreeUpdate { serialized: Vec<u8> }` 并推给桥接。
- `MacShellBridge::push_accesskit_update` 目前是无副作用占位(bridge.rs:219)。

## 2. 设计

1. **有界接收队列**:`MacShellBridge` 新增 `accesskit_updates: Mutex<AccessKitQueue>`;
   - 容量护栏 `MAX_PENDING_ACCESSKIT_UPDATES = 4`(新内核常量,规范 §5.2 桥接背压段登记);
   - 队满丢最旧并累加 `dropped_accesskit_updates: AtomicU64`(遥测,不 panic、不阻塞推送线程——帧线程永不因无障碍背压停摆)。
2. **主线程生效序**:`drain_into` 在主线程按 FIFO 取走全部挂起更新,逐条调用
   `apply_accesskit(&self, update)`;本里程碑 `apply_accesskit` 落"主线程生效序 + 丢弃遥测"语义,
   NSAccessibility 元素映射(E-M12o)在此挂点后追加,不改变队列契约。
3. **可观测**:新增 `take_accesskit_dropped() -> u64`(一次性取走累计丢弃数),供测试与宿主遥测。

## 3. 测试

- `accesskit_queue_drops_oldest_when_full`:连推 6 条,drain 后仅见最后 4 条,丢弃数 = 2。
- `accesskit_updates_apply_in_fifo_order_on_drain`:3 条更新按推送序生效。
- `accesskit_dropped_telemetry_taken_once`:丢弃计数一次性取走后归零。

## 4. 非目标

- 不解码 `serialized` 载荷、不建 NSAccessibility 元素树(E-M12o);
- 不改 `AccessKitTreeUpdate` 载荷格式(留 ADR-006 之外的独立 ADR)。
