//! FormaUI 壳层 · Web 平台适配(L1)。
//!
//! 本 crate 是 [`forma_runtime::PresentTarget`] 的**唯一 Web 实现**:把引擎光栅化产出的
//! RGBA8 帧提交到 `<canvas>` 的 2D 上下文(规范锚点:core-engine §4.1 P6、§5.2 着色回读;
//! 总纲 L213-216)。
//!
//! 边界纪律:
//! - 只做「像素 → 画布」的拷贝,不布局、不缩放(缩放属 DLP/自适应层)。
//! - 平台栈(wasm-bindgen/web-sys)只在 `wasm32` 目标编译;宿主构建保持零平台依赖。
//! - 纯尺寸逻辑([`backing_size`])与平台无关,宿主侧也可测试。
#![deny(missing_docs)]
#![deny(unsafe_code)]

pub mod aria_mirror;
pub mod fuic_host;
pub mod mapping;

#[cfg(target_arch = "wasm32")]
pub mod canvas;

#[cfg(target_arch = "wasm32")]
pub mod web_surface;

#[cfg(target_arch = "wasm32")]
pub use canvas::CanvasTarget;

#[cfg(target_arch = "wasm32")]
pub use fuic_host::{drain_events_v2, init_fuic_web_host, submit_fuic_v2, tick_fuic_web_host};

#[cfg(target_arch = "wasm32")]
pub use web_surface::WebSurface;

pub use aria_mirror::{AriaMirrorNode, build_aria_mirror, role_to_aria};
pub use fuic_host::FuicWebHost;

/// 由逻辑窗口尺寸与 `devicePixelRatio` 计算画布后备像素尺寸。
///
/// - `dpr` 收敛到 `[1.0, 4.0]`(低于 1 无意义,高于 4 只烧内存);
/// - 每边至少 1 像素;
/// - 四舍五入到整数像素(避免半像素模糊)。
///
/// 规范锚点:core-engine §5.2(P6 提交的尺寸单位是**设备像素**);总纲自适应层负责
/// 把逻辑尺寸换算到设备像素,壳层只消费结果。
pub fn backing_size(
    logical_width: f32,
    logical_height: f32,
    device_pixel_ratio: f64,
) -> (u32, u32) {
    let dpr = device_pixel_ratio.clamp(1.0, 4.0);
    let scale = |v: f32| -> u32 {
        let px = (v.max(0.0) as f64 * dpr).round();
        if px < 1.0 {
            1
        } else {
            px.min(u32::MAX as f64) as u32
        }
    };
    (scale(logical_width), scale(logical_height))
}

#[cfg(test)]
mod tests {
    use super::backing_size;

    #[test]
    fn backing_size_scales_by_device_pixel_ratio() {
        assert_eq!(backing_size(480.0, 320.0, 2.0), (960, 640));
    }

    #[test]
    fn backing_size_clamps_ratio_to_valid_range() {
        assert_eq!(backing_size(480.0, 320.0, 0.25), (480, 320), "dpr < 1 → 1x");
        assert_eq!(backing_size(10.0, 10.0, 10.0), (40, 40), "dpr > 4 → 4x");
    }

    #[test]
    fn backing_size_never_returns_zero() {
        assert_eq!(backing_size(0.0, -5.0, 1.0), (1, 1));
    }
}
