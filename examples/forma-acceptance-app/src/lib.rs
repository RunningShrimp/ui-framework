//! FormaUI 验收应用(变更审批与故障处置工作台)E9-M1 无头核心。
//!
//! 出处:验收计划 §3 P0 功能表;`SPEC-01-R4`(DDD 聚合根 + 单一 `RiskPolicy` 真源)。
//! 本 crate 仅保留精简的领域模型(`domain`)、应用治理服务(`actions`)与
//! 呈现层视图模型(`workbench`);无头场景驱动测试已分离至 `tests/`。

pub mod actions;
pub mod domain;
pub mod workbench;
