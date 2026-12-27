//! Collaborative Docs & Kanban domain recipes (Scenario 7, `ADR-017` / `ADR-021`):
//! `KanbanTask`, `TaskCard`, `KanbanColumn`, `KanbanBoard`, `CommentEntry`,
//! `CommentThread`, `PresenceAvatarStack`.

use forma_design::DragDropState;
use forma_kernel::{ColorRole, Role, Stroke};
use forma_rust_dsl::prelude::{
    Avatar, AvatarGroup, Badge, BadgeTone, Card, Chip, Element, StatusDot, Text, View,
};
use forma_rust_dsl::{Align, Direction, Justify};

/// Data model for a single task inside a [`KanbanColumn`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KanbanTask {
    /// Stable task identifier.
    pub id: String,
    /// Task title.
    pub title: String,
    /// Assignee display name.
    pub assignee: String,
    /// Priority badge tone.
    pub priority: BadgeTone,
    /// Priority label text.
    pub priority_label: String,
}

impl KanbanTask {
    /// Create a new kanban task.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        assignee: impl Into<String>,
        priority: BadgeTone,
        priority_label: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            assignee: assignee.into(),
            priority,
            priority_label: priority_label.into(),
        }
    }
}

/// Kanban task card with accessible move-left / move-right actions for keyboard & mobile.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskCard {
    /// Task metadata.
    pub task: KanbanTask,
    /// Whether this card is currently being dragged.
    pub dragging: bool,
    /// Optional action to move card to the previous column.
    pub move_left_action: Option<String>,
    /// Optional action to move card to the next column.
    pub move_right_action: Option<String>,
}

impl TaskCard {
    /// Create a new task card.
    #[must_use]
    pub fn new(task: KanbanTask) -> Self {
        Self {
            task,
            dragging: false,
            move_left_action: None,
            move_right_action: None,
        }
    }

    /// Highlight card as active drag source.
    #[must_use]
    pub fn dragging(mut self, dragging: bool) -> Self {
        self.dragging = dragging;
        self
    }

    /// Bind move-left / move-right accessible actions.
    #[must_use]
    pub fn move_actions(mut self, left: Option<String>, right: Option<String>) -> Self {
        self.move_left_action = left;
        self.move_right_action = right;
        self
    }

    /// Expand into a task card element.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut actions = Element::row(4.0).align(Align::Center);
        if let Some(ref left) = self.move_left_action {
            actions = actions.push(
                Element::new(Role::Button, format!("Move {} left", self.task.title))
                    .padding_xy(6.0, 2.0)
                    .radii([4.0; 4])
                    .fill_role(ColorRole::Surface)
                    .action(left.clone())
                    .push(Text::caption("<-").color_role(ColorRole::Text)),
            );
        }
        if let Some(ref right) = self.move_right_action {
            actions = actions.push(
                Element::new(Role::Button, format!("Move {} right", self.task.title))
                    .padding_xy(6.0, 2.0)
                    .radii([4.0; 4])
                    .fill_role(ColorRole::Surface)
                    .action(right.clone())
                    .push(Text::caption("->").color_role(ColorRole::Text)),
            );
        }
        Card::new(&self.task.title)
            .accent_border(self.dragging)
            .push(Text::new(&self.task.title).color_role(ColorRole::Text))
            .push(
                Element::row(6.0)
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .flex_wrap(true)
                    .push(Badge::new(&self.task.priority_label).tone(self.task.priority))
                    .push(Chip::new(&self.task.assignee)),
            )
            .push(actions)
            .to_element()
    }
}

impl From<TaskCard> for View {
    fn from(value: TaskCard) -> Self {
        View::Element(value.to_element())
    }
}

/// Column definition inside a [`KanbanBoard`].
#[derive(Clone, Debug, PartialEq)]
pub struct KanbanColumn {
    /// Column numeric index (`DragDropState` container ID).
    pub index: u32,
    /// Column title.
    pub title: String,
    /// Optional WIP limit shown as a warning badge when exceeded.
    pub wip_limit: Option<usize>,
    /// Tasks currently in this column.
    pub tasks: Vec<KanbanTask>,
}

impl KanbanColumn {
    /// Create a new kanban column.
    #[must_use]
    pub fn new(index: u32, title: impl Into<String>, tasks: Vec<KanbanTask>) -> Self {
        Self {
            index,
            title: title.into(),
            wip_limit: None,
            tasks,
        }
    }

    /// Set a WIP count threshold.
    #[must_use]
    pub fn wip_limit(mut self, limit: usize) -> Self {
        self.wip_limit = Some(limit);
        self
    }
}

/// Multi-column Kanban board bound to [`DragDropState`] with accessible move actions.
#[derive(Clone, Debug)]
pub struct KanbanBoard {
    /// Accessible name.
    pub name: String,
    /// Ordered columns.
    pub columns: Vec<KanbanColumn>,
    /// Currently active drag source `(col_idx, task_idx)`.
    pub dragging: Option<(u32, usize)>,
    /// Currently hovered drop target `(col_idx, insert_idx)`.
    pub drop_target: Option<(u32, usize)>,
    /// Move action prefix (`"{prefix}:left:{col}:{task}"` / `"{prefix}:right:{col}:{task}"`).
    pub move_prefix: Option<String>,
    /// Column minimum width (dp).
    pub column_width: f32,
}

impl KanbanBoard {
    /// Create a board synced from a [`DragDropState`].
    #[must_use]
    pub fn new(name: impl Into<String>, columns: Vec<KanbanColumn>, dnd: &DragDropState) -> Self {
        Self {
            name: name.into(),
            columns,
            dragging: dnd.dragging(),
            drop_target: dnd.drop_target(),
            move_prefix: None,
            column_width: 220.0,
        }
    }

    /// Set action prefix for keyboard/mobile card move buttons.
    #[must_use]
    pub fn move_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.move_prefix = Some(prefix.into());
        self
    }

    /// Set column minimum width (dp).
    #[must_use]
    pub fn column_width(mut self, width: f32) -> Self {
        self.column_width = width.max(160.0);
        self
    }

    /// Expand into a responsive flex-wrap Kanban board.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut board = Element::new(Role::Generic, self.name.clone())
            .direction(Direction::Row)
            .flex_wrap(true)
            .with_gap(10.0);
        let col_count = self.columns.len();
        for (ci, col) in self.columns.iter().enumerate() {
            let over_wip = col.wip_limit.is_some_and(|limit| col.tasks.len() > limit);
            let wip_text = match col.wip_limit {
                Some(limit) => format!("{}/{limit}", col.tasks.len()),
                None => col.tasks.len().to_string(),
            };
            let is_drop = self
                .drop_target
                .is_some_and(|(target_col, _)| target_col == col.index);
            let mut col_el = Element::new(Role::List, format!("{} Column", col.title))
                .key(format!("kb-col-{}", col.index))
                .direction(Direction::Column)
                .with_gap(8.0)
                .padding(10.0)
                .min_width(self.column_width)
                .flex_grow(1.0)
                .radii([8.0; 4])
                .fill_role(ColorRole::Surface)
                .border(Stroke {
                    width: 1.0,
                    color: if is_drop {
                        forma_design::dlp::DefaultPack.tokens().colors.accent
                    } else {
                        forma_design::dlp::DefaultPack.tokens().colors.border
                    },
                })
                .push(
                    Element::row(6.0)
                        .align(Align::Center)
                        .justify(Justify::SpaceBetween)
                        .push(Text::new(&col.title).color_role(ColorRole::Text))
                        .push(Badge::new(wip_text).tone(if over_wip {
                            BadgeTone::Warning
                        } else {
                            BadgeTone::Info
                        })),
                );
            for (ti, task) in col.tasks.iter().enumerate() {
                let left = self
                    .move_prefix
                    .as_ref()
                    .filter(|_| ci > 0)
                    .map(|p| format!("{p}:left:{ci}:{ti}"));
                let right = self
                    .move_prefix
                    .as_ref()
                    .filter(|_| ci + 1 < col_count)
                    .map(|p| format!("{p}:right:{ci}:{ti}"));
                let is_drag = self.dragging == Some((col.index, ti));
                col_el = col_el.push(
                    TaskCard::new(task.clone())
                        .dragging(is_drag)
                        .move_actions(left, right),
                );
            }
            board = board.push(col_el);
        }
        board
    }
}

impl From<KanbanBoard> for View {
    fn from(value: KanbanBoard) -> Self {
        View::Element(value.to_element())
    }
}

/// Comment record rendered inside a [`CommentThread`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommentEntry {
    /// Stable comment ID.
    pub id: String,
    /// Author name.
    pub author: String,
    /// Comment body.
    pub body: String,
    /// Timestamp label.
    pub timestamp: String,
    /// Nested replies.
    pub replies: Vec<CommentEntry>,
}

impl CommentEntry {
    /// Create a comment entry.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        author: impl Into<String>,
        body: impl Into<String>,
        timestamp: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            author: author.into(),
            body: body.into(),
            timestamp: timestamp.into(),
            replies: Vec::new(),
        }
    }

    /// Append a nested reply.
    #[must_use]
    pub fn reply(mut self, reply: CommentEntry) -> Self {
        self.replies.push(reply);
        self
    }
}

/// Nested comment thread with [`Avatar`], reply action, and resolved toggle.
#[derive(Clone, Debug, PartialEq)]
pub struct CommentThread {
    /// Accessible name.
    pub name: String,
    /// Top-level comments.
    pub comments: Vec<CommentEntry>,
    /// Whether the thread is resolved.
    pub resolved: bool,
    /// Reply button action prefix (`"{prefix}:{id}"`).
    pub reply_prefix: Option<String>,
    /// Resolve toggle action name.
    pub resolve_action: Option<String>,
}

impl CommentThread {
    /// Create a new comment thread.
    #[must_use]
    pub fn new(name: impl Into<String>, comments: Vec<CommentEntry>) -> Self {
        Self {
            name: name.into(),
            comments,
            resolved: false,
            reply_prefix: None,
            resolve_action: None,
        }
    }

    /// Set resolved state.
    #[must_use]
    pub fn resolved(mut self, resolved: bool) -> Self {
        self.resolved = resolved;
        self
    }

    /// Bind reply action prefix and resolve toggle action.
    #[must_use]
    pub fn actions(
        mut self,
        reply_prefix: impl Into<String>,
        resolve_action: impl Into<String>,
    ) -> Self {
        self.reply_prefix = Some(reply_prefix.into());
        self.resolve_action = Some(resolve_action.into());
        self
    }

    /// Expand into a nested comment thread card.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut resolve_btn = Element::new(
            Role::Button,
            if self.resolved {
                format!("Reopen {}", self.name)
            } else {
                format!("Resolve {}", self.name)
            },
        )
        .padding_xy(8.0, 4.0)
        .radii([6.0; 4])
        .fill_role(ColorRole::Surface)
        .push(
            Text::caption(if self.resolved { "Reopen" } else { "Resolve" })
                .color_role(ColorRole::Text),
        );
        if let Some(ref action) = self.resolve_action {
            resolve_btn = resolve_btn.action(action.clone());
        }
        let mut card = Card::new(&self.name).push(
            Element::row(8.0)
                .align(Align::Center)
                .justify(Justify::SpaceBetween)
                .push(
                    Element::row(6.0)
                        .align(Align::Center)
                        .push(Text::new(&self.name).color_role(ColorRole::Text))
                        .push(
                            Badge::new(if self.resolved { "Resolved" } else { "Open" }).tone(
                                if self.resolved {
                                    BadgeTone::Success
                                } else {
                                    BadgeTone::Info
                                },
                            ),
                        ),
                )
                .push(resolve_btn),
        );
        for comment in &self.comments {
            card = card.push(self.render_comment(comment, 0));
        }
        card.to_element()
    }

    fn render_comment(&self, entry: &CommentEntry, depth: usize) -> Element {
        let mut header = Element::row(6.0)
            .align(Align::Center)
            .push(Avatar::new(&entry.author).size(24.0))
            .push(Text::caption(&entry.author).color_role(ColorRole::Text))
            .push(Text::caption(&entry.timestamp).color_role(ColorRole::TextMuted));
        if let Some(ref prefix) = self.reply_prefix {
            let reply_btn = Element::new(Role::Button, format!("Reply to {}", entry.author))
                .padding_xy(6.0, 2.0)
                .radii([4.0; 4])
                .fill_role(ColorRole::Background)
                .action(format!("{prefix}:{}", entry.id))
                .push(Text::caption("Reply").color_role(ColorRole::Accent));
            header = header.push(reply_btn);
        }
        let mut body_col = Element::column(4.0)
            .push(header)
            .push(Text::caption(&entry.body).color_role(ColorRole::Text));
        for reply in &entry.replies {
            body_col = body_col.push(self.render_comment(reply, depth + 1));
        }
        let mut box_el = Element::new(Role::Generic, format!("Comment by {}", entry.author))
            .direction(Direction::Column)
            .with_gap(4.0)
            .padding(8.0)
            .radii([6.0; 4])
            .fill_role(ColorRole::Surface);
        if depth > 0 {
            box_el = box_el.border(Stroke {
                width: 1.0,
                color: forma_design::dlp::DefaultPack.tokens().colors.border,
            });
        }
        box_el.push(body_col)
    }
}

impl From<CommentThread> for View {
    fn from(value: CommentThread) -> Self {
        View::Element(value.to_element())
    }
}

/// Collaborator presence avatar stack wrapping [`AvatarGroup`] and an online [`StatusDot`].
#[derive(Clone, Debug, PartialEq)]
pub struct PresenceAvatarStack {
    /// Accessible name.
    pub name: String,
    /// Collaborator avatars.
    pub avatars: Vec<Avatar>,
    /// Maximum visible avatars before `+N`.
    pub max_visible: usize,
    /// Number of collaborators currently online.
    pub online_count: usize,
}

impl PresenceAvatarStack {
    /// Create a presence avatar stack.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        avatars: Vec<Avatar>,
        max_visible: usize,
        online_count: usize,
    ) -> Self {
        Self {
            name: name.into(),
            avatars,
            max_visible,
            online_count,
        }
    }

    /// Expand into an `AvatarGroup` + online `StatusDot` indicator row.
    #[must_use]
    pub fn to_element(&self) -> Element {
        Element::row(8.0)
            .align(Align::Center)
            .push(AvatarGroup::new(
                &self.name,
                self.avatars.clone(),
                self.max_visible,
            ))
            .push(StatusDot::new(BadgeTone::Success).label(format!("{} online", self.online_count)))
    }
}

impl From<PresenceAvatarStack> for View {
    fn from(value: PresenceAvatarStack) -> Self {
        View::Element(value.to_element())
    }
}
