# SPEC-V4-06: 8 端原生混合视图合成、HDR/确定性金图与 AI 语义树超越基线

> **状态**：Draft · **日期**：2026-12-30 · **波次**：Wave 41（`P2-1`, `P2-2`, `P2-3`）  
> **代码基线**：`HEAD` `44aef71`  
> **所属 Crate / 目录**：`crates/forma-kernel/src/{extension.rs,accesskit.rs}` · `crates/forma-render/` · `crates/forma-design/` · `crates/forma-ax/` · `crates/forma-platform/` · `crates/forma-cli/` · `scripts/e2e-governance-smoke.sh` · `.github/workflows/`  
> **追踪审计项**：`FG-14`, `FG-27`, `PC-02`（以及超越 Qt/Flutter/Tauri 的全 8 端 `L0` 混合嵌入空白与 `L3/L4` 复审门槛）  
> **关联文档**：[TASK-CHARTER.md](./TASK-CHARTER.md) · [ADR-010](../../adr/ADR-010-ACCESSKIT-V3-GEOMETRY-PAYLOAD.md) · [ADR-011](../../adr/ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](../../adr/ADR-017-CODE-IS-A-LIABILITY.md)

---

## 1. 现状审计（Grounded Current-State Audit）

| 缺陷域 | 精确文件与行号 | 实证问题 |
| --- | --- | --- |
| 原生混合视图嵌入 8/8 `L0` | 全仓（`T4-09`, `F5-01`） | 零 `WKWebView`/`ICoreWebView2`/`wl_subcompositor`/`XReparentWindow`/`OH_ArkUI_NodeContent`/`SurfaceTexture`/`CVMetalTextureCache`/Web DOM 叠层合成与事件穿透 |
| 广色域/HDR 与模糊管线瓶颈 | `crates/forma-render/src/gpu.rs`, `crates/forma-design/` | `pick_surface_format` 拒绝 `*Srgb`/`Rgba16Float`/`Rgb10a2Unorm`；`forma-design` 将 P3 token 截断为 8-bit sRGB；任意 `BackdropBlur` 令 `present_frame_damaged` 退化为整帧重绘；每个模糊独立提交 `CommandEncoder`/`queue.submit`；嵌套模糊退化为纯色矩形 |
| 像素回归覆盖失真与图集漂移 | `crates/forma-render/`, `crates/forma-cli/` | `forma capture --check` 仅比对 `vello_cpu` SHA-256（无 GPU/Web/模拟器金图）；`glifo 0.6.0` 存在历史依赖 ±1-LSB 打包漂移 |
| AI 语义树与治理冒烟不全 | `crates/forma-runtime/`, `crates/forma-ax/`, `scripts/e2e-governance-smoke.sh:13-17` | `accesskit_wire::encode_tree_update` 丢弃 `LiveRegion`/`AxRelation`/`agent_actions`；`e2e-governance-smoke.sh` 仅测只读 `inspect_tree`，缺 HITL/mutating/GenUI/`LiveAxBridge` 端到端闭环 |
| 8 端真机/模拟器矩阵缺失 | `.github/workflows/` | Android、iOS、HarmonyOS-Mobile、HarmonyOS-PC 均无自动化真机/模拟器闭环，阻止全仓进入 `L3/L4` |

---

## 2. 破坏性变更与删除清单（ADR-017）

| 删除 / 替换目标 | 位置 | 替代方案 |
| --- | --- | --- |
| `forma-design` 将 Display P3 色值静默截断为 sRGB8 | `crates/forma-design/` | 保留宽色域浮点 `ColorSpace::DisplayP3` / `ExtendedLinear`（仅在 SDR 输出端做色域映射） |
| `pick_surface_format` 拒绝 `Rgba16Float`/`Rgb10a2Unorm`/sRGB | `crates/forma-render/src/gpu_window.rs` | 优先协商宽色域/HDR 格式并向下安全回退 |
| 每个 `BackdropBlur` 单独 `queue.submit` | `crates/forma-render/src/gpu.rs` | 单帧合并至单一 `CommandEncoder` 并在脏矩形裁剪区内采样 |
| `encode_tree_update` 静默丢弃 `LiveRegion`/`AxRelation`/`agent_actions` | `crates/forma-platform/` / `accesskit_wire` | 全量编解码并直通 8 端读屏桥与 `forma-ax` |
| 仅 `vello_cpu` SHA-256 哈希比对 | `crates/forma-cli/` (`capture --check`) | 跨后端感知阈值金图回归（`max_channel_diff <= 2`, `SSIM >= 0.995`） |

---

## 3. 核心架构与精确 API 契约

### 3.1 统一混合视图槽位 `SceneItem::NativeViewSlot`（`forma-kernel/src/extension.rs`）

```rust
/// 跨端原生混合视图代际句柄（WebView / Video / Map，SPEC-V4-06-R1）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NativeViewId { pub index: u32, pub gen: u32 }

/// 混合视图合成层描述（Z-order、圆角裁剪与输入穿透策略）。
#[derive(Clone, Debug, PartialEq)]
pub struct NativeViewSlot {
    pub view_id: NativeViewId,
    pub rect: Rect,
    pub clip_radius: f32,
    pub z_order: i32,
    pub occluding_rects: alloc::vec::Vec<Rect>, // UI 悬浮遮挡区，命中时拦截不穿透
}
```
各端 `HybridSurfaceHost` 绑定：
- **macOS**：`WKWebView` / `IOSurface` 纹理叠层
- **Windows**：`ICoreWebView2` / `IDCompositionVisual`
- **Linux Wayland**：`wl_subcompositor` 子表面
- **Linux X11**：`XReparentWindow`
- **HarmonyOS-PC / Mobile**：`OH_ArkUI_NodeContent`
- **Android**：`SurfaceTexture` / `AHardwareBuffer`
- **iOS**：`CVMetalTextureCache` / `WKWebView`
- **Web**：同步几何定位 DOM Overlay 层

### 3.2 HDR/Display P3 与单 `CommandEncoder` 脏区模糊

- `GpuWindowConfig::color_space: ColorSpacePreference`（`SdrSrgb | DisplayP3 | HdrExtendedLinear`），macOS/iOS 启用 `wantsExtendedDynamicRangeContent` / `kCGColorSpaceExtendedLinearDisplayP3`。
- 重写 `DualKawasePipelines::encode_all(encoder, blurs, dirty_rect)`：整帧全部模糊 Pass 与主 Pass 共用 **`1`** 个 `CommandEncoder`，嵌套模糊使用两级 ping-pong 池而非退化为纯色矩形，且脏区外模糊不触发全帧重绘。

### 3.3 确定性图集与跨后端金图回归矩阵

- 消除 `glifo 0.6.0` ±1-LSB 历史依赖打包漂移：渲染金图前冻结确定性按 `(font_id, glyph_id, size_bits)` 排序预热（若上游 `glifo` 内部仍漂移，则启用独立确定性矩形装箱或记录精确升级）。
- `forma capture --check --backends cpu,gpu,web,sim`：输出每后端像素 `max_channel_diff`、`mean_abs_err` 与 `SSIM` JSON，任一超限返回非 `0`。

### 3.4 AI 语义树 `LiveRegion` 全链路与 HITL E2E 闭环

- `encode_tree_update` 完整保留 `LiveRegion`（`Polite`/`Assertive`）、`AxRelation`（`LabelledBy`/`DescribedBy`/`Controls`）与 `agent_actions`。
- 8 端 OS 读屏桥统一实现 `@eN` 节点读取与语义动作回传（含 OHOS `ArkUI_AccessibilityProvider` 完整节点属性+反向动作、iOS `UIAccessibilityElement` 接通 Rust 内核）。
- 扩充 `scripts/e2e-governance-smoke.sh`：除只读 `inspect_tree` 外，覆盖 HITL 审批票据签发/核销（`HitlLedger::redeem`）、mutating 动作状态验证、A2UI 沙盒断言与 `LiveAxBridge` 30Hz SSE 推送。

### 3.5 8 端真机/模拟器自动化矩阵与 `L3/L4` 复审

- 配置 `.github/workflows/platform-matrix.yml`（Nightly + release PR 必跑），覆盖：`Windows`、`Linux(Wayland weston + X11 Xvfb)`、`macOS`、`Web(Chrome CDP)`、`Android(API 35 Emulator)`、`iOS(Simulator)`、`HarmonyOS-Mobile`、`HarmonyOS-PC`（缺物理设备 runner 时诚实标注 `runner-pending`，不假绿）。
- 生成 `docs/acceptance/wave-41-re-audit-packet.md` 作为重跑 4 阶段审计的输入证据包。

---

## 4. 规范性需求（Normative Requirements）

- **SPEC-V4-06-R1（8 端混合视图合成）**：MUST 提供零外依 `NativeViewSlot` 与 8 端 `HybridSurfaceHost` 适配，实现 Z-order 交错、圆角/滚动裁剪、遮挡区 UI 命中拦截与零 CPU 回读视频纹理路径。
- **SPEC-V4-06-R2（HDR/P3 与模糊批处理）**：`forma-design` MUST 保留宽色域 P3 浮点色值；GPU 后端 MUST 支持 `DisplayP3`/`Rgba16Float` 交换链协商；整帧多处/嵌套 `BackdropBlur` MUST 合并进 `1` 个 `CommandEncoder` 且支持脏矩形局部重绘。
- **SPEC-V4-06-R3（跨端金图一致性）**：`forma capture --check` MUST 覆盖 CPU、GPU（Metal/DX12/Vulkan）、Web（WebGPU/WebGL2/Canvas2D）与模拟器金图对比，强制 `max_channel_diff <= 2` 且 `SSIM >= 0.995`。
- **SPEC-V4-06-R4（AI 语义树全链路）**：`LiveRegion`/`AxRelation`/`agent_actions` MUST 端到端贯穿 `forma-kernel` → `accesskit_wire` → 8 端 OS 读屏桥与 `forma-ax` MCP；`e2e-governance-smoke.sh` MUST 覆盖 HITL 审批、mutating 动作与 `LiveAxBridge`。
- **SPEC-V4-06-R5（8 端矩阵与诚实放行）**：`.github/workflows/platform-matrix.yml` MUST 覆盖 8 端自动化验证并在无硬件/模拟器 runner 时显式标记待运行而非跳过返回 `0`。

---

## 5. 可证伪机检验收标准（Acceptance Criteria）

- **SPEC-V4-06-AC1**：混合视图合成测试断言：UI 悬浮遮挡中心点点击命中 UI 节点，非遮挡透出区命中原生视图；圆角/滚动裁剪像素 `SSIM >= 0.99`。
- **SPEC-V4-06-AC2**：视频外部纹理测试通过 GPU 计数探针验证 `readPixels` / `memcpy` 调用数 == `0`。
- **SPEC-V4-06-AC3**：macOS/iOS 交换链格式枚举单测断言支持 `DisplayP3` / `Rgba16Float`；`forma-design` 解析 P3 token 后色域分量不被截断为 sRGB8。
- **SPEC-V4-06-AC4**：1000 帧含 3 个 `BackdropBlur`（含 1 组嵌套）压力测试断言：每帧 `CommandEncoder` 创建数 == `1`、`queue.submit` 数 == `1`，局部脏更新仅重绘脏矩形。
- **SPEC-V4-06-AC5**：`forma capture --check --backends cpu,gpu,web` 退出码 `0`，JSON 报告全部场景 `max_channel_diff <= 2` 且 `SSIM >= 0.995`；连续 2 次不同历史顺序渲染图集哈希完全一致。
- **SPEC-V4-06-AC6**：`accesskit_wire` 往返单测断言 `LiveRegion`、`AxRelation`、`agent_actions` 零字段丢失；8 端 `@eN` 集成测试均通过真实动作执行验证。
- **SPEC-V4-06-AC7**：`bash scripts/e2e-governance-smoke.sh` 全绿，覆盖 `inspect_tree` + HITL 票据签发/核销 + mutating 动作 + A2UI 沙盒 + `LiveAxBridge` SSE 推送。
- **SPEC-V4-06-AC8**：`.github/workflows/platform-matrix.yml` 通过 `actionlint` 校验且无 `exit 0` 跳过分支。
- **SPEC-V4-06-AC9**：统一双系统退出门禁全绿并产出 `wave-41-re-audit-packet.md`。

---

## 6. 交付产物清单（Deliverables / Artifacts）

| 产物类型 | 精确路径 | 说明 |
| --- | --- | --- |
| 混合视图协议与 8 端实现 | `crates/forma-kernel/src/extension.rs`, `crates/forma-render/`, `crates/forma-platform/src/` | `NativeViewSlot`、`HybridSurfaceHost` 与 8 端原生层/事件穿透 |
| HDR/P3 与模糊批处理 | `crates/forma-render/src/{gpu.rs,gpu_window.rs}`, `crates/forma-design/` | 宽色域令牌、HDR 交换链、单 Encoder 脏区/嵌套模糊 |
| 跨后端金图基础设施 | `crates/forma-cli/src/capture.rs`, `tests/goldens/` | 确定性图集排序与 `SSIM`/`max_channel_diff` 校验 |
| AI 语义树与治理冒烟 | `crates/forma-kernel/src/accesskit.rs`, `crates/forma-ax/`, `scripts/e2e-governance-smoke.sh` | `LiveRegion`/`AxRelation`/`agent_actions` 全链路与 HITL E2E |
| 8 端矩阵 CI 与复审包 | `.github/workflows/platform-matrix.yml`, `docs/acceptance/wave-41-re-audit-packet.md` | 8 端真机/模拟器矩阵与新一轮 4 阶段审计证据包 |
