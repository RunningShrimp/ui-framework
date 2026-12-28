//! View builders for the {{SLICE}} KPI & SCADA telemetry dashboard recipe.

use forma_design::dlp::DefaultPack;
use forma_design::tokens_to_resolved;
use forma_kernel::{ColorRole, Paint, Rect, Role, SceneItem, Stroke};
use forma_rust_dsl::prelude::{
    Badge, BadgeTone, Card, CustomPaint, Direction, Element, StatusDot, Text, View,
};
use forma_rust_dsl::{Align, Justify};

/// KPI metric card displaying title, headline value, trend [`Badge`], and optional comparison note.
#[derive(Clone, Debug, PartialEq)]
pub struct StatCard {
    /// Metric title (also accessible name).
    pub title: String,
    /// Formatted metric value.
    pub value: String,
    /// Trend badge text (e.g. `"+12.4%"`).
    pub trend: String,
    /// Trend semantic tone.
    pub tone: BadgeTone,
    /// Optional footer comparison note (e.g. `"vs. last 30 days"`).
    pub footer: Option<String>,
    /// Optional fixed/minimum width (dp).
    pub min_width: Option<f32>,
}

impl StatCard {
    /// Create a new KPI stat card.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        value: impl Into<String>,
        trend: impl Into<String>,
        tone: BadgeTone,
    ) -> Self {
        Self {
            title: title.into(),
            value: value.into(),
            trend: trend.into(),
            tone,
            footer: None,
            min_width: None,
        }
    }

    /// Attach a comparison footer line.
    #[must_use]
    pub fn footer(mut self, footer: impl Into<String>) -> Self {
        self.footer = Some(footer.into());
        self
    }

    /// Set a minimum width (dp) for responsive card grids.
    #[must_use]
    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = Some(width.max(80.0));
        self
    }

    /// Expand into a `Card` view element.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut card = Card::new(format!("{}: {}", self.title, self.value))
            .push(
                Element::row(6.0)
                    .align(Align::Center)
                    .justify(Justify::SpaceBetween)
                    .push(Text::caption(&self.title).color_role(ColorRole::TextMuted))
                    .push(Badge::new(&self.trend).tone(self.tone)),
            )
            .push(Text::title(&self.value).color_role(ColorRole::Text));
        if let Some(ref footer) = self.footer {
            card = card.push(Text::caption(footer).color_role(ColorRole::TextMuted));
        }
        let mut el = card.to_element().flex_grow(1.0);
        if let Some(min_w) = self.min_width {
            el = el.min_width(min_w);
        }
        el
    }
}

impl From<StatCard> for View {
    fn from(value: StatCard) -> Self {
        View::Element(value.to_element())
    }
}

/// High-contrast top alarm banner for critical/warning telemetry alerts with
/// Acknowledge and Mute actions (`Role::Alert`).
#[derive(Clone, Debug)]
pub struct AlarmBanner {
    /// Severity tone (`BadgeTone::Danger` or `BadgeTone::Warning`).
    pub severity: BadgeTone,
    /// Short alarm code (e.g. `"ALM-402"`).
    pub code: String,
    /// Primary alarm summary message.
    pub message: String,
    /// Whether the alarm has been acknowledged.
    pub acknowledged: bool,
    /// Whether audio alert is muted.
    pub muted: bool,
    /// Action prefix (`"{prefix}:ack"`, `"{prefix}:mute"`).
    pub action_prefix: String,
}

impl AlarmBanner {
    /// Create a new SCADA alarm banner.
    #[must_use]
    pub fn new(
        severity: BadgeTone,
        code: impl Into<String>,
        message: impl Into<String>,
        action_prefix: impl Into<String>,
    ) -> Self {
        Self {
            severity,
            code: code.into(),
            message: message.into(),
            acknowledged: false,
            muted: false,
            action_prefix: action_prefix.into(),
        }
    }

    /// Set acknowledged state.
    #[must_use]
    pub fn acknowledged(mut self, ack: bool) -> Self {
        self.acknowledged = ack;
        self
    }

    /// Set muted state.
    #[must_use]
    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Render the alarm banner as a `Role::Alert` container.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let accent_role = match self.severity {
            BadgeTone::Danger => ColorRole::Danger,
            BadgeTone::Warning => ColorRole::Warning,
            _ => ColorRole::Info,
        };
        let accent_rgba = resolved.get(accent_role);
        let btn = |label: &str, name: String, act: String, active: bool| {
            Element::new(Role::Button, name)
                .height(30.0)
                .padding_xy(10.0, 4.0)
                .align(Align::Center)
                .justify(Justify::Center)
                .radii([6.0; 4])
                .fill_role(if active {
                    ColorRole::Accent
                } else {
                    ColorRole::Elevated
                })
                .border(Stroke {
                    width: 1.0,
                    color: accent_rgba,
                })
                .action(act)
                .push(Text::caption(label).color_role(if active {
                    ColorRole::OnAccent
                } else {
                    ColorRole::Text
                }))
        };

        Element::new(
            Role::Alert,
            format!("Alarm {}: {}", self.code, self.message),
        )
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .with_gap(10.0)
        .padding_xy(12.0, 10.0)
        .radii([10.0; 4])
        .fill_role(ColorRole::Surface)
        .border(Stroke {
            width: 2.0,
            color: accent_rgba,
        })
        .push(
            Element::row(8.0)
                .align(Align::Center)
                .flex_grow(1.0)
                .push(Badge::new(&self.code).tone(self.severity))
                .push(Text::new(&self.message).color_role(ColorRole::Text)),
        )
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(btn(
                    if self.acknowledged { "ACKed" } else { "Ack" },
                    format!("Acknowledge alarm {}", self.code),
                    format!("{}:ack", self.action_prefix),
                    self.acknowledged,
                ))
                .push(btn(
                    if self.muted { "Muted" } else { "Mute" },
                    format!("Mute alarm {}", self.code),
                    format!("{}:mute", self.action_prefix),
                    self.muted,
                )),
        )
    }
}

impl From<AlarmBanner> for View {
    fn from(value: AlarmBanner) -> Self {
        View::Element(value.to_element())
    }
}

/// Directed stage node inside a [`PipelineGraph`].
#[derive(Clone, Debug)]
pub struct TopologyNode {
    /// Stage label (e.g. `"PLC-01"`).
    pub label: String,
    /// Metric subtitle (e.g. `"98.4% ok"`).
    pub metric: String,
    /// Node health tone (`ColorRole`-backed `BadgeTone`).
    pub tone: BadgeTone,
}

impl TopologyNode {
    /// Create a topology stage node.
    #[must_use]
    pub fn new(label: impl Into<String>, metric: impl Into<String>, tone: BadgeTone) -> Self {
        Self {
            label: label.into(),
            metric: metric.into(),
            tone,
        }
    }
}

/// Directed pipeline / topology stage graph connected with pure-vector edge
/// lines and `StatusDot` health indicators.
#[derive(Clone, Debug)]
pub struct PipelineGraph {
    /// Accessible name for the topology graph.
    pub name: String,
    /// Ordered stage nodes.
    pub nodes: Vec<TopologyNode>,
}

impl PipelineGraph {
    /// Create a new directed pipeline graph.
    #[must_use]
    pub fn new(name: impl Into<String>, nodes: Vec<TopologyNode>) -> Self {
        Self {
            name: name.into(),
            nodes,
        }
    }

    /// Render the pipeline graph as horizontal stage cards joined by vector arrows.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let tokens = DefaultPack.tokens();
        let resolved = tokens_to_resolved(&tokens);
        let edge_rgba = resolved.get(ColorRole::TextMuted);

        let mut row = Element::new(Role::Generic, &self.name)
            .direction(Direction::Row)
            .align(Align::Center)
            .flex_wrap(true)
            .with_gap(6.0);

        for (idx, node) in self.nodes.iter().enumerate() {
            if idx > 0 {
                let edge_items = vec![
                    SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 9.0,
                            width: 18.0,
                            height: 2.0,
                        },
                        rgba: edge_rgba,
                        clip: None,
                    },
                    SceneItem::RoundedRect {
                        rect: Rect {
                            x: 16.0,
                            y: 6.0,
                            width: 8.0,
                            height: 8.0,
                        },
                        radii: [4.0; 4],
                        fill: Paint::Solid(resolved.get(ColorRole::Accent)),
                        border: None,
                        clip: None,
                    },
                ];
                row = row.push(
                    Element::new(Role::Image, format!("Edge to {}", node.label))
                        .width(26.0)
                        .height(20.0)
                        .custom_paint(CustomPaint::Static(edge_items)),
                );
            }

            let card = Element::new(Role::Generic, format!("Node {}", node.label))
                .direction(Direction::Column)
                .with_gap(3.0)
                .padding_xy(10.0, 8.0)
                .radii([8.0; 4])
                .fill_role(ColorRole::Surface)
                .border(Stroke {
                    width: 1.0,
                    color: tokens.colors.border,
                })
                .push(
                    Element::row(6.0)
                        .align(Align::Center)
                        .push(StatusDot::new(node.tone).size(8.0))
                        .push(Text::caption(&node.label).color_role(ColorRole::Text)),
                )
                .push(Text::caption(&node.metric).color_role(ColorRole::TextMuted));
            row = row.push(card);
        }
        row
    }
}

impl From<PipelineGraph> for View {
    fn from(value: PipelineGraph) -> Self {
        View::Element(value.to_element())
    }
}
