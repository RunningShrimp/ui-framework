//! System Settings & Onboarding domain recipes (`SettingsSection`, `SettingsRow`, `Wizard`).

use forma_design::TriggerIntent;
use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::prelude::{Button, Card, Direction, Divider, Element, Stepper, Text, View};
use forma_rust_dsl::{Align, Justify};

/// Single grouped settings row adapting between horizontal desktop and stacked mobile layouts.
#[derive(Clone, Debug)]
pub struct SettingsRow {
    /// Setting label.
    pub label: String,
    /// Short helper description.
    pub description: String,
    /// Trailing control slot.
    pub control: Box<View>,
    /// Stack vertically when the viewport is narrow.
    pub stacked: bool,
}

impl SettingsRow {
    /// Create a settings row wrapping an arbitrary control.
    #[must_use]
    pub fn new(
        label: impl Into<String>,
        description: impl Into<String>,
        control: impl Into<View>,
    ) -> Self {
        Self {
            label: label.into(),
            description: description.into(),
            control: Box::new(control.into()),
            stacked: false,
        }
    }

    /// Switch to vertical stacking for narrow mobile viewports.
    #[must_use]
    pub fn stacked(mut self, stacked: bool) -> Self {
        self.stacked = stacked;
        self
    }

    /// Expand into an aligned settings row.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let meta = Element::column(2.0)
            .flex_grow(1.0)
            .push(Text::new(&self.label).color_role(ColorRole::Text))
            .push(Text::caption(&self.description).color_role(ColorRole::TextMuted));
        Element::new(Role::Generic, &self.label)
            .direction(if self.stacked {
                Direction::Column
            } else {
                Direction::Row
            })
            .align(if self.stacked {
                Align::Start
            } else {
                Align::Center
            })
            .justify(Justify::SpaceBetween)
            .with_gap(8.0)
            .push(meta)
            .push((*self.control).clone())
    }
}

impl From<SettingsRow> for View {
    fn from(value: SettingsRow) -> Self {
        View::Element(value.to_element())
    }
}

/// Titled card grouping multiple [`SettingsRow`] items separated by dividers.
#[derive(Clone, Debug)]
pub struct SettingsSection {
    /// Section heading.
    pub title: String,
    /// Rows inside the section.
    pub rows: Vec<SettingsRow>,
}

impl SettingsSection {
    /// Create a new settings section.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            rows: Vec::new(),
        }
    }

    /// Append a row to this section.
    #[must_use]
    pub fn push(mut self, row: SettingsRow) -> Self {
        self.rows.push(row);
        self
    }

    /// Expand into a bordered card with dividers between rows.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut card =
            Card::new(&self.title).push(Text::caption(&self.title).color_role(ColorRole::Accent));
        for (idx, row) in self.rows.iter().enumerate() {
            if idx > 0 {
                card = card.push(Divider::horizontal());
            }
            card = card.push(row.clone());
        }
        card.to_element()
    }
}

impl From<SettingsSection> for View {
    fn from(value: SettingsSection) -> Self {
        View::Element(value.to_element())
    }
}

/// Onboarding / multi-step setup wizard (`Stepper` + content + Back / Skip / Next controls).
#[derive(Clone, Debug)]
pub struct Wizard {
    /// Accessible name.
    pub name: String,
    /// Step labels.
    pub steps: Vec<String>,
    /// Current step index (0-indexed).
    pub current: usize,
    /// Body content for the active step.
    pub body: Option<Box<View>>,
    /// Back action name.
    pub back_action: Option<String>,
    /// Skip action name.
    pub skip_action: Option<String>,
    /// Next/Finish action name.
    pub next_action: Option<String>,
}

impl Wizard {
    /// Create a wizard control.
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        steps: impl IntoIterator<Item = impl Into<String>>,
        current: usize,
    ) -> Self {
        let steps: Vec<String> = steps.into_iter().map(Into::into).collect();
        let current = current.min(steps.len().saturating_sub(1));
        Self {
            name: name.into(),
            steps,
            current,
            body: None,
            back_action: None,
            skip_action: None,
            next_action: None,
        }
    }

    /// Attach body content for the active step.
    #[must_use]
    pub fn body(mut self, body: impl Into<View>) -> Self {
        self.body = Some(Box::new(body.into()));
        self
    }

    /// Attach Back, Skip, and Next action names.
    #[must_use]
    pub fn actions(
        mut self,
        back: impl Into<String>,
        skip: impl Into<String>,
        next: impl Into<String>,
    ) -> Self {
        self.back_action = Some(back.into());
        self.skip_action = Some(skip.into());
        self.next_action = Some(next.into());
        self
    }

    /// Expand into a card with progress stepper, content, and navigation footer.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let is_first = self.current == 0;
        let is_last = self.current + 1 >= self.steps.len();
        let mut back_btn = Button::new("Back")
            .variant(TriggerIntent::Secondary)
            .disabled(is_first);
        if let Some(ref action) = self.back_action {
            back_btn = back_btn.action(action.clone());
        }
        let mut skip_btn = Button::new("Skip").variant(TriggerIntent::Subtle);
        if let Some(ref action) = self.skip_action {
            skip_btn = skip_btn.action(action.clone());
        }
        let mut next_btn =
            Button::new(if is_last { "Finish" } else { "Next" }).variant(TriggerIntent::Primary);
        if let Some(ref action) = self.next_action {
            next_btn = next_btn.action(action.clone());
        }
        let mut card =
            Card::new(&self.name).push(Stepper::new(&self.name, self.steps.clone(), self.current));
        if let Some(ref body) = self.body {
            card = card.push((**body).clone());
        }
        card.push(
            Element::row(8.0)
                .flex_wrap(true)
                .justify(Justify::SpaceBetween)
                .push(back_btn)
                .push(Element::row(6.0).push(skip_btn).push(next_btn)),
        )
        .to_element()
    }
}

impl From<Wizard> for View {
    fn from(value: Wizard) -> Self {
        View::Element(value.to_element())
    }
}
