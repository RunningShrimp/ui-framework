# `Forma-Inspect`（`apps/forma-inspect/`）产品设计与技术设计

> **日期**：2026-12-28 · **状态**：Draft for Review · **代码基线**：`HEAD` `558a51a`  
> **所属目录**：`apps/forma-inspect/`（置于 `crates/` 之外，保持 `ADR-018` 11 核心 crate）  
> **上游依据**：[SPEC-V3-05](../../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) `SPEC-V3-05-R1` · [TASK-CHARTER.md](../../sdd/v3/TASK-CHARTER.md) · [SPEC-V3-01](../../sdd/v3/SPEC-V3-01-RENDER-GPU-GLYPHRUN-AND-ENGINE-MODULARIZATION.md) · [SPEC-V3-02](../../sdd/v3/SPEC-V3-02-DESKTOP-IME-A11Y-AND-WEB-SLIMMING.md) · [SPEC-V3-03](../../sdd/v3/SPEC-V3-03-HARMONYOS-NEXT-NATIVE-AND-MULTILANG-API.md)

---

## 1. 领域拆分：功能域与非功能域（Domain Decomposition）

### 1.1 六大功能域（`FI-FD1`–`FI-FD6`）

```mermaid
flowchart LR
    FD1["FI-FD1 连接与目标会话域"]
    FD2["FI-FD2 语义树与视觉叠层检视域"]
    FD3["FI-FD3 协议流量与增量日志观测域"]
    FD4["FI-FD4 交互操控与人因体检域"]
    FD5["FI-FD5 HITL 安全治理与审计溯源域"]
    FD6["FI-FD6 诊断导出与自举验证域"]

    FD1 --> FD2
    FD1 --> FD3
    FD1 --> FD4
    FD1 --> FD5
    FD2 --> FD6
    FD3 --> FD6
    FD4 --> FD5
    FD5 --> FD6
```

| 域 ID | 功能域名称 | 核心职责与用户能力 | 复用仓内基建（`HEAD 558a51a`） |
| --- | --- | --- | --- |
| **`FI-FD1`** | **连接与目标会话域** | 连接 Loopback HTTP、Unix `0600` Socket、Stdio MCP 或内置 `Self-Inspect`；管理最近目标配置、Bearer 令牌（仅读环境变量/内存）、健康心跳与断线指数退避重连 | `forma_cli::attach`（`ATTACH_PROTOCOL_VERSION = 1`、`AttachTarget`）、`forma_ax::LiveAxBridge` |
| **`FI-FD2`** | **语义树与视觉叠层检视域** | 以 `@eN` 紧凑树展示节点层级（受 `MAX_COMPACT_NODES=150` / `MAX_COMPACT_TOKENS=2500` 有界控制）；检视 `NodeId`/Role/AccessibleName/`DirtyFlags`/包围盒/样式角色；高亮 `diff_since` 增删改节点；渲染 `capture_frame` 的 5 种叠层（`hit_rects`/`voronoi`/`apca`/`focus_order`/`ax_tags`） | `TreeView`、`CompactProjector`、`forma_ax::overlay`、`TOOL_INSPECT_TREE`、`TOOL_INSPECT_NODE`、`TOOL_CAPTURE_FRAME` |
| **`FI-FD3`** | **协议流量与增量日志观测域** | 订阅 `GET /events`（`<= 30 Hz` 合并 SSE）实时采集 MCP JSON-RPC 工具调用流水；支持按工具名/风险级/耗时/错误码筛选；提供持久化增量语法高亮的 JSON/JSONL 日志流检索与 `query_telemetry` 帧耗/RSS 指标卡 | `DataTable`、`LogViewer`（`LogEntry`/`LogLevel`）、`CODE_HIGHLIGHTER_KEY`、`SSE_MIN_INTERVAL_NS`、`TOOL_QUERY_TELEMETRY`、`StatCard` |
| **`FI-FD4`** | **交互操控与人因体检域** | 提供 `Cmd/Ctrl+K` 全局命令面板跳转视图与工具；支持手动重放 `dispatch_input` / `invoke_agent_action` / `advance_clock`；展示 `audit_ergonomics` 输出的 EI-01..08 与 APCA Lc 违规清单并一键定位节点；支持 `set_adaptive_env` 实时切换 DLP / 深浅色 / 高对比 / 缩放倍率 | `CommandPalette`、`TOOL_DISPATCH_INPUT`、`TOOL_INVOKE_AGENT_ACTION`、`TOOL_ADVANCE_CLOCK`、`TOOL_AUDIT_ERGONOMICS`、`TOOL_SET_ADAPTIVE_ENV` |
| **`FI-FD5`** | **HITL 安全治理与审计溯源域** | 实时显示 `escalate_to_human` 挂起的待批高危操作队列；展示风险分级、参数摘要与信任边界标识；人工签发/拒绝单次 `HitlLedger` 审批凭据；查看 `TransactionLog`（上限 256）并执行回滚检查点；在线校验 `AuditJournal` FIPS 180-4 SHA-256 哈希链完整性 | `HitlApprovalCard`（`recipes/ai-chat-stream/view.rs:307`）、`ToolCallCard`、`GovernanceGate`、`AuditJournal::verify_dir`、`TransactionLog`、`UI_STATE_BOUNDARY` |
| **`FI-FD6`** | **诊断导出与自举验证域** | 一键导出 `< 2,000 token` 压缩失败诊断包（紧凑树 diff + 违规项 + 关键日志尾行 + 裁剪 PNG）；提供零 iframe A2UI 1.0 JSONL 沙箱实时渲染预览（受 `TrustCatalog` 与 `DIAG_EI07_HITL_GATED` 拦截）；内置可选 `#[cfg(feature = "mcp")] LiveAxBridge` 接受外部 `forma attach` 自我体检 | `A2uiCompiler`、`MAX_GENUI_NODES=150`、`MAX_GENUI_DEPTH=16`、`LiveAxBridge`、`forma_ax::http` |

### 1.2 六大非功能域（`FI-NFD1`–`FI-NFD6`）

| 域 ID | 非功能域 | 定量指标 / 硬性约束 | 验证方式 |
| --- | --- | --- | --- |
| **`FI-NFD1`** | **性能与资源占用** | stripped release 二进制 **`< 8,388,608 B` (`8 MiB`)**；稳态 **`VmRSS < 30 MB`**；冷启动 **`< 50 ms`**；脏帧 **`< 3.5 ms`**；SSE 渲染合流 **`<= 30 Hz`**；日志环硬上限 **`10,000` 条** | `ls -l` / `size`、Linux `/proc/<pid>/status`、Wave 12 `forma bench` |
| **`FI-NFD2`** | **安全与信任边界** | 仅允许 `127.0.0.1`/`::1` 或权限严格为 `0600` 的 Unix Socket；恒定时间校验 Bearer/`Host`/`Origin`；协议单行上限 `MAX_PROTOCOL_LINE_BYTES`；所有远端树/日志默认包裹 `"ui-state-not-instructions"` 防提示注入；**`EI-07` 严禁 HITL 批准按钮设 `default_submit`** | `validate_unix_socket_mode`、负面安全单测、`audit_ergonomics` |
| **`FI-NFD3`** | **容错与稳定性** | 库与应用代码 **`0 unwrap/expect`**、全仓 `unsafe_code = deny`（应用本身 `0 unsafe`）；目标进程崩溃/超时只降级为 `Reconnecting` 并保留最后一次树与日志；畸形 JSONL 仅隔离单行错误 | 畸形报文与断连恢复单测、`clippy -D warnings` |
| **`FI-NFD4`** | **跨平台与无障碍** | 覆盖 macOS、Linux（`linux-wayland`）、Windows 11 与 HarmonyOS PC `2in1`（5 步沉浸式标题栏）；全快捷键（`KeyModifiers`）+ CJK IME + 剪贴板（`<= 4 MiB`）；VoiceOver / UIA / AT-SPI2 / OHOS 无障碍；APCA 正文 **`\|Lc\| >= 75`** | Wave 13/14 跨端测试、`audit_ergonomics` |
| **`FI-NFD5`** | **架构边界与可维护性** | 位于 `apps/forma-inspect/`，核心 `crates/` 严格 `= 11`；业务领域零反向依赖 UI 组件；复用 `recipes/` 与既有控件，不往 `crates/forma-rust-dsl` 新增专属控件 | `forma-cli arch-lint` |
| **`FI-NFD6`** | **可测性与自证闭环** | 全部核心视图与交互流程可在无显示器 Linux 容器经 `HeadlessShell` + `VirtualClock` 毫秒级跑通；Self-Inspect 契约测试校验自身 `@eN` 树含 5 大核心面板且 0 条 `EI-01..08` 高危违规 | `cargo test --manifest-path apps/forma-inspect/Cargo.toml`、`forma attach` |

---

## 2. 产品设计（Product Design）

### 2.1 目标用户、核心价值与竞品差异

| 维度 | Electron DevTools / MCP Inspector Web UI | Playwright Trace Viewer | **`Forma-Inspect`** |
| --- | --- | --- | --- |
| 内存与启动 | 150–400 MB RSS，启动 1–3 s | 浏览器内核常驻，重静态回放 | **`< 30 MB` RSS、`< 8 MiB` 单文件、`< 50 ms` 冷启动** |
| 语义检视 | HTML DOM，无 `@eN` 预算控制 | 选择器/截图回放，无实时治理 | **原生 `@eN`（`<=2,500 tokens`）+ 5 种人因/几何叠层** |
| 安全治理 | 无内核级 HITL 与防注入隔离 | 无 | **内置 `HitlApprovalCard` + SHA-256 `AuditJournal` 验链 + `EI-07` 防误批** |
| 自我验证 | 依赖外部 Selenium/Playwright | 外部驱动 | **内嵌 `LiveAxBridge`，天然支持被 Agent 实时审查与回归** |

### 2.2 四条核心端到端用户旅程

1. **J1 — 连接目标并定位节点**：开发者打开 `Forma-Inspect`（空态一键选“连接本地 `127.0.0.1` / Unix Socket / 审查自身”）→ 左侧 `TreeView` 即时加载 `@eN` 树 → 按 `Cmd/Ctrl+K` 搜节点或标签 → 右侧展示包围盒、`DirtyFlags` 与无障碍角色。
2. **J2 — 视觉叠层与人因缺陷排查**：切到 `Visual Overlay` 标签 → 勾选 `hit_rects`、`apca`、`focus_order` → 发现某按钮 `APCA Lc = 52`（低于 `75`）或热区过小 → 点击 `audit_ergonomics` 违规条目自动高亮对应节点 → 在环境抽屉切换 `HighContrast` / `HarmonyPc` / `1.5×` 验证修复效果。
3. **J3 — 拦截高危 Agent 操作并人工审批/回滚**：Agent 发起高风险 `invoke_agent_action` 被挂起 → 顶部红/琥珀提示徽章与 `HITL Drawer` 弹出 `HitlApprovalCard`（默认不聚焦“批准”，须人工核对参数摘要与风险等级后显式点击）→ 必要时点击 `TransactionLog` 检查点回滚 → 打开 `Audit` 视图一键校验 SHA-256 链完整性。
4. **J4 — 导出诊断包交给 Coding Agent**：在任意失败/异常帧点击“Export Bundle” → 自动裁剪生成 `< 2,000 token` 的结构化 Markdown/JSON 摘要 + 局部 PNG → 复制到剪贴板（`<= 4 MiB` 守卫）直接投喂给 Coding Agent 修复。

### 2.3 信息架构（IA）与响应式桌面布局

```text
+---------------------------------------------------------------------------------+
| ToolBar: [Target Selector v] [StatusDot Live/Reconn] [SSE 24Hz] [Cmd+K] [Self]  |
+-------------------+-----------------------------------------+-------------------+
| Left: TreePane    | Center: DockTabs                        | Right: Inspector  |
| SplitPane (260dp) | [Overlay] [Calls] [Logs] [A2UI] [Audit] | Drawer (320dp)    |
|                   |-----------------------------------------|                   |
| [Search @eN/Role] | (Overlay: frame + hit/voronoi/apca/     | - Node Props      |
| > @e1 Window      |           focus_order/ax_tags toggles)  | - EI-01..08 List  |
|   > @e2 ToolBar   | (Calls:   DataTable tool/risk/ms/ok)    | - Env Switcher    |
|   * @e9 Button !  | (Logs:    LogViewer incremental JSONL)  | ----------------- |
|                   | (A2UI:    sandbox preview + diagnostics)| HITL Queue (N)    |
| [Diff Only [x]]   | (Audit:   SHA-256 chain + Tx rollback)  | [HitlApprovalCard]|
+-------------------+-----------------------------------------+-------------------+
| StatusBar: Frame 2.1ms | RSS 22.4MB | Nodes 84/150 | Tokens 1420/2500 | Chain OK|
+---------------------------------------------------------------------------------+
```

- **控件映射**：`ToolBar`、`StatusDot`、`SplitPane`、`TreeView`、`DockTabs`、`DataTable`、`LogViewer`、`Badge`、`AlertBanner`、`ToastStack`、`HitlApprovalCard`、`CommandPalette`、`StatusBar`、`Select`、`ModalDialog`（全部为既有控件与 `recipes/`）。
- **响应式退化规则**：
  - **Expanded（`>= 1280 dp`）**：三栏并行（Tree + Center Dock + Right Inspector/HITL）。
  - **Medium（`960–1279 dp`）**：右侧 Inspector 收纳为按需 `Drawer`，保留 Tree + Center。
  - **Compact（`< 960 dp`）**：通过顶部 `SegmentedControl`/`DockTabs` 切单栏视图，避免窄屏挤断与文字重叠。

### 2.4 关键交互状态机与防呆规范

- **连接态**：`Disconnected`（`EmptyState` 引导按钮）→ `Connecting`（`Skeleton` 骨架）→ `Live`（绿色 `StatusDot` + 实时频率）→ `Degraded/Reconnecting`（`AlertBanner` 橙色提示“目标无响应，已保留上次快照”，指数退避 0.5 s → 1 s → 2 s → 5 s 上限）。
- **HITL 防误批（`EI-07`）**：`HitlApprovalCard` 打开时焦点默认落于“查看参数”或“拒绝”，**严禁 `Enter` 键直批高危操作**；批准后按钮进入已消费状态（单次凭据不可重放）。
- **审计链异常态**：若 `AuditJournal::verify_dir` 发现哈希断裂，顶部 `AlertBanner` 置顶为常驻严重红色警示并精确标注断裂行号，不可静默忽略。
- **版本分期**：**Alpha（`v0.3` / M1）** 交付连接、树、日志、叠层与自审查；**GA（`v0.5` / M2）** 交付 HITL/验链、诊断包、HarmonyOS PC `2in1` 适配与 `< 8 MiB`/`< 30 MB` 验收；**`v1.0`（M4）** 随 `ADR-025` 锁定诊断包与协议契约。

---

## 3. 技术设计（Technical Design）

### 3.1 模块拓扑与依赖边界

```text
apps/forma-inspect/
├── Cargo.toml                  # opt-level="z", lto="thin", strip=true; features: ["mcp", "wayland", "ohos"]
└── src/
    ├── main.rs                 # UnifiedHostLoop 启动、CLI 参数(--attach / --self-mcp / --export-bundle)
    ├── app.rs                  # 应用根状态装配与 ComputeBridge 调度接线
    ├── self_ax.rs              # 可选 #[cfg(feature = "mcp")] LiveAxBridge 自审查挂载
    ├── client/
    │   ├── mod.rs              # InspectClient trait + TargetEndpoint
    │   ├── transport.rs        # 封装 AttachTarget / Unix 0600 / Loopback HTTP / Stdio 传输
    │   └── sse.rs              # GET /events SSE 流式解析与 <=30 Hz 合流器
    ├── domain/                 # 纯 Rust 领域层（零 UI/平台依赖，可直接单测）
    │   ├── session.rs          # SessionPhase、重连退避策略、多目标配置
    │   ├── tree_diff.rs        # CompactSnapshot 解析与 diff_since 标记
    │   ├── log_ring.rs         # BoundedLogRing (<=10,000 条) + 过滤索引
    │   ├── hitl_queue.rs       # PendingHitlItem 状态机与防重放校验
    │   ├── audit_verify.rs     # AuditJournal 哈希链验真摘要与 TransactionLog 视图
    │   └── bundle.rs           # <2,000 token 诊断包组装器
    └── ui/
        ├── shell.rs            # ToolBar / SplitPane / DockTabs / StatusBar 响应式壳
        ├── tree_pane.rs        # TreeView + Diff 过滤 + 搜索
        ├── overlay_pane.rs     # 捕获帧显示 + 5 种叠层开关
        ├── log_pane.rs         # DataTable 调用流水 + LogViewer 增量高亮 + A2UI 沙箱
        ├── hitl_pane.rs        # Inspector 抽屉 + EI 清单 + HitlApprovalCard + 审计验链
        └── palette.rs          # CommandPalette (Cmd/Ctrl+K) 动作表
```

### 3.2 核心 Rust 数据模型（Flat Rust API，零返回 `<'a>` 生命周期）

```rust
/// 连接目标配置（禁止在日志或配置中明文落盘 Bearer 令牌）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetEndpoint {
    UnixSocket { path: String },
    LoopbackHttp { addr: String, token_env: Option<String> },
    StdioCommand { program: String, args: Vec<String> },
    SelfLoopback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionPhase { Disconnected, Connecting, Live, Reconnecting { attempt: u32, next_retry_ms: u64 } }

/// 有界协议日志环（上限 10,000 条，防止长跑 OOM）。
pub struct BoundedLogRing {
    capacity: usize, // 固定 10_000
    entries: std::collections::VecDeque<LogEntry>,
    dropped_total: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCallRow {
    pub seq: u64,
    pub tool_name: String,
    pub risk_tier: String,
    pub duration_us: u64,
    pub ok: bool,
    pub payload_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingHitlItem {
    pub request_id: String,
    pub action: String,
    pub risk_tier: String,
    pub summary: String,
    pub params_digest: String,
    pub consumed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OverlayToggleState {
    pub hit_rects: bool,
    pub voronoi: bool,
    pub apca: bool,
    pub focus_order: bool,
    pub ax_tags: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalVerifySummary {
    pub checked_records: u64,
    pub intact: bool,
    pub broken_at_line: Option<u64>,
    pub head_hash_hex: String,
}
```

- **线程与帧循环协作**：网络 I/O 与 SSE 读取运行在 `ComputePool` 工作线程；仅产出不可变增量批次经 `ComputeBridge::drain_budgeted` 在 `FrameEngine` **P0/P1** 阶段提交至 `Signal`，严禁在 **P3–P7** 写信号。`LogViewer` 复用按 `NodeId` 持久化的 `CODE_HIGHLIGHTER_KEY` 增量语法高亮器。

### 3.3 协议交互时序

```mermaid
sequenceDiagram
    participant U as "用户 / Agent"
    participant UI as "Forma-Inspect UI (P0-P7)"
    participant CL as "ComputePool Client"
    participant TG as "目标应用 (LiveAxBridge)"

    U->>UI: "选择 TargetEndpoint 发起连接"
    UI->>CL: "dispatch connect(endpoint)"
    CL->>TG: "GET /events (Host/Origin/Bearer) + inspect_tree"
    TG-->>CL: "CompactSnapshot (@eN <= 2500 tok)"
    CL-->>UI: "P0/P1 drain_budgeted -> 更新 Signal"
    loop "SSE <= 30 Hz"
        TG-->>CL: "SemanticsEvent (tree_diff / tool_call / hitl_pending)"
        CL-->>UI: "增量合并更新 TreeView + DataTable + LogRing"
    end
    U->>UI: "点击 HitlApprovalCard 批准 (非 default_submit)"
    UI->>CL: "redeem single-use HITL token"
    CL->>TG: "submit_approval + verify AuditJournal"
    TG-->>CL: "TxState + SHA-256 head_hash"
    CL-->>UI: "更新 StatusBar Chain OK"
```

### 3.4 `< 8 MiB` 二进制与 `< 30 MB` RSS 预算分解

| 资源分项 | 预算上限 | 工程措施 |
| --- | ---: | --- |
| 代码与静态只读段（stripped） | `<= 6.2 MiB` | `opt-level = "z"`、`lto = "thin"`、`codegen-units = 1`、`panic = "abort"`、`strip = true`；不链接 GTK4/WebKit/QuickJS |
| 内嵌字体与图标 | `<= 1.6 MiB` | 共享 `OnceLock` 字体注册表（Wave 12，省去每线程 `2.33 MiB`）+ `IconRegistry` 25 矢量图标 |
| **二进制合计** | **`< 8.0 MiB`** | CI/发布脚本校验产物字节数 `< 8,388,608` |
| Linux 宿主框架与 Wayland 缓冲 | `<= 10 MB` | 默认启用 `linux-wayland`（Wave 13），绕开 GTK4 `215.9 MB` 依赖树 |
| `BoundedLogRing`（`10,000` 条） | `<= 6 MB` | 单条文本截断上限 `512 B` + `VecDeque` 淘汰最旧行 |
| 捕获帧 PNG/RGBA + `GlyphRun` 图集 | `<= 8 MB` | 仅保留当前帧 + 1 张缩略缓存，`ImageBuffer` `Arc<[u8]>` 零拷贝 |
| 运行时树、高亮状态与堆栈 | `<= 4 MB` | `NodeTable<T>` 稠密槽位 + `MAX_COMPACT_NODES=150` |
| **稳态 `VmRSS` 合计** | **`< 30 MB`** | 实测留出 `>= 2 MB` 余量 |

### 3.5 跨平台适配与验证矩阵

| 平台 | 窗口 / 渲染 / 输入 / 无障碍路径 | 验收检查项 |
| --- | --- | --- |
| **macOS (`arm64`)** | `GpuSurfaceSource::AppleMetalLayer` + `CVDisplayLink` + `NSTextInputClient` + `NSPasteboard` + VoiceOver 反向动作 | 冷启动 `< 50 ms`、Cmd+K、Self-Attach |
| **Linux (`x86_64`/`arm64`)** | `linux-wayland` (`wl_surface`/`wgpu`/SHM) + `zwp_text_input_v3` + AT-SPI2 | `VmRSS < 30 MB`、零 GTK4 动态依赖 |
| **Windows 11** | `GpuSurfaceSource::Win32Hwnd` + DXGI + `WM_IME_COMPOSITION` + UIA | 剪贴板/文件导出、中文检索 |
| **HarmonyOS PC `2in1`** | `OH_ArkUI_SurfaceHolder` + `VK_OHOS_SURFACE` + 5 步沉浸标题栏 + `OH_InputMethod` + `OH_ArkUI_AccessibilityProvider` | 控制钮避让零重叠、UDMF 拖入 JSONL 预览 |

- **三层测试门禁**：① `domain/` 纯单测（日志环上限、断线退避、HITL 单次防重放、SHA-256 断链检测、`< 2,000 token` 截断）；② `HeadlessShell` + `VirtualClock` 端到端行为测试（含 `EI-07` 非默认聚焦断言）；③ `Self-Attach` 与体积/RSS 门禁（`forma attach` 读取自身 5 大核心面板 `@eN` 树 + 二进制 `< 8 MiB`）。
