//! Read-only `forma-ax` query handlers (`SPEC-02-R3.1`).
//!
//! Every engine-backed handler here takes an immutable `&FrameEngine`.

use std::collections::BTreeMap;

use forma_design::environment::{COARSE_MIN_HIT_DP, FINE_MIN_HIT_DP};
use forma_kernel::{
    ActionIntent, BackendKind, ColorRole, FormaError, FramePhase, NodeArena, NodeId,
    PointerPrecision,
};
use forma_runtime::telemetry::{
    CacheRate, FRAME_BUCKET_BOUNDS_NS, PHASE_BUCKET_BOUNDS_NS, TELEMETRY_BUCKET_COUNT,
};
use forma_runtime::{FrameEngine, PayloadValue};

use crate::compact::{CompactDiff, CompactProjector, render_compact_from};
use crate::use_cases::{
    UI_STATE_BOUNDARY, as_map, denied, node_for_eid, param_bool, parse_eid, require_str, round_to,
    snapshot_of, untrusted,
};

/// `ColorRole` formatted as `snake_case` for MCP JSON output.
fn role_name(role: ColorRole) -> String {
    let debug = format!("{role:?}");
    let mut out = String::with_capacity(debug.len() + 4);
    for (index, ch) in debug.chars().enumerate() {
        if ch.is_ascii_uppercase() && index > 0 {
            out.push('_');
        }
        out.push(ch.to_ascii_lowercase());
    }
    out
}

fn is_empty_diff(diff: &CompactDiff) -> bool {
    diff.added.is_empty() && diff.removed.is_empty() && diff.changed.is_empty()
}

fn param_since_gen(map: &BTreeMap<String, PayloadValue>) -> Result<Option<u64>, FormaError> {
    let Some(raw) = map.get("since_gen") else {
        return Ok(None);
    };
    let PayloadValue::Num(v) = raw else {
        return Err(denied("`since_gen` must be a non-negative integer"));
    };
    if !v.is_finite() || *v < 0.0 || v.fract() != 0.0 {
        return Err(denied("`since_gen` must be a non-negative integer"));
    }
    let n = if *v >= u64::MAX as f64 {
        u64::MAX
    } else {
        *v as u64
    };
    Ok(Some(n))
}

/// `forma/inspect_tree` (read-only over `&FrameEngine`).
pub(crate) fn inspect_tree(
    projector: &mut CompactProjector,
    engine: &FrameEngine,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let diff_wanted = param_bool(map, "diff");
    let interactive_only = param_bool(map, "interactive_only");
    let since_gen = param_since_gen(map)?;
    let scoped = match map.get("root") {
        Some(PayloadValue::Str(target)) => {
            let node = node_for_eid(engine, parse_eid(target)?)?;
            if engine.tree().children(node).is_err() {
                return Err(denied(format!(
                    "compact anchor `{target}` is detached from the node tree"
                )));
            }
            Some((target.clone(), node))
        }
        Some(_) => return Err(denied("`root` must be \"@eN\"")),
        None => None,
    };
    if since_gen.is_some() && scoped.is_some() {
        return Err(denied("`since_gen` cannot be combined with `root`"));
    }
    if let Some(req_gen) = since_gen
        && req_gen > 0
    {
        let projection =
            projector.snapshot_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n));
        let mut delta = projector.delta_since(req_gen);
        if interactive_only {
            delta.nodes.retain(|e| e.role.is_interactive());
            delta.removed.retain(|(_, r, _)| r.is_interactive());
        }
        let text = if delta.reset_required || (delta.nodes.is_empty() && delta.removed.is_empty()) {
            String::new()
        } else {
            CompactDiff {
                added: delta.nodes.clone(),
                removed: delta.removed.clone(),
                changed: Vec::new(),
            }
            .render()
        };
        let tokens = crate::compact::estimate_tokens(&text);
        let mut out = untrusted(text);
        out.insert(
            "node_count".into(),
            PayloadValue::Num(delta.nodes.len() as f64),
        );
        out.insert(
            "removed_count".into(),
            PayloadValue::Num(delta.removed.len() as f64),
        );
        out.insert(
            "truncated".into(),
            PayloadValue::Bool(projection.snapshot.truncated),
        );
        out.insert(
            "token_estimate".into(),
            PayloadValue::Num(f64::from(tokens)),
        );
        out.insert("diff".into(), PayloadValue::Bool(!delta.reset_required));
        out.insert(
            "current_gen".into(),
            PayloadValue::Num(delta.current_gen as f64),
        );
        out.insert(
            "since_gen".into(),
            PayloadValue::Num(delta.since_gen as f64),
        );
        out.insert(
            "reset_required".into(),
            PayloadValue::Bool(delta.reset_required),
        );
        return Ok(PayloadValue::Map(out));
    }
    // Keep incremental diff anchored to the full tree view; ignore `diff` when drilling down or
    // when requesting baseline `since_gen: 0` (must always return a full snapshot, never a delta).
    let diff = diff_wanted && scoped.is_none() && since_gen != Some(0);
    let is_scoped = scoped.is_some();
    let (mut snapshot, diff_text) = match scoped {
        Some((_, node)) => (
            render_compact_from(engine.tree(), engine.ax(), Some(node), |n| {
                engine.hit_rect(n)
            }),
            None,
        ),
        None => {
            let projection =
                projector.snapshot_from(engine.tree(), engine.ax(), None, |n| engine.hit_rect(n));
            let diff_text = match projection.diff.as_ref() {
                Some(d) if diff && !is_empty_diff(d) => {
                    if interactive_only {
                        let filtered = CompactDiff {
                            added: d
                                .added
                                .iter()
                                .filter(|e| e.role.is_interactive())
                                .cloned()
                                .collect(),
                            removed: d
                                .removed
                                .iter()
                                .filter(|(_, r, _)| r.is_interactive())
                                .cloned()
                                .collect(),
                            changed: d
                                .changed
                                .iter()
                                .filter(|e| e.role.is_interactive())
                                .cloned()
                                .collect(),
                        };
                        (!is_empty_diff(&filtered)).then(|| filtered.render())
                    } else {
                        Some(d.render())
                    }
                }
                _ => None,
            };
            (projection.snapshot, diff_text)
        }
    };
    if interactive_only {
        snapshot.nodes.retain(|e| e.role.is_interactive());
        snapshot.selected = snapshot.nodes.len() as u32;
    }
    let text = diff_text.clone().unwrap_or_else(|| snapshot.render());
    let token_estimate = if diff_text.is_some() {
        crate::compact::estimate_tokens(&text)
    } else {
        snapshot.token_estimate()
    };
    let mut out = untrusted(text);
    out.insert(
        "node_count".into(),
        PayloadValue::Num(snapshot.nodes.len() as f64),
    );
    out.insert("truncated".into(), PayloadValue::Bool(snapshot.truncated));
    out.insert(
        "token_estimate".into(),
        PayloadValue::Num(f64::from(token_estimate)),
    );
    out.insert("diff".into(), PayloadValue::Bool(diff_text.is_some()));
    if !is_scoped {
        out.insert(
            "current_gen".into(),
            PayloadValue::Num(projector.current_gen() as f64),
        );
        out.insert("reset_required".into(), PayloadValue::Bool(false));
    }
    if since_gen == Some(0) {
        out.insert("since_gen".into(), PayloadValue::Num(0.0));
        out.insert("removed_count".into(), PayloadValue::Num(0.0));
    }
    if let Some((target, _)) = scoped {
        out.insert("root".into(), PayloadValue::Str(target));
    }
    Ok(PayloadValue::Map(out))
}

/// `forma/inspect_node` (read-only over `&FrameEngine`).
pub(crate) fn inspect_node(
    engine: &FrameEngine,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let target = require_str(map, "target")?;
    let eid = parse_eid(target)?;
    let snapshot = snapshot_of(engine);
    let entry = snapshot
        .nodes
        .iter()
        .find(|e| e.eid == eid)
        .ok_or_else(|| {
            denied(format!(
                "compact anchor `@e{eid}` not found (`{}` of `{}` nodes)",
                snapshot.selected, snapshot.total_registered
            ))
        })?;
    let mut out = untrusted(format!("@e{} {} \"{}\"", entry.eid, entry.role, entry.name));
    out.insert("eid".into(), PayloadValue::Num(f64::from(entry.eid)));
    out.insert(
        "node_index".into(),
        PayloadValue::Num(f64::from(entry.node.index)),
    );
    out.insert("role".into(), PayloadValue::Str(entry.role.to_string()));
    out.insert("name".into(), PayloadValue::Str(entry.name.clone()));
    out.insert(
        "intent".into(),
        PayloadValue::Str(
            match entry.intent {
                ActionIntent::Primary => "primary",
                ActionIntent::Secondary => "secondary",
                ActionIntent::Destructive => "destructive",
            }
            .to_string(),
        ),
    );
    out.insert(
        "states".into(),
        PayloadValue::Str(format!("{:?}", entry.states)),
    );
    out.insert("focusable".into(), PayloadValue::Bool(entry.focusable));
    if entry.live_region != forma_kernel::LiveRegion::Off {
        let label = match entry.live_region {
            forma_kernel::LiveRegion::Off => "off",
            forma_kernel::LiveRegion::Polite => "polite",
            forma_kernel::LiveRegion::Assertive => "assertive",
        };
        out.insert("live_region".into(), PayloadValue::Str(label.into()));
    }
    if !entry.relations.is_empty() {
        let mut rel_map = BTreeMap::new();
        for &(rel, target_eid) in &entry.relations {
            let key = match rel {
                forma_kernel::AxRelation::DescribedBy => "described_by",
                forma_kernel::AxRelation::ErrorMessage => "error_message",
                forma_kernel::AxRelation::LabelledBy => "labelled_by",
                forma_kernel::AxRelation::Controls => "controls",
            };
            rel_map.insert(key.into(), PayloadValue::Str(format!("@e{target_eid}")));
        }
        out.insert("relations".into(), PayloadValue::Map(rel_map));
    }
    if !entry.agent_actions.is_empty() {
        let actions: Vec<PayloadValue> = entry
            .agent_actions
            .iter()
            .map(|(name, risk)| {
                let mut m = BTreeMap::new();
                m.insert("name".into(), PayloadValue::Str(name.clone()));
                let tier = match risk {
                    forma_kernel::RiskTier::ReadOnly => "read_only",
                    forma_kernel::RiskTier::ReversibleMutation => "reversible",
                    forma_kernel::RiskTier::Destructive => "destructive",
                };
                m.insert("risk".into(), PayloadValue::Str(tier.into()));
                PayloadValue::Map(m)
            })
            .collect();
        out.insert("agent_actions".into(), PayloadValue::List(actions));
    }
    if let Some(info) = engine.node_token_info(entry.node) {
        let source = if info.color_role.is_some() && engine.resolved_tokens().is_some() {
            "token"
        } else {
            "literal"
        };
        let [r, g, b, a] = info.color_rgba;
        let mut color = BTreeMap::new();
        if let Some(role) = info.color_role {
            color.insert("role".into(), PayloadValue::Str(role_name(role)));
        }
        color.insert(
            "rgba".into(),
            PayloadValue::Str(format!("#{r:02X}{g:02X}{b:02X}{a:02X}")),
        );
        color.insert("source".into(), PayloadValue::Str(source.into()));
        out.insert("color".into(), PayloadValue::Map(color));
    }
    if let Some(contrast) = crate::audit::text_contrast(engine, entry.node) {
        let mut values = BTreeMap::new();
        values.insert(
            "lc".into(),
            PayloadValue::Num(round_to(f64::from(contrast.lc), 10.0)),
        );
        values.insert(
            "min_lc".into(),
            PayloadValue::Num(f64::from(contrast.min_lc)),
        );
        values.insert(
            "ratio".into(),
            PayloadValue::Num(round_to(f64::from(contrast.ratio), 100.0)),
        );
        values.insert(
            "min_ratio".into(),
            PayloadValue::Num(f64::from(contrast.min_ratio)),
        );
        values.insert("pass".into(), PayloadValue::Bool(contrast.passes()));
        out.insert("contrast".into(), PayloadValue::Map(values));
    }
    if let Some(layout) = engine.cache().final_layout(entry.node) {
        let mut bounds = BTreeMap::new();
        bounds.insert(
            "left".into(),
            PayloadValue::Num(f64::from(layout.location.x)),
        );
        bounds.insert(
            "top".into(),
            PayloadValue::Num(f64::from(layout.location.y)),
        );
        bounds.insert(
            "width".into(),
            PayloadValue::Num(f64::from(layout.size.width)),
        );
        bounds.insert(
            "height".into(),
            PayloadValue::Num(f64::from(layout.size.height)),
        );
        out.insert("bounds".into(), PayloadValue::Map(bounds));
    }
    Ok(PayloadValue::Map(out))
}

fn ns_summary(last: u64, mean: u64, max: u64, p99: Option<u64>) -> PayloadValue {
    let mut out = BTreeMap::new();
    out.insert("last".into(), PayloadValue::Num(last as f64));
    out.insert("mean".into(), PayloadValue::Num(mean as f64));
    out.insert("max".into(), PayloadValue::Num(max as f64));
    if let Some(p99) = p99 {
        out.insert("p99".into(), PayloadValue::Num(p99 as f64));
    }
    PayloadValue::Map(out)
}

fn bucket_bounds(bounds: &[u64; 7]) -> PayloadValue {
    PayloadValue::List(
        bounds
            .iter()
            .map(|bound| PayloadValue::Num(*bound as f64))
            .collect(),
    )
}

fn bucket_counts(counts: &[u32; TELEMETRY_BUCKET_COUNT]) -> PayloadValue {
    PayloadValue::List(
        counts
            .iter()
            .map(|count| PayloadValue::Num(f64::from(*count)))
            .collect(),
    )
}

fn cache_rate(hits: u64, misses: u64) -> PayloadValue {
    let rate = CacheRate::new(hits, misses);
    let mut out = BTreeMap::new();
    out.insert("hits".into(), PayloadValue::Num(hits as f64));
    out.insert("misses".into(), PayloadValue::Num(misses as f64));
    if let Some(hit_rate) = rate.hit_rate() {
        out.insert("hit_rate".into(), PayloadValue::Num(f64::from(hit_rate)));
    }
    PayloadValue::Map(out)
}

fn resident_bytes() -> Option<u64> {
    if !cfg!(any(target_os = "linux", target_os = "android")) {
        return None;
    }
    let text = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    parse_rss_bytes(&text)
}

pub(crate) fn parse_rss_bytes(text: &str) -> Option<u64> {
    let rss_line = text.lines().find(|line| line.starts_with("Rss:"))?;
    let kib: u64 = rss_line.split_whitespace().nth(1)?.parse().ok()?;
    kib.checked_mul(1024)
}

fn backend_name(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::WgpuGpu => "wgpu_gpu",
        BackendKind::VelloCpuHeadless => "cpu",
        BackendKind::Custom => "custom",
    }
}

fn count_nodes(tree: &NodeArena, root: NodeId) -> u32 {
    let Ok(children) = tree.children(root) else {
        return 0;
    };
    let mut total = 1u32;
    for child in children {
        total = total.saturating_add(count_nodes(tree, child));
    }
    total
}

/// `forma/query_telemetry` (read-only over `&FrameEngine`).
pub(crate) fn query_telemetry(
    engine: &FrameEngine,
    root: NodeId,
) -> Result<PayloadValue, FormaError> {
    let mut out = BTreeMap::new();
    let report = engine.last_report();
    out.insert(
        "frame".into(),
        PayloadValue::Num(report.map_or(0.0, |r| r.frame as f64)),
    );
    out.insert(
        "layout_passes".into(),
        PayloadValue::Num(report.map_or(0.0, |r| f64::from(r.layout_passes))),
    );
    out.insert(
        "compact_rendered_bytes".into(),
        PayloadValue::Num(report.map_or(0.0, |r| r.compact_rendered.len() as f64)),
    );
    out.insert(
        "compact_diff_present".into(),
        PayloadValue::Bool(report.is_some_and(|r| r.compact_diff.is_some())),
    );
    out.insert(
        "now_ns".into(),
        PayloadValue::Num(engine.clock().now_ns() as f64),
    );
    out.insert(
        "ax_entries".into(),
        PayloadValue::Num(engine.ax().entries().count() as f64),
    );
    out.insert(
        "node_count".into(),
        PayloadValue::Num(f64::from(count_nodes(engine.tree(), root))),
    );
    let mut viewport = BTreeMap::new();
    viewport.insert(
        "width".into(),
        PayloadValue::Num(f64::from(engine.viewport().width)),
    );
    viewport.insert(
        "height".into(),
        PayloadValue::Num(f64::from(engine.viewport().height)),
    );
    out.insert("viewport".into(), PayloadValue::Map(viewport));

    let rss = resident_bytes();
    out.insert(
        "rss_bytes".into(),
        rss.map(|b| PayloadValue::Num(b as f64))
            .unwrap_or(PayloadValue::Null),
    );
    out.insert("rss_supported".into(), PayloadValue::Bool(rss.is_some()));

    let stats = engine.telemetry();
    let frames = stats.frames();
    out.insert("frames".into(), PayloadValue::Num(frames as f64));
    out.insert(
        "frame_ns".into(),
        ns_summary(
            stats.frame_last_ns(),
            stats.frame_mean_ns(),
            stats.frame_max_ns(),
            (frames > 0).then_some(stats.frame_p99_ns()),
        ),
    );
    out.insert(
        "frame_buckets_ns".into(),
        bucket_bounds(&FRAME_BUCKET_BOUNDS_NS),
    );
    out.insert(
        "frame_histogram".into(),
        bucket_counts(&stats.frame_bucket_counts()),
    );
    let mut phase_ns = BTreeMap::new();
    let mut phase_histogram = BTreeMap::new();
    let mut phase_names = Vec::new();
    for phase in FramePhase::all() {
        let key = format!("P{}", phase.index());
        phase_ns.insert(
            key.clone(),
            ns_summary(
                stats.last_ns(phase),
                stats.mean_ns(phase),
                stats.max_ns(phase),
                None,
            ),
        );
        phase_histogram.insert(key, bucket_counts(&stats.bucket_counts(phase)));
        phase_names.push(PayloadValue::Str(phase.name().to_owned()));
    }
    out.insert("phase_ns".into(), PayloadValue::Map(phase_ns));
    out.insert(
        "phase_buckets_ns".into(),
        bucket_bounds(&PHASE_BUCKET_BOUNDS_NS),
    );
    out.insert("phase_histogram".into(), PayloadValue::Map(phase_histogram));
    out.insert("phase_names".into(), PayloadValue::List(phase_names));

    let cache = engine.text_cache_stats();
    let mut text_cache = BTreeMap::new();
    text_cache.insert(
        "shape".into(),
        cache_rate(cache.shape_hits, cache.shape_misses),
    );
    text_cache.insert(
        "line_break".into(),
        cache_rate(cache.break_hits, cache.break_misses),
    );
    out.insert("text_cache".into(), PayloadValue::Map(text_cache));

    let memory = engine.memory_watermark();
    let mut watermark = BTreeMap::new();
    watermark.insert(
        "backend".into(),
        PayloadValue::Str(backend_name(memory.backend).to_owned()),
    );
    watermark.insert(
        "pixel_buffer_bytes".into(),
        PayloadValue::Num(memory.pixel_buffer_bytes as f64),
    );
    watermark.insert(
        "retained_scene_bytes".into(),
        PayloadValue::Num(memory.retained_scene_bytes as f64),
    );
    let gpu_bytes = memory.gpu_bytes.unwrap_or(0);
    watermark.insert("gpu_bytes".into(), PayloadValue::Num(gpu_bytes as f64));
    out.insert("memory".into(), PayloadValue::Map(watermark));

    let prof = engine.profiler_snapshot();
    let mut profiler = BTreeMap::new();
    profiler.insert(
        "reactive_eval_count".into(),
        PayloadValue::Num(prof.reactive_eval_count as f64),
    );
    profiler.insert(
        "reactive_duration_us".into(),
        PayloadValue::Num(prof.reactive_duration_us as f64),
    );
    profiler.insert(
        "render_batches".into(),
        PayloadValue::Num(f64::from(prof.render_batches)),
    );
    profiler.insert(
        "draw_calls".into(),
        PayloadValue::Num(f64::from(prof.draw_calls)),
    );
    out.insert("profiler".into(), PayloadValue::Map(profiler));
    out.insert(
        "boundary".into(),
        PayloadValue::Str(UI_STATE_BOUNDARY.into()),
    );
    Ok(PayloadValue::Map(out))
}

fn default_min_target(engine: &FrameEngine) -> f32 {
    let floor_dp = match engine.adaptive_environment().primary_pointer {
        PointerPrecision::Coarse => COARSE_MIN_HIT_DP,
        PointerPrecision::Fine | PointerPrecision::None => FINE_MIN_HIT_DP,
    };
    f32::from(floor_dp)
}

/// `forma/audit_ergonomics` (read-only over `&FrameEngine`).
pub(crate) fn audit_ergonomics(
    engine: &FrameEngine,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let min_target = match payload {
        PayloadValue::Map(map) => match map.get("min_target_px") {
            Some(PayloadValue::Num(v)) if v.is_finite() && *v > 0.0 => *v as f32,
            Some(_) => {
                return Err(FormaError::CapabilityDenied {
                    extension: "forma/audit_ergonomics".into(),
                    reason: "min_target_px 必须是正数".into(),
                });
            }
            None => default_min_target(engine),
        },
        _ => {
            return Err(FormaError::CapabilityDenied {
                extension: "forma/audit_ergonomics".into(),
                reason: "payload 必须是对象".into(),
            });
        }
    };
    let report = crate::audit::audit_with(engine, min_target);
    let mut out = BTreeMap::new();
    out.insert(
        "checked".into(),
        PayloadValue::Num(f64::from(report.checked)),
    );
    out.insert(
        "violations".into(),
        PayloadValue::Str(report.violations_json()),
    );
    out.insert(
        "boundary".into(),
        PayloadValue::Str(UI_STATE_BOUNDARY.into()),
    );
    Ok(PayloadValue::Map(out))
}

/// `forma/escalate_to_human`: construct a pending human decision brief.
pub(crate) fn escalate_to_human(payload: &PayloadValue) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let question = require_str(map, "question")?;
    let options = match map.get("options") {
        Some(PayloadValue::List(items)) => items
            .iter()
            .filter_map(|v| match v {
                PayloadValue::Str(s) => Some(PayloadValue::Str(s.clone())),
                _ => None,
            })
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    let mut out = BTreeMap::new();
    out.insert("question".into(), PayloadValue::Str(question.into()));
    out.insert("options".into(), PayloadValue::List(options));
    out.insert("status".into(), PayloadValue::Str("pending_human".into()));
    out.insert(
        "boundary".into(),
        PayloadValue::Str(UI_STATE_BOUNDARY.into()),
    );
    Ok(PayloadValue::Map(out))
}
