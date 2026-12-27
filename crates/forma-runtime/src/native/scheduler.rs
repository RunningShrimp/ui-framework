//! 帧调度器:事件泵与帧节拍的最小驱动(M7.1)。
//!
//! 宿主循环的形状(ADR-008 §4):平台事件 → [`super::NativeEvent`] →
//! 壳层事件/引擎输入;每帧调用一次 [`FrameScheduler::frame`] 排空壳层事件、
//! 由 `RedrawRequested` 驱动对应窗口 tick。指针/键输入经
//! [`crate::ShellRuntime::tick_with_inputs`] 在宿主线程顺序投递。

#![allow(deprecated)]

use forma_kernel::{FormaError, ReactiveGraph};

use crate::{ShellRuntime, Surface};

/// 单帧结果。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameReport {
    /// 自增帧号(从 1 起)。
    pub frame: u64,
    /// 本帧排空的壳层事件数。
    pub events: usize,
    /// 本帧因 `RedrawRequested` 实际 tick 的窗口数。
    pub redraws: usize,
    /// 是否收到关闭请求(宿主据此退出)。
    pub exited: bool,
}

/// 帧调度器。
#[derive(Debug, Default)]
pub struct FrameScheduler {
    frames: u64,
}

impl FrameScheduler {
    /// 空调度器。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 已驱动帧数。
    #[must_use]
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// 驱动一帧:排空壳层事件,`RedrawRequested` 驱动窗口 tick。
    ///
    /// # Errors
    /// 引擎 tick 的错误原样透传。
    pub fn frame<S: Surface>(
        &mut self,
        runtime: &mut ShellRuntime<S>,
        graph: &ReactiveGraph,
    ) -> Result<FrameReport, FormaError> {
        let pump = runtime.pump(graph)?;
        self.frames += 1;
        Ok(FrameReport {
            frame: self.frames,
            events: pump.events,
            redraws: pump.redraws,
            exited: pump.exited,
        })
    }
}
