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

/// 一次呈现的决策。
#[derive(Debug, Clone, PartialEq)]
pub enum PresentDecision {
    /// 无变化(脏区为空且此前已呈现):不必上屏。
    Skip,
    /// 整帧上屏(首帧/尺寸变化/脏区过大)。
    Full,
    /// 只提交这些脏区。
    Partial(Vec<Rect>),
}

/// 呈现调度统计(遥测/测试)。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PresentStats {
    /// 实际上屏次数(整帧 + 局部)。
    pub frames: u64,
    /// 整帧次数。
    pub full: u64,
    /// 局部次数。
    pub partial: u64,
    /// 被跳过次数(静态帧)。
    pub skipped: u64,
}

/// 局部提交的脏块上限;超过即整帧(平台局部贴图成本不再划算)。
pub const MAX_PARTIAL_RECTS: usize = 8;
/// 脏区面积占视口比例达到该值即整帧。
const FULL_FRAME_RATIO: f64 = 0.6;

/// 呈现规划器(R-M6):把「是否上屏、整帧还是脏区」收敛为一条可测策略。
///
/// 规则:
/// Scrim 决策(EI02-LOOP-M1):是否需要给文本底衬注入遮罩及强度。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ScrimDecision {
    /// `alpha > 0` 即需要遮罩。
    pub apply: bool,
    /// 遮罩不透明度(经 `forma_design::scrim_alpha_from_stats` 决策)。
    pub alpha: f32,
}

/// EI-02 目标背景亮度(运行时策略常量,非规范护栏):按 WCAG 正文 4.5:1
/// 与白字(L≈1.0)反推 `(1.05/4.5) − 0.05 ≈ 0.183`;真实前景亮度参与目标
/// 推导属采样里程碑(M2)。
pub const SCRIM_TARGET_LUMINANCE: f32 = 1.05 / 4.5 - 0.05;

/// EI-02 遮罩合成:把 `alpha` 不透明度的纯黑遮罩按 alpha 混合叠到帧上
/// (规范 §6.2 "scrim 32% 不透明黑";out = src × (1 − alpha))。alpha ≤ 0
/// 或 ≥ 1 分别按不变/全黑处理,不 panic。
pub fn apply_scrim_overlay(frame: &mut forma_kernel::PixelBuffer, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let keep = 1.0 - alpha.min(1.0);
    if keep <= 0.0 {
        for px in frame.rgba.as_chunks_mut::<4>().0 {
            *px = [0, 0, 0, px[3]];
        }
        return;
    }
    for px in frame.rgba.as_chunks_mut::<4>().0 {
        px[0] = (f32::from(px[0]) * keep).round() as u8;
        px[1] = (f32::from(px[1]) * keep).round() as u8;
        px[2] = (f32::from(px[2]) * keep).round() as u8;
    }
}

/// EI-02 闭环:渲染后端区域亮度统计 → scrim 决策(平台 §4 L352 按差额注入)。
///
/// 决策层只做裁决;遮罩的绘制命令注入属 present M2(需 present→scene 通路)。
#[must_use]
pub fn decide_scrim(
    stats: forma_kernel::LuminanceStats,
    target_lc: f32,
    base_alpha: f32,
) -> ScrimDecision {
    let alpha = forma_design::scrim_alpha_from_stats(stats, target_lc, base_alpha);
    // 对比度达标时决策与 base 相同(不加雾),只有「需要抬升」才算 apply:
    // 遮罩注入是增量动作,维持原状不算。
    ScrimDecision {
        apply: alpha > base_alpha.max(0.0),
        alpha,
    }
}

/// 呈现规划器(R-M6):把「是否上屏、整帧还是脏区」收敛为一条可测策略。
///
/// 规则:
/// - 首帧或视口尺寸变化 → 整帧(目标尚无历史像素);
/// - 脏区为空 → 跳过(静态帧不重复上传);
/// - 脏区面积 ≥ 视口 60% 或块数 > [`MAX_PARTIAL_RECTS`] → 整帧;
/// - 其余 → 局部提交原始脏区。
#[derive(Debug, Default)]
pub struct PresentPlanner {
    viewport: Option<(u32, u32)>,
    stats: PresentStats,
}

impl PresentPlanner {
    /// 构造尚未呈现过任何帧的规划器。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 根据视口与脏区决定本次上屏方式,并更新统计。
    ///
    /// `damage` 为上一帧 `TickReport::damage`(可能为空)。
    pub fn decide(&mut self, viewport: (u32, u32), damage: &[Rect]) -> PresentDecision {
        let viewport_changed = self.viewport != Some(viewport);
        self.viewport = Some(viewport);
        if viewport_changed {
            self.stats.frames += 1;
            self.stats.full += 1;
            return PresentDecision::Full;
        }
        if damage.is_empty() {
            self.stats.skipped += 1;
            return PresentDecision::Skip;
        }
        let viewport_area = f64::from(viewport.0) * f64::from(viewport.1);
        let damaged: f64 = damage
            .iter()
            .map(|rect| f64::from(rect.width) * f64::from(rect.height))
            .sum();
        if damage.len() > MAX_PARTIAL_RECTS || damaged >= viewport_area * FULL_FRAME_RATIO {
            self.stats.frames += 1;
            self.stats.full += 1;
            PresentDecision::Full
        } else {
            self.stats.frames += 1;
            self.stats.partial += 1;
            PresentDecision::Partial(damage.to_vec())
        }
    }

    /// 当前统计。
    #[must_use]
    pub fn stats(&self) -> PresentStats {
        self.stats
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

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn planner_first_decide_is_full() {
        let mut planner = PresentPlanner::new();
        assert_eq!(
            planner.decide((100, 100), &[rect(0.0, 0.0, 10.0, 10.0)]),
            PresentDecision::Full
        );
        assert_eq!(planner.stats().full, 1);
    }

    #[test]
    fn planner_skips_when_damage_is_empty_after_first_frame() {
        let mut planner = PresentPlanner::new();
        let _ = planner.decide((100, 100), &[]);
        assert_eq!(planner.decide((100, 100), &[]), PresentDecision::Skip);
        assert_eq!(planner.stats().skipped, 1);
    }

    #[test]
    fn planner_small_change_is_partial_and_keeps_rects() {
        let mut planner = PresentPlanner::new();
        let _ = planner.decide((100, 100), &[]);
        let damage = [rect(10.0, 10.0, 20.0, 20.0)];
        assert_eq!(
            planner.decide((100, 100), &damage),
            PresentDecision::Partial(damage.to_vec())
        );
        assert_eq!(planner.stats().partial, 1);
    }

    #[test]
    fn planner_large_area_is_full() {
        let mut planner = PresentPlanner::new();
        let _ = planner.decide((100, 100), &[]);
        // 80x80 = 64% 视口 ≥ 60%。
        assert_eq!(
            planner.decide((100, 100), &[rect(0.0, 0.0, 80.0, 80.0)]),
            PresentDecision::Full
        );
    }

    #[test]
    fn planner_too_many_rects_is_full() {
        let mut planner = PresentPlanner::new();
        let _ = planner.decide((1000, 1000), &[]);
        let damage: Vec<Rect> = (0..=MAX_PARTIAL_RECTS)
            .map(|i| rect(i as f32, 0.0, 1.0, 1.0))
            .collect();
        assert_eq!(planner.decide((1000, 1000), &damage), PresentDecision::Full);
    }

    #[test]
    fn planner_viewport_change_forces_full() {
        let mut planner = PresentPlanner::new();
        let _ = planner.decide((100, 100), &[]);
        assert_eq!(
            planner.decide((200, 100), &[rect(0.0, 0.0, 1.0, 1.0)]),
            PresentDecision::Full
        );
    }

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

    #[test]
    fn scrim_overlay_darkens_by_alpha_and_preserves_alpha_channel() {
        let mut frame = forma_kernel::PixelBuffer {
            width: 1,
            height: 1,
            rgba: vec![200, 100, 50, 255],
        };
        apply_scrim_overlay(&mut frame, 0.5);
        assert_eq!(frame.rgba, [100, 50, 25, 255]);
        // alpha=0 不动帧。
        let mut same = forma_kernel::PixelBuffer {
            width: 1,
            height: 1,
            rgba: vec![200, 100, 50, 255],
        };
        apply_scrim_overlay(&mut same, 0.0);
        assert_eq!(same.rgba, [200, 100, 50, 255]);
        // alpha=1 全黑,保留 alpha 通道。
        apply_scrim_overlay(&mut frame, 1.0);
        assert_eq!(frame.rgba, [0, 0, 0, 255]);
    }

    #[test]
    fn scrim_target_luminance_matches_wcag_derivation() {
        // 白字(L≈1.0)× 4.5:1 → 背景亮度上限 (1.05/4.5) − 0.05。
        assert!((SCRIM_TARGET_LUMINANCE - (1.05_f32 / 4.5 - 0.05)).abs() < 1e-6);
    }

    #[test]
    fn scrim_decision_applies_only_on_deficit() {
        // 达标:不注入。
        let ok = forma_kernel::LuminanceStats {
            mean: 0.5,
            contrast: 75.0,
        };
        assert!(!decide_scrim(ok, 75.0, 0.15).apply);
        // 差额:按比例注入。
        let weak = forma_kernel::LuminanceStats {
            mean: 0.5,
            contrast: 48.0,
        };
        let d = decide_scrim(weak, 75.0, 0.15);
        assert!(d.apply);
        assert!((d.alpha - forma_design::scrim_alpha_from_stats(weak, 75.0, 0.15)).abs() < 1e-6);
        // 不可测:回上限且必须注入(过保护红线)。
        let dark = forma_kernel::LuminanceStats {
            mean: 0.0,
            contrast: 0.0,
        };
        let u = decide_scrim(dark, 75.0, 0.0);
        assert!(u.apply);
        assert!((u.alpha - forma_design::SCRIM_ALPHA_CEILING).abs() < 1e-6);
    }
}
