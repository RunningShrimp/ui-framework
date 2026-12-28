//! Device Page 1: gauges, level meter, and 60s rolling sparkline (`HT-FD1`, `HT-FD3`).

use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::prelude::{Card, Direction, Element, Text, View};
use forma_rust_dsl::{Align, Justify};

use crate::domain::{TelemetrySample, TelemetryWindow};
use crate::recipes::charts::{Gauge, LevelMeter, RealtimeSparkline};

/// Builds the main telemetry dashboard page sized for `800x480` industrial displays.
#[must_use]
pub fn build_gauges_page(window: &TelemetryWindow, temp_limit_c: f32) -> View {
    let latest = window.latest().unwrap_or(TelemetrySample {
        ts_ms: 0,
        temp_c: 0.0,
        motor_rpm: 0.0,
        current_a: 0.0,
        load_pct: 0.0,
    });
    let temps = window.temp_series();
    let load_norm = (latest.load_pct / 100.0).clamp(0.0, 1.0);
    let temp_role = if latest.temp_c > temp_limit_c {
        ColorRole::Danger
    } else if latest.temp_c > temp_limit_c * 0.9 {
        ColorRole::Warning
    } else {
        ColorRole::Success
    };

    let gauges_row = Element::new(Role::Generic, "Primary Gauges")
        .direction(Direction::Row)
        .align(Align::Center)
        .justify(Justify::SpaceBetween)
        .with_gap(12.0)
        .push(
            Card::new(format!("Zone-A Temp {:.1}C", latest.temp_c))
                .flex_grow_wrap()
                .push(
                    Gauge::new("Zone-A Temp", latest.temp_c, 0.0, 120.0)
                        .unit("C")
                        .width(180.0),
                )
                .push(Text::caption(format!("Limit {:.1}C", temp_limit_c)).color_role(temp_role)),
        )
        .push(
            Card::new(format!("Motor-1 RPM {:.0}", latest.motor_rpm))
                .flex_grow_wrap()
                .push(
                    Gauge::new("Motor-1 RPM", latest.motor_rpm, 0.0, 3000.0)
                        .unit(" rpm")
                        .width(180.0),
                )
                .push(
                    Text::caption(format!("Current {:.2}A", latest.current_a))
                        .color_role(ColorRole::TextMuted),
                ),
        )
        .push(
            Card::new(format!("Load {:.0}%", latest.load_pct))
                .flex_grow_wrap()
                .push(Text::title(format!("{:.0}%", latest.load_pct)).color_role(ColorRole::Text))
                .push(LevelMeter::new("Motor Load", load_norm).segments(12))
                .push(Text::caption("Motor Load").color_role(ColorRole::TextMuted)),
        );

    let spark_card = Card::new("60s Temperature Trend")
        .push(Text::caption("Zone-A 60s Rolling Trend").color_role(ColorRole::TextMuted))
        .push(
            RealtimeSparkline::new("Zone-A Temp Sparkline", &temps, 60)
                .size(720.0, 74.0)
                .color_role(temp_role),
        );

    View::Element(
        Element::new(Role::Generic, "Device Overview Page")
            .direction(Direction::Column)
            .with_gap(10.0)
            .push(gauges_row)
            .push(spark_card),
    )
}

trait CardGrowExt {
    fn flex_grow_wrap(self) -> Self;
}

impl CardGrowExt for Card {
    fn flex_grow_wrap(self) -> Self {
        self.padding_xy_card()
    }
}

trait CardPadExt {
    fn padding_xy_card(self) -> Self;
}

impl CardPadExt for Card {
    fn padding_xy_card(self) -> Self {
        self.padding_insets(forma_rust_dsl::EdgeInsets::symmetric(12.0, 10.0))
    }
}
