//! 四族语义原语目录(platform-dlp §3.2 第一支柱)。
//!
//! 每个原语同时声明:视觉槽位契约类别(族)、AX 角色、焦点策略与交互性;
//! 具体皮肤由 DLP 的 Component 令牌绑定,M1 不落像素。

use forma_kernel::Role;

pub use forma_kernel::SurfaceRole;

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

/// 选择模式(SelectionControl; 仍由 `PrimitiveKind::SelectionControl` 载荷及 `forma-rust-dsl` 匹配保留)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum SelectionMode {
    /// 单选(已选项再点不取消,M3 语义)。
    Single,
    /// 多选(逐项切换)。
    Multiple,
}

/// 十六个语义原语种类(§3.2;`Surface` 携带角色参数)。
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

    /// 内核 AX 角色(27 变体闭集,ADR-021;原语语义到无障碍语义的固定投影)。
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
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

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
        }
        assert!(!PrimitiveKind::Surface(SurfaceRole::Canvas).is_interactive());
        assert!(!PrimitiveKind::AppScaffold.is_interactive());
    }
}
