//! 扩展契约:六大标准扩展点 + 风险分级 + HITL 审批(core-engine §5.2)。
//!
//! M1 只编译期锁定签名,M2 落注册表(`ExtensionRegistry` / 版本兼容检查)。
//! 与规范代码块的两处偏差均为 AGENTS 红线 4(Flat Rust:公共 API 禁返回借用):
//! `DesignLanguagePack::id` 返回 [`String`];`ServicePlugin::manifest` 返回
//! Clone 值。规范源文件在 M2 注册表落地时随 ADR 同步修正。
//!
//! 错误统一 [`FormaError`](crate::FormaError)(红线 3),规范中的
//! `RenderError` / `ExtensionError` / `AgentToolError` 均映射到统一类型。

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::FormaError;

// ---------------------------------------------------------------------------
// 基础几何占位(M2 接入 layout 子系统后由统一几何类型替换)
// ---------------------------------------------------------------------------

/// 矩形(规范 §5.2 各契约的 region 参数)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Rect {
    /// 左上角 x。
    pub x: f32,
    /// 左上角 y。
    pub y: f32,
    /// 宽。
    pub width: f32,
    /// 高。
    pub height: f32,
}

impl Rect {
    /// 求两矩形交集;不相交或参与矩形为空时返回 [`None`](Option::None)。
    ///
    /// 依据 ADR-007:场景项裁剪矩形以交集传播(设备像素,左上原点)。
    #[must_use]
    pub fn intersect(self, other: Rect) -> Option<Rect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.width).min(other.x + other.width);
        let y1 = (self.y + self.height).min(other.y + other.height);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some(Rect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }
}

/// 尺寸(泛型承载 `Option<f32>` 已知约束或确定值)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Size<T> {
    /// 宽。
    pub width: T,
    /// 高。
    pub height: T,
}

/// 布局可用空间(Taffy 同形语义)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum AvailableSpace {
    /// 定值约束。
    Definite(f32),
    /// 由内容最小尺寸决定。
    MinContent,
    /// 由内容最大尺寸决定。
    MaxContent,
}

// ---------------------------------------------------------------------------
// 1. RenderBackend
// ---------------------------------------------------------------------------

/// 渲染后端类别(规范 §5.2 注释:L293 `WgpuGpu | VelloCpuHeadless | Custom`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum BackendKind {
    /// wgpu GPU 后端。
    WgpuGpu,
    /// Vello CPU 无头后端(CI / 截图确定性)。
    VelloCpuHeadless,
    /// 自定义嵌入式光栅器。
    Custom,
}

/// 渲染后端能力集(M1 占位字段,M2 对齐规范完整清单)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct RenderCapabilities {
    /// 是否支持像素回读(截图 / 测试断言)。
    pub supports_readback: bool,
    /// 支持的最大合成层数。
    pub max_layers: u32,
}

/// 已录制场景帧(P5 录制、P6 提交消费;§4.1 相位契约)。
#[derive(Clone, Debug, PartialEq)]
pub struct RecordedSceneFrame {
    /// 帧序号(确定性回放用,见 [`crate::determinism`])。
    pub frame_index: u64,
    /// 按绘制序排列的场景项(坐标为设备像素,左上原点)。
    pub items: Vec<SceneItem>,
}

/// 单条场景绘制指令(§5.2 渲染契约的最小确定性面)。
#[derive(Clone, Debug, PartialEq)]
pub enum SceneItem {
    /// 实心矩形(背景/分隔线/占位块)。
    Rect {
        /// 目标矩形(设备像素)。
        rect: Rect,
        /// 非预乘 RGBA8。
        rgba: [u8; 4],
        /// 裁剪矩形(设备像素,ADR-007;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 具名矢量路径(文本字形轮廓/矢量图形;坐标为设备像素)。
    Path {
        /// 已定位路径(绝对坐标,左上原点)。
        path: crate::paint::Path,
        /// 非预乘 RGBA8。
        rgba: [u8; 4],
        /// 裁剪矩形(设备像素,ADR-007;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
}

/// 单帧提交统计。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FrameStats {
    /// GPU/CPU 栅格化耗时(纳秒,虚拟时钟口径)。
    pub raster_time_ns: u64,
    /// 绘制调用次数。
    pub draw_calls: u32,
}

/// 像素回读缓冲。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PixelBuffer {
    /// 宽(像素)。
    pub width: u32,
    /// 高(像素)。
    pub height: u32,
    /// RGBA8 行主序字节。
    pub rgba: Vec<u8>,
}

/// 亮度统计(EI-02 玻璃护栏采样)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LuminanceStats {
    /// 区域平均相对亮度。
    pub mean: f32,
    /// 区域对比度。
    pub contrast: f32,
}

/// 1. 渲染后端契约(规范 §5.2:支持替换 GPU / CPU Headless / 自定义嵌入式光栅器)。
pub trait RenderBackend: Send + Sync {
    /// 后端类别。
    fn backend_kind(&self) -> BackendKind;
    /// 能力集。
    fn capabilities(&self) -> RenderCapabilities;
    /// 提交一帧已录制场景。
    fn submit_frame(&mut self, frame: &RecordedSceneFrame)
    -> Result<FrameStats, crate::FormaError>;
    /// 提交一帧,并把「本帧变化的区域」(R-M4 脏矩形)一并交给后端。
    ///
    /// 默认实现直接整帧重绘;有状态后端(如 CPU 光栅)可覆盖以按脏区局部重绘,
    /// 但必须保证输出与整帧重绘逐字节一致(§4.5 增量重绘)。
    fn submit_frame_damaged(
        &mut self,
        frame: &RecordedSceneFrame,
        damage: &[Rect],
    ) -> Result<FrameStats, crate::FormaError> {
        let _ = damage;
        self.submit_frame(frame)
    }

    /// 回读像素(全帧或指定区域)。
    fn readback_rgba(&mut self, region: Option<Rect>) -> Result<PixelBuffer, crate::FormaError>;
    /// 亮度采样;不支持时返回 `None`(EI-02 护栏数据源)。
    fn sample_luminance_stats(&self, region: Rect) -> Option<LuminanceStats>;
    /// 视口尺寸变化通知(窗口 resize 时调用,单位 px;默认无操作)。
    ///
    /// 有状态后端(CPU 光栅画布)应在此重建像素缓冲,否则下一帧回读尺寸与
    /// 窗口不符(§5.2 呈现契约)。
    fn on_resize(&mut self, width: u16, height: u16) {
        let _ = (width, height);
    }
}

// ---------------------------------------------------------------------------
// 2. OsShellBridge
// ---------------------------------------------------------------------------

/// 窗口装饰规格(M1 占位)。
#[derive(Clone, Debug)]
pub struct WindowChromeSpec {
    /// 窗口标题。
    pub title: String,
}

/// 原生合成器背景材质(自适应规范 §6.1 同源词汇子集)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum NativeBackdrop {
    /// 无系统背景。
    None,
    /// Windows Acrylic。
    Acrylic,
    /// Windows Mica。
    Mica,
}

/// 菜单命令树(M1 占位:仅根标签,M2 落完整 CommandTree)。
#[derive(Clone, Debug)]
pub struct CommandTree {
    /// 根标签(macOS 全局菜单栏首项)。
    pub root_label: String,
}

/// 文件选择器请求。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct FilePickerRequest {
    /// 是否允许多选。
    pub allow_multiple: bool,
}

/// 文件选择器结果句柄(M1 占位:M2 落异步 Future 与焦点恢复)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerFuture {
    /// 占位 id。
    pub request_id: u64,
}

/// AccessKit 树增量更新(M1 占位字节载荷)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessKitTreeUpdate {
    /// 序列化增量。
    pub serialized: Vec<u8>,
}

/// 环境信号接收槽(主题/语言/对比度变化,M1 占位)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EnvSignalSink {
    /// 占位:M2 接 winit 事件循环。
    pub attached: bool,
}

/// 2. 平台壳层桥接契约(规范 §5.2,与自适应架构规范 §6.1 完全同源)。
pub trait OsShellBridge: Send + Sync {
    /// 同步窗口装饰。
    fn sync_window_chrome(&self, spec: &WindowChromeSpec);
    /// 挂接合成器背景;平台不支持时返回 `false`(自适应降级)。
    fn attach_compositor_backdrop(
        &self,
        region: Rect,
        radius: f32,
        material: NativeBackdrop,
    ) -> bool;
    /// 同步全局菜单栏。
    fn sync_global_menu_bar(&self, commands: &CommandTree);
    /// 打开原生文件选择器(内置焦点恢复)。
    fn open_native_file_picker(&self, req: FilePickerRequest) -> PickerFuture;
    /// 对齐系统输入法候选窗(core-engine L330:每帧焦点文本域 CaretRect)。
    fn update_ime_caret_rect(&self, rect: Rect);
    /// 推送 AccessKit 增量更新。
    fn push_accesskit_update(&self, update: &AccessKitTreeUpdate);
    /// 订阅环境信号。
    fn subscribe_environment_signals(&self, sink: EnvSignalSink);
}

// ---------------------------------------------------------------------------
// 3. CustomElement
// ---------------------------------------------------------------------------

/// 绘制上下文(M1 占位:M2 携带 Vello 录制器 / 共享 wgpu::TextureView)。
#[derive(Debug, Default)]
pub struct PaintContext {
    /// 占位:M2 落地。
    pub frame_index: u64,
}

/// 语义构建器(EI-08:杜绝黑盒画布造成读屏器与 Agent 失明)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SemanticsBuilder {
    /// 累积的语义标签(M1 占位:M2 落 Role + AccessibleName + ActionSpec)。
    pub labels: Vec<String>,
}

impl SemanticsBuilder {
    /// 追加一条语义标签。
    pub fn push_label(&mut self, label: &str) {
        self.labels.push(String::from(label));
    }
}

/// 3. 自定义视觉/画布扩展契约(规范 §5.2:零拷贝 wgpu 嵌入,强制无障碍同源)。
pub trait CustomElement: Send + Sync {
    /// 布局测量(Taffy 同形签名)。
    fn measure(&self, known: Size<Option<f32>>, available: Size<AvailableSpace>) -> Size<f32>;
    /// 绘制。
    fn paint(&self, ctx: &mut PaintContext);
    /// 强制实现:语义披露(守卫 EI-08)。
    fn semantics(&self, builder: &mut SemanticsBuilder);
}

// ---------------------------------------------------------------------------
// 4. DesignLanguagePack
// ---------------------------------------------------------------------------

/// 动态字体倍率合法区间下界(platform-dlp §4.1 轴 4:0.8× ~ 3.0×)。
pub const MIN_TEXT_SCALE: f32 = 0.8;
/// 动态字体倍率合法区间上界。
pub const MAX_TEXT_SCALE: f32 = 3.0;

/// 主指针精度(轴 2:决定命中热区下限,EI-01)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum PointerPrecision {
    /// 精密指针(鼠标 / 触控板)。
    #[default]
    Fine,
    /// 粗指针(手指)。
    Coarse,
    /// 无指针(纯键盘 / 辅助技术)。
    None,
}

/// 对比度模式(轴 4)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ContrastMode {
    /// 标准。
    #[default]
    Standard,
    /// 高对比。
    High,
    /// 强制颜色(系统接管配色)。
    ForcedColors,
}

/// 自适应环境快照(platform-dlp §4.1 四轴;AX-M17 起承载运行时可切的七项)。
///
/// 规范 §6.1 的完整字段集里只收「工具面能切、引擎或审计能消费」的子集;
/// 其余各轴等消费者出现再入内核,不预先占位。
#[derive(Clone, Debug, PartialEq)]
pub struct AdaptiveEnvironment {
    /// 轴 3:平台标识(macos / windows / harmonyos / …)。
    pub platform: String,
    /// 轴 3:激活的设计语言包 id;空串表示由平台自动选择。
    pub dlp: String,
    /// 轴 2:主指针精度。
    pub primary_pointer: PointerPrecision,
    /// 轴 4:动态字体倍率,合法区间 [`MIN_TEXT_SCALE`]..=[`MAX_TEXT_SCALE`]。
    pub text_scale: f32,
    /// 轴 4:对比度模式。
    pub contrast_mode: ContrastMode,
    /// 轴 4:是否减少动效(EI-05:减少动效下空间位移归零)。
    pub reduced_motion: bool,
    /// 轴 4:玻璃透明度 0.0..=1.0,越大越实。
    pub glass_opacity: f32,
}

impl Default for AdaptiveEnvironment {
    /// 默认环境:倍率 1.0、透明度 0.6(设计层既有默认)、精密指针、标准对比度。
    fn default() -> Self {
        Self {
            platform: String::new(),
            dlp: String::new(),
            primary_pointer: PointerPrecision::Fine,
            text_scale: 1.0,
            contrast_mode: ContrastMode::Standard,
            reduced_motion: false,
            glass_opacity: 0.6,
        }
    }
}

impl AdaptiveEnvironment {
    /// 校验各轴取值(AX-M17 详设 §2.1):越界**拒绝**而不夹取。
    ///
    /// 夹取是给宿主上报的 OS 原始值用的(设计层 `resolve`);工具入参越界
    /// 按「错误即 Prompt」回报合法区间。
    ///
    /// # Errors
    ///
    /// 倍率或透明度非有限、越界时返回 [`FormaError::InvalidOperation`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        if !self.text_scale.is_finite()
            || !(MIN_TEXT_SCALE..=MAX_TEXT_SCALE).contains(&self.text_scale)
        {
            return Err(FormaError::InvalidOperation {
                reason: String::from("text_scale must be finite and within 0.8..=3.0"),
            });
        }
        if !self.glass_opacity.is_finite() || !(0.0..=1.0).contains(&self.glass_opacity) {
            return Err(FormaError::InvalidOperation {
                reason: String::from("glass_opacity must be finite and within 0.0..=1.0"),
            });
        }
        Ok(())
    }
}

/// 表面角色(材质解析输入)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum SurfaceRole {
    /// 底层背景。
    Background,
    /// 常规表面。
    Surface,
    /// 浮层。
    Elevated,
}

/// 解析后的 Token 集(M1 占位:仅承载计数供测试,M2 落 DTCG 2025.10 类型)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedTokenSet {
    /// 解析出的 Token 数量。
    pub token_count: u32,
}

/// 解析后的材质。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedMaterial {
    /// 材质 Token 名。
    pub material_token: String,
}

/// 动效物理表(M1 占位)。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct MotionPhysicsTable {
    /// 标准过渡时长(毫秒)。
    pub standard_duration_ms: u32,
}

/// 平台习语集(M1 占位)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlatformIdioms {
    /// 习语包名。
    pub idiom_pack: String,
}

/// 4. 设计语言包契约(规范 §5.2:W3C DTCG 2025.10 + 五维热插拔)。
///
/// 偏差注记:`id` 返回 [`String`] 而非 `&str`(红线 4,见模块文档)。
pub trait DesignLanguagePack: Send + Sync {
    /// 包 id(如 `dlp-apple-liquid-glass`)。
    fn id(&self) -> String;
    /// 解析 Token 集。
    fn resolve_tokens(&self, env: &AdaptiveEnvironment) -> ResolvedTokenSet;
    /// 解析指定角色的材质。
    fn resolve_material(&self, role: SurfaceRole, env: &AdaptiveEnvironment) -> ResolvedMaterial;
    /// 动效物理表。
    fn motion_table(&self, env: &AdaptiveEnvironment) -> MotionPhysicsTable;
    /// 平台习语。
    fn idioms(&self) -> PlatformIdioms;
}

// ---------------------------------------------------------------------------
// 5. ServicePlugin
// ---------------------------------------------------------------------------

/// 跨值载荷(JSON 同构子集;M1 内核零依赖,不引 serde)。
#[derive(Clone, Debug, PartialEq)]
pub enum PayloadValue {
    /// 空。
    Null,
    /// 布尔。
    Bool(bool),
    /// 数值。
    Num(f64),
    /// 字符串。
    Str(String),
    /// 列表。
    List(Vec<PayloadValue>),
    /// 映射(键序确定,保证重放一致)。
    Map(BTreeMap<String, PayloadValue>),
}

/// 扩展清单(最小权限 ACL 载体)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionManifest {
    /// 扩展名。
    pub name: String,
    /// 语义版本。
    pub version: String,
    /// 申请的能力列表(如 `render.readback` / `shell.menu`)。
    pub capabilities: Vec<String>,
}

/// 插件注册上下文(M1 占位:M2 落注册表句柄与 ACL 校验)。
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginRegisterContext {
    /// 当前注册表规模(诊断用)。
    pub registry_size: u32,
}

/// 5. 受控能力服务插件契约(规范 §5.2:最小权限 ACL 校验)。
///
/// 偏差注记:`manifest` 返回 Clone 值而非借用(红线 4,见模块文档)。
pub trait ServicePlugin: Send + Sync {
    /// 返回扩展清单的副本。
    fn manifest(&self) -> ExtensionManifest;
    /// 注册回调:校验清单并挂入注册表。
    fn on_register(&mut self, ctx: &PluginRegisterContext) -> Result<(), crate::FormaError>;
    /// 受控调用:`cap` 必须覆盖 `op` 所需能力。
    fn invoke(
        &self,
        cap: &CapabilityToken,
        op: &str,
        payload: PayloadValue,
    ) -> Result<PayloadValue, crate::FormaError>;
}

// ---------------------------------------------------------------------------
// 6. AgentToolProvider + 风险分级 + HITL
// ---------------------------------------------------------------------------

/// 工具风险分级(规范 §5.2 / §6.3)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum RiskTier {
    /// 纯观测,允许 Agent 自主高频调用(受速率与 Token 预算约束)。
    ReadOnly,
    /// 可撤销变更:写入 TransactionLog 并支持 Checkpoint 回滚(M2 落地)。
    ReversibleMutation,
    /// 不可逆/外部副作用:强制内核级 HITL 人工审批盾。
    Destructive,
}

impl RiskTier {
    /// 该分级是否强制 HITL 审批(规范 §6.3:仅 Destructive 强制挂起)。
    #[must_use]
    pub const fn requires_hitl(&self) -> bool {
        matches!(self, Self::Destructive)
    }
}

/// 工具规格(含风险分级;input_schema 为 JSON Schema 文本)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentToolSpec {
    /// 工具名。
    pub name: String,
    /// 描述(受 §6.3 约束:界面文本禁止覆盖此 Schema 描述)。
    pub description: String,
    /// 输入 JSON Schema。
    pub input_schema: String,
    /// 风险分级。
    pub risk_tier: RiskTier,
}

/// 一次工具调用。
#[derive(Clone, Debug, PartialEq)]
pub struct AgentToolCall {
    /// 目标工具名。
    pub tool: String,
    /// 入参载荷。
    pub payload: PayloadValue,
}

/// 工具执行结果。
#[derive(Clone, Debug, PartialEq)]
pub struct AgentToolResult {
    /// 出参载荷。
    pub output: PayloadValue,
}

/// HITL 一次性审批证明(规范 §6.3:仅人类真实键鼠/触控确认后签发)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HitlApprovalProof {
    /// 证明序号(签发方保证一次性消费,M2 落核销台账)。
    pub serial: u64,
    /// 被批准的工具名(串绑工具,不可转用)。
    pub tool: String,
}

/// 能力令牌(规范 §5.1:注册表校验的最小权限凭证)。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CapabilityToken {
    /// 授权批次 id。
    pub grant_id: u64,
    /// 签发时刻(虚拟时钟刻度,见 [`crate::determinism`]。
    pub issued_tick_ns: u64,
}

/// 6. AI 工具与安全生成式 UI 契约(规范 §5.2:WebMCP UI-as-API + A2UI/AG-UI 沙箱)。
pub trait AgentToolProvider: Send + Sync {
    /// 列出工具(含 name / description / input_schema / risk_tier)。
    fn list_tools(&self) -> Vec<AgentToolSpec>;
    /// 执行工具;`RiskTier::Destructive` 缺失有效证明必返回
    /// [`FormaError::HitlApprovalRequired`](crate::FormaError)。
    fn execute_tool(
        &self,
        call: &AgentToolCall,
        approval: Option<HitlApprovalProof>,
    ) -> Result<AgentToolResult, crate::FormaError>;
}

/// HITL 强制闸:按规范 §6.3 语义校验审批证明。
///
/// `ReadOnly` / `ReversibleMutation` 直接放行;`Destructive` 要求证明存在
/// 且串绑同一工具。所有 `AgentToolProvider` 实现应在入口调用本函数。
pub fn require_hitl_approval(
    risk: RiskTier,
    tool: &str,
    approval: Option<&HitlApprovalProof>,
) -> Result<(), crate::FormaError> {
    if !risk.requires_hitl() {
        return Ok(());
    }
    match approval {
        Some(proof) if proof.tool == tool => Ok(()),
        _ => Err(crate::FormaError::HitlApprovalRequired {
            tool: String::from(tool),
        }),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn only_destructive_tier_requires_hitl() {
        assert!(!RiskTier::ReadOnly.requires_hitl());
        assert!(!RiskTier::ReversibleMutation.requires_hitl());
        assert!(RiskTier::Destructive.requires_hitl());
    }

    #[test]
    fn destructive_without_proof_is_rejected() {
        let err = require_hitl_approval(RiskTier::Destructive, "delete_project", None)
            .expect_err("缺失证明必须被拒绝");
        assert_eq!(
            err,
            crate::FormaError::HitlApprovalRequired {
                tool: String::from("delete_project")
            }
        );
    }

    #[test]
    fn destructive_with_matching_proof_passes() {
        let proof = HitlApprovalProof {
            serial: 7,
            tool: String::from("delete_project"),
        };
        require_hitl_approval(RiskTier::Destructive, "delete_project", Some(&proof)).unwrap();
    }

    #[test]
    fn proof_bound_to_another_tool_is_rejected() {
        let proof = HitlApprovalProof {
            serial: 7,
            tool: String::from("delete_project"),
        };
        assert!(require_hitl_approval(RiskTier::Destructive, "purge_cache", Some(&proof)).is_err());
    }

    #[test]
    fn read_only_tier_needs_no_proof() {
        require_hitl_approval(RiskTier::ReadOnly, "read_scene", None).unwrap();
    }

    // AX-M17 详设 §3:默认值与越界拒绝。

    #[test]
    fn adaptive_environment_defaults_match_spec_matrix() {
        let env = AdaptiveEnvironment::default();
        assert!((env.text_scale - 1.0).abs() < f32::EPSILON);
        assert!((env.glass_opacity - 0.6).abs() < f32::EPSILON);
        assert_eq!(env.primary_pointer, PointerPrecision::Fine);
        assert_eq!(env.contrast_mode, ContrastMode::Standard);
        assert!(!env.reduced_motion);
        assert!(env.platform.is_empty() && env.dlp.is_empty());
        env.validate().unwrap();
    }

    #[test]
    fn adaptive_environment_rejects_out_of_range_axes() {
        for scale in [0.5, 3.5, f32::NAN, f32::INFINITY] {
            let env = AdaptiveEnvironment {
                text_scale: scale,
                ..AdaptiveEnvironment::default()
            };
            assert!(env.validate().is_err(), "text_scale {scale} 必须被拒");
        }
        for opacity in [-0.1, 1.1, f32::NEG_INFINITY] {
            let env = AdaptiveEnvironment {
                glass_opacity: opacity,
                ..AdaptiveEnvironment::default()
            };
            assert!(env.validate().is_err(), "glass_opacity {opacity} 必须被拒");
        }
        for scale in [MIN_TEXT_SCALE, 2.0, MAX_TEXT_SCALE] {
            let env = AdaptiveEnvironment {
                text_scale: scale,
                ..AdaptiveEnvironment::default()
            };
            env.validate().unwrap();
        }
    }
}
