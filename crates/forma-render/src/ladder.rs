//! 渲染硬件四级降级阶梯决策引擎(core-engine §6.2)。
//!
//! M1 范围(详设 PHASE-7-RENDER-LADDER-M1.md §1):只落决策引擎——输入
//! 硬件/环境事实,输出 [`RenderLevel`] 与降级原因;wgpu+Vello GPU 后端
//! (Level 0/1 执行体)属独立大里程碑,落地时直接消费本引擎,阶梯语义
//! 先被测试锁死。

/// 渲染等级(编号对齐 core-engine §6.2)。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RenderLevel {
    /// Level 0:wgpu + Vello GPU + OS 合成器材质 + 120Hz 物理弹簧。
    FullGpu = 0,
    /// Level 1:wgpu + Vello GPU + 预编译轻量磨砂/纯色回退 + 完整 EI-02 护栏。
    VelloGpuFallback = 1,
    /// Level 2:vello_cpu 多线程 SIMD 软光栅(语义与布局 100% 一致,关重模糊)。
    CpuSparseStrips = 2,
    /// Level 3:纯语义高对比实色 + 2px 描边 + 零透明(绝对可读性底线)。
    HighContrastSafe = 3,
}

/// 硬件/环境事实(§6.2 各触发词逐项对应;由壳层与环境采集)。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LadderInputs {
    /// OS 支持合成器材质(Liquid Glass / Mica / Acrylic)。
    pub compositor_materials: bool,
    /// GPU 设备可用。
    pub gpu_available: bool,
    /// GPU Device Lost 且不可恢复。
    pub gpu_device_lost_unrecoverable: bool,
    /// Headless 环境(CI 沙箱 / 无显示器)。
    pub headless: bool,
    /// 显卡驱动过旧。
    pub driver_outdated: bool,
    /// OS Forced Colors 极限无障碍模式。
    pub forced_colors: bool,
    /// 窗口失焦。
    pub unfocused: bool,
    /// 省电模式。
    pub power_saver: bool,
    /// 系统减弱透明度。
    pub reduced_transparency: bool,
}

/// 降级决策:可达等级 + 全部触发原因(可诊断,供 FormaDiagnosticEnvelope)。
#[derive(Debug, Clone, PartialEq)]
pub struct LadderDecision {
    /// 决策出的渲染等级。
    pub level: RenderLevel,
    /// 触发降级的原因(§6.2 措辞;L0 时为空)。
    pub reasons: Vec<&'static str>,
}

/// 按阶梯自上而下核算:先定可达最高级,再收集全部降级原因。
pub fn decide(inputs: &LadderInputs) -> LadderDecision {
    // Level 3 独占触发:OS Forced Colors。
    if inputs.forced_colors {
        return LadderDecision {
            level: RenderLevel::HighContrastSafe,
            reasons: vec!["os forced colors"],
        };
    }
    let mut level = RenderLevel::FullGpu;
    let mut reasons = Vec::new();
    // L0→L1:合成器材质不支持 / 失焦 / 省电 / reduced_transparency。
    let mut gpu_fallback = Vec::new();
    if !inputs.compositor_materials {
        gpu_fallback.push("os compositor materials unsupported");
    }
    if inputs.unfocused {
        gpu_fallback.push("window unfocused");
    }
    if inputs.power_saver {
        gpu_fallback.push("power saver");
    }
    if inputs.reduced_transparency {
        gpu_fallback.push("reduced transparency");
    }
    // L1→L2:Device Lost 不可恢复 / 无 GPU / headless / 极旧驱动。
    if inputs.gpu_device_lost_unrecoverable {
        gpu_fallback.push("gpu device lost unrecoverable");
    }
    if !inputs.gpu_available {
        gpu_fallback.push("no gpu");
    }
    if inputs.headless {
        gpu_fallback.push("headless");
    }
    if inputs.driver_outdated {
        gpu_fallback.push("outdated gpu driver");
    }
    if !gpu_fallback.is_empty() {
        level = RenderLevel::CpuSparseStrips;
        reasons = gpu_fallback;
    }
    // 材质类触发(仅失焦/省电/透明/材质缺失)只降到 L1:有 GPU 可继续 Vello。
    let hardware_ok = inputs.gpu_available
        && !inputs.gpu_device_lost_unrecoverable
        && !inputs.headless
        && !inputs.driver_outdated;
    if hardware_ok && level == RenderLevel::CpuSparseStrips {
        level = RenderLevel::VelloGpuFallback;
    }
    LadderDecision { level, reasons }
}

/// M-9c:GPU Device Lost 不可恢复时重建失败路径消费的固定降级输入
/// (PHASE-8-FRAMELOOP-GUARDS-M1 §2.4):`gpu_device_lost_unrecoverable=true`
/// 的阶梯决策——CPU 阶梯 + 可诊断原因;GPU 窗口执行体重建失败即取此值。
#[must_use]
pub fn device_lost_fallback() -> LadderDecision {
    decide(&LadderInputs {
        gpu_available: true,
        gpu_device_lost_unrecoverable: true,
        ..LadderInputs::default()
    })
}

/// `wgpu::SurfaceError` 自愈裁决(§6.2 末段:Lost/OutOfMemory 自动重建设备)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HealAction {
    /// 重建设备 + 恢复预编译管线缓存 + 标记根节点 `DirtyFlags::PAINT`。
    RebuildDevice,
    /// 非可自愈错误:上报调用方(错误即 Prompt)。
    Report,
}

/// 表面错误类别(壳层把 `wgpu::SurfaceError` 映射进来;render 不依赖 wgpu)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceErrorKind {
    /// Surface Lost。
    Lost,
    /// OutOfMemory。
    OutOfMemory,
    /// 其它不可自愈错误。
    Other,
}

/// 错误 → 自愈动作。
pub fn on_surface_error(kind: SurfaceErrorKind) -> HealAction {
    match kind {
        SurfaceErrorKind::Lost | SurfaceErrorKind::OutOfMemory => HealAction::RebuildDevice,
        SurfaceErrorKind::Other => HealAction::Report,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn full() -> LadderInputs {
        LadderInputs {
            compositor_materials: true,
            gpu_available: true,
            ..LadderInputs::default()
        }
    }

    #[test]
    fn full_stack_stays_at_level_zero() {
        let d = decide(&full());
        assert_eq!(d.level, RenderLevel::FullGpu);
        assert!(d.reasons.is_empty());
    }

    #[test]
    fn lost_compositor_materials_falls_to_level_one() {
        let mut inputs = full();
        inputs.compositor_materials = false;
        inputs.unfocused = true;
        let d = decide(&inputs);
        assert_eq!(d.level, RenderLevel::VelloGpuFallback);
        assert!(d.reasons.contains(&"os compositor materials unsupported"));
        assert!(d.reasons.contains(&"window unfocused"));
    }

    #[test]
    fn headless_without_gpu_lands_on_cpu() {
        let mut inputs = full();
        inputs.gpu_available = false;
        inputs.headless = true;
        let d = decide(&inputs);
        assert_eq!(d.level, RenderLevel::CpuSparseStrips);
        assert!(d.reasons.contains(&"no gpu"));
        assert!(d.reasons.contains(&"headless"));
    }

    #[test]
    fn forced_colors_pins_level_three() {
        let mut inputs = full();
        inputs.forced_colors = true;
        inputs.headless = true;
        let d = decide(&inputs);
        assert_eq!(d.level, RenderLevel::HighContrastSafe);
        assert_eq!(d.reasons, vec!["os forced colors"]);
    }

    #[test]
    fn device_lost_maps_to_rebuild() {
        assert_eq!(
            on_surface_error(SurfaceErrorKind::Lost),
            HealAction::RebuildDevice
        );
        assert_eq!(
            on_surface_error(SurfaceErrorKind::OutOfMemory),
            HealAction::RebuildDevice
        );
        assert_eq!(
            on_surface_error(SurfaceErrorKind::Other),
            HealAction::Report
        );
    }
    // M-9c:重建失败路径消费的固定决策锁定 CPU 阶梯与可诊断原因。
    #[test]
    fn device_lost_fallback_lands_cpu_level_with_reason() {
        let d = device_lost_fallback();
        assert_eq!(d.level, RenderLevel::CpuSparseStrips);
        assert!(d.reasons.contains(&"gpu device lost unrecoverable"));
    }
}
