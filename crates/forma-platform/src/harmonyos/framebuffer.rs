//! 鸿蒙缓冲按 stride 拷贝与形态能力配置(纯逻辑,全平台可测,`SPEC-04-R2`)。

use forma_kernel::FormaError;
use forma_runtime::PlatformCapabilities;

/// 鸿蒙设备形态(Mobile 手机/折叠屏 vs PC 2in1)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HarmonyFormFactor {
    /// 手机/平板/折叠屏(单主窗)。
    #[default]
    Mobile,
    /// PC / 2in1 桌面(当前实现仅上报真实可用的像素呈现能力)。
    Pc2In1,
}

impl HarmonyFormFactor {
    /// 返回对应形态的真实平台能力位。
    #[must_use]
    pub const fn capabilities(self) -> PlatformCapabilities {
        match self {
            Self::Mobile | Self::Pc2In1 => PlatformCapabilities::PRESENT_PIXELS,
        }
    }
}

/// 按目标行跨距(`dst_stride_bytes`)将紧凑 RGBA8 源帧逐行拷贝至目标映射缓冲。
///
/// # Errors
/// 源尺寸/长度非法、`dst_stride_bytes < src_w * 4` 或目标缓冲容量不足时返回
/// [`FormaError::InvalidOperation`]。
pub fn copy_rgba_rows_by_stride(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst: &mut [u8],
    dst_stride_bytes: usize,
) -> Result<(), FormaError> {
    crate::common::blit::copy_rgba_rows(src, src_w, src_h, dst, dst_stride_bytes)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn harmonyos_stride_copy_writes_expected_pixels() {
        // 2x2 源帧(row_bytes = 8), 目标 stride = 12(尾部 4 字节填充保留不动)。
        let src = [
            10, 20, 30, 255, 40, 50, 60, 255, // row 0
            70, 80, 90, 255, 100, 110, 120, 255, // row 1
        ];
        let mut dst = vec![0xAAu8; 2 * 12];
        copy_rgba_rows_by_stride(&src, 2, 2, &mut dst, 12).unwrap();

        assert_eq!(&dst[0..8], &src[0..8]);
        assert_eq!(&dst[8..12], &[0xAA, 0xAA, 0xAA, 0xAA]);
        assert_eq!(&dst[12..20], &src[8..16]);
        assert_eq!(&dst[20..24], &[0xAA, 0xAA, 0xAA, 0xAA]);

        // stride < row_bytes 必须拒绝。
        assert!(copy_rgba_rows_by_stride(&src, 2, 2, &mut dst, 4).is_err());
        // dst 太小必须拒绝。
        let mut tiny = vec![0u8; 10];
        assert!(copy_rgba_rows_by_stride(&src, 2, 2, &mut tiny, 12).is_err());
    }

    #[test]
    fn form_factor_capabilities_report_only_supported_bits() {
        let mobile = HarmonyFormFactor::Mobile.capabilities();
        let pc = HarmonyFormFactor::Pc2In1.capabilities();
        assert_eq!(mobile, PlatformCapabilities::PRESENT_PIXELS);
        assert_eq!(pc, PlatformCapabilities::PRESENT_PIXELS);
        assert!(!mobile.contains(PlatformCapabilities::SAFE_AREA));
        assert!(!mobile.contains(PlatformCapabilities::MULTI_WINDOW));
        assert!(!pc.contains(PlatformCapabilities::SAFE_AREA));
        assert!(!pc.contains(PlatformCapabilities::MULTI_WINDOW));
    }
}
