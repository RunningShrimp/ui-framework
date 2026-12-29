//! Tier 3 domain recipe kits built outside core crates (`ADR-017` / `ADR-021`).
//!
//! Four former workbench kits (`admin`, `agent`, `iot`, `settings`) are now migrated
//! into repo-root ejectable `recipes/` and mounted here with zero duplicated code:
//! - `dashboard-kpi`: Enterprise Admin / BI & IoT / SCADA recipes (`StatCard`, `AlarmBanner`, `TopologyNode`, `PipelineGraph`)
//! - `ai-chat-stream`: AI-Native / Agent workspace recipes (`ChatMessageBubble`, `ThinkingDisclosure`, `ToolCallCard`, `HitlApprovalCard`, `PromptComposer`, `ArtifactPreviewCard`, `CitationBadge`)
//! - `settings-shell`: System Settings / Onboarding recipes (`SettingsSection`, `SettingsRow`, `Wizard`)
//!
//! Remaining workbench-only kits:
//! - [`charts`]: Zero-dep vector chart recipes (`Sparkline`, `RealtimeSparkline`, `BarChart`, `LineSeries`, `LineChart`, `DonutSegment`, `DonutChart`, `Gauge`, `LevelMeter`, `WaveformView`)
//! - [`collab`]: Collaborative Docs & Kanban recipes (`KanbanBoard`, `KanbanColumn`, `TaskCard`, `CommentThread`, `PresenceAvatarStack`)
//! - [`forms`]: E-commerce / Finance recipes (`RadioCardGroup`, `CheckoutStepper`, `PriceTag`)
//! - [`ide`]: IDE / DevTools recipes (`PropertyGrid`, `Timeline`)
//! - [`markdown`]: Markdown block/inline parser & view recipe (`MarkdownView`, `MarkdownBlock`, `ParsedInline`, `parse_inline_markdown`, `parse_markdown_blocks`)
//! - [`media`]: Media / RTC studio recipes (`TransportControls`, `VolumeControl`, `VideoTile`, `ParticipantGrid`, `CallControlBar`, `SubtitleOverlay`)
//! - [`mobile`]: Mobile / Social feed recipes (`SocialFeedCard`)

#[path = "../../../../recipes/charts/mod.rs"]
pub mod charts;
pub mod collab;
pub mod forms;
pub mod ide;
#[path = "../../../../recipes/markdown/mod.rs"]
pub mod markdown;
pub mod media;
pub mod mobile;

#[path = "../../../../recipes/ai-chat-stream/mod.rs"]
mod ai_chat_stream_recipe;
#[path = "../../../../recipes/dashboard-kpi/mod.rs"]
mod dashboard_kpi_recipe;
#[path = "../../../../recipes/settings-shell/mod.rs"]
mod settings_shell_recipe;

pub use ai_chat_stream_recipe::{
    ArtifactPreviewCard, ChatMessageBubble, ChatRole, ChatStreamState, CitationBadge,
    HitlApprovalCard, PromptComposer, ThinkingDisclosure, ToolCallCard, ToolStatus,
};
pub use collab::{
    CommentEntry, CommentThread, KanbanBoard, KanbanColumn, KanbanTask, PresenceAvatarStack,
    TaskCard,
};
pub use dashboard_kpi_recipe::{
    AlarmBanner, DashboardKpiState, PipelineGraph, StatCard, TopologyNode,
};
pub use forms::{CheckoutStepper, PriceTag, RadioCardGroup, RadioCardOption};
pub use ide::{PropertyGrid, PropertyRow, Timeline, TimelineTrack};
pub use media::{
    CallControlBar, ParticipantGrid, SubtitleOverlay, TransportControls, VideoTile, VolumeControl,
};
pub use mobile::SocialFeedCard;
pub use settings_shell_recipe::{SettingsRow, SettingsSection, SettingsShellState, Wizard};

#[cfg(test)]
#[allow(clippy::duplicate_mod)]
#[path = "../../../../recipes/ai-chat-stream/behavior_test.rs"]
mod ai_chat_stream_behavior_test;
