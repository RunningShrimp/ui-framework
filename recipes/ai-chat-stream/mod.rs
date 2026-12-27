//! AI-Native / Agent workspace domain recipe (`ADR-017` / `ADR-021`).
//!
//! Feature slice: {{SLICE}}
//!
//! Includes `ChatMessageBubble`, `ThinkingDisclosure`, `ToolCallCard`,
//! `HitlApprovalCard` (wired directly to `forma_kernel::HitlLedger`),
//! `PromptComposer`, `ArtifactPreviewCard`, and `CitationBadge`.

pub mod state;
pub mod view;

pub use state::ChatStreamState;
pub use view::{
    ArtifactPreviewCard, ChatMessageBubble, ChatRole, CitationBadge, HitlApprovalCard,
    PromptComposer, ThinkingDisclosure, ToolCallCard, ToolStatus,
};
