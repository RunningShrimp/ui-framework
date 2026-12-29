//! `Forma-Inspect`: self-inspectable MCP server and AI agent desktop debugger (`SPEC-V3-05-R1`).
//!
//! Architecture boundaries:
//! - Placed in `apps/forma-inspect/` outside `crates/` (keeps 11 core crates intact per ADR-018).
//! - Zero `unsafe`, zero `unwrap`/`expect` in non-test code, zero returned `<'a>` lifetimes.
//! - Reuses `forma-rust-dsl`, `forma-syntax`, `recipes/ai-chat-stream`, and optional `forma-ax`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod client;
pub mod domain;
#[cfg(feature = "mcp")]
pub mod self_ax;
pub mod ui;
