//! Enterprise Admin / BI domain recipes (`StatCard`).

use forma_kernel::ColorRole;
use forma_rust_dsl::prelude::{Badge, BadgeTone, Card, Element, Text, View};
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
