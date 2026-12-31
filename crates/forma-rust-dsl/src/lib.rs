//! Forma-Rust 声明式前端 v2(`SPEC-V2-02` / `ADR-024`)。
//!
//! - [`ViewContext`]:零借用生命周期响应式与回调上下文(`signal`/`memo`/`effect`/
//!   `env_get`/持久命令与动作注册表)。
//! - 声明式视图树:2 变体 [`View`] 枚举([`View::Element`] / [`View::Text`])、自由构造函数
//!   ([`column`]/[`row`]/[`stack`]/[`scroll`]/[`text`]/[`title`]/[`caption`]/[`button`]/
//!   [`input`]/[`checkbox`]/[`radio`])、链式 [`View`] 修饰方法与正交 [`Modifier`] /
//!   [`ModifierExt`]。
//! - 统一挂载管线:[`mount`] / [`update`] / [`unmount`] 全部经由 `UiCommandExecutor`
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
pub use forma_kernel::{BackdropKind, ChromeHitZone, ResizeEdge, WindowChromeSpec};
pub use forma_runtime::{
    CallbackEvent, CallbackId, ColorSpec, ControlSkinSpec, CustomPaint, GlyphRenderConfig,
    GridAutoFlowMode, GridSpec, GridTrack, GuardDecision, HostDiagnostics, Insets,
    LeafTextDirection, Modifier, ModifierOp, NavigationOutcome, RadiusSpec, RouteContext,
    RouteDefinition, RouteGuard, RouteMatch, Router, SizeSpec, Theme, ThemeAppearance,
    ThemeProvider,
};
pub use mount::{
    ActionRef, AgentActionRef, GestureCallbackRef, Mounted, Semantic, active_drag_for_action, bind,
    mount, sync_mounted, sync_overlays, sync_semantics, unmount, update,
};
pub use primitives::{CollectionView, RichEditor, Toggle};
pub use view::{
    AgentActionTool, Align, Button, Checkbox, Direction, EdgeInsets, Element, Input, IntoViews,
    Justify, ModifierExt, OverlaySpec, Radio, RichSpan, Text, TextKind, View, button, caption,
    checkbox, column, grid, input, radio, row, scroll, stack, text, title,
};
pub use widgets::{
    Accordion, AdaptiveShell, AlertBanner, AutoForm, Avatar, AvatarGroup, Badge, BadgeTone,
    BottomNavItem, BottomNavigationBar, BottomSheet, Breadcrumb, CalendarEvent, CalendarView, Card,
    Carousel, Chip, CodeView, Combobox, CommandItem, CommandPalette, ConfirmPopover,
    ContainerQueryBox, Controllable, DataTable, DatePicker, Divider, DockTab, DockTabs, Drawer,
    DrawerSide, EmptyState, FileUploadDropzone, FilterBar, FloatingActionButton, FocusScope,
    FormField, Icon, InlineEditableText, ListTile, LogEntry, LogLevel, LogViewer, MenuBar,
    ModalDialog, NavigationHeader, NumberInput, OtpInput, Pagination, Popover, ProgressBar,
    PullToRefresh, RangeSlider, Rating, ResponsiveGrid, SearchInput, SeekBar, SegmentedControl,
    Select, SheetDetent, ShortcutRecorder, Skeleton, Slider, Slot, SplitPane, StatusBar, StatusDot,
    Stepper, SwipeActionRow, Tabs, ToastStack, ToolBar, ToolBarItem, Tooltip, TreeNode, TreeView,
    perf_hud,
};

/// 常用导入(与 `SPEC-V2-02` `use forma_rust_dsl::prelude::*` 对应)。
pub mod prelude {
    pub use super::app::{MountedApp, TestApp};
    pub use super::primitives::{CollectionView, RichEditor, Toggle};
    pub use super::widgets::{
        Accordion, AdaptiveShell, AlertBanner, AutoForm, Avatar, AvatarGroup, Badge, BadgeTone,
        BottomNavItem, BottomNavigationBar, BottomSheet, Breadcrumb, CalendarEvent, CalendarView,
        Card, Carousel, Chip, CodeView, Combobox, CommandItem, CommandPalette, ConfirmPopover,
        ContainerQueryBox, Controllable, DataTable, DatePicker, Divider, DockTab, DockTabs, Drawer,
        DrawerSide, EmptyState, FileUploadDropzone, FilterBar, FloatingActionButton, FocusScope,
        FormField, Icon, InlineEditableText, ListTile, LogEntry, LogLevel, LogViewer, MenuBar,
        ModalDialog, NavigationHeader, NumberInput, OtpInput, Pagination, Popover, ProgressBar,
        PullToRefresh, RangeSlider, Rating, ResponsiveGrid, SearchInput, SeekBar, SegmentedControl,
        Select, SheetDetent, ShortcutRecorder, Skeleton, Slider, Slot, SplitPane, StatusBar,
        StatusDot, Stepper, SwipeActionRow, Tabs, ToastStack, ToolBar, ToolBarItem, Tooltip,
        TreeNode, TreeView, perf_hud,
    };
    pub use super::{
        ActionRef, AgentActionMeta, AgentActionRef, AgentActionTool, AsyncFieldValidator, Binding,
        Button, CallbackEvent, CallbackId, Checkbox, ColorSpec, ControlSkinSpec, CustomPaint,
        Direction, EdgeInsets, Element, FieldBinding, FormController, FormMeta, GestureCallbackRef,
        GlyphRenderConfig, GridAutoFlowMode, GridSpec, GridTrack, HostDiagnostics, Input, Insets,
        IntoViews, LeafTextDirection, MemoHandle, Modifier, ModifierExt, ModifierOp, Mounted,
        OverlaySpec, Radio, RadiusSpec, RichSpan, Semantic, SignalHandle, SizeSpec, Text, TextKind,
        Theme, ThemeAppearance, ThemeProvider, View, ViewContext, active_drag_for_action, bind,
        button, caption, checkbox, column, grid, input, mount, radio, row, scroll, stack,
        sync_mounted, sync_overlays, sync_semantics, text, title, unmount, update,
    };
    pub use forma_kernel::{
        BackdropKind, ChromeHitZone, FormaError, ResizeEdge, RiskTier, Role, WindowChromeSpec,
    };
    pub use forma_runtime::{
        FrameEngine, GuardDecision, NavigationOutcome, RouteContext, RouteDefinition, RouteGuard,
        RouteMatch, Router,
    };
}
