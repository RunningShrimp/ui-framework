//! 鸿蒙 NEXT(Mobile & PC 2in1)表面生命周期、避让区与呈现回退状态机(零 `unsafe`,全平台可测)。
//!
//! 出处:`SPEC-V3-03-R1` / `SPEC-V3-03-R3` / `ADR-008`。
//! - [`HarmonySurfaceHolder`]: 驱动 `OH_ArkUI_SurfaceHolder` 生命周期状态迁移;
//! - [`HarmonyAvoidArea`] / [`HarmonySafeInsets`] / [`TitlebarAvoidRect`]: 系统栏、挖孔、
//!   软键盘、导航条与 PC `2in1` 标题栏避让区;
//! - [`HarmonySurfaceAdapter`]: 优先选择 [`OhosPresentPath::VulkanDirect`] (`VK_OHOS_SURFACE`),
//!   在 Vulkan 不可用或驱动报错时经 [`PresentPlanner::decide`] 自动回退
//!   [`OhosPresentPath::NativeWindowCpu`]。

use forma_kernel::{FormaError, Rect};
use forma_runtime::{PresentDecision, PresentPlanner};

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
                Ok(OhosPresentPath::VulkanDirect)
            }
            Err(err) => {
                self.last_vulkan_error = Some(err.to_string());
                self.active_path = Some(OhosPresentPath::NativeWindowCpu);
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

    /// 表面销毁并清理当前呈现路径。
    pub fn on_surface_destroyed(&mut self) {
        self.holder.on_destroyed();
        self.active_path = None;
    }

    /// 经 [`PresentPlanner::decide`] 决定本帧是否上屏及采用整帧/局部策略。
    pub fn plan_present(&mut self, viewport: (u32, u32), damage: &[Rect]) -> PresentDecision {
        if !self.holder.can_present() {
            return PresentDecision::Skip;
        }
        self.planner.decide(viewport, damage)
    }

    /// 当运行时 `VK_OHOS_SURFACE` 呈现失败时触发一次性降级到 CPU 拷贝路径。
    pub fn fallback_to_cpu(&mut self, reason: impl Into<String>) {
        self.last_vulkan_error = Some(reason.into());
        self.active_path = Some(OhosPresentPath::NativeWindowCpu);
    }
}

fn validate_surface_size(width: u32, height: u32) -> Result<(), FormaError> {
    if width == 0 || height == 0 {
        return Err(invalid_stage(format!(
            "SurfaceHolder 尺寸必须为正({width}x{height})"
        )));
    }
    Ok(())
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
}
