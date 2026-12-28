//! Zero-dependency vector micro-charts recipe (`ADR-021` / `ADR-024`).
//!
//! Feature slice: {{SLICE}}
//!
//! Self-contained geometry helpers (`solid_rect`, `solid_rrect`) allow this
//! module to compile standalone when mounted via `#[path]` or ejected via
//! `forma add charts`.

use forma_kernel::{Paint, Rect, SceneItem};

pub mod state;
pub mod view;

pub use state::ChartsState;
pub use view::{
    BarChart, DonutChart, DonutSegment, Gauge, LevelMeter, LineChart, LineSeries,
    RealtimeSparkline, Sparkline, WaveformView,
};

/// Build a solid filled rectangle scene item.
#[inline]
#[must_use]
pub fn solid_rect(x: f32, y: f32, width: f32, height: f32, rgba: [u8; 4]) -> SceneItem {
    SceneItem::Rect {
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        rgba,
        clip: None,
    }
}

/// Build a solid filled rounded rectangle scene item.
#[inline]
#[must_use]
pub fn solid_rrect(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radii: [f32; 4],
    rgba: [u8; 4],
) -> SceneItem {
    SceneItem::RoundedRect {
        rect: Rect {
            x,
            y,
            width,
            height,
        },
        radii,
        fill: Paint::Solid(rgba),
        border: None,
        clip: None,
    }
}
