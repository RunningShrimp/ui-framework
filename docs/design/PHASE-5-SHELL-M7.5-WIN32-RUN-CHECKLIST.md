# Win32 运行级验证清单(M7.5-R)

> 状态:**未在 Windows 真机执行过**。本文件只定义可复现的步骤与判据,不构成运行证据。
> 类型检查证据见 `PHASE-5-SHELL-M7.5-WIN32.md` 与 CI 的 `portable-cross-check`。

## 前置

- Windows 10/11 x64,已装 Visual Studio Build Tools(MSVC 链接器);
- `rustup toolchain install 1.99`;`rustc -vV | grep host` 应为 `x86_64-pc-windows-msvc`;
- 仓库根目录执行,PowerShell 7+。

## 一键脚本

```powershell
pwsh scripts/check-win32-run.ps1 -TimeoutSec 40
```

脚本做三件事:
1. 校验 OS/toolchain/target;
2. `FORMA_SNAPSHOT=1` 运行示例(`cargo run -p forma-shell-native-win32 --example window`),30 秒自退;
3. 校验 `target/win32-window-frame.png` 存在、非空、可解析(读 PNG 头),并打印 SHA-256 供留档。

## 人工判据(脚本无法自动判定)

| # | 操作 | 期望 | 证据 |
| --- | --- | --- | --- |
| 1 | 启动示例 | 出现标题为 `FormaUI Win32 窗口` 的窗口,内容为浅底 + 标题 + 说明 + 蓝色按钮 | 截图 |
| 2 | 点击按钮 | 点击次数从 0→1,按钮获得焦点环 | 截图(前后各一张) |
| 3 | 拖拽右下角缩放 | 下一帧按新客户区尺寸重绘,内容不拉伸模糊 | 截图 + 窗口尺寸记录 |
| 4 | 关闭按钮 | 进程 5 秒内退出,退出码 0 | `$LASTEXITCODE` |
| 5 | 快照 | `target/win32-window-frame.png` 与界面一致(480×320) | 文件 + SHA-256 |

## 判据说明

- 期望 1 的「内容」与 `examples/window.rs::build_view` 一致;若空白先查 `StretchDIBits` 的 BGRA 通道顺序与
  `biHeight` 负数(自底向上);
- 期望 3 依赖 `WM_SIZE` → `ShellEvent::Resized` → `FrameEngine.viewport` → `CpuBackend.on_resize` 链路;
- 期望 4 依赖 `WM_CLOSE` → `ShellEvent::CloseRequested` → `pump.exited`;
- 任何一步失败,把脚本输出、截图、`target/win32-window-frame.png` 一起附到 issue/PR,不要只写「跑不起来」。

## 已知限制(不阻塞本清单)

- 仅 x64;ARM64/DPI 感知未做;
- 输入法(IME)未接,中文只能从剪贴板/合成事件进入;
- 无菜单/托盘/多窗口管理。
