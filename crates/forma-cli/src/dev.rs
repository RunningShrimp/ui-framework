//! `forma dev --headless --mcp-stdio`:无头引擎 + 内嵌 MCP stdio 服务。
//!
//! 规范锚点:ai-native §7.4(复现优先工作流)与 core-engine L146;
//! 详设 `docs/design/PHASE-7-CLI-DEV-HEADLESS-M1.md`。

use std::io::{BufRead, Write};

use crate::inspect::build_scene;
use crate::{CliError, EXIT_OK};
use forma_ax::{AxContext, AxServer, StdioTransport};
use forma_engine::FrameEngine;
use forma_kernel::{HitlLedger, ReactiveGraph};

/// dev 会话配置(M2:`--gpu` 请求 GPU 后端,经 `FORMA_GPU` 通道透传)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevConfig {
    /// `--gpu`:FORMA_GPU=1(ADR-011 M4/M4b;无 GPU 环境自动回退 CPU)。
    pub gpu: bool,
}

/// 启动无头 MCP stdio 会话:构造示例场景,推一帧,然后阻塞服务到流结束。
///
/// 读写端由调用方注入(生产走 stdin/stdout,测试注入内存缓冲)。
pub fn run_dev<R: BufRead, W: Write>(reader: R, writer: W) -> Result<i32, CliError> {
    run_dev_with(reader, writer, None, false)
}

/// 带 `--gpu` 的变体:进程内设置 `FORMA_GPU=1` 后进入无头会话。
pub fn run_dev_gpu<R: BufRead, W: Write>(reader: R, writer: W) -> Result<i32, CliError> {
    run_dev_with(reader, writer, None, true)
}

/// 组装 dev 会话工具面:内嵌 11 工具 + harness 7 provider(M-13,详设 §3)。
/// worktree 工具面按详设裁决不接线;checkpoint list/diff 随 provider 随行
/// (契约超集,只读无风险)。
fn dev_ax_server() -> AxServer {
    let mut server = AxServer::default();
    for provider in [
        Box::new(forma_harness::CodeViewProvider) as Box<dyn forma_kernel::AgentToolProvider>,
        Box::new(forma_harness::SymbolGraphProvider),
        Box::new(forma_harness::CodeEditProvider),
        Box::new(forma_harness::DocsProvider),
        Box::new(forma_harness::ArchGateProvider),
        Box::new(forma_harness::RunTestsProvider),
        Box::new(forma_harness::CheckpointProvider),
    ] {
        server = server.with_external_provider(provider);
    }
    server
}

/// 带会话 profile 的变体(`forma mcp serve --profile readonly` 走治理会话)。
pub fn run_dev_with<R: BufRead, W: Write>(
    reader: R,
    writer: W,
    profile: Option<forma_ax::SessionProfile>,
    gpu: bool,
) -> Result<i32, CliError> {
    let graph = ReactiveGraph::new();
    let mut engine = FrameEngine::new(forma_layout::Size {
        width: 320.0,
        height: 240.0,
    });
    let scene = build_scene(&mut engine, 4).map_err(|error| CliError::usage(&error.to_string()))?;
    // 后端按 opt-in 选择(默认 CPU 产物确定性;--gpu 且有适配器则 GPU)。
    // 直接走工厂实参而非 FORMA_GPU env:workspace unsafe_code=deny,edition 2024 的
    // set_var 是 unsafe;FORMA_GPU 通道只留给 shell 宿主。
    engine.backend = forma_render::make_backend(320, 240, gpu);

    engine
        .tick(&graph, scene.root)
        .map_err(|error| CliError::usage(&error.to_string()))?;

    let mut hitl = HitlLedger::default();
    let mut actions = forma_ax::UiActionRegistry::new();
    let mut ctx = AxContext {
        graph: &graph,
        engine: &mut engine,
        root: scene.root,
        hitl: &mut hitl,
        actions: &mut actions,
    };
    let mut transport = StdioTransport::new(reader, writer);
    match profile {
        Some(forma_ax::SessionProfile::ReadOnly) => {
            let mut session = forma_ax::GovernedSession::new(dev_ax_server(), 0)
                .with_profile(forma_ax::SessionProfile::ReadOnly);
            session
                .serve(&mut ctx, &mut transport)
                .map_err(|error| CliError::usage(&error.to_string()))?;
        }
        _ => {
            let mut server = dev_ax_server();
            server
                .serve(&mut ctx, &mut transport)
                .map_err(|error| CliError::usage(&error.to_string()))?;
        }
    }
    Ok(EXIT_OK)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use forma_kernel::Role;
    use std::io::Cursor;

    fn dev_lines() -> String {
        [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"forma/inspect_tree","arguments":{}}}"#,
        ]
        .join("\n")
    }

    #[test]
    fn stdio_session_answers_initialize_tools_and_inspect() {
        let reader = Cursor::new(dev_lines().into_bytes());
        let mut writer = Vec::new();
        let code = run_dev(reader, &mut writer).expect("dev session");
        assert_eq!(code, EXIT_OK);
        let out = String::from_utf8(writer).expect("utf8");
        assert!(out.contains("\"id\":1"), "initialize answered: {out}");
        assert!(out.contains("forma/inspect_tree"), "tools listed: {out}");
        assert!(out.contains("role: option"), "semantic snapshot: {out}");
        assert!(out.contains("第 1 项"), "first item anchored: {out}");
    }

    #[test]
    fn empty_stream_exits_cleanly() {
        let reader = Cursor::new(Vec::new());
        let mut writer = Vec::new();
        let code = run_dev(reader, &mut writer).expect("dev session");
        assert_eq!(code, EXIT_OK);
        assert!(writer.is_empty());
    }

    #[test]
    fn scene_registers_list_items_with_roles() {
        let graph = ReactiveGraph::new();
        let mut engine = FrameEngine::new(forma_layout::Size {
            width: 320.0,
            height: 240.0,
        });
        let scene = build_scene(&mut engine, 3).expect("scene");
        engine.tick(&graph, scene.root).expect("tick");
        let anchor = scene.first_item.expect("first item");
        assert_eq!(engine.ax.role(anchor).ok(), Some(Role::ListItem));
    }

    #[test]
    fn sandbox_profile_exposes_harness_catalog() {
        let reader = Cursor::new(dev_lines().into_bytes());
        let mut writer = Vec::new();
        let code = run_dev_with(
            reader,
            &mut writer,
            Some(forma_ax::SessionProfile::ReadOnly),
            false,
        )
        .expect("readonly dev session");
        assert_eq!(code, EXIT_OK);
        let out = String::from_utf8(writer).expect("utf8");
        for tool in [
            "forma/code_view",
            "forma/symbol_graph",
            "forma/read_docs_local",
            "forma/check_arch",
            "forma/run_tests",
            "forma/checkpoint_create",
        ] {
            assert!(out.contains(tool), "readonly catalog lists {tool}: {out}");
        }
    }

    #[test]
    fn readonly_profile_filters_harness_mutations() {
        let reader = Cursor::new(dev_lines().into_bytes());
        let mut writer = Vec::new();
        run_dev_with(
            reader,
            &mut writer,
            Some(forma_ax::SessionProfile::ReadOnly),
            false,
        )
        .expect("readonly dev session");
        let out = String::from_utf8(writer).expect("utf8");
        assert!(
            !out.contains("forma/code_edit_atomic"),
            "reversible mutation filtered in readonly: {out}"
        );
        assert!(
            !out.contains("forma/checkpoint_restore"),
            "reversible restore filtered in readonly: {out}"
        );
    }

    #[test]
    fn code_view_roundtrip_via_mcp() {
        let repo = std::env::temp_dir().join(format!("forma-b6-codeview-{}", std::process::id()));
        std::fs::create_dir_all(repo.join("src")).expect("mkdir");
        std::fs::write(
            repo.join("src/lib.rs"),
            "pub fn forma_format(input: &str) -> bool {\n    true\n}\n",
        )
        .expect("write fixture");
        let call = format!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"forma/code_view","arguments":{{"repo":"{}","path":"src/lib.rs"}}}}}}"#,
            repo.display()
        );
        let lines = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            call.as_str(),
        ]
        .join("\n");
        let reader = Cursor::new(lines.into_bytes());
        let mut writer = Vec::new();
        let code = run_dev(reader, &mut writer).expect("dev session");
        assert_eq!(code, EXIT_OK);
        let out = String::from_utf8(writer).expect("utf8");
        assert!(out.contains("forma_format"), "code_view roundtrip: {out}");
        let _ = std::fs::remove_dir_all(&repo);
    }
}
