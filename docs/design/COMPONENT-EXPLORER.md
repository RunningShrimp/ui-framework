# 组件工作台首个切片

依据 [ADR-017](../adr/ADR-017-CODE-IS-A-LIABILITY.md)、[帧循环 §4](../architecture/core-engine-and-ergonomic-api.md) 和 [平台设计 §3](../architecture/platform-design-languages-and-adaptive-architecture.md)。

同一用例在独立上下文中重复预览。用例只组合 Forma-Rust 控件。预览宿主负责选择目标平台、视口、状态和品牌，按环境解析设计包，在绘制前将语义令牌交给引擎。品牌覆盖局部令牌，保留平台行为和高对比优先级。复用现有 CPU 后端输出实际 RGBA，比较状态、语义和画面。宿主预览与系统窗口验收分别记录。

## 先保护的行为

| 复现 | 期望与责任方 |
| --- | --- |
| 两个预览的信号或 Memo 恰好同槽 | kernel 在读取前验证图身份，拒绝外图，不污染依赖 |
| 切换失效的预览根 | engine 中止帧后释放写入限制，下一合法帧可运行 |
| 替换编辑中的多字节文本后输入 | engine 保持选区和光标为合法 UTF-8 边界 |
| 仅切换颜色角色 | engine 的绘制缓存失效，实际提交新颜色 |
| TS 两条派生路径汇合后刷新预览 | 在同一轮先传播失效再求值，effect 只观察一次完整结果，重新收集动态依赖 |
| Rust 预览初次挂载或更新时交互项名称为空 | DSL 保留所有交互项的语义登记，由 `sync_semantics` 复用内核 P2 名称校验，匿名布局容器仍省略 |
| 改变视口尺寸或在下一帧恢复原尺寸 | engine 提交整帧并报告全视口重绘。尺寸与场景不变时继续跳过 |
| 指针在命中范围外抬起 | engine 忽略未命中的 `PointerUp`，避免误触焦点按钮。命中时沿用既有点击合成规则，显式点击和键盘路径不变 |
| Web 预览首帧 | 浏览器的 wasm32-unknown-unknown 没有 std 单调时钟。引擎未注入时钟、CPU 光栅无法计时时记 0 表示不可测，禁用这些样本做耗时判定。全帧和局部绘制共用计时逻辑 |
| Linux 构建 TS 示例及 GTK 测试 | 仅在 macOS 编译窗口入口，两个示例共用剥型。GTK 真实实现和桩保持同一挂接签名，拒绝空句柄 |

各行为独立复现后修改，用原有错误类型和调度边界。禁止引入新外部依赖、另建渲染器或更改预算。跨端交付还需要在每个系统挂接同一用例并验证输入、读屏、窗口生命周期和截图。

## Android 宿主前置条件

按 [ADR-008](../adr/ADR-008-native-window-backend-and-unsafe-boundary.md) 在壳层核对 NDK 27.2.12479018 的 ABI。`android/native_window.h` 中 `ANativeWindow_Buffer` 以六个 `uint32_t` 结尾。用 NDK 的 arm64 Clang 对照旧声明时，系统结构为 48 字节，旧声明仅 32 字节。宿主测试校验锁定窗口所需的缓冲区大小和字段偏移。`android_native_app_glue.c` 的 `ANativeActivity_onCreate` 返回 `void`，Android 编译时同时校验 Rust 导出入口与重命名后的 C 入口签名。`android/looper.h` 要求输入队列的可选回调返回 `int`。链接通过后仍须单独做设备上的输入与呈现验收。

### Android 动态库的 16 KiB 对齐

按[移动端规范 FORMA-AND-001](../architecture/mobile-and-harmonyos-architecture.md)，每个 ELF `PT_LOAD` 段的 `p_align` 至少为 `0x4000`。NDK r27c 默认链接的调试版和发布版各有四段，实测均为 `0x1000`。仅对 Android arm64 宿主的 `cdylib` 传入 `-Wl,-z,max-page-size=16384`。此检查覆盖这一个动态库，整包内其他库、APK 对齐与 16 KiB 设备启动仍需单独验收。

在 macOS 仓库根目录设置 `ANDROID_NDK_HOME` 并安装 `aarch64-linux-android` 目标后执行以下检查。

```bash
set -eo pipefail
bin="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/darwin-x86_64/bin"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/aarch64-linux-android24-clang"
export CARGO_TARGET_DIR="$PWD/target/android-abi"
cargo build --locked --target aarch64-linux-android -p forma-shell-native-android
cargo build --locked --target aarch64-linux-android -p forma-shell-native-android --release
for mode in debug release; do
  so="$CARGO_TARGET_DIR/aarch64-linux-android/$mode/libforma_shell_native_android.so"
  "$bin/llvm-readelf" -lW "$so" | python3 -c '
import sys
align = [int(row.split()[-1], 0) for row in sys.stdin if row.strip().startswith("LOAD ")]
print(sys.argv[1], align)
sys.exit(0 if align and min(align) >= 16384 else 1)' "$mode"
done
```

## Live DX Workbench 升级（SDD v2 Wave 11E / `SPEC-V2-05-R5`）

`examples/forma-workbench` 保持零 HTML/CSS/JS、由 `forma-rust-dsl` 真实控件自举，现已接入 v2 单一真相源与实时诊断能力：

| 能力 | 实现入口与契约 |
| --- | --- |
| **`CORE_WIDGET_META` 单一真相源** | 消费 `forma_rust_dsl::widgets::CORE_WIDGET_META`（共 **7** 项：`select`、`data-table`、`modal-dialog`、`tabs`、`accordion`、`card`、`auto-form`），自动对齐 Workbench 用例、属性旋钮（Knobs）与导出文档。 |
| **8 平台 / 7 套官方 DLP + 扩展风格** | `ALL_PLATFORMS` 覆盖 macOS、Windows、Linux GNOME、iOS、Android、HarmonyOS Mobile、HarmonyOS PC、Web，经 `platform_dlp_id()` 映射至 7 套官方 DLP，并附带第三方风格包演示（`CyberpunkWorkbenchStyle`、`SUNSET_DTCG_JSON` / `load_sunset_dtcg_pack`）。 |
| **300% 动态字号** | `TextScaleAddon` 支持 `0.8x`–`3.0x`（最高 `300%`）连续缩放并驱动 `AdaptiveEnvironment::text_scale`。 |
| **`EI-01..08` 实时诊断叠层** | `InspectorFlags` 提供 `bounds`、`hit_rects`、`focus_order`、`ax_roles`、`grid`、`safe_area`、`voronoi`、`apca`、`ax_tags` 开关（无副作用诊断叠层，不篡改场景语义）。 |
| **回环 `Attach` 检查器标签** | 右侧面板提供 `Knobs / Addons / Tokens / Log / Attach` 五个标签；`Attach` 仅允许回环地址（`127.0.0.1:7777` / `[::1]:7777`），发送有界读取的 NDJSON `AttachProtocol` v1 `inspect` 请求并展示状态与最新快照；`wasm32` 目标隐藏并禁用该标签。 |
| **`--export-llms` → `.forma/llms-cache/`** | `forma-workbench --export-llms <dir>`（也可由 `forma dev --workbench --export-llms` 调用）由 `export_llms_cache` 确定性生成 `llms-api.md` 与 `components/<id>/SKILL.md`。 |
| **外置 `recipes/` 可弹射配方库** | 仓库根 `recipes/`（独立于 `crates/` 与 `examples/`）通过 `recipes/index.json` 索引 **6** 份 Tier-3 初始配方：`settings-shell`、`crud-table`、`ai-chat-stream`、`auth-form`、`master-detail`、`dashboard-kpi`，由 `forma add <recipe>` 校验安全边界后弹射并自动缓存对应 `SKILL.md` 至 `.forma/llms-cache/`。 |
