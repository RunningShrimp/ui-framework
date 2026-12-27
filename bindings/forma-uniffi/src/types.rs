//! Flat UniFFI DTO records and enums shared across all host languages (`ADR-019`).

use forma_design::dlp::CornerRadii;
use forma_design::{Platform, SafeAreaInsets};
use forma_kernel::{NodeId, Rect, ResolvedTokenSet};
use forma_layout::{
    AlignItems, Dimension, Display, FlexDirection, FlexWrap, JustifyContent, LengthPercentage,
    LengthPercentageAuto, Overflow, Size, Style,
};

/// Pack a generational [`NodeId`] into a bijective `u64` handle matching `forma-layout`.
#[must_use]
pub(crate) const fn pack_node_id(id: NodeId) -> u64 {
    ((id.generation as u64) << 32) | (id.index as u64)
}

/// Unpack a `u64` handle back into a generational [`NodeId`].
#[must_use]
pub(crate) const fn unpack_node_id(raw: u64) -> NodeId {
    NodeId {
        index: raw as u32,
        generation: (raw >> 32) as u32,
    }
}

/// 2D point in logical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, uniffi::Record)]
pub struct FfiPoint {
    /// Horizontal coordinate.
    pub x: f32,
    /// Vertical coordinate.
    pub y: f32,
}

/// 2D size in logical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, uniffi::Record)]
pub struct FfiSize {
    /// Width in logical pixels.
    pub width: f32,
    /// Height in logical pixels.
    pub height: f32,
}

/// Axis-aligned rectangle in logical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, uniffi::Record)]
pub struct FfiRect {
    /// Left origin X.
    pub x: f32,
    /// Top origin Y.
    pub y: f32,
    /// Rectangle width.
    pub width: f32,
    /// Rectangle height.
    pub height: f32,
}

impl From<Rect> for FfiRect {
    fn from(r: Rect) -> Self {
        Self {
            x: r.x,
            y: r.y,
            width: r.width,
            height: r.height,
        }
    }
}

/// Four-sided edge insets in logical pixels / dp.
#[derive(Debug, Clone, Copy, Default, PartialEq, uniffi::Record)]
pub struct FfiEdgeInsets {
    /// Top inset.
    pub top: f32,
    /// Right inset.
    pub right: f32,
    /// Bottom inset.
    pub bottom: f32,
    /// Left inset.
    pub left: f32,
}

impl From<SafeAreaInsets> for FfiEdgeInsets {
    fn from(insets: SafeAreaInsets) -> Self {
        Self {
            top: insets.top,
            right: insets.right,
            bottom: insets.bottom,
            left: insets.left,
        }
    }
}

/// Straight (non-premultiplied) RGBA8 color.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiColor {
    /// Red channel (0..=255).
    pub r: u8,
    /// Green channel (0..=255).
    pub g: u8,
    /// Blue channel (0..=255).
    pub b: u8,
    /// Alpha channel (0..=255).
    pub a: u8,
}

impl FfiColor {
    /// Convert to a `[r, g, b, a]` byte array.
    #[must_use]
    pub const fn to_rgba(self) -> [u8; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

impl From<[u8; 4]> for FfiColor {
    fn from(c: [u8; 4]) -> Self {
        Self {
            r: c[0],
            g: c[1],
            b: c[2],
            a: c[3],
        }
    }
}

/// Flex main-axis direction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFlexDirection {
    /// Horizontal row.
    Row,
    /// Vertical column.
    #[default]
    Column,
}

/// Flex wrapping mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFlexWrap {
    /// Single line.
    #[default]
    NoWrap,
    /// Wrap across multiple lines.
    Wrap,
}

/// Main-axis alignment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiJustify {
    /// Pack items to the start.
    #[default]
    Start,
    /// Center items on the main axis.
    Center,
    /// Pack items to the end.
    End,
    /// Distribute space evenly between items.
    SpaceBetween,
    /// Distribute equal space around each item.
    SpaceAround,
}

/// Cross-axis alignment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAlign {
    /// Stretch items across the cross axis.
    #[default]
    Stretch,
    /// Align to the cross-axis start.
    Start,
    /// Center on the cross axis.
    Center,
    /// Align to the cross-axis end.
    End,
}

/// Box display mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDisplay {
    /// Flexbox container.
    #[default]
    Flex,
    /// CSS Grid container.
    Grid,
    /// Block container.
    Block,
    /// Hidden (removed from layout flow).
    None,
}

/// Overflow handling mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOverflow {
    /// Content may overflow bounds.
    #[default]
    Visible,
    /// Content is clipped to container bounds.
    Hidden,
    /// Content scrolls inside container bounds.
    Scroll,
}

/// Flat layout style descriptor mapped directly onto `forma_layout::Style`.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct FfiLayoutStyle {
    /// Display algorithm.
    pub display: FfiDisplay,
    /// Flex main axis direction.
    pub flex_direction: FfiFlexDirection,
    /// Flex wrapping behavior.
    pub flex_wrap: FfiFlexWrap,
    /// Main-axis distribution.
    pub justify_content: FfiJustify,
    /// Cross-axis alignment.
    pub align_items: FfiAlign,
    /// Overflow behavior.
    pub overflow: FfiOverflow,
    /// Optional fixed width in logical pixels.
    pub width: Option<f32>,
    /// Optional fixed height in logical pixels.
    pub height: Option<f32>,
    /// Optional minimum width in logical pixels.
    pub min_width: Option<f32>,
    /// Optional minimum height in logical pixels.
    pub min_height: Option<f32>,
    /// Optional maximum width in logical pixels.
    pub max_width: Option<f32>,
    /// Optional maximum height in logical pixels.
    pub max_height: Option<f32>,
    /// Four-sided padding in logical pixels.
    pub padding: FfiEdgeInsets,
    /// Four-sided margin in logical pixels.
    pub margin: FfiEdgeInsets,
    /// Gap between flex/grid siblings in logical pixels.
    pub gap: f32,
    /// Flex grow factor.
    pub flex_grow: f32,
    /// Flex shrink factor.
    pub flex_shrink: f32,
}

impl Default for FfiLayoutStyle {
    fn default() -> Self {
        Self {
            display: FfiDisplay::Flex,
            flex_direction: FfiFlexDirection::Column,
            flex_wrap: FfiFlexWrap::NoWrap,
            justify_content: FfiJustify::Start,
            align_items: FfiAlign::Stretch,
            overflow: FfiOverflow::Visible,
            width: None,
            height: None,
            min_width: None,
            min_height: None,
            max_width: None,
            max_height: None,
            padding: FfiEdgeInsets::default(),
            margin: FfiEdgeInsets::default(),
            gap: 0.0,
            flex_grow: 0.0,
            flex_shrink: 1.0,
        }
    }
}

impl FfiLayoutStyle {
    /// Convert this flat DTO into a `forma_layout::Style`.
    #[must_use]
    pub(crate) fn to_taffy_style(self) -> Style {
        let opt_dim = |v: Option<f32>| v.map_or(Dimension::auto(), Dimension::length);
        let overflow = match self.overflow {
            FfiOverflow::Visible => Overflow::Visible,
            FfiOverflow::Hidden => Overflow::Hidden,
            FfiOverflow::Scroll => Overflow::Scroll,
        };
        let justify = match self.justify_content {
            FfiJustify::Start => JustifyContent::Start,
            FfiJustify::Center => JustifyContent::Center,
            FfiJustify::End => JustifyContent::End,
            FfiJustify::SpaceBetween => JustifyContent::SpaceBetween,
            FfiJustify::SpaceAround => JustifyContent::SpaceAround,
        };
        let align = match self.align_items {
            FfiAlign::Stretch => AlignItems::Stretch,
            FfiAlign::Start => AlignItems::Start,
            FfiAlign::Center => AlignItems::Center,
            FfiAlign::End => AlignItems::End,
        };
        Style {
            display: match self.display {
                FfiDisplay::Flex => Display::Flex,
                FfiDisplay::Grid => Display::Grid,
                FfiDisplay::Block => Display::Block,
                FfiDisplay::None => Display::None,
            },
            flex_direction: match self.flex_direction {
                FfiFlexDirection::Row => FlexDirection::Row,
                FfiFlexDirection::Column => FlexDirection::Column,
            },
            flex_wrap: match self.flex_wrap {
                FfiFlexWrap::NoWrap => FlexWrap::NoWrap,
                FfiFlexWrap::Wrap => FlexWrap::Wrap,
            },
            justify_content: Some(justify),
            align_items: Some(align),
            overflow: forma_layout::Point {
                x: overflow,
                y: overflow,
            },
            size: Size {
                width: opt_dim(self.width),
                height: opt_dim(self.height),
            },
            min_size: Size {
                width: opt_dim(self.min_width),
                height: opt_dim(self.min_height),
            },
            max_size: Size {
                width: opt_dim(self.max_width),
                height: opt_dim(self.max_height),
            },
            padding: forma_layout::Rect {
                top: LengthPercentage::length(self.padding.top),
                right: LengthPercentage::length(self.padding.right),
                bottom: LengthPercentage::length(self.padding.bottom),
                left: LengthPercentage::length(self.padding.left),
            },
            margin: forma_layout::Rect {
                top: LengthPercentageAuto::length(self.margin.top),
                right: LengthPercentageAuto::length(self.margin.right),
                bottom: LengthPercentageAuto::length(self.margin.bottom),
                left: LengthPercentageAuto::length(self.margin.left),
            },
            gap: Size {
                width: LengthPercentage::length(self.gap),
                height: LengthPercentage::length(self.gap),
            },
            flex_grow: self.flex_grow,
            flex_shrink: self.flex_shrink,
            ..Style::default()
        }
    }
}

/// Computed layout box for a single node (local coordinates).
#[derive(Debug, Clone, Copy, Default, PartialEq, uniffi::Record)]
pub struct FfiLayoutBox {
    /// Local bounding rectangle relative to the parent.
    pub rect: FfiRect,
    /// Intrinsic content size.
    pub content_size: FfiSize,
    /// Resolved padding values.
    pub padding: FfiEdgeInsets,
}

/// Flattened layout result combining local and accumulated world coordinates.
#[derive(Debug, Clone, Copy, Default, PartialEq, uniffi::Record)]
pub struct FfiNodeLayout {
    /// Packed generational `NodeId`.
    pub node_id: u64,
    /// Local rectangle relative to parent.
    pub rect: FfiRect,
    /// Accumulated world rectangle relative to root.
    pub world_rect: FfiRect,
    /// Intrinsic content size.
    pub content_size: FfiSize,
    /// Resolved padding values.
    pub padding: FfiEdgeInsets,
}

/// Supported target platforms matching `forma_design::Platform`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPlatform {
    /// macOS desktop.
    #[default]
    MacOs,
    /// Windows 11 desktop.
    Windows,
    /// Linux GNOME desktop.
    LinuxGnome,
    /// HarmonyOS PC / 2-in-1.
    HarmonyPc,
    /// iOS mobile.
    Ios,
    /// Android mobile.
    Android,
    /// HarmonyOS mobile.
    HarmonyMobile,
    /// Web browser.
    Web,
}

impl From<FfiPlatform> for Platform {
    fn from(p: FfiPlatform) -> Self {
        match p {
            FfiPlatform::MacOs => Self::MacOS,
            FfiPlatform::Windows => Self::Windows,
            FfiPlatform::LinuxGnome => Self::LinuxGnome,
            FfiPlatform::HarmonyPc => Self::HarmonyPc,
            FfiPlatform::Ios => Self::Ios,
            FfiPlatform::Android => Self::Android,
            FfiPlatform::HarmonyMobile => Self::HarmonyMobile,
            FfiPlatform::Web => Self::Web,
        }
    }
}

/// Theme polarity and contrast preset.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThemeMode {
    /// Light theme.
    #[default]
    Light,
    /// Dark theme.
    Dark,
    /// High-contrast accessibility theme.
    HighContrast,
}

/// Pointer interaction phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPointerPhase {
    /// Pointer pressed down.
    Down,
    /// Pointer moved.
    Move,
    /// Pointer released (synthesizes click when matching captured down target).
    Up,
    /// Pointer interaction cancelled.
    Cancel,
}

/// Kind of declarative view node in [`FfiViewNode`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiViewNodeKind {
    /// Layout container.
    #[default]
    View,
    /// Text leaf.
    Text,
    /// Clickable button.
    Button,
    /// Single-line text input.
    Input,
    /// Checkbox control.
    Checkbox,
    /// Radio option control.
    Radio,
}

/// Declarative recursive view node submitted in a single FFI call.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiViewNode {
    /// Control or container kind.
    pub kind: FfiViewNodeKind,
    /// Optional stable reconciliation key.
    pub key: Option<String>,
    /// Text content (label for button/checkbox/radio, value for input).
    pub text: Option<String>,
    /// Optional accessibility role name (e.g., `"button"`, `"heading"`, `"generic"`).
    pub role: Option<String>,
    /// Accessible name required for interactive roles.
    pub accessible_name: String,
    /// Optional action name dispatched when activated.
    pub action_name: Option<String>,
    /// Layout style parameters.
    pub style: FfiLayoutStyle,
    /// Optional background fill color.
    pub background: Option<FfiColor>,
    /// Optional foreground/text color.
    pub foreground: Option<FfiColor>,
    /// Whether the control is disabled.
    pub disabled: bool,
    /// Whether the control is checked.
    pub checked: bool,
    /// Whether the control is selected.
    pub selected: bool,
    /// Child view nodes.
    pub children: Vec<FfiViewNode>,
}

/// Per-frame report returned by `FormaSession::tick`.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct FfiFrameReport {
    /// Monotonic frame counter.
    pub frame_index: u64,
    /// Number of layout passes executed during P3.
    pub layout_passes: u32,
    /// Damaged rectangles produced during P5.
    pub damage_rects: Vec<FfiRect>,
    /// Action names triggered during P0 event dispatch.
    pub fired_actions: Vec<String>,
}

/// Readback pixel buffer in row-major straight RGBA8 format.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiPixelBuffer {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Straight RGBA8 pixel bytes (`len == width * height * 4`).
    pub rgba: Vec<u8>,
}

/// Snapshot of resolved semantic color and corner-radius tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, uniffi::Record)]
pub struct FfiResolvedTokens {
    /// Canvas background color.
    pub background: FfiColor,
    /// Default surface color.
    pub surface: FfiColor,
    /// Elevated surface color.
    pub elevated: FfiColor,
    /// Primary text color.
    pub text: FfiColor,
    /// Secondary muted text color.
    pub text_muted: FfiColor,
    /// Accent color.
    pub accent: FfiColor,
    /// Foreground color on accent.
    pub on_accent: FfiColor,
    /// Danger / destructive color.
    pub danger: FfiColor,
    /// Border color.
    pub border: FfiColor,
    /// Focus ring color.
    pub focus_ring: FfiColor,
    /// Positive / success semantic color.
    pub success: FfiColor,
    /// Caution / warning semantic color.
    pub warning: FfiColor,
    /// Informational semantic color.
    pub info: FfiColor,
    /// Small corner radius (dp).
    pub corner_radius_sm: f32,
    /// Medium corner radius (dp).
    pub corner_radius_md: f32,
    /// Large corner radius (dp).
    pub corner_radius_lg: f32,
}

impl FfiResolvedTokens {
    /// Build a DTO snapshot from a [`ResolvedTokenSet`] and [`CornerRadii`].
    #[must_use]
    pub(crate) fn from_resolved(set: ResolvedTokenSet, radii: CornerRadii) -> Self {
        use forma_kernel::ColorRole;
        Self {
            background: set.get(ColorRole::Background).into(),
            surface: set.get(ColorRole::Surface).into(),
            elevated: set.get(ColorRole::Elevated).into(),
            text: set.get(ColorRole::Text).into(),
            text_muted: set.get(ColorRole::TextMuted).into(),
            accent: set.get(ColorRole::Accent).into(),
            on_accent: set.get(ColorRole::OnAccent).into(),
            danger: set.get(ColorRole::Danger).into(),
            border: set.get(ColorRole::Border).into(),
            focus_ring: set.get(ColorRole::FocusRing).into(),
            success: set.get(ColorRole::Success).into(),
            warning: set.get(ColorRole::Warning).into(),
            info: set.get(ColorRole::Info).into(),
            corner_radius_sm: radii.sm,
            corner_radius_md: radii.md,
            corner_radius_lg: radii.lg,
        }
    }
}

/// Snapshot of resolved v2 semantic color (13/13 `ColorRole`) and corner-radius tokens (`ADR-024`).
#[derive(Debug, Clone, Copy, Default, PartialEq, uniffi::Record)]
pub struct FfiResolvedTokensV2 {
    /// Canvas background color.
    pub background: FfiColor,
    /// Default surface color.
    pub surface: FfiColor,
    /// Elevated surface color.
    pub elevated: FfiColor,
    /// Primary text color.
    pub text: FfiColor,
    /// Secondary muted text color.
    pub text_muted: FfiColor,
    /// Accent color.
    pub accent: FfiColor,
    /// Foreground color on accent.
    pub on_accent: FfiColor,
    /// Danger / destructive color.
    pub danger: FfiColor,
    /// Border color.
    pub border: FfiColor,
    /// Focus ring color.
    pub focus_ring: FfiColor,
    /// Positive / success semantic color.
    pub success: FfiColor,
    /// Caution / warning semantic color.
    pub warning: FfiColor,
    /// Informational semantic color.
    pub info: FfiColor,
    /// Small corner radius (dp).
    pub corner_radius_sm: f32,
    /// Medium corner radius (dp).
    pub corner_radius_md: f32,
    /// Large corner radius (dp).
    pub corner_radius_lg: f32,
}

impl FfiResolvedTokensV2 {
    /// Build a v2 DTO snapshot reusing [`FfiResolvedTokens::from_resolved`].
    #[must_use]
    pub(crate) fn from_resolved(set: ResolvedTokenSet, radii: CornerRadii) -> Self {
        let base = FfiResolvedTokens::from_resolved(set, radii);
        Self {
            background: base.background,
            surface: base.surface,
            elevated: base.elevated,
            text: base.text,
            text_muted: base.text_muted,
            accent: base.accent,
            on_accent: base.on_accent,
            danger: base.danger,
            border: base.border,
            focus_ring: base.focus_ring,
            success: base.success,
            warning: base.warning,
            info: base.info,
            corner_radius_sm: base.corner_radius_sm,
            corner_radius_md: base.corner_radius_md,
            corner_radius_lg: base.corner_radius_lg,
        }
    }
}

/// Accessibility role enum (27 variants, 1:1 with `forma_kernel::Role` and `FUIC` v2 wire table).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiAxRole {
    /// Generic container.
    #[default]
    Generic,
    /// Clickable button.
    Button,
    /// Text input field.
    TextInput,
    /// Toggle switch.
    Switch,
    /// Checkbox control.
    Checkbox,
    /// Radio option control.
    Radio,
    /// Hyperlink.
    Link,
    /// Range slider.
    Slider,
    /// Tab selector.
    Tab,
    /// Tab panel container.
    TabPanel,
    /// Dialog surface.
    Dialog,
    /// Image or illustration.
    Image,
    /// Static text node.
    Text,
    /// Heading text node.
    Heading,
    /// List container.
    List,
    /// List item entry.
    ListItem,
    /// Navigation landmark.
    Navigation,
    /// Progress indicator.
    ProgressBar,
    /// Alert message region.
    Alert,
    /// Menu container.
    Menu,
    /// Menu item entry.
    MenuItem,
    /// Tree container.
    Tree,
    /// Grid container.
    Grid,
    /// ComboBox selector.
    ComboBox,
    /// Tooltip popup.
    Tooltip,
    /// Tab list container.
    TabList,
    /// Live status region.
    Status,
}

impl From<FfiAxRole> for forma_kernel::Role {
    fn from(role: FfiAxRole) -> Self {
        match role {
            FfiAxRole::Generic => Self::Generic,
            FfiAxRole::Button => Self::Button,
            FfiAxRole::TextInput => Self::TextInput,
            FfiAxRole::Switch => Self::Switch,
            FfiAxRole::Checkbox => Self::Checkbox,
            FfiAxRole::Radio => Self::Radio,
            FfiAxRole::Link => Self::Link,
            FfiAxRole::Slider => Self::Slider,
            FfiAxRole::Tab => Self::Tab,
            FfiAxRole::TabPanel => Self::TabPanel,
            FfiAxRole::Dialog => Self::Dialog,
            FfiAxRole::Image => Self::Image,
            FfiAxRole::Text => Self::Text,
            FfiAxRole::Heading => Self::Heading,
            FfiAxRole::List => Self::List,
            FfiAxRole::ListItem => Self::ListItem,
            FfiAxRole::Navigation => Self::Navigation,
            FfiAxRole::ProgressBar => Self::ProgressBar,
            FfiAxRole::Alert => Self::Alert,
            FfiAxRole::Menu => Self::Menu,
            FfiAxRole::MenuItem => Self::MenuItem,
            FfiAxRole::Tree => Self::Tree,
            FfiAxRole::Grid => Self::Grid,
            FfiAxRole::ComboBox => Self::ComboBox,
            FfiAxRole::Tooltip => Self::Tooltip,
            FfiAxRole::TabList => Self::TabList,
            FfiAxRole::Status => Self::Status,
        }
    }
}

impl From<forma_kernel::Role> for FfiAxRole {
    fn from(role: forma_kernel::Role) -> Self {
        use forma_kernel::Role;
        match role {
            Role::Generic => Self::Generic,
            Role::Button => Self::Button,
            Role::TextInput => Self::TextInput,
            Role::Switch => Self::Switch,
            Role::Checkbox => Self::Checkbox,
            Role::Radio => Self::Radio,
            Role::Link => Self::Link,
            Role::Slider => Self::Slider,
            Role::Tab => Self::Tab,
            Role::TabPanel => Self::TabPanel,
            Role::Dialog => Self::Dialog,
            Role::Image => Self::Image,
            Role::Text => Self::Text,
            Role::Heading => Self::Heading,
            Role::List => Self::List,
            Role::ListItem => Self::ListItem,
            Role::Navigation => Self::Navigation,
            Role::ProgressBar => Self::ProgressBar,
            Role::Alert => Self::Alert,
            Role::Menu => Self::Menu,
            Role::MenuItem => Self::MenuItem,
            Role::Tree => Self::Tree,
            Role::Grid => Self::Grid,
            Role::ComboBox => Self::ComboBox,
            Role::Tooltip => Self::Tooltip,
            Role::TabList => Self::TabList,
            Role::Status => Self::Status,
        }
    }
}

/// Semantic color role (13 variants, 1:1 with `forma_kernel::ColorRole`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiColorRole {
    /// Canvas background color.
    #[default]
    Background,
    /// Default surface color.
    Surface,
    /// Elevated surface color.
    Elevated,
    /// Primary text ink.
    Text,
    /// Secondary muted text ink.
    TextMuted,
    /// Accent color.
    Accent,
    /// Foreground color on accent.
    OnAccent,
    /// Danger / destructive color.
    Danger,
    /// Border stroke color.
    Border,
    /// Keyboard focus ring color.
    FocusRing,
    /// Success semantic color.
    Success,
    /// Warning semantic color.
    Warning,
    /// Informational semantic color.
    Info,
}

impl From<FfiColorRole> for forma_kernel::ColorRole {
    fn from(role: FfiColorRole) -> Self {
        match role {
            FfiColorRole::Background => Self::Background,
            FfiColorRole::Surface => Self::Surface,
            FfiColorRole::Elevated => Self::Elevated,
            FfiColorRole::Text => Self::Text,
            FfiColorRole::TextMuted => Self::TextMuted,
            FfiColorRole::Accent => Self::Accent,
            FfiColorRole::OnAccent => Self::OnAccent,
            FfiColorRole::Danger => Self::Danger,
            FfiColorRole::Border => Self::Border,
            FfiColorRole::FocusRing => Self::FocusRing,
            FfiColorRole::Success => Self::Success,
            FfiColorRole::Warning => Self::Warning,
            FfiColorRole::Info => Self::Info,
        }
    }
}

impl From<forma_kernel::ColorRole> for FfiColorRole {
    fn from(role: forma_kernel::ColorRole) -> Self {
        use forma_kernel::ColorRole;
        match role {
            ColorRole::Background => Self::Background,
            ColorRole::Surface => Self::Surface,
            ColorRole::Elevated => Self::Elevated,
            ColorRole::Text => Self::Text,
            ColorRole::TextMuted => Self::TextMuted,
            ColorRole::Accent => Self::Accent,
            ColorRole::OnAccent => Self::OnAccent,
            ColorRole::Danger => Self::Danger,
            ColorRole::Border => Self::Border,
            ColorRole::FocusRing => Self::FocusRing,
            ColorRole::Success => Self::Success,
            ColorRole::Warning => Self::Warning,
            ColorRole::Info => Self::Info,
        }
    }
}

/// Surface material role (5 variants, 1:1 with `forma_kernel::SurfaceRole`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSurfaceRole {
    /// Base canvas surface.
    #[default]
    Canvas,
    /// Elevated content container.
    Elevated,
    /// Persistent navigation/chrome shell.
    Chrome,
    /// Transient popover/menu surface.
    Transient,
    /// Modal scrim overlay.
    Scrim,
}

impl From<FfiSurfaceRole> for forma_kernel::SurfaceRole {
    fn from(role: FfiSurfaceRole) -> Self {
        match role {
            FfiSurfaceRole::Canvas => Self::Canvas,
            FfiSurfaceRole::Elevated => Self::Elevated,
            FfiSurfaceRole::Chrome => Self::Chrome,
            FfiSurfaceRole::Transient => Self::Transient,
            FfiSurfaceRole::Scrim => Self::Scrim,
        }
    }
}

impl From<forma_kernel::SurfaceRole> for FfiSurfaceRole {
    fn from(role: forma_kernel::SurfaceRole) -> Self {
        use forma_kernel::SurfaceRole;
        match role {
            SurfaceRole::Canvas => Self::Canvas,
            SurfaceRole::Elevated => Self::Elevated,
            SurfaceRole::Chrome => Self::Chrome,
            SurfaceRole::Transient => Self::Transient,
            SurfaceRole::Scrim => Self::Scrim,
        }
    }
}

/// Keyboard navigation/activation key (12 variants, 1:1 with `forma_kernel::Key`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiKey {
    /// Tab key.
    Tab,
    /// Enter / Return key.
    Enter,
    /// Space bar.
    Space,
    /// Escape key.
    Escape,
    /// Up arrow.
    ArrowUp,
    /// Down arrow.
    ArrowDown,
    /// Left arrow.
    ArrowLeft,
    /// Right arrow.
    ArrowRight,
    /// Home key.
    Home,
    /// End key.
    End,
    /// Backspace key.
    Backspace,
    /// Delete key.
    Delete,
}

impl From<FfiKey> for forma_kernel::Key {
    fn from(key: FfiKey) -> Self {
        match key {
            FfiKey::Tab => Self::Tab,
            FfiKey::Enter => Self::Enter,
            FfiKey::Space => Self::Space,
            FfiKey::Escape => Self::Escape,
            FfiKey::ArrowUp => Self::ArrowUp,
            FfiKey::ArrowDown => Self::ArrowDown,
            FfiKey::ArrowLeft => Self::ArrowLeft,
            FfiKey::ArrowRight => Self::ArrowRight,
            FfiKey::Home => Self::Home,
            FfiKey::End => Self::End,
            FfiKey::Backspace => Self::Backspace,
            FfiKey::Delete => Self::Delete,
        }
    }
}

impl From<forma_kernel::Key> for FfiKey {
    fn from(key: forma_kernel::Key) -> Self {
        use forma_kernel::Key;
        match key {
            Key::Tab => Self::Tab,
            Key::Enter => Self::Enter,
            Key::Space => Self::Space,
            Key::Escape => Self::Escape,
            Key::ArrowUp => Self::ArrowUp,
            Key::ArrowDown => Self::ArrowDown,
            Key::ArrowLeft => Self::ArrowLeft,
            Key::ArrowRight => Self::ArrowRight,
            Key::Home => Self::Home,
            Key::End => Self::End,
            Key::Backspace => Self::Backspace,
            Key::Delete => Self::Delete,
        }
    }
}

/// Overlay portal kind (5 variants, 1:1 with `forma_runtime::OverlayKind`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOverlayKind {
    /// Blocking modal dialog.
    #[default]
    Modal,
    /// Anchored popover or dropdown.
    Popover,
    /// Bottom or side sheet.
    Sheet,
    /// Tooltip popup.
    Tooltip,
    /// Transient toast notification.
    Toast,
}

impl From<FfiOverlayKind> for forma_runtime::OverlayKind {
    fn from(kind: FfiOverlayKind) -> Self {
        match kind {
            FfiOverlayKind::Modal => Self::Modal,
            FfiOverlayKind::Popover => Self::Popover,
            FfiOverlayKind::Sheet => Self::Sheet,
            FfiOverlayKind::Tooltip => Self::Tooltip,
            FfiOverlayKind::Toast => Self::Toast,
        }
    }
}

impl From<forma_runtime::OverlayKind> for FfiOverlayKind {
    fn from(kind: forma_runtime::OverlayKind) -> Self {
        use forma_runtime::OverlayKind;
        match kind {
            OverlayKind::Modal => Self::Modal,
            OverlayKind::Popover => Self::Popover,
            OverlayKind::Sheet => Self::Sheet,
            OverlayKind::Tooltip => Self::Tooltip,
            OverlayKind::Toast => Self::Toast,
        }
    }
}

/// Action intent (3 variants, 1:1 with `forma_kernel::ActionIntent`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiActionIntent {
    /// Primary action.
    #[default]
    Primary,
    /// Secondary action.
    Secondary,
    /// Destructive action requiring explicit confirmation.
    Destructive,
}

impl From<FfiActionIntent> for forma_kernel::ActionIntent {
    fn from(intent: FfiActionIntent) -> Self {
        match intent {
            FfiActionIntent::Primary => Self::Primary,
            FfiActionIntent::Secondary => Self::Secondary,
            FfiActionIntent::Destructive => Self::Destructive,
        }
    }
}

impl From<forma_kernel::ActionIntent> for FfiActionIntent {
    fn from(intent: forma_kernel::ActionIntent) -> Self {
        use forma_kernel::ActionIntent;
        match intent {
            ActionIntent::Primary => Self::Primary,
            ActionIntent::Secondary => Self::Secondary,
            ActionIntent::Destructive => Self::Destructive,
        }
    }
}

/// Risk tier for agent-exposed actions (3 variants, 1:1 with `forma_kernel::RiskTier`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRiskTier {
    /// Read-only observation.
    #[default]
    ReadOnly,
    /// Reversible mutation.
    ReversibleMutation,
    /// Destructive action gated by HITL approval.
    Destructive,
}

impl From<FfiRiskTier> for forma_kernel::RiskTier {
    fn from(tier: FfiRiskTier) -> Self {
        match tier {
            FfiRiskTier::ReadOnly => Self::ReadOnly,
            FfiRiskTier::ReversibleMutation => Self::ReversibleMutation,
            FfiRiskTier::Destructive => Self::Destructive,
        }
    }
}

impl From<forma_kernel::RiskTier> for FfiRiskTier {
    fn from(tier: forma_kernel::RiskTier) -> Self {
        use forma_kernel::RiskTier;
        match tier {
            RiskTier::ReadOnly => Self::ReadOnly,
            RiskTier::ReversibleMutation => Self::ReversibleMutation,
            RiskTier::Destructive => Self::Destructive,
        }
    }
}

/// Drag gesture lifecycle phase (`FUEV` v2 `Drag` event).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDragPhase {
    /// Drag session started.
    Began,
    /// Drag position updated.
    Changed,
    /// Drag session ended normally.
    Ended,
    /// Drag session cancelled.
    Cancelled,
}

impl FfiDragPhase {
    /// Decode a `FUEV` v2 drag phase byte (`0..=3`).
    #[must_use]
    pub const fn from_wire_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::Began),
            1 => Some(Self::Changed),
            2 => Some(Self::Ended),
            3 => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// Host callback trigger event (`FUIC` v2 `CallbackEvent`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCallbackEvent {
    /// Single click activation.
    #[default]
    Click,
    /// Double click activation.
    DoubleClick,
    /// Long press activation.
    LongPress,
    /// Text input change.
    Input,
    /// Form/input submission.
    Submit,
    /// Focus gained.
    Focus,
    /// Focus lost.
    Blur,
    /// Pointer hover enter.
    HoverEnter,
    /// Pointer hover leave.
    HoverLeave,
    /// Drag gesture event.
    Drag,
}

impl From<FfiCallbackEvent> for forma_runtime::CallbackEvent {
    fn from(ev: FfiCallbackEvent) -> Self {
        match ev {
            FfiCallbackEvent::Click => Self::Click,
            FfiCallbackEvent::DoubleClick => Self::DoubleClick,
            FfiCallbackEvent::LongPress => Self::LongPress,
            FfiCallbackEvent::Input => Self::Input,
            FfiCallbackEvent::Submit => Self::Submit,
            FfiCallbackEvent::Focus => Self::Focus,
            FfiCallbackEvent::Blur => Self::Blur,
            FfiCallbackEvent::HoverEnter => Self::HoverEnter,
            FfiCallbackEvent::HoverLeave => Self::HoverLeave,
            FfiCallbackEvent::Drag => Self::Drag,
        }
    }
}

impl From<forma_runtime::CallbackEvent> for FfiCallbackEvent {
    fn from(ev: forma_runtime::CallbackEvent) -> Self {
        use forma_runtime::CallbackEvent;
        match ev {
            CallbackEvent::Click => Self::Click,
            CallbackEvent::DoubleClick => Self::DoubleClick,
            CallbackEvent::LongPress => Self::LongPress,
            CallbackEvent::Input => Self::Input,
            CallbackEvent::Submit => Self::Submit,
            CallbackEvent::Focus => Self::Focus,
            CallbackEvent::Blur => Self::Blur,
            CallbackEvent::HoverEnter => Self::HoverEnter,
            CallbackEvent::HoverLeave => Self::HoverLeave,
            CallbackEvent::Drag => Self::Drag,
        }
    }
}

/// Kind of declarative v2 view node (7 variants, 1:1 with `NodeKindV2`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiViewNodeKindV2 {
    /// Generic container node.
    #[default]
    View,
    /// Text leaf node.
    Text,
    /// Button control node.
    Button,
    /// Single- or multi-line input node.
    Input,
    /// Checkbox control node.
    Checkbox,
    /// Radio option node.
    Radio,
    /// Overlay portal node.
    Overlay,
}

impl From<FfiViewNodeKindV2> for forma_runtime::ir_schema::NodeKindV2 {
    fn from(kind: FfiViewNodeKindV2) -> Self {
        match kind {
            FfiViewNodeKindV2::View => Self::View,
            FfiViewNodeKindV2::Text => Self::Text,
            FfiViewNodeKindV2::Button => Self::Button,
            FfiViewNodeKindV2::Input => Self::Input,
            FfiViewNodeKindV2::Checkbox => Self::Checkbox,
            FfiViewNodeKindV2::Radio => Self::Radio,
            FfiViewNodeKindV2::Overlay => Self::Overlay,
        }
    }
}

impl From<forma_runtime::ir_schema::NodeKindV2> for FfiViewNodeKindV2 {
    fn from(kind: forma_runtime::ir_schema::NodeKindV2) -> Self {
        use forma_runtime::ir_schema::NodeKindV2;
        match kind {
            NodeKindV2::View => Self::View,
            NodeKindV2::Text => Self::Text,
            NodeKindV2::Button => Self::Button,
            NodeKindV2::Input => Self::Input,
            NodeKindV2::Checkbox => Self::Checkbox,
            NodeKindV2::Radio => Self::Radio,
            NodeKindV2::Overlay => Self::Overlay,
        }
    }
}

/// Color specification supporting literal RGBA8 or semantic `ColorRole` binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiColorSpec {
    /// Literal straight RGBA8 color.
    Literal {
        /// Color channels.
        color: FfiColor,
    },
    /// Semantic color role with optional fallback RGBA8.
    Role {
        /// Target semantic color role.
        role: FfiColorRole,
        /// Optional fallback color when tokens are absent.
        fallback: Option<FfiColor>,
    },
}

impl From<FfiColorSpec> for forma_runtime::ColorSpecV2 {
    fn from(spec: FfiColorSpec) -> Self {
        match spec {
            FfiColorSpec::Literal { color } => Self::Literal(color.to_rgba()),
            FfiColorSpec::Role { role, fallback } => Self::Role {
                role: role.into(),
                fallback: fallback.map(FfiColor::to_rgba),
            },
        }
    }
}

/// Dimension specification for v2 layout modifiers.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum FfiSizeSpec {
    /// Fixed dp length.
    Fixed {
        /// Length in logical pixels / dp.
        dp: f32,
    },
    /// Percentage of parent size.
    Percent {
        /// Percentage in `0.0..=100.0`.
        pct: f32,
    },
    /// Automatic size.
    Auto,
}

impl From<FfiSizeSpec> for forma_runtime::SizeSpec {
    fn from(spec: FfiSizeSpec) -> Self {
        match spec {
            FfiSizeSpec::Fixed { dp } => Self::Fixed(dp),
            FfiSizeSpec::Percent { pct } => Self::Percent(pct),
            FfiSizeSpec::Auto => Self::Auto,
        }
    }
}

/// Corner radius specification for v2 layout modifiers.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Enum)]
pub enum FfiRadiusSpec {
    /// Explicit per-corner radii in dp.
    Explicit {
        /// Top-left corner radius.
        top_left: f32,
        /// Top-right corner radius.
        top_right: f32,
        /// Bottom-right corner radius.
        bottom_right: f32,
        /// Bottom-left corner radius.
        bottom_left: f32,
    },
    /// Concentric radius (`max(min_radius, R_outer - inset)`).
    Concentric {
        /// Minimum radius floor in dp.
        min_radius: f32,
    },
}

impl From<FfiRadiusSpec> for forma_runtime::RadiusSpec {
    fn from(spec: FfiRadiusSpec) -> Self {
        match spec {
            FfiRadiusSpec::Explicit {
                top_left,
                top_right,
                bottom_right,
                bottom_left,
            } => Self::Explicit([top_left, top_right, bottom_right, bottom_left]),
            FfiRadiusSpec::Concentric { min_radius } => Self::Concentric { min_radius },
        }
    }
}

/// Scroll axis for v2 modifiers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiScrollAxis {
    /// Non-scrolling container.
    #[default]
    None,
    /// Vertical scrolling.
    Vertical,
    /// Horizontal scrolling.
    Horizontal,
    /// Bidirectional scrolling.
    Both,
}

impl From<FfiScrollAxis> for forma_runtime::modifier::ScrollAxis {
    fn from(axis: FfiScrollAxis) -> Self {
        match axis {
            FfiScrollAxis::None => Self::None,
            FfiScrollAxis::Vertical => Self::Vertical,
            FfiScrollAxis::Horizontal => Self::Horizontal,
            FfiScrollAxis::Both => Self::Both,
        }
    }
}

/// Clip shape for v2 modifiers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiClipShape {
    /// No clipping.
    #[default]
    None,
    /// Rectangular clip.
    Rect,
    /// Rounded rectangle clip.
    RoundedRect,
    /// Circle/capsule clip.
    Circle,
}

impl From<FfiClipShape> for forma_runtime::modifier::ClipShape {
    fn from(shape: FfiClipShape) -> Self {
        match shape {
            FfiClipShape::None => Self::None,
            FfiClipShape::Rect => Self::Rect,
            FfiClipShape::RoundedRect => Self::RoundedRect,
            FfiClipShape::Circle => Self::Circle,
        }
    }
}

/// Accessibility live region announcement level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLiveRegion {
    /// Live announcements disabled.
    #[default]
    Off,
    /// Polite queued announcements.
    Polite,
    /// Assertive immediate announcements.
    Assertive,
}

impl From<FfiLiveRegion> for forma_runtime::modifier::LiveRegion {
    fn from(region: FfiLiveRegion) -> Self {
        match region {
            FfiLiveRegion::Off => Self::Off,
            FfiLiveRegion::Polite => Self::Polite,
            FfiLiveRegion::Assertive => Self::Assertive,
        }
    }
}

/// Cursor style for pointer hover states.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiCursorKind {
    /// Default arrow cursor.
    #[default]
    Default,
    /// Pointer / link hand cursor.
    Pointer,
    /// Text I-beam cursor.
    Text,
    /// Move cursor.
    Move,
    /// Grab cursor.
    Grab,
    /// Grabbing cursor.
    Grabbing,
    /// Not-allowed cursor.
    NotAllowed,
    /// Horizontal resize cursor.
    ResizeHorizontal,
    /// Vertical resize cursor.
    ResizeVertical,
}

impl From<FfiCursorKind> for forma_runtime::modifier::CursorKind {
    fn from(kind: FfiCursorKind) -> Self {
        match kind {
            FfiCursorKind::Default => Self::Default,
            FfiCursorKind::Pointer => Self::Pointer,
            FfiCursorKind::Text => Self::Text,
            FfiCursorKind::Move => Self::Move,
            FfiCursorKind::Grab => Self::Grab,
            FfiCursorKind::Grabbing => Self::Grabbing,
            FfiCursorKind::NotAllowed => Self::NotAllowed,
            FfiCursorKind::ResizeHorizontal => Self::ResizeHorizontal,
            FfiCursorKind::ResizeVertical => Self::ResizeVertical,
        }
    }
}

/// Visual interaction state selector for `FfiModifierOp::WhenState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiVisualState {
    /// Pointer hovered.
    Hovered,
    /// Pointer pressed.
    Pressed,
    /// Keyboard focused.
    Focused,
    /// Disabled state.
    Disabled,
    /// Error / invalid state.
    Error,
    /// Selected state.
    Selected,
    /// Checked state.
    Checked,
}

impl From<FfiVisualState> for forma_runtime::modifier::VisualStateSelector {
    fn from(state: FfiVisualState) -> Self {
        match state {
            FfiVisualState::Hovered => Self::Hovered,
            FfiVisualState::Pressed => Self::Pressed,
            FfiVisualState::Focused => Self::Focused,
            FfiVisualState::Disabled => Self::Disabled,
            FfiVisualState::Error => Self::Error,
            FfiVisualState::Selected => Self::Selected,
            FfiVisualState::Checked => Self::Checked,
        }
    }
}

/// Drag gesture axis constraint.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum FfiGestureAxis {
    /// Free 2D drag.
    #[default]
    Free,
    /// Horizontal drag only.
    Horizontal,
    /// Vertical drag only.
    Vertical,
}

impl From<FfiGestureAxis> for forma_runtime::GestureAxis {
    fn from(axis: FfiGestureAxis) -> Self {
        match axis {
            FfiGestureAxis::Free => Self::Free,
            FfiGestureAxis::Horizontal => Self::Horizontal,
            FfiGestureAxis::Vertical => Self::Vertical,
        }
    }
}

/// Single orthogonal modifier operation for `FfiViewNodeV2` (`FUIC` v2 / `ADR-024`).
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FfiModifierOp {
    /// Width constraint.
    Width {
        /// Width specification.
        spec: FfiSizeSpec,
    },
    /// Height constraint.
    Height {
        /// Height specification.
        spec: FfiSizeSpec,
    },
    /// Inner padding insets (dp).
    Padding {
        /// Padding insets.
        insets: FfiEdgeInsets,
    },
    /// Outer margin insets (dp).
    Margin {
        /// Margin insets.
        insets: FfiEdgeInsets,
    },
    /// Gap between siblings (dp).
    Gap {
        /// Gap value in dp.
        dp: f32,
    },
    /// Flex main-axis direction.
    Direction {
        /// Flex direction.
        direction: FfiFlexDirection,
    },
    /// Flex grow factor.
    FlexGrow {
        /// Grow weight.
        value: f32,
    },
    /// Flex shrink factor.
    FlexShrink {
        /// Shrink weight.
        value: f32,
    },
    /// Flex wrapping flag.
    FlexWrap {
        /// True to wrap across lines.
        wrap: bool,
    },
    /// Cross-axis alignment.
    AlignItems {
        /// Alignment mode.
        align: FfiAlign,
    },
    /// Main-axis justification.
    JustifyContent {
        /// Justification mode.
        justify: FfiJustify,
    },
    /// Scroll container axis and optional offset.
    Scroll {
        /// Scroll axis.
        axis: FfiScrollAxis,
        /// Optional scroll offset (dp).
        offset: Option<f32>,
    },
    /// Paint layer Z index.
    ZIndex {
        /// Signed stacking order.
        value: i16,
    },
    /// Background color or semantic role.
    Background {
        /// Background color specification.
        color: FfiColorSpec,
    },
    /// Foreground / text color or semantic role.
    Foreground {
        /// Foreground color specification.
        color: FfiColorSpec,
    },
    /// Surface material role.
    Surface {
        /// Surface role.
        role: FfiSurfaceRole,
    },
    /// Border stroke width and color.
    Border {
        /// Stroke width (dp).
        width: f32,
        /// Stroke color.
        color: FfiColorSpec,
    },
    /// Corner radius specification.
    CornerRadius {
        /// Radius spec.
        spec: FfiRadiusSpec,
    },
    /// Opacity (`0.0..=1.0`).
    Opacity {
        /// Opacity factor.
        value: f32,
    },
    /// Clip shape.
    Clip {
        /// Clip mode.
        shape: FfiClipShape,
    },
    /// Conditional state override ops (nested depth capped at `MAX_WHEN_STATE_DEPTH`).
    WhenState {
        /// Target visual state selector.
        state: FfiVisualState,
        /// Override operations applied when state is active.
        ops: Vec<FfiModifierOp>,
    },
    /// Bind typed command ID.
    Command {
        /// Command ID.
        command_id: u64,
    },
    /// Bind host callback ID to event.
    BindCallback {
        /// Event category.
        event: FfiCallbackEvent,
        /// Host callback ID.
        callback_id: u32,
    },
    /// Register drag gesture interaction.
    Drag {
        /// Axis constraint.
        axis: FfiGestureAxis,
        /// Activation threshold (dp).
        threshold_dp: f32,
        /// Optional command ID.
        command_id: Option<u64>,
        /// Optional callback ID.
        callback_id: Option<u32>,
    },
    /// Register keyboard shortcut chord.
    Shortcut {
        /// Primary modifier (Cmd on macOS, Ctrl elsewhere).
        primary: bool,
        /// Shift modifier.
        shift: bool,
        /// Alt/Option modifier.
        alt: bool,
        /// Target key.
        key: FfiKey,
        /// Target command ID.
        command_id: u64,
    },
    /// Declare action intent.
    ActionIntent {
        /// Action intent.
        intent: FfiActionIntent,
    },
    /// Attach agent action metadata.
    AgentAction {
        /// Tool name.
        name: String,
        /// Human-readable description.
        description: String,
        /// Risk tier.
        risk: FfiRiskTier,
    },
    /// Pointer hover cursor kind.
    Cursor {
        /// Cursor shape.
        kind: FfiCursorKind,
    },
    /// Extra hit slop expansion insets.
    HitSlop {
        /// Expansion insets (dp).
        insets: FfiEdgeInsets,
    },
    /// Accessibility role override.
    AxRole {
        /// Target accessibility role.
        role: FfiAxRole,
    },
    /// Accessibility name override.
    AxName {
        /// Non-empty name required for interactive roles.
        name: String,
    },
    /// Accessibility state bit mask update (`0x3FFF` valid bits).
    AxStates {
        /// Bits to set.
        set_bits: u16,
        /// Bits to clear.
        clear_bits: u16,
    },
    /// Accessibility live region politeness.
    AxLive {
        /// Live region mode.
        region: FfiLiveRegion,
    },
    /// Tab focus traversal order weight.
    FocusOrder {
        /// Relative tab order.
        order: i16,
    },
    /// Whether the node can receive keyboard focus.
    Focusable {
        /// Focusable flag.
        focusable: bool,
    },
    /// Whether the node establishes a modal focus trap.
    FocusTrap {
        /// Focus trap flag.
        enabled: bool,
    },
}

/// Declarative v2 view node submitted to `FormaSession::sync_tree` (`ADR-024`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiViewNodeV2 {
    /// Control or container kind.
    pub kind: FfiViewNodeKindV2,
    /// Optional stable reconciliation key.
    pub key: Option<String>,
    /// Optional text payload (label or value).
    pub text: Option<String>,
    /// `TextRole` wire discriminant (`0..=6`, e.g., `3` = Body).
    pub text_role: u16,
    /// Whether text input allows multiple lines.
    pub multiline: bool,
    /// Optional explicit accessibility role override.
    pub role: Option<FfiAxRole>,
    /// Accessible name (required non-empty for interactive roles).
    pub accessible_name: String,
    /// Accessibility state bit mask (`0..=0x3FFF`).
    pub ax_states: u16,
    /// Optional typed command ID bound to this node.
    pub command_id: Option<u64>,
    /// Optional event category for `command_id` (defaults to `Click`).
    pub command_event: Option<FfiCallbackEvent>,
    /// Ordered modifier operations applied left-to-right.
    pub modifiers: Vec<FfiModifierOp>,
    /// Child v2 view nodes.
    pub children: Vec<FfiViewNodeV2>,
}

/// Diff telemetry returned by `FormaSession::sync_tree` (`SPEC-V2-02-AC11`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiTreeDiffReport {
    /// Packed generational `NodeId` of the active root node.
    pub root_node_id: u64,
    /// Number of nodes newly created.
    pub created: u32,
    /// Number of existing nodes updated in place.
    pub updated: u32,
    /// Number of keyed nodes reordered under their parent.
    pub moved: u32,
    /// Number of removed nodes.
    pub removed: u32,
}
