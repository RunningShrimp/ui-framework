//! Wave 8C story builders for Scenarios 2, 3, and 7 (`ai-agent-workspace`,
//! `ide-devtools-studio`, `kanban-project-board`, `markdown-collab-doc`).

use forma_design::DragDropState;
use forma_kernel::{ColorRole, RiskTier};
use forma_runtime::{ApprovalRequestId, HitlLedger};
use forma_rust_dsl::Align;
use forma_rust_dsl::prelude::{
    Avatar, Badge, BadgeTone, CalendarEvent, CalendarView, CodeView, CommandItem, CommandPalette,
    DockTab, DockTabs, Element, InlineEditableText, MenuBar, RichSpan, SplitPane, StatusBar, Text,
    TextKind, ToolBar, ToolBarItem, View,
};
use forma_syntax::{HighlightLang, IncrementalHighlighter, SyntaxTheme};

use crate::kits::markdown::MarkdownView;
use crate::kits::{
    ArtifactPreviewCard, ChatMessageBubble, ChatRole, CitationBadge, CommentEntry, CommentThread,
    HitlApprovalCard, KanbanBoard, KanbanColumn, KanbanTask, PresenceAvatarStack, PromptComposer,
    PropertyGrid, ThinkingDisclosure, Timeline, TimelineTrack, ToolCallCard, ToolStatus,
};
use crate::knobs::KnobState;

/// Render one of the 4 Wave 8C workbench stories, returning `None` for other story IDs.
pub(crate) fn build_wave8c_story(
    id: &str,
    knobs: &KnobState,
    compact_w: bool,
    card_w: f32,
) -> Option<View> {
    match id {
        "ai-agent-workspace" => Some(build_ai_agent_workspace(knobs, compact_w, card_w)),
        "ide-devtools-studio" => Some(build_ide_devtools_studio(knobs, compact_w, card_w)),
        "kanban-project-board" => Some(build_kanban_project_board(knobs, compact_w, card_w)),
        "markdown-collab-doc" => Some(build_markdown_collab_doc(knobs, compact_w, card_w)),
        _ => None,
    }
}

fn build_ai_agent_workspace(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let show_thinking = knobs.bool_or("show_thinking", true);
    let streaming = knobs.bool_or("streaming", false);
    let approved = knobs.bool_or("approved", false);

    // Real kernel HITL ledger request anchoring the approval card.
    let mut ledger = HitlLedger::new();
    let req_id = ledger
        .request_approval("apply_schema_migration")
        .unwrap_or(ApprovalRequestId(0));

    let hitl_card = HitlApprovalCard::new(
        req_id,
        "apply_schema_migration",
        RiskTier::Destructive,
        "Applies irreversible token schema migration across active themes.",
    )
    .diff_preview("- rgb(22, 163, 74)\n+ ColorRole::Success")
    .approved(approved);

    let transcript = Element::column(6.0)
        .push(
            ChatMessageBubble::new(
                ChatRole::User,
                "Audit the ColorRole migration and prepare the patch.",
            )
            .timestamp("14:20")
            .copy_action("agent:copy:user"),
        )
        .push(
            ThinkingDisclosure::new(
                "Reasoning Trace",
                "Checked crates/forma-kernel/src/extension.rs and confirmed ColorRole::{Success, Warning, Info} satisfy APCA >= 75.",
                184,
                312,
                show_thinking,
            )
            .action("agent:thinking"),
        )
        .push(
            ChatMessageBubble::new(
                ChatRole::Assistant,
                "All feedback tones now map to semantic ColorRole tokens with zero RGB literals.",
            )
            .timestamp("14:21")
            .streaming(streaming)
            .copy_action("agent:copy:asst"),
        )
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .flex_wrap(true)
                .push(Text::caption("Sources:").color_role(ColorRole::TextMuted))
                .push(CitationBadge::new(1, "ADR-021 Semantic Tokens").action("cite:1"))
                .push(CitationBadge::new(2, "core-engine §6.3 HITL").action("cite:2")),
        )
        .push(
            ToolCallCard::new(
                "forma_arch_lint",
                ToolStatus::Succeeded,
                "{\"crates\": 11, \"violations\": 0}",
            )
            .duration_ms(42),
        )
        .push(
            PromptComposer::new("Agent Prompt", "Summarize remaining Wave 8D checks")
                .attachments(["ADR-021.md", "extension.rs"])
                .generating(streaming)
                .actions("agent:send", "agent:stop"),
        );

    let artifact = ArtifactPreviewCard::new(
        "migration-summary.md",
        "Markdown",
        "11 crates checked, 0 violations, APCA |Lc| >= 75 verified.",
    )
    .actions("artifact:open", "artifact:export");

    let mut root = Element::column(6.0).width(card_w);
    if compact_w {
        root = root.push(transcript).push(hitl_card).push(artifact);
    } else {
        let side_panel = Element::column(8.0).push(artifact).push(hitl_card);
        root = root.push(
            SplitPane::new(
                "AgentSplit",
                (card_w * 0.56).max(240.0),
                transcript,
                side_panel,
            )
            .ratio(0.56)
            .handle_action("agent:split"),
        );
    }
    root.into()
}

fn build_ide_devtools_studio(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let ratio = (knobs.number_or("split_ratio", 0.58) as f32).clamp(0.1, 0.9);
    let active_tab_idx = knobs.enum_index_or("active_tab", 0);
    let show_palette = knobs.bool_or("show_palette", false);
    let active_tab = match active_tab_idx {
        1 => "lib",
        2 => "cargo",
        _ => "main",
    };

    let menu = MenuBar::new("IDE Menu", ["File", "Edit", "View", "Run"])
        .active(Some(0))
        .action_prefix("ide:menu");
    let toolbar = ToolBar::new("IDE Toolbar")
        .group(vec![
            ToolBarItem::new("build", "Build").action("ide:build"),
            ToolBarItem::new("test", "Test").action("ide:test"),
        ])
        .group(vec![
            ToolBarItem::new("cmd", "Palette").action("ide:palette:open"),
        ])
        .overflow_action("ide:more");

    let tabs = DockTabs::new(
        "Editor Tabs",
        vec![
            DockTab::new("main", "main.rs"),
            DockTab::new("lib", "lib.rs"),
            DockTab::new("cargo", "Cargo.toml").closeable(false),
        ],
        active_tab,
    )
    .action_prefix("ide:tab")
    .close_prefix("ide:close");

    let code_sample = match active_tab {
        "lib" => "// Public crate exports\npub mod widgets;\npub use widgets::CodeView;\n",
        "cargo" => "{\n  \"name\": \"forma-rust-dsl\",\n  \"zero_deps\": true\n}\n",
        _ => {
            "// Entry point\n#[must_use]\npub fn greet() -> &'static str {\n    let msg = \"FormaUI IDE\";\n    msg\n}"
        }
    };
    let lang = if active_tab == "cargo" {
        HighlightLang::Json
    } else {
        HighlightLang::Rust
    };
    let editor = Element::column(6.0).push(tabs).push(
        CodeView::new("Code Editor", code_sample)
            .line_numbers(true)
            .highlighted_lines(highlight_code_lines(code_sample, lang)),
    );

    let inspector = PropertyGrid::new("Inspector")
        .row(
            "Split Ratio",
            Badge::new(format!("{:.0}%", ratio * 100.0)).tone(BadgeTone::Info),
        )
        .row("Language", Badge::new("Rust").tone(BadgeTone::Accent))
        .row("Unsafe", Badge::new("deny").tone(BadgeTone::Success));

    let timeline = Timeline::new(
        "Frame Timeline",
        vec![
            TimelineTrack::new("Layout P3", 0.05, 0.30, BadgeTone::Info),
            TimelineTrack::new("Paint P5", 0.32, 0.45, BadgeTone::Success),
            TimelineTrack::new("AX Sync P7", 0.72, 0.20, BadgeTone::Warning),
        ],
        0.42,
    )
    .width((card_w - 36.0).clamp(180.0, 420.0))
    .scrub_prefix("ide:scrub");

    let status = StatusBar::new("IDE Status Bar")
        .leading(Badge::new("main").tone(BadgeTone::Accent))
        .leading(Text::caption("0 errors").color_role(ColorRole::TextMuted))
        .trailing(Text::caption("Ln 4, Col 12").color_role(ColorRole::TextMuted))
        .trailing(Text::caption("UTF-8").color_role(ColorRole::TextMuted));

    let mut root = Element::column(if compact_w { 8.0 } else { 10.0 })
        .width(card_w)
        .push(menu)
        .push(toolbar);
    if compact_w {
        root = root.push(editor).push(inspector);
    } else {
        root = root.push(
            SplitPane::new("IdeSplit", (card_w * ratio).max(160.0), editor, inspector)
                .ratio(ratio)
                .handle_action("ide:split"),
        );
    }
    root = root.push(timeline);
    if show_palette {
        root = root.push(
            CommandPalette::new(
                "IDE Command Palette",
                "",
                vec![
                    CommandItem::new("fmt", "Format Document")
                        .category("Edit")
                        .shortcut("Shift+Alt+F"),
                    CommandItem::new("test", "Run Workspace Tests")
                        .category("Build")
                        .shortcut("Cmd+T"),
                    CommandItem::new("lint", "Run Arch Lint")
                        .category("Check")
                        .shortcut("Cmd+L"),
                ],
            )
            .width((card_w - 20.0).clamp(240.0, 480.0))
            .close_action("ide:palette:close")
            .select_action_prefix("ide:cmd"),
        );
    }
    root.push(status).into()
}

fn build_kanban_project_board(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let shift = (knobs.number_or("moved_tasks", 0.0).round() as usize).min(2);
    let resolved = knobs.bool_or("thread_resolved", false);

    let mut todo = vec![
        KanbanTask::new("t1", "Audit AxStates bits", "Ada", BadgeTone::Info, "P1"),
        KanbanTask::new("t2", "Ship CalendarView", "Grace", BadgeTone::Accent, "P0"),
    ];
    let mut in_prog = vec![KanbanTask::new(
        "t3",
        "Wire HitlLedger card",
        "Linus",
        BadgeTone::Warning,
        "P0",
    )];
    let mut done = vec![KanbanTask::new(
        "t4",
        "Split widgets/ modules",
        "Ken",
        BadgeTone::Success,
        "Done",
    )];
    // Live move knob/button shifts tasks from Todo -> In Progress -> Done.
    if shift >= 1
        && let Some(task) = todo.pop()
    {
        in_prog.push(task);
    }
    if shift >= 2
        && let Some(task) = in_prog.pop()
    {
        done.push(task);
    }

    let mut dnd = DragDropState::new();
    dnd.begin(0, 0);
    dnd.hover(1, 0);

    let board = KanbanBoard::new(
        "Wave 8C Board",
        vec![
            KanbanColumn::new(0, "Todo", todo).wip_limit(3),
            KanbanColumn::new(1, "In Progress", in_prog).wip_limit(2),
            KanbanColumn::new(2, "Done", done),
        ],
        &dnd,
    )
    .column_width(if compact_w {
        (card_w - 20.0).max(160.0)
    } else {
        190.0
    })
    .move_prefix("kb:move");

    let presence = PresenceAvatarStack::new(
        "Active Collaborators",
        vec![
            Avatar::new("Ada Lovelace").status(BadgeTone::Success),
            Avatar::new("Grace Hopper").status(BadgeTone::Success),
            Avatar::new("Linus Torvalds"),
            Avatar::new("Ken Thompson"),
        ],
        3,
        3,
    );

    let thread = CommentThread::new(
        "Board Review",
        vec![
            CommentEntry::new(
                "c1",
                "Ada Lovelace",
                "Move actions keep keyboard and mobile parity with drag-drop.",
                "2m ago",
            )
            .reply(CommentEntry::new(
                "c2",
                "Grace Hopper",
                "Confirmed WIP warning badge switches to ColorRole::Warning.",
                "1m ago",
            )),
        ],
    )
    .resolved(resolved)
    .actions("cmt:reply", "cmt:resolve");

    Element::column(if compact_w { 6.0 } else { 4.0 })
        .width(card_w)
        .push(presence)
        .push(board)
        .push(thread)
        .into()
}

fn build_markdown_collab_doc(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let editing = knobs.bool_or("editing_title", false);
    let selected_day = knobs
        .number_or("selected_day", 27.0)
        .round()
        .clamp(1.0, 31.0) as u32;
    let resolved = knobs.bool_or("thread_resolved", false);

    let title = InlineEditableText::new("Document Title", "Wave 8C Architecture Notes", editing)
        .edit_action("doc:edit")
        .save_action("doc:save")
        .cancel_action("doc:cancel");

    let markdown = "\
# Collaborative Design Spec
Wave 8C unifies semantic widgets with zero external parser dependencies.
- Headings, lists, blockquotes, and callouts
- Syntax-colored fenced code blocks
> [!IMPORTANT]
> Feedback colors must resolve through ColorRole tokens only.
> [!WARNING]
> Do not bypass HitlLedger for destructive agent actions.
```rust
pub fn render_doc() -> &'static str {
    let ok = \"semantic\";
    ok
}
```";

    let doc = MarkdownView::new("Collab Markdown Doc", markdown).code_line_numbers(true);
    let cal = CalendarView::new("Milestone Calendar", 2026, 12)
        .selected_day(Some(selected_day))
        .events(vec![
            CalendarEvent::new(15, "Beta Freeze", BadgeTone::Warning),
            CalendarEvent::new(27, "Wave 8C Gate", BadgeTone::Success),
            CalendarEvent::new(30, "Release Tag", BadgeTone::Info),
        ])
        .day_action_prefix("cal:day")
        .nav_actions("cal:prev", "cal:next");

    let comments = CommentThread::new(
        "Doc Comments",
        vec![CommentEntry::new(
            "d1",
            "Grace Hopper",
            "Callout banners render with Role::Alert for screen readers.",
            "5m ago",
        )],
    )
    .resolved(resolved)
    .actions("cmt:reply", "cmt:resolve");

    Element::column(if compact_w { 8.0 } else { 10.0 })
        .width(card_w)
        .push(title)
        .push(doc)
        .push(cal)
        .push(comments)
        .into()
}

fn highlight_code_lines(code: &str, lang: HighlightLang) -> Vec<Vec<RichSpan>> {
    let lines: Vec<String> = code.lines().map(ToOwned::to_owned).collect();
    let mut highlighter = IncrementalHighlighter::new(lang);
    highlighter.set_document(lang, lines.clone());
    let caption_size = TextKind::Caption.style().0;
    (0..lines.len())
        .map(|idx| {
            highlighter
                .line_spans(idx, caption_size, SyntaxTheme::DarkPlus, &[], "", None)
                .into_iter()
                .map(|s| RichSpan {
                    start: s.start,
                    end: s.end,
                    weight: s.weight,
                    size: s.size,
                    color: s.color,
                    italic: s.italic,
                    underline: s.underline,
                    background: s.background,
                })
                .collect()
        })
        .collect()
}
