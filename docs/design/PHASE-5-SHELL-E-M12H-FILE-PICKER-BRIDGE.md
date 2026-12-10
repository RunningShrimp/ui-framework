# PHASE-5-SHELL · E-M12h 文件选择器桥接调用

规范锚点:platform-design-languages §7 平台桥(7 方法契约)+ 治理规范 §2.3 族 3(系统能力访问)。

## 契约现状

- `OsShellBridge::open_native_file_picker(&self, req: FilePickerRequest) -> PickerFuture`(extension.rs:267);
  `FilePickerRequest { allow_multiple: bool }`、`PickerFuture { request_id: u64 }`(M1 占位,M2 落异步 Future 与焦点恢复)。
- 其余 6 个契约方法均已接线(E-M12c/d/e/f/g)。

## 设计

`ShellRuntime::open_native_file_picker(&mut self, req: FilePickerRequest) -> Result<PickerFuture, FormaError>`:

1. **桥接在位** → 透传调用平台桥,`Ok(future)`。请求透传是同步动作,无挂起状态。
2. **无桥接** → 不 mock、不静默:`Err(FormaError::CapabilityDenied { extension: "shell.native_file_picker", reason: "no platform bridge attached" })`。复用既有 `CapabilityDenied` 变体(治理语义:系统能力在无平台后端时不可用),零内核改动。

与 E-M12f/g 不同,本方法**无挂起补推**:选择器由调用方主动发起,桥接晚到后下一次调用自然成功。

## 测试(行为化,3 条)

- `file_picker_future_returned_with_bridge_present`:挂 RecordingBridge 后调用 `allow_multiple=true` → `Ok(future)`,桩记录 `[(true)]`,`request_id == 1`。
- `file_picker_denied_without_bridge`:无桥接调用 → `Err(CapabilityDenied{extension:"shell.native_file_picker",..})`。
- `file_picker_requests_forwarded_verbatim`:两次调用(allow_multiple=false/true)→ 桩按序记录 `[false,true]`,request_id 1、2。

测试桩:RecordingBridge 增 `picker_requests: Mutex<Vec<bool>>` 字段,占位 `unimplemented!` 替换为记录实现并按请求数返回 `request_id`。
