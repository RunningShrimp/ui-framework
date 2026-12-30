//! Behavior tests for the {{SLICE}} AI chat & HITL approval recipe (`EI-07`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::cell::RefCell;
use std::rc::Rc;

use forma_kernel::{ActionIntent, EventType, FormaError, InputSource, ReactiveGraph, RiskTier};
use forma_layout::{Point, Size};
use forma_runtime::{EngineInput, FrameEngine, HitlLedger};
use forma_rust_dsl::mount::{bind, mount, sync_semantics};
use forma_rust_dsl::prelude::View;

// When ejected to `tests/{{SLICE}}_behavior.rs`, replace `#[path = "mod.rs"]`
// with `#[path = "../src/features/{{SLICE}}/mod.rs"]` (or replace `mod recipe;`
// with `use <your_crate>::features::{{SLICE}} as recipe;`).
#[allow(dead_code, unused_imports)]
#[path = "mod.rs"]
mod recipe;
use recipe::HitlApprovalCard;

#[test]
fn hitl_approval_card_blocks_agent_allows_human() {
    let mut ledger = HitlLedger::new();
    let req_id = ledger.request_approval("drop_staging_db").unwrap();
    let card = HitlApprovalCard::new(
        req_id,
        "drop_staging_db",
        RiskTier::Destructive,
        "Drops staging database snapshot before migration.",
    )
    .diff_preview("DROP TABLE staging_events;");

    let mut engine = FrameEngine::new(Size {
        width: 640.0,
        height: 400.0,
    });
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let mounted = mount(&mut engine, None, &View::from(card.clone())).unwrap();
    sync_semantics(&mut engine, &mounted.semantics).unwrap();

    // Approve button must expose ActionIntent::Destructive and agent_action metadata.
    let approve_ref = mounted
        .actions
        .iter()
        .find(|a| a.name == card.approve_action)
        .expect("approve action mounted");
    assert_eq!(
        engine.action_intent(approve_ref.node),
        Some(ActionIntent::Destructive)
    );
    assert!(
        mounted
            .agent_actions
            .iter()
            .any(|aa| { aa.name == "drop_staging_db" && aa.risk == RiskTier::Destructive })
    );

    // Arm the kernel HITL approval shield on the Approve button node.
    assert!(card.arm_shield(&mut engine, &mounted));
    assert!(engine.is_protected(approve_ref.node));

    // Bind a listener that attempts to redeem only when triggered.
    let clicks = Rc::new(RefCell::new(0u32));
    let sink = Rc::clone(&clicks);
    bind(&mut engine, approve_ref, move || {
        *sink.borrow_mut() += 1;
    })
    .unwrap();

    // Layout once so GeometryIndex has the Approve button's hit rect.
    engine.tick(&graph, mounted.root).unwrap();
    let rect = engine.world_rect(approve_ref.node).expect("approve rect");
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;

    // 1. Agent synthetic click MUST be 100% blocked by kernel shield.
    let agent_down = EngineInput {
        event_type: EventType::PointerDown,
        source: InputSource::Agent,
        at: Point { x: cx, y: cy },
        delta: 0.0,
        key: None,
        shift: false,
    };
    let agent_up = EngineInput {
        event_type: EventType::PointerUp,
        ..agent_down
    };
    let agent_err = engine
        .tick_with_inputs(&graph, mounted.root, &[agent_down, agent_up])
        .unwrap_err();
    assert!(
        matches!(agent_err, FormaError::SyntheticInputBlocked { node } if node == approve_ref.node),
        "expected SyntheticInputBlocked on approve button, got {agent_err:?}"
    );
    assert_eq!(
        *clicks.borrow(),
        0,
        "InputSource::Agent synthetic click must be blocked by HITL shield"
    );
    // Ledger must likewise reject Agent confirmation and keep request pending.
    let err = card.confirm(&mut ledger, InputSource::Agent).unwrap_err();
    assert!(matches!(err, FormaError::HitlApprovalRequired { .. }));
    assert_eq!(ledger.pending_len(), 1);

    // 2. Human click MUST pass shield and redeem one-time proof cleanly.
    let human_down = EngineInput {
        event_type: EventType::PointerDown,
        source: InputSource::Human,
        at: Point { x: cx, y: cy },
        delta: 0.0,
        key: None,
        shift: false,
    };
    let human_up = EngineInput {
        event_type: EventType::PointerUp,
        ..human_down
    };
    engine
        .tick_with_inputs(&graph, mounted.root, &[human_down, human_up])
        .unwrap();
    assert_eq!(
        *clicks.borrow(),
        1,
        "InputSource::Human click must succeed on HITL approval button"
    );
    let proof = card.confirm(&mut ledger, InputSource::Human).unwrap();
    assert_eq!(ledger.pending_len(), 0);
    ledger.redeem(&proof).unwrap();
    // One-time replay MUST fail.
    assert!(ledger.redeem(&proof).is_err());
}
