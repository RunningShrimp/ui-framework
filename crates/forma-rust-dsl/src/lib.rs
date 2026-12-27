//! Forma-Rust 声明式前端 v2(`SPEC-V2-02` / `ADR-024`)。
//!
//! - [`ViewContext`]:零借用生命周期响应式与回调上下文(`signal`/`memo`/`effect`/
//!   `env_get`/持久命令与动作注册表)。
//! - 声明式视图树:7 变体 [`View`] 枚举(唯一容器承载 [`View::Element`])、自由构造函数
//!   ([`column`]/[`row`]/[`stack`]/[`scroll`]/[`text`]/[`title`]/[`caption`]/[`button`]/
//!   [`input`]/[`checkbox`]/[`radio`])与正交 [`Modifier`] / [`ModifierExt`]。
//! - 统一挂载管线:[`mount`] / [`update`] / [`unmount`] 全部经由 `UiCommandExecutorV2`
//!   落地到 `FrameEngine`;[`MountedApp::mount`] 自动驱动回调清理、事件分发与增量更新。
#![forbid(unsafe_code)]

pub mod app;
pub mod context;
pub mod form;
pub mod mount;
pub mod primitives;
pub mod view;
pub mod widgets;

pub use app::{MountedApp, TestApp};
pub use context::{AgentActionMeta, Binding, MemoHandle, SignalHandle, ViewContext};
pub use form::{AsyncFieldValidator, FieldBinding, FormController, FormMeta};
pub use forma_runtime::{
    CallbackEvent, CallbackId, ColorSpecV2, CustomPaint, DiagnosticRange, DiagnosticSeverity,
    Insets, Modifier, ModifierOp, RadiusSpec, SizeSpec, SyntaxTheme, ViewModifier,
};
pub use mount::{
    ActionRef, AgentActionRef, GestureCallbackRef, Mounted, Semantic, active_drag_for_action, bind,
    mount, sync_mounted, sync_overlays, sync_semantics, unmount, update,
};
pub use primitives::{
    ActionBar, AnchoredOverlay, AppScaffold, CollectionView, CommandSurface, DestinationSet,
    ModalPresentation, RichEditor, RowBuilder, SegmentedSelection, SplitAction, SplitNavigation,
    Toggle, TransientFeedback, catalog, catalog_role,
};
pub use view::{
    AgentActionTool, Align, Button, Checkbox, Direction, EdgeInsets, Element, Input, IntoViews,
    Justify, ModifierExt, OverlaySpec, Radio, RichSpan, Text, TextKind, View, button, caption,
    checkbox, column, input, radio, row, scroll, stack, text, title,
};
pub use widgets::{
    Accordion, AdaptiveShell, AlertBanner, AutoForm, Avatar, AvatarGroup, Badge, BadgeTone,
    BarChart, BottomNavItem, BottomNavigationBar, BottomSheet, Breadcrumb, CalendarEvent,
    CalendarView, Card, Carousel, Chip, CodeView, ColorPicker, Combobox, CommandItem,
    CommandPalette, CompoundWidget, ConfirmPopover, ContainerQueryBox, ContextMenu, Controllable,
    DataTable, DatePicker, Divider, DockTab, DockTabs, DonutChart, DonutSegment, Drawer,
    DrawerSide, EmptyState, FileUploadDropzone, FilterBar, FloatingActionButton, FormField, Gauge,
    Icon, InlineEditableText, LevelMeter, LineChart, LineSeries, ListTile, LogEntry, LogLevel,
    LogViewer, MarkdownBlock, MarkdownView, MenuBar, MenuEntry, ModalDialog, NavigationHeader,
    NumberInput, OtpInput, Pagination, PaintHook, ParsedInline, PartOverride, Popover, PortalSpec,
    ProgressBar, PullToRefresh, RangeSlider, Rating, RealtimeSparkline, ResponsiveGrid,
    SearchInput, SeekBar, SegmentedControl, Select, SheetDetent, ShortcutRecorder, Skeleton,
    SkeletonShape, Slider, Slot, Sparkline, SplitPane, StatusBar, StatusDot, Stepper,
    SwipeActionRow, SyntaxLang, Tabs, TagInput, ToastStack, ToolBar, ToolBarItem, Tooltip,
    TreeNode, TreeView, WaveformView, parse_inline_markdown, parse_markdown_blocks,
};

/// 常用导入(与 `SPEC-V2-02` `use forma_rust_dsl::prelude::*` 对应)。
pub mod prelude {
    pub use super::app::{MountedApp, TestApp};
    pub use super::primitives::{
        ActionBar, AnchoredOverlay, AppScaffold, CollectionView, CommandSurface, DestinationSet,
        ModalPresentation, RichEditor, SegmentedSelection, SplitAction, SplitNavigation, Toggle,
        TransientFeedback,
    };
    pub use super::widgets::{
        Accordion, AdaptiveShell, AlertBanner, AutoForm, Avatar, AvatarGroup, Badge, BadgeTone,
        BarChart, BottomNavItem, BottomNavigationBar, BottomSheet, Breadcrumb, CalendarEvent,
        CalendarView, Card, Carousel, Chip, CodeView, ColorPicker, Combobox, CommandItem,
        CommandPalette, CompoundWidget, ConfirmPopover, ContainerQueryBox, ContextMenu,
        Controllable, DataTable, DatePicker, Divider, DockTab, DockTabs, DonutChart, DonutSegment,
        Drawer, DrawerSide, EmptyState, FileUploadDropzone, FilterBar, FloatingActionButton,
        FormField, Gauge, Icon, InlineEditableText, LevelMeter, LineChart, LineSeries, ListTile,
        LogEntry, LogLevel, LogViewer, MarkdownBlock, MarkdownView, MenuBar, MenuEntry,
        ModalDialog, NavigationHeader, NumberInput, OtpInput, Pagination, PaintHook, ParsedInline,
        PartOverride, Popover, PortalSpec, ProgressBar, PullToRefresh, RangeSlider, Rating,
        RealtimeSparkline, ResponsiveGrid, SearchInput, SeekBar, SegmentedControl, Select,
        SheetDetent, ShortcutRecorder, Skeleton, SkeletonShape, Slider, Slot, Sparkline, SplitPane,
        StatusBar, StatusDot, Stepper, SwipeActionRow, SyntaxLang, Tabs, TagInput, ToastStack,
        ToolBar, ToolBarItem, Tooltip, TreeNode, TreeView, WaveformView, parse_inline_markdown,
        parse_markdown_blocks,
    };
    pub use super::{
        ActionRef, AgentActionMeta, AgentActionRef, AgentActionTool, AsyncFieldValidator, Binding,
        Button, CallbackEvent, CallbackId, Checkbox, ColorSpecV2, CustomPaint, DiagnosticRange,
        DiagnosticSeverity, Direction, EdgeInsets, Element, FieldBinding, FormController, FormMeta,
        GestureCallbackRef, Input, Insets, IntoViews, MemoHandle, Modifier, ModifierExt,
        ModifierOp, Mounted, OverlaySpec, Radio, RadiusSpec, RichSpan, Semantic, SignalHandle,
        SizeSpec, SyntaxTheme, Text, TextKind, View, ViewContext, ViewModifier,
        active_drag_for_action, bind, button, caption, checkbox, column, input, mount, radio, row,
        scroll, stack, sync_mounted, sync_overlays, sync_semantics, text, title, unmount, update,
    };
    pub use forma_kernel::{FormaError, RiskTier, Role};
    pub use forma_runtime::FrameEngine;
}
