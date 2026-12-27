//! forma-design — Phase 2 语义原语层 M1(platform-dlp §3.2 第一支柱)。
//!
//! 原语层是"意图 SSOT":业务只写平台无关语义原语,DLP 在运行时解析皮肤与布局。
//! 本 crate 只依赖 `forma-kernel`(红线 2),零外部依赖;公共句柄/枚举一律 `Copy`。
//!
//! 模块:
//! - [`primitives`]:四族原语目录 + SurfaceRole/MaterialTier + AX 角色与焦点策略映射;
//! - [`scroll`]:滚动容器契约(方向/间距/滚轮步进/AX 角色与焦点);
//! - [`state`]:交互原语的无头行为状态机(事件驱动、边界校验、AX 状态对齐)。
//!
//! 设计文档:`docs/design/PHASE-2-PRIMITIVES-M1-DETAILED-DESIGN.md`。
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod color;
pub mod dlp;
pub mod dtcg;
pub mod environment;
pub mod icons;
pub(crate) mod math;
pub mod meta;
pub mod motion;
pub mod platform;
pub mod primitives;
pub mod registry;
pub mod resolution;
pub mod responsive;
pub mod schema;
pub mod scroll;
pub mod state;
pub mod style;
pub mod typography;

pub use dlp::{
    Anatomy, ButtonOrder, ColorScheme, Colors, CornerRadii, DesignLanguagePack, ExtendedColors,
    FocusKind, FocusStyle, MaterialSpec, Motion, PackSpec, PrimaryModifier, ScrollPhysics,
    ShadowLevel, ShadowScale, SlotDirective, SpacingScale, Tokens, TypeScale, VisualState,
    builtin_specs, contrast_ratio, embedded_hmi_pack,
};
#[cfg(feature = "std")]
pub use dlp::{
    AppleHigIosPack, AppleHigPack, CjkPack, DefaultPack, GnomeAdwaitaPack, HarmonyMobilePack,
    HarmonyPcPack, HighContrastPack, M3ExpressivePack, WebAdaptivePack, WindowsFluent2Pack, pack,
    pack_spec,
};
pub use dtcg::load_dtcg_json;
pub use environment::{
    ActiveInputMode, AdaptiveResolution, ContrastMode, EnvironmentInput, GpuTier, NavigationMode,
    PointerPrecision, SafeAreaInsets, WindowSizeClass, resolve,
};
pub use icons::{IconCmd, IconId, IconPath, IconRegistry};
pub use meta::{BehaviorProbeMeta, ComponentMeta, PartMeta, PropKind, PropMeta, SlotMeta};
pub use motion::{MotionPhysicsTable, SpringSpec, Springs, duration_ms, sample};
pub use platform::{Platform, PlatformProfile, WindowDecoration};
pub use primitives::{
    Family, FocusPolicy, MaterialTier, PrimitiveKind, SelectionMode, SurfaceRole, SurfaceSpec,
    TriggerIntent,
};
pub use registry::DlpRegistry;
pub use resolution::{
    FillBinding, SCRIM_ALPHA_CEILING, backdrop_for_material, fill_role_of_literal,
    ink_role_of_literal, material_tier, resolve_material, resolve_tokens, resolve_tokens_from,
    scrim_alpha_for, scrim_alpha_from_stats, tokens_to_resolved,
};
pub use responsive::{
    AspectCategory, ContainerSizeClass, FluidScale, HeightSizeClass, Orientation, ResponsiveValue,
    ViewportMetrics,
};
pub use schema::{
    BoolWidgetStyle, CrossFieldCheckFn, CrossFieldRule, FieldKind, FieldSchema, FormSchema,
    FormValue, SelectOption, SyncCheckFn, SyncRule, TextFormat, export_json_schema,
    validate_text_format,
};
pub use scroll::{ScrollOrientation, ScrollViewProps};
pub use state::{
    ActionPhase, ActionTriggerState, ComboboxState, DateRangeState, DragDropState, FieldState,
    FieldValidation, FormState, MenuState, NumberInputState, OverlayState, PaginationState,
    RangeSliderState, RouteEntry, RouterState, SegmentedSelectionState, SelectionControlState,
    SliderState, StateChange, TabsState, TextFieldState, ToastEntry, ToastQueueState,
    TransientFeedbackState, VirtualAnchor, VirtualWindow, VirtualWindowState,
};
pub use state::{SELECTION_MARKER_PX, selection_label_rgba, selection_marker_rgba};
pub use style::{
    APCA_BODY_MIN_LC, BrandOverlay, BrandStrategy, ControlKind, ControlStyleDelegate,
    ControlVisualState, DefaultStyleDelegate, PaintTokens, PartId, PartStyle, PartStyleDelegate,
    ResolvedBrand, StylePackage, allows_default_submit, apca_lc, default_delegate_for,
    emit_focus_ring, enforce_apca_body_contrast, enforce_hit_target, guard_resolved_material,
    resolve_with_brand,
};
pub use typography::{TextRole, role_weight, text_metrics};
