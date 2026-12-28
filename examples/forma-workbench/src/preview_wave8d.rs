//! Wave 8D story builders for Scenarios 4, 6, 8, and the Zero-Dep Vector Charts Gallery
//! (`mobile-social-feed`, `iot-scada-telemetry`, `media-rtc-studio`, `vector-charts-gallery`).

use forma_design::SafeAreaInsets;
use forma_kernel::ColorRole;
use forma_rust_dsl::Align;
use forma_rust_dsl::prelude::{
    Avatar, Badge, BadgeTone, BottomNavItem, BottomNavigationBar, Card, Carousel, Element,
    FloatingActionButton, ListTile, LogEntry, LogLevel, LogViewer, NavigationHeader, PullToRefresh,
    SeekBar, SwipeActionRow, Text, View,
};

use crate::kits::charts::{
    BarChart, DonutChart, DonutSegment, Gauge, LevelMeter, LineChart, LineSeries,
    RealtimeSparkline, Sparkline, WaveformView,
};
use crate::kits::{
    AlarmBanner, CallControlBar, ParticipantGrid, PipelineGraph, SocialFeedCard, SubtitleOverlay,
    TopologyNode, TransportControls, VideoTile, VolumeControl,
};
use crate::knobs::KnobState;

/// Render one of the 4 Wave 8D Rust workbench stories, returning `None` for other story IDs.
pub(crate) fn build_wave8d_story(
    id: &str,
    knobs: &KnobState,
    compact_w: bool,
    card_w: f32,
) -> Option<View> {
    match id {
        "mobile-social-feed" => Some(build_mobile_social_feed(knobs, compact_w, card_w)),
        "iot-scada-telemetry" => Some(build_iot_scada_telemetry(knobs, compact_w, card_w)),
        "media-rtc-studio" => Some(build_media_rtc_studio(knobs, compact_w, card_w)),
        "vector-charts-gallery" => Some(build_vector_charts_gallery(knobs, compact_w, card_w)),
        _ => None,
    }
}

fn build_mobile_social_feed(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let active_tab = knobs.enum_index_or("active_tab", 0);
    let swipe_open = knobs.bool_or("swipe_open", true);
    let refreshing = knobs.bool_or("refreshing", true);
    let liked = knobs.bool_or("liked", false);
    let safe = if compact_w {
        SafeAreaInsets {
            top: 8.0,
            right: 0.0,
            bottom: 8.0,
            left: 0.0,
        }
    } else {
        SafeAreaInsets::default()
    };

    let slides: Vec<View> = vec![
        Card::new("Featured Release")
            .accent_border(true)
            .push(Badge::new("Wave 8D").tone(BadgeTone::Accent))
            .push(Text::title("Zero-Dep Vector Charts").color_role(ColorRole::Text))
            .push(
                Text::caption("Pure SceneItem::Path ribbons rendered identically on CPU & GPU.")
                    .color_role(ColorRole::TextMuted),
            )
            .into(),
        Card::new("Offline Ready")
            .push(Badge::new("wasm32 + Mobile").tone(BadgeTone::Success))
            .push(Text::title("11 Core Crates Locked").color_role(ColorRole::Text))
            .push(
                Text::caption("No third-party charting bloat added to forma-kernel or DSL.")
                    .color_role(ColorRole::TextMuted),
            )
            .into(),
    ];

    let feed = Element::column(8.0)
        .push(Carousel::new("Highlights", slides, 0).action_prefix("mob:car"))
        .push(
            SocialFeedCard::new(
                "Lin Wei",
                "@linwei",
                "4m",
                "Shipped the 25-story FormaUI Workbench with live ColorRole gauges and waveforms.",
                "mob:post",
            )
            .preview(
                "forma-workbench v0.8",
                "9 scenarios · Rust + Forma-TS dual frontend",
            )
            .stats(if liked { 129 } else { 128 }, liked, 24, 19),
        )
        .push(
            SwipeActionRow::new(
                "Pinned Note",
                ListTile::new("Release Checklist")
                    .subtitle("macOS + Podman Linux gates passing")
                    .leading(Avatar::new("RC").size(32.0))
                    .trailing(Badge::new("Open").tone(BadgeTone::Info))
                    .action("mob:tile:open"),
                swipe_open,
            )
            .action_item("Archive", BadgeTone::Info, "mob:row:archive")
            .action_item("Delete", BadgeTone::Danger, "mob:row:delete"),
        );

    Element::column(8.0)
        .width(card_w)
        .push(
            NavigationHeader::new("Discover")
                .subtitle("Following · Wave 8D")
                .back_action("mob:back")
                .safe_area(safe)
                .trailing(Badge::new("LIVE").tone(BadgeTone::Success)),
        )
        .push(
            PullToRefresh::new("Feed Refresh", feed)
                .refreshing(refreshing)
                .pull_ratio(if refreshing { 1.0 } else { 0.0 }),
        )
        .push(
            Element::row(8.0).align(Align::Center).push(
                FloatingActionButton::new("+ Compose", "Create new post")
                    .extended(true)
                    .action("mob:fab"),
            ),
        )
        .push(
            BottomNavigationBar::new(
                "Primary Navigation",
                [
                    BottomNavItem::new("Home"),
                    BottomNavItem::new("Feed").dot(true),
                    BottomNavItem::new("Inbox").badge(7),
                    BottomNavItem::new("Profile"),
                ],
                active_tab,
            )
            .action_prefix("mob:tab")
            .safe_area(safe),
        )
        .into()
}

fn build_iot_scada_telemetry(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let min_level = match knobs.enum_index_or("log_level", 0) {
        1 => LogLevel::Info,
        2 => LogLevel::Warn,
        3 => LogLevel::Error,
        _ => LogLevel::Trace,
    };
    let acknowledged = knobs.bool_or("acknowledged", false);
    let muted = knobs.bool_or("muted", false);
    let temp = knobs.number_or("temperature", 74.0) as f32;

    let samples = [
        42.0, 48.0, 51.0, 47.0, 59.0, 66.0, 63.0, 71.0, 68.0, 74.0, 79.0, 72.0, 74.0,
    ];

    let logs = vec![
        LogEntry::new(
            "14:20:01",
            LogLevel::Trace,
            "plc-01",
            "heartbeat cycle=4102",
        ),
        LogEntry::new(
            "14:20:03",
            LogLevel::Info,
            "ingest",
            "batch committed rows=512",
        ),
        LogEntry::new(
            "14:20:05",
            LogLevel::Warn,
            "boiler",
            "temp nearing warning threshold 75C",
        ),
        LogEntry::new(
            "14:20:07",
            LogLevel::Error,
            "valve-3",
            "pressure spike detected +14 PSI",
        ),
        LogEntry::new(
            "14:20:09",
            LogLevel::Info,
            "ctrl",
            "auto-dampening engaged ratio=0.82",
        ),
        LogEntry::new(
            "14:20:11",
            LogLevel::Warn,
            "net",
            "telemetry jitter 18ms on edge-gw-02",
        ),
    ];

    let gauge_w = if compact_w {
        (card_w - 24.0).min(170.0)
    } else {
        156.0
    };
    let spark_w = if compact_w {
        card_w - 32.0
    } else {
        (card_w - 240.0).max(180.0)
    };

    let meters = Element::row(10.0)
        .align(Align::Center)
        .flex_wrap(true)
        .push(
            Gauge::new("Core Temp", temp, 0.0, 120.0)
                .unit("C")
                .width(gauge_w),
        )
        .push(
            Card::new("Realtime Load")
                .push(Text::caption("Edge GW-02 Load (%)").color_role(ColorRole::TextMuted))
                .push(
                    RealtimeSparkline::new("Edge Load Sparkline", &samples, 12)
                        .size(spark_w, 54.0)
                        .color_role(ColorRole::Warning),
                )
                .push(
                    Element::row(8.0)
                        .align(Align::Center)
                        .push(Text::caption("Signal").color_role(ColorRole::TextMuted))
                        .push(LevelMeter::new("Signal Level", 0.78).peak(0.92)),
                ),
        );

    let graph = PipelineGraph::new(
        "SCADA Topology",
        vec![
            TopologyNode::new("PLC-01", "1.2ms ok", BadgeTone::Success),
            TopologyNode::new("Edge GW", "74C warn", BadgeTone::Warning),
            TopologyNode::new("Broker", "14.2k/s", BadgeTone::Success),
            TopologyNode::new("Valve-3", "ALM-402", BadgeTone::Danger),
        ],
    );

    Element::column(10.0)
        .width(card_w)
        .push(
            AlarmBanner::new(
                BadgeTone::Danger,
                "ALM-402",
                "Valve-3 pressure spike above safe envelope",
                "iot:alm",
            )
            .acknowledged(acknowledged)
            .muted(muted),
        )
        .push(meters)
        .push(graph)
        .push(
            LogViewer::new("Telemetry Stream", logs)
                .min_level(min_level)
                .viewport_height(150.0)
                .sticky_bottom(true),
        )
        .into()
}

fn build_media_rtc_studio(knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let playing = knobs.bool_or("playing", true);
    let muted = knobs.bool_or("muted", false);
    let progress = knobs.number_or("progress", 0.42) as f32;
    let hand_raised = knobs.bool_or("hand_raised", false);

    let peaks = [
        0.18, 0.34, 0.56, 0.88, 0.62, 0.40, 0.74, 0.95, 0.51, 0.28, 0.67, 0.83, 0.45, 0.30, 0.72,
        0.91, 0.60, 0.38, 0.54, 0.79, 0.42, 0.22, 0.49, 0.68, 0.35, 0.58, 0.84, 0.47,
    ];
    let wave_w = (card_w - 36.0).max(180.0);
    let seek_w = (card_w - 110.0).max(140.0);

    let tiles = vec![
        VideoTile::new("Ada Chen", "Host · 1080p", true, false),
        VideoTile::new("Devon Park", "Design Lead", false, false),
        VideoTile::new("Mina Sato", "Render Eng", false, true),
        VideoTile::new("Theo Ruiz", "QA Lead", false, false),
    ];

    Element::column(8.0)
        .width(card_w)
        .push(ParticipantGrid::new(
            tiles,
            if compact_w { card_w } else { card_w - 4.0 },
        ))
        .push(SubtitleOverlay::new(
            "Ada",
            "GPU and CPU backends now match on every closed-polygon chart path.",
        ))
        .push(
            Card::new("Audio Timeline")
                .push(WaveformView::new("Master Waveform", &peaks, progress).size(wave_w, 34.0))
                .push(
                    SeekBar::new("Session Seek", progress * 240.0, 180.0, 240.0)
                        .width(seek_w)
                        .chapters([0.2, 0.5, 0.78])
                        .action_prefix("media:seek"),
                )
                .push(
                    Element::row(10.0)
                        .align(Align::Center)
                        .flex_wrap(true)
                        .push(TransportControls::new(playing, "1.25x", false, "media:tx"))
                        .push(VolumeControl::new(muted, 0.76, "media:vol:mute")),
                ),
        )
        .push(CallControlBar::new(
            muted,
            true,
            true,
            hand_raised,
            "media:call",
        ))
        .into()
}

fn build_vector_charts_gallery(_knobs: &KnobState, compact_w: bool, card_w: f32) -> View {
    let chart_w = if compact_w {
        (card_w - 32.0).max(180.0)
    } else {
        290.0
    };
    let spark_data = [12.0, 19.0, 16.0, 27.0, 24.0, 34.0, 31.0, 42.0, 39.0, 48.0];
    let bars = [
        ("Mon", 42.0),
        ("Tue", 68.0),
        ("Wed", 55.0),
        ("Thu", 89.0),
        ("Fri", 74.0),
        ("Sat", 61.0),
    ];
    let series = vec![
        LineSeries::new(
            "Frame P50",
            &[0.38, 0.41, 0.39, 0.36, 0.38, 0.37],
            ColorRole::Success,
        ),
        LineSeries::new(
            "Frame P95",
            &[0.45, 0.49, 0.46, 0.44, 0.45, 0.43],
            ColorRole::Accent,
        ),
        LineSeries::new(
            "Budget",
            &[0.60, 0.60, 0.60, 0.60, 0.60, 0.60],
            ColorRole::Warning,
        ),
    ];
    let segments = vec![
        DonutSegment::new("Rust", 64.0, ColorRole::Accent),
        DonutSegment::new("TS", 22.0, ColorRole::Info),
        DonutSegment::new("Tests", 14.0, ColorRole::Success),
    ];
    let peaks = [
        0.25, 0.55, 0.90, 0.48, 0.72, 0.33, 0.81, 0.60, 0.42, 0.76, 0.29, 0.64,
    ];

    let row1 = Element::row(10.0)
        .flex_wrap(true)
        .push(
            Card::new("Sparkline & BarChart")
                .push(Text::caption("Sparkline (Area Fill)").color_role(ColorRole::TextMuted))
                .push(
                    Sparkline::new("Throughput Sparkline", &spark_data)
                        .size(chart_w, 48.0)
                        .color_role(ColorRole::Accent),
                )
                .push(Text::caption("BarChart (Normalized)").color_role(ColorRole::TextMuted))
                .push(BarChart::new("Weekly Deploys", bars).size(chart_w, 96.0)),
        )
        .push(
            Card::new("Multi-Series LineChart")
                .push(Text::caption("Render Latency (ms)").color_role(ColorRole::TextMuted))
                .push(LineChart::new("Latency Series", series).size(chart_w, 120.0)),
        );

    let row2 = Element::row(10.0)
        .flex_wrap(true)
        .push(
            Card::new("DonutChart")
                .push(DonutChart::new("LOC Mix", segments).center_label("11 crates")),
        )
        .push(
            Card::new("Gauge, LevelMeter & Waveform")
                .push(
                    Element::row(12.0)
                        .align(Align::Center)
                        .flex_wrap(true)
                        .push(
                            Gauge::new("Thermal", 68.0, 0.0, 100.0)
                                .unit("%")
                                .width(140.0),
                        )
                        .push(LevelMeter::new("Bus A", 0.72).peak(0.88).vertical(true)),
                )
                .push(WaveformView::new("Sample Wave", &peaks, 0.62).size(chart_w, 36.0)),
        );

    Element::column(10.0)
        .width(card_w)
        .push(row1)
        .push(row2)
        .into()
}
