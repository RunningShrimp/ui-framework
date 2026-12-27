//! Tier 3 Mobile / Social domain recipe kit (`ADR-021` / Scenario 4):
//! `SocialFeedCard`.

use forma_design::dlp::DefaultPack;
use forma_kernel::{ColorRole, Role, Stroke};
use forma_rust_dsl::prelude::{Avatar, Badge, BadgeTone, Direction, Element, Text, View};
use forma_rust_dsl::{Align, Justify};

/// Social / content feed card composing `Avatar`, header metadata, optional
/// media preview card, and like/comment/share action bar with counters.
#[derive(Clone, Debug)]
pub struct SocialFeedCard {
    /// Author display name.
    pub author: String,
    /// Author handle (e.g. `"@forma"`).
    pub handle: String,
    /// Relative timestamp (e.g. `"4m"`).
    pub timestamp: String,
    /// Body text content.
    pub body: String,
    /// Optional embedded preview `(title, subtitle)` card.
    pub preview: Option<(String, String)>,
    /// Like count.
    pub likes: u32,
    /// Whether the post is liked by current user.
    pub liked: bool,
    /// Comment count.
    pub comments: u32,
    /// Share count.
    pub shares: u32,
    /// Action prefix (`"{prefix}:like"`, `"{prefix}:comment"`, `"{prefix}:share"`).
    pub action_prefix: String,
}

impl SocialFeedCard {
    /// Create a new social feed post card.
    #[must_use]
    pub fn new(
        author: impl Into<String>,
        handle: impl Into<String>,
        timestamp: impl Into<String>,
        body: impl Into<String>,
        action_prefix: impl Into<String>,
    ) -> Self {
        Self {
            author: author.into(),
            handle: handle.into(),
            timestamp: timestamp.into(),
            body: body.into(),
            preview: None,
            likes: 0,
            liked: false,
            comments: 0,
            shares: 0,
            action_prefix: action_prefix.into(),
        }
    }

    /// Attach an optional link/media preview card.
    #[must_use]
    pub fn preview(mut self, title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        self.preview = Some((title.into(), subtitle.into()));
        self
    }

    /// Configure engagement counters and active like state.
    #[must_use]
    pub fn stats(mut self, likes: u32, liked: bool, comments: u32, shares: u32) -> Self {
        self.likes = likes;
        self.liked = liked;
        self.comments = comments;
        self.shares = shares;
        self
    }

    /// Render the card as a declarative [`Element`].
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let header = Element::row(10.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(
                Element::row(10.0)
                    .align(Align::Center)
                    .push(Avatar::new(&self.author).size(36.0))
                    .push(
                        Element::column(1.0)
                            .push(Text::new(&self.author).color_role(ColorRole::Text))
                            .push(
                                Text::caption(format!("{} · {}", self.handle, self.timestamp))
                                    .color_role(ColorRole::TextMuted),
                            ),
                    ),
            )
            .push(Badge::new("Following").tone(BadgeTone::Neutral));

        let mut card = Element::new(Role::Generic, format!("Post by {}", self.author))
            .direction(Direction::Column)
            .with_gap(8.0)
            .padding(12.0)
            .radii([12.0; 4])
            .fill_role(ColorRole::Surface)
            .border(Stroke {
                width: 1.0,
                color: tokens.colors.border,
            })
            .push(header)
            .push(Text::new(&self.body).color_role(ColorRole::Text));

        if let Some((ref title, ref sub)) = self.preview {
            card = card.push(
                Element::column(3.0)
                    .padding(10.0)
                    .radii([8.0; 4])
                    .fill_role(ColorRole::Elevated)
                    .border(Stroke {
                        width: 1.0,
                        color: tokens.colors.border,
                    })
                    .push(Text::new(title).color_role(ColorRole::Text))
                    .push(Text::caption(sub).color_role(ColorRole::TextMuted)),
            );
        }

        let action_pill = |label: String, name: String, active: bool, act: String| {
            Element::new(Role::Button, name)
                .height(30.0)
                .padding_xy(10.0, 4.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radii([999.0; 4])
                .fill_role(if active {
                    ColorRole::Accent
                } else {
                    ColorRole::Elevated
                })
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
                .action(act)
                .push(Text::caption(label).color_role(if active {
                    ColorRole::OnAccent
                } else {
                    ColorRole::TextMuted
                }))
        };

        let bar = Element::row(8.0)
            .align(Align::Center)
            .push(action_pill(
                format!("Like {}", self.likes),
                format!("Like post by {} ({})", self.author, self.likes),
                self.liked,
                format!("{}:like", self.action_prefix),
            ))
            .push(action_pill(
                format!("Reply {}", self.comments),
                format!("Reply to {} ({})", self.author, self.comments),
                false,
                format!("{}:comment", self.action_prefix),
            ))
            .push(action_pill(
                format!("Share {}", self.shares),
                format!("Share post by {} ({})", self.author, self.shares),
                false,
                format!("{}:share", self.action_prefix),
            ));

        card.push(bar)
    }
}

impl From<SocialFeedCard> for View {
    fn from(value: SocialFeedCard) -> Self {
        View::Element(value.to_element())
    }
}
