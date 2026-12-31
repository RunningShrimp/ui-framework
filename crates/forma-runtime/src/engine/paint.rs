//! 场景录制、脏矩形汇总与渲染提交(`FrameEngine` P5–P6)。

use std::sync::Arc;

use forma_design::{FocusKind, FocusRingSpec};
use forma_kernel::{
    AxStates, ColorRole, FormaError, FramePhase, FrameStats, NativeViewSlot, NodeId, NodeTable,
    Paint, Path, PathCommand, PixelBuffer, RecordedSceneFrame, Rect, SCRIM_ALPHA, SceneItem,
    Stroke,
};

use super::{FrameEngine, MAX_DAMAGE_RECTS, MemoryWatermark, TableCounts};
use crate::geometry::{GeometryEntry, GeometryIndex};
use crate::modifier::{ColorSpec, ModifierOp, RadiusSpec, VisualStateSelector};
use crate::paint::CustomPaint;

pub(super) fn with_alpha(rgba: [u8; 4], alpha: f32) -> [u8; 4] {
    let a = (f32::from(rgba[3]) * alpha.clamp(0.0, 1.0)).round() as u8;
    [rgba[0], rgba[1], rgba[2], a]
}

fn translate_path(path: &Path, dx: f32, dy: f32) -> Path {
    let mut out = Path::new();
    for cmd in &path.commands {
        out.push(match *cmd {
            PathCommand::MoveTo(x, y) => PathCommand::MoveTo(x + dx, y + dy),
            PathCommand::LineTo(x, y) => PathCommand::LineTo(x + dx, y + dy),
            PathCommand::QuadTo(cx, cy, x, y) => {
                PathCommand::QuadTo(cx + dx, cy + dy, x + dx, y + dy)
            }
            PathCommand::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                PathCommand::CubicTo(c1x + dx, c1y + dy, c2x + dx, c2y + dy, x + dx, y + dy)
            }
            PathCommand::Close => PathCommand::Close,
        });
    }
    out
}

fn translate_scene_item(item: &SceneItem, dx: f32, dy: f32, clip: Option<Rect>) -> SceneItem {
    let shift_rect = |r: Rect| Rect {
        x: r.x + dx,
        y: r.y + dy,
        width: r.width,
        height: r.height,
    };
    let merge_clip = |inner: Option<Rect>| match (inner.map(shift_rect), clip) {
        (Some(a), Some(b)) => a.intersect(b),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
    match item {
        SceneItem::Rect {
            rect,
            rgba,
            clip: inner,
        } => SceneItem::Rect {
            rect: shift_rect(*rect),
            rgba: *rgba,
            clip: merge_clip(*inner),
        },
        SceneItem::Path {
            path,
            rgba,
            clip: inner,
        } => SceneItem::Path {
            path: translate_path(path, dx, dy),
            rgba: *rgba,
            clip: merge_clip(*inner),
        },
        SceneItem::RoundedRect {
            rect,
            radii,
            fill,
            border,
            clip: inner,
        } => SceneItem::RoundedRect {
            rect: shift_rect(*rect),
            radii: *radii,
            fill: fill.clone(),
            border: *border,
            clip: merge_clip(*inner),
        },
        SceneItem::BoxShadow {
            rect,
            radii,
            color,
            blur,
            spread,
            offset,
            clip: inner,
        } => SceneItem::BoxShadow {
            rect: shift_rect(*rect),
            radii: *radii,
            color: *color,
            blur: *blur,
            spread: *spread,
            offset: *offset,
            clip: merge_clip(*inner),
        },
        SceneItem::BackdropBlur {
            rect,
            radii,
            sigma,
            tint,
            clip: inner,
        } => SceneItem::BackdropBlur {
            rect: shift_rect(*rect),
            radii: *radii,
            sigma: *sigma,
            tint: *tint,
            clip: merge_clip(*inner),
        },
        SceneItem::Image {
            rect,
            image,
            fit,
            radii,
            clip: inner,
        } => SceneItem::Image {
            rect: shift_rect(*rect),
            image: image.clone(),
            fit: *fit,
            radii: *radii,
            clip: merge_clip(*inner),
        },
        SceneItem::GlyphRun {
            run,
            bounds,
            clip: inner,
        } => {
            let mut shifted = run.clone();
            for g in &mut shifted.glyphs {
                g.x += dx;
                g.y += dy;
            }
            SceneItem::GlyphRun {
                run: shifted,
                bounds: shift_rect(*bounds),
                clip: merge_clip(*inner),
            }
        }
        SceneItem::WideRect {
            rect,
            radii,
            color,
            clip: inner,
        } => SceneItem::WideRect {
            rect: shift_rect(*rect),
            radii: *radii,
            color: *color,
            clip: merge_clip(*inner),
        },
        SceneItem::NativeViewSlot(slot) => {
            // Preserve empty clip when ancestor clip is disjoint so hidden views never become unclipped.
            let merged_clip = match (slot.clip_rect.map(shift_rect), clip) {
                (Some(a), Some(b)) => Some(a.intersect(b).unwrap_or(Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 0.0,
                    height: 0.0,
                })),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            SceneItem::NativeViewSlot(NativeViewSlot {
                view_id: slot.view_id,
                rect: shift_rect(slot.rect),
                clip_radius: slot.clip_radius,
                clip_rect: merged_clip,
                z_order: slot.z_order,
                occluding_rects: slot
                    .occluding_rects
                    .iter()
                    .copied()
                    .map(shift_rect)
                    .collect(),
            })
        }
        other => other.clone(),
    }
}

fn push_focus_ring(
    items: &mut Vec<SceneItem>,
    node_rect: Rect,
    spec: FocusRingSpec,
    rgba: [u8; 4],
    alpha: f32,
    clip: Option<Rect>,
) {
    let color = with_alpha(rgba, alpha);
    if color[3] == 0 {
        return;
    }
    let w = spec.width.max(1.0);
    let off = spec.offset.max(0.0);
    // Keep exact legacy bar geometry for default Ring/width=2/offset=0.
    if spec.kind == FocusKind::Ring && off == 0.0 && (w - 2.0).abs() < f32::EPSILON {
        let t = w.min(node_rect.width / 2.0).min(node_rect.height / 2.0);
        push_edge_bars(items, node_rect, t, rgba, alpha, clip);
        return;
    }
    let expand = |d: f32| Rect {
        x: node_rect.x - d,
        y: node_rect.y - d,
        width: node_rect.width + 2.0 * d,
        height: node_rect.height + 2.0 * d,
    };
    let push_ring = |items: &mut Vec<SceneItem>, d: f32, radii: [f32; 4], width: f32, c| {
        items.push(SceneItem::RoundedRect {
            rect: expand(d),
            radii,
            fill: Paint::Solid([0, 0, 0, 0]),
            border: Some(Stroke { width, color: c }),
            clip,
        });
    };
    match spec.kind {
        FocusKind::Ring => push_ring(items, off, [4.0; 4], w, color),
        FocusKind::DoubleRing => {
            push_ring(
                items,
                1.0,
                [4.0; 4],
                1.0,
                with_alpha([255, 255, 255, 255], alpha),
            );
            push_ring(items, off + w + 1.0, [5.0; 4], w, color);
        }
        FocusKind::Glow => {
            let halo = with_alpha([rgba[0], rgba[1], rgba[2], 96], alpha);
            push_ring(items, off + 2.0, [6.0; 4], w + 2.0, halo);
            push_ring(items, off, [4.0; 4], w.min(2.0), color);
        }
        FocusKind::Dashed => {
            let outer = expand(off);
            let (dash, step) = (5.0_f32, 8.0_f32);
            let mut x = outer.x;
            while x < outer.x + outer.width {
                let dw = dash.min(outer.x + outer.width - x);
                for y in [outer.y, outer.y + outer.height - w] {
                    items.push(SceneItem::Rect {
                        rect: Rect {
                            x,
                            y,
                            width: dw,
                            height: w,
                        },
                        rgba: color,
                        clip,
                    });
                }
                x += step;
            }
            let mut y = outer.y;
            while y < outer.y + outer.height {
                let dh = dash.min(outer.y + outer.height - y);
                for x in [outer.x, outer.x + outer.width - w] {
                    items.push(SceneItem::Rect {
                        rect: Rect {
                            x,
                            y,
                            width: w,
                            height: dh,
                        },
                        rgba: color,
                        clip,
                    });
                }
                y += step;
            }
        }
    }
}

fn push_edge_bars(
    items: &mut Vec<SceneItem>,
    rect: Rect,
    thickness: f32,
    rgba: [u8; 4],
    alpha: f32,
    clip: Option<Rect>,
) {
    let color = with_alpha(rgba, alpha);
    if color[3] == 0 {
        return;
    }
    let edges = [
        (rect.x, rect.y, rect.width, thickness),
        (
            rect.x,
            rect.y + rect.height - thickness,
            rect.width,
            thickness,
        ),
        (
            rect.x,
            rect.y + thickness,
            thickness,
            (rect.height - 2.0 * thickness).max(0.0),
        ),
        (
            rect.x + rect.width - thickness,
            rect.y + thickness,
            thickness,
            (rect.height - 2.0 * thickness).max(0.0),
        ),
    ];
    for (x, y, width, height) in edges {
        if width > 0.0 && height > 0.0 {
            items.push(SceneItem::Rect {
                rect: Rect {
                    x,
                    y,
                    width,
                    height,
                },
                rgba: color,
                clip,
            });
        }
    }
}

fn scene_changed(prev: &[SceneItem], next: &[SceneItem]) -> usize {
    let common = prev.len().min(next.len());
    let mut changed = next.len().saturating_sub(common) + prev.len().saturating_sub(common);
    for i in 0..common {
        if prev[i] != next[i] {
            changed += 1;
        }
    }
    changed
}

fn scene_item_bounds(item: &SceneItem) -> Rect {
    let empty = Rect {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };
    let (bounds, clip) = match item {
        SceneItem::Rect { rect, clip, .. }
        | SceneItem::BackdropBlur { rect, clip, .. }
        | SceneItem::Image { rect, clip, .. }
        | SceneItem::GlyphRun {
            bounds: rect, clip, ..
        } => (*rect, *clip),
        SceneItem::Path { path, clip, .. } => (path_bounds(path), *clip),
        SceneItem::RoundedRect {
            rect, border, clip, ..
        } => {
            let pad = border.map_or(0.0, |s| (s.width.max(0.0)) * 0.5);
            (
                Rect {
                    x: rect.x - pad,
                    y: rect.y - pad,
                    width: rect.width + pad * 2.0,
                    height: rect.height + pad * 2.0,
                },
                *clip,
            )
        }
        SceneItem::BoxShadow {
            rect,
            blur,
            spread,
            offset,
            clip,
            ..
        } => {
            // vello 模糊核截断范围为 2.5 * std_dev,其中 std_dev = 0.5 * blur。
            let blur_pad = blur.max(0.0) * 1.25;
            let w = (rect.width + spread * 2.0).max(0.0);
            let h = (rect.height + spread * 2.0).max(0.0);
            (
                Rect {
                    x: rect.x + offset.0 - spread - blur_pad,
                    y: rect.y + offset.1 - spread - blur_pad,
                    width: w + blur_pad * 2.0,
                    height: h + blur_pad * 2.0,
                },
                *clip,
            )
        }
        SceneItem::WideRect { rect, clip, .. } => (*rect, *clip),
        SceneItem::NativeViewSlot(slot) => (slot.rect, slot.clip_rect),
        SceneItem::PushLayer { clip, .. } => (clip.map_or(empty, |c| c.rect), None),
        SceneItem::PopLayer => (empty, None),
    };
    match clip {
        Some(clip) => bounds.intersect(clip).unwrap_or(empty),
        None => bounds,
    }
}

fn path_bounds(path: &Path) -> Rect {
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    let mut visit = |x: f32, y: f32| {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    };
    for command in &path.commands {
        match *command {
            PathCommand::MoveTo(x, y) | PathCommand::LineTo(x, y) => visit(x, y),
            PathCommand::QuadTo(cx, cy, x, y) => {
                visit(cx, cy);
                visit(x, y);
            }
            PathCommand::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                visit(c1x, c1y);
                visit(c2x, c2y);
                visit(x, y);
            }
            PathCommand::Close => {}
        }
    }
    if min_x.is_infinite() {
        return Rect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
    }
    Rect {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    }
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.width).max(b.x + b.width);
    let y1 = (a.y + a.height).max(b.y + b.height);
    Rect {
        x: x0,
        y: y0,
        width: x1 - x0,
        height: y1 - y0,
    }
}

fn merge_rects(rects: Vec<Rect>) -> Vec<Rect> {
    let mut pending = rects;
    let mut merged = true;
    while merged {
        merged = false;
        let mut out: Vec<Rect> = Vec::with_capacity(pending.len());
        for rect in pending {
            if let Some(index) = out
                .iter()
                .position(|existing| existing.intersect(rect).is_some())
            {
                out[index] = union_rect(out[index], rect);
                merged = true;
            } else {
                out.push(rect);
            }
        }
        pending = out;
    }
    pending
}

pub(super) fn damage_between(prev: &[SceneItem], next: &[SceneItem], viewport: Rect) -> Vec<Rect> {
    let common = prev.len().min(next.len());
    // 含合成层或背景模糊且帧有变化时,局部包围盒未包含祖先变换/邻域采样,保守回退全视口。
    let has_layer_or_blur = prev.iter().chain(next.iter()).any(|it| {
        matches!(
            it,
            SceneItem::PushLayer { .. } | SceneItem::PopLayer | SceneItem::BackdropBlur { .. }
        )
    });
    if has_layer_or_blur && (prev.len() != next.len() || (0..common).any(|i| prev[i] != next[i])) {
        return vec![viewport];
    }
    let mut raw: Vec<Rect> = Vec::new();
    for i in 0..common {
        if prev[i] != next[i] {
            raw.push(union_rect(
                scene_item_bounds(&prev[i]),
                scene_item_bounds(&next[i]),
            ));
        }
    }
    for item in prev.iter().skip(common).chain(next.iter().skip(common)) {
        raw.push(scene_item_bounds(item));
    }
    let raw: Vec<Rect> = raw
        .into_iter()
        .filter(|rect| rect.width > 0.0 && rect.height > 0.0)
        .collect();
    if raw.is_empty() {
        return Vec::new();
    }
    let merged = merge_rects(raw);
    if merged.len() > MAX_DAMAGE_RECTS {
        return vec![viewport];
    }
    merged
        .into_iter()
        .filter_map(|rect| rect.intersect(viewport))
        .collect()
}

fn push_rect_list(
    items: &mut Vec<SceneItem>,
    list: Option<&Vec<(Rect, [u8; 4])>>,
    alpha: f32,
    clip: Option<Rect>,
) {
    if let Some(entries) = list {
        for (rect, rgba) in entries {
            if rgba[3] > 0 {
                items.push(SceneItem::Rect {
                    rect: *rect,
                    rgba: with_alpha(*rgba, alpha),
                    clip,
                });
            }
        }
    }
}

impl FrameEngine {
    /// 录制场景帧(P5):只读单一 `GeometryIndex`。
    pub fn record_scene(&self, root: NodeId) -> Result<RecordedSceneFrame, FormaError> {
        self.scene.tree.flags(root)?;
        let mut items = Vec::new();
        let temp;
        let geom = if self.last_geometry_root == Some(root) && !self.scene.geometry_dirty {
            &self.geometry
        } else {
            let mut built = GeometryIndex::default();
            built.rebuild(
                &self.scene.tree,
                root,
                &self.scene.styles,
                &self.cache,
                &self.motion,
                &self.visual.opacity,
                &self.scene.z_indices,
            );
            temp = built;
            &temp
        };
        let focus = self.ax.focus();
        let mut overlay_nodes = NodeTable::new();
        for entry in &self.overlay_stack {
            if let Ok(subtree) = self.scene.collect_subtree(entry.node) {
                for node in subtree {
                    overlay_nodes.insert(node, ());
                }
            }
        }
        for &node in geom.paint_order() {
            if overlay_nodes.get(node).is_some() {
                continue;
            }
            let Some(entry) = geom.get(node) else {
                continue;
            };
            self.record_node_items(node, entry, entry.clip_rect, focus, &mut items);
        }
        if !self.overlay_stack.is_empty() {
            let scrim_alpha = (SCRIM_ALPHA * 255.0).round() as u8;
            for overlay in &self.overlay_stack {
                if overlay.modal_scrim {
                    items.push(SceneItem::Rect {
                        rect: Rect {
                            x: 0.0,
                            y: 0.0,
                            width: self.viewport.width,
                            height: self.viewport.height,
                        },
                        rgba: [0, 0, 0, scrim_alpha],
                        clip: None,
                    });
                }
                let Ok(subtree) = self.scene.collect_subtree(overlay.node) else {
                    continue;
                };
                let mut subtree_set = NodeTable::new();
                for n in subtree {
                    subtree_set.insert(n, ());
                }
                let mut o_temp = None;
                let o_geom = self.overlay_geometry(overlay.node, geom, &mut o_temp);
                for &node in o_geom.paint_order() {
                    if subtree_set.get(node).is_none() {
                        continue;
                    }
                    let Some(entry) = o_geom.get(node) else {
                        continue;
                    };
                    // 顶层浮层不受主树父级 clip_rect 裁切(ADR-021)。
                    self.record_node_items(node, entry, None, focus, &mut items);
                }
            }
        }
        Ok(RecordedSceneFrame {
            frame_index: self.frame,
            items,
        })
    }

    fn record_node_items(
        &self,
        node: NodeId,
        entry: &GeometryEntry,
        clip: Option<Rect>,
        focus: Option<NodeId>,
        items: &mut Vec<SceneItem>,
    ) {
        let node_rect = entry.world_rect;
        let (width, height) = (node_rect.width, node_rect.height);
        let mut node_alpha = entry.node_alpha;
        let glyph_runs = self.editor.glyph_runs.get(node);
        let material = self.visual.surface_materials.get(node);
        let mut node_radii = self.visual.corner_radii.get(node).copied();
        let mut node_border = self.visual.node_border(node);
        let mut node_shadow = self.visual.shadows.get(node).copied();
        let mut fill_override: Option<[u8; 4]> = None;
        let mut ink_override: Option<[u8; 4]> = None;
        if let Some(rules) = self.when_states.get(node) {
            let states = self.ax.states(node).unwrap_or_default();
            let is_active = |sel: VisualStateSelector| match sel {
                VisualStateSelector::Focused => focus == Some(node),
                VisualStateSelector::Disabled => states.intersects(AxStates::DISABLED),
                VisualStateSelector::Selected => states.intersects(AxStates::SELECTED),
                VisualStateSelector::Checked => states.intersects(AxStates::CHECKED),
                // Hovered/Pressed/Error are not tracked by FrameEngine; keep in sync with
                // `FrameEngine::when_state_has_unbacked` so `unapplied_modifiers` reports them.
                VisualStateSelector::Hovered
                | VisualStateSelector::Pressed
                | VisualStateSelector::Error => false,
            };
            let resolve_spec = |spec: ColorSpec| match spec {
                ColorSpec::Literal(rgba) => rgba,
                ColorSpec::Role { role, fallback } => self
                    .visual
                    .resolved
                    .map(|t| t.get(role))
                    .or(fallback)
                    .unwrap_or([0, 0, 0, 255]),
            };
            for (selector, ops) in rules {
                if !is_active(*selector) {
                    continue;
                }
                for op in ops {
                    match op {
                        ModifierOp::Opacity(v) if v.is_finite() => {
                            node_alpha *= v.clamp(0.0, 1.0);
                        }
                        ModifierOp::Background(spec) => {
                            fill_override = Some(resolve_spec(*spec));
                        }
                        ModifierOp::Foreground(spec) => {
                            ink_override = Some(resolve_spec(*spec));
                        }
                        ModifierOp::Border(spec) => {
                            node_border = Some(Stroke {
                                width: spec.width,
                                color: resolve_spec(spec.color),
                            });
                        }
                        ModifierOp::CornerRadius(RadiusSpec::Explicit(r)) => {
                            node_radii = Some(*r);
                        }
                        ModifierOp::Shadow(spec) => {
                            node_shadow = Some(*spec);
                        }
                        _ => {}
                    }
                }
            }
        }
        let fill_alpha = node_alpha * self.visual.surface_fill_alpha(node);
        if width > 0.0
            && height > 0.0
            && let Some(shadow) = node_shadow
            && shadow.color[3] > 0
        {
            items.push(SceneItem::BoxShadow {
                rect: node_rect,
                radii: node_radii.unwrap_or([0.0; 4]),
                color: with_alpha(shadow.color, node_alpha),
                blur: shadow.blur,
                spread: shadow.spread,
                offset: shadow.offset,
                clip,
            });
        }
        if let Some(custom) = self.visual.custom_paint.get(node) {
            match custom {
                CustomPaint::Static(list) => {
                    for item in list {
                        items.push(translate_scene_item(item, node_rect.x, node_rect.y, clip));
                    }
                }
                CustomPaint::Dynamic(cb) => {
                    let local_rect = Rect {
                        x: 0.0,
                        y: 0.0,
                        width,
                        height,
                    };
                    let tokens = self
                        .visual
                        .resolved
                        .unwrap_or_else(|| self.visual.theme.resolved_tokens());
                    for item in cb(local_rect, &self.visual.theme, &tokens) {
                        items.push(translate_scene_item(&item, node_rect.x, node_rect.y, clip));
                    }
                }
            }
        } else if glyph_runs.is_none()
            && width > 0.0
            && height > 0.0
            && let Some(rgba) = fill_override
                .or_else(|| material.map(|m| m.color))
                .or_else(|| self.visual.node_color(node))
            && (rgba[3] > 0 || node_border.is_some())
        {
            if node_radii.is_some_and(|r| r.iter().any(|&v| v > 0.0)) || node_border.is_some() {
                items.push(SceneItem::RoundedRect {
                    rect: node_rect,
                    radii: node_radii.unwrap_or([0.0; 4]),
                    fill: Paint::Solid(with_alpha(rgba, fill_alpha)),
                    border: node_border.map(|s| Stroke {
                        width: s.width,
                        color: with_alpha(s.color, node_alpha),
                    }),
                    clip,
                });
            } else {
                items.push(SceneItem::Rect {
                    rect: node_rect,
                    rgba: with_alpha(rgba, fill_alpha),
                    clip,
                });
            }
        } else if glyph_runs.is_none()
            && width > 0.0
            && height > 0.0
            && let Some(border) = node_border
            && border.width > 0.0
            && border.color[3] > 0
        {
            items.push(SceneItem::RoundedRect {
                rect: node_rect,
                radii: node_radii.unwrap_or([0.0; 4]),
                fill: Paint::Solid([0, 0, 0, 0]),
                border: Some(Stroke {
                    width: border.width,
                    color: with_alpha(border.color, node_alpha),
                }),
                clip,
            });
        }
        if let Some(tokens) = self.visual.resolved
            && tokens.surface_border_width > 0
        {
            let thickness = f32::from(tokens.surface_border_width)
                .min(width / 2.0)
                .min(height / 2.0);
            if thickness > 0.0 {
                if let Some(border) = material.and_then(|m| m.border) {
                    push_edge_bars(items, node_rect, thickness, border, node_alpha, clip);
                }
                if self.visual.color_roles.get(node) == Some(&ColorRole::Elevated) {
                    push_edge_bars(
                        items,
                        node_rect,
                        thickness,
                        tokens.get(ColorRole::Border),
                        node_alpha,
                        clip,
                    );
                }
            }
        }
        if focus == Some(node)
            && width > 0.0
            && height > 0.0
            && self.ax.role(node).is_ok_and(|r| r.is_interactive())
        {
            let ring = self.visual.focus_ring_color_for(&self.scene.tree, node);
            push_focus_ring(
                items,
                node_rect,
                self.visual.focus_ring_spec,
                ring,
                node_alpha,
                clip,
            );
        }
        push_rect_list(
            items,
            self.editor.text_backgrounds.get(node),
            node_alpha,
            clip,
        );
        if let Some(runs) = glyph_runs {
            let default_rgba = ink_override.unwrap_or_else(|| self.visual.ink_color(node));
            for entry in runs {
                let rgba = entry.color_override.unwrap_or(default_rgba);
                if rgba[3] > 0 && !entry.run.glyphs.is_empty() {
                    let mut run = entry.run.clone();
                    run.rgba = with_alpha(rgba, node_alpha);
                    items.push(SceneItem::GlyphRun {
                        run,
                        bounds: entry.bounds,
                        clip,
                    });
                }
            }
        }
        push_rect_list(
            items,
            self.editor.text_underlines.get(node),
            node_alpha,
            clip,
        );
        if let Some(rects) = self.editor.selection_rects.get(node) {
            for rect in rects {
                items.push(SceneItem::Rect {
                    rect: *rect,
                    rgba: self.visual.selection_color,
                    clip,
                });
            }
        }
        if let Some(rect) = self.editor.caret_rects.get(node) {
            items.push(SceneItem::Rect {
                rect: *rect,
                rgba: self.visual.caret_color,
                clip,
            });
        }
    }

    /// 执行 P5 场景录制/复用判定与 P6 后端提交。
    pub(super) fn run_paint_and_submit(
        &mut self,
        root: NodeId,
        scene_reused: bool,
        resized: bool,
        submit_stamp: &mut u64,
    ) -> Result<(u32, u32, Vec<Rect>, Option<FrameStats>), FormaError> {
        if scene_reused {
            // SPEC-02-R2.4:复用帧不刷新字形、不克隆场景。
            *submit_stamp = (self.telemetry_clock)();
            self.scheduler.advance_to(FramePhase::GpuSubmitHeadless)?;
            let count = self
                .last_scene
                .as_ref()
                .map_or(0, |scene| scene.items.len() as u32);
            return Ok((count, 0u32, Vec::new(), None));
        }
        self.refresh_glyphs();
        let scene = self.record_scene(root)?;
        self.last_render_batches = count_render_batches(&scene.items);
        let prev_items = self
            .last_scene
            .as_ref()
            .map_or(&[][..], |prev| prev.items.as_slice());
        let changed = scene_changed(prev_items, &scene.items) as u32;
        let viewport_rect = Rect {
            x: 0.0,
            y: 0.0,
            width: self.viewport.width,
            height: self.viewport.height,
        };
        let damage = if resized {
            vec![viewport_rect]
        } else {
            damage_between(prev_items, &scene.items, viewport_rect)
        };
        let count = scene.items.len() as u32;
        *submit_stamp = (self.telemetry_clock)();
        self.scheduler.advance_to(FramePhase::GpuSubmitHeadless)?;
        let stats = if self.frame == 0 || !self.has_valid_scene || resized {
            Some(self.backend.submit_frame(&scene)?)
        } else if changed > 0 {
            Some(self.backend.submit_frame_damaged(&scene, &damage)?)
        } else {
            None
        };
        self.last_scene = Some(Arc::new(scene));
        self.has_valid_scene = true;
        self.last_scene_root = Some(root);
        self.last_scene_viewport = self.viewport;
        self.scene.paint_dirty = false;
        Ok((count, changed, damage, stats))
    }

    /// 回读最近一帧像素(全帧)。
    pub fn capture_rgba(&mut self) -> Result<PixelBuffer, FormaError> {
        self.backend.readback_rgba(None)
    }

    /// 最近一次录制的场景帧(零拷贝共享,供 `PresentFrame::SceneDirect` 使用)。
    #[must_use]
    pub fn last_recorded_scene(&self) -> Option<Arc<RecordedSceneFrame>> {
        self.last_scene.as_ref().map(Arc::clone)
    }

    /// 节点的命中矩形 `[x, y, w, h]`(世界坐标取整,只读 `GeometryIndex`, SPEC-02-AC3)。
    #[must_use]
    pub fn hit_rect(&self, node: NodeId) -> Option<[i32; 4]> {
        self.geometry.get(node).map(|entry| {
            let r = entry.world_rect;
            [
                r.x.round() as i32,
                r.y.round() as i32,
                r.width.round() as i32,
                r.height.round() as i32,
            ]
        })
    }

    /// 结构性内存水位。
    #[must_use]
    pub fn memory_watermark(&self) -> MemoryWatermark {
        let width = self.viewport.width.max(0.0);
        let height = self.viewport.height.max(0.0);
        MemoryWatermark {
            pixel_buffer_bytes: (width * height * 4.0).ceil() as u64,
            retained_scene_bytes: self
                .last_scene
                .as_ref()
                .map_or(0, |s| std::mem::size_of_val(s.items.as_slice()) as u64),
            backend: self.backend.backend_kind(),
            gpu_bytes: self.backend.gpu_memory_bytes(),
        }
    }

    pub(super) fn collect_table_counts(&self) -> TableCounts {
        TableCounts {
            styles: self.scene.styles.len(),
            leaf_texts: self.scene.leaf_texts.len(),
            action_intents: self.scene.action_intents.len(),
            colors: self.visual.colors.len(),
            color_roles: self.visual.color_roles.len(),
            surface_roles: self.visual.surface_roles.len(),
            surface_materials: self.visual.surface_materials.len(),
            scroll: self.motion.scroll.len(),
            scroll_inertia: self.motion.scroll_inertia.len(),
            fades: self.motion.active_transition_count(),
            caret: self.editor.caret.len(),
            selection: self.editor.selection.len(),
            text_edit_anchor: self.editor.text_edit_anchor.len(),
            text_history: self.editor.text_history.len(),
            text_redo: self.editor.text_redo.len(),
            last_edit: self.editor.last_edit.len(),
            composition: self.editor.composition.len(),
            selection_rects: self.editor.selection_rects.len(),
            caret_rects: self.editor.caret_rects.len(),
            glyphs: self.editor.glyph_runs.len(),
            glyph_keys: self.editor.glyph_keys.len(),
            corner_radii: self.visual.corner_radii.len(),
            borders: self.visual.borders.len(),
            border_roles: self.visual.border_roles.len(),
            shadows: self.visual.shadows.len(),
            custom_paint: self.visual.custom_paint.len(),
            opacity: self.visual.opacity.len(),
            z_indices: self.scene.z_indices.len(),
            content_clamps: self.scene.content_clamps.len(),
            cursors: self.cursors.len(),
            focusables: self.focusables.len(),
            focus_orders: self.focus_orders.len(),
            ax_live_regions: self.ax.live_region_count(),
            node_transitions: self.node_transitions.len(),
            when_states: self.when_states.len(),
            agent_actions: self.ax.agent_action_count(),
            text_backgrounds: self.editor.text_backgrounds.len(),
            text_underlines: self.editor.text_underlines.len(),
            state_store_entries: self.state_store.total_entries(),
            cache_final: self.cache.len(),
            cache_unrounded: self.cache.unrounded_len(),
            cache_measure: self.cache.measure_len(),
            ax: self.ax.len(),
            geometry: self.geometry.paint_order().len(),
            protected_nodes: self.protected_nodes.len(),
        }
    }
}

fn clip_bits(clip: Option<Rect>) -> Option<[u32; 4]> {
    clip.map(|r| {
        [
            r.x.to_bits(),
            r.y.to_bits(),
            r.width.to_bits(),
            r.height.to_bits(),
        ]
    })
}

fn count_render_batches(items: &[SceneItem]) -> u32 {
    if items.is_empty() {
        return 0;
    }
    let mut batches = 0u32;
    let mut prev_key: Option<(core::mem::Discriminant<SceneItem>, Option<[u32; 4]>)> = None;
    for item in items {
        let clip = match item {
            SceneItem::PushLayer { .. } | SceneItem::PopLayer => {
                batches = batches.saturating_add(1);
                prev_key = None;
                continue;
            }
            SceneItem::Rect { clip, .. }
            | SceneItem::Path { clip, .. }
            | SceneItem::RoundedRect { clip, .. }
            | SceneItem::BoxShadow { clip, .. }
            | SceneItem::BackdropBlur { clip, .. }
            | SceneItem::Image { clip, .. }
            | SceneItem::GlyphRun { clip, .. }
            | SceneItem::WideRect { clip, .. } => *clip,
            SceneItem::NativeViewSlot(slot) => slot.clip_rect,
        };
        let key = (core::mem::discriminant(item), clip_bits(clip));
        if prev_key != Some(key) {
            batches = batches.saturating_add(1);
            prev_key = Some(key);
        }
    }
    batches
}
