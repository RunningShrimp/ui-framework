//! Forma-Rust 前端 M1(core-engine §7.2 示例 B 的可运行同构子集)。
//!
//! 设计:`docs/design/PHASE-4-FORMA-RUST-M1-DETAILED-DESIGN.md`。
//! M1 范围:
//! - [`Scope`]:包装 kernel Push-Pull 反应图,`signal`/`computed`/`effect`
//!   (与 Forma-TS 的 `signal`/`computed`/`effect` 语义同构,API 形状不同);
//! - 声明式视图树:[`Element`](容器)/[`Text`](文本叶子)/[`Button`](快捷件);
//! - 一次性挂载:[`mount`] 写入 `NodeArena` + 样式表 + 叶子文本 + 底色,
//!   并返回语义登记表(宿主负责 AX 登记,前端不直接依赖 L6)。
//!
//! M2:增量更新([`update`],节点复用 + 形状变化整体替换)与事件回传
//! ([`bind`] 把行动名绑到点击;闭包经引擎 `tick_with_inputs` 派发)。
//! 设计:`docs/design/PHASE-4-FORMA-RUST-M2-DETAILED-DESIGN.md`。
//!
//! M5:列表键差量——[`Element`]/[`Text`]/[`Button`] 可带 `.key(...)`,
//! 两侧子项全部带唯一 key 时按 key 复用/回收/重排,否则退回索引语义。
//! 设计:`docs/design/PHASE-2-FORMA-RUST-M5-KEYED-LIST.md`。
#![forbid(unsafe_code)]

pub mod app;
pub mod context;
pub mod mount;
pub mod primitives;
pub mod scope;
pub mod view;
pub mod widgets;

pub use app::{MountedApp, TestApp};
pub use forma_runtime::{DiagnosticRange, DiagnosticSeverity, SyntaxTheme};
pub use mount::{
    ActionRef, AgentActionRef, Mounted, Semantic, active_drag_for_action, bind, mount,
    mount_with_style, sync_mounted, sync_overlays, sync_semantics, unmount, update,
    update_with_style,
};
pub use primitives::{
    ActionBar, AnchoredOverlay, AppScaffold, CollectionView, CommandSurface, DestinationSet,
    ModalPresentation, RichEditor, RowBuilder, SegmentedSelection, SplitAction, SplitNavigation,
    Toggle, TransientFeedback, catalog, catalog_role,
};
pub use scope::{Binding, MemoBinding, Scope};
pub use view::{
    AgentActionTool, Align, Button, Checkbox, Direction, EdgeInsets, Element, Input, Justify,
    OverlaySpec, Radio, RichSpan, Text, TextKind, View,
};
pub use widgets::{
    Accordion, AdaptiveShell, AlertBanner, Avatar, AvatarGroup, Badge, BadgeTone, BarChart,
    BottomNavItem, BottomNavigationBar, BottomSheet, Breadcrumb, CalendarEvent, CalendarView, Card,
    Carousel, Chip, CodeView, ColorPicker, Combobox, CommandItem, CommandPalette, ConfirmPopover,
    ContainerQueryBox, ContextMenu, DataTable, DatePicker, Divider, DockTab, DockTabs, DonutChart,
    DonutSegment, Drawer, DrawerSide, EmptyState, FileUploadDropzone, FilterBar,
    FloatingActionButton, FormField, Gauge, InlineEditableText, LevelMeter, LineChart, LineSeries,
    ListTile, LogEntry, LogLevel, LogViewer, MarkdownBlock, MarkdownView, MenuBar, MenuEntry,
    ModalDialog, NavigationHeader, NumberInput, OtpInput, Pagination, ParsedInline, Popover,
    ProgressBar, PullToRefresh, RangeSlider, Rating, RealtimeSparkline, ResponsiveGrid,
    SearchInput, SeekBar, SegmentedControl, Select, SheetDetent, ShortcutRecorder, Skeleton,
    SkeletonShape, Slider, Sparkline, SplitPane, StatusBar, StatusDot, Stepper, SwipeActionRow,
    SyntaxLang, Tabs, TagInput, ToastStack, ToolBar, ToolBarItem, Tooltip, TreeNode, TreeView,
    WaveformView, parse_inline_markdown, parse_markdown_blocks,
};

/// 常用导入(与 §7.2 `use forma_rust_dsl::prelude::*` 对应)。
pub mod prelude {
    pub use super::app::{MountedApp, TestApp};
    pub use super::primitives::{
        ActionBar, AnchoredOverlay, AppScaffold, CollectionView, CommandSurface, DestinationSet,
        ModalPresentation, RichEditor, SegmentedSelection, SplitAction, SplitNavigation, Toggle,
        TransientFeedback,
    };
    pub use super::widgets::{
        Accordion, AdaptiveShell, AlertBanner, Avatar, AvatarGroup, Badge, BadgeTone, BarChart,
        BottomNavItem, BottomNavigationBar, BottomSheet, Breadcrumb, CalendarEvent, CalendarView,
        Card, Carousel, Chip, CodeView, ColorPicker, Combobox, CommandItem, CommandPalette,
        ConfirmPopover, ContainerQueryBox, ContextMenu, DataTable, DatePicker, Divider, DockTab,
        DockTabs, DonutChart, DonutSegment, Drawer, DrawerSide, EmptyState, FileUploadDropzone,
        FilterBar, FloatingActionButton, FormField, Gauge, InlineEditableText, LevelMeter,
        LineChart, LineSeries, ListTile, LogEntry, LogLevel, LogViewer, MarkdownBlock,
        MarkdownView, MenuBar, MenuEntry, ModalDialog, NavigationHeader, NumberInput, OtpInput,
        Pagination, ParsedInline, Popover, ProgressBar, PullToRefresh, RangeSlider, Rating,
        RealtimeSparkline, ResponsiveGrid, SearchInput, SeekBar, SegmentedControl, Select,
        SheetDetent, ShortcutRecorder, Skeleton, SkeletonShape, Slider, Sparkline, SplitPane,
        StatusBar, StatusDot, Stepper, SwipeActionRow, SyntaxLang, Tabs, TagInput, ToastStack,
        ToolBar, ToolBarItem, Tooltip, TreeNode, TreeView, WaveformView, parse_inline_markdown,
        parse_markdown_blocks,
    };
    pub use super::{
        ActionRef, AgentActionRef, AgentActionTool, Binding, Button, Checkbox, DiagnosticRange,
        DiagnosticSeverity, Direction, EdgeInsets, Element, Input, MemoBinding, Mounted,
        OverlaySpec, Radio, RichSpan, Scope, Semantic, SyntaxTheme, Text, TextKind, View,
        active_drag_for_action, bind, mount, mount_with_style, sync_mounted, sync_overlays,
        sync_semantics, unmount, update, update_with_style,
    };
    pub use forma_kernel::{FormaError, RiskTier, Role};
    pub use forma_runtime::FrameEngine;
}
