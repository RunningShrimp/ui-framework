# PHASE-5-SHELL E-M12c:语义树增量桥接推送(push_accesskit_update)

规范锚点:core-engine §4.1 P7(P7 增量语义包)、§5.2(OsShellBridge 契约,`push_accesskit_update(&AccessKitTreeUpdate)`)。
前置:E-M12b(5b79449)已落 `ShellRuntime.bridge` 推送管线与 IME CaretRect 增量推送;本里程碑接通契约第二个方法。

## 现状与缺口

- `forma-kernel::accesskit::AccessibilityTree` 已维护 P7 增量暂存(`take_tree_update() -> Option<TreeUpdate>`,`TreeUpdate{changed,removed,focus}`),但全 workspace 无消费方把它送到平台桥接;`AccessKitTreeUpdate{serialized: Vec<u8>}` 无生产方。
- `OsShellBridge::push_accesskit_update` 仅 trait 定义 + 测试空实现。

## 设计

1. 内核侧(零依赖不变):`TreeUpdate::encode()` 输出确定性小端线格式 v1:
   `[版本 u8=1][changed 计数 u32][节点对(index u32+generation u32)*][removed 计数 u32][节点对*][focus 存在 u8][(存在时)节点对]`。
   同输入恒同字节,无平台差异;节点对按 `changed/removed` 的既有增序直接落盘。
2. 壳层侧:`ShellRuntime::push_accesskit_update(bridge, ax)` 静态函数,在 `tick_with_inputs` 与 `pump` 的每次引擎 tick 后调用(紧随 IME 推送):
   - 无桥接零开销跳过;`take_tree_update()` 返回 `None`(无增量)跳过——天然去重,无需窗口级缓存字段。
   - 有增量则 `encode()` 打包为 `AccessKitTreeUpdate` 推给桥接。
3. 平台 SDK 消费(macOS NSAccessibility / Win32 UIA / Web aria)留独立里程碑;桥接方拿到的字节即最终载荷。

## 测试(行为化,一个测试一个行为)

内核:`encode_is_deterministic_and_roundtrips`(同输入恒同字节 + 测试本地按 v1 布局解码,changed 顺序/removed 0/focus 对称,解码指针走到字节尾)。
壳层:
- `accesskit_update_pushed_with_changed_and_focus_after_tick`:登记+焦点变更合并为一个增量包,focus 解码为焦点节点;
- `accesskit_update_skipped_when_semantics_unchanged`:无语义变更的第二个 tick 不再推;
- `accesskit_update_reports_removed_nodes`:注销进入 removed,changed 为 0。

## 门禁

fmt + clippy(-D warnings)+ 全量测试 + no_std 线 + kernel LOC ≤15000 + podman Linux 全量,照旧;绿后提交。
