//! GPU 渲染后端骨架(ADR-011,`gpu` 特性,默认关闭)。
//!
//! core-engine §6.2 降级阶梯 Level 0/1 的执行体:wgpu surface + vello 场景
//! 渲染。M0 只落「阶梯层级 → 后端类型」的纯映射与就绪探针;设备创建(M1)、
//! 场景接线(M2)、EI-02 采样闭环(M3)按 ADR-011 里程碑推进。
//!
//! 红线对齐:无 `unsafe`(wgpu 安全封装);错误统一 `FormaError`;依赖仅在
//! `gpu` 特性下编译,默认特性零感知。

use forma_kernel::{BackendKind, FormaError};

/// 把阶梯层级映射为内核后端类型(extension.rs `BackendKind`,ADR-011 §决策 3)。
///
/// Level 0(合成器背景可控)与 Level 1(wgpu 直绘)→ `WgpuGpu`;
/// Level 2/3 属 CPU 管线(vello_cpu),GPU 执行体不接管,返回
/// `CapabilityDenied`(extension="render-gpu")供诊断,不 panic、不静默降级。
pub fn backend_kind_for_level(level: u8) -> Result<BackendKind, FormaError> {
    match level {
        0 | 1 => Ok(BackendKind::WgpuGpu),
        _ => Err(FormaError::CapabilityDenied {
            extension: String::from("render-gpu"),
            reason: format!("render level {level} belongs to the vello_cpu pipeline"),
        }),
    }
}

/// GPU 后端就绪探针(M1):枚举主后端(Metal/Vulkan/GL)适配器,
/// 有可用适配器才报告就绪——CI 无 GPU 环境如实返回 false,
/// 阶梯决策(`ladder::decide`)据此落 Level 2,不 panic、不误报。
#[must_use]
pub fn gpu_available() -> bool {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
    !instance
        .enumerate_adapters(wgpu::Backends::PRIMARY)
        .is_empty()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{backend_kind_for_level, gpu_available};
    use forma_kernel::{BackendKind, FormaError};

    #[test]
    fn level_zero_and_one_map_to_wgpu_backend() {
        assert_eq!(backend_kind_for_level(0).unwrap(), BackendKind::WgpuGpu);
        assert_eq!(backend_kind_for_level(1).unwrap(), BackendKind::WgpuGpu);
    }

    #[test]
    fn cpu_levels_reject_gpu_execution_body() {
        for level in [2_u8, 3] {
            match backend_kind_for_level(level) {
                Err(FormaError::CapabilityDenied { extension, .. }) => {
                    assert_eq!(extension, "render-gpu");
                }
                other => panic!("level {level} should be denied, got {other:?}"),
            }
        }
    }

    #[test]
    fn m1_probe_reports_truth_per_environment() {
        // 探测必须不 panic 且结果即真相:mac 门禁机必有 Metal(必 true);
        // Linux CI 容器可能无 GPU(false 合法),不做双向断言。
        let ready = gpu_available();
        #[cfg(target_os = "macos")]
        assert!(ready, "macOS gate machine must expose a Metal adapter");
        #[cfg(not(target_os = "macos"))]
        let _ = ready;
    }
}
