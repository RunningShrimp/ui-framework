//! Console center zone: KPI `StatCard` row, `WaveformView`, and `RealtimeSparkline` (`HT-FD1`).

use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::Align;
use forma_rust_dsl::prelude::{BadgeTone, Card, Direction, Element, Text, View};

use crate::domain::{TelemetrySample, TwinState};
use crate::recipes::charts::{RealtimeSparkline, WaveformView};
use crate::recipes::dashboard_kpi::StatCard;

/// Builds the KPI metrics & waveform diagnostics panel reusing `recipes/dashboard-kpi` and `recipes/charts`.
#[must_use]
pub fn build_charts_panel(twin: &TwinState) -> View {
    let latest = twin.telemetry.latest().unwrap_or(TelemetrySample {
        ts_ms: 0,
        temp_c: 0.0,
        motor_rpm: 0.0,
        current_a: 0.0,
        load_pct: 0.0,
    });
    let temps = twin.telemetry.temp_series();
    let load_peaks = twin.telemetry.normalized_load_peaks();
    let temp_tone = if latest.temp_c > twin.params.temp_limit_c {
        BadgeTone::Danger
    } else if latest.temp_c > twin.params.temp_limit_c * 0.9 {
        BadgeTone::Warning
    } else {
        BadgeTone::Success
    };

    let kpi_row = Element::new(Role::Generic, "KPI Metrics Row")
        .direction(Direction::Row)
        .align(Align::Stretch)
        .with_gap(10.0)
        .push(
            StatCard::new(
                "Zone-A Temp",
                format!("{:.1}C", latest.temp_c),
                format!("Lim {:.0}C", twin.params.temp_limit_c),
                temp_tone,
            )
            .footer(format!(
                "Kp={:.2} Ki={:.2} Kd={:.2}",
                twin.params.kp, twin.params.ki, twin.params.kd
            ))
            .min_width(120.0),
        )
        .push(
            StatCard::new(
                "Motor-1 RPM",
                format!("{:.0}", latest.motor_rpm),
                "Live",
                BadgeTone::Info,
            )
            .footer("Servo closed loop")
            .min_width(120.0),
        )
        .push(
            StatCard::new(
                "Current",
                format!("{:.2} A", latest.current_a),
                "RMS",
                BadgeTone::Neutral,
            )
            .footer("Phase U/V/W")
            .min_width(120.0),
        )
        .push(
            StatCard::new(
                "Load",
                format!("{:.0}%", latest.load_pct),
                if latest.load_pct > 85.0 {
                    "High"
                } else {
                    "Nominal"
                },
                if latest.load_pct > 85.0 {
                    BadgeTone::Warning
                } else {
                    BadgeTone::Success
                },
            )
            .footer("60s rolling window")
            .min_width(120.0),
        );

    let wave_card = Card::new("Load Transient Waveform")
        .push(
            Text::caption("Motor-1 Load Envelope (WaveformView)").color_role(ColorRole::TextMuted),
        )
        .push(WaveformView::new("Load Waveform", &load_peaks, 1.0).size(520.0, 72.0));

    let spark_card = Card::new("PID Temperature Response")
        .push(
            Text::caption("Zone-A Thermal Trace (RealtimeSparkline)")
                .color_role(ColorRole::TextMuted),
        )
        .push(
            RealtimeSparkline::new("Temperature Sparkline", &temps, 60)
                .size(520.0, 88.0)
                .color_role(if latest.temp_c > twin.params.temp_limit_c {
                    ColorRole::Danger
                } else {
                    ColorRole::Accent
                }),
        );

    View::Element(
        Element::new(Role::Generic, "Telemetry Charts Zone")
            .direction(Direction::Column)
            .with_gap(10.0)
            .flex_grow(1.0)
            .push(kpi_row)
            .push(wave_card)
            .push(spark_card),
    )
}
