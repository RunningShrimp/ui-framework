//! 鸿蒙 NEXT(Mobile & PC 2in1)表面生命周期、避让区与呈现回退状态机(零 `unsafe`,全平台可测)。
//!
//! 出处:`SPEC-V3-03-R1` / `SPEC-V3-03-R3` / `ADR-008`。
//! - [`HarmonySurfaceHolder`]: 驱动 `OH_ArkUI_SurfaceHolder` 生命周期状态迁移;
//! - [`HarmonyAvoidArea`] / [`HarmonySafeInsets`] / [`TitlebarAvoidRect`]: 系统栏、挖孔、
//!   软键盘、导航条与 PC `2in1` 标题栏避让区;
//! - [`HarmonySurfaceAdapter`]: 优先选择 [`OhosPresentPath::VulkanDirect`] (`VK_OHOS_SURFACE`),
//!   在 Vulkan 不可用或驱动报错时经 [`PresentPlanner::decide`] 自动回退
//!   [`OhosPresentPath::NativeWindowCpu`]。

use std::io::Write;

use forma_kernel::{FoldPosture, FoldState, FormaError, Rect};
use forma_runtime::{PresentDecision, PresentOutcome, PresentPlanner};

/// Validates a `PresentTarget::register_font_bytes` payload using `forma_render::is_valid_font_bytes`
/// before mutating `HarmonyosSurface::registered_fonts` or per-window GPU caches (`SPEC-V6-03-R4`).
#[cfg_attr(
    not(any(all(target_os = "linux", target_env = "ohos"), test)),
    allow(dead_code)
)]
pub(crate) fn validate_ohos_font_registration(
    font_id: u64,
    bytes: &[u8],
) -> Result<(), FormaError> {
    if font_id == 0 {
        return Err(invalid_stage("font_id must be non-zero"));
    }
    #[cfg(any(feature = "cpu", feature = "gpu", feature = "clipboard-png"))]
    let valid = forma_render::is_valid_font_bytes(bytes, 0);
    #[cfg(not(any(feature = "cpu", feature = "gpu", feature = "clipboard-png")))]
    let valid = bytes.len() >= 12
        && matches!(
            &bytes[..4],
            b"\x00\x01\x00\x00" | b"OTTO" | b"true" | b"typ1" | b"ttcf"
        );
    if !valid {
        return Err(invalid_stage(format!(
            "invalid font bytes for font_id={font_id}"
        )));
    }
    Ok(())
}

/// `OH_ArkUI_SurfaceHolder` 表面生命周期状态(`SPEC-V3-03-R1`)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HarmonySurfaceHolderState {
    /// 尚未创建底层表面。
    #[default]
    Detached,
    /// 已创建但尚未显示。
    Created {
        /// 物理宽(px)。
        width: u32,
        /// 物理高(px)。
        height: u32,
    },
    /// 可见且允许提交帧。
    Shown {
        /// 物理宽(px)。
        width: u32,
        /// 物理高(px)。
        height: u32,
    },
    /// 已隐藏(后台/遮挡),暂停提交帧。
    Hidden {
        /// 物理宽(px)。
        width: u32,
        /// 物理高(px)。
        height: u32,
    },
    /// 已销毁(终态,不再接受状态转换)。
    Destroyed,
}

/// 鸿蒙 `OH_ArkUI_SurfaceHolder` 生命周期状态机(零 `unsafe`,由 `ffi.rs` CAPI 回调驱动)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HarmonySurfaceHolder {
    state: HarmonySurfaceHolderState,
    native_window_ptr: Option<u64>,
}

impl HarmonySurfaceHolder {
    /// 创建处于 `Detached` 状态的状态机。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: HarmonySurfaceHolderState::Detached,
            native_window_ptr: None,
        }
    }

    /// 返回当前生命周期状态。
    #[must_use]
    pub const fn state(&self) -> HarmonySurfaceHolderState {
        self.state
    }

    /// 返回最近挂接的非零 `OHNativeWindow` 地址。
    #[must_use]
    pub const fn native_window_ptr(&self) -> Option<u64> {
        self.native_window_ptr
    }

    /// 当前是否允许提交渲染帧。
    #[must_use]
    pub const fn can_present(&self) -> bool {
        matches!(self.state, HarmonySurfaceHolderState::Shown { .. })
    }

    /// 当前表面尺寸(处于 `Created`/`Shown`/`Hidden` 时返回 `Some`)。
    #[must_use]
    pub const fn surface_size(&self) -> Option<(u32, u32)> {
        match self.state {
            HarmonySurfaceHolderState::Created { width, height }
            | HarmonySurfaceHolderState::Shown { width, height }
            | HarmonySurfaceHolderState::Hidden { width, height } => Some((width, height)),
            HarmonySurfaceHolderState::Detached | HarmonySurfaceHolderState::Destroyed => None,
        }
    }

    /// 收到 `OnSurfaceCreated` 回调。
    ///
    /// # Errors
    /// 已销毁或尺寸为 0 时返回 [`FormaError::InvalidOperation`]。
    pub fn on_created(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        self.ensure_not_destroyed()?;
        validate_surface_size(width, height)?;
        self.state = HarmonySurfaceHolderState::Created { width, height };
        Ok(())
    }

    /// 收到带 `OHNativeWindow` 句柄的 `OnSurfaceCreated` 回调。
    ///
    /// # Errors
    /// 已销毁、尺寸为 0 或句柄地址为 0 时返回 [`FormaError::InvalidOperation`]。
    pub fn on_created_with_window(
        &mut self,
        width: u32,
        height: u32,
        native_window_ptr: u64,
    ) -> Result<(), FormaError> {
        if native_window_ptr == 0 {
            return Err(invalid_stage("SurfaceHolder native_window_ptr 不可为 0"));
        }
        self.on_created(width, height)?;
        self.native_window_ptr = Some(native_window_ptr);
        Ok(())
    }

    /// 收到 `OnSurfaceShow` 回调。
    ///
    /// # Errors
    /// 尚未创建或已销毁时返回 [`FormaError::InvalidOperation`]。
    pub fn on_shown(&mut self) -> Result<(), FormaError> {
        self.state = match self.state {
            HarmonySurfaceHolderState::Created { width, height }
            | HarmonySurfaceHolderState::Shown { width, height }
            | HarmonySurfaceHolderState::Hidden { width, height } => {
                HarmonySurfaceHolderState::Shown { width, height }
            }
            HarmonySurfaceHolderState::Detached => {
                return Err(invalid_stage("SurfaceHolder 尚未创建,无法进入 Shown"));
            }
            HarmonySurfaceHolderState::Destroyed => {
                return Err(invalid_stage("SurfaceHolder 已销毁,无法进入 Shown"));
            }
        };
        Ok(())
    }

    /// 收到 `OnSurfaceChanged` 回调。
    ///
    /// # Errors
    /// 尚未创建、已销毁或尺寸为 0 时返回 [`FormaError::InvalidOperation`]。
    pub fn on_resized(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        validate_surface_size(width, height)?;
        self.state = match self.state {
            HarmonySurfaceHolderState::Created { .. } => {
                HarmonySurfaceHolderState::Created { width, height }
            }
            HarmonySurfaceHolderState::Shown { .. } => {
                HarmonySurfaceHolderState::Shown { width, height }
            }
            HarmonySurfaceHolderState::Hidden { .. } => {
                HarmonySurfaceHolderState::Hidden { width, height }
            }
            HarmonySurfaceHolderState::Detached => {
                return Err(invalid_stage("SurfaceHolder 尚未创建,无法调整尺寸"));
            }
            HarmonySurfaceHolderState::Destroyed => {
                return Err(invalid_stage("SurfaceHolder 已销毁,无法调整尺寸"));
            }
        };
        Ok(())
    }

    /// 收到 `OnSurfaceHide` 回调。
    ///
    /// # Errors
    /// 尚未创建或已销毁时返回 [`FormaError::InvalidOperation`]。
    pub fn on_hidden(&mut self) -> Result<(), FormaError> {
        self.state = match self.state {
            HarmonySurfaceHolderState::Created { width, height }
            | HarmonySurfaceHolderState::Shown { width, height }
            | HarmonySurfaceHolderState::Hidden { width, height } => {
                HarmonySurfaceHolderState::Hidden { width, height }
            }
            HarmonySurfaceHolderState::Detached => {
                return Err(invalid_stage("SurfaceHolder 尚未创建,无法进入 Hidden"));
            }
            HarmonySurfaceHolderState::Destroyed => {
                return Err(invalid_stage("SurfaceHolder 已销毁,无法进入 Hidden"));
            }
        };
        Ok(())
    }

    /// 收到 `OnSurfaceDestroyed` 回调(幂等终态)。
    pub fn on_destroyed(&mut self) {
        self.state = HarmonySurfaceHolderState::Destroyed;
        self.native_window_ptr = None;
    }

    fn ensure_not_destroyed(&self) -> Result<(), FormaError> {
        if self.state == HarmonySurfaceHolderState::Destroyed {
            return Err(invalid_stage("SurfaceHolder 已销毁,拒绝重新创建"));
        }
        Ok(())
    }
}

/// 鸿蒙安全区四边内边距(dp/逻辑像素,非负有限值)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HarmonySafeInsets {
    /// 顶部避让(状态栏/挖孔/标题栏)。
    pub top: f32,
    /// 右侧避让。
    pub right: f32,
    /// 底部避让(导航条/软键盘)。
    pub bottom: f32,
    /// 左侧避让。
    pub left: f32,
}

impl HarmonySafeInsets {
    /// 全零安全区。
    pub const ZERO: Self = Self {
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
        left: 0.0,
    };

    /// 校验四边内边距均为有限非负数。
    ///
    /// # Errors
    /// 存在 NaN/无穷/负值时返回 [`FormaError::InvalidOperation`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        for (label, value) in [
            ("top", self.top),
            ("right", self.right),
            ("bottom", self.bottom),
            ("left", self.left),
        ] {
            if !value.is_finite() || value < 0.0 {
                return Err(invalid_stage(format!(
                    "AvoidArea {label} 内边距非法({value})"
                )));
            }
        }
        Ok(())
    }

    /// 取两份内边距逐边最大值(合并多层避让区)。
    #[must_use]
    pub fn max(self, other: Self) -> Self {
        Self {
            top: self.top.max(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
            left: self.left.max(other.left),
        }
    }
}

/// PC `2in1` 标题栏系统控制钮避让矩形(左上原点,逻辑 dp)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TitlebarAvoidRect {
    /// 左边缘 X。
    pub x: f32,
    /// 顶边缘 Y。
    pub y: f32,
    /// 宽度。
    pub width: f32,
    /// 高度。
    pub height: f32,
}

impl TitlebarAvoidRect {
    /// 构造并校验非负有限矩形。
    ///
    /// # Errors
    /// 任意分量非有限或宽高为负时返回 [`FormaError::InvalidOperation`]。
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Result<Self, FormaError> {
        let rect = Self {
            x,
            y,
            width,
            height,
        };
        rect.validate()?;
        Ok(rect)
    }

    /// 校验分量有限且坐标/宽高非负。
    ///
    /// # Errors
    /// 非法坐标或负宽高返回 [`FormaError::InvalidOperation`]。
    pub fn validate(&self) -> Result<(), FormaError> {
        if !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
        {
            return Err(invalid_stage("TitlebarAvoidRect 含非有限浮点分量"));
        }
        if self.x < 0.0 || self.y < 0.0 || self.width < 0.0 || self.height < 0.0 {
            return Err(invalid_stage("TitlebarAvoidRect 含负坐标或负尺寸"));
        }
        Ok(())
    }

    /// 右边缘 X。
    #[must_use]
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    /// 底边缘 Y。
    #[must_use]
    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    /// 判断两个矩形是否发生严格面积重叠(共享边界不算重叠)。
    #[must_use]
    pub fn intersects(&self, other: &Self) -> bool {
        if self.width <= 0.0 || self.height <= 0.0 || other.width <= 0.0 || other.height <= 0.0 {
            return false;
        }
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
}

/// 鸿蒙 `Window.AvoidAreaType` 分类(`SPEC-V3-03-R3`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HarmonyAvoidAreaType {
    /// 系统状态栏。
    System,
    /// 屏幕挖孔/刘海。
    Cutout,
    /// 软键盘。
    Ime,
    /// 底部导航指示条。
    NavigationIndicator,
    /// PC `2in1` 自定义标题栏。
    Titlebar,
}

/// 鸿蒙避让区聚合器(驱动 `EnvironmentSignal::SafeArea` 等价语义)。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HarmonyAvoidArea {
    system: HarmonySafeInsets,
    cutout: HarmonySafeInsets,
    ime: HarmonySafeInsets,
    navigation_indicator: HarmonySafeInsets,
    titlebar: HarmonySafeInsets,
    titlebar_control_rect: Option<TitlebarAvoidRect>,
}

impl HarmonyAvoidArea {
    /// 构造全零避让区。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            system: HarmonySafeInsets::ZERO,
            cutout: HarmonySafeInsets::ZERO,
            ime: HarmonySafeInsets::ZERO,
            navigation_indicator: HarmonySafeInsets::ZERO,
            titlebar: HarmonySafeInsets::ZERO,
            titlebar_control_rect: None,
        }
    }

    /// 更新指定避让区类别的四边内边距。
    ///
    /// # Errors
    /// 内边距非法时返回 [`FormaError::InvalidOperation`]。
    pub fn set_area(
        &mut self,
        area_type: HarmonyAvoidAreaType,
        insets: HarmonySafeInsets,
    ) -> Result<(), FormaError> {
        insets.validate()?;
        match area_type {
            HarmonyAvoidAreaType::System => self.system = insets,
            HarmonyAvoidAreaType::Cutout => self.cutout = insets,
            HarmonyAvoidAreaType::Ime => self.ime = insets,
            HarmonyAvoidAreaType::NavigationIndicator => self.navigation_indicator = insets,
            HarmonyAvoidAreaType::Titlebar => self.titlebar = insets,
        }
        Ok(())
    }

    /// 清除指定避让区类别。
    pub fn clear_area(&mut self, area_type: HarmonyAvoidAreaType) {
        match area_type {
            HarmonyAvoidAreaType::System => self.system = HarmonySafeInsets::ZERO,
            HarmonyAvoidAreaType::Cutout => self.cutout = HarmonySafeInsets::ZERO,
            HarmonyAvoidAreaType::Ime => self.ime = HarmonySafeInsets::ZERO,
            HarmonyAvoidAreaType::NavigationIndicator => {
                self.navigation_indicator = HarmonySafeInsets::ZERO;
            }
            HarmonyAvoidAreaType::Titlebar => {
                self.titlebar = HarmonySafeInsets::ZERO;
                self.titlebar_control_rect = None;
            }
        }
    }

    /// 记录 PC `2in1` 右上角系统控制钮避让矩形。
    ///
    /// # Errors
    /// 矩形非法时返回 [`FormaError::InvalidOperation`]。
    pub fn set_titlebar_avoid_rect(&mut self, rect: TitlebarAvoidRect) -> Result<(), FormaError> {
        rect.validate()?;
        self.titlebar_control_rect = Some(rect);
        Ok(())
    }

    /// 返回当前 PC `2in1` 标题栏系统控制钮避让矩形。
    #[must_use]
    pub const fn titlebar_avoid_rect(&self) -> Option<TitlebarAvoidRect> {
        self.titlebar_control_rect
    }

    /// 计算全部活跃避让区逐边合并后的安全区内边距。
    #[must_use]
    pub fn merged_insets(&self) -> HarmonySafeInsets {
        self.system
            .max(self.cutout)
            .max(self.ime)
            .max(self.navigation_indicator)
            .max(self.titlebar)
    }
}

/// HarmonyOS 表面呈现后端路径(`SPEC-V3-03-R1`)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OhosPresentPath {
    /// `VK_OHOS_SURFACE` GPU 直通路径(首选)。
    VulkanDirect,
    /// `OH_NativeWindow` CPU 像素拷贝回退路径。
    NativeWindowCpu,
}

/// HarmonyOS 表面适配器:聚合生命周期状态机、避让区与呈现规划器。
#[derive(Debug, Default)]
pub struct HarmonySurfaceAdapter {
    holder: HarmonySurfaceHolder,
    avoid_area: HarmonyAvoidArea,
    planner: PresentPlanner,
    active_path: Option<OhosPresentPath>,
    last_vulkan_error: Option<String>,
}

impl HarmonySurfaceAdapter {
    /// 构造默认适配器。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 返回生命周期状态机只读引用。
    #[must_use]
    pub const fn holder(&self) -> &HarmonySurfaceHolder {
        &self.holder
    }

    /// 返回避让区只读引用。
    #[must_use]
    pub const fn avoid_area(&self) -> &HarmonyAvoidArea {
        &self.avoid_area
    }

    /// 返回避让区可变引用。
    pub fn avoid_area_mut(&mut self) -> &mut HarmonyAvoidArea {
        &mut self.avoid_area
    }

    /// 返回当前激活的呈现路径(尚未创建或已销毁时为 `None`)。
    #[must_use]
    pub const fn active_present_path(&self) -> Option<OhosPresentPath> {
        self.active_path
    }

    /// 返回最近一次 Vulkan 初始化失败回退原因(自有字符串,无借用生命周期)。
    #[must_use]
    pub fn last_vulkan_error(&self) -> Option<String> {
        self.last_vulkan_error.clone()
    }

    /// 处理表面创建并选择呈现路径(无 OHOS Vulkan SDK 时自动回退 CPU)。
    ///
    /// # Errors
    /// 状态机已销毁、尺寸为 0 或 `native_window_ptr == 0` 时返回 [`FormaError::InvalidOperation`]。
    pub fn on_surface_created(
        &mut self,
        width: u32,
        height: u32,
        native_window_ptr: u64,
        try_vulkan: bool,
    ) -> Result<OhosPresentPath, FormaError> {
        self.on_surface_created_with_probe(width, height, native_window_ptr, |_ptr| {
            if !try_vulkan {
                return Err(invalid_stage("调用方禁用 VK_OHOS_SURFACE"));
            }
            if cfg!(all(target_os = "linux", target_env = "ohos")) {
                Ok(())
            } else {
                Err(invalid_stage(
                    "当前宿主不含 VK_OHOS_SURFACE 运行时,回退 NativeWindow CPU",
                ))
            }
        })
    }

    /// 处理表面创建并使用显式 Vulkan 探测闭包决定是否回退 CPU(`SPEC-V3-03-AC1`)。
    ///
    /// # Errors
    /// 状态机已销毁、尺寸为 0 或 `native_window_ptr == 0` 时返回 [`FormaError::InvalidOperation`]。
    pub fn on_surface_created_with_probe(
        &mut self,
        width: u32,
        height: u32,
        native_window_ptr: u64,
        vulkan_probe: impl FnOnce(u64) -> Result<(), FormaError>,
    ) -> Result<OhosPresentPath, FormaError> {
        self.holder
            .on_created_with_window(width, height, native_window_ptr)?;
        match vulkan_probe(native_window_ptr) {
            Ok(()) => {
                self.last_vulkan_error = None;
                self.active_path = Some(OhosPresentPath::VulkanDirect);
                self.planner = PresentPlanner::new();
                Ok(OhosPresentPath::VulkanDirect)
            }
            Err(err) => {
                self.fallback_to_cpu(err.to_string());
                Ok(OhosPresentPath::NativeWindowCpu)
            }
        }
    }

    /// 表面可见(允许上屏)。
    ///
    /// # Errors
    /// 状态非法时返回 [`FormaError::InvalidOperation`]。
    pub fn on_surface_shown(&mut self) -> Result<(), FormaError> {
        self.holder.on_shown()
    }

    /// 表面尺寸变化。
    ///
    /// # Errors
    /// 状态或尺寸非法时返回 [`FormaError::InvalidOperation`]。
    pub fn on_surface_resized(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        self.holder.on_resized(width, height)
    }

    /// 表面隐藏(暂停上屏)。
    ///
    /// # Errors
    /// 状态非法时返回 [`FormaError::InvalidOperation`]。
    pub fn on_surface_hidden(&mut self) -> Result<(), FormaError> {
        self.holder.on_hidden()
    }

    /// 表面销毁并清理当前呈现路径与呈现规划器状态。
    pub fn on_surface_destroyed(&mut self) {
        self.holder.on_destroyed();
        self.active_path = None;
        self.planner = PresentPlanner::new();
    }

    /// 经 [`PresentPlanner::decide`] 决定本帧是否上屏及采用整帧/局部策略。
    pub fn plan_present(&mut self, viewport: (u32, u32), damage: &[Rect]) -> PresentDecision {
        if !self.holder.can_present() {
            return PresentDecision::Skip;
        }
        self.planner.decide(viewport, damage)
    }

    /// Dispatches a `SceneDirect` frame gated by `vulkan_probe` (`SPEC-V5-02-R2`, baseline `FG-10`).
    ///
    /// Returns `Ok(PresentOutcome::SkippedStatic)` when the surface is not `Shown` without
    /// invoking `vulkan_probe`, `present_scene`, or mutating `PresentPlanner`. When the surface
    /// is already latched on [`OhosPresentPath::NativeWindowCpu`], `vulkan_probe` fails, or
    /// `present_scene` fails (e.g., context loss), records/logs the reason, falls back to
    /// `NativeWindowCpu` (resetting the planner), and returns [`FormaError::CapabilityDenied`].
    /// Existing [`FormaError::CapabilityDenied`] errors are passed through without double-wrapping.
    ///
    /// # Errors
    /// - [`FormaError::InvalidOperation`] if `native_window_ptr == 0` or `viewport` has a zero dimension
    ///   (does **not** trigger CPU fallback).
    /// - [`FormaError::CapabilityDenied`] if Vulkan is unavailable, previously fell back, or failed
    ///   during `present_scene`.
    pub fn dispatch_scene_direct_with(
        &mut self,
        native_window_ptr: u64,
        viewport: (u32, u32),
        damage: &[Rect],
        vulkan_probe: impl FnOnce(u64) -> Result<(), FormaError>,
        present_scene: impl FnOnce(u64, &PresentDecision) -> Result<PresentOutcome, FormaError>,
    ) -> Result<PresentOutcome, FormaError> {
        if native_window_ptr == 0 {
            return Err(invalid_stage("SceneDirect native_window_ptr 不可为 0"));
        }
        validate_surface_size(viewport.0, viewport.1)?;
        if !self.holder.can_present() {
            return Ok(PresentOutcome::SkippedStatic);
        }
        if self.active_path != Some(OhosPresentPath::VulkanDirect) {
            let reason = self.last_vulkan_error.clone().unwrap_or_else(|| {
                "VK_OHOS_surface unavailable; fallback to NativeWindowCpu".to_owned()
            });
            return Err(FormaError::CapabilityDenied {
                extension: "platform.harmonyos".to_owned(),
                reason,
            });
        }
        if let Err(err) = vulkan_probe(native_window_ptr) {
            return Err(self.fallback_capability_denied(err));
        }
        let decision = self.plan_present(viewport, damage);
        if decision == PresentDecision::Skip {
            return Ok(PresentOutcome::SkippedStatic);
        }
        match present_scene(native_window_ptr, &decision) {
            Ok(outcome) => {
                if decision != PresentDecision::Skip && outcome == PresentOutcome::SkippedStatic {
                    // Swapchain skipped acquire (e.g., transient Occluded/Timeout) after planner
                    // committed `decision`; reset planner so the next static frame repaints Full.
                    self.planner = PresentPlanner::new();
                }
                Ok(outcome)
            }
            Err(err) => Err(self.fallback_capability_denied(err)),
        }
    }

    /// 当探测失败或运行时 `VK_OHOS_SURFACE` 呈现失败时记录退级原因并降级到 CPU 拷贝路径。
    ///
    /// 相同 `(active_path, reason)` 的重复回退仅输出一次 stderr 日志;每次调用都会重置
    /// [`PresentPlanner`],确保首帧 `NativeWindowCpu` 恢复渲染不会被错误 `Skip`。
    pub fn fallback_to_cpu(&mut self, reason: impl Into<String>) {
        let reason = reason.into();
        if self.active_path != Some(OhosPresentPath::NativeWindowCpu)
            || self.last_vulkan_error.as_deref() != Some(reason.as_str())
        {
            log_cpu_fallback("fallback to NativeWindowCpu", &reason);
        }
        self.last_vulkan_error = Some(reason);
        self.active_path = Some(OhosPresentPath::NativeWindowCpu);
        // Reset planner so the first NativeWindowCpu recovery frame repaints Full instead of Skip.
        self.planner = PresentPlanner::new();
    }

    fn fallback_capability_denied(&mut self, err: FormaError) -> FormaError {
        match err {
            FormaError::CapabilityDenied { extension, reason } => {
                self.fallback_to_cpu(reason.clone());
                FormaError::CapabilityDenied { extension, reason }
            }
            other => {
                let reason = other.to_string();
                self.fallback_to_cpu(reason.clone());
                FormaError::CapabilityDenied {
                    extension: "platform.harmonyos".to_owned(),
                    reason,
                }
            }
        }
    }
}

const MAX_FOLD_CREASES: usize = 16;

fn normalize_signed_zero(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

fn validate_and_canonicalize_crease_rect(r: Rect) -> Result<Option<Rect>, FormaError> {
    if !r.x.is_finite() || !r.y.is_finite() || !r.width.is_finite() || !r.height.is_finite() {
        return Err(invalid_stage(
            "HarmonyFoldPosture crease_rect 含非有限浮点分量",
        ));
    }
    if r.width < 0.0 || r.height < 0.0 {
        return Err(invalid_stage("HarmonyFoldPosture crease_rect 宽高不可为负"));
    }
    if r.width == 0.0 || r.height == 0.0 {
        return Ok(None);
    }
    Ok(Some(Rect {
        x: normalize_signed_zero(r.x),
        y: normalize_signed_zero(r.y),
        width: normalize_signed_zero(r.width),
        height: normalize_signed_zero(r.height),
    }))
}

/// HarmonyOS foldable display posture supporting zero, one, or multiple creases
/// (e.g., dual-fold / tri-fold `display.FoldCreaseRegion.creaseRects`, `SPEC-V6-03-R1`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HarmonyFoldPosture {
    /// Whether the active display exposes foldable creases.
    pub is_foldable: bool,
    /// Current fold state.
    pub state: FoldState,
    /// Ordered non-zero-area crease/hinge rectangles in logical display coordinates.
    pub crease_rects: Vec<Rect>,
}

impl HarmonyFoldPosture {
    /// Construct and validate a multi-crease posture, filtering zero-area rects and preserving order.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if any rect has non-finite or negative dimensions,
    /// or if more than [`MAX_FOLD_CREASES`] creases are supplied.
    pub fn new(
        is_foldable: bool,
        state: FoldState,
        crease_rects: Vec<Rect>,
    ) -> Result<Self, FormaError> {
        if crease_rects.len() > MAX_FOLD_CREASES {
            return Err(invalid_stage(format!(
                "HarmonyFoldPosture crease_rects 数量越界({})",
                crease_rects.len()
            )));
        }
        let mut normalized = Vec::with_capacity(crease_rects.len());
        for r in crease_rects {
            if let Some(clean) = validate_and_canonicalize_crease_rect(r)? {
                normalized.push(clean);
            }
        }
        Ok(Self {
            is_foldable,
            state,
            crease_rects: normalized,
        })
    }

    /// Validate all stored crease rectangles in-place.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if any rect is non-finite or has negative size.
    pub fn validate(&self) -> Result<(), FormaError> {
        if self.crease_rects.len() > MAX_FOLD_CREASES {
            return Err(invalid_stage(format!(
                "HarmonyFoldPosture crease_rects 数量越界({})",
                self.crease_rects.len()
            )));
        }
        for &r in &self.crease_rects {
            let _ = validate_and_canonicalize_crease_rect(r)?;
        }
        Ok(())
    }

    /// Return the primary (first) crease rectangle for single-hinge consumers.
    #[must_use]
    pub fn primary_hinge_rect(&self) -> Option<Rect> {
        self.crease_rects.first().copied()
    }

    /// Convert to the microkernel's single-hinge [`FoldPosture`], preserving primary crease parity.
    #[must_use]
    pub fn to_kernel_posture(&self) -> FoldPosture {
        FoldPosture {
            is_foldable: self.is_foldable,
            state: self.state,
            hinge_rect: self.primary_hinge_rect(),
        }
        .canonicalized()
    }
}

/// Parse a JSON array of HarmonyOS crease rectangles (`[{"left"|"x":..,"top"|"y":..,"width":..,"height":..}, ...]`).
///
/// Validates finite coordinates and non-negative sizes, filters zero-area entries, and preserves order.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] on malformed JSON, unknown fields, non-finite numbers,
/// negative dimensions, or exceeding [`MAX_FOLD_CREASES`].
pub fn parse_fold_creases_json(json: &str) -> Result<Vec<Rect>, FormaError> {
    let trimmed = json.trim();
    let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return Err(invalid_stage("fold creases payload must be a JSON array"));
    };
    let inner = inner.trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    let mut rects = Vec::new();
    let mut rest = inner;
    loop {
        rest = rest.trim_start();
        if !rest.starts_with('{') {
            return Err(invalid_stage("fold crease entry must be a JSON object"));
        }
        let Some(end_brace) = rest.find('}') else {
            return Err(invalid_stage("unclosed fold crease JSON object"));
        };
        let obj = &rest[1..end_brace];
        let rect = parse_fold_crease_object(obj)?;
        if rects.len() >= MAX_FOLD_CREASES {
            return Err(invalid_stage("fold creases array exceeds max entries"));
        }
        if let Some(clean) = validate_and_canonicalize_crease_rect(rect)? {
            rects.push(clean);
        }
        rest = rest[end_brace + 1..].trim_start();
        if rest.is_empty() {
            break;
        }
        let Some(after_comma) = rest.strip_prefix(',') else {
            return Err(invalid_stage("expected ',' between fold crease objects"));
        };
        rest = after_comma;
        if rest.trim().is_empty() {
            return Err(invalid_stage("trailing comma in fold creases array"));
        }
    }
    Ok(rects)
}

fn parse_fold_crease_object(inner: &str) -> Result<Rect, FormaError> {
    let mut x = 0.0_f32;
    let mut y = 0.0_f32;
    let mut width = 0.0_f32;
    let mut height = 0.0_f32;
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return Ok(Rect {
            x,
            y,
            width,
            height,
        });
    }
    if trimmed.starts_with(',') || trimmed.ends_with(',') {
        return Err(invalid_stage("fold crease JSON object has stray comma"));
    }
    for pair in trimmed.split(',') {
        let pair = pair.trim();
        let Some((raw_k, raw_v)) = pair.split_once(':') else {
            return Err(invalid_stage("invalid fold crease JSON field"));
        };
        let key = raw_k
            .trim()
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .ok_or_else(|| invalid_stage("fold crease JSON key must be quoted"))?;
        let val = raw_v
            .trim()
            .parse::<f32>()
            .map_err(|_| invalid_stage(format!("invalid fold crease number for '{key}'")))?;
        if !val.is_finite() {
            return Err(invalid_stage(format!(
                "non-finite fold crease number for '{key}'"
            )));
        }
        match key {
            "x" | "left" => x = val,
            "y" | "top" => y = val,
            "width" => width = val,
            "height" => height = val,
            _ => return Err(invalid_stage(format!("unknown fold crease key: {key}"))),
        }
    }
    Ok(Rect {
        x,
        y,
        width,
        height,
    })
}

fn log_cpu_fallback(prefix: &str, reason: &str) {
    let _ = writeln!(std::io::stderr(), "[forma-ohos] {prefix}: {reason}");
}

fn validate_surface_size(width: u32, height: u32) -> Result<(), FormaError> {
    if width == 0 || height == 0 {
        return Err(invalid_stage(format!(
            "SurfaceHolder 尺寸必须为正({width}x{height})"
        )));
    }
    Ok(())
}

/// Single HarmonyOS multi-touch contact point (`SPEC-V6-03-R2`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OhosTouchPoint {
    /// Unique finger/pointer contact identifier.
    pub pointer_id: u32,
    /// X coordinate in logical/render space.
    pub x: f32,
    /// Y coordinate in logical/render space.
    pub y: f32,
    /// Contact pressure normalized/clamped to `0.0..=1.0`.
    pub pressure: f32,
    /// Touch phase (`0 = down`, `1 = move`, `2 = up`, `3 = cancel`).
    pub kind: u8,
}

impl OhosTouchPoint {
    /// Validate finite coordinates/pressure and `kind <= 3`, clamping `pressure` into `0.0..=1.0`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if coordinates/pressure are non-finite or `kind > 3`.
    pub fn sanitized(self) -> Result<Self, FormaError> {
        if !self.x.is_finite() || !self.y.is_finite() || !self.pressure.is_finite() {
            return Err(invalid_stage(format!(
                "OHOS touch point has non-finite values: id={} ({}, {}) p={}",
                self.pointer_id, self.x, self.y, self.pressure
            )));
        }
        if self.kind > 3 {
            return Err(invalid_stage(format!(
                "OHOS touch point has invalid kind={}",
                self.kind
            )));
        }
        Ok(Self {
            pointer_id: self.pointer_id,
            x: self.x,
            y: self.y,
            pressure: self.pressure.clamp(0.0, 1.0),
            kind: self.kind,
        })
    }
}

/// HarmonyOS two-axis wheel/scroll event (`SPEC-V6-03-R2`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OhosAxisEvent {
    /// Horizontal axis delta.
    pub delta_x: f32,
    /// Vertical axis delta.
    pub delta_y: f32,
}

/// HarmonyOS pointer hover state transition (`SPEC-V6-03-R2`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OhosHoverEvent {
    /// `true` when pointer enters hover, `false` when it exits.
    pub is_hover: bool,
    /// Pointer X coordinate.
    pub x: f32,
    /// Pointer Y coordinate.
    pub y: f32,
}

/// Bounded pure-safe input queue shared across `HarmonyosSurface` and host tests (`SPEC-V6-03-R2`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OhosInputQueue {
    touch_batches: Vec<(u64, Vec<OhosTouchPoint>)>,
    axis_events: Vec<(u64, OhosAxisEvent)>,
    hover_events: Vec<(u64, OhosHoverEvent)>,
}

const MAX_OHOS_INPUT_QUEUE_LEN: usize = 256;

fn push_fifo_bounded<T>(queue: &mut Vec<T>, item: T) {
    if queue.len() >= MAX_OHOS_INPUT_QUEUE_LEN {
        let overflow = queue.len() + 1 - MAX_OHOS_INPUT_QUEUE_LEN;
        queue.drain(..overflow);
    }
    queue.push(item);
}

impl OhosInputQueue {
    /// Create an empty input queue.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            touch_batches: Vec::new(),
            axis_events: Vec::new(),
            hover_events: Vec::new(),
        }
    }

    /// Validate and enqueue a multi-touch batch (`1..=MAX_TOUCH_POINTS`), returning sanitized points.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `points` is empty, exceeds
    /// [`forma_kernel::MAX_TOUCH_POINTS`], or contains invalid/non-finite entries.
    pub fn push_touch_batch(
        &mut self,
        window_id: u64,
        points: &[OhosTouchPoint],
    ) -> Result<Vec<OhosTouchPoint>, FormaError> {
        if points.is_empty() || points.len() > forma_kernel::MAX_TOUCH_POINTS {
            return Err(invalid_stage(format!(
                "OHOS touch batch len={} out of range 1..={}",
                points.len(),
                forma_kernel::MAX_TOUCH_POINTS
            )));
        }
        let mut clean = Vec::with_capacity(points.len());
        for &pt in points {
            clean.push(pt.sanitized()?);
        }
        push_fifo_bounded(&mut self.touch_batches, (window_id, clean.clone()));
        Ok(clean)
    }

    /// Enqueue a finite two-axis scroll event; non-finite deltas are dropped safely.
    pub fn push_axis(&mut self, window_id: u64, delta_x: f32, delta_y: f32) -> bool {
        if !delta_x.is_finite() || !delta_y.is_finite() {
            return false;
        }
        push_fifo_bounded(
            &mut self.axis_events,
            (window_id, OhosAxisEvent { delta_x, delta_y }),
        );
        true
    }

    /// Enqueue a finite hover transition event; non-finite coordinates are dropped safely.
    pub fn push_hover(&mut self, window_id: u64, is_hover: bool, x: f32, y: f32) -> bool {
        if !x.is_finite() || !y.is_finite() {
            return false;
        }
        push_fifo_bounded(
            &mut self.hover_events,
            (window_id, OhosHoverEvent { is_hover, x, y }),
        );
        true
    }

    /// Drain queued multi-touch batches.
    pub fn take_touch_batches(&mut self) -> Vec<(u64, Vec<OhosTouchPoint>)> {
        std::mem::take(&mut self.touch_batches)
    }

    /// Drain queued axis events.
    pub fn take_axis_events(&mut self) -> Vec<(u64, OhosAxisEvent)> {
        std::mem::take(&mut self.axis_events)
    }

    /// Drain queued hover events.
    pub fn take_hover_events(&mut self) -> Vec<(u64, OhosHoverEvent)> {
        std::mem::take(&mut self.hover_events)
    }
}

fn invalid_stage(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn harmonyos_surface_falls_back_to_cpu_when_vulkan_unavailable() {
        let mut adapter = HarmonySurfaceAdapter::new();
        assert_eq!(
            adapter.holder().state(),
            HarmonySurfaceHolderState::Detached
        );
        assert!(!adapter.holder().can_present());

        // Vulkan probe error must degrade smoothly to NativeWindowCpu without failing surface creation.
        let path = adapter
            .on_surface_created_with_probe(1080, 2400, 0xCAFE, |_ptr| {
                Err(FormaError::InvalidOperation {
                    reason: "VK_OHOS_SURFACE missing".to_owned(),
                })
            })
            .unwrap();
        assert_eq!(path, OhosPresentPath::NativeWindowCpu);
        assert_eq!(
            adapter.active_present_path(),
            Some(OhosPresentPath::NativeWindowCpu)
        );
        assert!(
            adapter
                .last_vulkan_error()
                .unwrap()
                .contains("VK_OHOS_SURFACE missing")
        );
        assert_eq!(
            adapter.holder().state(),
            HarmonySurfaceHolderState::Created {
                width: 1080,
                height: 2400
            }
        );
        // Created but not Shown -> skip present.
        assert_eq!(
            adapter.plan_present((1080, 2400), &[]),
            PresentDecision::Skip
        );

        adapter.on_surface_shown().unwrap();
        assert!(adapter.holder().can_present());
        assert_eq!(
            adapter.plan_present((1080, 2400), &[]),
            PresentDecision::Full
        );
        assert_eq!(
            adapter.plan_present((1080, 2400), &[]),
            PresentDecision::Skip
        );

        adapter.on_surface_resized(2400, 1080).unwrap();
        assert_eq!(adapter.holder().surface_size(), Some((2400, 1080)));
        assert_eq!(
            adapter.plan_present((2400, 1080), &[]),
            PresentDecision::Full
        );

        adapter.on_surface_hidden().unwrap();
        assert!(!adapter.holder().can_present());
        assert_eq!(
            adapter.plan_present((2400, 1080), &[]),
            PresentDecision::Skip
        );

        adapter.on_surface_destroyed();
        assert_eq!(
            adapter.holder().state(),
            HarmonySurfaceHolderState::Destroyed
        );
        assert_eq!(adapter.active_present_path(), None);
        assert_eq!(adapter.holder().native_window_ptr(), None);
        assert!(adapter.on_surface_shown().is_err());
        assert!(adapter.on_surface_created(800, 600, 0xBEEF, false).is_err());
    }

    #[test]
    fn harmonyos_surface_selects_vulkan_when_probe_succeeds() {
        let mut adapter = HarmonySurfaceAdapter::new();
        let path = adapter
            .on_surface_created_with_probe(1920, 1080, 0x1234, |_| Ok(()))
            .unwrap();
        assert_eq!(path, OhosPresentPath::VulkanDirect);
        assert!(adapter.last_vulkan_error().is_none());

        adapter.fallback_to_cpu("VK_ERROR_SURFACE_LOST_KHR");
        assert_eq!(
            adapter.active_present_path(),
            Some(OhosPresentPath::NativeWindowCpu)
        );
        assert!(
            adapter
                .last_vulkan_error()
                .unwrap()
                .contains("SURFACE_LOST")
        );
    }

    #[test]
    fn scene_direct_dispatches_when_probe_succeeds_without_cpu_fallback() {
        let mut adapter = HarmonySurfaceAdapter::new();
        adapter
            .on_surface_created_with_probe(1080, 2400, 0x1234, |_| Ok(()))
            .unwrap();
        adapter.on_surface_shown().unwrap();

        let mut probe_calls = 0usize;
        let mut present_calls = 0usize;
        let outcome = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &[],
                |ptr| {
                    assert_eq!(ptr, 0x1234);
                    probe_calls += 1;
                    Ok(())
                },
                |ptr, decision| {
                    assert_eq!(ptr, 0x1234);
                    assert_eq!(*decision, PresentDecision::Full);
                    present_calls += 1;
                    Ok(PresentOutcome::PresentedFull)
                },
            )
            .unwrap();
        assert_eq!(outcome, PresentOutcome::PresentedFull);
        assert_eq!(probe_calls, 1);
        assert_eq!(present_calls, 1);
        assert_eq!(
            adapter.active_present_path(),
            Some(OhosPresentPath::VulkanDirect)
        );
        assert!(adapter.last_vulkan_error().is_none());

        // Same viewport with empty damage skips without calling presenter again.
        let skipped = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &[],
                |_| {
                    probe_calls += 1;
                    Ok(())
                },
                |_, _| {
                    present_calls += 1;
                    Ok(PresentOutcome::PresentedFull)
                },
            )
            .unwrap();
        assert_eq!(skipped, PresentOutcome::SkippedStatic);
        assert_eq!(present_calls, 1);
        assert_eq!(
            adapter.active_present_path(),
            Some(OhosPresentPath::VulkanDirect)
        );
        assert!(adapter.last_vulkan_error().is_none());

        let damage = [Rect {
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 80.0,
        }];
        let partial = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &damage,
                |_| {
                    probe_calls += 1;
                    Ok(())
                },
                |_, decision| {
                    assert!(
                        matches!(decision, PresentDecision::Partial(rects) if rects.len() == 1)
                    );
                    present_calls += 1;
                    Ok(PresentOutcome::PresentedPartial { rects: 1 })
                },
            )
            .unwrap();
        assert_eq!(partial, PresentOutcome::PresentedPartial { rects: 1 });
        assert_eq!(present_calls, 2);
        assert_eq!(probe_calls, 3);
    }

    #[test]
    fn scene_direct_transient_skip_resets_planner_for_next_static_frame() {
        let mut adapter = HarmonySurfaceAdapter::new();
        adapter
            .on_surface_created_with_probe(1080, 2400, 0x1234, |_| Ok(()))
            .unwrap();
        adapter.on_surface_shown().unwrap();

        // 1. Initial Full frame experiences transient Occluded/Timeout (`SkippedStatic`).
        let first = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &[],
                |_| Ok(()),
                |_, decision| {
                    assert_eq!(*decision, PresentDecision::Full);
                    Ok(PresentOutcome::SkippedStatic)
                },
            )
            .unwrap();
        assert_eq!(first, PresentOutcome::SkippedStatic);
        assert_eq!(
            adapter.active_present_path(),
            Some(OhosPresentPath::VulkanDirect)
        );
        assert!(adapter.last_vulkan_error().is_none());

        // 2. Subsequent static frame (`damage: &[]`) must re-request Full instead of starving on Skip.
        let mut recovery_calls = 0usize;
        let recovered = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &[],
                |_| Ok(()),
                |_, decision| {
                    assert_eq!(*decision, PresentDecision::Full);
                    recovery_calls += 1;
                    Ok(PresentOutcome::PresentedFull)
                },
            )
            .unwrap();
        assert_eq!(recovered, PresentOutcome::PresentedFull);
        assert_eq!(recovery_calls, 1);

        // 3. Partial damage frame transiently skipped must also force Full on the next static frame.
        let damage = [Rect {
            x: 8.0,
            y: 8.0,
            width: 32.0,
            height: 32.0,
        }];
        let skipped_partial = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &damage,
                |_| Ok(()),
                |_, decision| {
                    assert!(matches!(decision, PresentDecision::Partial(_)));
                    Ok(PresentOutcome::SkippedStatic)
                },
            )
            .unwrap();
        assert_eq!(skipped_partial, PresentOutcome::SkippedStatic);

        let recovered_after_partial = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &[],
                |_| Ok(()),
                |_, decision| {
                    assert_eq!(*decision, PresentDecision::Full);
                    Ok(PresentOutcome::PresentedFull)
                },
            )
            .unwrap();
        assert_eq!(recovered_after_partial, PresentOutcome::PresentedFull);
    }

    #[test]
    fn validate_ohos_font_registration_rejects_corrupt_sfnt_and_ttc_bounds() {
        let minimal_sfnt = *b"\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
        assert!(super::validate_ohos_font_registration(0, &minimal_sfnt).is_err());
        assert!(super::validate_ohos_font_registration(1, &[]).is_err());
        assert!(super::validate_ohos_font_registration(1, &[1, 2, 3, 4]).is_err());
        // Truncated SFNT claiming 1 table entry in 12 bytes must be rejected.
        let truncated_sfnt = *b"\x00\x01\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00";
        assert!(super::validate_ohos_font_registration(1, &truncated_sfnt).is_err());
        assert!(super::validate_ohos_font_registration(1, &minimal_sfnt).is_ok());
    }

    #[test]
    fn scene_direct_probe_unavailable_falls_back_to_cpu_with_reason() {
        let mut adapter = HarmonySurfaceAdapter::new();
        adapter
            .on_surface_created_with_probe(1080, 2400, 0x1234, |_| Ok(()))
            .unwrap();
        adapter.on_surface_shown().unwrap();

        let mut present_calls = 0usize;
        let err = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &[],
                |_| {
                    Err(FormaError::InvalidOperation {
                        reason: "libvulkan.so unavailable".to_owned(),
                    })
                },
                |_, _| {
                    present_calls += 1;
                    Ok(PresentOutcome::PresentedFull)
                },
            )
            .unwrap_err();
        assert!(matches!(
            err,
            FormaError::CapabilityDenied { ref extension, ref reason }
                if extension == "platform.harmonyos" && reason.contains("libvulkan.so unavailable")
        ));
        assert_eq!(present_calls, 0);
        assert_eq!(
            adapter.active_present_path(),
            Some(OhosPresentPath::NativeWindowCpu)
        );
        assert!(
            adapter
                .last_vulkan_error()
                .unwrap()
                .contains("libvulkan.so unavailable")
        );
        // Planner must not be poisoned by the failed SceneDirect attempt.
        assert_eq!(
            adapter.plan_present((1080, 2400), &[]),
            PresentDecision::Full
        );

        // Once latched on NativeWindowCpu, subsequent SceneDirect frames deny without re-probing.
        let mut probe_calls = 0usize;
        let err2 = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &[],
                |_| {
                    probe_calls += 1;
                    Ok(())
                },
                |_, _| {
                    present_calls += 1;
                    Ok(PresentOutcome::PresentedFull)
                },
            )
            .unwrap_err();
        assert!(matches!(
            err2,
            FormaError::CapabilityDenied { ref extension, ref reason }
                if extension == "platform.harmonyos" && reason.contains("libvulkan.so unavailable")
        ));
        assert_eq!(probe_calls, 0);
        assert_eq!(present_calls, 0);
    }

    #[test]
    fn scene_direct_context_loss_falls_back_and_resets_planner() {
        let mut adapter = HarmonySurfaceAdapter::new();
        adapter
            .on_surface_created_with_probe(1080, 2400, 0x1234, |_| Ok(()))
            .unwrap();
        adapter.on_surface_shown().unwrap();

        let first = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &[],
                |_| Ok(()),
                |_, _| Ok(PresentOutcome::PresentedFull),
            )
            .unwrap();
        assert_eq!(first, PresentOutcome::PresentedFull);

        let damage = [Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        }];
        let err = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &damage,
                |_| Ok(()),
                |_, _| {
                    Err(FormaError::InvalidOperation {
                        reason: "VK_ERROR_SURFACE_LOST_KHR".to_owned(),
                    })
                },
            )
            .unwrap_err();
        assert!(matches!(
            err,
            FormaError::CapabilityDenied { ref extension, ref reason }
                if extension == "platform.harmonyos" && reason.contains("VK_ERROR_SURFACE_LOST_KHR")
        ));
        assert_eq!(
            adapter.active_present_path(),
            Some(OhosPresentPath::NativeWindowCpu)
        );
        assert!(
            adapter
                .last_vulkan_error()
                .unwrap()
                .contains("VK_ERROR_SURFACE_LOST_KHR")
        );
        assert_eq!(
            adapter.plan_present((1080, 2400), &[]),
            PresentDecision::Full
        );
    }

    #[test]
    fn scene_direct_passes_through_capability_denied_without_double_wrapping() {
        let mut adapter = HarmonySurfaceAdapter::new();
        adapter
            .on_surface_created_with_probe(1080, 2400, 0x1234, |_| Ok(()))
            .unwrap();
        adapter.on_surface_shown().unwrap();

        let err = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &[],
                |_| Ok(()),
                |_, _| {
                    Err(FormaError::CapabilityDenied {
                        extension: "platform.harmonyos.vulkan".to_owned(),
                        reason: "PENDING-HARDWARE-OHOS".to_owned(),
                    })
                },
            )
            .unwrap_err();
        assert_eq!(
            err,
            FormaError::CapabilityDenied {
                extension: "platform.harmonyos.vulkan".to_owned(),
                reason: "PENDING-HARDWARE-OHOS".to_owned(),
            }
        );
        assert_eq!(
            adapter.active_present_path(),
            Some(OhosPresentPath::NativeWindowCpu)
        );
        assert_eq!(
            adapter.last_vulkan_error().as_deref(),
            Some("PENDING-HARDWARE-OHOS")
        );
        assert_eq!(
            adapter.plan_present((1080, 2400), &[]),
            PresentDecision::Full
        );
    }

    #[test]
    fn scene_direct_skips_hidden_and_rejects_invalid_geometry_without_fallback() {
        let mut adapter = HarmonySurfaceAdapter::new();
        adapter
            .on_surface_created_with_probe(1080, 2400, 0x1234, |_| Ok(()))
            .unwrap();

        let mut probe_calls = 0usize;
        let mut present_calls = 0usize;
        // Created (not Shown) must skip without touching probe or presenter.
        let skipped = adapter
            .dispatch_scene_direct_with(
                0x1234,
                (1080, 2400),
                &[],
                |_| {
                    probe_calls += 1;
                    Ok(())
                },
                |_, _| {
                    present_calls += 1;
                    Ok(PresentOutcome::PresentedFull)
                },
            )
            .unwrap();
        assert_eq!(skipped, PresentOutcome::SkippedStatic);
        assert_eq!(probe_calls, 0);
        assert_eq!(present_calls, 0);
        assert_eq!(
            adapter.active_present_path(),
            Some(OhosPresentPath::VulkanDirect)
        );

        adapter.on_surface_shown().unwrap();
        assert!(matches!(
            adapter.dispatch_scene_direct_with(
                0,
                (1080, 2400),
                &[],
                |_| {
                    probe_calls += 1;
                    Ok(())
                },
                |_, _| Ok(PresentOutcome::PresentedFull),
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            adapter.dispatch_scene_direct_with(
                0x1234,
                (0, 100),
                &[],
                |_| {
                    probe_calls += 1;
                    Ok(())
                },
                |_, _| Ok(PresentOutcome::PresentedFull),
            ),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(probe_calls, 0);
        assert_eq!(
            adapter.active_present_path(),
            Some(OhosPresentPath::VulkanDirect)
        );
    }

    #[test]
    fn avoid_area_merges_max_insets_and_rejects_invalid_values() {
        let mut area = HarmonyAvoidArea::new();
        area.set_area(
            HarmonyAvoidAreaType::System,
            HarmonySafeInsets {
                top: 32.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            },
        )
        .unwrap();
        area.set_area(
            HarmonyAvoidAreaType::Cutout,
            HarmonySafeInsets {
                top: 44.0,
                right: 0.0,
                bottom: 0.0,
                left: 12.0,
            },
        )
        .unwrap();
        area.set_area(
            HarmonyAvoidAreaType::Ime,
            HarmonySafeInsets {
                top: 0.0,
                right: 0.0,
                bottom: 280.0,
                left: 0.0,
            },
        )
        .unwrap();
        assert_eq!(
            area.merged_insets(),
            HarmonySafeInsets {
                top: 44.0,
                right: 0.0,
                bottom: 280.0,
                left: 12.0,
            }
        );
        assert!(
            area.set_area(
                HarmonyAvoidAreaType::Ime,
                HarmonySafeInsets {
                    top: -1.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                },
            )
            .is_err()
        );
        area.clear_area(HarmonyAvoidAreaType::Ime);
        assert_eq!(area.merged_insets().bottom, 0.0);
    }

    #[test]
    fn fold_posture_preserves_multiple_crease_rects() {
        let r1 = Rect {
            x: 360.0,
            y: 0.0,
            width: 24.0,
            height: 2200.0,
        };
        let r2 = Rect {
            x: 744.0,
            y: 0.0,
            width: 24.0,
            height: 2200.0,
        };
        let zero_area = Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 100.0,
        };
        let posture = HarmonyFoldPosture::new(
            true,
            forma_kernel::FoldState::HalfOpened,
            vec![r1, zero_area, r2],
        )
        .unwrap();
        assert_eq!(posture.crease_rects, vec![r1, r2]);
        assert_eq!(posture.primary_hinge_rect(), Some(r1));
        assert_eq!(
            posture.to_kernel_posture(),
            forma_kernel::FoldPosture {
                is_foldable: true,
                state: forma_kernel::FoldState::HalfOpened,
                hinge_rect: Some(r1),
            }
        );

        let parsed = parse_fold_creases_json(
            r#"[{"left":360,"top":0,"width":24,"height":2200},{"x":744,"y":-0.0,"width":24,"height":2200}]"#,
        )
        .unwrap();
        assert_eq!(parsed, vec![r1, r2]);

        assert!(
            HarmonyFoldPosture::new(
                true,
                forma_kernel::FoldState::Flat,
                vec![Rect {
                    x: 0.0,
                    y: 0.0,
                    width: -1.0,
                    height: 10.0,
                }],
            )
            .is_err()
        );
        assert!(
            HarmonyFoldPosture::new(
                true,
                forma_kernel::FoldState::Flat,
                vec![Rect {
                    x: f32::NAN,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                }],
            )
            .is_err()
        );
    }
}
