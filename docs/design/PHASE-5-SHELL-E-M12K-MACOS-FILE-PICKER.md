# PHASE-5-SHELL · E-M12k:macOS 原生文件选择器实装

规范锚点:platform-design-languages §5.2(壳层桥接 7 契约)、ai-native §6.2(系统能力不 mock)。
前置:E-M12h(桥接契约 7/7,`e881dbc`)、E-M12j(macOS 背景实装,`b4c4631`)。

## 1. 现状与缺口

`MacShellBridge::open_native_file_picker` 仅生成占位 `request_id` 并丢弃请求(`bridge.rs:63`);
桥接是跨线程意图队列,而 `NSOpenPanel` 只能在主线程弹——与 E-M12j 的 `drain_into` 泵模型同构。

## 2. 设计

### 2.1 桥接侧(E-M12k §2.1)

- `MacShellBridge` 新增 `picker_requests: Mutex<Vec<FilePickerRequest>>`:
  `open_native_file_picker` 推请求 + 递增 `picker_counter` 返回 `PickerFuture`(id 与队列顺序一一对应)。
- 结果槽 `picker_results: Mutex<BTreeMap<u64, FilePickerSelection>>`,键为 `request_id`。
- 新公开方法 `take_picker_result(&self, request_id: u64) -> Option<FilePickerSelection>`(取走后即删,一次性)。

### 2.2 平台载荷(E-M12k §2.2)

`FilePickerSelection`(本 crate 内,非内核契约):
`{ paths: Vec<String>, cancelled: bool }`——取消时 `cancelled=true` 且 `paths` 为空;
无新内核类型,避免规范改动。

### 2.3 主线程消费(E-M12k §2.3)

`drain_into` 增补:取走全部挂起请求,对每个请求
`NSOpenPanel::openPanel(mtm)` → `canChooseFiles=true` / `canChooseDirectories=false` /
`allowsMultipleSelection=req.allow_multiple` → `runModal(mtm)`;
`NSModalResponseOk` 时读 `panel.urls()`,转 `NSURL::path()`(UTF-8 字符串,非 file:// URL)入结果槽;取消写 `cancelled` 结果。
面板需 key window 才可 `runModal`——测试路径用 `makeKeyAndOrderFront` 已由 `make_window` 保证。

### 2.4 测试策略(E-M12k §2.4)

- 桥接单元行为放 `#[cfg(test)]`(不触 AppKit):
  ①请求按序入队且 request_id 单调;
  ②结果槽按 id 一次性取走;
  ③非主线程 `drain_pickers_if_main` 返回 false、原样保留请求、不写结果
  (测试线程天然非主线程,正好覆盖该降级路径)。
- 真实 `NSOpenPanel` 弹窗阻塞人工会话,自动化不测模态交互——
  平台面板行为(cancelled 路径、多选展开)留人工验收;自动化只测桥接编排。
