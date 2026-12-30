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

/// `OH_NativeWindow_*` 成功返回码（对齐 OpenHarmony `external_window.h`）。
#[cfg_attr(
    not(any(all(target_os = "linux", target_env = "ohos"), test)),
    allow(dead_code)
)]
pub(crate) const OH_NATIVE_WINDOW_SUCCESS: i32 = 0;

/// 若窗口与缓冲句柄均非空（地址非零），调用 `abort` 归还缓冲一次（`SPEC-V4-01-R2`）。
///
/// 采用 `usize` 非零守卫而非裸指针，确保全平台无需 `unsafe` 即可编译并单测。
/// 保证原样透传 `(window_addr, buffer_addr)` 给 `abort`。
#[cfg_attr(
    not(any(all(target_os = "linux", target_env = "ohos"), test)),
    allow(dead_code)
)]
pub(crate) fn abort_buffer_if_non_null(
    window_addr: usize,
    buffer_addr: usize,
    abort: impl FnOnce(usize, usize) -> i32,
) -> bool {
    if window_addr == 0 || buffer_addr == 0 {
        return false;
    }
    let _ = abort(window_addr, buffer_addr);
    true
}

/// 提交已签出的 `OH_NativeWindow` 缓冲；若 `flush` 返回非零错误码，则在双非空守卫下
/// 调用 `abort` 恰好一次并保留原始 [`FormaError`]（`SPEC-V4-01-R2`）。
///
/// 若 `window_addr == 0` 或 `buffer_addr == 0`，既不调用 `flush` 也不调用 `abort`。
/// 保证原样透传 `(window_addr, buffer_addr)` 给 `flush` 与 `abort`。
#[cfg_attr(
    not(any(all(target_os = "linux", target_env = "ohos"), test)),
    allow(dead_code)
)]
pub(crate) fn flush_or_abort_buffer(
    window_addr: usize,
    buffer_addr: usize,
    flush: impl FnOnce(usize, usize) -> i32,
    abort: impl FnOnce(usize, usize) -> i32,
) -> Result<(), FormaError> {
    if window_addr == 0 || buffer_addr == 0 {
        return Err(FormaError::InvalidOperation {
            reason: "FlushBuffer 收到空 native_window 或 buffer 句柄".to_owned(),
        });
    }
    let status = flush(window_addr, buffer_addr);
    if status != OH_NATIVE_WINDOW_SUCCESS {
        // Ignore abort's return status so the original FlushBuffer error is preserved verbatim.
        let _ = abort_buffer_if_non_null(window_addr, buffer_addr, abort);
        return Err(FormaError::InvalidOperation {
            reason: format!("FlushBuffer 失败({status})"),
        });
    }
    Ok(())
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

    thread_local! {
        static ABORT_BUFFER_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn reset_abort_buffer_calls() {
        ABORT_BUFFER_CALLS.with(|c| c.set(0));
    }

    fn abort_buffer_calls() -> usize {
        ABORT_BUFFER_CALLS.with(std::cell::Cell::get)
    }

    #[test]
    fn flush_buffer_error_aborts_buffer_exactly_once() {
        // Success path: FlushBuffer == 0 must not invoke AbortBuffer.
        reset_abort_buffer_calls();
        let mut flushed_handles = None;
        let ok = flush_or_abort_buffer(
            0x1000,
            0x2000,
            |win, buf| {
                flushed_handles = Some((win, buf));
                OH_NATIVE_WINDOW_SUCCESS
            },
            |_win, _buf| {
                ABORT_BUFFER_CALLS.with(|c| c.set(c.get() + 1));
                0
            },
        );
        assert_eq!(flushed_handles, Some((0x1000, 0x2000)));
        assert!(ok.is_ok());
        assert_eq!(abort_buffer_calls(), 0);

        // Failure path: FlushBuffer != 0 must invoke AbortBuffer once with exact handles.
        reset_abort_buffer_calls();
        let mut flushed_handles = None;
        let mut aborted_handles = None;
        let err = flush_or_abort_buffer(
            0x1000,
            0x2000,
            |win, buf| {
                flushed_handles = Some((win, buf));
                -5
            },
            |win, buf| {
                aborted_handles = Some((win, buf));
                ABORT_BUFFER_CALLS.with(|c| c.set(c.get() + 1));
                0
            },
        )
        .unwrap_err();
        assert_eq!(flushed_handles, Some((0x1000, 0x2000)));
        assert_eq!(aborted_handles, Some((0x1000, 0x2000)));
        assert_eq!(abort_buffer_calls(), 1);
        assert!(matches!(
            err,
            FormaError::InvalidOperation { ref reason } if reason == "FlushBuffer 失败(-5)"
        ));

        // Abort-also-fails path: original FlushBuffer error is preserved verbatim.
        reset_abort_buffer_calls();
        let mut aborted_handles = None;
        let err = flush_or_abort_buffer(
            0x1000,
            0x2000,
            |_win, _buf| -5,
            |win, buf| {
                aborted_handles = Some((win, buf));
                ABORT_BUFFER_CALLS.with(|c| c.set(c.get() + 1));
                -9
            },
        )
        .unwrap_err();
        assert_eq!(aborted_handles, Some((0x1000, 0x2000)));
        assert_eq!(abort_buffer_calls(), 1);
        assert!(matches!(
            err,
            FormaError::InvalidOperation { ref reason } if reason == "FlushBuffer 失败(-5)"
        ));
    }

    #[test]
    fn abort_buffer_null_pointer_guards_skip_ffi_call() {
        // Positive path: non-null window and buffer invoke abort once with exact handles.
        reset_abort_buffer_calls();
        let mut aborted_handles = None;
        let called = abort_buffer_if_non_null(0x1000, 0x2000, |win, buf| {
            aborted_handles = Some((win, buf));
            ABORT_BUFFER_CALLS.with(|c| c.set(c.get() + 1));
            0
        });
        assert!(called);
        assert_eq!(aborted_handles, Some((0x1000, 0x2000)));
        assert_eq!(abort_buffer_calls(), 1);

        // Null guards: abort must be skipped if either or both handles are zero.
        for (win, buf) in [(0, 0x2000), (0x1000, 0), (0, 0)] {
            reset_abort_buffer_calls();
            let called = abort_buffer_if_non_null(win, buf, |_w, _b| {
                ABORT_BUFFER_CALLS.with(|c| c.set(c.get() + 1));
                0
            });
            assert!(!called, "expected skip for ({win:#x}, {buf:#x})");
            assert_eq!(abort_buffer_calls(), 0);
        }

        // Null window or buffer must invoke neither flush nor abort.
        for (win, buf) in [(0, 0x2000), (0x1000, 0)] {
            reset_abort_buffer_calls();
            let mut flush_calls = 0usize;
            let err = flush_or_abort_buffer(
                win,
                buf,
                |_w, _b| {
                    flush_calls += 1;
                    0
                },
                |_w, _b| {
                    ABORT_BUFFER_CALLS.with(|c| c.set(c.get() + 1));
                    0
                },
            )
            .unwrap_err();
            assert_eq!(flush_calls, 0);
            assert_eq!(abort_buffer_calls(), 0);
            assert!(matches!(err, FormaError::InvalidOperation { .. }));
        }
    }
}
