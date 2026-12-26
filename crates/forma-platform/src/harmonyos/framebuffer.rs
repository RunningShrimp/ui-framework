//! 鸿蒙缓冲按 stride 拷贝与形态能力配置(纯逻辑,全平台可测,`SPEC-04-R2`)。

use forma_kernel::FormaError;
use forma_runtime::PlatformCapabilities;

/// 鸿蒙设备形态(Mobile 手机/折叠屏 vs PC 2in1 自由多窗)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HarmonyFormFactor {
    /// 手机/平板/折叠屏(单主窗 + 安全区)。
    #[default]
    Mobile,
    /// PC / 2in1 桌面(支持自由多窗与键鼠交互)。
    Pc2In1,
}

impl HarmonyFormFactor {
    /// 返回对应形态的真实平台能力位。
    #[must_use]
    pub const fn capabilities(self) -> PlatformCapabilities {
        match self {
            Self::Mobile => {
                PlatformCapabilities::PRESENT_PIXELS.union(PlatformCapabilities::SAFE_AREA)
            }
            Self::Pc2In1 => PlatformCapabilities::PRESENT_PIXELS
                .union(PlatformCapabilities::MULTI_WINDOW)
                .union(PlatformCapabilities::SAFE_AREA),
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
    let row_bytes =
        (src_w as usize)
            .checked_mul(4)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "RGBA 行字节数溢出".to_owned(),
            })?;
    let expected_src =
        row_bytes
            .checked_mul(src_h as usize)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "RGBA 源帧字节数溢出".to_owned(),
            })?;
    if src.len() < expected_src {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "RGBA 源帧过小: 需要 {expected_src} 字节, 实际 {}",
                src.len()
            ),
        });
    }
    if dst_stride_bytes < row_bytes {
        return Err(FormaError::InvalidOperation {
            reason: format!("目标 stride ({dst_stride_bytes}) 小于行字节数 ({row_bytes})"),
        });
    }
    let required_dst = dst_stride_bytes
        .checked_mul(src_h as usize)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "目标缓冲字节数溢出".to_owned(),
        })?;
    if dst.len() < required_dst {
        return Err(FormaError::InvalidOperation {
            reason: format!("目标缓冲过小: 需要 {required_dst} 字节, 实际 {}", dst.len()),
        });
    }
    for y in 0..src_h as usize {
        let src_start = y * row_bytes;
        let dst_start = y * dst_stride_bytes;
        dst[dst_start..dst_start + row_bytes]
            .copy_from_slice(&src[src_start..src_start + row_bytes]);
    }
    Ok(())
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
    fn form_factor_capability_profiles_differ_for_mobile_and_pc() {
        let mobile = HarmonyFormFactor::Mobile.capabilities();
        let pc = HarmonyFormFactor::Pc2In1.capabilities();
        assert!(mobile.contains(PlatformCapabilities::PRESENT_PIXELS));
        assert!(mobile.contains(PlatformCapabilities::SAFE_AREA));
        assert!(!mobile.contains(PlatformCapabilities::MULTI_WINDOW));
        assert!(pc.contains(PlatformCapabilities::PRESENT_PIXELS));
        assert!(pc.contains(PlatformCapabilities::MULTI_WINDOW));
        assert!(pc.contains(PlatformCapabilities::SAFE_AREA));
    }
}
