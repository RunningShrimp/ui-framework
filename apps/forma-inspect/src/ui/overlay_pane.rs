//! Visual capture frame & 5 diagnostic overlay toggles (`FI-FD2`).

use forma_kernel::{ColorRole, Role};
use forma_rust_dsl::{Align, Badge, BadgeTone, Card, Chip, Direction, Element, Text, View};

use crate::domain::OverlayToggleState;
use crate::ui::InspectAppState;

/// Overlay layer keys matching `capture_frame` diagnostic overlays.
pub const OVERLAY_LAYERS: [(&str, &str); 5] = [
    ("hit_rects", "Hit Rects"),
    ("voronoi", "Voronoi"),
    ("apca", "APCA"),
    ("focus_order", "Focus Order"),
    ("ax_tags", "AX Tags"),
];

/// Build the visual overlay controls and frame preview card.
#[must_use]
pub fn build_overlay_pane(state: &InspectAppState) -> View {
    let mut toggles_row = Element::row(10.0).flex_wrap(true).align(Align::Center);
    for (key, label) in OVERLAY_LAYERS {
        let active = match key {
            "hit_rects" => state.overlays.hit_rects,
            "voronoi" => state.overlays.voronoi,
            "apca" => state.overlays.apca,
            "focus_order" => state.overlays.focus_order,
            "ax_tags" => state.overlays.ax_tags,
            _ => false,
        };
        toggles_row = toggles_row.push(
            Chip::new(label)
                .selected(active)
                .tone(BadgeTone::Accent)
                .action(format!("overlay:toggle:{key}")),
        );
    }

    let preview = Card::new("Visual Overlay Panel")
        .push(
            Element::row(6.0)
                .align(Align::Center)
                .push(
                    Element::new(Role::Heading, "Visual Overlay")
                        .push(Text::title("Visual Overlay").color_role(ColorRole::Text)),
                )
                .push(
                    Badge::new(format!("{}/5 active", state.overlays.enabled_count()))
                        .tone(BadgeTone::Info),
                ),
        )
        .push(toggles_row)
        .push(
            Element::new(Role::Image, "Captured Frame Preview")
                .direction(Direction::Column)
                .padding(10.0)
                .radii([6.0; 4])
                .fill_role(ColorRole::Background)
                .border_role(1.0, ColorRole::Border)
                .push(
                    Text::caption(format!(
                        "Frame {:.1} ms | {}x{} | layers: {}",
                        state.session.frame_ms,
                        state.viewport_width as u32,
                        state.viewport_height as u32,
                        active_layer_summary(state.overlays),
                    ))
                    .color_role(ColorRole::Text),
                ),
        );
    let profiler_card = Card::new("Profiler")
        .push(
            Text::caption(format!(
                "Backend: {} | GPU: {} B",
                state.session.backend, state.session.gpu_bytes
            ))
            .color_role(ColorRole::Text),
        )
        .push(
            Text::caption(format!(
                "Reactive: {} evals / {} us",
                state.session.profiler.reactive_eval_count,
                state.session.profiler.reactive_duration_us
            ))
            .color_role(ColorRole::Text),
        )
        .push(
            Text::caption(format!(
                "Render: {} batches / {} draws",
                state.session.profiler.render_batches, state.session.profiler.draw_calls
            ))
            .color_role(ColorRole::Text),
        );
    Element::column(6.0)
        .push(preview)
        .push(profiler_card)
        .into()
}

/// Summarize enabled diagnostic overlay layer keys (or `"none"` when all are off).
#[must_use]
pub fn active_layer_summary(toggles: OverlayToggleState) -> String {
    let mut names = Vec::new();
    if toggles.hit_rects {
        names.push("hit_rects");
    }
    if toggles.voronoi {
        names.push("voronoi");
    }
    if toggles.apca {
        names.push("apca");
    }
    if toggles.focus_order {
        names.push("focus_order");
    }
    if toggles.ax_tags {
        names.push("ax_tags");
    }
    if names.is_empty() {
        String::from("none")
    } else {
        names.join(",")
    }
}

/// Apply enabled diagnostic overlays onto a copied RGBA8 `PixelBuffer` via `forma_ax::overlay`.
#[cfg(feature = "mcp")]
#[must_use]
pub fn render_overlay_buffer(
    base: &forma_kernel::PixelBuffer,
    toggles: OverlayToggleState,
    hit_rects: &[[i32; 4]],
    tags: &[(String, [i32; 4], bool)],
) -> forma_kernel::PixelBuffer {
    let mut out = base.clone();
    if toggles.hit_rects {
        for &[x, y, w, h] in hit_rects {
            forma_ax::overlay::stroke_rect(&mut out, x, y, w, h, forma_ax::overlay::HIT_RECT_RGBA);
        }
    }
    if toggles.voronoi {
        forma_ax::overlay::paint_voronoi_overlay(&mut out, hit_rects, (0, 0));
    }
    if toggles.apca {
        for &[x, y, w, h] in hit_rects {
            forma_ax::overlay::stroke_rect(
                &mut out,
                x + 1,
                y + 1,
                (w - 2).max(0),
                (h - 2).max(0),
                forma_ax::overlay::APCA_PASS_RGBA,
            );
        }
    }
    if toggles.focus_order {
        forma_ax::overlay::paint_focus_order_overlay(&mut out, hit_rects, (0, 0));
    }
    if toggles.ax_tags {
        forma_ax::overlay::paint_ax_tags_overlay(&mut out, tags, (0, 0));
    }
    out
}
