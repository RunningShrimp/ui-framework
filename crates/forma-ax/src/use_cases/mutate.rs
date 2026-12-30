//! Mutating `forma-ax` tool handlers (`SPEC-02-R3.1`).

use std::collections::{BTreeMap, BTreeSet};

use forma_kernel::{ActionIntent, AxStates, EventType, FormaError, InputSource, Key, NodeId, Role};
use forma_runtime::{EngineInput, FrameEngine, PayloadValue, Point};

use crate::use_cases::{
    UI_STATE_BOUNDARY, as_map, denied, eid_label, eid_ref, node_for_eid, param_bool, param_str,
    parse_eid, require_str, snapshot_of,
};
use crate::{AxContext, MAX_BATCH_PATCHES};

const SETTLE_STEP_NS: u64 = 16_000_000;
const MAX_SETTLE_STEPS: u32 = 1024;

fn state_bit(name: &str) -> Option<(AxStates, bool)> {
    Some(match name {
        "checked" => (AxStates::CHECKED, true),
        "unchecked" => (AxStates::CHECKED, false),
        "disabled" => (AxStates::DISABLED, true),
        "enabled" => (AxStates::DISABLED, false),
        "selected" => (AxStates::SELECTED, true),
        "unselected" => (AxStates::SELECTED, false),
        "expanded" => (AxStates::EXPANDED, true),
        "collapsed" => (AxStates::EXPANDED, false),
        "required" => (AxStates::REQUIRED, true),
        "optional" => (AxStates::REQUIRED, false),
        "readonly" => (AxStates::READONLY, true),
        "writable" => (AxStates::READONLY, false),
        "multiselectable" => (AxStates::MULTISELECTABLE, true),
        "single-select" => (AxStates::MULTISELECTABLE, false),
        _ => return None,
    })
}

fn parse_intent(name: &str) -> Option<ActionIntent> {
    Some(match name {
        "primary" => ActionIntent::Primary,
        "secondary" => ActionIntent::Secondary,
        "destructive" => ActionIntent::Destructive,
        _ => return None,
    })
}

fn carries_action_intent(role: Role) -> bool {
    role.is_interactive() && role != Role::TextInput
}

fn parse_key(name: &str) -> Option<Key> {
    Some(match name {
        "Tab" => Key::Tab,
        "Enter" => Key::Enter,
        "Space" => Key::Space,
        "Escape" => Key::Escape,
        "ArrowUp" => Key::ArrowUp,
        "ArrowDown" => Key::ArrowDown,
        "ArrowLeft" => Key::ArrowLeft,
        "ArrowRight" => Key::ArrowRight,
        "Home" => Key::Home,
        "End" => Key::End,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        _ => return None,
    })
}

fn parse_point(value: &PayloadValue) -> Result<Point<f32>, FormaError> {
    let PayloadValue::List(items) = value else {
        return Err(denied("`at` must be [x, y]"));
    };
    let mut nums = items.iter().filter_map(|v| match v {
        PayloadValue::Num(n) => Some(*n as f32),
        _ => None,
    });
    match (nums.next(), nums.next()) {
        (Some(x), Some(y)) => Ok(Point { x, y }),
        _ => Err(denied("`at` must be [x, y]")),
    }
}

fn node_center(engine: &FrameEngine, eid: u32) -> Result<Point<f32>, FormaError> {
    let snapshot = snapshot_of(engine);
    let entry = snapshot
        .nodes
        .iter()
        .find(|e| e.eid == eid)
        .ok_or_else(|| denied(format!("compact anchor `@e{eid}` not found")))?;
    let layout = engine.cache().final_layout(entry.node).ok_or_else(|| {
        denied(format!(
            "no layout for `@e{eid}`; tick once before dispatching"
        ))
    })?;
    Ok(Point {
        x: layout.location.x + layout.size.width / 2.0,
        y: layout.location.y + layout.size.height / 2.0,
    })
}

fn parse_selection_refs(
    engine: &FrameEngine,
    container: NodeId,
    value: &PayloadValue,
    eid: u32,
) -> Result<Vec<NodeId>, FormaError> {
    let invalid = || denied("`selected` takes \"@eN\", an array of \"@eN\", or null");
    let raw: Vec<&str> = match value {
        PayloadValue::Null => Vec::new(),
        PayloadValue::Str(text) => vec![text.as_str()],
        PayloadValue::List(items) => items
            .iter()
            .map(|item| match item {
                PayloadValue::Str(text) => Ok(text.as_str()),
                _ => Err(invalid()),
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(invalid()),
    };
    let mut items = Vec::with_capacity(raw.len());
    for text in raw {
        let item_eid = parse_eid(text)?;
        let item = node_for_eid(engine, item_eid)?;
        if !engine.selection_items(container)?.contains(&item) {
            return Err(denied(format!(
                "`@e{item_eid}` is not an item of `@e{eid}`"
            )));
        }
        items.push(item);
    }
    if items.len() > 1 && !engine.is_multiselectable(container)? {
        return Err(denied(format!(
            "`@e{eid}` is single-select; patch `state: \"multiselectable\"` first or select one item"
        )));
    }
    Ok(items)
}

/// `forma/patch_nodes`: atomic batch validation before applying through `FrameEngine`.
pub(crate) fn patch_nodes(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let patches = match map.get("patches") {
        Some(PayloadValue::List(items)) => items,
        _ => return Err(denied("`patches` must be an array")),
    };
    if patches.len() > MAX_BATCH_PATCHES {
        return Err(denied(format!(
            "too many patches: {} > {MAX_BATCH_PATCHES}",
            patches.len()
        )));
    }

    enum Step {
        Text {
            node: NodeId,
            text: String,
        },
        State {
            node: NodeId,
            bit: AxStates,
            set: bool,
        },
        Intent {
            node: NodeId,
            intent: ActionIntent,
        },
        Selection {
            node: NodeId,
            selected: bool,
        },
        ContainerSelection {
            container: NodeId,
            items: Vec<NodeId>,
        },
        Multiselectable {
            container: NodeId,
            on: bool,
        },
    }

    let mut touched_containers: BTreeSet<NodeId> = BTreeSet::new();
    let mut single_select_picks: BTreeMap<NodeId, usize> = BTreeMap::new();
    let mut steps: Vec<Step> = Vec::with_capacity(patches.len() * 3);
    for item in patches {
        let item = as_map(item)?;
        let eid = parse_eid(require_str(item, "target")?)?;
        let node = node_for_eid(ctx.engine, eid)?;
        let role = ctx.engine.ax().role(node)?;
        let mut touched = false;
        if let Some(text) = param_str(item, "text") {
            steps.push(Step::Text {
                node,
                text: text.to_owned(),
            });
            touched = true;
        }
        if let Some(state) = param_str(item, "state") {
            let (bit, set) =
                state_bit(state).ok_or_else(|| denied(format!("unknown state `{state}`")))?;
            if role == Role::List && bit == AxStates::SELECTED {
                return Err(denied(format!(
                    "`@e{eid}` is a list container; patch it with `selected`, not a state bit"
                )));
            }
            if role == Role::List && bit == AxStates::MULTISELECTABLE {
                if !set {
                    let selected = ctx.engine.selection(node)?.len();
                    if selected > 1 {
                        return Err(denied(format!(
                            "`@e{eid}` has {selected} selected items; clear them before `single-select`"
                        )));
                    }
                }
                touched_containers.insert(node);
                steps.push(Step::Multiselectable {
                    container: node,
                    on: set,
                });
            } else if let Some(container) = ctx.engine.selection_container(node)?
                && bit == AxStates::SELECTED
            {
                if set && !ctx.engine.is_multiselectable(container)? {
                    let picks = single_select_picks.entry(container).or_insert(0);
                    *picks += 1;
                    if *picks > 1 {
                        return Err(denied(format!(
                            "`@e{}` is single-select; select one item per batch",
                            eid_label(ctx.engine, container).trim_start_matches("@e")
                        )));
                    }
                }
                touched_containers.insert(container);
                steps.push(Step::Selection {
                    node,
                    selected: set,
                });
            } else {
                steps.push(Step::State { node, bit, set });
            }
            touched = true;
        }
        if let Some(value) = item.get("selected") {
            if role != Role::List {
                return Err(denied(format!(
                    "`@e{eid}` is not a list container; `selected` references patch the container"
                )));
            }
            let items = parse_selection_refs(ctx.engine, node, value, eid)?;
            touched_containers.insert(node);
            steps.push(Step::ContainerSelection {
                container: node,
                items,
            });
            touched = true;
        }
        if let Some(raw) = param_str(item, "intent") {
            let intent =
                parse_intent(raw).ok_or_else(|| denied(format!("unknown intent `{raw}`")))?;
            if !carries_action_intent(role) {
                return Err(denied(format!(
                    "`@e{eid}` cannot carry an action intent (role is not an action node)"
                )));
            }
            if ctx
                .engine
                .action_intent(node)
                .is_some_and(|intent| intent.is_destructive())
                && !intent.is_destructive()
            {
                return Err(denied(format!(
                    "cannot downgrade destructive intent on `@e{eid}` via patch_nodes"
                )));
            }
            steps.push(Step::Intent { node, intent });
            touched = true;
        }
        if !touched {
            return Err(denied("patch item needs `text`, `state` or `intent`"));
        }
    }

    let applied = u32::try_from(steps.len()).unwrap_or(u32::MAX);
    for step in steps {
        match step {
            Step::Text { node, text } => {
                let (font_size, weight, line_height) = ctx
                    .engine
                    .leaf_text(node)
                    .map(|leaf| (leaf.font_size, leaf.weight, leaf.line_height_px))
                    .unwrap_or((14.0, 400, Some(20.0)));
                ctx.engine
                    .set_leaf_text(node, text, font_size, weight, line_height);
            }
            Step::State { node, bit, set } => {
                let current = ctx.engine.ax().states(node)?;
                let next = if set {
                    current.union(bit)
                } else {
                    current.minus(bit)
                };
                ctx.engine.set_ax_states(node, next)?;
            }
            Step::Selection { node, selected } => ctx.engine.set_selection(node, selected)?,
            Step::ContainerSelection { container, items } => {
                ctx.engine.replace_selection(container, &items)?;
            }
            Step::Multiselectable { container, on } => {
                ctx.engine.set_multiselectable(container, on)?;
            }
            Step::Intent { node, intent } => {
                if intent == ActionIntent::Primary {
                    let _ = ctx.engine.set_action_intent(node, None);
                } else {
                    let _ = ctx.engine.set_action_intent(node, Some(intent));
                }
            }
        }
    }
    ctx.engine.invalidate_layout();
    let mut selection = BTreeMap::new();
    for container in touched_containers {
        let refs = ctx
            .engine
            .selection(container)?
            .into_iter()
            .filter_map(|item| eid_ref(ctx.engine, item))
            .map(PayloadValue::Str)
            .collect();
        selection.insert(eid_label(ctx.engine, container), PayloadValue::List(refs));
    }
    Ok(PayloadValue::Map(BTreeMap::from([
        ("applied".to_owned(), PayloadValue::Num(f64::from(applied))),
        ("selection".to_owned(), PayloadValue::Map(selection)),
    ])))
}

/// `forma/dispatch_input`: synthesize an `InputSource::Agent` event and run a frame.
pub(crate) fn dispatch_input(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let kind = require_str(map, "kind")?;
    let event_type = match kind {
        "click" => EventType::Click,
        "pointer_down" => EventType::PointerDown,
        "pointer_up" => EventType::PointerUp,
        "pointer_move" => EventType::PointerMove,
        "wheel" => EventType::Wheel,
        "key_down" => EventType::KeyDown,
        "key_up" => EventType::KeyUp,
        "input" => EventType::Input,
        other => return Err(denied(format!("unknown input kind `{other}`"))),
    };
    let is_pointer = matches!(
        event_type,
        EventType::Click
            | EventType::PointerDown
            | EventType::PointerUp
            | EventType::PointerMove
            | EventType::Wheel
    );
    let at = if let Some(value) = map.get("at") {
        parse_point(value)?
    } else if let Some(target) = param_str(map, "target") {
        node_center(ctx.engine, parse_eid(target)?)?
    } else if is_pointer {
        return Err(denied("pointer input requires `at` or `target`"));
    } else {
        Point { x: 0.0, y: 0.0 }
    };
    let is_key = matches!(event_type, EventType::KeyDown | EventType::KeyUp);
    let key = if is_key {
        let name = require_str(map, "key")?;
        Some(parse_key(name).ok_or_else(|| denied(format!("unknown key `{name}`")))?)
    } else {
        None
    };
    let shift = is_key && param_bool(map, "shift");
    let mut applied = false;
    if event_type == EventType::Input {
        let text = require_str(map, "text")?;
        if text.is_empty() {
            return Err(denied("`text` must be a non-empty string for input"));
        }
        applied = ctx.engine.insert_text_to_focus(text);
    }
    let input = EngineInput {
        event_type,
        source: InputSource::Agent,
        at,
        delta: 0.0,
        key,
        shift,
    };
    let report = ctx.engine.tick_with_inputs(ctx.graph, ctx.root, &[input])?;
    let mut out = BTreeMap::new();
    out.insert("frame".into(), PayloadValue::Num(report.frame as f64));
    out.insert(
        "passes".into(),
        PayloadValue::Num(f64::from(report.layout_passes)),
    );
    out.insert("executed".into(), PayloadValue::Bool(true));
    out.insert(
        "blocked_actions".into(),
        PayloadValue::Num(f64::from(report.blocked_actions)),
    );
    if event_type == EventType::Input {
        out.insert("applied".into(), PayloadValue::Bool(applied));
    }
    Ok(PayloadValue::Map(out))
}

/// `forma/invoke_agent_action`: suspend destructive actions in HITL ledger.
pub(crate) fn invoke_agent_action(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let action = require_str(map, "action")?;
    let call_payload = map.get("payload").cloned().unwrap_or(PayloadValue::Null);
    let spec = ctx
        .actions
        .describe(action)
        .ok_or_else(|| denied(format!("action `{action}` is not registered")))?;
    let mut out = BTreeMap::new();
    if spec.risk.requires_hitl() {
        let id = ctx.hitl.request_approval(action)?;
        out.insert("approval_required".into(), PayloadValue::Bool(true));
        out.insert("request_id".into(), PayloadValue::Num(id.0 as f64));
        out.insert("action".into(), PayloadValue::Str(action.into()));
    } else {
        let result = ctx.actions.invoke(action, &call_payload)?;
        out.insert("executed".into(), PayloadValue::Bool(true));
        out.insert("action".into(), PayloadValue::Str(action.into()));
        out.insert("result".into(), result);
    }
    out.insert(
        "boundary".into(),
        PayloadValue::Str(UI_STATE_BOUNDARY.into()),
    );
    Ok(PayloadValue::Map(out))
}

/// Execute a business action after `GovernanceGate` has already redeemed a single-use proof.
pub(crate) fn invoke_agent_action_approved(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let action = require_str(map, "action")?;
    let call_payload = map.get("payload").cloned().unwrap_or(PayloadValue::Null);
    let _spec = ctx
        .actions
        .describe(action)
        .ok_or_else(|| denied(format!("action `{action}` is not registered")))?;
    let result = ctx.actions.invoke(action, &call_payload)?;
    Ok(PayloadValue::Map(BTreeMap::from([
        ("executed".into(), PayloadValue::Bool(true)),
        ("action".into(), PayloadValue::Str(action.into())),
        ("result".into(), result),
        (
            "boundary".into(),
            PayloadValue::Str(UI_STATE_BOUNDARY.into()),
        ),
    ])))
}

fn duration_ns(value: Option<&PayloadValue>, name: &str) -> Result<Option<u64>, FormaError> {
    match value {
        None => Ok(None),
        Some(PayloadValue::Num(n)) if *n >= 0.0 && n.is_finite() => {
            let ns = if name == "ms" { n * 1_000_000.0 } else { *n };
            Ok(Some(ns as u64))
        }
        Some(_) => Err(denied(format!(
            "`{name}` must be a non-negative finite number"
        ))),
    }
}

/// `forma/advance_clock`: advance virtual clock, step motion, and tick frames in lockstep.
pub(crate) fn advance_clock(
    ctx: &mut AxContext<'_>,
    payload: &PayloadValue,
) -> Result<PayloadValue, FormaError> {
    let map = as_map(payload)?;
    let single_ns = match (
        duration_ns(map.get("ms"), "ms")?,
        duration_ns(map.get("ns"), "ns")?,
    ) {
        (Some(_), Some(_)) => return Err(denied("pass either `ms` or `ns`, not both")),
        (ms, ns) => ms.or(ns),
    };
    let until = match param_str(map, "until") {
        None => None,
        Some("springs_settled") => Some(()),
        Some(other) => {
            return Err(denied(format!(
                "unknown `until` `{other}` (expected `springs_settled`)"
            )));
        }
    };
    let (step_ns, max_steps) = match (single_ns, until) {
        (Some(ns), None) => (ns, 1),
        (None, Some(())) => (SETTLE_STEP_NS, MAX_SETTLE_STEPS),
        (Some(_), Some(_)) => {
            return Err(denied("pass either `ms`/`ns` or `until`, not both"));
        }
        (None, None) => {
            return Err(denied(
                "missing `ms` (non-negative number) or `until: \"springs_settled\"`",
            ));
        }
    };
    let mut frames = 0_u32;
    let mut settled = false;
    while frames < max_steps {
        ctx.engine.clock().advance_ns(step_ns);
        ctx.engine.step_motion(step_ns as f32 / 1_000_000_000.0);
        ctx.engine.tick(ctx.graph, ctx.root)?;
        frames += 1;
        if !ctx.engine.motion_active() {
            settled = true;
            break;
        }
    }
    let now = ctx.engine.clock().now_ns();
    let mut out = BTreeMap::new();
    out.insert("now_ns".into(), PayloadValue::Num(now as f64));
    let advanced_ns = u64::from(frames) * step_ns;
    out.insert("advanced_ns".into(), PayloadValue::Num(advanced_ns as f64));
    out.insert(
        "advanced_ms".into(),
        PayloadValue::Num(advanced_ns as f64 / 1_000_000.0),
    );
    out.insert("frames".into(), PayloadValue::Num(f64::from(frames)));
    out.insert("settled".into(), PayloadValue::Bool(settled));
    out.insert(
        "truncated".into(),
        PayloadValue::Bool(until.is_some() && !settled),
    );
    Ok(PayloadValue::Map(out))
}
