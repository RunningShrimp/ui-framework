//! 原生壳层安全层(L1,M7.1):平台事件 → 壳层/引擎事件的安全翻译与帧调度。
//!
//! 分层(ADR-008):`forma-shell-native` 本体不含任何平台调用与 `unsafe`;
//! M7.2 的 Cocoa/Windows 后端作为独立 crate 消费本层,`unsafe` 只允许出现在
//! 平台 FFI 模块。这样 CI 与 Linux 交叉验证始终覆盖「事件 → 帧」的逻辑面,
//! 平台差异收敛到后端 crate。
//!
//! # 组成
//! - [`translate`]:平台事件 [`NativeEvent`] → 壳层事件/引擎输入(纯函数);
//! - [`scheduler`]:帧调度器 [`FrameScheduler`](事件泵 + 帧节拍);
//! - [`fake`]:脚本化事件源 [`FakeEventLoop`],在无窗口环境驱动同一条路径。
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
#![allow(clippy::module_name_repetitions)]

pub mod fake;
pub mod scheduler;
pub mod translate;

pub use fake::{FakeEventLoop, ScriptReport, ScriptStep, run_script};
pub use scheduler::{FrameReport, FrameScheduler};
pub use translate::{NativeEvent, NativeKey, event_id, input_event, shell_event, window_spec};
