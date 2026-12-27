//! E-commerce & Finance form recipes (`RadioCardGroup`, `CheckoutStepper`, `PriceTag`).

use forma_kernel::{AxStates, ColorRole, Role};
use forma_rust_dsl::prelude::{Badge, BadgeTone, Card, Direction, Element, Stepper, Text, View};
use forma_rust_dsl::{Align, Justify};

/// Single selectable option inside a [`RadioCardGroup`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RadioCardOption {
    /// Option headline.
    pub title: String,
    /// Formatted price label.
    pub price: String,
    /// Short description.
    pub description: String,
}

impl RadioCardOption {
    /// Construct a new radio card option.
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        price: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self {
            title: title.into(),
            price: price.into(),
            description: description.into(),
        }
    }
}

/// Selectable card options group (`Role::List` of `Role::Radio` cards).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RadioCardGroup {
    /// Accessible group name.
    pub name: String,
    /// Available options.
    pub options: Vec<RadioCardOption>,
    /// Selected option index.
    pub selected: usize,
    /// Optional action prefix (`"{prefix}:{idx}"`).
    pub action_prefix: Option<String>,
    /// Stack vertically on narrow mobile widths.
    pub stacked: bool,
}

impl RadioCardGroup {
    /// Create a radio card group.
    #[must_use]
    pub fn new(name: impl Into<String>, options: Vec<RadioCardOption>, selected: usize) -> Self {
        let selected = selected.min(options.len().saturating_sub(1));
        Self {
            name: name.into(),
            options,
            selected,
            action_prefix: None,
            stacked: false,
        }
    }

    /// Configure action prefix emitted when an option card is clicked.
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// Toggle vertical stacking for narrow viewports.
    #[must_use]
    pub fn stacked(mut self, stacked: bool) -> Self {
        self.stacked = stacked;
        self
    }

    /// Expand into a selectable group of cards.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut container = Element::new(Role::List, &self.name)
            .direction(if self.stacked {
                Direction::Column
            } else {
                Direction::Row
            })
            .flex_wrap(!self.stacked)
            .with_gap(8.0);
        for (idx, opt) in self.options.iter().enumerate() {
            let active = idx == self.selected;
            let mut card = Card::new(format!("{} {}", opt.title, opt.price))
                .accent_border(active)
                .fill_role(if active {
                    ColorRole::Elevated
                } else {
                    ColorRole::Surface
                })
                .push(
                    Element::row(6.0)
                        .align(Align::Center)
                        .justify(Justify::SpaceBetween)
                        .push(Text::new(&opt.title).color_role(if active {
                            ColorRole::Accent
                        } else {
                            ColorRole::Text
                        }))
                        .push(Text::new(&opt.price).color_role(ColorRole::Text)),
                )
                .push(Text::caption(&opt.description).color_role(ColorRole::TextMuted))
                .to_element()
                .key(format!("rc-{idx}"))
                .flex_grow(1.0)
                .min_width(if self.stacked { 140.0 } else { 150.0 })
                .states(if active {
                    AxStates::CHECKED.union(AxStates::SELECTED)
                } else {
                    AxStates::default()
                });
            card.role = Role::Radio;
            if let Some(ref prefix) = self.action_prefix {
                card = card.action(format!("{prefix}:{idx}"));
            }
            container = container.push(card);
        }
        container
    }
}

impl From<RadioCardGroup> for View {
    fn from(value: RadioCardGroup) -> Self {
        View::Element(value.to_element())
    }
}

/// Checkout flow stepper (`Cart → Shipping → Payment → Confirm`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckoutStepper {
    /// Current step index (`0..=3`).
    pub step: usize,
    /// Optional click action prefix.
    pub action_prefix: Option<String>,
}

impl CheckoutStepper {
    /// Create a checkout stepper at the given 0-indexed step.
    #[must_use]
    pub fn new(step: usize) -> Self {
        Self {
            step: step.min(3),
            action_prefix: None,
        }
    }

    /// Set action prefix for step clicks.
    #[must_use]
    pub fn action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.action_prefix = Some(prefix.into());
        self
    }

    /// Expand into a `Stepper` widget.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut s = Stepper::new(
            "Checkout Progress",
            ["Cart", "Shipping", "Payment", "Confirm"],
            self.step,
        );
        if let Some(ref prefix) = self.action_prefix {
            s = s.action_prefix(prefix.clone());
        }
        s.to_element()
    }
}

impl From<CheckoutStepper> for View {
    fn from(value: CheckoutStepper) -> Self {
        View::Element(value.to_element())
    }
}

/// Price display with currency symbol, optional original price label, and discount [`Badge`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PriceTag {
    /// Currency symbol (e.g. `"$"`).
    pub currency: String,
    /// Formatted current price (e.g. `"149.00"`).
    pub value: String,
    /// Optional original price before discount.
    pub original: Option<String>,
    /// Optional discount badge text (e.g. `"-25%"`).
    pub discount: Option<String>,
}

impl PriceTag {
    /// Create a price tag.
    #[must_use]
    pub fn new(currency: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            currency: currency.into(),
            value: value.into(),
            original: None,
            discount: None,
        }
    }

    /// Attach an original price to display beside the discounted price.
    #[must_use]
    pub fn original(mut self, original: impl Into<String>) -> Self {
        self.original = Some(original.into());
        self
    }

    /// Attach a discount percentage badge.
    #[must_use]
    pub fn discount(mut self, discount: impl Into<String>) -> Self {
        self.discount = Some(discount.into());
        self
    }

    /// Expand into a horizontal price tag row.
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut row = Element::row(8.0).flex_wrap(true).align(Align::Center).push(
            Text::title(format!("{}{}", self.currency, self.value)).color_role(ColorRole::Text),
        );
        if let Some(ref orig) = self.original {
            row = row.push(
                Text::caption(format!("was {}{orig}", self.currency))
                    .color_role(ColorRole::TextMuted),
            );
        }
        if let Some(ref disc) = self.discount {
            row = row.push(Badge::new(disc).tone(BadgeTone::Success));
        }
        row
    }
}

impl From<PriceTag> for View {
    fn from(value: PriceTag) -> Self {
        View::Element(value.to_element())
    }
}
