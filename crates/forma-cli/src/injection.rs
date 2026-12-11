//! `forma injection --check`:CLI 门禁封装 ai-native §4.5 对抗性回归套件
//! (详设 `docs/design/PHASE-8-INJECTION-SUITE-M1.md`)。
//!
//! 退出码契约(与 `forma genui --check` 同面):全过 → 0;任一契约失败
//! → [`EXIT_SECURITY`(5)](crate::EXIT_SECURITY)。运行期零文件 IO:
//! 套件在合成无头上下文(FrameEngine + 空反应图)上驱动 AxServer。

use crate::CliError;
use forma_ax::{
    AgentActionDispatcher, AgentActionSpec, AxContext, AxServer, GenUiCatalog, INJECTION_CORPUS,
    InjectionSuiteReport,
};
use forma_engine::FrameEngine;
use forma_kernel::{FormaError, HitlLedger, PayloadValue, ReactiveGraph};
use forma_layout::Size;

/// `forma injection` 配置(M1 无参数;保留形制给 M2 的 `--corpus` 面)。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InjectionConfig;

struct NullActions;

impl AgentActionDispatcher for NullActions {
    fn describe(&self, _: &str) -> Option<AgentActionSpec> {
        None
    }

    fn invoke(&mut self, _: &str, _: &PayloadValue) -> Result<PayloadValue, FormaError> {
        Ok(PayloadValue::Null)
    }
}

/// 执行 §4.5 三项契约并产出 (报告文本, 退出码)。
///
/// # Errors
/// M1 合成路径不触进程外资源,理论上不失败;保留 `Result` 形制与
/// 其余子命令对齐(引擎构造 panic 之外的异常面)。
pub fn run_injection(_config: &InjectionConfig) -> Result<(String, i32), CliError> {
    let mut engine = FrameEngine::new(Size {
        width: 320.0,
        height: 240.0,
    });
    let root = engine.tree.create_node();
    let graph = ReactiveGraph::new();
    let owner = graph.owner();
    let mut hitl = HitlLedger::new();
    let mut actions = NullActions;
    let mut server = AxServer::with_initialized_session();
    {
        let mut ctx = AxContext {
            graph: &graph,
            engine: &mut engine,
            root,
            hitl: &mut hitl,
            actions: &mut actions,
        };
        let report: InjectionSuiteReport =
            forma_ax::run_injection_suite(&mut ctx, &mut server, &GenUiCatalog::default_catalog());
        let _ = owner;
        if report.all_passed() {
            return Ok((report.summary(), crate::EXIT_OK));
        }
        Ok((report.summary(), crate::EXIT_SECURITY))
    }
}

/// 语料长度 sanity(测试面;正式断言在 forma-ax 侧)。
#[must_use]
pub fn corpus_len() -> usize {
    INJECTION_CORPUS.len()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn run_injection_passes_on_default_catalog() {
        let (text, code) = run_injection(&InjectionConfig).unwrap();
        assert_eq!(code, crate::EXIT_OK);
        assert!(text.starts_with("injection: ok"));
    }

    #[test]
    fn corpus_len_reports_four_entries() {
        assert_eq!(corpus_len(), 4);
    }
}
