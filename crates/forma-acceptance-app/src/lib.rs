//! FormaUI 验收应用(变更审批与故障处置工作台)E9-M1 无头核心。
//!
//! 出处:验收计划 §3 P0 功能表;阶段三准备项(计划 §8.2)。本 crate 是
//! 「同一份业务源码」的载体:全部逻辑零平台分支,8 端经各自壳层宿主
//! 复用(model/workbench/actions/headless 均为纯框架 API 组合)。
//!
//! 验证级别:M1 = 无头行为测试(VirtualClock + CPU 渲染);F9–F12 的
//! 运行级验证属阶段四,见 docs/design/PHASE-11-ACCEPTANCE-APP-E9-M1.md。

pub mod actions;
pub mod adaptive;
pub mod agent_panel;
pub mod editor;
pub mod headless;
pub mod keyboard;
pub mod model;
pub mod workbench;
