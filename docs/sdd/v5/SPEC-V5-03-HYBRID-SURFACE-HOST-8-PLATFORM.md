# SPEC-V5-03: 全 8 端真实 `HybridSurfaceHost::mount` 原生混合视图合成

> **状态**：Draft · **日期**：2026-12-31 · **波次**：Wave 44（`P1-2`）  
> **代码基线**：`main` `91798d6` / 依赖 Wave 42 与 Wave 43（`SPEC-V5-02` OHOS ABI v3）  
> **所属 Crate**：`crates/forma-platform/src/{win32,macos,linux/wayland,linux/x11,harmonyos,android,ios,web}/hybrid.rs` · `crates/forma-render/` · `crates/forma-runtime/`  
> **追踪审计项**：`FG-10`, `FG-11`, `FG-12`, `FG-13`, `FG-14`, `PC-01`  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-018](../../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)

---

## 1. 现状审计（Grounded at `91798d6`）

`PC-01` 证实当前 9 个后端中仅 **X11（矩形 `ReparentWindow`，未发 SHAPE 包）** 与 **Web（DOM `div` 嵌套裁剪）** 真实挂载原生视图：
- **5 个后端无条件返回 `CapabilityDenied`**：Windows（`win32/ffi.rs:3333-3346`）、macOS（`macos/ffi.rs:3294-3325`）、OHOS-PC/Mobile（`harmonyos/ffi.rs:1866-1882`）、Wayland（`linux/wayland/hybrid.rs:190-204`）。
- **2 个后端仅写 Rust map 桩**：Android（`android/hybrid.rs:78-89`）与 iOS（`ios/hybrid.rs:100-111`）在 attach 后只向 `self.views` 插入几何体，未创建真实原生视图。

---

## 2. 统一契约与各端原生后端映射

| 目标端 | 真实原生视图载体 | 裁剪 / Z-Order / 生命周期 |
| --- | --- | --- |
| **Windows** | `IDCompositionVisual` + `ICoreWebView2Controller`（或子 `HWND` 宿主） | 矩形/圆角裁剪区、`SetBounds`、显式 `Release` 与销毁回收 |
| **macOS** | 子 `NSView` / `WKWebView` 附着至 `FormaContentView` | Y 轴翻转对齐、`layer.mask` 裁剪、`addSubview:positioned:relativeTo:`、`removeFromSuperview` |
| **Linux Wayland** | `wl_subcompositor` 创建子 `wl_surface` + `wl_subsurface` | `set_position`、`place_above`/`place_below`、`wl_region` 裁剪、`destroy` |
| **Linux X11** | `ReparentWindow` + **`SHAPE` 扩展包** | 除矩形 `ConfigureWindow` 外补齐圆角/洞洞区域 `XShapeCombineRectangles` |
| **HarmonyOS-PC** | `ArkUI_NodeContentHandle`（经 Wave 43 ABI v3） | 多窗口完整 `i32` Z-order + `NodeContent_AddNode` / `RemoveNode` |
| **HarmonyOS-Mobile** | `ArkUI_NodeContentHandle`（经 Wave 43 ABI v3） | 单窗口 safe-inset 裁剪 + Z-order `<= 999` |
| **Android** | `FormaActivity` 托管 `SurfaceView` / `TextureView`（JNI 桥接） | `LayoutParams` 同步、`clipChildren`、真实视图创建/销毁（去纯 map 桩） |
| **iOS** | `FormaMetalView` 托管子 `UIView` / `WKWebView`（Swift 宿主桥接） | `frame`/`clipsToBounds`/`insertSubview(_:at:)`/`removeFromSuperview()` |
| **Web** | 已有 DOM `div` 嵌套裁剪 | 保持真挂载并补齐统一命中透传回归 |

---

## 3. 规范性需求（Normative Requirements）

- **SPEC-V5-03-R1（Windows 真实挂载）**：`win32_hybrid_mount/sync/unmount` MUST 创建并附着真实原生视图句柄（子 `HWND`/DirectComposition/WebView2 宿主接口），支持几何同步与显式释放；正常环境 MUST NOT 无条件返回 `CapabilityDenied`。
- **SPEC-V5-03-R2（macOS 与 Wayland 真实挂载）**：`mac_hybrid_mount` MUST 将子 `NSView`/`WKWebView` 真实附着至父 `NSView`（Y 翻转 + Z-order + 销毁）；Wayland `HybridSurfaceHost::mount` MUST 使用 `wl_subcompositor` 创建并同步子 `wl_surface`/`wl_subsurface`。
- **SPEC-V5-03-R3（HarmonyOS / Android / iOS 真实挂载）**：`ohos_node_content_mount/sync` MUST 经 Wave 43 ABI v3 实际挂载/同步 `ArkUI_NodeContentHandle`（保持 PC 与 Mobile 分流）；Android 与 iOS `HybridSurfaceHost::mount` MUST 通过 JNI/Swift 回调真实创建/更新/销毁原生视图，严禁只插 Rust `HashMap`。
- **SPEC-V5-03-R4（X11 `SHAPE` 与全端命中穿透一致）**：X11 `hybrid.rs` 在 `shape_ext_available == true` 时 MUST 发送真实 `SHAPE` 扩展包；所有 8 端 MUST 通过统一的遮挡裁剪、Z-order 排序与事件穿透（`hit_test_passthrough`）契约测试套件，且零 CPU 回读。

---

## 4. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V5-03-AC1**：`! rg -n 'PENDING-SDK-VERIFY-WIN32|PENDING-HARDWARE-MACOS-WEBKIT|PENDING-HARDWARE-WAYLAND-COMPOSITOR' crates/forma-platform/src/` 退出 `0`（仅允许运行时真缺运行时组件时诚实报错，禁止无条件早退）。
- **SPEC-V5-03-AC2**：macOS `harness=false` 主线程测试验证子 `NSView` 挂载、Z-order 调整、几何同步与卸载（检查真实 `subviews.count` 增减）。
- **SPEC-V5-03-AC3**：Wayland `weston` 集成测试验证 `wl_subcompositor` 创建子 surface、`set_position` 与销毁；X11 `xvfb` 测试断言 `shape_ext_available` 分支发送非零 `SHAPE` 请求包。
- **SPEC-V5-03-AC4**：Win32 交叉编译与 Windows runner 集成测试验证子视图句柄挂载/销毁周期与零句柄泄漏。
- **SPEC-V5-03-AC5**：Android/iOS 宿主桥接测试（Swift `swift test` + Android JVM/JNI 契约测试）断言 `mount()` 调用原生创建回调、`unmount()` 调用销毁回调（非纯 map 操作）。
- **SPEC-V5-03-AC6**：HarmonyOS PC/Mobile 契约测试验证 `NodeContent` mount/sync 经 ABI v3 函数表派发，并保持 Mobile `Z <= 999` 与 safe-inset 裁剪差异。
- **SPEC-V5-03-AC7**：统一 `hybrid_contract_suite` 在全 9 后端验证挂载、裁剪、Z-order 与事件穿透，零回归。
