//! Web 环境信号纯映射(E-M12x)。
//!
//! 把一组媒体查询快照(`matchMedia` 结果)映射为内核
//! [`forma_kernel::EnvironmentSignal`] 上行信号。规范锚点:`core-engine §3.5`
//! AdaptiveEnvironment 四轴 + `ai-native §5.2` 上行通道;平台对位参考
//! macOS 实装(交接账本 E-M12l)。
//!
//! 边界纪律:本模块是纯函数,不触 DOM、无 wasm 门控(宿主可测);
//! 浏览器侧监听与变化去重属 `web_surface`(非目标,见详设 §4)。
#![allow(clippy::module_name_repetitions)]

use forma_kernel::{ContrastMode, EnvironmentSignal};

/// 一组媒体查询结果的快照(纯数据,对位 `prefers-*` 系列)。
///
/// 字段缺省语义与内核 [`AdaptiveEnvironment`](forma_kernel::AdaptiveEnvironment)
/// 的默认轴一致:`text_scale = 1.0`、标准对比、动效不减少。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaQueries {
    /// `prefers-reduced-motion` 命中。
    pub reduced_motion: bool,
    /// `forced-colors: active` 命中(系统接管配色,强裁决)。
    pub forced_colors: bool,
    /// `prefers-contrast: more` 命中(弱于 forced-colors)。
    pub high_contrast: bool,
    /// 根字号缩放倍率(缺省 1.0;浏览器无系统级字号轴,取根 em 比)。
    pub text_scale: f32,
}

impl MediaQueries {
    /// 从三个布尔开关构造快照(text_scale 缺省 1.0)。
    pub fn new(reduced_motion: bool, forced_colors: bool, high_contrast: bool) -> Self {
        Self {
            reduced_motion,
            forced_colors,
            high_contrast,
            text_scale: 1.0,
        }
    }

    /// 链式覆盖根字号缩放倍率。
    pub fn with_text_scale(mut self, text_scale: f32) -> Self {
        self.text_scale = text_scale;
        self
    }
}

/// 把媒体查询快照映射为内核环境信号。
///
/// 口径(详设 §2):
/// - 标准态(全关、缩放 1.0)产**空表**——标准态不占上行事件带宽;
/// - `forced_colors` 吞掉 `high_contrast`(强裁决语义);
/// - 不产 `GlassOpacityChanged`(浏览器无玻璃材质轴,宁缺勿错)。
pub fn signals_from(mq: &MediaQueries) -> Vec<EnvironmentSignal> {
    let mut out = Vec::new();
    if mq.reduced_motion {
        out.push(EnvironmentSignal::ReducedMotionChanged(true));
    }
    if mq.forced_colors {
        out.push(EnvironmentSignal::ContrastModeChanged(
            ContrastMode::ForcedColors,
        ));
    } else if mq.high_contrast {
        out.push(EnvironmentSignal::ContrastModeChanged(ContrastMode::High));
    }
    if mq.text_scale != 1.0 {
        out.push(EnvironmentSignal::TextScaleChanged(mq.text_scale));
    }
    out
}

/// 环境信号监听器(E-M12y):对拍间去重,只上报变化轴。
///
/// 与 macOS 实装(E-M12l `diff_snapshot`)同口径:首拍对齐现状(非标准态
/// 才产信号),之后仅变化的轴进入上行通道。纯数据,无 wasm 门控,宿主可测。
#[derive(Debug, Default)]
pub struct EnvSignalMonitor {
    last: Option<MediaQueries>,
}

/// 对比轴的有效裁决(E-M12x 口径):forced 强裁决吞掉 high 弱轴。
fn effective_contrast(mq: &MediaQueries) -> ContrastMode {
    if mq.forced_colors {
        ContrastMode::ForcedColors
    } else if mq.high_contrast {
        ContrastMode::High
    } else {
        ContrastMode::Standard
    }
}

impl EnvSignalMonitor {
    /// 喂入当前媒体查询快照,返回相对上一拍的增量信号。
    pub fn poll(&mut self, current: MediaQueries) -> Vec<EnvironmentSignal> {
        let Some(last) = self.last else {
            self.last = Some(current);
            // 首拍 = 对齐系统现状:标准态空表,不占带宽。
            return signals_from(&current);
        };
        let mut out = Vec::new();
        if current.reduced_motion != last.reduced_motion {
            out.push(EnvironmentSignal::ReducedMotionChanged(
                current.reduced_motion,
            ));
        }
        if effective_contrast(&current) != effective_contrast(&last) {
            out.push(EnvironmentSignal::ContrastModeChanged(effective_contrast(
                &current,
            )));
        }
        if (current.text_scale - last.text_scale).abs() > f32::EPSILON {
            out.push(EnvironmentSignal::TextScaleChanged(current.text_scale));
        }
        self.last = Some(current);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_off_snapshot_produces_no_signals() {
        // 标准态不占带宽:全关快照映射为空表。
        let mq = MediaQueries::new(false, false, false);
        assert!(signals_from(&mq).is_empty());
    }

    #[test]
    fn reduced_motion_only_maps_to_motion_signal() {
        let mq = MediaQueries::new(true, false, false);
        let signals = signals_from(&mq);
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0], EnvironmentSignal::ReducedMotionChanged(true));
    }

    #[test]
    fn forced_colors_swallows_high_contrast() {
        // 强裁决吞弱信号:两者同开只发 ForcedColors。
        let mq = MediaQueries::new(false, true, true);
        let signals = signals_from(&mq);
        assert_eq!(signals.len(), 1);
        assert_eq!(
            signals[0],
            EnvironmentSignal::ContrastModeChanged(ContrastMode::ForcedColors)
        );
    }

    #[test]
    fn high_contrast_alone_maps_to_high_mode() {
        let mq = MediaQueries::new(false, false, true);
        let signals = signals_from(&mq);
        assert_eq!(signals.len(), 1);
        assert_eq!(
            signals[0],
            EnvironmentSignal::ContrastModeChanged(ContrastMode::High)
        );
    }

    #[test]
    fn text_scale_deviation_maps_to_scale_signal() {
        let mq = MediaQueries::new(false, false, false).with_text_scale(1.25);
        let signals = signals_from(&mq);
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0], EnvironmentSignal::TextScaleChanged(1.25));
        // 缺省 1.0 不发。
        assert!(signals_from(&MediaQueries::new(false, false, false)).is_empty());
    }
    #[test]
    fn first_poll_reports_non_standard_axes() {
        let mut monitor = EnvSignalMonitor::default();
        assert!(
            monitor
                .poll(MediaQueries::new(false, false, false))
                .is_empty()
        );
        let mut monitor = EnvSignalMonitor::default();
        let first = monitor.poll(MediaQueries::new(true, true, false).with_text_scale(1.5));
        assert_eq!(first.len(), 3);
    }

    #[test]
    fn unchanged_poll_emits_nothing() {
        let mut monitor = EnvSignalMonitor::default();
        let mq = MediaQueries::new(true, false, true);
        let _ = monitor.poll(mq);
        assert!(monitor.poll(mq).is_empty());
        assert!(monitor.poll(mq).is_empty());
    }

    #[test]
    fn forced_active_swallows_high_contrast_flip() {
        let mut monitor = EnvSignalMonitor::default();
        let forced = MediaQueries::new(false, true, false);
        let _ = monitor.poll(forced);
        // forced 恒真时 high 抖动不产信号(有效对比未变)。
        assert!(
            monitor
                .poll(MediaQueries::new(false, true, true))
                .is_empty()
        );
        // forced 撤销回落 Standard:产一条裁决变化。
        let back = monitor.poll(MediaQueries::new(false, false, false));
        assert_eq!(
            back,
            vec![EnvironmentSignal::ContrastModeChanged(
                ContrastMode::Standard
            )]
        );
    }

    #[test]
    fn text_scale_change_reports_only_that_axis() {
        let mut monitor = EnvSignalMonitor::default();
        let _ = monitor.poll(MediaQueries::new(false, false, false));
        let only = monitor.poll(MediaQueries::new(false, false, false).with_text_scale(1.25));
        assert_eq!(only, vec![EnvironmentSignal::TextScaleChanged(1.25)]);
    }
}
