//! Tier 3 domain recipe kits built outside core crates (`ADR-017` / `ADR-021`).
//!
//! Each kit composes Tier 2 widgets from `forma_rust_dsl` into scenario-ready patterns:
//! - [`admin`]: Enterprise Admin / BI recipes (`StatCard`)
//! - [`agent`]: AI-Native / Agent workspace recipes (`ChatMessageBubble`, `ThinkingDisclosure`, `ToolCallCard`, `HitlApprovalCard`, `PromptComposer`, `ArtifactPreviewCard`, `CitationBadge`)
//! - [`collab`]: Collaborative Docs & Kanban recipes (`KanbanBoard`, `KanbanColumn`, `TaskCard`, `CommentThread`, `PresenceAvatarStack`)
//! - [`forms`]: E-commerce / Finance recipes (`RadioCardGroup`, `CheckoutStepper`, `PriceTag`)
//! - [`ide`]: IDE / DevTools recipes (`PropertyGrid`, `Timeline`)
//! - [`iot`]: IoT / SCADA telemetry recipes (`AlarmBanner`, `TopologyNode`, `PipelineGraph`)
//! - [`media`]: Media / RTC studio recipes (`TransportControls`, `VolumeControl`, `VideoTile`, `ParticipantGrid`, `CallControlBar`, `SubtitleOverlay`)
//! - [`mobile`]: Mobile / Social feed recipes (`SocialFeedCard`)
//! - [`settings`]: System Settings / Onboarding recipes (`SettingsSection`, `SettingsRow`, `Wizard`)

pub mod admin;
pub mod agent;
pub mod collab;
pub mod forms;
pub mod ide;
pub mod iot;
pub mod media;
pub mod mobile;
pub mod settings;

pub use admin::StatCard;
pub use agent::{
    ArtifactPreviewCard, ChatMessageBubble, ChatRole, CitationBadge, HitlApprovalCard,
    PromptComposer, ThinkingDisclosure, ToolCallCard, ToolStatus,
};
pub use collab::{
    CommentEntry, CommentThread, KanbanBoard, KanbanColumn, KanbanTask, PresenceAvatarStack,
    TaskCard,
};
pub use forms::{CheckoutStepper, PriceTag, RadioCardGroup, RadioCardOption};
pub use ide::{PropertyGrid, PropertyRow, Timeline, TimelineTrack};
pub use iot::{AlarmBanner, PipelineGraph, TopologyNode};
pub use media::{
    CallControlBar, ParticipantGrid, SubtitleOverlay, TransportControls, VideoTile, VolumeControl,
};
pub use mobile::SocialFeedCard;
pub use settings::{SettingsRow, SettingsSection, Wizard};
