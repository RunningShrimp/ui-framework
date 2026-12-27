//! 跨平台像素跨距、脏区裁剪与行拷贝校验工具(零 `unsafe`)。
//!
//! 统一保持 Wave R0 的安全不变量:
//! - 全路径使用 `checked_mul` / `checked_add`,拒绝整数溢出;
//! - 裸指针写入目标的容量上限受 `isize::MAX` 约束;
//! - 严格检查源缓冲与目标缓冲长度以及 `stride_bytes >= row_bytes`。

use forma_kernel::{FormaError, Rect};

/// 已通过溢出、`isize::MAX` 与源/目标容量校验的 4bpp 行拷贝范围。
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios", test)),
    allow(dead_code)
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BlitSpan {
    /// 单行有效像素字节数(`width * 4`)。
    pub(crate) row_bytes: usize,
    /// 目标缓冲单行字节跨距(`>= row_bytes`)。
    pub(crate) stride_bytes: usize,
    /// 裁剪后的起始行(含)。
    pub(crate) copy_y0: usize,
    /// 裁剪后的结束行(不含)。
    pub(crate) copy_y1: usize,
}

impl BlitSpan {
    /// 计算第 `y` 行的 `(src_start, src_end, dst_offset)`,全部使用checked算术。
    ///
    /// # Errors
    /// 行偏移或长度溢出、或超出 `src_len` 时返回 [`FormaError::InvalidOperation`]。
    #[cfg_attr(
        not(any(target_os = "android", target_os = "ios", test)),
        allow(dead_code)
    )]
    pub(crate) fn row_offsets(
        self,
        label: &str,
        y: usize,
        src_len: usize,
    ) -> Result<(usize, usize, usize), FormaError> {
        let src_start = y
            .checked_mul(self.row_bytes)
            .ok_or_else(|| invalid_op(format!("{label} blit source_start 溢出")))?;
        let src_end = src_start
            .checked_add(self.row_bytes)
            .ok_or_else(|| invalid_op(format!("{label} blit source_end 溢出")))?;
        if src_end > src_len {
            return Err(invalid_op(format!(
                "{label} blit 源缓冲越界({src_len} < {src_end})"
            )));
        }
        let dst_offset = y
            .checked_mul(self.stride_bytes)
            .ok_or_else(|| invalid_op(format!("{label} blit dst_offset 溢出")))?;
        let _ = dst_offset
            .checked_add(self.row_bytes)
            .ok_or_else(|| invalid_op(format!("{label} blit dst_end 溢出")))?;
        Ok((src_start, src_end, dst_offset))
    }
}

/// 校验 4bpp 逐行 blit 的几何、stride、行区间、`isize::MAX` 容量与源缓冲长度。
///
/// # Errors
/// 任一尺寸非法、溢出、超出 `isize::MAX` 或缓冲不足时返回 [`FormaError::InvalidOperation`]。
#[cfg_attr(
    not(any(target_os = "android", target_os = "ios", test)),
    allow(dead_code)
)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn checked_blit_span(
    label: &str,
    width: u32,
    height: u32,
    stride_bytes: usize,
    buf_height: usize,
    y0: usize,
    y1: usize,
    src_len: usize,
) -> Result<BlitSpan, FormaError> {
    let width_usize = usize::try_from(width)
        .map_err(|_| invalid_op(format!("{label} blit width 溢出({width})")))?;
    let height_usize = usize::try_from(height)
        .map_err(|_| invalid_op(format!("{label} blit height 溢出({height})")))?;
    let row_bytes = width_usize
        .checked_mul(4)
        .ok_or_else(|| invalid_op(format!("{label} blit row_bytes 溢出")))?;
    if stride_bytes < row_bytes {
        return Err(invalid_op(format!(
            "{label} 缓冲 stride_bytes({stride_bytes}) < row_bytes({row_bytes})"
        )));
    }
    let capacity = stride_bytes
        .checked_mul(buf_height)
        .ok_or_else(|| invalid_op(format!("{label} 缓冲容量计算溢出")))?;
    // 裸指针 `target.add(dst_offset)` 要求总跨度不超过 `isize::MAX`。
    if capacity > isize::MAX as usize {
        return Err(invalid_op(format!(
            "{label} 缓冲容量超出 isize::MAX({capacity})"
        )));
    }
    let copy_y0 = y0.min(height_usize);
    let copy_y1 = y1.min(height_usize);
    if copy_y1 < copy_y0 {
        return Err(invalid_op(format!(
            "{label} blit 行区间非法({copy_y0}..{copy_y1})"
        )));
    }
    if copy_y1 > buf_height {
        return Err(invalid_op(format!(
            "{label} 缓冲 height({buf_height}) < copy_y1({copy_y1})"
        )));
    }
    let required_bytes = copy_y1
        .checked_mul(stride_bytes)
        .ok_or_else(|| invalid_op(format!("{label} 缓冲 required_bytes 溢出")))?;
    if required_bytes > capacity {
        return Err(invalid_op(format!(
            "{label} 缓冲容量不足({capacity} < {required_bytes})"
        )));
    }
    let src_required = copy_y1
        .checked_mul(row_bytes)
        .ok_or_else(|| invalid_op(format!("{label} blit 源缓冲长度计算溢出")))?;
    if src_required > src_len {
        return Err(invalid_op(format!(
            "{label} blit 源缓冲不足({src_len} < {src_required})"
        )));
    }
    Ok(BlitSpan {
        row_bytes,
        stride_bytes,
        copy_y0,
        copy_y1,
    })
}

/// 校验紧凑 4bpp 整帧缓冲长度并返回 `(row_stride, expected_bytes)`。
///
/// # Errors
/// 尺寸为 0、乘积溢出、超出 `isize::MAX` 或切片过短时返回 [`FormaError::InvalidOperation`]。
#[cfg_attr(
    not(any(
        windows,
        all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi")),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn checked_packed_rgba_frame(
    label: &str,
    width: u32,
    height: u32,
    buf_len: usize,
) -> Result<(usize, usize), FormaError> {
    if width == 0 || height == 0 {
        return Err(invalid_op(format!("{label} 帧尺寸非法({width}x{height})")));
    }
    let stride = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| invalid_op(format!("{label} 帧 stride 溢出")))?;
    let expected = stride
        .checked_mul(height as usize)
        .ok_or_else(|| invalid_op(format!("{label} 帧尺寸溢出")))?;
    if expected > isize::MAX as usize {
        return Err(invalid_op(format!(
            "{label} 帧字节数超出 isize::MAX({expected})"
        )));
    }
    if buf_len < expected {
        return Err(invalid_op(format!(
            "{label} 帧缓冲不足({buf_len} < {expected})"
        )));
    }
    Ok((stride, expected))
}

/// 将 RGBA8 源帧逐像素转换为不透明 BGRA8(`a = 0xFF`),复用调用方缓冲。
#[cfg_attr(not(any(windows, target_os = "ios", test)), allow(dead_code))]
pub(crate) fn convert_rgba_to_bgra_opaque(src_rgba: &[u8], dst_bgra: &mut Vec<u8>) {
    let pixels = src_rgba.as_chunks::<4>().0;
    dst_bgra.clear();
    dst_bgra.reserve(pixels.len().saturating_mul(4));
    for px in pixels {
        dst_bgra.extend_from_slice(&[px[2], px[1], px[0], 0xFF]);
    }
}

/// 将 RGBA8 源帧逐像素拷贝为不透明 RGBA8(`a = 0xFF`),复用调用方缓冲。
#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
pub(crate) fn convert_rgba_opaque(src_rgba: &[u8], dst_rgba: &mut Vec<u8>) {
    let pixels = src_rgba.as_chunks::<4>().0;
    dst_rgba.clear();
    dst_rgba.reserve(pixels.len().saturating_mul(4));
    for px in pixels {
        dst_rgba.extend_from_slice(&[px[0], px[1], px[2], 0xFF]);
    }
}

/// 按目标行跨距(`dst_stride_bytes`)将紧凑 RGBA8 源帧逐行拷贝至目标切片。
///
/// # Errors
/// 源尺寸/长度非法、`dst_stride_bytes < src_w * 4` 或目标缓冲容量不足时返回
/// [`FormaError::InvalidOperation`]。
pub(crate) fn copy_rgba_rows(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst: &mut [u8],
    dst_stride_bytes: usize,
) -> Result<(), FormaError> {
    let row_bytes = (src_w as usize)
        .checked_mul(4)
        .ok_or_else(|| invalid_op("RGBA 行字节数溢出".to_owned()))?;
    let expected_src = row_bytes
        .checked_mul(src_h as usize)
        .ok_or_else(|| invalid_op("RGBA 源帧字节数溢出".to_owned()))?;
    if src.len() < expected_src {
        return Err(invalid_op(format!(
            "RGBA 源帧过小: 需要 {expected_src} 字节, 实际 {}",
            src.len()
        )));
    }
    if dst_stride_bytes < row_bytes {
        return Err(invalid_op(format!(
            "目标 stride ({dst_stride_bytes}) 小于行字节数 ({row_bytes})"
        )));
    }
    let required_dst = dst_stride_bytes
        .checked_mul(src_h as usize)
        .ok_or_else(|| invalid_op("目标缓冲字节数溢出".to_owned()))?;
    if dst.len() < required_dst {
        return Err(invalid_op(format!(
            "目标缓冲过小: 需要 {required_dst} 字节, 实际 {}",
            dst.len()
        )));
    }
    for y in 0..src_h as usize {
        let src_start = y * row_bytes;
        let dst_start = y * dst_stride_bytes;
        dst[dst_start..dst_start + row_bytes]
            .copy_from_slice(&src[src_start..src_start + row_bytes]);
    }
    Ok(())
}

/// 将可选脏矩形向外取整并裁剪到 `(0..max_w, 0..max_h)`。
///
/// 非有限值、非正宽高或裁剪后为空矩形时返回 `None`。
#[must_use]
pub(crate) fn clamp_damage_rect(
    region: Option<Rect>,
    max_w: u32,
    max_h: u32,
) -> Option<(usize, usize, usize, usize)> {
    let mw = max_w as usize;
    let mh = max_h as usize;
    let Some(r) = region else {
        return (mw > 0 && mh > 0).then_some((0, 0, mw, mh));
    };
    if !r.x.is_finite() || !r.y.is_finite() || !r.width.is_finite() || !r.height.is_finite() {
        return None;
    }
    if r.width <= 0.0 || r.height <= 0.0 {
        return None;
    }
    let x0 = (r.x.floor().max(0.0) as usize).min(mw);
    let y0 = (r.y.floor().max(0.0) as usize).min(mh);
    let x1 = ((r.x + r.width).ceil().max(0.0) as usize).min(mw);
    let y1 = ((r.y + r.height).ceil().max(0.0) as usize).min(mh);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

fn invalid_op(reason: String) -> FormaError {
    FormaError::InvalidOperation { reason }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn checked_blit_span_enforces_stride_height_isize_max_and_src_bounds() {
        // 正常子区间 + stride > row_bytes。
        let span = checked_blit_span("test", 4, 4, 24, 4, 1, 3, 64).unwrap();
        assert_eq!(
            span,
            BlitSpan {
                row_bytes: 16,
                stride_bytes: 24,
                copy_y0: 1,
                copy_y1: 3,
            }
        );
        assert_eq!(span.row_offsets("test", 2, 64).unwrap(), (32, 48, 48));

        // 溢出 / 超 isize::MAX。
        assert!(checked_blit_span("test", u32::MAX, 2, 16, 2, 0, 2, 32).is_err());
        assert!(checked_blit_span("test", 1, 1, isize::MAX as usize, 2, 0, 1, 4).is_err());
        // stride < row_bytes。
        assert!(checked_blit_span("test", 4, 2, 12, 2, 0, 2, 32).is_err());
        // buf_height 不足(含 width=0 边界)。
        assert!(checked_blit_span("test", 4, 4, 16, 2, 0, 4, 64).is_err());
        assert!(checked_blit_span("test", 0, 4, 0, 2, 0, 4, 0).is_err());
        // 区间反转。
        assert!(checked_blit_span("test", 4, 2, 16, 2, 2, 1, 32).is_err());
        // 源缓冲不足。
        assert!(checked_blit_span("test", 4, 2, 16, 2, 0, 2, 31).is_err());
        // row_offsets 越界。
        assert!(span.row_offsets("test", 3, 60).is_err());
    }

    #[test]
    fn checked_packed_rgba_frame_validates_nonzero_overflow_and_len() {
        assert_eq!(checked_packed_rgba_frame("t", 4, 3, 48).unwrap(), (16, 48));
        assert!(checked_packed_rgba_frame("t", 0, 3, 48).is_err());
        assert!(checked_packed_rgba_frame("t", 4, 0, 48).is_err());
        assert!(checked_packed_rgba_frame("t", 4, 3, 47).is_err());
        assert!(checked_packed_rgba_frame("t", u32::MAX, u32::MAX, usize::MAX).is_err());
    }

    #[test]
    fn pixel_converters_force_opaque_alpha_and_swap_rb_when_requested() {
        let src = [10, 20, 30, 40, 50, 60, 70, 80, 99];
        let mut out = vec![1, 2, 3];
        convert_rgba_to_bgra_opaque(&src, &mut out);
        assert_eq!(out, vec![30, 20, 10, 0xFF, 70, 60, 50, 0xFF]);

        convert_rgba_opaque(&src, &mut out);
        assert_eq!(out, vec![10, 20, 30, 0xFF, 50, 60, 70, 0xFF]);
    }

    #[test]
    fn copy_rgba_rows_preserves_padding_and_rejects_short_buffers() {
        let src = [
            1, 2, 3, 4, 5, 6, 7, 8, // row 0
            9, 10, 11, 12, 13, 14, 15, 16, // row 1
        ];
        let mut dst = vec![0xEE; 24];
        copy_rgba_rows(&src, 2, 2, &mut dst, 12).unwrap();
        assert_eq!(&dst[0..8], &src[0..8]);
        assert_eq!(&dst[8..12], &[0xEE; 4]);
        assert_eq!(&dst[12..20], &src[8..16]);
        assert_eq!(&dst[20..24], &[0xEE; 4]);
        assert!(copy_rgba_rows(&src, 2, 2, &mut dst, 4).is_err());
        assert!(copy_rgba_rows(&src[..15], 2, 2, &mut dst, 12).is_err());
        assert!(copy_rgba_rows(&src, 2, 2, &mut dst[..23], 12).is_err());
    }

    #[test]
    fn clamp_damage_rect_handles_none_nonfinite_empty_and_outward_rounding() {
        assert_eq!(clamp_damage_rect(None, 10, 5), Some((0, 0, 10, 5)));
        assert_eq!(clamp_damage_rect(None, 0, 5), None);
        assert_eq!(
            clamp_damage_rect(
                Some(Rect {
                    x: -2.0,
                    y: 1.2,
                    width: 4.5,
                    height: 2.3,
                }),
                10,
                5
            ),
            Some((0, 1, 3, 4))
        );
        assert_eq!(
            clamp_damage_rect(
                Some(Rect {
                    x: f32::NAN,
                    y: 0.0,
                    width: 2.0,
                    height: 2.0,
                }),
                10,
                5
            ),
            None
        );
        assert_eq!(
            clamp_damage_rect(
                Some(Rect {
                    x: 10.0,
                    y: 0.0,
                    width: 2.0,
                    height: 2.0,
                }),
                10,
                5
            ),
            None
        );
        assert_eq!(
            clamp_damage_rect(
                Some(Rect {
                    x: 1.0,
                    y: 1.0,
                    width: 0.0,
                    height: 2.0,
                }),
                10,
                5
            ),
            None
        );
    }
}
