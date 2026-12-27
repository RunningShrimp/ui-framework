//! AI-Native / Agent workspace domain recipes (Scenario 3, `ADR-017` / `ADR-021`).
//!
//! Includes `ChatMessageBubble`, `ThinkingDisclosure`, `ToolCallCard`,
//! `HitlApprovalCard` (wired directly to `forma_kernel::HitlLedger`),
//! `PromptComposer`, `ArtifactPreviewCard`, and `CitationBadge`.

use forma_kernel::{
    ApprovalRequestId, ColorRole, FormaError, HitlApprovalProof, HitlLedger, InputSource, RiskTier,
    Role, Stroke,
};
use forma_runtime::FrameEngine;
use forma_rust_dsl::prelude::{
    Accordion, AgentActionTool, Badge, BadgeTone, Button, Card, Chip, CodeView, Element, Input,
    Mounted, SyntaxLang, Text, View,
};
use forma_rust_dsl::{Align, Direction, Justify};

/// Sender role for a chat transcript bubble.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ChatRole {
    /// Human user prompt.
    User,
    /// AI assistant response.
    #[default]
    Assistant,
    /// System/status transcript notice.
    System,
}

/// Chat message bubble with role alignment, streaming badge, timestamp, and copy action.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatMessageBubble {
    /// Message sender role.
    pub role: ChatRole,
    /// Message body text.
    pub content: String,
    /// Optional timestamp string (e.g. `"14:22"`).
    pub timestamp: Option<String>,
    /// Whether tokens are still streaming.
    pub streaming: bool,
    /// Optional copy button action name.
    pub copy_action: Option<String>,
}

impl ChatMessageBubble {
    /// Create a new chat message bubble.
    #[must_use]
    pub fn new(role: ChatRole, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            timestamp: None,
            streaming: false,
            copy_action: None,
        }
    }

    /// Set display timestamp.
    #[must_use]
    pub fn timestamp(mut self, ts: impl Into<String>) -> Self {
        self.timestamp = Some(ts.into());
        self
    }

    /// Mark message as actively streaming.
    #[must_use]
    pub fn streaming(mut self, streaming: bool) -> Self {
        self.streaming = streaming;
        self
    }

    /// Attach a copy button action name.
    #[must_use]
    pub fn copy_action(mut self, action: impl Into<String>) -> Self {
        self.copy_action = Some(action.into());
        self
    }

    /// Expand into an aligned message bubble row.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (label, tone, justify, fill) = match self.role {
            ChatRole::User => ("You", BadgeTone::Accent, Justify::End, ColorRole::Elevated),
            ChatRole::Assistant => (
                "Assistant",
                BadgeTone::Info,
                Justify::Start,
                ColorRole::Surface,
            ),
            ChatRole::System => (
                "System",
                BadgeTone::Neutral,
                Justify::Center,
                ColorRole::Background,
            ),
        };
        let mut header = Element::row(6.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(
                Element::row(6.0)
                    .align(Align::Center)
                    .push(Badge::new(label).tone(tone))
                    .push(if self.streaming {
                        Badge::new("Streaming").tone(BadgeTone::Warning)
                    } else {
                        Badge::new(self.timestamp.as_deref().unwrap_or("Now"))
                            .tone(BadgeTone::Neutral)
                    }),
            );
        if let Some(ref action) = self.copy_action {
            header = header.push(
                Element::new(Role::Button, format!("Copy {label} message"))
                    .padding_xy(6.0, 2.0)
                    .radii([4.0; 4])
                    .fill_role(ColorRole::Background)
                    .action(action.clone())
                    .push(Text::caption("Copy").color_role(ColorRole::TextMuted)),
            );
        }
        let bubble = Element::new(Role::Generic, format!("{label} message"))
            .direction(Direction::Column)
            .with_gap(4.0)
            .padding(10.0)
            .radii([10.0; 4])
            .fill_role(fill)
            .border(Stroke {
                width: 1.0,
                color: forma_design::dlp::DefaultPack.tokens().colors.border,
            })
            .push(header)
            .push(Text::new(&self.content).color_role(ColorRole::Text));
        Element::row(0.0).justify(justify).push(bubble)
    }
}

impl From<ChatMessageBubble> for View {
    fn from(value: ChatMessageBubble) -> Self {
        View::Element(value.to_element())
    }
}

/// Collapsible reasoning disclosure wrapping [`Accordion`] with elapsed ms & token badges.
#[derive(Clone, Debug, PartialEq)]
pub struct ThinkingDisclosure {
    /// Heading label.
    pub title: String,
    /// Reasoning trace text.
    pub reasoning: String,
    /// Elapsed milliseconds.
    pub elapsed_ms: u32,
    /// Token count.
    pub tokens: u32,
    /// Whether expanded.
    pub expanded: bool,
    /// Optional toggle action name.
    pub action: Option<String>,
}

impl ThinkingDisclosure {
    /// Create a reasoning disclosure card.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        reasoning: impl Into<String>,
        elapsed_ms: u32,
        tokens: u32,
        expanded: bool,
    ) -> Self {
        Self {
            title: title.into(),
            reasoning: reasoning.into(),
            elapsed_ms,
            tokens,
            expanded,
            action: None,
        }
    }

    /// Attach expand/collapse toggle action.
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// Expand into an `Accordion` accompanied by elapsed ms and token badges.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut acc = Accordion::new(&self.title, self.expanded).push(
            Element::column(6.0)
                .push(
                    Element::row(6.0)
                        .push(Badge::new(format!("{} ms", self.elapsed_ms)).tone(BadgeTone::Info))
                        .push(Badge::new(format!("{} tok", self.tokens)).tone(BadgeTone::Neutral)),
                )
                .push(Text::caption(&self.reasoning).color_role(ColorRole::TextMuted)),
        );
        if let Some(ref action) = self.action {
            acc = acc.action(action.clone());
        }
        acc.to_element()
    }
}

impl From<ThinkingDisclosure> for View {
    fn from(value: ThinkingDisclosure) -> Self {
        View::Element(value.to_element())
    }
}

/// Execution state for an agent tool invocation.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ToolStatus {
    /// Queued and awaiting execution.
    #[default]
    Pending,
    /// Currently running.
    Running,
    /// Completed successfully.
    Succeeded,
    /// Terminated with an error.
    Failed,
}

impl ToolStatus {
    fn label_and_tone(self) -> (&'static str, BadgeTone) {
        match self {
            Self::Pending => ("Pending", BadgeTone::Neutral),
            Self::Running => ("Running", BadgeTone::Warning),
            Self::Succeeded => ("Succeeded", BadgeTone::Success),
            Self::Failed => ("Failed", BadgeTone::Danger),
        }
    }
}

/// Agent tool invocation card displaying tool name, status, arguments, and duration.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCallCard {
    /// Tool identifier name.
    pub tool_name: String,
    /// Execution status.
    pub status: ToolStatus,
    /// Compact arguments snippet.
    pub args_snippet: String,
    /// Optional duration in milliseconds.
    pub duration_ms: Option<u32>,
}

impl ToolCallCard {
    /// Create a new tool call card.
    #[must_use]
    pub fn new(
        tool_name: impl Into<String>,
        status: ToolStatus,
        args_snippet: impl Into<String>,
    ) -> Self {
        Self {
            tool_name: tool_name.into(),
            status,
            args_snippet: args_snippet.into(),
            duration_ms: None,
        }
    }

    /// Attach execution duration (ms).
    #[must_use]
    pub fn duration_ms(mut self, ms: u32) -> Self {
        self.duration_ms = Some(ms);
        self
    }

    /// Expand into a bordered tool invocation card.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (status_label, tone) = self.status.label_and_tone();
        let mut badges = Element::row(6.0)
            .align(Align::Center)
            .push(Badge::new(status_label).tone(tone));
        if let Some(ms) = self.duration_ms {
            badges = badges.push(Badge::new(format!("{ms} ms")).tone(BadgeTone::Neutral));
        }
        Card::new(format!("Tool: {}", self.tool_name))
            .push(
                Element::row(8.0)
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .push(Text::new(&self.tool_name).color_role(ColorRole::Text))
                    .push(badges),
            )
            .push(
                CodeView::new(format!("{} args", self.tool_name), &self.args_snippet)
                    .language(SyntaxLang::Json),
            )
            .to_element()
    }
}

impl From<ToolCallCard> for View {
    fn from(value: ToolCallCard) -> Self {
        View::Element(value.to_element())
    }
}

/// Human-in-the-loop approval card bound directly to [`HitlLedger`] (`core-engine §6.3`).
///
/// The `Approve` button is registered with [`Button::destructive`] (`ActionIntent::Destructive`)
/// and [`AgentActionTool`] (`RiskTier`), and must be armed with [`arm_hitl_shield`] after mount
/// so kernel `EventBus` blocks every `InputSource::Agent` synthetic click.
#[derive(Clone, Debug, PartialEq)]
pub struct HitlApprovalCard {
    /// Kernel HITL ledger request identifier.
    pub request_id: ApprovalRequestId,
    /// Tool name requested by the agent.
    pub tool_name: String,
    /// Risk tier classification.
    pub risk: RiskTier,
    /// Human-readable description of the operation.
    pub description: String,
    /// Optional diff or command preview snippet.
    pub diff_preview: Option<String>,
    /// Approve action name (protected by the kernel approval shield).
    pub approve_action: String,
    /// Reject action name.
    pub reject_action: String,
    /// Whether the request has already been resolved.
    pub approved: bool,
}

impl HitlApprovalCard {
    /// Create a new HITL approval card linked to a [`HitlLedger`] request ID.
    #[must_use]
    pub fn new(
        request_id: ApprovalRequestId,
        tool_name: impl Into<String>,
        risk: RiskTier,
        description: impl Into<String>,
    ) -> Self {
        let tool = tool_name.into();
        Self {
            request_id,
            approve_action: format!("hitl:approve:{}", request_id.0),
            reject_action: format!("hitl:reject:{}", request_id.0),
            tool_name: tool,
            risk,
            description: description.into(),
            diff_preview: None,
            approved: false,
        }
    }

    /// Attach a diff/command preview snippet.
    #[must_use]
    pub fn diff_preview(mut self, preview: impl Into<String>) -> Self {
        self.diff_preview = Some(preview.into());
        self
    }

    /// Override approve/reject action names.
    #[must_use]
    pub fn actions(mut self, approve: impl Into<String>, reject: impl Into<String>) -> Self {
        self.approve_action = approve.into();
        self.reject_action = reject.into();
        self
    }

    /// Mark whether the request has already been approved and redeemed.
    #[must_use]
    pub fn approved(mut self, approved: bool) -> Self {
        self.approved = approved;
        self
    }

    /// Arm the kernel approval shield on the mounted `Approve` button node.
    #[must_use]
    pub fn arm_shield(&self, engine: &mut FrameEngine, mounted: &Mounted) -> bool {
        if let Some(action_ref) = mounted
            .actions
            .iter()
            .find(|a| a.name == self.approve_action)
        {
            engine.arm_approval_shield([action_ref.node]);
            true
        } else {
            false
        }
    }

    /// Attempt to confirm the pending [`HitlLedger`] request for the given [`InputSource`].
    ///
    /// # Errors
    /// Returns [`FormaError::HitlApprovalRequired`] if `source != InputSource::Human` or if the
    /// request is no longer pending.
    pub fn confirm(
        &self,
        ledger: &mut HitlLedger,
        source: InputSource,
    ) -> Result<HitlApprovalProof, FormaError> {
        ledger.confirm(self.request_id, source)
    }

    /// Expand into an approval card carrying a `View::Button` with `ActionIntent::Destructive`
    /// and `AgentActionTool` metadata intact for `mount`.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (risk_label, risk_tone) = match self.risk {
            RiskTier::ReadOnly => ("ReadOnly", BadgeTone::Info),
            RiskTier::ReversibleMutation => ("Reversible", BadgeTone::Warning),
            RiskTier::Destructive => ("Destructive", BadgeTone::Danger),
        };
        let mut card = Card::new(format!("HITL Approval #{}", self.request_id.0))
            .accent_border(true)
            .push(
                Element::row(6.0)
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .flex_wrap(true)
                    .push(
                        Text::new(format!("Tool: {}", self.tool_name)).color_role(ColorRole::Text),
                    )
                    .push(
                        Element::row(6.0)
                            .push(Badge::new(format!("REQ #{}", self.request_id.0)))
                            .push(Badge::new(risk_label).tone(risk_tone)),
                    ),
            )
            .push(Text::caption(&self.description).color_role(ColorRole::TextMuted));
        if let Some(ref diff) = self.diff_preview {
            card = card.push(CodeView::new("Approval Diff", diff).language(SyntaxLang::Rust));
        }
        if self.approved {
            card = card.push(Badge::new("Approved & Redeemed").tone(BadgeTone::Success));
        } else {
            // Push raw Button views (not `.to_element()`) so `mount` records `agent_actions` & `actions`.
            let approve_btn = Button::new(format!("Approve {}", self.tool_name))
                .destructive()
                .action(&self.approve_action)
                .agent_action(
                    AgentActionTool::new(&self.tool_name, self.risk).description(&self.description),
                );
            let reject_btn =
                Button::new(format!("Reject {}", self.tool_name)).action(&self.reject_action);
            card = card.push(
                Element::row(8.0)
                    .align(Align::Center)
                    .flex_wrap(true)
                    .push(approve_btn)
                    .push(reject_btn),
            );
        }
        card.to_element()
    }
}

impl From<HitlApprovalCard> for View {
    fn from(value: HitlApprovalCard) -> Self {
        View::Element(value.to_element())
    }
}

/// Prompt composer with multi-line-ready input, attachment chips, and Send/Stop button.
#[derive(Clone, Debug, PartialEq)]
pub struct PromptComposer {
    /// Accessible name.
    pub name: String,
    /// Current draft prompt text.
    pub draft: String,
    /// Attached context filenames/chips.
    pub attachments: Vec<String>,
    /// Whether the assistant is currently generating.
    pub generating: bool,
    /// Send button action name.
    pub send_action: Option<String>,
    /// Stop button action name.
    pub stop_action: Option<String>,
}

impl PromptComposer {
    /// Create a new prompt composer.
    #[must_use]
    pub fn new(name: impl Into<String>, draft: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            draft: draft.into(),
            attachments: Vec::new(),
            generating: false,
            send_action: None,
            stop_action: None,
        }
    }

    /// Add attachment chip labels.
    #[must_use]
    pub fn attachments(mut self, files: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.attachments = files.into_iter().map(Into::into).collect();
        self
    }

    /// Set whether generation is active (switches Send to Stop).
    #[must_use]
    pub fn generating(mut self, generating: bool) -> Self {
        self.generating = generating;
        self
    }

    /// Bind Send and Stop action names.
    #[must_use]
    pub fn actions(mut self, send: impl Into<String>, stop: impl Into<String>) -> Self {
        self.send_action = Some(send.into());
        self.stop_action = Some(stop.into());
        self
    }

    /// Expand into a bordered composer container.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut col = Card::new(&self.name);
        if !self.attachments.is_empty() {
            let mut chips = Element::row(4.0).flex_wrap(true);
            for att in &self.attachments {
                chips = chips.push(Chip::new(att).tone(BadgeTone::Info));
            }
            col = col.push(chips);
        }
        let btn = if self.generating {
            let mut b = Button::new("Stop").destructive();
            if let Some(ref action) = self.stop_action {
                b = b.action(action.clone());
            }
            b
        } else {
            let mut b = Button::new("Send");
            if let Some(ref action) = self.send_action {
                b = b.action(action.clone());
            }
            b
        };
        col = col.push(
            Element::row(8.0)
                .align(Align::Center)
                .flex_wrap(true)
                .push(Input::new(&self.name, &self.draft).placeholder("Ask the agent..."))
                .push(btn),
        );
        col.to_element()
    }
}

impl From<PromptComposer> for View {
    fn from(value: PromptComposer) -> Self {
        View::Element(value.to_element())
    }
}

/// Generated artifact preview card with kind badge, excerpt, and Open/Export actions.
#[derive(Clone, Debug, PartialEq)]
pub struct ArtifactPreviewCard {
    /// Artifact title.
    pub title: String,
    /// Kind label (e.g. `"Rust"`, `"Diagram"`, `"Spec"`).
    pub kind: String,
    /// Short preview excerpt.
    pub excerpt: String,
    /// Optional open action name.
    pub open_action: Option<String>,
    /// Optional export action name.
    pub export_action: Option<String>,
}

impl ArtifactPreviewCard {
    /// Create a new artifact preview card.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        kind: impl Into<String>,
        excerpt: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            kind: kind.into(),
            excerpt: excerpt.into(),
            open_action: None,
            export_action: None,
        }
    }

    /// Bind Open and Export action names.
    #[must_use]
    pub fn actions(mut self, open: impl Into<String>, export: impl Into<String>) -> Self {
        self.open_action = Some(open.into());
        self.export_action = Some(export.into());
        self
    }

    /// Expand into a `Card` with preview excerpt and action buttons.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut open_btn = Element::new(Role::Button, format!("Open {}", self.title))
            .padding_xy(8.0, 4.0)
            .radii([6.0; 4])
            .fill_role(ColorRole::Accent)
            .push(Text::caption("Open").color_role(ColorRole::OnAccent));
        if let Some(ref action) = self.open_action {
            open_btn = open_btn.action(action.clone());
        }
        let mut export_btn = Element::new(Role::Button, format!("Export {}", self.title))
            .padding_xy(8.0, 4.0)
            .radii([6.0; 4])
            .fill_role(ColorRole::Surface)
            .push(Text::caption("Export").color_role(ColorRole::Text));
        if let Some(ref action) = self.export_action {
            export_btn = export_btn.action(action.clone());
        }
        Card::new(&self.title)
            .push(
                Element::row(6.0)
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .push(Text::new(&self.title).color_role(ColorRole::Text))
                    .push(Badge::new(&self.kind).tone(BadgeTone::Accent)),
            )
            .push(Text::caption(&self.excerpt).color_role(ColorRole::TextMuted))
            .push(Element::row(6.0).push(open_btn).push(export_btn))
            .to_element()
    }
}

impl From<ArtifactPreviewCard> for View {
    fn from(value: ArtifactPreviewCard) -> Self {
        View::Element(value.to_element())
    }
}

/// Inline numbered citation badge `[N]` with source title hint.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CitationBadge {
    /// 1-based citation number.
    pub number: usize,
    /// Referenced source title.
    pub source_title: String,
    /// Optional click action name.
    pub action: Option<String>,
}

impl CitationBadge {
    /// Create a new citation badge.
    #[must_use]
    pub fn new(number: usize, source_title: impl Into<String>) -> Self {
        Self {
            number,
            source_title: source_title.into(),
            action: None,
        }
    }

    /// Attach click action name.
    #[must_use]
    pub fn action(mut self, action: impl Into<String>) -> Self {
        self.action = Some(action.into());
        self
    }

    /// Expand into an inline citation button.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut el = Element::new(
            Role::Button,
            format!("Citation {}: {}", self.number, self.source_title),
        )
        .padding_xy(6.0, 2.0)
        .radii([4.0; 4])
        .fill_role(ColorRole::Surface)
        .push(Text::caption(format!("[{}]", self.number)).color_role(ColorRole::Accent));
        if let Some(ref action) = self.action {
            el = el.action(action.clone());
        }
        el
    }
}

impl From<CitationBadge> for View {
    fn from(value: CitationBadge) -> Self {
        View::Element(value.to_element())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::cell::RefCell;
    use std::rc::Rc;

    use forma_kernel::{ActionIntent, EventType, ReactiveGraph};
    use forma_layout::{Point, Size};
    use forma_runtime::EngineInput;
    use forma_rust_dsl::mount::{bind, mount, sync_semantics};

    use super::*;

    #[test]
    fn hitl_approval_card_blocks_agent_allows_human() {
        let mut ledger = HitlLedger::new();
        let req_id = ledger.request_approval("drop_staging_db").unwrap();
        let card = HitlApprovalCard::new(
            req_id,
            "drop_staging_db",
            RiskTier::Destructive,
            "Drops staging database snapshot before migration.",
        )
        .diff_preview("DROP TABLE staging_events;");

        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 400.0,
        });
        let graph = ReactiveGraph::new();
        let _owner = graph.owner();
        let mounted = mount(&mut engine, None, &View::from(card.clone())).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();

        // Approve button must expose ActionIntent::Destructive and agent_action metadata.
        let approve_ref = mounted
            .actions
            .iter()
            .find(|a| a.name == card.approve_action)
            .expect("approve action mounted");
        assert_eq!(
            engine.action_intent(approve_ref.node),
            Some(ActionIntent::Destructive)
        );
        assert!(
            mounted
                .agent_actions
                .iter()
                .any(|aa| { aa.name == "drop_staging_db" && aa.risk == RiskTier::Destructive })
        );

        // Arm the kernel HITL approval shield on the Approve button node.
        assert!(card.arm_shield(&mut engine, &mounted));
        assert!(engine.is_protected(approve_ref.node));

        // Bind a listener that attempts to redeem only when triggered.
        let clicks = Rc::new(RefCell::new(0u32));
        let sink = Rc::clone(&clicks);
        bind(&mut engine, approve_ref, move || {
            *sink.borrow_mut() += 1;
        })
        .unwrap();

        // Layout once so GeometryIndex has the Approve button's hit rect.
        engine.tick(&graph, mounted.root).unwrap();
        let rect = engine.world_rect(approve_ref.node).expect("approve rect");
        let cx = rect.x + rect.width * 0.5;
        let cy = rect.y + rect.height * 0.5;

        // 1. Agent synthetic click MUST be 100% blocked by kernel shield.
        let agent_down = EngineInput {
            event_type: EventType::PointerDown,
            source: InputSource::Agent,
            at: Point { x: cx, y: cy },
            delta: 0.0,
            key: None,
            shift: false,
        };
        let agent_up = EngineInput {
            event_type: EventType::PointerUp,
            ..agent_down
        };
        let agent_err = engine
            .tick_with_inputs(&graph, mounted.root, &[agent_down, agent_up])
            .unwrap_err();
        assert!(
            matches!(agent_err, FormaError::SyntheticInputBlocked { node } if node == approve_ref.node),
            "expected SyntheticInputBlocked on approve button, got {agent_err:?}"
        );
        assert_eq!(
            *clicks.borrow(),
            0,
            "InputSource::Agent synthetic click must be blocked by HITL shield"
        );
        // Ledger must likewise reject Agent confirmation and keep request pending.
        let err = card.confirm(&mut ledger, InputSource::Agent).unwrap_err();
        assert!(matches!(err, FormaError::HitlApprovalRequired { .. }));
        assert_eq!(ledger.pending_len(), 1);

        // 2. Human click MUST pass shield and redeem one-time proof cleanly.
        let human_down = EngineInput {
            event_type: EventType::PointerDown,
            source: InputSource::Human,
            at: Point { x: cx, y: cy },
            delta: 0.0,
            key: None,
            shift: false,
        };
        let human_up = EngineInput {
            event_type: EventType::PointerUp,
            ..human_down
        };
        engine
            .tick_with_inputs(&graph, mounted.root, &[human_down, human_up])
            .unwrap();
        assert_eq!(
            *clicks.borrow(),
            1,
            "InputSource::Human click must succeed on HITL approval button"
        );
        let proof = card.confirm(&mut ledger, InputSource::Human).unwrap();
        assert_eq!(ledger.pending_len(), 0);
        ledger.redeem(&proof).unwrap();
        // One-time replay MUST fail.
        assert!(ledger.redeem(&proof).is_err());
    }
}
