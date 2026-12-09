//! MCP stdio 最小宿主对接示例(AX-M2 详设 §3)。
//!
//! 行为:从 stdin 逐行读 JSON-RPC 2.0 消息,向 stdout 回一行响应;EOF 退出。
//! 日志一律走 stderr,stdout 保持纯协议流。
//!
//! 跑法:
//! ```text
//! printf '{"jsonrpc":"2.0","id":1,"method":"initialize"}\n' | cargo run -p forma-ax --example mcp_stdio_demo
//! ```

#![allow(clippy::unwrap_used, clippy::expect_used)]

use forma_ax::{AgentActionDispatcher, AxContext, AxServer, GovernedSession, StdioTransport};
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, HitlLedger, InsertPos, PayloadValue, ReactiveGraph, Role};

struct NoActions;

impl AgentActionDispatcher for NoActions {
    fn describe(&self, _: &str) -> Option<forma_ax::AgentActionSpec> {
        None
    }

    fn invoke(&mut self, _: &str, _: &PayloadValue) -> Result<PayloadValue, FormaError> {
        Ok(PayloadValue::Null)
    }
}

fn main() -> std::io::Result<()> {
    let mut engine = FrameEngine::new(forma_layout::Size {
        width: 320.0,
        height: 240.0,
    });
    let root = engine.tree.create_node();
    engine.styles.insert(
        root,
        forma_layout::Style {
            size: forma_layout::Size {
                width: forma_layout::Dimension::length(320.0),
                height: forma_layout::Dimension::length(240.0),
            },
            ..forma_layout::Style::default()
        },
    );
    let button = engine.tree.create_node();
    engine
        .tree
        .insert_child(root, button, InsertPos::Append)
        .expect("demo tree is well-formed");
    engine.styles.insert(
        button,
        forma_layout::Style {
            size: forma_layout::Size {
                width: forma_layout::Dimension::length(120.0),
                height: forma_layout::Dimension::length(40.0),
            },
            ..forma_layout::Style::default()
        },
    );
    engine
        .ax
        .register(button, Role::Button, "OK")
        .expect("button is a valid interactive node");

    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    let mut hitl = HitlLedger::new();
    let mut actions = NoActions;
    // 治理会话:所有 tools/call 先过风险登记/审计/可逆事务/破坏性 HITL 门。
    let mut server = GovernedSession::new(AxServer::new(), 0);
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root,
        hitl: &mut hitl,
        actions: &mut actions,
    };

    let stdin = std::io::stdin();
    let mut transport = StdioTransport::new(stdin.lock(), std::io::stdout());
    eprintln!("forma-ax mcp demo: ready on stdio");
    server.serve(&mut ctx, &mut transport)?;
    Ok(())
}
