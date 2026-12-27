//! IDE / DevTools domain recipes (Scenario 2, `ADR-017` / `ADR-021`):
//! `PropertyRow`, `PropertyGrid`, `TimelineTrack`, `Timeline`.

use forma_kernel::{ColorRole, Role, Stroke};
use forma_rust_dsl::prelude::{BadgeTone, Card, Element, Text, View};
use forma_rust_dsl::{Align, Direction, Justify};

/// Single key-value inspector row inside a [`PropertyGrid`].
#[derive(Clone, Debug)]
pub struct PropertyRow {
    /// Property name.
    pub label: String,
    /// Dynamic editor slot.
    pub editor: View,
}

impl PropertyRow {
    /// Create a new property row.
    #[must_use]
    pub fn new(label: impl Into<String>, editor: impl Into<View>) -> Self {
        Self {
            label: label.into(),
            editor: editor.into(),
        }
    }
}

/// Key-value inspector grid with dynamic editor slots (`PropertyGrid`).
#[derive(Clone, Debug)]
pub struct PropertyGrid {
    /// Accessible name.
    pub name: String,
    /// Rows rendered in order.
    pub rows: Vec<PropertyRow>,
}

impl PropertyGrid {
    /// Create an empty property grid.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            rows: Vec::new(),
        }
    }

    /// Append a property row.
    #[must_use]
    pub fn row(mut self, label: impl Into<String>, editor: impl Into<View>) -> Self {
        self.rows.push(PropertyRow::new(label, editor));
        self
    }

    /// Expand into a bordered inspector card.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut card =
            Card::new(&self.name).push(Text::caption(&self.name).color_role(ColorRole::TextMuted));
        for row in &self.rows {
            card = card.push(
                Element::row(10.0)
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .flex_wrap(true)
                    .push(Text::caption(&row.label).color_role(ColorRole::Text))
                    .push(row.editor.clone()),
            );
        }
        card.to_element()
    }
}

impl From<PropertyGrid> for View {
    fn from(value: PropertyGrid) -> Self {
        View::Element(value.to_element())
    }
}

/// Single keyframe track inside a [`Timeline`].
#[derive(Clone, Debug, PartialEq)]
pub struct TimelineTrack {
    /// Track label.
    pub name: String,
    /// Normalized start offset (`0.0..=1.0`).
    pub start_ratio: f32,
    /// Normalized clip length (`0.05..=1.0`).
    pub width_ratio: f32,
    /// Semantic color role tone.
    pub tone: BadgeTone,
}

impl TimelineTrack {
    /// Create a timeline track bar.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        start_ratio: f32,
        width_ratio: f32,
        tone: BadgeTone,
    ) -> Self {
        Self {
            name: name.into(),
            start_ratio: start_ratio.clamp(0.0, 0.95),
            width_ratio: width_ratio.clamp(0.05, 1.0),
            tone,
        }
    }
}

/// Track timeline with tick ruler and playhead/scrubber indicator (`Timeline`).
#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    /// Accessible name.
    pub name: String,
    /// Tracks displayed in order.
    pub tracks: Vec<TimelineTrack>,
    /// Normalized playhead position (`0.0..=1.0`).
    pub playhead: f32,
    /// Total track lane width (dp).
    pub width: f32,
    /// Optional scrub tick action prefix (`"{prefix}:{tick}"`).
    pub scrub_prefix: Option<String>,
}

impl Timeline {
    /// Create a new timeline.
    #[must_use]
    pub fn new(name: impl Into<String>, tracks: Vec<TimelineTrack>, playhead: f32) -> Self {
        Self {
            name: name.into(),
            tracks,
            playhead: playhead.clamp(0.0, 1.0),
            width: 360.0,
            scrub_prefix: None,
        }
    }

    /// Set track lane width (dp).
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(180.0);
        self
    }

    /// Bind ruler tick click action prefix.
    #[must_use]
    pub fn scrub_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.scrub_prefix = Some(prefix.into());
        self
    }

    /// Expand into a ruler + tracks + playhead indicator card.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let lane_w = self.width;
        let ticks = ["0ms", "250", "500", "750", "1s"];
        let mut ruler = Element::row(4.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .width(lane_w);
        for (i, label) in ticks.iter().enumerate() {
            let mut tick = Element::new(Role::Button, format!("{} tick {label}", self.name))
                .padding_xy(4.0, 2.0)
                .radii([4.0; 4])
                .push(Text::caption(*label).color_role(ColorRole::TextMuted));
            if let Some(ref prefix) = self.scrub_prefix {
                tick = tick.action(format!("{prefix}:{i}"));
            }
            ruler = ruler.push(tick);
        }

        let playhead_x = (lane_w * self.playhead).clamp(0.0, (lane_w - 4.0).max(0.0));
        let playhead_bar = Element::row(0.0)
            .width(lane_w)
            .height(6.0)
            .radii([999.0; 4])
            .fill_role(ColorRole::Surface)
            .push(
                Element::new(Role::Generic, "")
                    .width(playhead_x)
                    .height(6.0),
            )
            .push(
                Element::new(Role::Generic, format!("{} Playhead", self.name))
                    .width(4.0)
                    .height(6.0)
                    .radii([999.0; 4])
                    .fill_role(ColorRole::Accent),
            );

        let mut card = Card::new(&self.name)
            .push(
                Element::row(6.0)
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .push(Text::caption(&self.name).color_role(ColorRole::Text))
                    .push(
                        Text::caption(format!("Playhead {:.0}%", self.playhead * 100.0))
                            .color_role(ColorRole::Accent),
                    ),
            )
            .push(ruler)
            .push(playhead_bar);

        for track in &self.tracks {
            let fill_role = match track.tone {
                BadgeTone::Success => ColorRole::Success,
                BadgeTone::Warning => ColorRole::Warning,
                BadgeTone::Info => ColorRole::Info,
                BadgeTone::Danger => ColorRole::Danger,
                BadgeTone::Accent | BadgeTone::Neutral => ColorRole::Accent,
            };
            let lead_w = (lane_w * track.start_ratio).max(0.0);
            let bar_w = (lane_w * track.width_ratio).clamp(12.0, (lane_w - lead_w).max(12.0));
            let lane = Element::new(Role::Generic, format!("{} lane", track.name))
                .direction(Direction::Row)
                .width(lane_w)
                .height(14.0)
                .radii([4.0; 4])
                .fill_role(ColorRole::Surface)
                .border(Stroke {
                    width: 1.0,
                    color: forma_design::dlp::DefaultPack.tokens().colors.border,
                })
                .push(Element::new(Role::Generic, "").width(lead_w).height(14.0))
                .push(
                    Element::new(Role::Generic, &track.name)
                        .width(bar_w)
                        .height(14.0)
                        .radii([4.0; 4])
                        .fill_role(fill_role),
                );
            card = card.push(
                Element::column(2.0)
                    .push(Text::caption(&track.name).color_role(ColorRole::TextMuted))
                    .push(lane),
            );
        }
        card.to_element()
    }
}

impl From<Timeline> for View {
    fn from(value: Timeline) -> Self {
        View::Element(value.to_element())
    }
}
