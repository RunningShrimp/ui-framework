//! Forma-Rust M4 宿主接线演示:UI-as-API 行动 → MCP 工具面(含 HITL 挂起)。
//!
//! 链路:视图树声明 `agent_action` → 挂载产出 `Mounted.agent_actions` →
//! 宿主注册进 [`UiActionRegistry`] → [`AxServer`] 的 `forma/invoke_agent_action`
//! 分发:`ReversibleMutation` 直接执行,`Destructive` 挂 HITL 审批(返回 request_id)。
//!
//! 运行:`cargo run -p forma-rust-dsl --example agent_host_demo`

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use forma_ax::{AxContext, AxServer, TOOL_INVOKE_AGENT_ACTION, UiActionRegistry};
use forma_kernel::{HitlLedger, PayloadValue, ReactiveGraph, RiskTier};
use forma_layout::Size;
use forma_rust_dsl::prelude::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut engine = FrameEngine::new(Size {
        width: 480.0,
        height: 320.0,
    });
    let graph = ReactiveGraph::new();
    let cx = ViewContext::new(graph.clone());
    let count = cx.signal(0u32)?;

    let view = View::Element(
        Element::column(12.0)
            .padding(20.0)
            .push(Text::title("Forma-Rust · UI-as-API"))
            .push(Text::new(format!("点击 {} 次", count.get()?)))
            .push(
                Button::new("加一").action("inc").agent_action(
                    AgentActionTool::new("increment", RiskTier::ReversibleMutation)
                        .description("把点击计数加一"),
                ),
            )
            .push(
                Button::new("清空").action("wipe").agent_action(
                    AgentActionTool::new("wipe", RiskTier::Destructive)
                        .description("清空计数(需人审批)"),
                ),
            ),
    );

    let root = engine.create_node();
    let mounted = mount(&mut engine, Some(root), &view)?;
    for tool in &mounted.agent_actions {
        println!(
            "[agent] tool name={} risk={:?} desc={}",
            tool.name, tool.risk, tool.description
        );
    }

    // 宿主接线:每个行动注册一个处理器(此处 increment 写回信号,wipe 只演示挂起)。
    let mut actions = UiActionRegistry::new();
    for tool in &mounted.agent_actions {
        let name = tool.name.clone();
        let risk = tool.risk;
        let count_in = count.clone();
        let handler: forma_ax::ActionHandler =
            Rc::new(RefCell::new(move |_payload: &PayloadValue| {
                if name == "increment" {
                    let next = count_in.get().unwrap_or(0) + 1;
                    count_in.set(next);
                    Ok(PayloadValue::Num(f64::from(next)))
                } else {
                    Ok(PayloadValue::Null)
                }
            }));
        actions.register(tool.name.clone(), tool.description.clone(), risk, handler)?;
    }

    let mut server = AxServer::with_initialized_session();
    let mut hitl = HitlLedger::new();
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };

    // ① ReversibleMutation:直接执行。
    let mut payload = BTreeMap::new();
    payload.insert("action".into(), PayloadValue::Str("increment".into()));
    let out = server.call(
        &mut ctx,
        TOOL_INVOKE_AGENT_ACTION,
        &PayloadValue::Map(payload),
    )?;
    println!("[call] increment -> {out:?}");

    // ② Destructive:工具面挂起 HITL,不执行处理器。
    let mut payload = BTreeMap::new();
    payload.insert("action".into(), PayloadValue::Str("wipe".into()));
    let out = server.call(
        &mut ctx,
        TOOL_INVOKE_AGENT_ACTION,
        &PayloadValue::Map(payload),
    )?;
    println!("[call] wipe -> {out:?}");

    println!("[state] 计数 = {}", count.get()?);
    println!("[hitl] 待审批 {}", hitl.pending_len());
    Ok(())
}
