# Phase 5 · M7.3 跨机验证策略

> 日期:2026-12-10 · 状态:已落地 · 锚点:core-engine §5.2、总纲 L213-216、ADR-008
> 关联:crates/forma-shell-native、crates/forma-shell-native-macos、.github/workflows/ci.yml

## 1. 问题

真窗口后端（Cocoa）只能在 macOS 真机上做交互验证;Win32/Android 后端尚未实现。
"跨平台开发测试"需要在**没有目标平台硬件**时也能给出可复现的证据,而不是只凭口头声明。

## 2. 三层验证矩阵

| 层 | 覆盖 | 运行环境 | 判定 |
| --- | --- | --- | --- |
| A. 宿主单元/集成测试 | 14 个 crate、383 测试 | macOS 原生 | `cargo test --workspace` 全绿 |
| B. Linux 交叉运行 | 同上,容器内 | podman + `rust:1.99-trixie` | 全绿（M4 起每次交付执行） |
| C. Windows 目标可编译性 | 9 个纯 Rust 核心 crate（含全部测试/示例目标） | macOS 上 `--target x86_64-pc-windows-gnu` | `cargo check` 零错误（本轮新增） |
| D. wasm32 目标构建 | forma-shell-web / 前端栈 | `rustup target add wasm32-unknown-unknown` | release 构建 + 浏览器端到端已验证 |
| E. 真窗口人工验证 | Cocoa 窗口事件泵/呈递 | macOS 真机 | 见第 4 节清单（可快照自动化） |

## 3. 可复现命令

```bash
# A 本机
cargo test --workspace

# B Linux
podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie \
  bash -c "rustup component add rustfmt clippy && cargo test --workspace"

# C Windows 目标（纯 Rust 核心;不含 runtime-ts,见边界）
rustup target add x86_64-pc-windows-gnu
cargo check -p forma-kernel -p forma-layout -p forma-text -p forma-engine \
  -p forma-ax -p forma-design -p forma-shell -p forma-shell-native \
  -p forma-shell-web --all-targets --target x86_64-pc-windows-gnu

# D wasm
cargo build -p forma-shell-web --target wasm32-unknown-unknown
```

CI 的 `portable-cross-check` job 固化了 C 层（ubuntu + windows-gnu target）。

## 4. Cocoa 真窗口人工清单（M7.2 已自动化替代）

`cargo run -p forma-shell-native-macos --example window` 启动 480×320 窗口,逐项确认:

1. 窗口标题为 "FormaUI 原生窗口",内容区渲染标题/说明/按钮;
2. 点击"点我"→ 计数递增（P0 点击 → P1 信号 → P7 重绘）;
3. Tab → 按钮出现 2px 聚焦环;Shift+Tab 反向;
4. 拖动窗口边缘改变尺寸 → 视口/像素缓冲/图像视图同步,内容按新尺寸重排;
5. 关闭窗口 → 事件泵收到 CloseRequested 退出。

可无头验证项（已自动化）:`FORMA_SNAPSHOT=1` 首帧落盘 `target/native-window-frame.png`;
`FORMA_DEBUG=1` 打印 tick 报告。

## 5. 已知边界

- `forma-runtime-ts`（QuickJS C 构建）交叉到 Windows 需要 mingw 交叉 C 工具链,本轮未纳入 C 层;
  其宿主能力已被 wasm32 与 macOS 原生测试覆盖。
- Win32/Android 后端未实现（ADR-008 规划 M7.2 之后）,其验证待后端落地后补 D 层。
- 真窗口清单第 2/4/5 项本轮由快照 + 事件注入替代（见 `surface.rs` 的 `pump_os` 与示例）。
