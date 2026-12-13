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
#![forbid(unsafe_code)]

extern crate alloc;

pub mod dlp;
pub mod environment;
pub mod motion;
pub mod platform;
pub mod primitives;
pub mod resolution;
pub mod scroll;
pub mod state;
pub mod typography;

pub use dlp::{
    Anatomy, AppleHigPack, ButtonOrder, CjkPack, Colors, DefaultPack, DesignLanguagePack,
    FocusKind, FocusStyle, GnomeAdwaitaPack, HarmonyMobilePack, HarmonyPcPack, HighContrastPack,
    M3ExpressivePack, MaterialSpec, Motion, PrimaryModifier, ScrollPhysics, SlotDirective,
    SpacingScale, Tokens, TypeScale, VisualState, WebAdaptivePack, contrast_ratio, pack,
};
pub use environment::{
    ActiveInputMode, AdaptiveResolution, ContrastMode, EnvironmentInput, GpuTier, NavigationMode,
    PointerPrecision, WindowSizeClass, resolve,
};
pub use motion::{MotionPhysicsTable, SpringSpec, Springs};
pub use platform::{Platform, PlatformProfile, WindowDecoration};
pub use primitives::{
    Family, FocusPolicy, MaterialTier, PrimitiveKind, SelectionMode, SurfaceRole, SurfaceSpec,
    TriggerIntent,
};
pub use resolution::{
    FillBinding, SCRIM_ALPHA_CEILING, backdrop_for_material, fill_role_of_literal,
    ink_role_of_literal, material_tier, resolve_material, resolve_tokens, resolve_tokens_from,
    scrim_alpha_for, scrim_alpha_from_stats, tokens_to_resolved,
};
pub use scroll::{ScrollOrientation, ScrollViewProps};
pub use state::{
    ActionPhase, ActionTriggerState, OverlayState, SegmentedSelectionState, SelectionControlState,
    SliderState, StateChange, TabsState, TextFieldState, TransientFeedbackState,
};
pub use state::{SELECTION_MARKER_PX, selection_label_rgba, selection_marker_rgba};
pub use typography::{TextRole, role_weight, text_metrics};
