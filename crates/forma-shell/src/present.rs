//! 呈现管线(壳层 M3):引擎帧 → 像素 → 平台呈现目标。
//!
//! 设计:`docs/design/PHASE-5-SHELL-M3-PRESENT.md`。
//! 规范锚点:core-engine §4.1(P6 GPU/Headless 提交)、§5.2 着色回读契约、
//! 总纲 L85/L213-216(OS 壳层桥接)。
//!
//! 职责边界:本模块只定义**平台后端契约**(`PresentTarget`)与一个无第三方依赖
//! 的内存实现(`MemoryTarget`,供 CI 截图/测试)。真实窗口(Cocoa/Win32/Android/
//! Web Canvas)由宿主侧实现该 trait 把 RGBA8 帧交给平台合成器;壳层不引入平台 SDK。

use forma_kernel::{FormaError, PixelBuffer};

/// 呈现目标:接收整帧 RGBA8 像素(行主序、未预乘、左上原点)。
///
/// 真实后端实现要点(契约):
/// - `size` 返回**设备像素**尺寸;与引擎视口不一致时 `present` 应拒绝而非缩放。
/// - `present` 必须是纯拷贝(不修改帧),允许在任意线程调用(调度由宿主决定)。
/// - 每窗一实例;窗口尺寸变化后宿主负责重建目标(或按 `size` 拒绝)。
pub trait PresentTarget {
    /// 目标像素尺寸 `(宽, 高)`(设备像素)。
    fn size(&self) -> (u16, u16);
    /// 提交一帧;尺寸与 [`PresentTarget::size`] 不一致时报
    /// [`FormaError::CapabilityDenied`]。
    ///
    /// # Errors
    /// 尺寸不匹配或平台拷贝失败(由实现者决定错误)。
    fn present(&mut self, frame: &PixelBuffer) -> Result<(), FormaError>;
}

/// 内存呈现目标(CI 断言/截图;保存最近一帧与提交计数)。
#[derive(Debug, Default)]
pub struct MemoryTarget {
    width: u16,
    height: u16,
    last: Option<PixelBuffer>,
    presents: u64,
}

impl MemoryTarget {
    /// 以像素尺寸构造空目标(尚无帧)。
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            width,
            height,
            last: None,
            presents: 0,
        }
    }

    /// 最近提交的一帧(未提交时为 `None`)。
    #[must_use]
    pub fn last_frame(&self) -> Option<&PixelBuffer> {
        self.last.as_ref()
    }

    /// 累计提交帧数。
    #[must_use]
    pub fn presents(&self) -> u64 {
        self.presents
    }
}

impl PresentTarget for MemoryTarget {
    fn size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    fn present(&mut self, frame: &PixelBuffer) -> Result<(), FormaError> {
        if frame.width != u32::from(self.width) || frame.height != u32::from(self.height) {
            return Err(FormaError::CapabilityDenied {
                extension: "shell".to_owned(),
                reason: format!(
                    "呈现目标尺寸 {}x{} 与帧 {}x{} 不一致",
                    self.width, self.height, frame.width, frame.height
                ),
            });
        }
        self.last = Some(frame.clone());
        self.presents += 1;
        Ok(())
    }
}

/// 一次呈现的统计结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresentReport {
    /// 被呈现的窗口。
    pub window: crate::surface::WindowId,
    /// 帧宽(设备像素)。
    pub width: u16,
    /// 帧高(设备像素)。
    pub height: u16,
}
