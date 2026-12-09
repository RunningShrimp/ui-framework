//! 呈现管线(壳层 M3):引擎帧 → 像素 → 平台呈现目标。
//!
//! 设计:`docs/design/PHASE-5-SHELL-M3-PRESENT.md`。
//! 规范锚点:core-engine §4.1(P6 GPU/Headless 提交)、§5.2 着色回读契约、
//! 总纲 L85/L213-216(OS 壳层桥接)。
//!
//! 职责边界:本模块只定义**平台后端契约**(`PresentTarget`)与一个无第三方依赖
//! 的内存实现(`MemoryTarget`,供 CI 截图/测试)。真实窗口(Cocoa/Win32/Android/
//! Web Canvas)由宿主侧实现该 trait 把 RGBA8 帧交给平台合成器;壳层不引入平台 SDK。

use forma_kernel::{FormaError, PixelBuffer, Rect};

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

    /// 按脏矩形提交一帧(R-M5):只更新 `damage` 覆盖的区域。
    ///
    /// 默认实现退回整帧 [`PresentTarget::present`];平台后端可覆盖为局部贴图。
    /// 与整帧提交一样,尺寸不符必须拒绝而不是缩放。
    ///
    /// # Errors
    /// 尺寸不匹配;或平台局部拷贝失败。
    fn present_damaged(&mut self, frame: &PixelBuffer, damage: &[Rect]) -> Result<(), FormaError> {
        let _ = damage;
        self.present(frame)
    }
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

    fn present_damaged(&mut self, frame: &PixelBuffer, damage: &[Rect]) -> Result<(), FormaError> {
        if frame.width != u32::from(self.width) || frame.height != u32::from(self.height) {
            return Err(FormaError::CapabilityDenied {
                extension: "shell".to_owned(),
                reason: format!(
                    "呈现目标尺寸 {}x{} 与帧 {}x{} 不一致",
                    self.width, self.height, frame.width, frame.height
                ),
            });
        }
        // 首次提交(无基准帧)必须整帧,否则未覆盖区域会残留空白。
        if damage.is_empty() || self.last.is_none() {
            self.last = Some(frame.clone());
            self.presents += 1;
            return Ok(());
        }
        let mut last = self.last.take().unwrap_or_else(|| frame.clone());
        let width = usize::try_from(frame.width).unwrap_or(0);
        for rect in damage {
            let x0 = (rect.x.max(0.0) as usize).min(width);
            let y0 = (rect.y.max(0.0) as usize).min(usize::try_from(frame.height).unwrap_or(0));
            let x1 = ((rect.x + rect.width).max(0.0) as usize).min(width);
            let y1 = ((rect.y + rect.height).max(0.0) as usize)
                .min(usize::try_from(frame.height).unwrap_or(0));
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            for y in y0..y1 {
                let start = (y * width + x0) * 4;
                let end = (y * width + x1) * 4;
                last.rgba[start..end].copy_from_slice(&frame.rgba[start..end]);
            }
        }
        self.last = Some(last);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// R-M5:脏区提交只覆盖脏区,其余像素保持上一帧。
    #[test]
    fn damaged_present_updates_only_damage_regions() {
        let mut target = MemoryTarget::new(4, 2);
        let mut v1 = PixelBuffer {
            width: 4,
            height: 2,
            rgba: vec![10u8; 4 * 2 * 4],
        };
        target.present(&v1).unwrap();

        for y in 0..2usize {
            let i = (y * 4 + 3) * 4;
            v1.rgba[i] = 255;
            v1.rgba[i + 1] = 0;
            v1.rgba[i + 2] = 0;
        }
        let damage = [Rect {
            x: 3.0,
            y: 0.0,
            width: 1.0,
            height: 2.0,
        }];
        target.present_damaged(&v1, &damage).unwrap();

        assert_eq!(target.last_frame().unwrap().rgba, v1.rgba);
        assert_eq!(target.presents(), 2);
    }

    /// 无基准帧时的脏区提交必须整帧落盘(否则未覆盖区域残留空白)。
    #[test]
    fn damaged_present_without_base_frame_falls_back_to_full() {
        let mut target = MemoryTarget::new(2, 2);
        let frame = PixelBuffer {
            width: 2,
            height: 2,
            rgba: vec![7u8; 2 * 2 * 4],
        };
        let damage = [Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        }];
        target.present_damaged(&frame, &damage).unwrap();
        assert_eq!(target.last_frame().unwrap().rgba, frame.rgba);
    }
}
