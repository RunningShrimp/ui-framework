//! 渲染后端契约复用(ADR-005 依赖收口):`RenderBackend` 以内核 §5.2 契约为
//! SSOT,本模块只保留 P4 占位后端 [`NullBackend`](真实 vello_cpu 后端随
//! `crates/forma-render` 落地)。

use forma_kernel::{
    BackendKind, FormaError, FrameStats, LuminanceStats, PixelBuffer, RecordedSceneFrame, Rect,
    RenderBackend, RenderCapabilities,
};

/// 占位后端:只计帧数,验证 P4 相位被调度(详设 §7 测试 7)。
#[derive(Debug, Default)]
pub struct NullBackend {
    /// 已渲染帧数。
    pub frames: u64,
}

impl RenderBackend for NullBackend {
    fn backend_kind(&self) -> BackendKind {
        BackendKind::Custom
    }

    fn capabilities(&self) -> RenderCapabilities {
        RenderCapabilities {
            supports_readback: false,
            max_layers: 0,
        }
    }

    fn submit_frame(&mut self, _frame: &RecordedSceneFrame) -> Result<FrameStats, FormaError> {
        self.frames += 1;
        Ok(FrameStats {
            raster_time_ns: 0,
            draw_calls: 0,
            gpu_time_ns: 0,
        })
    }

    fn readback_rgba(&mut self, _region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
        Err(FormaError::CapabilityDenied {
            extension: "render".into(),
            reason: "null backend has no raster surface".into(),
        })
    }

    fn sample_luminance_stats(&self, _region: Rect) -> Option<LuminanceStats> {
        None
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    // 详设 §7-7:P4 每帧调用一次,计数器单调递增。
    #[test]
    fn null_backend_counts_frames() {
        let mut backend = NullBackend::default();
        let scene = RecordedSceneFrame {
            frame_index: 0,
            items: Vec::new(),
        };
        backend.submit_frame(&scene).unwrap();
        backend.submit_frame(&scene).unwrap();
        assert_eq!(backend.frames, 2);
    }

    #[test]
    fn null_backend_readback_is_capability_denied() {
        let mut backend = NullBackend::default();
        assert!(matches!(
            backend.readback_rgba(None),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
}
