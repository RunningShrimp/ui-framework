//! Harness 会话走查:预算/指纹熔断 → 有界升级简报;观察折叠与检查点回滚目标。

use forma_harness::{
    CheckpointRegistry, EscalationBrief, ObservationLog, Session, SessionState, StepOutcome,
    brief_from_session,
};
use forma_kernel::CheckpointId;

fn main() {
    let mut session = Session::new();
    session.begin_work();
    for _ in 0..11 {
        let _ = session.record_step(3_845);
    }
    session.pass_check("arch-lint --mode diff");

    // 连续两次相同失败指纹 → Doom Loop 熔断。
    assert_eq!(
        session.note_failure("FORMA_EI02_LOW_CONTRAST"),
        StepOutcome::Continue
    );
    session.pass_check("Tier1 14/14");
    let outcome = session.note_failure("FORMA_EI02_LOW_CONTRAST");
    assert!(matches!(outcome, StepOutcome::Escalate(_)));
    assert_eq!(session.state(), SessionState::Escalate);

    // 检查点:全绿锚点 + 实验检查点。
    let mut checkpoints = CheckpointRegistry::new();
    checkpoints.create(
        1,
        Some("refs/forma-checkpoints/sess-1/01".to_owned()),
        None,
        true,
    );
    let experiment = checkpoints.create(
        2,
        Some("refs/forma-checkpoints/sess-1/02".to_owned()),
        Some(CheckpointId(2)),
        false,
    );
    let target = checkpoints.rollback_target();
    assert!(target.is_some());
    assert_ne!(target.map(|c| c.id), Some(experiment));

    // 观察折叠:8 轮 → 保留 5 轮原文。
    let mut log = ObservationLog::new();
    for round in 1..=8 {
        log.push(round, "check green");
    }
    let view = log.view();
    assert_eq!(view.recent.len(), 5);
    assert_eq!(view.collapsed, 3);

    // 简报。
    let reason = session
        .escalation_reason()
        .unwrap_or(forma_harness::EscalationReason::MaxSteps);
    let mut brief = brief_from_session(
        "TASK-418",
        reason,
        &session.snapshot(),
        session.passed_checks(),
    );
    brief.blocker = Some("`glass_opacity=0.9` 下 APCA Lc 63 < 75".to_owned());
    brief.hypotheses = vec!["brand.warning 明度过高".to_owned()];
    brief.options = vec![
        "下调 brand.warning HCT 明度".to_owned(),
        "SurfaceRole 改 Elevated".to_owned(),
    ];
    println!("{}", brief.render());
    println!("rollback target: {:?}", target.map(|c| c.code_ref.clone()));
    println!(
        "brief tokens ≈ {}",
        EscalationBrief::token_estimate(&brief.render())
    );
}
