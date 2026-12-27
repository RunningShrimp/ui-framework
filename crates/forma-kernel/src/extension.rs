//! 扩展契约:保留的标准端口 Trait + 风险分级 + HITL 审批(core-engine §5.2)。
//!
//! 本模块保留活跃端口(`RenderBackend` / `OsShellBridge` / `DesignLanguagePack`
//! / `AgentToolProvider`)与相关值对象。`DesignLanguagePack::id` 返回
//! [`String`],遵循 Flat Rust 约定(公共 API 禁返回借用)。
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

/// 填充画刷(SPEC-03-R1:纯色/线性渐变/径向渐变,`no_std` 纯值对象)。
#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    /// 非预乘 RGBA8 实色。
    Solid([u8; 4]),
    /// 线性渐变(起点、终点及 `[0.0, 1.0]` 色标列表)。
    LinearGradient {
        /// 渐变起点(设备像素)。
        start: (f32, f32),
        /// 渐变终点(设备像素)。
        end: (f32, f32),
        /// `(offset, rgba)` 色标列表。
        stops: Vec<(f32, [u8; 4])>,
    },
    /// 径向渐变(圆心、半径及 `[0.0, 1.0]` 色标列表)。
    RadialGradient {
        /// 渐变圆心(设备像素)。
        center: (f32, f32),
        /// 渐变半径(设备像素)。
        radius: f32,
        /// `(offset, rgba)` 色标列表。
        stops: Vec<(f32, [u8; 4])>,
    },
}

/// 描边样式(SPEC-03-R1)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Stroke {
    /// 线宽(设备像素)。
    pub width: f32,
    /// 非预乘 RGBA8 描边色。
    pub color: [u8; 4],
}

/// 圆角裁剪区域(SPEC-03-R1)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RoundedClip {
    /// 裁剪矩形(设备像素)。
    pub rect: Rect,
    /// 四角半径(顺时针:左上、右上、右下、左下)。
    pub radii: [f32; 4],
}

/// 二维仿射变换矩阵 `[a, b, c, d, e, f]`(与 `kurbo::Affine::as_coeffs` 同序)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Affine2D(pub [f64; 6]);

impl Affine2D {
    /// 单位矩阵。
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
}

impl Default for Affine2D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// 图片缩放适配模式(SPEC-03-R1)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ImageFit {
    /// 拉伸填满目标矩形。
    Fill,
    /// 等比完整容纳在目标矩形内(留白)。
    Contain,
    /// 等比覆盖整个目标矩形(溢出裁剪)。
    Cover,
}

/// 内联 RGBA8 图片缓冲(SPEC-03-R1,`no_std` 无外部图像句柄依赖;零拷贝共享字节 + 单调内容 ID)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageBuffer {
    /// 图片宽(像素)。
    pub width: u32,
    /// 图片高(像素)。
    pub height: u32,
    /// 非预乘 RGBA8 行主序像素字节(长度须为 `width * height * 4`,零拷贝共享)。
    pub rgba: alloc::sync::Arc<[u8]>,
    /// 单调非零内容 ID(`0` 表示未分配,渲染器退回全字节哈希)。
    pub content_id: u64,
}

impl ImageBuffer {
    /// 构造带单调非零 `content_id` 的零拷贝 [`ImageBuffer`]。
    #[must_use]
    pub fn new(width: u32, height: u32, rgba: impl Into<alloc::sync::Arc<[u8]>>) -> Self {
        Self {
            width,
            height,
            rgba: rgba.into(),
            content_id: next_image_content_id(),
        }
    }

    /// 构造显式 `content_id` 的零拷贝 [`ImageBuffer`](传 `0` 强制渲染器按全字节哈希校验)。
    #[must_use]
    pub fn with_id(
        width: u32,
        height: u32,
        rgba: impl Into<alloc::sync::Arc<[u8]>>,
        content_id: u64,
    ) -> Self {
        Self {
            width,
            height,
            rgba: rgba.into(),
            content_id,
        }
    }
}

fn next_image_content_id() -> u64 {
    #[cfg(target_has_atomic = "64")]
    {
        use core::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        if id == 0 {
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        } else {
            id
        }
    }
    #[cfg(not(target_has_atomic = "64"))]
    {
        use core::sync::atomic::{AtomicU32, Ordering};
        static NEXT_ID: AtomicU32 = AtomicU32::new(1);
        let id = u64::from(NEXT_ID.fetch_add(1, Ordering::Relaxed));
        if id == 0 {
            u64::from(NEXT_ID.fetch_add(1, Ordering::Relaxed))
        } else {
            id
        }
    }
}

/// 单条场景绘制指令(§5.2 渲染契约与 SPEC-03-R1 Paint IR)。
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
    /// 圆角矩形(支持纯色/渐变填充与可选描边)。
    RoundedRect {
        /// 目标矩形(设备像素)。
        rect: Rect,
        /// 四角半径(顺时针:左上、右上、右下、左下)。
        radii: [f32; 4],
        /// 填充画刷。
        fill: Paint,
        /// 可选描边。
        border: Option<Stroke>,
        /// 裁剪矩形(设备像素;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 圆角盒阴影(解析高斯模糊阴影近似)。
    BoxShadow {
        /// 投影源矩形(设备像素)。
        rect: Rect,
        /// 四角半径(顺时针:左上、右上、右下、左下)。
        radii: [f32; 4],
        /// 阴影颜色(非预乘 RGBA8)。
        color: [u8; 4],
        /// 模糊直径(设备像素)。
        blur: f32,
        /// 扩散半径(设备像素,可为负)。
        spread: f32,
        /// 阴影偏移 `(dx, dy)`(设备像素)。
        offset: (f32, f32),
        /// 裁剪矩形(设备像素;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 背景模糊玻璃材质(CPU 后端执行可分离盒式模糊 + 着色;GPU 编码近似着色彩层)。
    BackdropBlur {
        /// 目标矩形(设备像素)。
        rect: Rect,
        /// 四角半径(顺时针:左上、右上、右下、左下)。
        radii: [f32; 4],
        /// 模糊标准差(设备像素)。
        sigma: f32,
        /// 叠加着色(非预乘 RGBA8)。
        tint: [u8; 4],
        /// 裁剪矩形(设备像素;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 光栅图片(支持适配模式与圆角裁剪)。
    Image {
        /// 目标矩形(设备像素)。
        rect: Rect,
        /// RGBA8 像素缓冲。
        image: ImageBuffer,
        /// 适配模式。
        fit: ImageFit,
        /// 四角半径(顺时针:左上、右上、右下、左下)。
        radii: [f32; 4],
        /// 裁剪矩形(设备像素;`None` 表示无裁剪)。
        clip: Option<Rect>,
    },
    /// 压入合成层(可选圆角裁剪、透明度与仿射变换)。
    PushLayer {
        /// 可选圆角裁剪。
        clip: Option<RoundedClip>,
        /// 层不透明度 `[0.0, 1.0]`。
        opacity: f32,
        /// 层仿射变换。
        transform: Affine2D,
    },
    /// 弹出合成层(与 [`Self::PushLayer`] 成对使用)。
    PopLayer,
}

/// 单帧提交统计。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FrameStats {
    /// GPU/CPU 栅格化耗时(纳秒,虚拟时钟口径)。
    pub raster_time_ns: u64,
    /// 绘制调用次数。
    pub draw_calls: u32,
    /// GPU 侧栅格化耗时(纳秒;0 = 不可用:CPU 阶梯/特性未启/查询失败,
    /// 非 0 为 timestamp query 换算的真实耗时,ADR-011 M8)。
    pub gpu_time_ns: u64,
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
    /// 显存水位(GPU 后端:持久纹理 + 交换链估算;§6.2 诊断面)。
    ///
    /// CPU 后端无 GPU 分配,默认 `None`;数值为估算口径时由实现方在
    /// 文档标注(诊断信封按 `estimate` 语义透出,不承诺精确分配)。
    fn gpu_memory_bytes(&self) -> Option<u64> {
        None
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

/// 菜单命令树(M2,E-M12m):规范 platform-design-languages §3.4「全局菜单栏委托 OS 壳层」
/// 的数据面;macOS 映射 NSMenu,Windows/Linux 映射对应菜单模型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandTree {
    /// 根标签(macOS 全局菜单栏首项)。
    pub root_label: String,
    /// 顶层菜单项(按声明顺序)。
    pub items: Vec<CommandItem>,
}

/// 单条菜单命令(E-M12m §2.1):纯数据、无借用生命周期(红线 4)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandItem {
    /// 稳定动作 id(回调分发用,平台侧透传)。
    pub id: String,
    /// 显示标签。
    pub label: String,
    /// 灰置与否。
    pub enabled: bool,
    /// 快捷键声明("Cmd+Q" 形式,平台侧解析);None = 无。
    pub shortcut: Option<String>,
    /// 子菜单(空 = 叶子命令)。
    pub children: Vec<CommandItem>,
}

/// 菜单嵌套深度护栏(E-M12m §2.1):超过由平台侧截断,不 panic。
pub const MAX_MENU_DEPTH: u32 = 8;

/// 桥接 AccessKit 挂起更新容量(E-M12n,规范 §5.2 桥接背压段):队满丢最旧并计遥测,
/// 帧线程永不因无障碍背压停摆。
pub const MAX_PENDING_ACCESSKIT_UPDATES: usize = 4;

impl CommandItem {
    /// 叶子命令便捷构造(id/label/enabled,无快捷键无子菜单)。
    pub fn leaf(id: impl Into<String>, label: impl Into<String>, enabled: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            enabled,
            shortcut: None,
            children: Vec::new(),
        }
    }

    /// 子菜单便捷构造(label + 子项,id 复用 label)。
    pub fn submenu(label: impl Into<String>, children: Vec<CommandItem>) -> Self {
        let label = label.into();
        Self {
            id: label.clone(),
            label,
            enabled: true,
            shortcut: None,
            children,
        }
    }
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

/// 环境信号载荷(E-M12i,规范 platform-design-languages §6.1):只覆盖轴 4
/// 用户偏好轴;轴 1/2/3 属宿主装配期决策,不来自运行中 OS 信号。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum EnvironmentSignal {
    /// 系统字号缩放变化,值为原始倍率(合法区间见 [`MIN_TEXT_SCALE`]..=[`MAX_TEXT_SCALE`])。
    TextScaleChanged(f32),
    /// 系统对比度/高对比度模式变化。
    ContrastModeChanged(ContrastMode),
    /// 系统减少动效开关变化(EI-05:减少动效下空间位移归零)。
    ReducedMotionChanged(bool),
    /// 合成器材质透明度策略变化(0.0..=1.0,越大越实)。
    GlassOpacityChanged(f32),
}

impl EnvironmentSignal {
    /// 单轴写入后整体校验:越界**拒绝且不产生半写入**(与 [`AdaptiveEnvironment::validate`]
    /// 的"拒绝不夹取"口径一致;先校验待写值,再写轴)。
    ///
    /// # Errors
    ///
    /// [`Self::TextScaleChanged`] / [`Self::GlassOpacityChanged`] 携带越界值时返回
    /// [`FormaError::InvalidOperation`],其余轴不改动。
    pub fn apply_to(self, env: &mut AdaptiveEnvironment) -> Result<(), FormaError> {
        match self {
            Self::TextScaleChanged(scale) => {
                if !scale.is_finite() || !(MIN_TEXT_SCALE..=MAX_TEXT_SCALE).contains(&scale) {
                    return Err(FormaError::InvalidOperation {
                        reason: String::from("text_scale must be finite and within 0.8..=3.0"),
                    });
                }
                env.text_scale = scale;
            }
            Self::ContrastModeChanged(mode) => env.contrast_mode = mode,
            Self::ReducedMotionChanged(reduced) => env.reduced_motion = reduced,
            Self::GlassOpacityChanged(opacity) => {
                if !opacity.is_finite() || !(0.0..=1.0).contains(&opacity) {
                    return Err(FormaError::InvalidOperation {
                        reason: String::from("glass_opacity must be finite and within 0.0..=1.0"),
                    });
                }
                env.glass_opacity = opacity;
            }
        }
        env.validate()
    }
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
    /// 取走平台侧累积的环境信号(E-M12l,platform §5.2 上行通道);无平台源的
    /// 实现返回空表。带默认实现以免既有实现破坏。
    fn take_environment_signals(&self) -> Vec<EnvironmentSignal> {
        Vec::new()
    }
    /// 读取系统剪贴板纯文本(ADR-021);不支持的平台默认返回 `None`。
    fn read_clipboard(&self) -> Option<String> {
        None
    }
    /// 写入系统剪贴板纯文本(ADR-021);不支持的平台默认返回 [`FormaError::CapabilityDenied`]。
    fn write_clipboard(&mut self, _text: &str) -> Result<(), FormaError> {
        Err(FormaError::CapabilityDenied {
            extension: String::from("clipboard"),
            reason: String::from("clipboard not supported on this platform"),
        })
    }
}

// ---------------------------------------------------------------------------
// 3. DesignLanguagePack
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

impl PointerPrecision {
    /// 命中热区物理下限(px;platform-dlp §5 EI-01:触控 48dp / 指针 24px)。
    ///
    /// 护栏非配置:改值须先改规范。无指针模态返回指针下限(热区仍按可指
    /// 点目标守护,便于辅助技术模拟点击)。
    #[must_use]
    pub fn min_hit_px(self) -> f32 {
        match self {
            Self::Coarse => COARSE_MIN_HIT_DP,
            Self::Fine | Self::None => FINE_MIN_HIT_DP,
        }
    }
}

/// 粗指针(触控)命中热区下限(px;EI-01)。
pub const COARSE_MIN_HIT_DP: f32 = 48.0;
/// 精密指针命中热区下限(px;EI-01)。
pub const FINE_MIN_HIT_DP: f32 = 24.0;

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

/// 系统配色方案(Light / Dark;SPEC-03-R3.2)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ColorScheme {
    /// 浅色方案。
    #[default]
    Light,
    /// 深色方案。
    Dark,
}

/// 焦点指示器的绘制方式(§3.3 第 5 维 / SPEC-03-R3.2)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum FocusKind {
    /// 单描边环。
    #[default]
    Ring,
    /// 双描边环(Fluent 风格:内描边 + 外描边)。
    DoubleRing,
    /// 强调色外晕(Apple 风格)。
    Glow,
    /// 虚线框(高对比/复古风格)。
    Dashed,
}

/// 焦点环渲染规格(SPEC-03-R3.5)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FocusRingSpec {
    /// 绘制方式。
    pub kind: FocusKind,
    /// 环宽(设备像素)。
    pub width: f32,
    /// 与节点边缘的外扩偏移(设备像素)。
    pub offset: f32,
    /// 环颜色(非预乘 RGBA8)。
    pub color: [u8; 4],
}

impl Default for FocusRingSpec {
    fn default() -> Self {
        Self {
            kind: FocusKind::Ring,
            width: 2.0,
            offset: 0.0,
            color: [24, 24, 27, 255],
        }
    }
}

/// 盒阴影规格(SPEC-03-R3.2/R3.5)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BoxShadowSpec {
    /// 阴影颜色(非预乘 RGBA8)。
    pub color: [u8; 4],
    /// 模糊直径(设备像素)。
    pub blur: f32,
    /// 扩散半径(设备像素)。
    pub spread: f32,
    /// 偏移 `(dx, dy)`(设备像素)。
    pub offset: (f32, f32),
}

/// 自适应环境快照(platform-dlp §4.1 四轴;AX-M17 承载运行时可切项)。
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
    /// 轴 4:配色方案(浅色 / 深色)。
    pub color_scheme: ColorScheme,
    /// 轴 4:是否减少动效(EI-05:减少动效下空间位移归零)。
    pub reduced_motion: bool,
    /// 轴 4:玻璃透明度 0.0..=1.0,越大越实。
    pub glass_opacity: f32,
}

impl Default for AdaptiveEnvironment {
    /// 默认环境:倍率 1.0、透明度 0.6(设计层既有默认)、精密指针、标准对比度、浅色方案。
    fn default() -> Self {
        Self {
            platform: String::new(),
            dlp: String::new(),
            primary_pointer: PointerPrecision::Fine,
            text_scale: 1.0,
            contrast_mode: ContrastMode::Standard,
            color_scheme: ColorScheme::Light,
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

/// 表面角色(材质解析输入;规范 platform-design-languages §6.1 的五类语义表面,
/// 全仓唯一 SSOT)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum SurfaceRole {
    /// 主内容底层画布。
    Canvas,
    /// 抬升内容容器(卡片、分组列表)。
    Elevated,
    /// 持久化导航/工具壳层(侧边栏、顶栏、底栏)。
    Chrome,
    /// 瞬态浮层(右键菜单、气泡、提示)。
    Transient,
    /// 模态遮罩隔离层。
    Scrim,
}

impl SurfaceRole {
    /// 全部表面角色。
    pub const ALL: [SurfaceRole; 5] = [
        Self::Canvas,
        Self::Elevated,
        Self::Chrome,
        Self::Transient,
        Self::Scrim,
    ];
}

/// 语义颜色角色(规范 core-engine §5.2 `resolve_tokens` 的输出维度,
/// ADR-021 扩展至 13 个语义角色,含反馈语义色 `Success`/`Warning`/`Info`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ColorRole {
    /// 画布底色。
    Background,
    /// 常规表面。
    Surface,
    /// 浮层表面。
    Elevated,
    /// 正文墨色。
    Text,
    /// 次要文字。
    TextMuted,
    /// 强调色。
    Accent,
    /// 强调色上的前景。
    OnAccent,
    /// 危险/错误。
    Danger,
    /// 边框。
    Border,
    /// 焦点环。
    FocusRing,
    /// 成功/正向反馈(ADR-021)。
    Success,
    /// 警告/提醒反馈(ADR-021)。
    Warning,
    /// 信息/中性提示反馈(ADR-021)。
    Info,
}

/// 语义颜色角色数量。
pub const COLOR_ROLE_COUNT: usize = 13;

impl ColorRole {
    /// 全部角色,按 [`index`](Self::index) 升序。
    pub const ALL: [ColorRole; COLOR_ROLE_COUNT] = [
        Self::Background,
        Self::Surface,
        Self::Elevated,
        Self::Text,
        Self::TextMuted,
        Self::Accent,
        Self::OnAccent,
        Self::Danger,
        Self::Border,
        Self::FocusRing,
        Self::Success,
        Self::Warning,
        Self::Info,
    ];

    /// 稳定序号(`0..COLOR_ROLE_COUNT`),即 [`ResolvedTokenSet`] 的存储下标。
    pub const fn index(self) -> usize {
        match self {
            Self::Background => 0,
            Self::Surface => 1,
            Self::Elevated => 2,
            Self::Text => 3,
            Self::TextMuted => 4,
            Self::Accent => 5,
            Self::OnAccent => 6,
            Self::Danger => 7,
            Self::Border => 8,
            Self::FocusRing => 9,
            Self::Success => 10,
            Self::Warning => 11,
            Self::Info => 12,
        }
    }

    /// 规范用名(调试与工具输出)。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Background => "Background",
            Self::Surface => "Surface",
            Self::Elevated => "Elevated",
            Self::Text => "Text",
            Self::TextMuted => "TextMuted",
            Self::Accent => "Accent",
            Self::OnAccent => "OnAccent",
            Self::Danger => "Danger",
            Self::Border => "Border",
            Self::FocusRing => "FocusRing",
            Self::Success => "Success",
            Self::Warning => "Warning",
            Self::Info => "Info",
        }
    }
}

/// 解析后的 Token 集:按 [`ColorRole`] 索引的实色 + 浮层描边宽度
/// (规范 platform-design-languages §6.2 降级阶梯在平面色管线上的投影)。
///
/// 内核只规定解析结果的形状,不认识任何具体的包、也不做降级判断;
/// 包与降级阶梯的真源在设计层。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ResolvedTokenSet {
    /// 各角色实色,非预乘 RGBA8,下标 = `ColorRole::index()`。
    colors: [[u8; 4]; COLOR_ROLE_COUNT],
    /// 浮层表面描边宽度(逻辑像素);高对比安全态下为 2,其余为 0。
    pub surface_border_width: u16,
}

impl ResolvedTokenSet {
    /// 由按角色序号排列的实色构造,描边宽度为 0。
    pub const fn from_colors(colors: [[u8; 4]; COLOR_ROLE_COUNT]) -> Self {
        Self {
            colors,
            surface_border_width: 0,
        }
    }

    /// 取某个角色的实色。
    pub const fn get(self, role: ColorRole) -> [u8; 4] {
        self.colors[role.index()]
    }

    /// 焦点环取色(EI-04):环画在被聚焦节点自己的边缘上,必须与 `background` 形成
    /// ≥ [`FOCUS_RING_MIN_CONTRAST`] 的对比度。
    ///
    /// 候选顺序 `FocusRing` → `OnAccent` → `Text` → `Background`,取第一个达标的;
    /// 没有背景或全不达标时保持 `FocusRing`
    /// (规范 platform-design-languages §5.2 EI-04)。
    #[must_use]
    pub fn focus_ring_color_for(self, background: Option<[u8; 4]>) -> [u8; 4] {
        let preferred = self.get(ColorRole::FocusRing);
        let Some(background) = background else {
            return preferred;
        };
        [
            ColorRole::FocusRing,
            ColorRole::OnAccent,
            ColorRole::Text,
            ColorRole::Background,
        ]
        .into_iter()
        .map(|role| self.get(role))
        .find(|color| contrast_ratio(*color, background) >= FOCUS_RING_MIN_CONTRAST)
        .unwrap_or(preferred)
    }
}

/// EI-04 要求的焦点环最小对比度(规范 platform-design-languages §5.2:≥ 3:1)。
pub const FOCUS_RING_MIN_CONTRAST: f32 = 3.0;

/// sRGB 通道 → 线性光(WCAG 2.1 的线性化阈值 `0.04045`)。
fn channel_linear(value: u8) -> f32 {
    let s = f32::from(value) / 255.0;
    if s <= 0.040_45 {
        s / 12.92
    } else {
        pow_2_4((s + 0.055) / 1.055)
    }
}

/// `value` 的平方根(`value >= 0`),牛顿迭代。
///
/// 为什么自己写:`f32::sqrt` 与 `f32::powf` 一样不在 `core` 里,
/// 内核 no_std 线用不了。指数减半作初值,再迭代 5 次达到 f32 精度。
fn sqrt(value: f32) -> f32 {
    if value <= 0.0 {
        return 0.0;
    }
    let mut y = f32::from_bits((value.to_bits() >> 1) + 0x1fc0_0000);
    for _ in 0..5 {
        y = 0.5 * (y + value / y);
    }
    y
}

/// `base` 的 2.4 次幂(sRGB 线性化指数),`base >= 0`。
///
/// 为什么不用 `powf`:`f32::powf` 不在 `core` 里,内核 no_std 线用不了。
/// 2.4 的二进制展开是 `10.0110 0110 …`(小数部分 `0110` 循环),
/// 逐位开方相乘 24 位即达到 f32 精度;对照测试见 `pow_2_4_matches_std_powf`。
fn pow_2_4(base: f32) -> f32 {
    let mut result = base * base;
    let mut root = base;
    for k in 1..=24 {
        root = sqrt(root);
        if k % 4 == 2 || k % 4 == 3 {
            result *= root;
        }
    }
    result
}

/// WCAG 2.x 相对亮度对比度(1..=21),忽略 alpha;与参数顺序无关。
///
/// 规范出处:ai-native §5.2 的 EI-02 / EI-04 判定口径。全仓唯一实现,
/// 设计层与审计侧都委托到这里,避免阈值各写一份后漂移。
#[must_use]
pub fn contrast_ratio(a: [u8; 4], b: [u8; 4]) -> f32 {
    let la = 0.212_6 * channel_linear(a[0])
        + 0.715_2 * channel_linear(a[1])
        + 0.072_2 * channel_linear(a[2]);
    let lb = 0.212_6 * channel_linear(b[0])
        + 0.715_2 * channel_linear(b[1])
        + 0.072_2 * channel_linear(b[2]);
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Scrim 遮罩的固定不透明度(规范 §6.2 "scrim 32% 不透明黑";不随玻璃
/// 透明度滑块走——遮罩必须保持视觉隔离)。
pub const SCRIM_ALPHA: f32 = 0.32;

/// 解析后的材质:表面实色;高对比安全态下浮层另带一圈实色描边(规范 §6.2)。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResolvedMaterial {
    /// 表面实色,非预乘 RGBA8。
    pub color: [u8; 4],
    /// 描边色;仅 `SurfaceRole::Elevated` / `Transient` 在高对比档下为 `Some`。
    pub border: Option<[u8; 4]>,
}

/// 弹簧参数(质量 m = 1;platform-dlp §3.3 第三支柱 / §5 EI-05)。
///
/// 参数以千分比整数存储(`damping_milli`,如 0.84 → 840),保证 `Tokens`
/// 仍是 `Eq + Hash` 且 DLP 预设可为 `const`;求解时再转 f32。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct SpringSpec {
    /// 阻尼比 ζ 的千分比(840 = 0.84;ζ<1 允许过冲,=1 临界,>1 过阻尼)。
    pub damping_milli: u16,
    /// 刚度 k(ω₀ = √k)。
    pub stiffness: u16,
}

impl SpringSpec {
    /// 常量构造(千分比),供 DLP 预设使用。
    #[must_use]
    pub const fn from_milli(damping_milli: u16, stiffness: u16) -> Self {
        Self {
            damping_milli,
            stiffness,
        }
    }

    /// 阻尼比 ζ。
    #[must_use]
    pub fn damping_ratio(&self) -> f32 {
        f32::from(self.damping_milli) / 1000.0
    }

    /// 是否为临界/过阻尼(Effects 弹簧要求 ζ ≥ 1.0)。
    #[must_use]
    pub const fn is_critically_damped(&self) -> bool {
        self.damping_milli >= 1000
    }
}

/// 一组三档弹簧(fast/default/slow;platform-dlp §3.3)。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Springs {
    /// 快速档(交互反馈)。
    pub fast: SpringSpec,
    /// 默认档(页面/组件过渡)。
    pub default: SpringSpec,
    /// 慢速档(强调/大面积形变)。
    pub slow: SpringSpec,
}

/// 统一物理弹簧契约(platform-dlp §3.3 / §5 EI-05):空间与效果各三档。
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MotionPhysicsTable {
    /// 空间弹簧(位置/尺寸/缩放/旋转/圆角,允许过冲)。
    pub spatial: Springs,
    /// 效果弹簧(颜色/透明度/阴影,强制 ζ≥1.0)。
    pub effects: Springs,
}

impl Default for MotionPhysicsTable {
    fn default() -> Self {
        Self::web()
    }
}

impl MotionPhysicsTable {
    /// Apple Liquid Glass 预设(空间轻过冲,效果临界阻尼)。
    #[must_use]
    pub const fn liquid_glass() -> Self {
        Self {
            spatial: Springs {
                fast: SpringSpec::from_milli(840, 520),
                default: SpringSpec::from_milli(860, 380),
                slow: SpringSpec::from_milli(900, 260),
            },
            effects: Springs {
                fast: SpringSpec::from_milli(1000, 600),
                default: SpringSpec::from_milli(1000, 420),
                slow: SpringSpec::from_milli(1000, 300),
            },
        }
    }

    /// Android M3 Expressive 预设(空间允许明显过冲 ζ=0.6)。
    #[must_use]
    pub const fn material3_expressive() -> Self {
        Self {
            spatial: Springs {
                fast: SpringSpec::from_milli(600, 800),
                default: SpringSpec::from_milli(700, 450),
                slow: SpringSpec::from_milli(800, 220),
            },
            effects: Springs {
                fast: SpringSpec::from_milli(1000, 700),
                default: SpringSpec::from_milli(1000, 480),
                slow: SpringSpec::from_milli(1000, 320),
            },
        }
    }

    /// Windows Fluent 预设(克制动效,少过冲)。
    #[must_use]
    pub const fn fluent() -> Self {
        Self {
            spatial: Springs {
                fast: SpringSpec::from_milli(900, 500),
                default: SpringSpec::from_milli(940, 360),
                slow: SpringSpec::from_milli(1000, 240),
            },
            effects: Springs {
                fast: SpringSpec::from_milli(1000, 550),
                default: SpringSpec::from_milli(1000, 400),
                slow: SpringSpec::from_milli(1000, 280),
            },
        }
    }

    /// GNOME / Web 预设(轻量流畅,近临界)。
    #[must_use]
    pub const fn web() -> Self {
        Self {
            spatial: Springs {
                fast: SpringSpec::from_milli(950, 550),
                default: SpringSpec::from_milli(980, 380),
                slow: SpringSpec::from_milli(1000, 250),
            },
            effects: Springs {
                fast: SpringSpec::from_milli(1000, 600),
                default: SpringSpec::from_milli(1000, 420),
                slow: SpringSpec::from_milli(1000, 300),
            },
        }
    }

    /// 校验 EI-05 约束:Effects 三档必须 ζ≥1.0(禁止颜色/透明度过冲闪烁)。
    pub fn validate(&self) -> Result<(), FormaError> {
        for spec in [self.effects.fast, self.effects.default, self.effects.slow] {
            if !spec.is_critically_damped() {
                return Err(FormaError::InvalidOperation {
                    reason: String::from(
                        "Effects spring must be critically damped (damping_ratio >= 1.0)",
                    ),
                });
            }
        }
        Ok(())
    }

    /// 按 `Reduced Motion` 降级并选择弹簧(§5 EI-05):
    /// 空间位移归零(返回 `None` 表示瞬时完成);效果降级为 fast 档。
    #[must_use]
    pub fn effective(&self, spatial: bool, reduced_motion: bool) -> Option<SpringSpec> {
        if spatial {
            if reduced_motion {
                None
            } else {
                Some(self.spatial.default)
            }
        } else if reduced_motion {
            Some(self.effects.fast)
        } else {
            Some(self.effects.default)
        }
    }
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
// 4. 跨值载荷 & AgentToolProvider + 风险分级 + HITL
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

/// HITL 一次性审批证明(规范 §6.3:仅人类真实键鼠/触控确认后经 `HitlLedger` 签发)。
///
/// 字段私有:外部 crate 无法伪造字面量构造(SPEC-02-R3.3)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HitlApprovalProof {
    /// 证明序号(签发方保证一次性消费)。
    serial: u64,
    /// 被批准的工具名(串绑工具,不可转用)。
    tool: String,
}

impl HitlApprovalProof {
    /// 构造证明(仅限内核 `hitl::HitlLedger` 签发路径)。
    pub(crate) fn new(serial: u64, tool: String) -> Self {
        Self { serial, tool }
    }

    /// 证明序号(只读)。
    #[must_use]
    pub const fn serial(&self) -> u64 {
        self.serial
    }

    /// 被批准的工具名(只读)。
    #[must_use]
    pub fn tool(&self) -> &str {
        &self.tool
    }
}

/// 能力令牌(规范 §5.1:最小权限凭证;字段私有,外部不可伪造)。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CapabilityToken {
    /// 授权批次 id。
    grant_id: u64,
    /// 签发时刻(虚拟时钟刻度,见 [`crate::determinism`])。
    issued_tick_ns: u64,
}

impl CapabilityToken {
    /// 构造能力令牌(仅限内核内部签发)。
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn new(grant_id: u64, issued_tick_ns: u64) -> Self {
        Self {
            grant_id,
            issued_tick_ns,
        }
    }

    /// 授权批次 id(只读)。
    #[must_use]
    pub const fn grant_id(&self) -> u64 {
        self.grant_id
    }

    /// 签发时刻(纳秒,只读)。
    #[must_use]
    pub const fn issued_tick_ns(&self) -> u64 {
        self.issued_tick_ns
    }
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
        let proof = HitlApprovalProof::new(7, String::from("delete_project"));
        require_hitl_approval(RiskTier::Destructive, "delete_project", Some(&proof)).unwrap();
    }

    #[test]
    fn proof_bound_to_another_tool_is_rejected() {
        let proof = HitlApprovalProof::new(7, String::from("delete_project"));
        assert!(require_hitl_approval(RiskTier::Destructive, "purge_cache", Some(&proof)).is_err());
    }

    #[test]
    fn capability_token_exposes_read_only_getters() {
        let token = CapabilityToken::new(3, 42);
        assert_eq!(token.grant_id(), 3);
        assert_eq!(token.issued_tick_ns(), 42);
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

        // E-M10:命中热区下限档位(EI-01)。
        assert_eq!(PointerPrecision::Coarse.min_hit_px(), COARSE_MIN_HIT_DP);
        assert_eq!(PointerPrecision::Fine.min_hit_px(), FINE_MIN_HIT_DP);
        assert_eq!(PointerPrecision::None.min_hit_px(), FINE_MIN_HIT_DP);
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

    fn sample_tokens() -> ResolvedTokenSet {
        let mut colors = [[0, 0, 0, 0]; COLOR_ROLE_COUNT];
        for (index, color) in colors.iter_mut().enumerate() {
            *color = [index as u8, 1, 2, 255];
        }
        ResolvedTokenSet::from_colors(colors)
    }

    #[test]
    fn color_role_index_roundtrips_through_resolved_tokens() {
        let tokens = sample_tokens();
        for role in ColorRole::ALL {
            assert_eq!(tokens.get(role), [role.index() as u8, 1, 2, 255]);
        }
        let mut names = [""; COLOR_ROLE_COUNT];
        for (slot, role) in names.iter_mut().zip(ColorRole::ALL) {
            *slot = role.name();
        }
        names.sort_unstable();
        assert!(
            names.windows(2).all(|pair| pair[0] != pair[1]),
            "角色名必须互不相同: {names:?}"
        );
    }

    #[test]
    fn resolved_material_border_is_optional() {
        let plain = ResolvedMaterial {
            color: [1, 2, 3, 255],
            border: None,
        };
        let bordered = ResolvedMaterial {
            color: [1, 2, 3, 255],
            border: Some([255, 255, 255, 255]),
        };
        assert_eq!(plain.border, None);
        assert_eq!(bordered.border, Some([255, 255, 255, 255]));
    }

    #[test]
    fn focus_ring_color_falls_back_until_contrast_passes() {
        let tokens = ResolvedTokenSet::from_colors([
            [250, 250, 250, 255],
            [255, 255, 255, 255],
            [255, 255, 255, 255],
            [24, 24, 27, 255],
            [107, 114, 128, 255],
            [59, 130, 246, 255],
            [255, 255, 255, 255],
            [220, 38, 38, 255],
            [229, 231, 235, 255],
            [59, 130, 246, 255],
            [22, 163, 74, 255],
            [217, 119, 6, 255],
            [2, 132, 199, 255],
        ]);
        let focus_ring = tokens.get(ColorRole::FocusRing);
        let on_accent = tokens.get(ColorRole::OnAccent);
        // 环与底色同为强调色:回退到 on_accent,且对比度达标。
        let accent = tokens.get(ColorRole::Accent);
        assert_eq!(tokens.focus_ring_color_for(Some(accent)), on_accent);
        assert!(contrast_ratio(on_accent, accent) >= FOCUS_RING_MIN_CONTRAST);
        // 危险色底色上环令牌不达标:同样回退。
        assert_eq!(
            tokens.focus_ring_color_for(Some(tokens.get(ColorRole::Danger))),
            on_accent
        );
        // 浅色背景上环令牌自己达标:保持不变。
        let background = tokens.get(ColorRole::Background);
        assert_eq!(tokens.focus_ring_color_for(Some(background)), focus_ring);
        assert!(contrast_ratio(focus_ring, background) >= FOCUS_RING_MIN_CONTRAST);
        // 没有背景:保持环令牌。
        assert_eq!(tokens.focus_ring_color_for(None), focus_ring);
    }

    // `pow_2_4` 是 `powf` 的 no_std 替身:std 线上逐点对照,防止展开位数不够。
    #[cfg(feature = "std")]
    #[test]
    fn pow_2_4_matches_std_powf() {
        for base in [
            0.040_46_f32,
            0.04,
            0.1,
            0.25,
            0.5,
            0.75,
            0.9,
            1.0,
            1.054_0,
            255.0,
            1e-4,
            65_536.0,
        ] {
            assert!((sqrt(base) - base.sqrt()).abs() <= base.sqrt() * 1e-6);
        }
        for base in [0.04_f32, 0.1, 0.25, 0.5, 0.75, 0.9, 1.0] {
            let expected = base.powf(2.4);
            assert!(
                (pow_2_4(base) - expected).abs() <= expected * 1e-5,
                "base={base}: {} vs {expected}",
                pow_2_4(base)
            );
        }
        assert_eq!(pow_2_4(0.0), 0.0);
    }

    #[test]
    fn contrast_ratio_matches_wcag_reference_pairs() {
        let black = [0, 0, 0, 255];
        let white = [255, 255, 255, 255];
        assert!((contrast_ratio(black, white) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(white, white) - 1.0).abs() < f32::EPSILON);
        // 与参数顺序无关。
        let gray = [119, 119, 119, 255];
        assert!((contrast_ratio(gray, white) - contrast_ratio(white, gray)).abs() < f32::EPSILON);
    }
    #[test]
    fn apply_to_patches_requested_axis_and_keeps_others() {
        let variants = [
            EnvironmentSignal::TextScaleChanged(1.5),
            EnvironmentSignal::ContrastModeChanged(ContrastMode::High),
            EnvironmentSignal::ReducedMotionChanged(true),
            EnvironmentSignal::GlassOpacityChanged(0.2),
        ];
        for signal in variants {
            let mut env = AdaptiveEnvironment {
                platform: String::from("macos"),
                ..AdaptiveEnvironment::default()
            };
            signal.apply_to(&mut env).unwrap();
            assert_eq!(env.platform, "macos");
            match signal {
                EnvironmentSignal::TextScaleChanged(v) => assert_eq!(env.text_scale, v),
                EnvironmentSignal::ContrastModeChanged(v) => assert_eq!(env.contrast_mode, v),
                EnvironmentSignal::ReducedMotionChanged(v) => assert_eq!(env.reduced_motion, v),
                EnvironmentSignal::GlassOpacityChanged(v) => assert_eq!(env.glass_opacity, v),
            }
        }
    }

    #[test]
    fn apply_to_rejects_out_of_range_values_without_partial_write() {
        let mut env = AdaptiveEnvironment::default();
        let rejected = [
            EnvironmentSignal::TextScaleChanged(9.0),
            EnvironmentSignal::TextScaleChanged(f32::NAN),
            EnvironmentSignal::GlassOpacityChanged(1.5),
            EnvironmentSignal::GlassOpacityChanged(-0.1),
        ];
        for signal in rejected {
            assert!(signal.apply_to(&mut env).is_err());
        }
        assert_eq!(env.text_scale, 1.0);
        assert_eq!(env.glass_opacity, 0.6);
    }

    #[test]
    fn frame_stats_zero_gpu_time_means_unavailable() {
        // M8a:0 是「GPU 耗时不可用」哨兵值,与 raster_time_ns 正交。
        let stats = FrameStats {
            raster_time_ns: 1,
            draw_calls: 2,
            gpu_time_ns: 0,
        };
        assert_eq!(stats.gpu_time_ns, 0);
        assert_ne!(stats.raster_time_ns, stats.gpu_time_ns);
    }

    /// §6.2 显存水位:CPU 后端默认 `None`(GPU 后端才上报)。
    #[test]
    fn gpu_memory_defaults_to_none_for_cpu_backend() {
        struct CpuLike;
        impl RenderBackend for CpuLike {
            fn backend_kind(&self) -> BackendKind {
                BackendKind::VelloCpuHeadless
            }
            fn capabilities(&self) -> RenderCapabilities {
                RenderCapabilities {
                    supports_readback: true,
                    max_layers: 1,
                }
            }
            fn submit_frame(
                &mut self,
                _frame: &RecordedSceneFrame,
            ) -> Result<FrameStats, crate::FormaError> {
                unimplemented!()
            }
            fn readback_rgba(
                &mut self,
                _region: Option<Rect>,
            ) -> Result<PixelBuffer, crate::FormaError> {
                unimplemented!()
            }
            fn sample_luminance_stats(&self, _region: Rect) -> Option<LuminanceStats> {
                None
            }
        }
        assert!(CpuLike.gpu_memory_bytes().is_none());
    }

    #[test]
    fn motion_physics_presets_validate_and_reject_subcritical_effects() {
        for table in [
            MotionPhysicsTable::liquid_glass(),
            MotionPhysicsTable::material3_expressive(),
            MotionPhysicsTable::fluent(),
            MotionPhysicsTable::web(),
        ] {
            assert!(table.validate().is_ok());
            assert_eq!(table.effective(true, true), None);
            assert_eq!(table.effective(true, false), Some(table.spatial.default));
            assert_eq!(table.effective(false, true), Some(table.effects.fast));
            assert_eq!(table.effective(false, false), Some(table.effects.default));
        }
        assert_eq!(MotionPhysicsTable::default(), MotionPhysicsTable::web());

        let mut bad = MotionPhysicsTable::liquid_glass();
        bad.effects.default = SpringSpec::from_milli(950, 400);
        assert!(matches!(
            bad.validate(),
            Err(crate::FormaError::InvalidOperation { .. })
        ));
    }
}
