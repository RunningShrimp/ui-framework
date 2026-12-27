//! 多分辨率响应式原语(`no_std + alloc`,零外依)。
//!
//! 复用 [`crate::environment`] 的 [`WindowSizeClass`]、[`SafeAreaInsets`] 与
//! [`NavigationMode`],提供高度/朝向/宽高比/容器查询档位、像素对齐、
//! 流式缩放([`FluidScale`])与移动优先的 [`ResponsiveValue`]。

use crate::environment::{NavigationMode, SafeAreaInsets, WindowSizeClass};
use crate::math::{floor_f32, round_f32};

#[inline]
fn finite_non_neg(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}

#[inline]
fn safe_scale(s: f32) -> f32 {
    if s.is_finite() && s > 0.0 { s } else { 1.0 }
}

#[inline]
fn non_neg_to_u32(v: f32) -> u32 {
    if !v.is_finite() || v <= 0.0 {
        0
    } else if v >= u32::MAX as f32 {
        u32::MAX
    } else {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        {
            v as u32
        }
    }
}

/// 视口高度档位(识别手机横屏等矮屏场景)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum HeightSizeClass {
    /// 矮屏(`< 480 dp`)。
    Short,
    /// 标准高度(`480..=899 dp`)。
    Standard,
    /// 高屏(`>= 900 dp`)。
    Tall,
}

impl HeightSizeClass {
    /// 按视口高度(dp)分类。
    #[must_use]
    pub fn from_height(height_dp: f32) -> Self {
        if height_dp >= 900.0 {
            Self::Tall
        } else if height_dp >= 480.0 {
            Self::Standard
        } else {
            Self::Short
        }
    }
}

/// 视口朝向。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Orientation {
    /// 竖屏(`height > width`)。
    Portrait,
    /// 横屏(`width > height`)。
    Landscape,
    /// 正方形(`width == height`)。
    Square,
}

impl Orientation {
    /// 按视口宽高(dp)分类。
    #[must_use]
    pub fn from_dimensions(width_dp: f32, height_dp: f32) -> Self {
        let (w, h) = (finite_non_neg(width_dp), finite_non_neg(height_dp));
        if h > w {
            Self::Portrait
        } else if w > h {
            Self::Landscape
        } else {
            Self::Square
        }
    }
}

/// 视口宽高比分类。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum AspectCategory {
    /// 超宽屏(`w / h >= 2.0`)。
    Ultrawide,
    /// 宽屏(`1.45 <= w / h < 2.0`)。
    Widescreen,
    /// 标准比例(`1.1 <= w / h < 1.45`)。
    Standard,
    /// 近似正方形(`0.9 <= w / h < 1.1`)。
    CompactSquare,
    /// 竖屏比例(`w / h < 0.9`)。
    Portrait,
}

impl AspectCategory {
    /// 按视口宽高(dp)计算宽高比分类。
    #[must_use]
    pub fn from_dimensions(width_dp: f32, height_dp: f32) -> Self {
        let (w, h) = (finite_non_neg(width_dp), finite_non_neg(height_dp));
        if h == 0.0 {
            return Self::CompactSquare;
        }
        match w / h {
            r if r >= 2.0 => Self::Ultrawide,
            r if r >= 1.45 => Self::Widescreen,
            r if r >= 1.1 => Self::Standard,
            r if r >= 0.9 => Self::CompactSquare,
            _ => Self::Portrait,
        }
    }
}

/// 容器级查询宽度档位(对应 CSS Container Queries)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum ContainerSizeClass {
    /// 超窄容器(`< 320 dp`)。
    Xs,
    /// 窄容器(`320..=599 dp`)。
    Sm,
    /// 中容器(`600..=839 dp`)。
    Md,
    /// 宽容器(`840..=1199 dp`)。
    Lg,
    /// 超宽容器(`>= 1200 dp`)。
    Xl,
}

impl ContainerSizeClass {
    /// 按容器宽度(dp)分类。
    #[must_use]
    pub fn from_width(width_dp: f32) -> Self {
        match finite_non_neg(width_dp) {
            w if w >= 1200.0 => Self::Xl,
            w if w >= 840.0 => Self::Lg,
            w if w >= 600.0 => Self::Md,
            w if w >= 320.0 => Self::Sm,
            _ => Self::Xs,
        }
    }
}

/// 视口几何与缩放度量快照(复用 [`SafeAreaInsets`])。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ViewportMetrics {
    /// 逻辑宽度(dp)。
    pub width_dp: f32,
    /// 逻辑高度(dp)。
    pub height_dp: f32,
    /// 设备像素比(非正/非有限回退 `1.0`)。
    pub scale_factor: f32,
    /// 安全区避让边距(dp)。
    pub safe_area: SafeAreaInsets,
}

impl ViewportMetrics {
    /// 创建视口度量快照(负/非有限宽高归零;非法缩放率回退 `1.0`)。
    #[must_use]
    pub fn new(width_dp: f32, height_dp: f32, scale_factor: f32) -> Self {
        Self {
            width_dp: finite_non_neg(width_dp),
            height_dp: finite_non_neg(height_dp),
            scale_factor: safe_scale(scale_factor),
            safe_area: SafeAreaInsets::zero(),
        }
    }

    /// 附加安全区边距(各边负/非有限值归零)。
    #[must_use]
    pub fn with_safe_area(mut self, safe_area: SafeAreaInsets) -> Self {
        self.safe_area = SafeAreaInsets {
            top: finite_non_neg(safe_area.top),
            right: finite_non_neg(safe_area.right),
            bottom: finite_non_neg(safe_area.bottom),
            left: finite_non_neg(safe_area.left),
        };
        self
    }

    /// 宽度档位([`WindowSizeClass`])。
    #[must_use]
    pub fn size_class(&self) -> WindowSizeClass {
        WindowSizeClass::from_width(non_neg_to_u32(floor_f32(finite_non_neg(self.width_dp))))
    }

    /// 高度档位([`HeightSizeClass`])。
    #[must_use]
    pub fn height_class(&self) -> HeightSizeClass {
        HeightSizeClass::from_height(self.height_dp)
    }

    /// 视口朝向([`Orientation`])。
    #[must_use]
    pub fn orientation(&self) -> Orientation {
        Orientation::from_dimensions(self.width_dp, self.height_dp)
    }

    /// 视口宽高比分类([`AspectCategory`])。
    #[must_use]
    pub fn aspect_category(&self) -> AspectCategory {
        AspectCategory::from_dimensions(self.width_dp, self.height_dp)
    }

    /// 扣除左右安全区后的可用宽度(dp,下限 `0.0`)。
    #[must_use]
    pub fn effective_width_dp(&self) -> f32 {
        (self.width_dp - self.safe_area.left - self.safe_area.right).max(0.0)
    }

    /// 扣除上下安全区后的可用高度(dp,下限 `0.0`)。
    #[must_use]
    pub fn effective_height_dp(&self) -> f32 {
        (self.height_dp - self.safe_area.top - self.safe_area.bottom).max(0.0)
    }

    /// 换算后的物理像素尺寸 `(width_px, height_px)`。
    #[must_use]
    pub fn physical_size_px(&self) -> (u32, u32) {
        let s = safe_scale(self.scale_factor);
        (
            non_neg_to_u32(round_f32(finite_non_neg(self.width_dp) * s)),
            non_neg_to_u32(round_f32(finite_non_neg(self.height_dp) * s)),
        )
    }

    /// 将 dp 值对齐到最近物理像素边界(防止 1.25×/1.5×/2×/3× HiDPI 发虚)。
    #[must_use]
    pub fn snap_dp(&self, dp: f32) -> f32 {
        if !dp.is_finite() {
            return 0.0;
        }
        let s = safe_scale(self.scale_factor);
        round_f32(dp * s) / s
    }

    /// 推荐卡片列数:`Compact->1`、`Medium->2`、`Expanded->3`、`Large->3`、`XLarge->4`。
    #[must_use]
    pub fn recommended_columns(&self) -> usize {
        match self.size_class() {
            WindowSizeClass::Compact => 1,
            WindowSizeClass::Medium => 2,
            WindowSizeClass::Expanded | WindowSizeClass::Large => 3,
            WindowSizeClass::XLarge => 4,
        }
    }

    /// 推荐网格间距(dp,`8..=24` 流式缩放并像素对齐)。
    #[must_use]
    pub fn recommended_gutter_dp(&self) -> f32 {
        self.snap_dp(FluidScale::new(8.0, 24.0, 360.0, 1600.0).eval(self.width_dp))
    }

    /// 推荐页面外边距(dp,`12..=32` 流式缩放并像素对齐)。
    #[must_use]
    pub fn recommended_margin_dp(&self) -> f32 {
        self.snap_dp(FluidScale::new(12.0, 32.0, 360.0, 1600.0).eval(self.width_dp))
    }

    /// 推荐导航形态:`Compact->BottomTabs`;`Medium` 或宽屏矮高`->Rail`;其余`->Sidebar`。
    #[must_use]
    pub fn navigation_mode(&self) -> NavigationMode {
        match self.size_class() {
            WindowSizeClass::Compact => NavigationMode::BottomTabs,
            WindowSizeClass::Medium => NavigationMode::Rail,
            _ if self.height_class() == HeightSizeClass::Short => NavigationMode::Rail,
            _ => NavigationMode::Sidebar,
        }
    }
}

/// 类 CSS `clamp()` 线性流式缩放区间。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FluidScale {
    /// 最小值。
    pub min_val: f32,
    /// 最大值。
    pub max_val: f32,
    /// 起始宽度(dp)。
    pub min_width_dp: f32,
    /// 终止宽度(dp)。
    pub max_width_dp: f32,
}

impl FluidScale {
    /// 创建流式缩放定义。
    #[must_use]
    pub const fn new(min_val: f32, max_val: f32, min_width_dp: f32, max_width_dp: f32) -> Self {
        Self {
            min_val,
            max_val,
            min_width_dp,
            max_width_dp,
        }
    }

    /// 计算给定宽度(dp)下的插值;退化区间或 `NaN` 回退至 `min_val`。
    #[must_use]
    pub fn eval(&self, width_dp: f32) -> f32 {
        if !self.min_val.is_finite() {
            return 0.0;
        }
        if !self.max_val.is_finite()
            || !width_dp.is_finite()
            || !self.min_width_dp.is_finite()
            || !self.max_width_dp.is_finite()
            || self.max_width_dp <= self.min_width_dp
        {
            return self.min_val;
        }
        let t = ((width_dp - self.min_width_dp) / (self.max_width_dp - self.min_width_dp))
            .clamp(0.0, 1.0);
        self.min_val + (self.max_val - self.min_val) * t
    }
}

/// 移动优先的响应式值表(向较小档位确定性级联回退)。
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ResponsiveValue<T: Copy> {
    compact: T,
    medium: Option<T>,
    expanded: Option<T>,
    large: Option<T>,
    xlarge: Option<T>,
}

impl<T: Copy> ResponsiveValue<T> {
    /// 所有档位共用同一基准值。
    #[must_use]
    pub const fn uniform(value: T) -> Self {
        Self {
            compact: value,
            medium: None,
            expanded: None,
            large: None,
            xlarge: None,
        }
    }
    /// 覆盖 `Compact` 档位值。
    #[must_use]
    pub const fn compact(mut self, value: T) -> Self {
        self.compact = value;
        self
    }
    /// 覆盖 `Medium` 档位值。
    #[must_use]
    pub const fn medium(mut self, value: T) -> Self {
        self.medium = Some(value);
        self
    }
    /// 覆盖 `Expanded` 档位值。
    #[must_use]
    pub const fn expanded(mut self, value: T) -> Self {
        self.expanded = Some(value);
        self
    }
    /// 覆盖 `Large` 档位值。
    #[must_use]
    pub const fn large(mut self, value: T) -> Self {
        self.large = Some(value);
        self
    }
    /// 覆盖 `XLarge` 档位值。
    #[must_use]
    pub const fn xlarge(mut self, value: T) -> Self {
        self.xlarge = Some(value);
        self
    }

    /// 按窗口宽度档位执行移动优先的向下回退解析。
    #[must_use]
    pub fn resolve(&self, class: WindowSizeClass) -> T {
        let chain = [self.medium, self.expanded, self.large, self.xlarge];
        let upto = match class {
            WindowSizeClass::Compact => 0,
            WindowSizeClass::Medium => 1,
            WindowSizeClass::Expanded => 2,
            WindowSizeClass::Large => 3,
            WindowSizeClass::XLarge => 4,
        };
        chain[..upto]
            .iter()
            .rev()
            .find_map(|v| *v)
            .unwrap_or(self.compact)
    }

    /// 按容器宽度档位解析(`Xs`/`Sm`→`Compact`,`Md`→`Medium`,`Lg`→`Expanded`,`Xl`→`Large`)。
    #[must_use]
    pub fn resolve_container(&self, class: ContainerSizeClass) -> T {
        let w = match class {
            ContainerSizeClass::Xs | ContainerSizeClass::Sm => WindowSizeClass::Compact,
            ContainerSizeClass::Md => WindowSizeClass::Medium,
            ContainerSizeClass::Lg => WindowSizeClass::Expanded,
            ContainerSizeClass::Xl => WindowSizeClass::Large,
        };
        self.resolve(w)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn breakpoints_and_profiles() {
        use ContainerSizeClass as C;
        use HeightSizeClass as H;
        let (h_cases, w_cases) = (
            [
                (479.9, H::Short),
                (480.0, H::Standard),
                (900.0, H::Tall),
                (f32::NAN, H::Short),
            ],
            [
                (319.9, C::Xs),
                (320.0, C::Sm),
                (600.0, C::Md),
                (840.0, C::Lg),
                (1200.0, C::Xl),
            ],
        );
        for (h, e) in h_cases {
            assert_eq!(H::from_height(h), e);
        }
        for (w, e) in w_cases {
            assert_eq!(C::from_width(w), e);
        }

        let mobile = ViewportMetrics::new(390.0, 844.0, 3.0).with_safe_area(SafeAreaInsets {
            top: 54.0,
            right: 0.0,
            bottom: 34.0,
            left: 0.0,
        });
        assert_eq!(mobile.navigation_mode(), NavigationMode::BottomTabs);
        assert_eq!(mobile.orientation(), Orientation::Portrait);
        assert_eq!(mobile.aspect_category(), AspectCategory::Portrait);
        assert_eq!(mobile.physical_size_px(), (1170, 2532));
        assert!((mobile.effective_height_dp() - 756.0).abs() < f32::EPSILON);

        let land = ViewportMetrics::new(844.0, 390.0, 3.0);
        assert_eq!(
            (land.navigation_mode(), land.height_class()),
            (NavigationMode::Rail, H::Short)
        );
        let tab = ViewportMetrics::new(1024.0, 768.0, 2.0);
        assert_eq!(
            (
                tab.navigation_mode(),
                tab.aspect_category(),
                tab.recommended_columns()
            ),
            (NavigationMode::Sidebar, AspectCategory::Standard, 3)
        );
        let desk = ViewportMetrics::new(1440.0, 900.0, 2.0);
        assert_eq!(
            (desk.aspect_category(), desk.navigation_mode()),
            (AspectCategory::Widescreen, NavigationMode::Sidebar)
        );
        let uw = ViewportMetrics::new(2560.0, 1080.0, 1.5);
        assert_eq!(
            (uw.aspect_category(), uw.recommended_columns()),
            (AspectCategory::Ultrawide, 4)
        );
        let fold = ViewportMetrics::new(768.0, 768.0, 2.0);
        assert_eq!(
            (
                fold.orientation(),
                fold.aspect_category(),
                fold.navigation_mode()
            ),
            (
                Orientation::Square,
                AspectCategory::CompactSquare,
                NavigationMode::Rail
            )
        );
    }

    #[test]
    fn snap_fluid_and_cascade() {
        for (scale, inp, exp) in [
            (1.0, 1.4, 1.0),
            (1.25, 1.0, 0.8),
            (1.5, 1.0, 4.0 / 3.0),
            (2.0, 1.3, 1.5),
            (3.0, 0.5, 2.0 / 3.0),
        ] {
            assert!((ViewportMetrics::new(800.0, 600.0, scale).snap_dp(inp) - exp).abs() < 1e-5);
        }
        let bad = ViewportMetrics::new(-5.0, f32::NAN, 0.0);
        assert_eq!((bad.width_dp, bad.scale_factor), (0.0, 1.0));
        assert_eq!(bad.snap_dp(f32::INFINITY), 0.0);

        let s = FluidScale::new(12.0, 28.0, 400.0, 1200.0);
        assert!((s.eval(200.0) - 12.0).abs() < 1e-5);
        assert!((s.eval(800.0) - 20.0).abs() < 1e-5);
        assert!((s.eval(1600.0) - 28.0).abs() < 1e-5);
        assert!((s.eval(f32::NAN) - 12.0).abs() < 1e-5);
        assert!((FluidScale::new(10.0, 30.0, 800.0, 800.0).eval(900.0) - 10.0).abs() < 1e-5);

        let cols = ResponsiveValue::uniform(1usize).medium(2).large(4);
        assert_eq!(cols.resolve(WindowSizeClass::Compact), 1);
        assert_eq!(cols.resolve(WindowSizeClass::Expanded), 2);
        assert_eq!(cols.resolve(WindowSizeClass::XLarge), 4);
        assert_eq!(cols.resolve_container(ContainerSizeClass::Sm), 1);
        assert_eq!(cols.resolve_container(ContainerSizeClass::Lg), 2);
        assert_eq!(cols.resolve_container(ContainerSizeClass::Xl), 4);
    }
}
