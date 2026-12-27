//! Four authentic embedded device display scenes built with `SceneItem` primitives.

use forma_design::embedded_hmi_pack;
use forma_kernel::{Rect, SceneItem, Stroke};
use forma_render::embedded::font::{BitmapTextStyle, measure_bitmap_text};

use crate::gfx::{
    Rgba, annular_arc, card, circle, dashed_hline, deg_to_rad, gradient_arc, gradient_card,
    polyline, radial_tick, segmented_bar, shadow_card, solid_rect, spark_area_fill, tapered_needle,
    text_center, text_center_in, text_left, text_right, warning_triangle, with_alpha,
};

const BLACK: Rgba = [0, 0, 0, 255];
const WHITE: Rgba = [255, 255, 255, 255];
const EMERALD: Rgba = [52, 211, 153, 255];
const AMBER: Rgba = [245, 158, 11, 255];
const ORANGE: Rgba = [251, 146, 60, 255];
const RED: Rgba = [248, 113, 113, 255];

/// Live telemetry metrics for the HMI right-hand card (used for dirty-rect proof).
#[derive(Copy, Clone, Debug)]
pub(crate) struct HmiTelemetry {
    pub cpu_pct: u8,
    pub mem_pct: u8,
    pub pwr_pct: u8,
    pub can_pct: u8,
    pub bus_kbps: u16,
    pub errors: u8,
}

impl HmiTelemetry {
    pub const INITIAL: Self = Self {
        cpu_pct: 62,
        mem_pct: 48,
        pwr_pct: 79,
        can_pct: 31,
        bus_kbps: 500,
        errors: 0,
    };

    pub const UPDATED: Self = Self {
        cpu_pct: 74,
        mem_pct: 55,
        pwr_pct: 84,
        can_pct: 42,
        bus_kbps: 500,
        errors: 0,
    };
}

/// Bounds of the HMI right-hand telemetry card targeted by partial dirty-rect flush.
pub(crate) const HMI_TELEMETRY_RECT: Rect = Rect {
    x: 544.0,
    y: 56.0,
    width: 240.0,
    height: 198.0,
};

/// Scene 1: `320x240` Smart Thermostat / Industrial Temp Controller (`Rgb565Be`).
pub(crate) fn build_thermostat_320x240() -> (Rgba, Vec<SceneItem>) {
    let hmi = embedded_hmi_pack();
    let colors = hmi.dark.colors;
    let bg = colors.background;
    let surface = colors.surface;
    let elevated = colors.elevated;
    let text = colors.text;
    let muted = colors.text_muted;
    let accent = colors.accent;
    let focus_ring = colors.focus_ring;
    let border_dim = [48, 58, 76, 255];
    let track_dark = [30, 38, 52, 255];

    let mut items = Vec::with_capacity(512);

    // Top slim header bar
    solid_rect(&mut items, 0.0, 0.0, 320.0, 23.0, surface);
    solid_rect(&mut items, 0.0, 23.0, 320.0, 1.0, border_dim);
    solid_rect(&mut items, 10.0, 6.0, 3.0, 11.0, accent);
    text_left(
        &mut items,
        17.0,
        8.0,
        "THERMOSTAT-01",
        BitmapTextStyle {
            scale: 1,
            color: text,
            letter_spacing: 1,
        },
    );
    text_right(
        &mut items,
        310.0,
        8.0,
        "14:22",
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );
    text_right(
        &mut items,
        270.0,
        8.0,
        "ONLINE",
        BitmapTextStyle {
            scale: 1,
            color: EMERALD,
            letter_spacing: 1,
        },
    );
    circle(&mut items, 229.0, 11.5, 2.5, EMERALD);

    // Left circular vector dial card
    let dial_card = Rect {
        x: 10.0,
        y: 31.0,
        width: 178.0,
        height: 173.0,
    };
    shadow_card(&mut items, dial_card, 10.0, [0, 0, 0, 90], 4.0, 2.0);
    gradient_card(
        &mut items,
        dial_card,
        10.0,
        [24, 30, 42, 255],
        [15, 19, 27, 255],
        Some(Stroke {
            width: 1.0,
            color: border_dim,
        }),
    );

    let (cx, cy) = (99.0, 116.0);
    let (start_deg, end_deg, active_deg) = (135.0, 405.0, 336.0);

    // Subtle concentric bevel ring behind the dial arc
    annular_arc(
        &mut items,
        cx,
        cy,
        73.0,
        74.5,
        0.0,
        360.0,
        48,
        [34, 42, 58, 255],
        false,
    );
    // Track groove
    annular_arc(
        &mut items, cx, cy, 56.0, 66.0, start_deg, end_deg, 44, track_dark, true,
    );
    // Smooth gradient active progress arc (cool cyan -> teal -> amber -> warm orange)
    gradient_arc(
        &mut items,
        cx,
        cy,
        56.0,
        66.0,
        start_deg,
        active_deg,
        36,
        &[(0.0, accent), (0.45, EMERALD), (0.78, AMBER), (1.0, ORANGE)],
    );
    // Outer precision tick marks
    for i in 0..=20 {
        let t = i as f32 / 20.0;
        let a = start_deg + (end_deg - start_deg) * t;
        let is_major = i % 5 == 0;
        let tick_c = if a <= active_deg {
            [170, 210, 235, 255]
        } else {
            [68, 82, 102, 255]
        };
        radial_tick(
            &mut items,
            cx,
            cy,
            a,
            68.5,
            if is_major { 74.0 } else { 71.5 },
            if is_major { 1.6 } else { 1.0 },
            tick_c,
        );
    }

    // Active setpoint thumb handle at active_deg
    let knob_a = deg_to_rad(active_deg);
    let kx = cx + knob_a.cos() * 61.0;
    let ky = cy + knob_a.sin() * 61.0;
    circle(&mut items, kx, ky, 7.2, with_alpha(ORANGE, 90));
    circle(&mut items, kx, ky, 5.2, WHITE);
    circle(&mut items, kx, ky, 2.5, ORANGE);

    // Center readout
    text_center(
        &mut items,
        cx,
        92.0,
        "22.5C",
        BitmapTextStyle {
            scale: 2,
            color: WHITE,
            letter_spacing: 1,
        },
    );
    text_center(
        &mut items,
        cx,
        112.0,
        "TARGET 22.0C",
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );

    // Status pill badge inside dial
    let pill = Rect {
        x: cx - 34.0,
        y: 127.0,
        width: 68.0,
        height: 17.0,
    };
    card(
        &mut items,
        pill,
        8.5,
        [14, 38, 52, 255],
        Some(Stroke {
            width: 1.0,
            color: with_alpha(accent, 180),
        }),
    );
    circle(&mut items, pill.x + 10.0, pill.y + 8.5, 2.6, accent);
    text_left(
        &mut items,
        pill.x + 17.0,
        pill.y + 5.0,
        "COOLING",
        BitmapTextStyle {
            scale: 1,
            color: accent,
            letter_spacing: 1,
        },
    );

    // Scale endpoints at bottom gap
    text_center(
        &mut items,
        54.0,
        177.0,
        "15",
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );
    text_center(
        &mut items,
        144.0,
        177.0,
        "30",
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );
    text_center(
        &mut items,
        cx,
        177.0,
        "SETPT",
        BitmapTextStyle {
            scale: 1,
            color: [108, 124, 148, 255],
            letter_spacing: 1,
        },
    );

    // Right metric cards stack
    let metrics: [(&str, &str, Rgba, f32); 3] = [
        ("HUMIDITY", "48%", accent, 0.48),
        ("FAN SPEED", "AUTO", EMERALD, 0.65),
        ("POWER", "1.2kW", AMBER, 0.40),
    ];
    for (idx, (label, val, col, ratio)) in metrics.iter().enumerate() {
        let cy_card = 31.0 + idx as f32 * 48.0;
        let r = Rect {
            x: 196.0,
            y: cy_card,
            width: 114.0,
            height: 42.0,
        };
        gradient_card(
            &mut items,
            r,
            7.0,
            [24, 30, 42, 255],
            [17, 21, 30, 255],
            Some(Stroke {
                width: 1.0,
                color: border_dim,
            }),
        );
        // Left color indicator strip
        card(
            &mut items,
            Rect {
                x: r.x + 1.0,
                y: r.y + 8.0,
                width: 3.0,
                height: r.height - 16.0,
            },
            1.5,
            *col,
            None,
        );
        text_left(
            &mut items,
            r.x + 10.0,
            r.y + 7.0,
            label,
            BitmapTextStyle {
                scale: 1,
                color: muted,
                letter_spacing: 1,
            },
        );
        text_left(
            &mut items,
            r.x + 10.0,
            r.y + 19.0,
            val,
            BitmapTextStyle {
                scale: 2,
                color: WHITE,
                letter_spacing: 1,
            },
        );
        // Compact right-hand vertical meter
        card(
            &mut items,
            Rect {
                x: r.x + r.width - 13.0,
                y: r.y + 8.0,
                width: 5.0,
                height: 26.0,
            },
            2.5,
            track_dark,
            None,
        );
        let fill_h = (26.0 * ratio).round().max(4.0);
        card(
            &mut items,
            Rect {
                x: r.x + r.width - 13.0,
                y: r.y + 8.0 + (26.0 - fill_h),
                width: 5.0,
                height: fill_h,
            },
            2.5,
            *col,
            None,
        );
    }

    // Mode selector pills with rotary amber focus ring on COOL
    let modes = [("HEAT", false), ("COOL", true), ("ECO", false)];
    for (i, (label, active)) in modes.iter().enumerate() {
        let px = 196.0 + i as f32 * 39.0;
        let pr = Rect {
            x: px,
            y: 176.0,
            width: 36.0,
            height: 27.0,
        };
        if *active {
            // Outer rotary focus ring
            card(
                &mut items,
                Rect {
                    x: pr.x - 2.0,
                    y: pr.y - 2.0,
                    width: pr.width + 4.0,
                    height: pr.height + 4.0,
                },
                8.0,
                [0, 0, 0, 0],
                Some(Stroke {
                    width: 2.0,
                    color: focus_ring,
                }),
            );
            card(&mut items, pr, 6.0, accent, None);
            text_center_in(
                &mut items,
                pr,
                label,
                BitmapTextStyle {
                    scale: 1,
                    color: colors.on_accent,
                    letter_spacing: 1,
                },
            );
        } else {
            card(
                &mut items,
                pr,
                6.0,
                elevated,
                Some(Stroke {
                    width: 1.0,
                    color: border_dim,
                }),
            );
            text_center_in(
                &mut items,
                pr,
                label,
                BitmapTextStyle {
                    scale: 1,
                    color: muted,
                    letter_spacing: 1,
                },
            );
        }
    }

    // Footer bar
    solid_rect(&mut items, 0.0, 213.0, 320.0, 1.0, border_dim);
    solid_rect(&mut items, 0.0, 214.0, 320.0, 26.0, [14, 17, 24, 255]);
    text_left(
        &mut items,
        10.0,
        224.0,
        "DIAL:SET   OK:MODE",
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );
    text_right(
        &mut items,
        310.0,
        224.0,
        "RGB565 5.1KB",
        BitmapTextStyle {
            scale: 1,
            color: accent,
            letter_spacing: 1,
        },
    );

    (bg, items)
}

/// Scene 2: `128x64` Ultra-low-RAM SSD1306 Sensor Node (`Mono1Bpp`, 128 B strip).
pub(crate) fn build_oled_128x64() -> (Rgba, Vec<SceneItem>) {
    let mut items = Vec::with_capacity(256);

    // Inverted white top header bar for razor-sharp 1-bit hierarchy
    solid_rect(&mut items, 0.0, 0.0, 128.0, 11.0, WHITE);
    text_left(
        &mut items,
        3.0,
        2.0,
        "NODE-04",
        BitmapTextStyle {
            scale: 1,
            color: BLACK,
            letter_spacing: 1,
        },
    );
    // Crisp ascending signal bars (black ink on white header)
    for i in 0..4u8 {
        let bh = 2.0 + f32::from(i) * 1.8;
        let bx = 91.0 + f32::from(i) * 3.0;
        let by = 9.0 - bh;
        solid_rect(&mut items, bx, by, 2.0, bh, BLACK);
    }
    // Crisp battery icon (outline + tip + 3 solid bars)
    solid_rect(&mut items, 108.0, 2.0, 15.0, 7.0, BLACK);
    solid_rect(&mut items, 109.0, 3.0, 13.0, 5.0, WHITE);
    solid_rect(&mut items, 123.0, 4.0, 2.0, 3.0, BLACK);
    solid_rect(&mut items, 110.0, 4.0, 3.0, 3.0, BLACK);
    solid_rect(&mut items, 114.0, 4.0, 3.0, 3.0, BLACK);
    solid_rect(&mut items, 118.0, 4.0, 3.0, 3.0, BLACK);

    // Dotted vertical divider between reading and sparkline
    for y in (14..50).step_by(3) {
        solid_rect(&mut items, 68.0, y as f32, 1.0, 2.0, WHITE);
    }

    // Left pane: bold temperature readout + humidity + OK badge
    text_left(
        &mut items,
        3.0,
        16.0,
        "24.8C",
        BitmapTextStyle {
            scale: 2,
            color: WHITE,
            letter_spacing: 1,
        },
    );
    text_left(
        &mut items,
        3.0,
        36.0,
        "RH 51%",
        BitmapTextStyle {
            scale: 1,
            color: WHITE,
            letter_spacing: 1,
        },
    );
    solid_rect(&mut items, 45.0, 35.0, 18.0, 9.0, WHITE);
    text_left(
        &mut items,
        49.0,
        36.0,
        "OK",
        BitmapTextStyle {
            scale: 1,
            color: BLACK,
            letter_spacing: 1,
        },
    );

    // Right pane: crisp 1-bit vector sparkline with min/max guides
    dashed_hline(&mut items, 72.0, 125.0, 15.0, 2.0, 3.0, WHITE);
    dashed_hline(&mut items, 72.0, 125.0, 28.0, 1.0, 4.0, WHITE);
    solid_rect(&mut items, 72.0, 41.0, 53.0, 1.0, WHITE);

    let samples: [f32; 13] = [
        0.25, 0.35, 0.30, 0.52, 0.45, 0.62, 0.55, 0.78, 0.68, 0.85, 0.72, 0.90, 0.82,
    ];
    let mut pts = Vec::with_capacity(samples.len());
    for (i, v) in samples.iter().enumerate() {
        let px = 73.0 + (i as f32 / (samples.len() - 1) as f32) * 50.0;
        let py = 40.0 - v * 23.0;
        pts.push((px, py));
    }
    polyline(&mut items, &pts, 1.6, WHITE, true);
    if let Some(&(lx, ly)) = pts.last() {
        circle(&mut items, lx, ly, 2.4, WHITE);
    }
    text_left(
        &mut items,
        72.0,
        44.0,
        "22",
        BitmapTextStyle {
            scale: 1,
            color: WHITE,
            letter_spacing: 1,
        },
    );
    text_right(
        &mut items,
        125.0,
        44.0,
        "26",
        BitmapTextStyle {
            scale: 1,
            color: WHITE,
            letter_spacing: 1,
        },
    );

    // Bottom divider + footer telemetry
    solid_rect(&mut items, 0.0, 53.0, 128.0, 1.0, WHITE);
    text_center(
        &mut items,
        64.0,
        56.0,
        "128B STRIP  SPI OK",
        BitmapTextStyle {
            scale: 1,
            color: WHITE,
            letter_spacing: 1,
        },
    );

    (BLACK, items)
}

/// Scene 3: `400x300` E-Ink Smart Shelf / Industrial IoT Status (`Gray4`, 1,600 B strip).
pub(crate) fn build_eink_400x300() -> (Rgba, Vec<SceneItem>) {
    // 4-tone high-contrast E-Ink paper palette aligned cleanly to Gray4 nibbles
    let paper: Rgba = [244, 244, 240, 255]; // crisp light paper
    let tint: Rgba = [214, 214, 214, 255]; // soft gray fill
    let mid: Rgba = [119, 119, 119, 255]; // mid gray
    let ink: Rgba = [17, 17, 17, 255]; // deep carbon ink
    let rule_light: Rgba = [187, 187, 187, 255];

    let mut items = Vec::with_capacity(512);

    // Editorial top header
    solid_rect(&mut items, 20.0, 13.0, 10.0, 16.0, ink);
    solid_rect(&mut items, 23.0, 17.0, 4.0, 4.0, paper);
    text_left(
        &mut items,
        36.0,
        14.0,
        "WAREHOUSE A-12",
        BitmapTextStyle {
            scale: 2,
            color: ink,
            letter_spacing: 1,
        },
    );
    text_right(
        &mut items,
        380.0,
        10.0,
        "SYNC 08:42",
        BitmapTextStyle {
            scale: 1,
            color: mid,
            letter_spacing: 1,
        },
    );
    // Battery indicator next to BAT 92%
    text_right(
        &mut items,
        352.0,
        23.0,
        "BAT 92%",
        BitmapTextStyle {
            scale: 1,
            color: ink,
            letter_spacing: 1,
        },
    );
    card(
        &mut items,
        Rect {
            x: 358.0,
            y: 22.0,
            width: 20.0,
            height: 9.0,
        },
        1.5,
        paper,
        Some(Stroke {
            width: 1.0,
            color: ink,
        }),
    );
    solid_rect(&mut items, 378.0, 24.5, 2.0, 4.0, ink);
    solid_rect(&mut items, 360.0, 24.0, 14.0, 5.0, ink);

    // Crisp 2px editorial header rule
    solid_rect(&mut items, 20.0, 41.0, 360.0, 2.0, ink);

    // Hero SKU card
    let sku_card = Rect {
        x: 20.0,
        y: 54.0,
        width: 156.0,
        height: 76.0,
    };
    card(&mut items, sku_card, 6.0, paper, None);
    items.push(SceneItem::RoundedRect {
        rect: Rect {
            x: 20.0,
            y: 54.0,
            width: 156.0,
            height: 6.0,
        },
        radii: [6.0, 6.0, 0.0, 0.0],
        fill: forma_kernel::Paint::Solid(ink),
        border: None,
        clip: None,
    });
    card(
        &mut items,
        sku_card,
        6.0,
        [0, 0, 0, 0],
        Some(Stroke {
            width: 1.5,
            color: ink,
        }),
    );
    text_left(
        &mut items,
        32.0,
        66.0,
        "TOTAL SKUS",
        BitmapTextStyle {
            scale: 1,
            color: mid,
            letter_spacing: 1,
        },
    );
    text_left(
        &mut items,
        32.0,
        82.0,
        "1,248",
        BitmapTextStyle {
            scale: 3,
            color: ink,
            letter_spacing: 1,
        },
    );
    text_left(
        &mut items,
        32.0,
        112.0,
        "ZONE A-D ACTIVE",
        BitmapTextStyle {
            scale: 1,
            color: mid,
            letter_spacing: 1,
        },
    );

    // Delta card
    let delta_card = Rect {
        x: 188.0,
        y: 54.0,
        width: 90.0,
        height: 76.0,
    };
    card(
        &mut items,
        delta_card,
        6.0,
        tint,
        Some(Stroke {
            width: 1.0,
            color: mid,
        }),
    );
    text_left(
        &mut items,
        200.0,
        66.0,
        "DELTA",
        BitmapTextStyle {
            scale: 1,
            color: mid,
            letter_spacing: 1,
        },
    );
    text_left(
        &mut items,
        200.0,
        85.0,
        "+14%",
        BitmapTextStyle {
            scale: 2,
            color: ink,
            letter_spacing: 1,
        },
    );
    text_left(
        &mut items,
        200.0,
        112.0,
        "VS LAST WK",
        BitmapTextStyle {
            scale: 1,
            color: mid,
            letter_spacing: 1,
        },
    );

    // Inverted carbon-ink Temperature card for visual punch
    let temp_card = Rect {
        x: 290.0,
        y: 54.0,
        width: 90.0,
        height: 76.0,
    };
    card(&mut items, temp_card, 6.0, ink, None);
    text_left(
        &mut items,
        302.0,
        66.0,
        "TEMP",
        BitmapTextStyle {
            scale: 1,
            color: tint,
            letter_spacing: 1,
        },
    );
    text_left(
        &mut items,
        302.0,
        85.0,
        "19.4C",
        BitmapTextStyle {
            scale: 2,
            color: paper,
            letter_spacing: 1,
        },
    );
    text_left(
        &mut items,
        302.0,
        112.0,
        "OPTIMAL",
        BitmapTextStyle {
            scale: 1,
            color: tint,
            letter_spacing: 1,
        },
    );

    // Weekly Throughput 4-Gray Rounded Bar Chart card
    let chart_card = Rect {
        x: 20.0,
        y: 142.0,
        width: 360.0,
        height: 114.0,
    };
    card(
        &mut items,
        chart_card,
        6.0,
        paper,
        Some(Stroke {
            width: 1.0,
            color: mid,
        }),
    );
    text_left(
        &mut items,
        32.0,
        152.0,
        "WEEKLY THROUGHPUT",
        BitmapTextStyle {
            scale: 1,
            color: ink,
            letter_spacing: 1,
        },
    );
    text_right(
        &mut items,
        368.0,
        152.0,
        "UNIT: PALLETS",
        BitmapTextStyle {
            scale: 1,
            color: mid,
            letter_spacing: 1,
        },
    );

    let base_y = 234.0;
    let top_y = 172.0;
    let chart_h = base_y - top_y;
    for (label, frac) in [("120", 1.0_f32), ("60", 0.5_f32), ("0", 0.0_f32)] {
        let gy = base_y - frac * chart_h;
        text_right(
            &mut items,
            52.0,
            gy - 3.5,
            label,
            BitmapTextStyle {
                scale: 1,
                color: mid,
                letter_spacing: 1,
            },
        );
        if frac > 0.0 {
            dashed_hline(&mut items, 60.0, 368.0, gy, 3.0, 4.0, rule_light);
        }
    }
    solid_rect(&mut items, 60.0, base_y, 308.0, 1.5, ink);

    type BarEntry<'a> = (&'a str, f32, Rgba, Option<Stroke>, Option<&'a str>);
    let bars: [BarEntry<'_>; 7] = [
        ("M", 0.54, mid, None, None),
        ("T", 0.72, mid, None, None),
        ("W", 0.64, mid, None, None),
        ("T", 0.80, [85, 85, 85, 255], None, None),
        ("F", 0.94, ink, None, Some("112")),
        (
            "S",
            0.38,
            tint,
            Some(Stroke {
                width: 1.0,
                color: ink,
            }),
            None,
        ),
        (
            "S",
            0.29,
            tint,
            Some(Stroke {
                width: 1.0,
                color: ink,
            }),
            None,
        ),
    ];
    let bar_w = 28.0;
    let gap = 15.0;
    let start_x = 71.0;
    for (i, (day, val, col, border, peak)) in bars.iter().enumerate() {
        let bx = start_x + i as f32 * (bar_w + gap);
        let bh = (val * chart_h).round();
        let by = base_y - bh;
        items.push(SceneItem::RoundedRect {
            rect: Rect {
                x: bx,
                y: by,
                width: bar_w,
                height: bh,
            },
            radii: [3.0, 3.0, 0.0, 0.0],
            fill: forma_kernel::Paint::Solid(*col),
            border: *border,
            clip: None,
        });
        if let Some(lbl) = peak {
            text_center(
                &mut items,
                bx + bar_w * 0.5,
                by - 10.0,
                lbl,
                BitmapTextStyle {
                    scale: 1,
                    color: ink,
                    letter_spacing: 1,
                },
            );
        }
        text_center(
            &mut items,
            bx + bar_w * 0.5,
            base_y + 6.0,
            day,
            BitmapTextStyle {
                scale: 1,
                color: ink,
                letter_spacing: 1,
            },
        );
    }

    // Solid carbon-ink footer strip
    solid_rect(&mut items, 0.0, 268.0, 400.0, 32.0, ink);
    text_left(
        &mut items,
        20.0,
        280.0,
        "E-INK 4GRAY | 1.6KB STRIP",
        BitmapTextStyle {
            scale: 1,
            color: paper,
            letter_spacing: 1,
        },
    );
    text_right(
        &mut items,
        380.0,
        280.0,
        "PARTIAL REFRESH OK",
        BitmapTextStyle {
            scale: 1,
            color: tint,
            letter_spacing: 1,
        },
    );

    (paper, items)
}

/// Emits the right-hand HMI telemetry card (also reused for dirty-rect updates).
pub(crate) fn push_hmi_telemetry_card(items: &mut Vec<SceneItem>, data: HmiTelemetry) {
    let hmi = embedded_hmi_pack();
    let colors = hmi.dark.colors;
    let muted = colors.text_muted;
    let accent = colors.accent;
    let border_dim = [48, 58, 76, 255];
    let track_dark = [30, 38, 52, 255];
    let r = HMI_TELEMETRY_RECT;

    gradient_card(
        items,
        r,
        10.0,
        [24, 30, 42, 255],
        [15, 19, 27, 255],
        Some(Stroke {
            width: 1.0,
            color: border_dim,
        }),
    );
    text_left(
        items,
        r.x + 16.0,
        r.y + 14.0,
        "SYS TELEMETRY",
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );
    circle(items, r.x + r.width - 18.0, r.y + 17.5, 3.0, EMERALD);

    let rows: [(&str, u8, Rgba); 4] = [
        ("CPU", data.cpu_pct, accent),
        ("MEM", data.mem_pct, [96, 165, 250, 255]),
        ("PWR", data.pwr_pct, AMBER),
        ("CAN", data.can_pct, EMERALD),
    ];
    for (idx, (label, pct, col)) in rows.iter().enumerate() {
        let ry = r.y + 40.0 + idx as f32 * 33.0;
        let pct_str = format!("{pct}%");
        text_left(
            items,
            r.x + 16.0,
            ry,
            label,
            BitmapTextStyle {
                scale: 1,
                color: WHITE,
                letter_spacing: 1,
            },
        );
        text_right(
            items,
            r.x + r.width - 16.0,
            ry,
            &pct_str,
            BitmapTextStyle {
                scale: 1,
                color: *col,
                letter_spacing: 1,
            },
        );
        segmented_bar(
            items,
            r.x + 16.0,
            ry + 12.0,
            r.width - 32.0,
            10.0,
            14,
            3.0,
            f32::from(*pct) / 100.0,
            *col,
            track_dark,
        );
    }

    solid_rect(
        items,
        r.x + 16.0,
        r.y + 172.0,
        r.width - 32.0,
        1.0,
        border_dim,
    );
    let bus_str = format!("BUS {}KBPS", data.bus_kbps);
    let err_str = format!("ERR {}", data.errors);
    text_left(
        items,
        r.x + 16.0,
        r.y + 181.0,
        &bus_str,
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );
    text_right(
        items,
        r.x + r.width - 16.0,
        r.y + 181.0,
        &err_str,
        BitmapTextStyle {
            scale: 1,
            color: EMERALD,
            letter_spacing: 1,
        },
    );
}

/// Scene 4: `800x480` Automotive / Industrial SCADA HMI Cockpit (`Rgb565Le`, 12,800 B strip).
pub(crate) fn build_hmi_800x480(telemetry: HmiTelemetry) -> (Rgba, Vec<SceneItem>) {
    let hmi = embedded_hmi_pack();
    let colors = hmi.dark.colors;
    let bg = colors.background;
    let surface = colors.surface;
    let elevated = colors.elevated;
    let text = colors.text;
    let muted = colors.text_muted;
    let accent = colors.accent;
    let focus_ring = colors.focus_ring;
    let border_dim = [48, 58, 76, 255];
    let track_dark = [30, 38, 52, 255];

    let mut items = Vec::with_capacity(1024);

    // Top status bar
    solid_rect(&mut items, 0.0, 0.0, 800.0, 41.0, surface);
    solid_rect(&mut items, 0.0, 41.0, 800.0, 1.0, border_dim);
    card(
        &mut items,
        Rect {
            x: 18.0,
            y: 11.0,
            width: 4.0,
            height: 20.0,
        },
        2.0,
        accent,
        None,
    );
    text_left(
        &mut items,
        30.0,
        14.0,
        "FORMA HMI v0.1",
        BitmapTextStyle {
            scale: 2,
            color: text,
            letter_spacing: 1,
        },
    );

    // SYSTEM NOMINAL status pill
    let nom_pill = Rect {
        x: 222.0,
        y: 10.0,
        width: 120.0,
        height: 22.0,
    };
    card(
        &mut items,
        nom_pill,
        11.0,
        [14, 42, 34, 255],
        Some(Stroke {
            width: 1.0,
            color: with_alpha(EMERALD, 175),
        }),
    );
    circle(
        &mut items,
        nom_pill.x + 12.0,
        nom_pill.y + 11.0,
        3.2,
        EMERALD,
    );
    text_left(
        &mut items,
        nom_pill.x + 21.0,
        nom_pill.y + 7.5,
        "SYSTEM NOMINAL",
        BitmapTextStyle {
            scale: 1,
            color: EMERALD,
            letter_spacing: 1,
        },
    );

    // Clock + CAN OK pill
    text_right(
        &mut items,
        704.0,
        14.0,
        "12:45:08",
        BitmapTextStyle {
            scale: 2,
            color: WHITE,
            letter_spacing: 1,
        },
    );
    let can_pill = Rect {
        x: 720.0,
        y: 10.0,
        width: 64.0,
        height: 22.0,
    };
    card(
        &mut items,
        can_pill,
        11.0,
        [16, 38, 52, 255],
        Some(Stroke {
            width: 1.0,
            color: with_alpha(accent, 180),
        }),
    );
    text_center_in(
        &mut items,
        can_pill,
        "CAN OK",
        BitmapTextStyle {
            scale: 1,
            color: accent,
            letter_spacing: 1,
        },
    );

    // Upper Left Card: RPM / SPEED Gauge
    let rpm_card = Rect {
        x: 16.0,
        y: 56.0,
        width: 250.0,
        height: 198.0,
    };
    shadow_card(&mut items, rpm_card, 10.0, [0, 0, 0, 95], 5.0, 2.0);
    gradient_card(
        &mut items,
        rpm_card,
        10.0,
        [24, 30, 42, 255],
        [15, 19, 27, 255],
        Some(Stroke {
            width: 1.0,
            color: border_dim,
        }),
    );
    text_left(
        &mut items,
        rpm_card.x + 16.0,
        rpm_card.y + 14.0,
        "ENGINE SPEED",
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );
    circle(
        &mut items,
        rpm_card.x + rpm_card.width - 18.0,
        rpm_card.y + 17.5,
        3.0,
        accent,
    );

    let (rcx, rcy) = (141.0, 162.0);
    annular_arc(
        &mut items,
        rcx,
        rcy,
        73.0,
        74.5,
        0.0,
        360.0,
        48,
        [34, 42, 58, 255],
        false,
    );
    annular_arc(
        &mut items, rcx, rcy, 55.0, 66.0, 135.0, 405.0, 48, track_dark, true,
    );
    // Redline zone
    annular_arc(
        &mut items,
        rcx,
        rcy,
        55.0,
        66.0,
        351.0,
        405.0,
        14,
        with_alpha(RED, 160),
        true,
    );
    // Active RPM arc (3420 / 8000 = 42.75% of 270 deg = 115.4 deg -> 250.4 deg)
    let rpm_angle = 135.0 + (3420.0 / 8000.0) * 270.0;
    gradient_arc(
        &mut items,
        rcx,
        rcy,
        55.0,
        66.0,
        135.0,
        rpm_angle,
        30,
        &[(0.0, [14, 165, 233, 255]), (0.7, accent), (1.0, EMERALD)],
    );
    for i in 0..=16 {
        let t = i as f32 / 16.0;
        let a = 135.0 + t * 270.0;
        let major = i % 4 == 0;
        let tc = if i >= 13 {
            RED
        } else if major {
            WHITE
        } else {
            [82, 96, 118, 255]
        };
        radial_tick(
            &mut items,
            rcx,
            rcy,
            a,
            68.0,
            if major { 75.0 } else { 71.5 },
            if major { 1.8 } else { 1.0 },
            tc,
        );
        if major {
            let rad = deg_to_rad(a);
            let lx = rcx + rad.cos() * 44.0;
            let ly = rcy + rad.sin() * 44.0 - 3.5;
            let lbl = format!("{}", i / 2);
            text_center(
                &mut items,
                lx,
                ly,
                &lbl,
                BitmapTextStyle {
                    scale: 1,
                    color: muted,
                    letter_spacing: 1,
                },
            );
        }
    }
    tapered_needle(
        &mut items,
        rcx,
        rcy,
        rpm_angle,
        12.0,
        56.0,
        3.2,
        1.0,
        [255, 107, 107, 255],
    );
    circle(&mut items, rcx, rcy, 8.0, [40, 48, 64, 255]);
    circle(&mut items, rcx, rcy, 4.5, WHITE);
    text_center(
        &mut items,
        rcx,
        198.0,
        "3420",
        BitmapTextStyle {
            scale: 2,
            color: WHITE,
            letter_spacing: 1,
        },
    );
    text_center(
        &mut items,
        rcx,
        216.0,
        "RPM",
        BitmapTextStyle {
            scale: 1,
            color: accent,
            letter_spacing: 1,
        },
    );

    // Upper Center Card: TEMP / LOAD Gauge
    let tmp_card = Rect {
        x: 280.0,
        y: 56.0,
        width: 250.0,
        height: 198.0,
    };
    shadow_card(&mut items, tmp_card, 10.0, [0, 0, 0, 95], 5.0, 2.0);
    gradient_card(
        &mut items,
        tmp_card,
        10.0,
        [24, 30, 42, 255],
        [15, 19, 27, 255],
        Some(Stroke {
            width: 1.0,
            color: border_dim,
        }),
    );
    text_left(
        &mut items,
        tmp_card.x + 16.0,
        tmp_card.y + 14.0,
        "THERMAL LOAD",
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );
    text_right(
        &mut items,
        tmp_card.x + tmp_card.width - 16.0,
        tmp_card.y + 14.0,
        "NOM",
        BitmapTextStyle {
            scale: 1,
            color: EMERALD,
            letter_spacing: 1,
        },
    );

    let (tcx, tcy) = (405.0, 162.0);
    annular_arc(
        &mut items,
        tcx,
        tcy,
        73.0,
        74.5,
        0.0,
        360.0,
        48,
        [34, 42, 58, 255],
        false,
    );
    // Multi-zone temperature bands: green / amber / red
    annular_arc(
        &mut items,
        tcx,
        tcy,
        55.0,
        66.0,
        135.0,
        265.0,
        24,
        with_alpha(EMERALD, 120),
        true,
    );
    annular_arc(
        &mut items,
        tcx,
        tcy,
        55.0,
        66.0,
        270.0,
        340.0,
        16,
        with_alpha(AMBER, 125),
        false,
    );
    annular_arc(
        &mut items,
        tcx,
        tcy,
        55.0,
        66.0,
        345.0,
        405.0,
        14,
        with_alpha(RED, 150),
        true,
    );
    // Bright active arc for 74C (range 20..120C)
    let tmp_angle = 135.0 + ((74.0 - 20.0) / 100.0) * 270.0;
    gradient_arc(
        &mut items,
        tcx,
        tcy,
        58.0,
        63.0,
        135.0,
        tmp_angle,
        28,
        &[(0.0, EMERALD), (0.75, [132, 224, 128, 255]), (1.0, AMBER)],
    );
    for i in 0..=10 {
        let t = i as f32 / 10.0;
        let a = 135.0 + t * 270.0;
        let major = i % 2 == 0;
        radial_tick(
            &mut items,
            tcx,
            tcy,
            a,
            68.0,
            if major { 75.0 } else { 71.5 },
            if major { 1.8 } else { 1.0 },
            if major { WHITE } else { [82, 96, 118, 255] },
        );
    }
    for (val, lbl) in [(20.0, "20"), (70.0, "70"), (120.0, "120")] {
        let a = deg_to_rad(135.0 + ((val - 20.0) / 100.0) * 270.0);
        text_center(
            &mut items,
            tcx + a.cos() * 42.0,
            tcy + a.sin() * 42.0 - 3.5,
            lbl,
            BitmapTextStyle {
                scale: 1,
                color: muted,
                letter_spacing: 1,
            },
        );
    }
    tapered_needle(&mut items, tcx, tcy, tmp_angle, 12.0, 56.0, 3.2, 1.0, AMBER);
    circle(&mut items, tcx, tcy, 8.0, [40, 48, 64, 255]);
    circle(&mut items, tcx, tcy, 4.5, WHITE);
    text_center(
        &mut items,
        tcx,
        198.0,
        "74C",
        BitmapTextStyle {
            scale: 2,
            color: WHITE,
            letter_spacing: 1,
        },
    );
    text_center(
        &mut items,
        tcx,
        216.0,
        "COOLANT",
        BitmapTextStyle {
            scale: 1,
            color: EMERALD,
            letter_spacing: 1,
        },
    );

    // Upper Right Card: Telemetry meters (dirty-rect partial update target)
    shadow_card(
        &mut items,
        HMI_TELEMETRY_RECT,
        10.0,
        [0, 0, 0, 95],
        5.0,
        2.0,
    );
    push_hmi_telemetry_card(&mut items, telemetry);

    // Middle Row: Wide Realtime Pressure Trend Chart Card
    let trend_card = Rect {
        x: 16.0,
        y: 268.0,
        width: 768.0,
        height: 132.0,
    };
    shadow_card(&mut items, trend_card, 10.0, [0, 0, 0, 90], 5.0, 2.0);
    gradient_card(
        &mut items,
        trend_card,
        10.0,
        [24, 30, 42, 255],
        [15, 19, 27, 255],
        Some(Stroke {
            width: 1.0,
            color: border_dim,
        }),
    );
    text_left(
        &mut items,
        32.0,
        282.0,
        "PRESSURE TREND",
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );
    text_right(
        &mut items,
        726.0,
        278.0,
        "4.2 BAR",
        BitmapTextStyle {
            scale: 2,
            color: accent,
            letter_spacing: 1,
        },
    );
    let delta_pill = Rect {
        x: 734.0,
        y: 277.0,
        width: 34.0,
        height: 16.0,
    };
    card(&mut items, delta_pill, 4.0, [16, 48, 38, 255], None);
    text_center_in(
        &mut items,
        delta_pill,
        "+0.3",
        BitmapTextStyle {
            scale: 1,
            color: EMERALD,
            letter_spacing: 1,
        },
    );

    let (gx0, gx1, gy0, gy1) = (64.0, 766.0, 304.0, 376.0);
    for (lbl, frac) in [("5.0", 1.0), ("4.0", 0.667), ("3.0", 0.333), ("2.0", 0.0)] {
        let gy = gy1 - frac * (gy1 - gy0);
        text_right(
            &mut items,
            56.0,
            gy - 3.5,
            lbl,
            BitmapTextStyle {
                scale: 1,
                color: [110, 126, 150, 255],
                letter_spacing: 1,
            },
        );
        dashed_hline(
            &mut items,
            gx0,
            gx1,
            gy,
            if frac == 0.0 { 10.0 } else { 4.0 },
            if frac == 0.0 { 0.0 } else { 6.0 },
            if frac == 0.0 {
                [56, 70, 92, 255]
            } else {
                [34, 44, 60, 255]
            },
        );
    }

    let time_labels = [
        ("T-60S", 0.0),
        ("T-40S", 0.333),
        ("T-20S", 0.667),
        ("NOW", 1.0),
    ];
    for (lbl, frac) in time_labels {
        let tx = gx0 + frac * (gx1 - gx0);
        let style = BitmapTextStyle {
            scale: 1,
            color: if lbl == "NOW" {
                accent
            } else {
                [110, 126, 150, 255]
            },
            letter_spacing: 1,
        };
        let (tw, _) = measure_bitmap_text(lbl, style);
        let clamped_x = (tx - tw * 0.5).clamp(gx0, gx1 - tw);
        text_left(&mut items, clamped_x, 383.0, lbl, style);
    }

    let wave: [f32; 29] = [
        0.42, 0.45, 0.40, 0.48, 0.55, 0.52, 0.46, 0.51, 0.58, 0.63, 0.59, 0.54, 0.60, 0.66, 0.64,
        0.57, 0.62, 0.70, 0.75, 0.69, 0.64, 0.68, 0.74, 0.79, 0.73, 0.71, 0.76, 0.80, 0.74,
    ];
    let mut trend_pts = Vec::with_capacity(wave.len());
    for (i, v) in wave.iter().enumerate() {
        let px = gx0 + (i as f32 / (wave.len() - 1) as f32) * (gx1 - gx0);
        let py = gy1 - v * (gy1 - gy0);
        trend_pts.push((px, py));
    }
    spark_area_fill(&mut items, &trend_pts, gy1, with_alpha(accent, 44));
    polyline(&mut items, &trend_pts, 4.5, with_alpha(accent, 40), true);
    polyline(&mut items, &trend_pts, 2.2, accent, true);
    if let Some(&(lx, ly)) = trend_pts.last() {
        circle(&mut items, lx, ly, 7.0, with_alpha(accent, 75));
        circle(&mut items, lx, ly, 3.8, WHITE);
        circle(&mut items, lx, ly, 1.8, accent);
    }

    // Bottom Row: Warning Banner + Softkey Footer Pills
    let banner = Rect {
        x: 16.0,
        y: 414.0,
        width: 318.0,
        height: 50.0,
    };
    card(
        &mut items,
        banner,
        8.0,
        [36, 28, 16, 255],
        Some(Stroke {
            width: 1.0,
            color: with_alpha(AMBER, 160),
        }),
    );
    card(
        &mut items,
        Rect {
            x: banner.x + 1.0,
            y: banner.y + 8.0,
            width: 4.0,
            height: banner.height - 16.0,
        },
        2.0,
        AMBER,
        None,
    );
    warning_triangle(
        &mut items,
        banner.x + 26.0,
        banner.y + 25.0,
        9.5,
        AMBER,
        [36, 28, 16, 255],
    );
    text_left(
        &mut items,
        banner.x + 44.0,
        banner.y + 14.0,
        "MAINT DUE IN 12 DAYS",
        BitmapTextStyle {
            scale: 1,
            color: [253, 224, 71, 255],
            letter_spacing: 1,
        },
    );
    text_left(
        &mut items,
        banner.x + 44.0,
        banner.y + 29.0,
        "FILTER SERVICE  UNIT-04",
        BitmapTextStyle {
            scale: 1,
            color: muted,
            letter_spacing: 1,
        },
    );

    let keys = [
        ("[F1] DIAG", false),
        ("[F2] LOG", true),
        ("[F3] CAL", false),
        ("[F4] SYS", false),
    ];
    for (i, (label, focused)) in keys.iter().enumerate() {
        let kx = 348.0 + i as f32 * 112.0;
        let kr = Rect {
            x: kx,
            y: 414.0,
            width: 100.0,
            height: 50.0,
        };
        if *focused {
            card(
                &mut items,
                Rect {
                    x: kr.x - 3.0,
                    y: kr.y - 3.0,
                    width: kr.width + 6.0,
                    height: kr.height + 6.0,
                },
                10.0,
                [0, 0, 0, 0],
                Some(Stroke {
                    width: 2.5,
                    color: focus_ring,
                }),
            );
            card(
                &mut items,
                kr,
                8.0,
                [24, 48, 68, 255],
                Some(Stroke {
                    width: 1.5,
                    color: accent,
                }),
            );
            text_center_in(
                &mut items,
                kr,
                label,
                BitmapTextStyle {
                    scale: 1,
                    color: WHITE,
                    letter_spacing: 1,
                },
            );
        } else {
            card(
                &mut items,
                kr,
                8.0,
                elevated,
                Some(Stroke {
                    width: 1.0,
                    color: border_dim,
                }),
            );
            text_center_in(
                &mut items,
                kr,
                label,
                BitmapTextStyle {
                    scale: 1,
                    color: muted,
                    letter_spacing: 1,
                },
            );
        }
    }

    (bg, items)
}
