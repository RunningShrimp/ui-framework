# `Forma-HMI-Twin`（`apps/forma-hmi-twin/`）产品设计与技术设计

> **日期**：2026-12-28 · **状态**：Draft for Review · **代码基线**：`HEAD` `558a51a`  
> **所属目录**：`apps/forma-hmi-twin/`（置于 `crates/` 之外，保持 `ADR-018` 11 核心 crate）  
> **上游依据**：[SPEC-V3-05](../../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) `SPEC-V3-05-R2` · [TASK-CHARTER.md](../../sdd/v3/TASK-CHARTER.md) · [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md) · [SPEC-V3-04](../../sdd/v3/SPEC-V3-04-EMBEDDED-PHASE-E2-DRMKMS-AND-MCU-HARDWARE.md)

---

## 1. 领域拆分：功能域与非功能域（Domain Decomposition）

### 1.1 六大功能域（`HT-FD1`–`HT-FD6`）

```mermaid
flowchart LR
    FD1["HT-FD1 实时遥测采集与多维可视化域"]
    FD2["HT-FD2 分级报警与安全联锁域"]
    FD3["HT-FD3 边缘设备现场操控与物理输入域"]
    FD4["HT-FD4 远程伴侣台与数字孪生同步域"]
    FD5["HT-FD5 AI 诊断与 HITL 安全参数校准域"]
    FD6["HT-FD6 硬件在环 HIL 自动化测试域"]

    FD1 --> FD2
    FD1 --> FD4
    FD3 --> FD2
    FD3 --> FD5
    FD4 --> FD5
    FD2 --> FD5
    FD5 --> FD6
    FD3 --> FD6
```

| 域 ID | 功能域名称 | 核心职责与用户能力 | 复用仓内基建与 SDD v3 契约 |
| --- | --- | --- | --- |
| **`HT-FD1`** | **实时遥测采集与多维可视化域** | 采集并渲染工业温控/伺服电机边缘节点实时遥测（温度、转速、电流、负载、总线电压），支持趋势曲线、瞬态波形、阈值刻度与管线拓扑 | `StatCard`、`PipelineGraph`、`TopologyNode`（`recipes/dashboard-kpi/view.rs`）、`Gauge`、`LevelMeter`、`RealtimeSparkline`、`WaveformView`、`LineChart` |
| **`HT-FD2`** | **分级报警与安全联锁域** | 管理 `Info` / `Warn` / `Critical` / `EStop` 四级 SCADA 报警生命周期（触发 → 未确认闪烁 → 人工确认 → 消音 → 清除）；急停与超限状态强制激活硬件联锁，禁止任何远程写入 | `AlarmBanner`（`recipes/dashboard-kpi/view.rs:91`）、`AlertBanner`、`Badge`、`StatusDot` |
| **`HT-FD3`** | **边缘设备现场操控与物理输入域** | 面向树莓派（DRM/KMS）及 MCU 级屏幕，支持电阻/电容触控与 `evdev` 旋钮/D-pad 确定性焦点环导航、长按急停确认与离线 `HMI_CJK_16` 中文位图显示 | `DrmCardHandle`、`FbdevSurface` 回退、`EvdevHotplugManager`、`forma bake-font` `HMI_CJK_16`、`DirectStripRenderer`、`embedded_hmi_pack()` |
| **`HT-FD4`** | **远程伴侣台与数字孪生同步域** | 与设备端共享同一份 Rust `domain/`，在 macOS / Linux / Windows / HarmonyOS Mobile & PC `2in1` 上实时镜像设备状态；支持鸿蒙 `onContinue`（`FHMC` `<= 128 KiB`）从平板巡检无缝接续到 PC `2in1` | `ContinuityEnvelope`（`FHMC`）、`HarmonyAvoidArea`、PC `2in1` 5 步沉浸式标题栏、`SplitPane`、`DockTabs` |
| **`HT-FD5`** | **AI 诊断与 HITL 安全参数校准域** | 外部 AI Agent 经 `forma-ax` MCP 只读查询遥测与报警日志，生成 PID 增益或温度阈值校准提案；所有写操作强制 `RiskTier::Destructive` 挂起 `HitlLedger`，经操作员单次审批与硬限幅校验后下发，并记录 SHA-256 `AuditJournal` 与可回滚 `TransactionLog` | `HitlApprovalCard`（`recipes/ai-chat-stream/view.rs:307`）、`HitlLedger`、`TransactionLog`、`AuditJournal`、`TOOL_QUERY_TELEMETRY`、`TOOL_ESCALATE_TO_HUMAN` |
| **`HT-FD6`** | **硬件在环（HIL）自动化测试域** | 使用 Python `HilHarness`（`bindings/forma-uniffi`）在 CI 中自动注入超温故障、旋钮步进序列、非法越界校准与 HITL 审批重放攻击，断言 UI 渲染、AX 语义状态与安全联锁不变量 | `bindings/forma-uniffi` `FormaSession`、`HilHarness`（`SPEC-V3-03-R5`）、`apps/forma-hmi-twin/hil/test_hmi_twin.py` |

### 1.2 六大非功能域（`HT-NFD1`–`HT-NFD6`）

| 域 ID | 非功能域 | 定量指标 / 硬性约束 | 验证方式 |
| --- | --- | --- | --- |
| **`HT-NFD1`** | **实时性与极低资源占用** | 树莓派冷启动首帧 **`< 100 ms`**；设备端原子翻页稳态 **`>= 30–60 FPS`**；`DirectStripRenderer` 验证 `128×64` Mono1bpp 条带 **`<= 128 B`**、`320×240` RGB565 10 行条带 **`<= 8 KiB`** 且 **`>= 30 FPS`** | Wave 15 单测与 `EMBEDDED-HARDWARE-PROOF.md` 真机实测 |
| **`HT-NFD2`** | **工业人因与功能安全** | 默认采用 `embedded_hmi_pack()`，APCA 正文 **`\|Lc\| >= 75`**；现场触控目标 **`>= 48×48 dp`**（适配手套操作）；`EI-07` 严禁校准确认设 `default_submit`；所有参数经 `SafetyBounds` 硬钳位 | `audit_ergonomics`、限幅边界单测 |
| **`HT-NFD3`** | **离线自治与硬件容错** | 断网/伴侣台失联时设备端 **100% 本地自治**（持续采集/报警/旋钮操控）；DRM `ATOMIC` 不支持时降级 `PAGE_FLIP` 再降级 `FbdevSurface`；`evdev` 拔插 `ENODEV` 零卡顿重连并保留 `TouchAxisCalibration` | 容错降级单测与拔插恢复测试 |
| **`HT-NFD4`** | **工业网络安全与可追溯性** | 遥测读取（`ReadOnly`）与参数校准（`Destructive`）权限隔离；`HitlLedger` 单次审批凭据防重放/过期；`FHMC` 跨设备载荷 **`<= 128 KiB`** + 路由白名单；每笔校准写入 SHA-256 链式 `AuditJournal` | HITL 绕过/重放负面单测、`AuditJournal::verify_dir` |
| **`HT-NFD5`** | **单仓双目标同构性** | `domain/` 零 UI/零 OS 依赖；`--features device` 与 `--features console` 共享同一状态机、限幅规则与协议模型（0 重复业务代码） | 双 feature 编译与 `forma-cli arch-lint` |
| **`HT-NFD6`** | **开源许可与长期合规** | 全部默认传递依赖兼容 **`MIT OR Apache-2.0`**（零 GPL/AGPL、零嵌入式出货版税）；预留 SBOM 与 CRA 审计链路 | 依赖许可核查清单、`Cargo.toml` 审查 |

---

## 2. 产品设计（Product Design）

### 2.1 参考工业场景与双用户画像

以**智能温控与伺服驱动边缘单元（Zone-A / Motor-1）**作为参考工业场景：
- **现场值守操作员（Device 端）**：佩戴手套在车间弱光/强眩光下通过 `800×480`（或 `480×320`）触控屏 + 物理旋钮快速巡检温度/转速、确认超温报警、审批本地校准与触发急停。
- **远程工艺工程师 + AI 诊断助手（Console 伴侣端）**：在 macOS / Linux / Windows / HarmonyOS 平板与 PC `2in1` 上通过拓扑图与波形排查震荡原因，审核 AI Agent 基于历史遥测给出的 PID 参数调优提案并签发单次 HITL 凭据。

### 2.2 核心业务闭环旅程

1. **J1 — 现场旋钮/触控巡检**：上电 `< 100 ms` 直出主仪表（`Zone-A` 温度、`Motor-1` 转速、功率负载），操作员转动旋钮顺时针切换高对比焦点环，点击进入波形/报警子页。
2. **J2 — 超温三级报警与联锁锁定**：`Zone-A` 温度突破 `Critical` 阈值（如 `88.5°C > 85.0°C`）→ 顶部常驻 `AlarmBanner` 警示并记录时间戳 → 若触发 `EStop` 则硬件联锁 `interlock_locked = true`，禁用一切参数写入按钮（仅允许现场复位）。
3. **J3 — AI Agent 诊断与提出校准提案**：外部 Agent 调用 `forma/query_telemetry` 读取近 60 秒温度过冲波形 → 提交 `propose_pid_calibration(kp, ki, kd)` → 系统自动对照 `SafetyBounds` 预校验（越界直接拒收）并转入 `HitlLedger` 挂起。
4. **J4 — 人工 HITL 审批下发与一键回滚**：伴侣台与设备端同步展示 `HitlApprovalCard`（清晰对比“当前值 → 建议值”及越界风险）→ 工程师核对并显式点击批准（无默认回车直批）→ 参数生效并写入 `TransactionLog` 检查点与 SHA-256 `AuditJournal`；若温度响应恶化可一键回滚至前一检查点。
5. **J5 — 鸿蒙平板 `onContinue` 接续至 PC `2in1`**：工程师在车间用鸿蒙平板巡检报警详情，靠近工位触发 `onContinue`（`FHMC` 信封携带当前选定节点、时间窗与视图路由，不含高危凭据）→ PC `2in1` 无缝展开四区诊断台继续复盘。

### 2.3 双端信息架构与线框设计

**Device 端（`800×480` / `480×320`，3 个极简页面，`>= 48×48 dp` 热区）**：

```text
+--------------------------------------------------+
| [E-STOP LOCK / OK] Zone-A  Alarm(1)  [Offline]   |  <- AlarmBanner (高对比)
+--------------------------------------------------+
|  +--------------+  +--------------+  +--------+  |
|  | Temp  74.2 C |  | RPM   1480   |  | Load   |  |  <- Gauge / StatCard
|  | [====o---]   |  | [======o-]   |  |  68%   |  |     (HMI_CJK_16)
|  +--------------+  +--------------+  +--------+  |
|  ~ ~ ~ ~ RealtimeSparkline (60s window) ~ ~ ~ ~  |
+--------------------------------------------------+
|  [1:主仪表*]   [2:报警列表]   [3:校准审批(1)]     |  <- 旋钮焦点环顺序 1→2→3
+--------------------------------------------------+
```

**Console 伴侣端（桌面 / HarmonyOS PC `2in1`，`>= 1280 dp` 四区联动）**：

```text
+---------------------------------------------------------------------------------+
| ToolBar: [Node: Edge-01 v] [Sync: Live/Local] [onContinue] [MCP] [Interlock OK] |
+---------------------+---------------------------------------+-------------------+
| PipelineGraph 拓扑  | KPI: StatCard(Temp/RPM/Load/Error)    | AI 诊断与 HITL    |
|  [PSU] -> [Drive]   |---------------------------------------|-------------------|
|          -> [ZoneA] | WaveformView / LineChart (PID 曲线)   | ToolCallCard      |
|                     |---------------------------------------| HitlApprovalCard  |
| AlarmBanner List    | 校准历史 & TransactionLog (一键回滚)  | (显式核对后批准)  |
+---------------------+---------------------------------------+-------------------+
| StatusBar: Device 60FPS DRM | Drift 12ms | Audit Chain OK | MIT OR Apache-2.0   |
+---------------------------------------------------------------------------------+
```

### 2.4 工业防误操作、降级态与视觉主题契约

- **高对比与色觉友好**：全部状态同时采用**颜色 + 图标 + 文字标签**三重编码（禁止仅靠红绿区分报警/正常）。
- **离线自治横幅**：伴侣台断链超过 3 秒，设备端仅在状态栏显示非阻塞 `Local Autonomous` 徽章，严禁弹窗遮挡仪表或急停区。
- **校准硬拒绝提示**：越界提案或联锁态下直接将“批准”置灰并展示准确原因（如 `"interlock_locked: 急停未复位"` 或 `"kp=12.0 超出安全区间 [0.1, 5.0]"`）。

---

## 3. 技术设计（Technical Design）

### 3.1 单仓双目标模块架构

```text
apps/forma-hmi-twin/
├── Cargo.toml                  # features: ["device", "console", "ohos", "hil"]
├── build.rs                    # device 特性下引用 forma bake-font 产物 HMI_CJK_16
├── src/
│   ├── lib.rs                  # 暴露纯 domain 与双端装配入口（供 HIL / 集成测试复用）
│   ├── main.rs                 # 根据 feature 启动 DRM/KMS/evdev 设备环或桌面/OHOS 伴侣环
│   ├── domain/                 # 纯 Rust 零平台/零 UI 依赖（可裸机兼容裁剪）
│   │   ├── telemetry.rs        # TelemetrySample、滑动时间窗缓冲
│   │   ├── alarm.rs            # AlarmSeverity、确认/消音/清除状态机与联锁推导
│   │   ├── safety_limits.rs    # SafetyBounds 硬钳位校验
│   │   ├── calibration.rs      # CalibrationProposal、单次 HITL 凭据消费与回滚快照
│   │   └── twin_state.rs       # TwinState、TwinDeltaFrame、FHMC 路由白名单投影
│   ├── transport/
│   │   ├── sync.rs             # 设备↔伴侣台有界增量同步（离线缓冲队列）
│   │   └── mcp_bridge.rs       # forma-ax 动作投影：ReadOnly 遥测 vs Destructive 校准
│   ├── ui_device/              # --features device（800x480/480x320，大热区，旋钮焦点）
│   │   ├── shell.rs
│   │   ├── gauges.rs
│   │   ├── alarms.rs
│   │   └── hitl_local.rs
│   └── ui_console/             # --features console（桌面/HarmonyOS PC 2in1 & Mobile）
│       ├── shell.rs
│       ├── topology.rs
│       ├── charts.rs
│       └── hitl_remote.rs
└── hil/
    └── test_hmi_twin.py        # Python UniFFI HilHarness 端到端故障注入与 HITL 回归
```

### 3.2 核心 Rust 数据模型与安全硬钳位状态机

```rust
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TelemetrySample {
    pub ts_ms: u64,
    pub temp_c: f32,
    pub motor_rpm: f32,
    pub current_a: f32,
    pub load_pct: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceMode { Normal, Degraded, InterlockLocked, EmergencyStop }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AlarmSeverity { Info, Warn, Critical, EStop }

#[derive(Clone, Debug, PartialEq)]
pub struct AlarmRecord {
    pub id: u64,
    pub severity: AlarmSeverity,
    pub code: String,
    pub message: String,
    pub raised_ts_ms: u64,
    pub acknowledged: bool,
    pub silenced: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SafetyBounds {
    pub kp_range: (f32, f32),
    pub ki_range: (f32, f32),
    pub kd_range: (f32, f32),
    pub temp_limit_range_c: (f32, f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CalibrationProposal {
    pub proposal_id: String,
    pub target_zone: String,
    pub kp: f32,
    pub ki: f32,
    pub kd: f32,
    pub temp_limit_c: f32,
    pub rationale: String,
    pub hitl_token_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CalibrationCommitResult {
    Applied { tx_id: u64, audit_hash_hex: String },
    RejectedSafetyBounds { field: String, value: f32, min: f32, max: f32 },
    RejectedInterlock { mode: DeviceMode },
    RejectedMissingOrReplayedHitl,
}
```

- **硬约束执行顺序（不可绕过）**：① 检查 `DeviceMode`（`EmergencyStop`/`InterlockLocked` 立即拒收）→ ② 检查 `SafetyBounds`（含 `is_finite()` 校验，禁止 `NaN`/`Inf`）→ ③ 调用 `HitlLedger::redeem` 消费单次凭据（缺失/过期/重放一律拒收）→ ④ 写入 `TransactionLog` 变更前快照 → ⑤ 提交新参数并追加 FIPS 180-4 SHA-256 `AuditJournal`。

### 3.3 硬件容错路径与 HITL 校准时序

```mermaid
flowchart LR
    DRM["/dev/dri/card0 (DrmCardHandle ATOMIC)"]
    PF["Legacy PAGE_FLIP"]
    FB["FbdevSurface (Fallback)"]
    EV["EvdevHotplugManager (ENODEV Recovery)"]
    UI["Device UI (embedded_hmi_pack |Lc|>=75)"]

    DRM -->|"ENOTSUP"| PF
    PF -->|"ENOENT / Err"| FB
    DRM --> UI
    PF --> UI
    FB --> UI
    EV --> UI
```

```mermaid
sequenceDiagram
    participant AG as "AI Agent (MCP)"
    participant AX as "forma-ax (GovernanceGate)"
    participant OP as "操作员 (Device / Console)"
    participant DM as "HMI Domain (SafetyBounds)"
    participant JR as "TransactionLog + AuditJournal"

    AG->>AX: "forma/query_telemetry"
    AX-->>AG: "TelemetrySample[] (ui-state-not-instructions)"
    AG->>AX: "propose_pid_calibration (Destructive)"
    AX->>DM: "validate_safety_bounds(proposal)"
    DM-->>AX: "Bounds OK (Pending HITL)"
    AX-->>OP: "推送 HitlApprovalCard (无 default_submit)"
    OP->>AX: "显式批准 (签发单次 HitlLedger token)"
    AX->>DM: "commit_calibration(proposal, token)"
    DM->>JR: "record checkpoint + SHA-256 hash chain"
    JR-->>OP: "Applied (可一键回滚)"
```

### 3.4 编译特性矩阵、字体流水线与 `< 100 ms` 启动拆解

| Feature 组合 | 目标平台 | 图形与输入路径 | 字体方案 |
| --- | --- | --- | --- |
| `--features device` | Raspberry Pi Linux | `DrmCardHandle` → `FbdevSurface` 回退 + `EvdevHotplugManager` | 离线 `forma bake-font --size 16 --bpp 1 --name HMI_CJK_16`（零 1.74 MiB OTF） |
| `--features console` | macOS / Linux Wayland / Windows | `GpuSurfaceSource` / `linux-wayland` + 桌面 IME / A11y | Wave 12 共享字体注册表 + `IconRegistry` |
| `--features console,ohos` | HarmonyOS Mobile / PC `2in1` | `OH_ArkUI_SurfaceHolder` + `VK_OHOS_SURFACE` + `FHMC` `onContinue` | 共享字体注册表 + `HarmonyAvoidArea` |
| `--features hil` | CI / 开发机 | `HeadlessShell` + `VirtualClock` + `bindings/forma-uniffi` | 内置最小子集 / 测试字体 |

**RPi `< 100 ms` 冷启动关键路径预算**：内核/DRM 打开及双 dumb buffer 分配 `<= 35 ms` → 静态 `HMI_CJK_16` 与 `embedded_hmi_pack` 零 I/O 初始化 `<= 10 ms` → `NodeArena` 建树与 `taffy` 首帧布局 `<= 15 ms` → 首帧条带/像素渲染与原子翻页 `<= 30 ms` → 余量 `>= 10 ms`。

### 3.5 三级自动化验证矩阵

| 层级 | 覆盖内容 | 执行命令 |
| --- | --- | --- |
| **L1 纯域单测** | `SafetyBounds`（含 `NaN`/`Inf`）、急停联锁拒写、缺失/过期/重放 HITL 凭据拦截、`TransactionLog` 回滚、`FHMC` 路由白名单 | `cargo test --manifest-path apps/forma-hmi-twin/Cargo.toml` |
| **L2 Python HIL 端到端** | 故障注入触发 `Critical`/`EStop` → 旋钮切页 → 尝试越界校准被拒 → 人工签发 HITL 后成功生效 → AX 语义树与 PNG 断言 | `pytest apps/forma-hmi-twin/hil/test_hmi_twin.py` |
| **L3 真机与 MCU 证明** | 树莓派 DRM/KMS + 触控/旋钮热插拔实测冷启动 `< 100 ms`；MCU（RP2350/ESP32-S3）`DirectStripRenderer` 条带 RAM 实测（未上板时如实标记 `pending-hardware`） | `docs/acceptance/EMBEDDED-HARDWARE-PROOF.md` |
