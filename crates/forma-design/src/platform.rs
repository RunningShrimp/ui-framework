//! 平台轴词汇与八端解剖表(验收计划 §8.2 E1;platform-dlp §4.1 轴 3)。
//!
//! [`Platform`] 是宿主显式上报的运行端身份(§1.1 八端取值域);[`Platform::profile`]
//! 返回该端静态解剖绑定(DLP 基包/按钮序/主修饰键/滚动物理/焦点环/窗口装饰/
//! 材质窗口底板);导航形态还依赖轴 1 宽度档与轴 2 输入模态,由
//! [`Platform::navigation_mode`] 裁决。差异全部收口在数据面,业务层不出现端特判。

use crate::dlp::{Anatomy, ButtonOrder, FocusKind, PrimaryModifier, ScrollPhysics};
use crate::environment::{NavigationMode, WindowSizeClass};
use forma_kernel::NativeBackdrop;

/// 运行端身份(§1.1 八端取值域;§4.1 轴 3 `host_platform`)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum Platform {
    /// macOS 27(§5:HIG Liquid Glass、侧栏+工具栏、`Cmd`、苹果弹簧)。
    #[default]
    MacOS,
    /// Windows 11(§5:Fluent 2、Mica/Acrylic 底板、NavigationView、双层焦点环、`Ctrl`)。
    Windows,
    /// Linux GNOME(§5:Libadwaita 扁平层级、AdwNavigationView/HeaderBar)。
    LinuxGnome,
    /// 鸿蒙 PC / 2in1(§5:自由多窗、沉浸标题栏、右上三键避让)。
    HarmonyPc,
    /// iOS 27(§5:HIG 材质、TabView、弹簧物理、安全区避让)。
    Ios,
    /// Android 16/17(§5:M3 Expressive、NavigationRail/BottomBar、48dp 热区)。
    Android,
    /// 鸿蒙移动(§5:沉浸光感材质、一多 15 格断点、三折叠 HdsTabs)。
    HarmonyMobile,
    /// Web(§5:Adaptive Web 响应式、平台无关排版与焦点环)。
    Web,
}

/// 窗口装饰惯例(§3.3 第 4 维避让侧;§3.4 窗口框架委托 OS 壳层)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum WindowDecoration {
    /// 系统交通灯,布局须避让左上(macOS)。
    TrafficLeading,
    /// 系统标题栏/窗口三键,布局须避让右上(Win32/GNOME HeaderBar/鸿蒙 PC)。
    NativeTrailing,
    /// 无窗口控制装饰(移动全屏/Web 浏览器壳)。
    None,
}

/// 平台解剖表(§3.3 第 4/5 维 + §3.4 在八端的落地取值;验收计划 §8.2 E1)。
///
/// 取值是端级惯例的**数据面**;E6 探针(`forma verify --platform`)与壳层据此对拍。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct PlatformProfile {
    /// 平台基包 id。E2 收窄:八端全部绑定官方专属包(验收计划 §7 E2;
    /// `dlp-cjk` 与 `dlp-android-m3e` 为既有附加包)。`dlp-default` 保留为
    /// 未登记平台的兜底。E1 暂映射「除 Android 外全挂通用包」就此作废。
    pub dlp_id: &'static str,
    /// 对话框按钮序/主修饰键/滚动越界物理(§3.3 第 4 维)。
    pub anatomy: Anatomy,
    /// 焦点环绘制方式(§3.3 第 5 维;线宽/偏移随激活 DLP 包)。
    pub focus_kind: FocusKind,
    /// 窗口装饰与布局避让侧(§3.4)。
    pub window_decoration: WindowDecoration,
    /// 材质窗口底板惯用值(§3.4;各端真实材质配方由 E2 的 DLP 包携带)。
    pub backdrop: NativeBackdrop,
}

impl Platform {
    /// 返回该端解剖表(§5 八端矩阵的可探针取值)。
    ///
    /// 非视觉分歧(按钮序/修饰键/滚动物理/焦点环/装饰/底板)全部在此表落档;
    /// 视觉令牌与真实材质配方归 DLP 包(E2 已补齐官方八包)。
    #[must_use]
    pub const fn profile(self) -> PlatformProfile {
        match self {
            // §5 macOS 27:侧栏+工具栏;Cmd;苹果弹簧;NSVisualEffectView 玻璃。
            Self::MacOS => PlatformProfile {
                dlp_id: "dlp-apple-hig",
                anatomy: Anatomy {
                    button_order: ButtonOrder::PrimaryTrailing,
                    primary_modifier: PrimaryModifier::Cmd,
                    scroll_physics: ScrollPhysics::RubberBand,
                },
                focus_kind: FocusKind::Glow,
                window_decoration: WindowDecoration::TrafficLeading,
                backdrop: NativeBackdrop::Acrylic,
            },
            // §5 Windows 11:NavigationView;Ctrl;Mica/Acrylic 底板;双层焦点环。
            Self::Windows => PlatformProfile {
                dlp_id: "dlp-windows-fluent2",
                anatomy: Anatomy {
                    button_order: ButtonOrder::PrimaryTrailing,
                    primary_modifier: PrimaryModifier::Ctrl,
                    scroll_physics: ScrollPhysics::Clamp,
                },
                focus_kind: FocusKind::DoubleRing,
                window_decoration: WindowDecoration::NativeTrailing,
                backdrop: NativeBackdrop::Mica,
            },
            // §5 Linux GNOME:AdwNavigationView/HeaderBar;实线聚焦框;扁平无底板。
            Self::LinuxGnome => PlatformProfile {
                dlp_id: "dlp-gnome-adwaita",
                anatomy: Anatomy {
                    button_order: ButtonOrder::PrimaryTrailing,
                    primary_modifier: PrimaryModifier::Ctrl,
                    scroll_physics: ScrollPhysics::Clamp,
                },
                focus_kind: FocusKind::Ring,
                window_decoration: WindowDecoration::NativeTrailing,
                backdrop: NativeBackdrop::None,
            },
            // §5 鸿蒙 PC:右上三键避让;沉浸光感玻璃;实线聚焦框。
            Self::HarmonyPc => PlatformProfile {
                dlp_id: "dlp-harmonyos-pc",
                anatomy: Anatomy {
                    button_order: ButtonOrder::PrimaryTrailing,
                    primary_modifier: PrimaryModifier::Ctrl,
                    scroll_physics: ScrollPhysics::Clamp,
                },
                focus_kind: FocusKind::Ring,
                window_decoration: WindowDecoration::NativeTrailing,
                backdrop: NativeBackdrop::Acrylic,
            },
            // §5 iOS 27:TabView;Cmd(妙控键盘);弹簧;无窗口装饰;HIG 玻璃。
            Self::Ios => PlatformProfile {
                dlp_id: "dlp-apple-hig",
                anatomy: Anatomy {
                    button_order: ButtonOrder::PrimaryTrailing,
                    primary_modifier: PrimaryModifier::Cmd,
                    scroll_physics: ScrollPhysics::RubberBand,
                },
                focus_kind: FocusKind::Glow,
                window_decoration: WindowDecoration::None,
                backdrop: NativeBackdrop::Acrylic,
            },
            // §5 Android:NavigationRail/BottomBar;M3 焦点样式跟随 m3e 包(现编码
            // DoubleRing,E2 落专属包时可经 ADR 评估独立实框变体);EdgeGlow;无装饰。
            Self::Android => PlatformProfile {
                dlp_id: "dlp-android-m3e",
                anatomy: Anatomy {
                    button_order: ButtonOrder::PrimaryTrailing,
                    primary_modifier: PrimaryModifier::Ctrl,
                    scroll_physics: ScrollPhysics::EdgeGlow,
                },
                focus_kind: FocusKind::DoubleRing,
                window_decoration: WindowDecoration::None,
                backdrop: NativeBackdrop::None,
            },
            // §5 鸿蒙移动:HdsTabs;实线聚焦框;沉浸光感玻璃;无装饰。
            Self::HarmonyMobile => PlatformProfile {
                dlp_id: "dlp-harmonyos-mobile",
                anatomy: Anatomy {
                    button_order: ButtonOrder::PrimaryTrailing,
                    primary_modifier: PrimaryModifier::Ctrl,
                    scroll_physics: ScrollPhysics::Clamp,
                },
                focus_kind: FocusKind::Ring,
                window_decoration: WindowDecoration::None,
                backdrop: NativeBackdrop::Acrylic,
            },
            // §5 Web:响应式;平台无关排版与焦点环;浏览器壳接管装饰;无底板。
            Self::Web => PlatformProfile {
                dlp_id: "dlp-web-adaptive",
                anatomy: Anatomy {
                    button_order: ButtonOrder::PrimaryTrailing,
                    primary_modifier: PrimaryModifier::Ctrl,
                    scroll_physics: ScrollPhysics::Clamp,
                },
                focus_kind: FocusKind::Ring,
                window_decoration: WindowDecoration::None,
                backdrop: NativeBackdrop::None,
            },
        }
    }

    /// 导航形态裁决 = f(平台, 宽度档, 输入模态)。
    ///
    /// 依据:§4.1 轴 1 决策矩阵「DestinationSet 在底栏/Rail/侧栏间切换」,轴 2/轴 3
    /// 参与;验收计划 K2(导航不得只看宽度)。桌面四端保持既有宽度阶梯;手持端
    /// 小中屏用底部标签(HIG TabView / M3 NavigationBar / HdsTabs),展开档升侧栏;
    /// Android 遵 M3 阶梯(紧凑底栏→中屏 Rail→展开抽屉);Web 跟随桌面阶梯,
    /// 触屏窄窗改底部标签。
    #[must_use]
    pub const fn navigation_mode(
        self,
        size_class: WindowSizeClass,
        coarse: bool,
    ) -> NavigationMode {
        use WindowSizeClass as W;
        match (self, size_class) {
            (Self::Ios | Self::HarmonyMobile, W::Compact | W::Medium) => NavigationMode::BottomTabs,
            (Self::Ios | Self::HarmonyMobile, _) => NavigationMode::Sidebar,
            (Self::Android, W::Compact) => NavigationMode::BottomTabs,
            (Self::Android, W::Medium) => NavigationMode::Rail,
            (Self::Android, _) => NavigationMode::Sidebar,
            (Self::Web, W::Compact | W::Medium) if coarse => NavigationMode::BottomTabs,
            (_, W::Compact | W::Medium) => NavigationMode::Collapsed,
            (_, W::Expanded) => NavigationMode::Rail,
            (_, _) => NavigationMode::Sidebar,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn gnome_profile_binds_adwaita_idiom() {
        let p = Platform::LinuxGnome.profile();
        assert_eq!(p.dlp_id, "dlp-gnome-adwaita");
        assert_eq!(p.focus_kind, FocusKind::Ring);
        assert_eq!(p.window_decoration, WindowDecoration::NativeTrailing);
        assert_eq!(p.backdrop, NativeBackdrop::None);
        assert_eq!(p.anatomy.scroll_physics, ScrollPhysics::Clamp);
    }

    #[test]
    fn profile_dlp_ids_resolve_in_pack_registry() {
        let all = [
            Platform::MacOS,
            Platform::Windows,
            Platform::LinuxGnome,
            Platform::HarmonyPc,
            Platform::Ios,
            Platform::Android,
            Platform::HarmonyMobile,
            Platform::Web,
        ];
        for p in all {
            let profile = p.profile();
            assert!(
                crate::dlp::pack(profile.dlp_id).is_some(),
                "平台基包必须可在注册表解析:{p:?} -> {}",
                profile.dlp_id
            );
        }
    }

    #[test]
    fn profiles_bind_official_platform_packs() {
        // 验收计划 §7 E2:八端基包收窄为官方专属包(E1 暂映射 dlp-default
        // 仅保留为未登记平台兜底)。E2 前本测试先红(7 端仍挂 dlp-default)。
        let cases = [
            (Platform::MacOS, "dlp-apple-hig"),
            (Platform::Windows, "dlp-windows-fluent2"),
            (Platform::LinuxGnome, "dlp-gnome-adwaita"),
            (Platform::HarmonyPc, "dlp-harmonyos-pc"),
            (Platform::Ios, "dlp-apple-hig"),
            (Platform::Android, "dlp-android-m3e"),
            (Platform::HarmonyMobile, "dlp-harmonyos-mobile"),
            (Platform::Web, "dlp-web-adaptive"),
        ];
        for (platform, dlp) in cases {
            assert_eq!(platform.profile().dlp_id, dlp, "{platform:?}");
        }
    }
}
