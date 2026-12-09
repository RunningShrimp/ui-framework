//! 治理门演示:同一入口执行三类风险工具,打印审计台账(JSON Lines)。

use forma_ax::{AuditVerdict, GovernanceGate};
use forma_kernel::{InputSource, RiskTier};
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut gate = GovernanceGate::new(0);
    gate.register_tool("read_tree", RiskTier::ReadOnly);
    gate.register_tool("insert_node", RiskTier::ReversibleMutation);
    gate.register_tool("delete_account", RiskTier::Destructive);

    // 只读:直通。
    gate.execute("read_tree", &json!({"depth": 1}), None, 10, |params| {
        Ok(json!({"echo": params}))
    })?;

    // 可逆:自动检查点。
    gate.execute("insert_node", &json!({"x": 1}), None, 20, |_| {
        Ok(json!({"ok": true}))
    })?;

    // 破坏性:缺证明被拒(不执行)。
    let denied = gate.execute("delete_account", &json!({}), None, 30, |_| Ok(json!(null)));
    assert!(denied.is_err());

    // 人类审批后执行一次;重放被拒。
    let request = gate.ledger_mut().request_approval("delete_account")?;
    let proof = gate.ledger_mut().confirm(request, InputSource::Human)?;
    gate.execute("delete_account", &json!({}), Some(&proof), 40, |_| {
        Ok(json!({"deleted": true}))
    })?;
    assert!(
        gate.execute("delete_account", &json!({}), Some(&proof), 41, |_| Ok(
            json!(null)
        ))
        .is_err()
    );

    for record in gate.audit().records() {
        println!(
            "{}",
            json!({
                "seq": record.seq,
                "tick_ns": record.tick_ns,
                "tool": record.tool,
                "risk": format!("{:?}", record.risk),
                "verdict": record.verdict.as_str(),
                "checkpoint": record.checkpoint.map(|c| c.0),
                "params_digest": record.params_digest,
            })
        );
    }
    let blocked = gate.audit().count(AuditVerdict::Blocked);
    println!(
        "说明:{} 条审计,其中 blocked {} 条;证明一次性核销后重放不会执行",
        gate.audit().records().len(),
        blocked
    );
    Ok(())
}
