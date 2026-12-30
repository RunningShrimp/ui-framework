//! 原生壳层安全层(L1,M7.1):平台事件 → 壳层/引擎事件的安全翻译与帧调度。
//!
//! 分层(ADR-008/ADR-018):`forma_shell::native` 本体不含任何平台调用与 `unsafe`;
//! 平台后端作为独立 crate 消费本模块,`unsafe` 只允许出现在平台 FFI 模块。
//! 这样 CI 与 Linux 交叉验证始终覆盖「事件 → 帧」的逻辑面,平台差异收敛到后端。
//!
//! # 组成
//! - [`translate`]:平台事件 [`NativeEvent`] → 壳层事件/引擎输入(纯函数)。

#![allow(clippy::module_name_repetitions)]

pub mod translate;

pub use translate::{
    NativeEvent, NativeKey, event_id, extended_input_event, input_event, shell_event, window_spec,
};
