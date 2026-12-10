//! `forma mcp serve`:规范命名的 MCP 服务入口(H-M7 M1)。
//!
//! 规范锚点:ai-native §2.4(`--transport stdio|http --profile readonly|sandbox`);
//! 详设 `docs/design/PHASE-7-CLI-MCP-SERVE-M1.md`。M1 仅 stdio;profile 过滤留 M2。

use std::io::{BufRead, Write};

use crate::dev::run_dev_with;
use crate::{CliError, EXIT_OK};

/// MCP 服务 profile(§2.4)。M1 仅解析校验,过滤语义留 M2。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpProfile {
    /// 只读档:仅观察类工具(过滤待 M2)。
    ReadOnly,
    /// 沙箱档:全部工具,引擎状态隔离。
    Sandbox,
}

/// `forma mcp serve` 配置。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct McpServeConfig {
    /// 会话 profile;`None` 等价 sandbox 缺省语义(不过滤)。
    pub profile: Option<McpProfile>,
}

/// 解析 `--profile <p>` 字面量。
pub fn parse_profile(raw: &str) -> Result<McpProfile, CliError> {
    match raw {
        "readonly" => Ok(McpProfile::ReadOnly),
        "sandbox" => Ok(McpProfile::Sandbox),
        other => Err(CliError::usage(&format!("unknown profile: {other}"))),
    }
}

/// 启动 stdio MCP 会话;`--profile readonly` 走治理会话(工具目录过滤 + 越级拦截)。
pub fn run<R: BufRead, W: Write>(
    config: &McpServeConfig,
    reader: R,
    writer: W,
) -> Result<i32, CliError> {
    let profile = config.profile.map(|p| match p {
        McpProfile::ReadOnly => forma_ax::SessionProfile::ReadOnly,
        McpProfile::Sandbox => forma_ax::SessionProfile::Sandbox,
    });
    let code = run_dev_with(reader, writer, profile, false)?;
    Ok(code.max(EXIT_OK))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn profile_literals_map_and_reject() {
        assert_eq!(parse_profile("readonly").unwrap(), McpProfile::ReadOnly);
        assert_eq!(parse_profile("sandbox").unwrap(), McpProfile::Sandbox);
        assert!(parse_profile("yolo").is_err());
    }

    #[test]
    fn serve_roundtrip_answers_initialize() {
        let requests = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let mut out: Vec<u8> = Vec::new();
        run(
            &McpServeConfig::default(),
            std::io::Cursor::new(requests),
            &mut out,
        )
        .expect("serve");
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains("\"id\":1"), "response: {text}");
    }

    #[test]
    fn readonly_profile_filters_tools_and_blocks_call() {
        let init = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let list = b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n";
        let call =
            b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":{\"name\":\"dispatch_input\"}}\n";
        let mut input: Vec<u8> = Vec::new();
        input.extend_from_slice(init);
        input.extend_from_slice(list);
        input.extend_from_slice(call);
        let config = McpServeConfig {
            profile: Some(McpProfile::ReadOnly),
        };
        let mut out: Vec<u8> = Vec::new();
        run(&config, std::io::Cursor::new(input), &mut out).expect("serve");
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains("forma/inspect_tree"), "tools/list: {text}");
        assert!(
            !text.contains("\"dispatch_input\",\"description\""),
            "leaked mutation tool: {text}"
        );
        assert!(
            text.contains("blocked by session profile"),
            "call not blocked: {text}"
        );
    }

    #[test]
    fn sandbox_profile_keeps_full_catalog() {
        let init = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n";
        let list = b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n";
        let mut input: Vec<u8> = Vec::new();
        input.extend_from_slice(init);
        input.extend_from_slice(list);
        let config = McpServeConfig {
            profile: Some(McpProfile::Sandbox),
        };
        let mut out: Vec<u8> = Vec::new();
        run(&config, std::io::Cursor::new(input), &mut out).expect("serve");
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains("dispatch_input"), "catalog: {text}");
    }

    #[test]
    fn empty_stream_exits_cleanly() {
        let mut out: Vec<u8> = Vec::new();
        let code = run(
            &McpServeConfig::default(),
            std::io::Cursor::new(b""),
            &mut out,
        )
        .expect("serve");
        assert_eq!(code, 0);
    }
}
