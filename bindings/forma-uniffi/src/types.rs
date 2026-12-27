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
