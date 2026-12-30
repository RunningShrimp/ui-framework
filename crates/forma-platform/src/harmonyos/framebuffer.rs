//! 鸿蒙缓冲按 stride 拷贝与形态能力配置(纯逻辑,全平台可测,`SPEC-04-R2`)。

use forma_kernel::FormaError;
use forma_runtime::PlatformCapabilities;

/// 鸿蒙设备形态(Mobile 手机/折叠屏 vs PC 2in1)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HarmonyFormFactor {
    /// 手机/平板/折叠屏(单主窗 + 安全区避让)。
    #[default]
    Mobile,
    /// PC / 2in1 桌面(多窗、主机 ArkTS 窗口装饰、鼠标指针与 UDMF 拖拽)。
    Pc2In1,
}

/// 将 ArkTS `deviceInfo.deviceType` 分类为鸿蒙设备形态（`SPEC-V4-02-R2`）。
///
/// 仅 `"2in1"` 与 `"pc"`（忽略 ASCII 大小写与首尾空白）映射为 [`HarmonyFormFactor::Pc2In1`]；
/// `"phone"`、`"tablet"`、`"foldable"`、空串与一切未知值一律回落为 [`HarmonyFormFactor::Mobile`]。
#[must_use]
pub fn classify_device_type(device_type: &str) -> HarmonyFormFactor {
    let normalized = device_type.trim();
    if normalized.eq_ignore_ascii_case("2in1") || normalized.eq_ignore_ascii_case("pc") {
        HarmonyFormFactor::Pc2In1
    } else {
        HarmonyFormFactor::Mobile
    }
}

/// 返回指定鸿蒙设备形态的差异化真实平台能力位（`SPEC-V4-02-R2`）。
///
/// 注：`WINDOW_DECOR` 反映宿主 ArkTS `EntryAbility.ets` 对 `setWindowDecorVisible`/
/// `setWindowTitleButtonVisible`/`setWindowLimits` 的支持；纯 Rust C 入口
/// [`crate::harmonyos::pc_ffi::set_window_decor_visible`] 在未桥接 NAPI 前恒返回 `CapabilityDenied`。
#[must_use]
pub const fn capabilities_for_form_factor(form_factor: HarmonyFormFactor) -> PlatformCapabilities {
    match form_factor {
        HarmonyFormFactor::Mobile => {
            PlatformCapabilities::PRESENT_PIXELS.union(PlatformCapabilities::SAFE_AREA)
        }
        HarmonyFormFactor::Pc2In1 => PlatformCapabilities::PRESENT_PIXELS
            .union(PlatformCapabilities::MULTI_WINDOW)
            .union(PlatformCapabilities::WINDOW_DECOR)
            .union(PlatformCapabilities::MOUSE_POINTER)
            .union(PlatformCapabilities::UDMF_DRAG_DROP),
    }
}

impl HarmonyFormFactor {
    /// 返回对应形态的真实平台能力位。
    #[must_use]
    pub const fn capabilities(self) -> PlatformCapabilities {
        capabilities_for_form_factor(self)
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

/// 当 `OH_NativeVSync` 回调带回 `timestamp <= 0` 时由 `take_frame_ns` 返回的完成哨兵，
/// 以便清空一次性 `request_in_flight` 标志而不发出伪造节拍（`SPEC-V4-01-R4`）。
/// 与 `0`（空）及 `1..=i64::MAX`（合法单调 ns）严格不相交。
#[cfg_attr(
    not(any(all(target_os = "linux", target_env = "ohos"), test)),
    allow(dead_code)
)]
pub(crate) const OHOS_INVALID_TICK_SENTINEL: u64 = u64::MAX;

/// 可注入的 `OH_NativeVSync` FFI 函数表（零裸指针，`SPEC-V4-01-R4`）。
#[derive(Clone, Copy, Debug)]
pub struct OhosVsyncFfi {
    /// 对应 `OH_NativeVSync_Create`；成功返回非零不透明令牌，失败返回 `0`。
    pub create: fn() -> u64,
    /// 对应 `OH_NativeVSync_Destroy`；对非零句柄最多调用一次。
    pub destroy: fn(handle: u64),
    /// 对应 `OH_NativeVSync_GetPeriod`；返回 `Some(period_ns)` 或 `None`。
    pub get_period_ns: fn(handle: u64) -> Option<u64>,
    /// 对应 `OH_NativeVSync_RequestFrame`；成功返回 `0`，失败返回非零。
    pub request_frame: fn(handle: u64) -> i32,
    /// 非阻塞消费最新回调结果（`Some(OHOS_INVALID_TICK_SENTINEL)` 表示回调以
    /// `timestamp <= 0` 结束，`None` 表示尚未到达）。
    pub take_frame_ns: fn(handle: u64) -> Option<u64>,
    /// 读取回退节拍用的单调时钟（ns）。
    pub now_ns: fn() -> u64,
}

/// 鸿蒙 VSync 驱动：基于 `OH_NativeVSync_RequestFrame`，在显示句柄不可用或运行期失败时
/// 回退至单调 [`crate::VsyncScheduler`]（`SPEC-V4-01-R4`）。
#[derive(Debug)]
pub struct OhosVsyncDriver {
    ffi: OhosVsyncFfi,
    handle: u64,
    request_in_flight: bool,
    pacer: crate::VsyncPacer,
}

fn noop_create() -> u64 {
    0
}

fn noop_destroy(_handle: u64) {}

fn noop_get_period_ns(_handle: u64) -> Option<u64> {
    None
}

fn noop_request_frame(_handle: u64) -> i32 {
    -1
}

fn noop_take_frame_ns(_handle: u64) -> Option<u64> {
    None
}

const FALLBACK_FFI: OhosVsyncFfi = OhosVsyncFfi {
    create: noop_create,
    destroy: noop_destroy,
    get_period_ns: noop_get_period_ns,
    request_frame: noop_request_frame,
    take_frame_ns: noop_take_frame_ns,
    now_ns: crate::monotonic_now_ns,
};

impl Default for OhosVsyncDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl OhosVsyncDriver {
    /// 构造默认鸿蒙 VSync 驱动：OHOS 上绑定 `OH_NativeVSync`，非 OHOS 宿主返回诊断回退驱动。
    #[must_use]
    pub fn new() -> Self {
        #[cfg(all(target_os = "linux", target_env = "ohos"))]
        {
            Self::with_ffi(crate::harmonyos::ffi::native_vsync_ffi())
        }
        #[cfg(not(all(target_os = "linux", target_env = "ohos")))]
        {
            Self::monotonic_fallback(
                crate::DEFAULT_VSYNC_REFRESH_HZ,
                crate::VsyncFallbackReason::DisplayHandleUnavailable,
            )
        }
    }

    /// 使用可注入后端函数表构造驱动；初始化或周期查询失败时立即销毁句柄并进入回退态。
    #[must_use]
    pub fn with_ffi(ffi: OhosVsyncFfi) -> Self {
        let handle = (ffi.create)();
        if handle == 0 {
            return Self {
                ffi,
                handle: 0,
                request_in_flight: false,
                pacer: crate::VsyncPacer::new_fallback(
                    crate::DEFAULT_VSYNC_REFRESH_HZ,
                    crate::VsyncFallbackReason::NativeInitFailed,
                ),
            };
        }
        let Some(period_ns) = (ffi.get_period_ns)(handle) else {
            (ffi.destroy)(handle);
            return Self {
                ffi,
                handle: 0,
                request_in_flight: false,
                pacer: crate::VsyncPacer::new_fallback(
                    crate::DEFAULT_VSYNC_REFRESH_HZ,
                    crate::VsyncFallbackReason::NativePeriodUnavailable,
                ),
            };
        };
        let Some(hz) = crate::VsyncPacer::hz_from_period_ns(period_ns) else {
            (ffi.destroy)(handle);
            return Self {
                ffi,
                handle: 0,
                request_in_flight: false,
                pacer: crate::VsyncPacer::new_fallback(
                    crate::DEFAULT_VSYNC_REFRESH_HZ,
                    crate::VsyncFallbackReason::NativePeriodUnavailable,
                ),
            };
        };
        Self {
            ffi,
            handle,
            request_in_flight: false,
            pacer: crate::VsyncPacer::new_native(period_ns, hz),
        }
    }

    /// 构造显式单调回退驱动并记录诊断原因（`SPEC-V4-01-R4`）。
    #[must_use]
    pub fn monotonic_fallback(refresh_hz: f32, reason: crate::VsyncFallbackReason) -> Self {
        Self {
            ffi: FALLBACK_FFI,
            handle: 0,
            request_in_flight: false,
            pacer: crate::VsyncPacer::new_fallback(refresh_hz, reason),
        }
    }

    /// 返回当前活动节拍源。
    #[must_use]
    pub const fn source(&self) -> crate::VsyncSource {
        self.pacer.source()
    }

    /// 返回进入回退态的诊断原因；原生模式下为 `None`。
    #[must_use]
    pub const fn fallback_reason(&self) -> Option<crate::VsyncFallbackReason> {
        self.pacer.fallback_reason()
    }

    /// 返回目标帧周期（纳秒）。
    #[must_use]
    pub const fn period_ns(&self) -> u64 {
        self.pacer.period_ns()
    }

    fn release_handle(&mut self) {
        self.request_in_flight = false;
        if self.handle != 0 {
            let handle = self.handle;
            self.handle = 0;
            (self.ffi.destroy)(handle);
        }
    }
}

impl Drop for OhosVsyncDriver {
    fn drop(&mut self) {
        self.release_handle();
    }
}

impl crate::VsyncDriver for OhosVsyncDriver {
    fn poll_tick_ns(&mut self) -> Option<u64> {
        if self.pacer.source() == crate::VsyncSource::Native && self.handle != 0 {
            let raw = (self.ffi.take_frame_ns)(self.handle)?;
            self.request_in_flight = false;
            if raw == 0 || raw == OHOS_INVALID_TICK_SENTINEL {
                return None;
            }
            self.pacer.mark_native_tick(raw);
            return Some(raw);
        }
        self.pacer.advance_fallback((self.ffi.now_ns)())
    }

    fn target_refresh_hz(&self) -> f32 {
        self.pacer.refresh_hz()
    }

    fn request_next_tick(&mut self) {
        if self.pacer.source() == crate::VsyncSource::Native && self.handle != 0 {
            if self.request_in_flight {
                return;
            }
            if (self.ffi.request_frame)(self.handle) == 0 {
                self.request_in_flight = true;
                return;
            }
            self.release_handle();
            self.pacer
                .enter_fallback(crate::VsyncFallbackReason::NativeRequestFailed);
        }
        self.pacer.request_fallback_tick();
    }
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
        assert_ne!(mobile, pc);
        assert_eq!(
            mobile,
            capabilities_for_form_factor(HarmonyFormFactor::Mobile)
        );
        assert_eq!(pc, capabilities_for_form_factor(HarmonyFormFactor::Pc2In1));
        assert_eq!(
            mobile,
            PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::SAFE_AREA
        );
        assert!(!mobile.contains(PlatformCapabilities::MULTI_WINDOW));
        assert!(!mobile.contains(PlatformCapabilities::WINDOW_DECOR));
        assert!(!mobile.contains(PlatformCapabilities::MOUSE_POINTER));
        assert!(!mobile.contains(PlatformCapabilities::UDMF_DRAG_DROP));

        assert_eq!(
            pc,
            PlatformCapabilities::PRESENT_PIXELS
                | PlatformCapabilities::MULTI_WINDOW
                | PlatformCapabilities::WINDOW_DECOR
                | PlatformCapabilities::MOUSE_POINTER
                | PlatformCapabilities::UDMF_DRAG_DROP
        );
        assert!(!pc.contains(PlatformCapabilities::SAFE_AREA));
    }

    #[test]
    fn classify_device_type_routes_pc_and_mobile_case_insensitively() {
        for raw in ["2in1", "2IN1", " 2in1 ", "pc", "PC", " Pc\n"] {
            assert_eq!(
                classify_device_type(raw),
                HarmonyFormFactor::Pc2In1,
                "expected Pc2In1 for {raw:?}"
            );
        }
        for raw in [
            "phone", "PHONE", "tablet", "TABLET", "foldable", "", "unknown", "pc2", "2in1-dev",
        ] {
            assert_eq!(
                classify_device_type(raw),
                HarmonyFormFactor::Mobile,
                "expected Mobile for {raw:?}"
            );
        }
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

    #[test]
    fn vsync_driver_120hz_period_within_5_percent() {
        use std::sync::atomic::{AtomicI32, AtomicU64, AtomicUsize, Ordering};

        use crate::{VsyncDriver, VsyncFallbackReason, VsyncPacer, VsyncSource};

        const TARGET_PERIOD_NS: u64 = 8_333_333;
        const MIN_PERIOD_NS: u64 = 7_916_666;
        const MAX_PERIOD_NS: u64 = 8_750_000;

        static CREATE_HANDLE: AtomicU64 = AtomicU64::new(0);
        static DESTROY_CALLS: AtomicUsize = AtomicUsize::new(0);
        static PERIOD_RETURN: AtomicU64 = AtomicU64::new(0);
        static REQUEST_RC: AtomicI32 = AtomicI32::new(0);
        static REQUEST_CALLS: AtomicUsize = AtomicUsize::new(0);
        static PENDING_TICK_NS: AtomicU64 = AtomicU64::new(0);
        static NEXT_TICK_NS: AtomicU64 = AtomicU64::new(0);
        static MOCK_NOW_NS: AtomicU64 = AtomicU64::new(0);

        fn reset_mock(handle: u64, period_ns: u64) {
            CREATE_HANDLE.store(handle, Ordering::SeqCst);
            DESTROY_CALLS.store(0, Ordering::SeqCst);
            PERIOD_RETURN.store(period_ns, Ordering::SeqCst);
            REQUEST_RC.store(0, Ordering::SeqCst);
            REQUEST_CALLS.store(0, Ordering::SeqCst);
            PENDING_TICK_NS.store(0, Ordering::SeqCst);
            NEXT_TICK_NS.store(10_000_000_000_000, Ordering::SeqCst);
            MOCK_NOW_NS.store(0, Ordering::SeqCst);
        }

        fn mock_ffi() -> OhosVsyncFfi {
            OhosVsyncFfi {
                create: || CREATE_HANDLE.load(Ordering::SeqCst),
                destroy: |_h| {
                    DESTROY_CALLS.fetch_add(1, Ordering::SeqCst);
                },
                get_period_ns: |_h| {
                    let p = PERIOD_RETURN.load(Ordering::SeqCst);
                    (p != 0).then_some(p)
                },
                request_frame: |_h| {
                    REQUEST_CALLS.fetch_add(1, Ordering::SeqCst);
                    let rc = REQUEST_RC.load(Ordering::SeqCst);
                    if rc == 0 {
                        let ts = NEXT_TICK_NS.fetch_add(TARGET_PERIOD_NS, Ordering::SeqCst);
                        PENDING_TICK_NS.store(ts, Ordering::SeqCst);
                    }
                    rc
                },
                take_frame_ns: |_h| {
                    let ts = PENDING_TICK_NS.swap(0, Ordering::SeqCst);
                    (ts != 0).then_some(ts)
                },
                now_ns: || MOCK_NOW_NS.load(Ordering::SeqCst),
            }
        }

        reset_mock(0x5000, TARGET_PERIOD_NS);
        let mut driver = OhosVsyncDriver::with_ffi(mock_ffi());
        assert_eq!(driver.source(), VsyncSource::Native);
        assert_eq!(driver.fallback_reason(), None);
        assert!((driver.target_refresh_hz() - 120.0).abs() <= 0.1);
        assert!((MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&driver.period_ns()));

        let mut ticks = Vec::new();
        for _ in 0..4 {
            driver.request_next_tick();
            // Duplicate request before draining must not stack another one-shot callback.
            driver.request_next_tick();
            ticks.push(driver.poll_tick_ns().expect("native 120Hz tick"));
        }
        assert_eq!(REQUEST_CALLS.load(Ordering::SeqCst), 4);
        for pair in ticks.windows(2) {
            let delta = pair[1] - pair[0];
            assert!(
                (MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&delta),
                "OHOS delta {delta} outside ±5%"
            );
        }

        // Invalid timestamp sentinel (callback fired with timestamp <= 0) returns None
        // AND clears request_in_flight so the next request_next_tick proceeds.
        PENDING_TICK_NS.store(OHOS_INVALID_TICK_SENTINEL, Ordering::SeqCst);
        driver.request_next_tick();
        PENDING_TICK_NS.store(OHOS_INVALID_TICK_SENTINEL, Ordering::SeqCst);
        assert_eq!(driver.poll_tick_ns(), None);
        let prev_requests = REQUEST_CALLS.load(Ordering::SeqCst);
        driver.request_next_tick();
        assert_eq!(REQUEST_CALLS.load(Ordering::SeqCst), prev_requests + 1);
        let _ = driver.poll_tick_ns();

        // Runtime request failure destroys handle, clears in-flight state, and resets clock domain.
        REQUEST_RC.store(-1, Ordering::SeqCst);
        MOCK_NOW_NS.store(1_000, Ordering::SeqCst);
        driver.request_next_tick();
        assert_eq!(driver.source(), VsyncSource::MonotonicFallback);
        assert_eq!(
            driver.fallback_reason(),
            Some(VsyncFallbackReason::NativeRequestFailed)
        );
        assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(driver.poll_tick_ns(), Some(1_000));
        drop(driver);
        assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 1);

        // create == 0 falls back cleanly to 60 Hz using ffi.now_ns.
        reset_mock(0, TARGET_PERIOD_NS);
        let mut fallback = OhosVsyncDriver::with_ffi(mock_ffi());
        assert_eq!(fallback.source(), VsyncSource::MonotonicFallback);
        assert_eq!(
            fallback.fallback_reason(),
            Some(VsyncFallbackReason::NativeInitFailed)
        );
        assert!((fallback.target_refresh_hz() - 60.0).abs() <= 0.01);
        fallback.request_next_tick();
        assert_eq!(fallback.poll_tick_ns(), Some(0));
        fallback.request_next_tick();
        MOCK_NOW_NS.store(8_000_000, Ordering::SeqCst);
        assert_eq!(fallback.poll_tick_ns(), None);
        MOCK_NOW_NS.store(16_666_667, Ordering::SeqCst);
        assert_eq!(fallback.poll_tick_ns(), Some(16_666_667));
        drop(fallback);
        assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 0);

        // Invalid periods destroy the handle immediately and enter MonotonicFallback.
        for bad_period in [0, 500_000, 2_000_000_000] {
            reset_mock(0x6000, bad_period);
            let bad = OhosVsyncDriver::with_ffi(mock_ffi());
            assert_eq!(bad.source(), VsyncSource::MonotonicFallback);
            assert_eq!(
                bad.fallback_reason(),
                Some(VsyncFallbackReason::NativePeriodUnavailable)
            );
            assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 1);
            drop(bad);
            assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 1);
        }

        let mut pacer =
            VsyncPacer::new_fallback(120.0, VsyncFallbackReason::DisplayHandleUnavailable);
        pacer.request_fallback_tick();
        assert_eq!(pacer.advance_fallback(0), Some(0));
        pacer.request_fallback_tick();
        assert_eq!(pacer.advance_fallback(4_000_000), None);
        assert_eq!(pacer.advance_fallback(8_333_333), Some(8_333_333));
    }
}
