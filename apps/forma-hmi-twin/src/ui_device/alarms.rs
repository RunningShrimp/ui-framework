//! Device Page 2: triple-encoded alarm list with gloved `>= 48dp` controls (`HT-FD2`, `HT-NFD2`).

use forma_design::enforce_hit_target;
use forma_kernel::{ColorRole, PointerPrecision, Role, Size};
use forma_rust_dsl::prelude::{Badge, BadgeTone, Card, Direction, Element, Text, View};
use forma_rust_dsl::{Align, Justify};

use crate::domain::{AlarmBook, AlarmRecord, AlarmSeverity};

/// Returns `(ColorRole, BadgeTone, icon_glyph, text_label)` for triple encoding.
#[must_use]
pub const fn alarm_encoding(
    severity: AlarmSeverity,
) -> (ColorRole, BadgeTone, &'static str, &'static str) {
    match severity {
        AlarmSeverity::Info => (ColorRole::Info, BadgeTone::Info, "[i]", "INFO"),
        AlarmSeverity::Warn => (ColorRole::Warning, BadgeTone::Warning, "[!]", "WARN"),
        AlarmSeverity::Critical => (ColorRole::Danger, BadgeTone::Danger, "[X]", "CRITICAL"),
        AlarmSeverity::EStop => (ColorRole::Danger, BadgeTone::Danger, "[E]", "E-STOP"),
    }
}

/// Builds a glove-friendly (`>= 48x48 dp`) touch button element.
#[must_use]
pub fn touch_button(
    label: impl Into<String>,
    name: impl Into<String>,
    action: impl Into<String>,
    fill: ColorRole,
    fg: ColorRole,
) -> Element {
    let hit = enforce_hit_target(
        Size {
            width: 96.0,
            height: 48.0,
        },
        PointerPrecision::Coarse,
    );
    Element::new(Role::Button, name)
        .min_width(hit.width)
        .height(hit.height)
        .padding_xy(12.0, 8.0)
        .align(Align::Center)
        .justify(Justify::Center)
        .radii([6.0; 4])
        .fill_role(fill)
        .border_role(1.0, ColorRole::Border)
        .action(action)
        .push(Text::new(label).color_role(fg))
}

/// Builds the device alarms page displaying triple-encoded severity and gloved actions.
#[must_use]
pub fn build_alarms_page(alarms: &AlarmBook) -> View {
    let list = alarms.active();
    let mut container = Element::new(Role::List, "Device Alarm List")
        .direction(Direction::Column)
        .with_gap(8.0);

    if list.is_empty() {
        container = container.push(Card::new("No active alarms").push(
            Text::new("[OK] NORMAL: All zones within safety bounds").color_role(ColorRole::Success),
        ));
    } else {
        for record in list.iter().take(4) {
            container = container.push(alarm_row(record));
        }
    }

    let estop_controls = Element::row(12.0)
        .align(Align::Center)
        .push(touch_button(
            "[E] E-STOP",
            "Trigger emergency stop",
            "device:estop",
            ColorRole::Danger,
            ColorRole::OnAccent,
        ))
        .push(touch_button(
            "[OK] RESET E-STOP",
            "Reset acknowledged emergency stop",
            "device:reset_estop",
            ColorRole::Elevated,
            ColorRole::Text,
        ));

    View::Element(
        Element::new(Role::Generic, "Device Alarms Page")
            .direction(Direction::Column)
            .with_gap(10.0)
            .push(container)
            .push(estop_controls),
    )
}

fn alarm_row(record: &AlarmRecord) -> Element {
    let (role, tone, glyph, label) = alarm_encoding(record.severity);
    let badge_text = format!("{glyph} {label} {}", record.code);
    let ack_label = if record.acknowledged { "ACKED" } else { "ACK" };
    let sil_label = if record.silenced { "MUTED" } else { "MUTE" };
    let hit = enforce_hit_target(
        Size {
            width: 72.0,
            height: 48.0,
        },
        PointerPrecision::Coarse,
    );

    let btn = |text: &str, name: String, action: String, active: bool| {
        Element::new(Role::Button, name)
            .min_width(hit.width)
            .height(hit.height)
            .padding_xy(10.0, 6.0)
            .align(Align::Center)
            .justify(Justify::Center)
            .radii([6.0; 4])
            .fill_role(if active {
                ColorRole::Accent
            } else {
                ColorRole::Elevated
            })
            .border_role(1.0, role)
            .action(action)
            .push(Text::new(text).color_role(if active {
                ColorRole::OnAccent
            } else {
                ColorRole::Text
            }))
    };

    Element::new(Role::ListItem, format!("{badge_text}: {}", record.message))
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .with_gap(8.0)
        .padding_xy(10.0, 8.0)
        .radii([6.0; 4])
        .fill_role(ColorRole::Surface)
        .border_role(2.0, role)
        .push(
            Element::column(4.0)
                .flex_grow(1.0)
                .push(Badge::new(&badge_text).tone(tone))
                .push(Text::caption(&record.message).color_role(ColorRole::Text)),
        )
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(btn(
                    ack_label,
                    format!("Acknowledge {}", record.code),
                    format!("alarm:ack:{}", record.id),
                    record.acknowledged,
                ))
                .push(btn(
                    sil_label,
                    format!("Silence {}", record.code),
                    format!("alarm:silence:{}", record.id),
                    record.silenced,
                ))
                .push(btn(
                    "CLR",
                    format!("Clear {}", record.code),
                    format!("alarm:clear:{}", record.id),
                    false,
                )),
        )
}
