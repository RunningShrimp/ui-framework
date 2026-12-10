//! `forma mcp serve`:规范命名的 MCP 服务入口(H-M7 M1)。
//!
//! 规范锚点:ai-native §2.4(`--transport stdio|http --profile readonly|sandbox`);
//! 详设 `docs/design/PHASE-7-CLI-MCP-SERVE-M1.md`。M1 仅 stdio;profile 过滤留 M2。

use std::io::{BufRead, Write};

use crate::dev::run_dev;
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

/// 启动 stdio MCP 会话(与 dev --headless --mcp-stdio 同一场景口径)。
pub fn run<R: BufRead, W: Write>(reader: R, writer: W) -> Result<i32, CliError> {
    let code = run_dev(reader, writer)?;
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
        run(std::io::Cursor::new(requests), &mut out).expect("serve");
        let text = String::from_utf8(out).expect("utf8");
        assert!(text.contains("\"id\":1"), "response: {text}");
    }

    #[test]
    fn empty_stream_exits_cleanly() {
        let mut out: Vec<u8> = Vec::new();
        let code = run(std::io::Cursor::new(b""), &mut out).expect("serve");
        assert_eq!(code, 0);
    }
}
