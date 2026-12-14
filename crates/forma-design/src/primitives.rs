//! 四族语义原语目录(platform-dlp §3.2 第一支柱)。
//!
//! 每个原语同时声明:视觉槽位契约类别(族)、AX 角色、焦点策略与交互性;
//! 具体皮肤由 DLP 的 Component 令牌绑定,M1 不落像素。

use forma_kernel::Role;

/// 语义原语四大族(§3.2)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Family {
    /// 导航与拓扑:应用骨架、分栏、目的地集合、命令面。
    NavigationAndTopology,
    /// 层级与浮层:模态、锚定浮层、瞬态反馈。
    LayeringAndOverlays,
    /// 交互与表单:触发器、动作组、选择、输入、集合视图。
    InteractionAndForms,
    /// 表面材质:Surface(role)。
    SurfaceMaterials,
}

impl Family {
    /// 四族全集(测试与 DLP 校验遍历用)。
    pub const ALL: [Family; 4] = [
        Family::NavigationAndTopology,
        Family::LayeringAndOverlays,
        Family::InteractionAndForms,
        Family::SurfaceMaterials,
    ];
}

/// 表面角色(§3.2 第四族);材质配方由 DLP 与轴 4 算力/无障碍策略解析。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum SurfaceRole {
    /// 主画布/内容底。
    Canvas,
    /// 抬升内容面(卡片、对话框面)。
    Elevated,
    /// 窗口框架/工具栏等 chrome 面。
    Chrome,
    /// 浮层(菜单、popover)面。
    Transient,
    /// 阻断遮罩面。
    Scrim,
}

impl SurfaceRole {
    /// 全部表面角色。
    pub const ALL: [SurfaceRole; 5] = [
        SurfaceRole::Canvas,
        SurfaceRole::Elevated,
        SurfaceRole::Chrome,
        SurfaceRole::Transient,
        SurfaceRole::Scrim,
    ];
}

/// 材质降级阶梯(§3.3:`Full → Balanced → Solid → HighContrast`)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum MaterialTier {
    /// 全特效(OS 合成器材质/全特效着色器)。
    Full,
    /// 低开销模糊/轻采色。
    Balanced,
    /// 节能/失焦纯色。
    Solid,
    /// 高对比实色 + 强制描边。
    HighContrast,
}

impl MaterialTier {
    /// 单步降级;`HighContrast` 已是终点,保持不变。
    pub fn degrade(self) -> Self {
        match self {
            MaterialTier::Full => MaterialTier::Balanced,
            MaterialTier::Balanced => MaterialTier::Solid,
            MaterialTier::Solid | MaterialTier::HighContrast => MaterialTier::HighContrast,
        }
    }

    /// 是否处于阶梯最低端。
    pub fn is_lowest(self) -> bool {
        self == MaterialTier::HighContrast
    }
}

/// 表面材质原语参数(role + 当前生效材质档;档位由 DLP 与轴 4 下发)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct SurfaceSpec {
    /// 表面功能角色。
    pub role: SurfaceRole,
    /// 当前生效的材质档。
    pub tier: MaterialTier,
}

/// 动作意图(ActionTrigger;§3.2 第三族)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum TriggerIntent {
    /// 主行动(默认强调色)。
    Primary,
    /// 次行动。
    Secondary,
    /// 破坏性行动(需对话确认;EI-07 与 HITL 协同)。
    Destructive,
    /// 弱化行动。
    Subtle,
    /// 幽灵行动(无底色)。
    Ghost,
}

/// 选择模式(SelectionControl)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum SelectionMode {
    /// 单选(已选项再点不取消,M3 语义)。
    Single,
    /// 多选(逐项切换)。
    Multiple,
}

/// 焦点策略(§3.2 每个原语的键盘焦点契约)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum FocusPolicy {
    /// 可聚焦叶子交互节点(roving tabindex 的候选项)。
    Focusable,
    /// 可聚焦容器(对话框/浮层;含焦点陷阱)。
    FocusableGroup,
    /// 不可聚焦(纯布局/表面)。
    NotFocusable,
}

/// 十五个语义原语种类(§3.2;`Surface` 携带角色参数)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum PrimitiveKind {
    /// 应用顶级结构容器。
    AppScaffold,
    /// 主从分栏拓扑。
    SplitNavigation,
    /// 一级目的地集合(3–8 项)。
    DestinationSet,
    /// 顶层命令集。
    CommandSurface,
    /// 阻断式任务/确认容器。
    ModalPresentation,
    /// 锚定触发源的非模态浮层。
    AnchoredOverlay,
    /// 非阻断即时反馈(可带 Undo)。
    TransientFeedback,
    /// 可执行操作触发器。
    ActionTrigger,
    /// 关联动作组。
    ActionBar,
    /// 主动作 + 下拉扩展动作。
    SplitAction,
    /// 布尔/单选/多选选择。
    SelectionControl(SelectionMode),
    /// 分段选择(单选组)。
    SegmentedSelection,
    /// 单行输入。
    TextField,
    /// 多行富文本输入。
    RichEditor,
    /// 虚拟化列表/网格/分组设置列表。
    CollectionView,
    /// 表面材质(角色参数,§3.2 第四族)。
    Surface(SurfaceRole),
}

impl PrimitiveKind {
    /// 全部变体(声明序;载荷变体取代表值,E5 目录对拍用)。
    pub const ALL: [PrimitiveKind; 16] = [
        PrimitiveKind::AppScaffold,
        PrimitiveKind::SplitNavigation,
        PrimitiveKind::DestinationSet,
        PrimitiveKind::CommandSurface,
        PrimitiveKind::ModalPresentation,
        PrimitiveKind::AnchoredOverlay,
        PrimitiveKind::TransientFeedback,
        PrimitiveKind::ActionTrigger,
        PrimitiveKind::ActionBar,
        PrimitiveKind::SplitAction,
        PrimitiveKind::SelectionControl(SelectionMode::Single),
        PrimitiveKind::SegmentedSelection,
        PrimitiveKind::TextField,
        PrimitiveKind::RichEditor,
        PrimitiveKind::CollectionView,
        PrimitiveKind::Surface(SurfaceRole::Canvas),
    ];

    /// 所属原语族。
    pub fn family(self) -> Family {
        match self {
            PrimitiveKind::AppScaffold
            | PrimitiveKind::SplitNavigation
            | PrimitiveKind::DestinationSet
            | PrimitiveKind::CommandSurface => Family::NavigationAndTopology,
            PrimitiveKind::ModalPresentation
            | PrimitiveKind::AnchoredOverlay
            | PrimitiveKind::TransientFeedback => Family::LayeringAndOverlays,
            PrimitiveKind::ActionTrigger
            | PrimitiveKind::ActionBar
            | PrimitiveKind::SplitAction
            | PrimitiveKind::SelectionControl(_)
            | PrimitiveKind::SegmentedSelection
            | PrimitiveKind::TextField
            | PrimitiveKind::RichEditor
            | PrimitiveKind::CollectionView => Family::InteractionAndForms,
            PrimitiveKind::Surface(_) => Family::SurfaceMaterials,
        }
    }

    /// 内核 AX 角色(14 变体闭集;原语语义到无障碍语义的固定投影)。
    pub fn ax_role(self) -> Role {
        match self {
            PrimitiveKind::ActionTrigger
            | PrimitiveKind::ActionBar
            | PrimitiveKind::SplitAction => Role::Button,
            PrimitiveKind::SelectionControl(SelectionMode::Single) => Role::Radio,
            PrimitiveKind::SelectionControl(SelectionMode::Multiple) => Role::Checkbox,
            PrimitiveKind::SegmentedSelection => Role::Radio,
            PrimitiveKind::TextField | PrimitiveKind::RichEditor => Role::TextInput,
            PrimitiveKind::DestinationSet | PrimitiveKind::CommandSurface => Role::Navigation,
            PrimitiveKind::ModalPresentation => Role::Dialog,
            PrimitiveKind::CollectionView => Role::List,
            PrimitiveKind::TransientFeedback
            | PrimitiveKind::AnchoredOverlay
            | PrimitiveKind::AppScaffold
            | PrimitiveKind::SplitNavigation
            | PrimitiveKind::Surface(_) => Role::Generic,
        }
    }

    /// 是否交互角色(P2 相位校验强制 Role + 非空 AccessibleName 的范围)。
    pub fn is_interactive(self) -> bool {
        self.ax_role().is_interactive()
    }

    /// 焦点策略。
    pub fn focus_policy(self) -> FocusPolicy {
        match self {
            PrimitiveKind::ActionTrigger
            | PrimitiveKind::ActionBar
            | PrimitiveKind::SplitAction
            | PrimitiveKind::SelectionControl(_)
            | PrimitiveKind::SegmentedSelection
            | PrimitiveKind::TextField
            | PrimitiveKind::RichEditor
            | PrimitiveKind::CollectionView => FocusPolicy::Focusable,
            PrimitiveKind::ModalPresentation | PrimitiveKind::AnchoredOverlay => {
                FocusPolicy::FocusableGroup
            }
            PrimitiveKind::AppScaffold
            | PrimitiveKind::SplitNavigation
            | PrimitiveKind::DestinationSet
            | PrimitiveKind::CommandSurface
            | PrimitiveKind::TransientFeedback
            | PrimitiveKind::Surface(_) => FocusPolicy::NotFocusable,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn every_family_has_at_least_one_primitive() {
        let kinds = [
            PrimitiveKind::AppScaffold,
            PrimitiveKind::ModalPresentation,
            PrimitiveKind::ActionTrigger,
            PrimitiveKind::Surface(SurfaceRole::Canvas),
        ];
        for family in Family::ALL {
            assert!(kinds.iter().any(|k| k.family() == family));
        }
    }

    #[test]
    fn interactive_kinds_map_to_interactive_ax_roles() {
        for kind in [
            PrimitiveKind::ActionTrigger,
            PrimitiveKind::SelectionControl(SelectionMode::Single),
            PrimitiveKind::SelectionControl(SelectionMode::Multiple),
            PrimitiveKind::SegmentedSelection,
            PrimitiveKind::TextField,
            PrimitiveKind::RichEditor,
        ] {
            assert!(kind.is_interactive(), "{kind:?}");
            assert_ne!(kind.focus_policy(), FocusPolicy::NotFocusable);
        }
    }

    #[test]
    fn surface_and_scaffold_are_not_focusable() {
        assert_eq!(
            PrimitiveKind::Surface(SurfaceRole::Canvas).focus_policy(),
            FocusPolicy::NotFocusable
        );
        assert_eq!(
            PrimitiveKind::AppScaffold.focus_policy(),
            FocusPolicy::NotFocusable
        );
        assert_eq!(
            PrimitiveKind::ModalPresentation.focus_policy(),
            FocusPolicy::FocusableGroup
        );
    }

    #[test]
    fn material_tier_degrades_stepwise_to_high_contrast() {
        assert_eq!(MaterialTier::Full.degrade(), MaterialTier::Balanced);
        assert_eq!(MaterialTier::Balanced.degrade(), MaterialTier::Solid);
        assert_eq!(MaterialTier::Solid.degrade(), MaterialTier::HighContrast);
        assert_eq!(
            MaterialTier::HighContrast.degrade(),
            MaterialTier::HighContrast
        );
        assert!(MaterialTier::HighContrast.is_lowest());
    }
}
