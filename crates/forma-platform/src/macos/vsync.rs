//! macOS `CVDisplayLink` VSync pacing driver with injectable FFI table and monotonic fallback
//! (`SPEC-V4-01-R4`).

/// 可注入的 macOS `CVDisplayLink` 后端函数表（零裸指针，`SPEC-V4-01-R4`）。
#[derive(Clone, Copy, Debug)]
pub struct MacVsyncFfi {
    /// 创建并启动 display link；成功返回非零不透明令牌，失败返回 `0`。
    pub create: fn() -> u64,
    /// 停止、解绑回调、释放 display link 并回收其上下文（最多调用一次）。
    pub destroy: fn(handle: u64),
    /// 查询标称刷新周期（ns，`CVDisplayLinkGetNominalOutputVideoRefreshPeriod`）。
    pub get_period_ns: fn(handle: u64) -> Option<u64>,
    /// 布防 display link 捕获下一 VBlank 节拍；成功返回 `0`。
    pub request_frame: fn(handle: u64) -> i32,
    /// 非阻塞消费最新捕获的单调 VBlank 时间戳（ns）。
    pub take_frame_ns: fn(handle: u64) -> Option<u64>,
    /// 读取回退节拍用的单调时钟（ns）。
    pub now_ns: fn() -> u64,
}

/// macOS VSync 驱动：基于 `CVDisplayLink`，在显示句柄不可用或运行期失败时回退至单调
/// [`crate::VsyncScheduler`]（`SPEC-V4-01-R4`）。
#[derive(Debug)]
pub struct MacVsyncDriver {
    ffi: MacVsyncFfi,
    handle: u64,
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

const FALLBACK_FFI: MacVsyncFfi = MacVsyncFfi {
    create: noop_create,
    destroy: noop_destroy,
    get_period_ns: noop_get_period_ns,
    request_frame: noop_request_frame,
    take_frame_ns: noop_take_frame_ns,
    now_ns: crate::monotonic_now_ns,
};

impl Default for MacVsyncDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl MacVsyncDriver {
    /// 构造默认 macOS VSync 驱动：macOS 上绑定 `CVDisplayLink`，非 macOS 宿主返回诊断回退驱动。
    #[must_use]
    pub fn new() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::with_ffi(crate::macos::ffi::cv_display_link_ffi())
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self::monotonic_fallback(
                crate::DEFAULT_VSYNC_REFRESH_HZ,
                crate::VsyncFallbackReason::DisplayHandleUnavailable,
            )
        }
    }

    /// 使用可注入后端函数表构造驱动；初始化或周期查询失败时立即销毁句柄并进入回退态。
    #[must_use]
    pub fn with_ffi(ffi: MacVsyncFfi) -> Self {
        let handle = (ffi.create)();
        if handle == 0 {
            return Self {
                ffi,
                handle: 0,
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
                pacer: crate::VsyncPacer::new_fallback(
                    crate::DEFAULT_VSYNC_REFRESH_HZ,
                    crate::VsyncFallbackReason::NativePeriodUnavailable,
                ),
            };
        };
        Self {
            ffi,
            handle,
            pacer: crate::VsyncPacer::new_native(period_ns, hz),
        }
    }

    /// 构造显式单调回退驱动并记录诊断原因（`SPEC-V4-01-R4`）。
    #[must_use]
    pub fn monotonic_fallback(refresh_hz: f32, reason: crate::VsyncFallbackReason) -> Self {
        Self {
            ffi: FALLBACK_FFI,
            handle: 0,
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
        if self.handle != 0 {
            let handle = self.handle;
            self.handle = 0;
            (self.ffi.destroy)(handle);
        }
    }
}

impl Drop for MacVsyncDriver {
    fn drop(&mut self) {
        self.release_handle();
    }
}

impl crate::VsyncDriver for MacVsyncDriver {
    fn poll_tick_ns(&mut self) -> Option<u64> {
        if self.pacer.source() == crate::VsyncSource::Native && self.handle != 0 {
            if let Some(ts) = (self.ffi.take_frame_ns)(self.handle) {
                self.pacer.mark_native_tick(ts);
                return Some(ts);
            }
            return None;
        }
        self.pacer.advance_fallback((self.ffi.now_ns)())
    }

    fn target_refresh_hz(&self) -> f32 {
        self.pacer.refresh_hz()
    }

    fn request_next_tick(&mut self) {
        if self.pacer.source() == crate::VsyncSource::Native && self.handle != 0 {
            if (self.ffi.request_frame)(self.handle) == 0 {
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

    use std::sync::atomic::{AtomicI32, AtomicU64, AtomicUsize, Ordering};

    use super::*;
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

    fn reset_mock(create_handle: u64, period_ns: u64) {
        CREATE_HANDLE.store(create_handle, Ordering::SeqCst);
        DESTROY_CALLS.store(0, Ordering::SeqCst);
        PERIOD_RETURN.store(period_ns, Ordering::SeqCst);
        REQUEST_RC.store(0, Ordering::SeqCst);
        REQUEST_CALLS.store(0, Ordering::SeqCst);
        PENDING_TICK_NS.store(0, Ordering::SeqCst);
        NEXT_TICK_NS.store(1_000_000_000, Ordering::SeqCst);
        MOCK_NOW_NS.store(0, Ordering::SeqCst);
    }

    fn mock_ffi() -> MacVsyncFfi {
        MacVsyncFfi {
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

    #[test]
    fn vsync_driver_120hz_period_within_5_percent() {
        reset_mock(0xCAFE, TARGET_PERIOD_NS);
        let mut driver = MacVsyncDriver::with_ffi(mock_ffi());
        assert_eq!(driver.source(), VsyncSource::Native);
        assert_eq!(driver.fallback_reason(), None);
        assert!((driver.target_refresh_hz() - 120.0).abs() <= 0.1);
        assert!((MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&driver.period_ns()));

        let mut ticks = Vec::new();
        for _ in 0..4 {
            driver.request_next_tick();
            ticks.push(driver.poll_tick_ns().expect("native 120Hz tick"));
        }
        for pair in ticks.windows(2) {
            let delta = pair[1] - pair[0];
            assert!(
                (MIN_PERIOD_NS..=MAX_PERIOD_NS).contains(&delta),
                "macOS delta {delta} outside ±5%"
            );
        }
        drop(driver);
        assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 1);

        // create failure falls back cleanly to 60 Hz using ffi.now_ns.
        reset_mock(0, TARGET_PERIOD_NS);
        let mut fallback = MacVsyncDriver::with_ffi(mock_ffi());
        assert_eq!(fallback.source(), VsyncSource::MonotonicFallback);
        assert_eq!(
            fallback.fallback_reason(),
            Some(VsyncFallbackReason::NativeInitFailed)
        );
        assert!((fallback.target_refresh_hz() - 60.0).abs() <= 0.01);
        fallback.request_next_tick();
        MOCK_NOW_NS.store(0, Ordering::SeqCst);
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
            reset_mock(0xBEEF, bad_period);
            let bad = MacVsyncDriver::with_ffi(mock_ffi());
            assert_eq!(bad.source(), VsyncSource::MonotonicFallback);
            assert_eq!(
                bad.fallback_reason(),
                Some(VsyncFallbackReason::NativePeriodUnavailable)
            );
            assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 1);
            drop(bad);
            assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 1);
        }

        // Runtime request failure destroys handle, resets clock domain, and falls back.
        reset_mock(0x1234, TARGET_PERIOD_NS);
        let mut req_fail = MacVsyncDriver::with_ffi(mock_ffi());
        req_fail.request_next_tick();
        assert_eq!(req_fail.poll_tick_ns(), Some(1_000_000_000));
        REQUEST_RC.store(-6660, Ordering::SeqCst);
        MOCK_NOW_NS.store(1_000, Ordering::SeqCst);
        req_fail.request_next_tick();
        assert_eq!(req_fail.source(), VsyncSource::MonotonicFallback);
        assert_eq!(
            req_fail.fallback_reason(),
            Some(VsyncFallbackReason::NativeRequestFailed)
        );
        assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(req_fail.poll_tick_ns(), Some(1_000));
        drop(req_fail);
        assert_eq!(DESTROY_CALLS.load(Ordering::SeqCst), 1);

        // Direct VsyncPacer fallback pacing and clock-domain reset check.
        let mut pacer =
            VsyncPacer::new_fallback(120.0, VsyncFallbackReason::DisplayHandleUnavailable);
        pacer.request_fallback_tick();
        assert_eq!(pacer.advance_fallback(0), Some(0));
        pacer.request_fallback_tick();
        assert_eq!(pacer.advance_fallback(4_000_000), None);
        assert_eq!(pacer.advance_fallback(8_333_333), Some(8_333_333));

        let mut boot_pacer = VsyncPacer::new_native(TARGET_PERIOD_NS, 120.0);
        boot_pacer.mark_native_tick(10_000_000_000_000);
        boot_pacer.enter_fallback(VsyncFallbackReason::NativeRequestFailed);
        boot_pacer.request_fallback_tick();
        assert_eq!(boot_pacer.advance_fallback(1_000), Some(1_000));
    }
}
