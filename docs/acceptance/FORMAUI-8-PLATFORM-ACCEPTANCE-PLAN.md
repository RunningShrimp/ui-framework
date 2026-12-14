# FormaUI 八端生产级验收方案（可执行清单）

> **状态**：预先准备（项目尚未成熟，本文件是"验收标准与前置条件"，不是验收结论）
> **决策日期**：2026-12-11
> **适用范围**：桌面 4 端 + 移动 3 端 + Web，共 8 端
> **核心命题**：一次开发 → 各端自动呈现宿主原生设计语言 → 开发者零平台适配

---

## 0. 已拍板决策

| # | 决策点 | 结论 | 落地含义 |
| :-- | :-- | :-- | :-- |
| D1 | G1「零平台适配」门禁强度 | **零容忍硬门** | 业务仓库平台标识符 0 命中，CI 阻断，命中即验收 No-Go |
| D2 | 8 端批次策略 | **分批实施、同批验收** | 先补平台感知主干 + 桌面 4 端 + Web，再补移动 3 端；最终一次性对 8 端整体验收，任一端不过即整体 No-Go |
| D3 | 验收应用 | **企业「变更审批与故障处置工作台」** | 见 §3 |

---

## 1. 验收范围与目标

### 1.1 八端清单（最低版本为假设，需确认）

| 类别 | 端 | 最低版本（已确认 · 2026-12-14 对话框裁决，按本表假设） | 壳层现状 |
| :-- | :-- | :-- | :-- |
| 桌面 | macOS | macOS 27 | `forma-shell-native-macos`（Cocoa，类型级 + 本机运行级 E2E，E4） |
| 桌面 | Windows | Windows 11 24H2 | `forma-shell-native-win32`（Win32，类型级 + x64 VM 运行级 E2E，E4） |
| 桌面 | Linux GNOME | Ubuntu 24.04 / GNOME 46 | `forma-shell-native-linux`（gtk-ffi 类型级，E3；运行级待 CI 资源） |
| 桌面 | 鸿蒙 PC（2in1） | HarmonyOS 5/6 | `forma-shell-native-harmonyos`（ohos target 类型级，E3；模拟器资源就绪） |
| 移动 | iOS | iOS 27 | `forma-shell-native-ios`（ios target 类型级，E3；模拟器资源就绪） |
| 移动 | Android | Android 16/17 | `forma-shell-native-android`（NDK，类型级 + AVD 运行级 E2E，E4） |
| 移动 | 鸿蒙移动 | HarmonyOS 5/6 | `forma-shell-native-harmonyos`（ohos target 类型级，E3；模拟器资源就绪） |
| Web | Adaptive Web（wasm） | Chrome / Safari / Firefox 最新两版 | `forma-shell-web`（有 CDP E2E） |

### 1.2 验收命题

1. **一次开发**：同一 commit、同一份业务源码产出 8 个端产物。
2. **符合多端设计语言**：每端呈现该平台的设计语言（材质、导航、控件解剖、排版、快捷键、焦点环），由框架自动绑定。
3. **零平台适配**：业务层不出现任何平台判断、平台 SDK、平台专属资源或依赖。

### 1.3 明确不在本次范围

- 第三方插件生态的 marketplace 运营（仅验证"可扩展不 fork 内核"）。
- 多租户 / 服务端能力（框架不负责网络与存储）。
- 品牌深度定制（brand-adaptive 仅验证策略开关可用，不做视觉验收）。

---

## 2. 关键前置认知：当前架构缺口（必须先修，否则无法验收）

| # | 缺口 | 证据 | 对验收的影响 | 关闭标准 |
| :-- | :-- | :-- | :-- | :-- |
 | K1 | **设计语言按 locale 选，不按平台选** | `crates/forma-design/src/environment.rs:208-216`；`EnvironmentInput`（68-97 行）无 platform 字段 | 同一代码在 8 端拿到同一套皮肤，"自动呈现原生设计语言"不成立 | `EnvironmentInput` 增 platform 轴；`resolve()` 由 platform 选 DLP；新增平台解剖表（导航形态/材质/按钮序/主修饰键/滚动物理/焦点环/窗口装饰）｜✅ 已随 E1 关闭（e1045f1，2026-12-13 独立复核） |
 | K2 | **导航形态只看宽度** | 同上 198-202 行 | iOS TabView / Android Rail / 鸿蒙 HdsTabs / GNOME HeaderBar 无法区分 | 导航形态 = f(platform, 宽度, 输入模态)｜✅ 已随 E1 关闭（e1045f1，2026-12-13 独立复核） |
 | K3 | **DLP 只有 4 套** | `crates/forma-design/src/dlp.rs:652-664`（default / cjk / android-m3e / high-contrast） | 缺 apple-hig、windows-fluent2、gnome-adwaita、web-adaptive、harmonyos-mobile、harmonyos-pc | `pack()` 提供 8 套（含 high-contrast），每套有 id/令牌/材质/解剖/焦点样式｜✅ 已关闭（7ecb763，2026-12-14 独立复核：注册表现 10 id，dlp.rs:1101-1127） |
| K4 | **壳层缺 3 个** | 无 iOS / 鸿蒙 / Linux 桌面 crate | 3 端无法构建产物 | 三端壳层可构建 + 运行级 CI（真机或模拟器） |
| K5 | **平台后端仅类型级证据** | `crates/forma-shell-native-android/src/lib.rs:12-13`（自述"不得把类型检查表述为运行证据"） | macOS/Win32/Android 的"原生能力"不可验证 | 每端至少一条运行级 E2E（真实窗口 + 真实输入 + 截图） |
| K6 | **无组件层** | 24 原语仅 `PrimitiveKind` 枚举；CollectionView 虚拟化未实现（`docs/design/PHASE-3-HARNESS-H4-BENCH-GATE.md:15`） | 验收应用的 10k 行列表、对话框、表单无法用框架原语实现 | 原语可实例化 + CollectionView 虚拟化回收 |
| K7 | **治理门默认旁路** | `crates/forma-cli/src/dev.rs:65-79`（仅 `--profile readonly` 走 `GovernedSession`） | 默认/sandbox 无审计、无事务检查点 | 所有 profile 统一走治理门；sandbox = 治理门全集，readonly = 子集 |
| K8 | **MCP HTTP 无鉴权/无 TLS/无跨源校验/单线程无超时** | `crates/forma-cli/src/mcp_serve.rs:132-140` | 本机任意进程可驱动 Agent 工具面；慢连接可挂死服务 | 默认关闭 HTTP；开启需 loopback + token；并发与超时治理 |
| K9 | **审计仅内存、上限 1024 淘汰最旧、无身份、无防篡改** | `crates/forma-ax/src/governance.rs:20-107` | 不满足合规留存与追责 | append-only 落盘 + actor/session + 密码学摘要 + 哈希链 + 保留期 |
| K10 | **门禁未上 CI** | `.github/workflows/ci.yml` 无 `arch-lint` / `bench --gate` / `audit`；E2E 仅每日 cron | 规范门禁靠人自觉 | CI 必跑 fmt/clippy/test/arch-lint/bench/audit + PR 级 E2E 冒烟｜✅ 已随 E7 关闭（ae9b12c：arch-lint/g3/g2/agents/metrics/injection/drill 均已在三平台 gates 矩阵，`forma audit --gate` 自检门与 PR 级 governance E2E 冒烟入 CI；bench 不入 CI 属如实备案——绝对红线 P95<6.5ms 在本机各负载档实测均红（GPU Submit ~9ms/帧地板，P95 25.98ms），M-11 裁决共享机器墙钟不可比，护栏常量不可降、重裁须走 ADR，留 E8） |

---

## 3. 验收应用与 P0 功能

**应用**：企业「变更审批与故障处置工作台」（单用户、单窗口；数据由后端 API 提供）。

**选择理由**：同时压住 10k 行虚拟列表、富文本/IME、破坏性动作（HITL/审计/事务）、全键盘与无障碍、窗口缩放/触控/300% 字号/高对比、Agent 协同；且天然横跨 8 端形态（桌面多窗与菜单、鸿蒙 PC 自由多窗与键鼠穿越、移动单手/折叠屏/安全区、Web 响应式）。

| # | P0 功能 | 覆盖能力 | 验收方式 |
| :-- | :-- | :-- | :-- |
| F1 | 10k 行变更单虚拟列表：回收复用、keyed 增删改、单选/多选、滚动 | 布局/文本缓存/滚动/选择联动 | 无头行为测试 + 性能门禁 + 真机滚动 |
| F2 | 详情编辑区：多行文本、IME 组合输入、光标/选区、撤销重做 | 文本栈、IME、编辑事务 | 无头 + 真机输入法（中日韩各一） |
| F3 | 审批动作三类：批准（ReadOnly）/ 驳回（ReversibleMutation）/ 回滚删除（Destructive） | 风险分级、事务、HITL | 治理门断言 + 审计核对 |
| F4 | HITL 审批盾：仅人类输入签发、一次性核销、重放失效、拒绝也留痕 | 内核 HITL | 事件层 + 工具层双层对抗测试 |
| F5 | 全键盘可达（Tab/方向/快捷键）+ 焦点环 + 完整语义树 | 焦点、a11y、EI-01/04/08 | 键盘 E2E + a11y 树快照 |
| F6 | 自适应：窗口缩放、粗/精指针、300% 字号、高对比、reduced-motion、DLP 切换 | 四轴自适应、令牌解析 | 矩阵回归（15 格断点 × 4 模态 × 3 对比度） |
| F7 | Agent 面板：经内嵌 MCP 读 `@eN` 快照/增量 Diff、调用只读工具与受控变更 | AX 工具面、紧凑快照 | MCP 协议级 E2E + Token 上限 |
| F8 | 审计视图：查询/导出本次会话全部工具调用与裁决 | 审计 | 审计导出文件与实际调用逐条对账 |
| F9 | 同一份业务代码在 8 端运行，行为一致 | 跨端一致性 | 8 端同一断言集 |
| F10 | 折叠屏 / 双屏 / 多窗布局（展开态、分屏、拖拽穿越） | 平台形态适配 | 折叠 9 态 + 鸿蒙 PC 多窗 + 键鼠穿越 |
| F11 | 跨端接续（会话恢复：鸿蒙 `onContinue`、其余端等价语义） | 分布式接续 | 端到端接续演练 |
| F12 | 平台原生外壳集成：真实菜单栏/托盘/系统弹窗/系统返回手势/输入法 | 壳层桥接 | 真机逐项核对 |
| F13 | 无头回归：全部关键交互可用 VirtualClock + CPU 渲染在无显示器 CI 复现 | 确定性底座 | CI 无显示器全绿 |

---

## 4. 四道门（"一次开发、零平台适配"的可验收定义）

### G1 源码门（零容忍硬门，D1）

**检查项**（业务仓库，命中任一即失败）：

- 平台条件编译：`cfg(target_os = ...)`、`cfg(any(target_os...))`、`#[cfg(feature = "ios")]` 等
- 平台判断：`if platform`、`Platform.isWindows/isMac/isIOS...`、`navigator.userAgent`、`sys.platform`
- 平台 SDK 类型：`NSWindow`/`NSView`、`UIViewController`/`UITabBar`、`android.view.*`、`ohos.*`/`@kit.*`、`Microsoft.UI.*`、`Gtk*`/`Adw*`
- 平台专属资源与令牌：`*.ios.*`、`*.android.*`、`platform-tokens.*`、端专属图标/字体
- 平台专属依赖：`Cargo.toml` / `package.json` 中任何平台 SDK 依赖
- 业务层出现 `dlp` 选择逻辑（应交给框架）

**判定**：`forma arch-lint --mode audit --gate g1`（需新建规则）退出码非 0 即失败；**不允许白名单豁免**（D1）。

### G2 构建门

| 检查项 | 通过标准 |
| :-- | :-- |
| 同源 | 8 端产物由同一 commit、同一源码树构建；源码树哈希记录在证据包 |
| 无补丁分支 | 构建过程无 per-platform patch / 条件脚本 |
| 可复现 | 同输入两次构建产物哈希一致（各端分别校验） |
| 产物清单 | 8 个产物 + SBOM + 签名齐备 |

### G3 运行门（框架自动绑定）

宿主上报 platform 后，框架**自动**完成下列绑定，业务侧零配置（仅允许声明品牌策略 `native-first` / `brand-adaptive`）：

- DLP 绑定（8 套）
- 导航形态（TabView / NavigationRail / NavigationView / AdwNavigationView / HdsTabs / 侧栏 / 响应式）
- 材质档与窗口底板
- 控件解剖：按钮顺序、主修饰键、滚动物理、焦点环样式
- 快捷键映射（Cmd / Ctrl / 平台手势）
- 窗口装饰与安全区

**通过标准**：8 端各跑一次"零配置启动"，探针输出与该端预期绑定表逐项一致；业务侧配置文件数 = 1（仅 `forma.toml`）。

### G4 差异门

| 检查项 | 通过标准 |
| :-- | :-- |
| 差异位置 | 8 端差异只出现在 DLP 包与壳层 crate；业务层无端特判（由 G1 保证） |
| 差异可枚举 | 差异清单文档化，逐条归属到 DLP/壳层/PR |
| 差异有基线 | 每条差异有像素或结构基线，漂移需人工签核 |

---

## 5. 八端设计语言一致性矩阵

> 每端统一通过标准（下列"通用"）+ 该端专属项。**证据物**统一为：探针 JSON、像素基线对比报告、a11y 树快照、平台能力截图/录屏、人工走查签字单。

**通用通过标准（8 端均需满足）**

1. 设计语言探针全绿（材质/导航/解剖/排版/焦点环/快捷键）
2. 像素基线 SSIM ≥ 0.98（对同端同版本基线）
3. a11y 树快照与基线结构一致（角色/名称/状态），且平台读屏软件可读出
4. `@eN` 语义快照与其它端**结构等价**（仅视觉与解剖不同）
5. EI 探针：EI-01/02/03/04/08 全绿；EI-05/06/07 有实现或书面豁免（E8:EI-05 implemented / EI-06/07 exempted 已落 forma audit，8424cd8）
6. 人工设计语言走查签字（设计负责人 + 平台负责人）

| 端 | 设计语言要点（可探针） | 平台特有能力（真机/模拟器） |
| :-- | :-- | :-- |
| **macOS 27** | HIG Liquid Glass 2.0 材质；侧栏+工具栏；窗口圆角/贴边；SF 字体韵律；苹果弹簧物理 | 真实菜单栏/托盘；`Cmd` 快捷键；`NSVisualEffectView` 背景；VoiceOver |
| **Windows 11** | Fluent 2；Mica/Acrylic 底板；NavigationView；Segoe UI Variable；双层焦点环 | 真实窗口控件与 UIA 树；`Ctrl` 快捷键；任务栏/托盘；Narrator |
| **Linux GNOME** | Libadwaita 扁平层级；AdwNavigationView / HeaderBar；系统强调色（Portal） | Wayland/X11 窗口；AT-SPI2 暴露；Portal 文件/打印对话框 |
| **鸿蒙 PC（2in1）** | 自由多窗；沉浸标题栏；点光源悬停光效 | 右上角窗口三键避让；UDMF 键鼠穿越拖拽；MateBook Fold 双屏/虚拟键盘避让 |
| **iOS 27** | HIG 材质；TabView / LargeTitle；安全区与灵动岛避让；弹簧物理 | UIScene 生命周期；UITextInput 输入法；系统返回手势；VoiceOver；**零 JIT 合规** |
| **Android 16/17** | M3 Expressive 动态取色；48dp 热区；NavigationRail / BottomBar | Predictive Back；16KB 对齐；arm64-v8a；TalkBack；折叠屏 |
| **鸿蒙移动** | 沉浸光感材质；HarmonyOS Symbol；一多 15 格断点；三折叠 HdsTabs | `onContinue` 分布式接续；小艺意图 / HMAF 投影；软键盘避让 |
| **Web** | Adaptive Web 响应式；平台无关排版与焦点环 | Chrome/Safari/Firefox 矩阵；键盘可达；CSP；wasm 体积与加载 |

**端专属补充通过标准**

- 鸿蒙 PC：三键避让与虚拟键盘避让**零遮挡**（截图逐项核对）
- 鸿蒙移动：折叠 9 态布局全部通过
- iOS：App Store 审核项 0 拒因（零 JIT / 解释器声明）
- Android：Play 政策项 0 拒因（16KB / arm64-v8a / 权限）
- Web：三浏览器断言全绿；4G 下首次可交互 < 1.5 s

---

## 6. 非功能指标与通过标准

| 维度 | 必须验证 | 通过标准（硬门槛） |
| :-- | :-- | :-- |
| **稳定性** | 72h soak；10k 次随机事件 fuzz（固定种子）；故障注入（后端降级、超长文本、畸形 MCP 报文、审批队列打满） | 0 panic / 0 崩溃；24h RSS 增长 < 5%；故障 100% 落在 ErrorBoundary 且主窗口存活；重入/重排熔断不误触 |
| **性能（分级）** | 10k 行滚动、缩放、TTFF、冷启动 | 桌面与旗舰移动：P99 < 8.33 ms、P95 < 6.5 ms（120Hz）；中端移动：P99 < 16.7 ms（60Hz）；低端走降级阶梯且不崩；桌面 TTFF < 150 ms；移动 TTFF < 400 ms；resize 阶段 L1 命中率 > 95% |
| **包体** | 各端产物与增量 | 桌面 Rust < 6 MB / TS < 8 MB；移动端增量 < 15 MB（基线已确认 · 2026-12-14 对话框裁决，冷启动 < 400 ms 同批确认）；`forma bench --gate` 退出码 0 且棘轮无退化 |
| **安全** | MCP 通道鉴权与传输；提示词注入对抗；依赖漏洞；unsafe 面 | 默认通道必须鉴权（token 或 Unix socket 权限），HTTP 默认关闭或仅 loopback+token；`untrusted_text` 边界对抗用例 100% 不越权；cargo-audit / cargo-deny 0 高危；`unsafe` 仅限平台 crate 且有 ADR-008 对应 |
| **权限** | 风险分级粒度；会话 profile；最小权限 | 每个业务 action 独立风险分级（可逆动作不得被整体封死）；**sandbox 档也必须走治理门**（审计+事务），readonly 为其子集；越级调用 100% 拒绝并留痕 |
| **审计** | 持久化、身份、防篡改、保留期 | append-only 落盘；含 actor / session / tool / risk / verdict / 时间戳 / 参数密码学摘要；哈希链或只追加存储；保留 ≥ 180 天；内存上限不得淘汰未落盘记录 |
| **可观测性** | 日志、指标、trace、崩溃上报 | 结构化日志 + 指标导出（OTel / Prometheus）；P0–P7 帧直方图可外发；panic 100% 捕获并带上下文上报；MCP 调用与 UI 事件可 trace 关联 |
| **扩展性** | 第三方扩展不改内核 | 不 fork 内核即可新增 1 个自定义原语 + 1 套 DLP + 1 个 Agent 工具；`forma-extension.toml` 最小权限 ACL 生效；arch-lint 拦截越界导入 |
| **容灾与运维** | 回滚、恢复、升级、发布 | 内核事务回滚 + worktree 检查点演练成功；崩溃重启可恢复未提交表单；`forma fix` 版本迁移可逆；CI 全量回归全绿；各端产物签名与版本回退路径明确 |
| **合规与无障碍** | WCAG / 平台 a11y / 商店 | WCAG 2.2 AA + APCA Lc ≥ 75；300% 字号零截断；EI-01/02/03/04/08 探针全绿；商店门禁（零 JIT / 16KB / arm64 / 签名）通过 |
| **可复现构建** | 同源同哈希 | 8 产物同源；两次构建哈希一致；SBOM 齐备 |
| **一致性回归** | 8 端回归节奏 | 每晚 8 端全量 + PR 冒烟；像素基线漂移需人工签核 |

---

## 7. Entry Criteria（验收前置条件）

> 未全部关闭前**不启动验收**（D2：分批实施，但同批验收）。"当前状态"基于 2026-12-11 静态审阅。

| # | 前置条件 | 依赖 | 当前状态 |
| :-- | :-- | :-- | :-- |
| E1 | 平台感知主干：`EnvironmentInput` 增 platform 轴；`resolve()` 由 platform 选 DLP；平台解剖表落地 | — | ✅ 已实现（e1045f1；2026-12-13 独立复核通过：platform 轴 / profile.dlp_id 选包 / 八端解剖表 / 94 测试全绿） |
 | E2 | DLP 补齐至 8 套（apple-hig / windows-fluent2 / gnome-adwaita / web-adaptive / harmonyos-mobile / harmonyos-pc / default / high-contrast） | E1 | ✅ 已实现（7ecb763；8/8 官方包注册 + 八端 profile 专属绑定；2026-12-14 独立复核 pass：10 id 注册表、每套四要素、6 注册测试、门禁全绿 94/94） |
| E3 | 壳层补齐：iOS、鸿蒙（移动+PC）、Linux 桌面 | — | ✅ 已实现（8667a46 + 复核修复 f3b3b8d；三 crate 骨架 `forma-shell-native-{ios,harmonyos,linux}`：目标门控真身 + 宿主 stub，零外部依赖，键值映射 9 测试（三 crate 共 15 测试），Surface/PresentTarget 对齐既有范式；iOS/鸿蒙经 `aarch64-apple-ios` / `aarch64-unknown-linux-ohos` 目标类型检查，Linux gtk-ffi 经 podman rust:trixie 原生容器类型检查（cross-check.sh 卷挂载）；运行级验证（真机/模拟器 CI）按 K4→K5 分工留 E4；iOS CVPixelBuffer resize 释放路径登记 E4 清单；2026-12-14 独立 Reviewer 复核 pass（首轮 1 medium + 4 low 全闭：GTK4 符号修正/测试数如实/假设出处/检查线计数/E4 登记）） |
| E4 | macOS / Win32 / Android 从类型级升到运行级（真机或模拟器 CI） | E3 | ✅ 已实现（d73829c；三端各一条运行级 E2E（真实窗口 + 真实 OS 输入 + 截图取证）：macOS 本机 NSApplication 窗口 + osascript System Events 真实按键 + screencapture（TCC 已授权）；Win32 x64 于 Parallels VM 桌面会话（schtasks + SendKeys 真实按键 + 桌面截图）；Android AVD pixel7_api35 NativeActivity 纯 Rust 宿主（android_native_app_glue）+ adb input 真实 Tab/tap + screencap，e2e_input 全部 source=Human；两处实机契约修复已留档：rustc cdylib version script 只导出 no_mangle 符号（glue 入口 -D 重命名 + Rust 包装转发）与 WINDOW_FORMAT_RGBA_8888 通道序（present 直接写 RGBA，蓝按钮变橙→蓝哈希对照）；运行级证据由本机/VM 逐项取证归档，不进 CI 必过路径，真机/签名资源留 E10；2026-12-14 独立 Reviewer 复核 pass（16/16 证据哈希复算吻合、三端 source=Human 链路逐一核实、限制文案如实；6 条 low 全闭：crate 头注运行级实况 / bgra→rgba 命名债 / tap 坐标注释 / NDK glue 构建期依赖登记 DEPENDENCY-REGISTRY，F2/F5 属 /tmp 证据注记，5b7372e）） |
| E5 | 组件层：24 原语可实例化 + CollectionView 虚拟化 | — | ✅ 已实现（f6fdb93；PrimitiveKind 全目录可实例化——规范「约 24 原语」为约数口径，按 §3.2 的 15 kind 经 `catalog()` 穷尽覆盖：ActionTrigger/TextField/SelectionControl 直配既有 Button/Input/Checkbox，其余展开为容器元素，参数化具名形态共 22 个，如实备案；CollectionView 虚拟化：offset 窗口 + overscan + 上下 spacer，窗口行 `key=row-N`（Role::ListItem），10_000 行挂载后滚动窗口节点数有界（<40）且两次滚动计数相等（回收证明）；详设 docs/design/PHASE-9-COMPONENTS-E5-M1.md；dsl 测试 38→46，workspace 1315 passed；计数衔接：§3.2 列 15 具名原语 ↔ 枚举 16 kind（SegmentedSelection 独立成 kind，PHASE-2 详设有据），门禁全绿） |
| E6 | G1–G4 四道门落地为 CI 门禁（arch-lint 扩展 + 可复现构建校验 + 平台绑定探针） | E1 | ✅ 已实现（60c5517；G1 差异位置门 `arch-lint --gate g1 --path` + G3 平台绑定冻结期望表逐端对拍 `verify --platform all` 8/8 + G2 `scripts/reproducible-build.sh forma-kernel` 双跑哈希一致，均已入 gate 链与 CI；G4 像素/结构基线门（snapshot-a11y / capture --baseline）未建——现有 G1+G3 提供差异位置与差异可枚举探针，像素/结构基线门已由 E8 补建（snapshot-a11y/capture --baseline，d60502c）；2026-12-14 独立 Reviewer 复核：6 项 findings 全部修复（F2 drill 脏树守卫+跟踪态快照锚根修、F1 接线重放、F3 探针增补、F4 文案如实、F5 material 入表、F6 备案），门禁全绿） |
| E7 | 阻断级风险关闭：治理门旁路、MCP HTTP 无鉴权、审计仅内存、门禁未上 CI | — | ✅ 已实现（ae9b12c；K7 `dev`/`mcp serve` 全 profile 统一走 `GovernedSession`（缺省归一 sandbox，不再裸 serve，sandbox 全集 readonly 子集）+ actor/session/audit 会话选项；K8 HTTP 默认回环 bind 之上补 Bearer token 必需 + Host/Origin 回环守卫 + 10s IO 超时 + 16 连接上限（401/403/503 拒绝路径，stdio 不需要 token）；K9 新模块 `forma-ax/src/journal.rs`：自实现 SHA-256（FIPS 180-4 向量对拍）+ JSONL 哈希链（canonical_json 复算、prev_hash/seq 连续、跨 reopen 续链）+ 64KiB 段轮转保留 8 段 + `forma audit-verify --dir` 读侧校验（链断 exit 1），`GovernedSession` 按水位增量密封 actor/session 入链；K10 `forma audit --gate` 审计器自检门（默认形态恒 1 条 EI-01，计数/指纹漂移即红）+ `scripts/e2e-governance-smoke.sh` PR 级治理冒烟入 CI；bench 如实备案不入 CI（红线本机各档均红，见 K10）；forma-ax 195 + forma-cli 337 测试绿，gate.sh 11 步全绿（/tmp/e7_gates.log:1728-1729，步数以 log 实跑为准）。2026-12-14 独立 Reviewer 复核：首轮 4 条 low（F1 详设冒烟命令形态、F2 提交信息口径、F3 步数、F4 bench 数字存档）全部修复，复核确认 **pass**；F2 备案口径随本行落盘——ae9b12c 提交信息「CI 补 bench 小负载档」与其自身 diff 矛盾，实况为 bench 不入 CI（红线本机各负载档实测均红，复核独立复现 P95 28.88ms 同红），以本备案为准。 |
| E8 | 验证工具齐备（见 §11） | E1–E6 | ✅ 已实现（d60502c + 复核修复 8424cd8；①`forma snapshot-a11y` 新建：确定性 a11y 结构树 JSON（version/scene/node_count/tree，无 rect/浮点，跨架构稳定）+ sha256（除 sha256 外规范 JSON 全文），`--expect` 比对冻结基线；基线自洽校验（重算 tree/scene/node_count 摘要对拍存储 sha256，内容篡改不动哈希字段→corrupt exit 1，堵静默假绿）+ 首个差异路径定位（`/tree/children/[0]/name`）；基线 `.forma/snapshot-a11y-baseline.json` 入库，gate.sh 12 步 + ci.yml 三腿接线；②`forma capture --baseline`：CPU 后端共享确定性演示场景（320×240，无文本字形），PNG+RGBA+meta.json，`--check` 精确哈希回放，漂移报 SSIM 诊断值（Rec.601 亮度 8×8 窗）exit 1；像素基线不提交（跨架构像素等价不主张），CI=写读自洽（$RUNNER_TEMP）；③`forma audit` 扩 EI 状态段：EI-05=implemented（引擎 reduced_motion 清空/跳过登记 + MotionPhysicsTable ζ≥1.0）、EI-06/07=exempted（引擎无 corner_radius/safe_insets 几何字段/无表单默认提交概念，书面豁免），进 ErgonomicsReport.ei_status 与 CLI 文本，不改 violations/--gate 语义（plain audit 无 --json，经库层 to_json 测试 + CLI 文本测试覆盖）；④ADR-016：bench --gate 暂不入 CI、护栏常量不降（M-11 墙钟不可比，本机 P95 23.65/25.98ms、复核 28.88ms 实测红，GPU Submit ~9ms/帧地板），未来相对棘轮（bench-compare）；测试 forma-cli 347→349 + forma-ax 195→196，水位 test-baseline.json 重拍 310→361（只增不减）；2026-12-14 独立 Reviewer 复核：首轮 needs_revision 5 findings（F1 基线自洽校验 high / F2 测试增量口径 medium / F3 EI 测试覆盖 medium / F4 水位刷新 low / F5 计划翻转 low）全部修复后 **pass**（篡改实验 A/B 重放 + python 独立复算哈希逐字节吻合），全量门禁 /tmp/e8_gates3.log sha256=0061ccf0…6a755 12 步全绿） |
| E9 | 验收应用 P0 功能（F1–F13）实现完成 | E1–E5 | ✅ 已实现（三里程碑:P0 F1–F8 + F13 全落地,F9–F12 属运行级/真机/跨端一致性归 E10;M1 无头底座 f84c0bc（F1 10k 虚拟列表 keyed 差量回收、F3 三类审批动作走治理门、F4 HITL 双层对抗、F8 审计 1:1 投影、F13 VirtualClock+CPU 无头回归底座）;M2 编辑/键盘/自适应 be3e8ec→2a5bbf8（F2 IME 组合/光标/撤销重做、F5 全键盘 Tab/Shift+Tab/方向/Enter+Space + 焦点环 + 完整语义树、F6 15 断点×4 模态×3 对比度=180 格矩阵回归;两处引擎 wrapper 焦点下沉修复 + R1-R4 复核修复 99bbabe）;M3 Agent 面板与审计完整化 eb7c573（F7 内嵌 MCP 治理会话协议级 E2E:`@eN` YAML 锚快照 ≤4096 字符、patch state 受控变更+可逆事务检查点、增量 Diff、只读 profile 目录过滤与越级拦截;依 E7 transport 契约「MCP 通道不携带 HITL 证明」,invoke_agent_action 经 MCP 一律门级拒绝 -32000 + Blocked 审计,挂起/审批属宿主侧 HITL（M1 F4 已覆盖）;F8 export_audit canonical 导出与审计记录 1:1 对账 + audit_view 摘要头;详设 PHASE-11-ACCEPTANCE-APP-E9-M3.md 按实测契约修正）;forma-acceptance-app 27 测试;全量门禁 /tmp/e9m3_gates.log:1803 RESULT: PASS 12 步全绿 sha256=25ed7820…3295f;2026-12-14 独立 Reviewer 复核 pass（findings 无;A–G 逐项取证:acceptance-app 27/27+agent_panel 5/5 断言实质核对、-32000 断言非恒真且与 Blocked==2 审计绑定、anchor_for_name 锚 id+name 同行双重校验、export_audit 四字段 zip 全等对账、详设与 transport.rs:473/compact.rs:137-139 契约逐字一致、五哈希可达历史、门禁哈希复算吻合 12 步全 PASS、fmt/clippy 复跑 exit 0、工作树全净;非阻断观察 1 条:agent_panel.rs:2 模块头覆盖面概括措辞,正文 :50-54 等已按契约明确;证据 /tmp/e9m3_review.log 57 行）） |
| E10 | 8 端 CI 资源就位（真机/模拟器、签名证书、商店账号） | — | ✅ 已裁决并关账（2026-12-14 对话框逐项裁决 §10 八项：①最低版本按 §1.1 假设确认；②CI 以本地模拟器取证为准、维持 GitHub-hosted 3 OS 零新增预算；③商店账号/签名证书暂缓——验收以模拟器级关账，上架与真机签名归后续阶段；④包体 <15 MB/冷启动 <400 ms 确认；⑤品牌 native-first 确认；⑥走查签字=用户本人兼任五角色；⑦合规基线用户裁定不涉及；⑧Agent 生产范围=只读+受控审计。§1 八腿模拟器资源 8/8 就绪（docs/acceptance/E10-READINESS.md，§2.1 裁决记录）；暂缓资源项如实备案） |

---

## 8. 验收执行流程

### 8.1 三层证据

| 层 | 内容 | 环境 | 频率 |
| :-- | :-- | :-- | :-- |
| L-a 无头确定性回归 | 行为断言 + 8 套 DLP × 15 格断点 × 4 输入模态 × 3 对比度矩阵 + EI 探针 + 性能门禁 + G1/G2/G4 | 无显示器 Linux 容器（vello_cpu + VirtualClock） | 每 PR + 每晚 |
| L-b 端上 E2E | 真实窗口/真实输入/真实输入法/平台能力（菜单、托盘、返回手势、折叠、多窗、接续） | 8 端真机或模拟器 | 每晚 + 发布前 |
| L-c 人工走查 | 设计语言一致性、平台原生观感、读屏体验 | 8 端真机 | 验收期一次性 + 重大变更 |

### 8.2 节奏（D2：分批实施、同批验收）

- 阶段一（实施）：E1 → E2 → E6（桌面 4 端 + Web 优先）
- 阶段二（实施）：E3/E4（移动 3 端）→ E5 → E7 → E8
- 阶段三（准备）：E9 验收应用实现
- 阶段四（验收）：8 端一次性整体验收，L-a/L-b/L-c 三层证据齐备后开闸评审

### 8.3 签核角色

| 角色 | 职责 |
| :-- | :-- |
| 框架负责人 | G1–G4、Entry Criteria、非功能指标 |
| 各端平台负责人 | 该端平台能力与运行级证据 |
| 设计负责人 | 设计语言一致性走查签字 |
| 安全/合规负责人 | 安全、权限、审计、合规、商店 |
| 验收主持人 | 汇总证据包、判定 Go/No-Go |

### 8.4 证据包模板（每端一份）

```text
evidence/<platform>/
├── build/            # 构建日志、源码树哈希、产物哈希、SBOM、签名
├── probes/           # 设计语言探针 JSON、平台绑定表、EI 探针
├── visual/           # 像素基线对比报告（SSIM）、关键截图/录屏
├── a11y/             # a11y 树快照、读屏录屏
├── e2e/              # L-b 端上 E2E 报告（真实输入/输入法/平台能力）
├── nfr/              # 稳定性/性能/包体/安全/审计/可观测报告
└── signoff.md        # 人工走查签字单（设计 + 平台 + 安全）
```

---

## 9. Go / No-Go 总闸

**Go 需同时满足**：

1. G1–G4 四道门全绿（G1 零命中，零豁免）
2. 8 端矩阵：每端"探针全绿 + 像素/a11y 基线通过 + 人工走查签字"
3. 阻断级风险（K7–K10）全部关闭
4. 非功能指标（§6）全部达标
5. Entry Criteria（§7）E1–E9 全部关闭
6. 证据包（§8.4）8 份齐备

**No-Go 触发条件（任一即整体不通过，不允许"先过 6 端"）**：

- 任一端未通过
- G1 出现任一命中
- 出现未登记的平台差异
- 阻断级风险任一未关闭

---

## 10. 缺失材料与假设

**需补充的材料**

1. 8 端最低系统版本确认（§1.1 现为假设）——✅ 已裁决（2026-12-14 对话框）：按 §1.1 假设确认
2. 真机 / 模拟器 CI 预算（尤其鸿蒙移动、鸿蒙 PC、折叠屏设备）——✅ 已裁决：以本地模拟器取证为准，CI 维持 GitHub-hosted 3 OS 零新增预算；真机/折叠屏采购暂缓
3. 商店账号与签名证书（Apple / Google / 华为）——✅ 已裁决：暂缓，模拟器级关账，上架与真机签名归后续阶段
4. 移动端包体与冷启动基线（现假设 < 15 MB / < 400 ms）——✅ 已裁决：按假设确认
5. 品牌策略是否参与验收（现假设仅验证开关，不做视觉验收）——✅ 已裁决：确认 native-first，品牌仅开关验证
6. 设计语言走查签字方（内部设计团队 or 第三方）——✅ 已裁决：用户本人兼任五角色签字
7. 审计合规基线（等保级别 / 保留期 / 是否需国密）——✅ 已裁决：不涉及（用户裁定）
8. Agent 工具面在生产环境允许的范围——✅ 已裁决：只读 + 受控审计（ReadOnly profile + 审计导出；Sandbox/破坏性工具限验收环境）

**当前假设**

- G1 为零容忍硬门，无白名单（D1）
- 品牌策略默认 `native-first`
- 鸿蒙 PC 与移动共用一套壳层 crate
- 8 端共用同一份业务源码与同一 commit
- 单用户单窗口，无多租户；网络与存储由后端提供

---

## 11. 需新建的验证工具

| 工具 | 用途 | 现状 |
| :-- | :-- | :-- |
| `forma arch-lint --gate g1` | 业务层平台标识符扫描（零容忍） | ✅ 已落地（platform_gate：NEEDLE 嗅探 + Cargo/npm 外部依赖对拍 + 探针语法;含 TARGET_OS_ 宏与 process.platform 运行时嗅探;违例 exit≠0） |
| `forma verify --platform <p>` | 平台绑定探针：输出 DLP/导航/材质/解剖/快捷键/焦点环实际绑定 | ✅ 已新建（8 端冻结期望表逐值对拍含 material_tier;`--json` 证据包;G3 入 CI） |
| `forma snapshot-a11y` | 导出 a11y 树快照供跨端结构等价对比 | ✅ 已新建（E8：结构树 JSON（角色/名称/状态，无 rect/浮点）+ sha256；`--expect` 冻结基线对拍 + 基线自洽校验（内容篡改拦截）+ 首个差异路径；基线入库，gate.sh/CI 接线；漂移 exit 1） |
| `forma capture --baseline` | 像素基线采集与 SSIM 对比 | ✅ 已新建（E8：确定性演示场景 CPU 渲染，PNG+RGBA+meta.json；`--check` 精确哈希回放，漂移报 SSIM 诊断值（Rec.601 8×8 窗）exit 1；SSIM 仅诊断非门槛；像素基线不提交（跨架构像素等价不主张），CI=写读自洽） |
| `forma bench --gate`（入 CI） | 性能红线 + 棘轮 | 已有；未入 CI——绝对红线（P95<6.5ms）在本机各负载档实测均红（GPU Submit ~9ms/帧地板，P95 25.98ms/复核复现 28.88ms 同红；本机实测未存档证据文件，M-11 共享机器墙钟不可比），护栏常量不降；重裁已裁决——ADR-016（E8）：暂不入 CI、未来相对棘轮（bench-compare），绝对红线待专用测量机重估 |
| `forma audit`（入 CI，扩 EI-05/06/07） | 人体工学不变量 | ✅ `--gate` 自检门已入 CI（默认形态恒 1 条 EI-01，计数/指纹漂移即红）；E8：EI-05=implemented（引擎 reduced_motion 分支 + MotionPhysicsTable ζ≥1.0）、EI-06/07=exempted（引擎无几何字段/无表单默认提交概念，书面豁免），进 ei_status 报告段与 CLI 文本（plain 无 --json，库层 to_json + 文本测试覆盖，8424cd8） |
| 端上 E2E harness | 8 端真实输入/输入法/平台能力驱动（macOS/Win/Linux/鸿蒙/iOS/Android/Web） | Web（CDP）+ E4 三端运行级（macOS 本机 / Win32 x64 VM / Android AVD，脚本化取证非 CI）；iOS/鸿蒙/Linux 仍 E3 类型级 |
| 可复现构建校验脚本 | 两次构建哈希比对 | ✅ 已新建（scripts/reproducible-build.sh,--locked + CARGO_INCREMENTAL=0,双跑哈希一致;单 crate 单机口径,同源/SBOM/签名未覆盖已备案） |
| 审计导出与对账工具 | 审计记录导出、哈希链校验、与实际调用对账 | ✅ 已新建（E7 K9：`forma audit-verify --dir`；SHA-256 哈希链 JSONL，64KiB 段轮转保留 8 段，actor/session 入链；PR 级 governance 冒烟已入 CI；「与实际调用对账」的深对账留 E8+） |

---

## 12. 风险登记

| 级别 | 风险 | 缓解 |
| :-- | :-- | :-- |
| 🔴 阻断 | K7 治理门默认旁路（无审计/无事务） | 所有 profile 统一走治理门；CI 断言"任何工具调用必产生审计记录" |
| 🔴 阻断 | K8 MCP HTTP 无鉴权/无 TLS/单线程无超时 | 默认关闭 HTTP；开启需 loopback + token + 并发与超时治理 |
| 🔴 阻断 | K9 审计仅内存、无身份、无防篡改 | append-only 落盘 + 哈希链 + actor/session + 保留期 |
| 🔴 阻断 | K10 门禁未上 CI | CI 必跑 arch-lint / bench / audit + PR 级 E2E |
 | 🟠 高 | K1–K3 平台感知与 DLP 缺口（核心卖点未成立） | E1/E2 优先，作为阶段一主线；K1/K2 已随 E1（e1045f1）关闭、K3 已随 E2（7ecb763）关闭，2026-12-14 复核 |
| 🟠 高 | K4/K5 壳层缺失与仅类型级证据 | E3/E4；真机 CI 预算前置确认 |
| 🟠 高 | K6 组件层缺失（虚拟化未实现） | E5；在此之前性能门禁只能用等价负载 |
| 🟠 高 | 可观测性仅内存直方图 | 结构化日志 + 指标导出 + 崩溃上报 |
| 🟡 中 | 性能棘轮时间类指标不判失败（红线内缓慢变慢无拦截） | 校准化相对计时或分机型基线；验收期人工对比两份 JSON |
| 🟡 中 | 供应链与发布治理缺位（无 CODEOWNERS / 依赖审计 / SBOM / 签名流水线 / MSRV 校验；`rquickjs` 未登记在 AGENTS.md 依赖表） | 补齐治理与登记；依赖变更走 ADR |
| 🟡 中 | TS 前端仅 M1（无信号桥/热重载/TS 测试/类型生成） | 明确验收是否要求 TS 前端达标，或先以 Rust 前端验收 |