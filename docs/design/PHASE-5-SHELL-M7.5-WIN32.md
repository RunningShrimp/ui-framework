# PHASE-5 · 壳层 M7.5:Win32 原生窗口后端(实现设计)

> 状态:已完成类型检查级验证(无 Windows 硬件,运行验证待真机)。
> 前置:ADR-008(原生窗口与 unsafe 边界)、PHASE-5-SHELL-M7.4-PORTABILITY(能力矩阵与交叉门禁)。

## 1. 目标与边界

把 `forma shell` 的平台后端从「macOS 单点」扩到第二个真实平台,复用 M7.1 的安全层
(`NativeEvent` / `ShellEvent` / `translate`)与 M6 呈现规划器。

- **做**:`Surface` 实现(Win32 窗口生命周期 + 消息泵)、`PresentTarget` 实现
  (`StretchDIBits` 整帧贴图)、WM_* → 语义事件翻译(指针/滚轮/键/字符/尺寸/DPI/焦点/关闭)、
  原生示例 `examples/window.rs`。
- **不做(M7.5 明确排除)**:IME(WM_IME_*)、拖放、多显示器 per-monitor v2、GPU/合成、
  直接操纵事件(capture)、系统菜单/托盘。

## 2. 分层

```
crates/forma-shell-native-win32/
├─ src/ffi.rs      # 全部 unsafe:RegisterClassW/CreateWindowExW/PeekMessageW/StretchDIBits…
├─ src/surface.rs  # 安全逻辑:Win32Surface(Surface + PresentTarget)、WM_* → NativeEvent/ShellEvent
└─ examples/window.rs
```

- 非 Windows 目标:`lib.rs` 以 `cfg` 门控为**空壳**(`PLATFORM_SUPPORTED=false`,
  `open` 返回 `InvalidOperation`),保证 workspace 跨平台构建与单测。
- `unsafe` 边界与 native-macos 同款:仅 `ffi.rs`,crate 级 `#![allow(unsafe_code)]` 受 ADR-008 授权。

## 3. 事件映射

| Win32 | NativeEvent / ShellEvent | 说明 |
| --- | --- | --- |
| `WM_SIZE` | `Resize` → `ShellEvent::Resized` | 客户区尺寸;DPI 随事件附带 |
| `WM_DPICHANGED` | `Scale` → `ScaleChanged` | 缩放因子 = dpi/96 |
| `WM_SETFOCUS`/`WM_KILLFOCUS` | `Focus` → `FocusChanged` | 输入法候选窗路由依赖 |
| `WM_PAINT` | `Redraw` → `RedrawRequested` | `ValidateRect` 后由引擎提交 |
| `WM_CLOSE` | `Close` → `CloseRequested` + `DestroyWindow` | 宿主退出事件泵 |
| `WM_MOUSEMOVE`/`WM_LBUTTONDOWN`/`WM_LBUTTONUP` | `PointerMoved`/`PointerPressed`/`PointerReleased` | 客户区坐标,左上原点,无需翻转 |
| `WM_MOUSEWHEEL` | `Wheel { delta_y }` | `ScreenToClient` 换算;一格 120 → 40px(ADR-007) |
| `WM_KEYDOWN`/`WM_KEYUP` | `KeyPressed`/`KeyReleased` | VK → `NativeKey`(Tab/Enter/Space/Esc/方向键);`GetKeyState(VK_SHIFT)` |
| `WM_CHAR` | `ShellEvent::TextInput` | 可打印字符走文本编辑链路(文本 M8.6) |

## 4. 呈现

- CPU 帧(RGBA)在安全层转 BGRA,`StretchDIBits` 以 32bpp 自顶向下写入窗口 DC;
- 每帧 `GetDC`/`ReleaseDC` 配对;失败返回 `InvalidOperation`(由 `present_in_shell` 上抛);
- 未实现按脏区 `present_damaged`,M7.5 一律整帧(规划器在 macOS/Web 侧已覆盖局部路径)。

## 5. 验证与能力矩阵

| 能力 | macOS | Web | Win32 |
| --- | --- | --- | --- |
| 运行验证 | ✅ 真窗口 | ✅ 浏览器 E2E | ⛔ 无硬件,未运行 |
| 类型检查(`x86_64-pc-windows-gnu`) | — | — | ✅ `scripts/cross-check.sh` |
| 窗口/事件/键/滚轮/文本/关闭 | ✅ | ✅ | ✅ 代码路径(类型检查级) |

**诚实边界**:Win32 后端只证明「在 Windows 目标类型检查通过」,不证明运行正确;
真机验证需在 Windows 上执行 `cargo run -p forma-shell-native-win32 --example window`
并核对 `target/win32-window-frame.png`。

## 6. 已知坑位

- `windows-sys` 0.59 的 `InvalidateRect`/`ValidateRect`/`ScreenToClient` 在 `Graphics::Gdi`,
  不在 `WindowsAndMessaging`;类型不实现 `Default`,须 `std::mem::zeroed()`。
- `hbrBackground` 是 `*mut c_void`,`(COLOR_WINDOW+1)` 需 `as *mut c_void`。
- 消息泵必须 `PeekMessageW(..., PM_REMOVE)` 非阻塞,否则 `present` 与事件处理互相饿死。

## 运行级验证

类型检查不等于运行验证。运行级步骤与判据见
[`PHASE-5-SHELL-M7.5-WIN32-RUN-CHECKLIST.md`](PHASE-5-SHELL-M7.5-WIN32-RUN-CHECKLIST.md),
一键脚本为 `scripts/check-win32-run.ps1`;在 Windows 真机执行前,能力矩阵仍标「仅类型检查」。
