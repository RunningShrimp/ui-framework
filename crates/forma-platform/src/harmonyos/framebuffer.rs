//! 鸿蒙缓冲按 stride 拷贝与形态能力配置(纯逻辑,全平台可测,`SPEC-04-R2`)。

use forma_kernel::FormaError;
use forma_runtime::PlatformCapabilities;

/// 鸿蒙设备形态(Mobile 手机/折叠屏 vs PC 2in1)。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HarmonyFormFactor {
    /// 手机/平板/折叠屏(单主窗 + 安全区避让)。
    #[default]
    Mobile,
    /// PC / 2in1 桌面(多窗、安全区避让、主机 ArkTS 窗口装饰与鼠标指针;未接通真实 UDMF 往返前不声明 `UDMF_DRAG_DROP`)。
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
/// `Pc2In1` 已监听 `avoidAreaChange`，故上报 `SAFE_AREA`；未完成真实 `libudmf.so` 往返前
/// 不声明 `UDMF_DRAG_DROP`（`SPEC-V6-03-R2`）。
#[must_use]
pub const fn capabilities_for_form_factor(form_factor: HarmonyFormFactor) -> PlatformCapabilities {
    match form_factor {
        HarmonyFormFactor::Mobile => {
            PlatformCapabilities::PRESENT_PIXELS.union(PlatformCapabilities::SAFE_AREA)
        }
        HarmonyFormFactor::Pc2In1 => PlatformCapabilities::PRESENT_PIXELS
            .union(PlatformCapabilities::SAFE_AREA)
            .union(PlatformCapabilities::MULTI_WINDOW)
            .union(PlatformCapabilities::WINDOW_DECOR)
            .union(PlatformCapabilities::MOUSE_POINTER),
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

/// OHOS `Region::Rect` safe ABI description (`native_window/external_window.h:93-98`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NativeRegionRect {
    /// Start X in pixels (`>= 0`).
    pub x: i32,
    /// Start Y in pixels (`>= 0`).
    pub y: i32,
    /// Width in pixels (`> 0` after sanitization).
    pub w: u32,
    /// Height in pixels (`> 0` after sanitization).
    pub h: u32,
}

const _: () = {
    assert!(core::mem::size_of::<NativeRegionRect>() == 16);
    assert!(core::mem::offset_of!(NativeRegionRect, x) == 0);
    assert!(core::mem::offset_of!(NativeRegionRect, y) == 4);
    assert!(core::mem::offset_of!(NativeRegionRect, w) == 8);
    assert!(core::mem::offset_of!(NativeRegionRect, h) == 12);
};

/// Result summary for a single OHOS CPU `NativeWindow` upload (`SPEC-V4-03-R3`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OhosFlushStats {
    /// Exact RGBA pixel bytes copied into the mapped destination buffer.
    pub bytes_copied: usize,
    /// Number of sanitized `Region::Rect` entries submitted (`0` = full-frame or skipped).
    pub rect_count: usize,
    /// `true` when explicit empty/out-of-bounds damage caused the upload to be skipped.
    pub skipped: bool,
}

/// Outward-rounds, clamps, and filters logical damage rectangles to valid OHOS
/// [`NativeRegionRect`] entries within `(0..width.min(i32::MAX), 0..height.min(i32::MAX))`
/// (`SPEC-V4-03-R3`).
///
/// Non-finite, non-positive, out-of-bounds, and post-clamp empty rectangles are skipped.
#[must_use]
pub fn sanitize_damage_region(
    rects: &[forma_kernel::Rect],
    width: u32,
    height: u32,
) -> Vec<NativeRegionRect> {
    let max_w = width.min(i32::MAX as u32);
    let max_h = height.min(i32::MAX as u32);
    if max_w == 0 || max_h == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for rect in rects {
        if out.len() >= i32::MAX as usize {
            break;
        }
        let Some((x0, y0, x1, y1)) =
            crate::common::blit::clamp_damage_rect(Some(*rect), max_w, max_h)
        else {
            continue;
        };
        let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
            i32::try_from(x0),
            i32::try_from(y0),
            u32::try_from(x1 - x0),
            u32::try_from(y1 - y0),
        ) else {
            continue;
        };
        out.push(NativeRegionRect { x, y, w, h });
    }
    out
}

/// Copies only the RGBA8 spans covered by `rects` from a tightly packed `src` frame into
/// a stride-aligned `dst` buffer, leaving untouched pixels and row-stride padding intact
/// (`SPEC-V4-03-R3`).
///
/// Returns the exact number of pixel bytes copied.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if buffer dimensions or byte counts overflow,
/// `src` or `dst` is too small, `dst_stride_bytes < src_w * 4`, or any rectangle has negative
/// coordinates or extends outside `(src_w, src_h)`.
pub fn copy_rgba_damage_regions_by_stride(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    rects: &[NativeRegionRect],
    dst: &mut [u8],
    dst_stride_bytes: usize,
) -> Result<usize, FormaError> {
    let row_bytes =
        (src_w as usize)
            .checked_mul(4)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "OHOS 脏区拷贝行字节数溢出".to_owned(),
            })?;
    let expected_src =
        row_bytes
            .checked_mul(src_h as usize)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "OHOS 脏区拷贝源帧字节数溢出".to_owned(),
            })?;
    if src.len() < expected_src {
        return Err(FormaError::InvalidOperation {
            reason: format!("OHOS 脏区拷贝源缓冲不足: {} < {expected_src}", src.len()),
        });
    }
    if dst_stride_bytes < row_bytes {
        return Err(FormaError::InvalidOperation {
            reason: format!("OHOS 脏区拷贝 stride 不足: {dst_stride_bytes} < {row_bytes}"),
        });
    }
    let required_dst = dst_stride_bytes
        .checked_mul(src_h as usize)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "OHOS 脏区拷贝目标缓冲字节数溢出".to_owned(),
        })?;
    if dst.len() < required_dst {
        return Err(FormaError::InvalidOperation {
            reason: format!("OHOS 脏区拷贝目标缓冲不足: {} < {required_dst}", dst.len()),
        });
    }

    let max_w = src_w as usize;
    let max_h = src_h as usize;
    let mut copied_bytes = 0usize;
    for rect in rects {
        let (Ok(x0), Ok(y0), Ok(w), Ok(h)) = (
            usize::try_from(rect.x),
            usize::try_from(rect.y),
            usize::try_from(rect.w),
            usize::try_from(rect.h),
        ) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("OHOS 脏区矩形含非法坐标或尺寸: {rect:?}"),
            });
        };
        if w == 0 || h == 0 {
            continue;
        }
        let (Some(x1), Some(y1)) = (x0.checked_add(w), y0.checked_add(h)) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("OHOS 脏区矩形边界溢出: {rect:?}"),
            });
        };
        if x1 > max_w || y1 > max_h {
            return Err(FormaError::InvalidOperation {
                reason: format!("OHOS 脏区矩形越界: {rect:?} > ({src_w}x{src_h})"),
            });
        }
        let (Some(x_off), Some(span_bytes)) = (x0.checked_mul(4), w.checked_mul(4)) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("OHOS 脏区矩形字节偏移溢出: {rect:?}"),
            });
        };
        for y in y0..y1 {
            let (Some(src_row), Some(dst_row)) =
                (y.checked_mul(row_bytes), y.checked_mul(dst_stride_bytes))
            else {
                return Err(FormaError::InvalidOperation {
                    reason: "OHOS 脏区拷贝行偏移溢出".to_owned(),
                });
            };
            let (Some(src_start), Some(dst_start)) =
                (src_row.checked_add(x_off), dst_row.checked_add(x_off))
            else {
                return Err(FormaError::InvalidOperation {
                    reason: "OHOS 脏区拷贝像素偏移溢出".to_owned(),
                });
            };
            let (Some(src_end), Some(dst_end)) = (
                src_start.checked_add(span_bytes),
                dst_start.checked_add(span_bytes),
            ) else {
                return Err(FormaError::InvalidOperation {
                    reason: "OHOS 脏区拷贝结束偏移溢出".to_owned(),
                });
            };
            dst[dst_start..dst_end].copy_from_slice(&src[src_start..src_end]);
            copied_bytes = copied_bytes.checked_add(span_bytes).ok_or_else(|| {
                FormaError::InvalidOperation {
                    reason: "OHOS 脏区拷贝累计字节数溢出".to_owned(),
                }
            })?;
        }
    }
    Ok(copied_bytes)
}

/// Coordinates writing and flushing an `OH_NativeWindow` buffer with optional sanitized
/// damage rectangles (`SPEC-V4-03-R3`).
///
/// Direct callers should pass output from [`sanitize_damage_region`] (all rects positive-area
/// and in-bounds). Passing `Some([])` or only zero-area rects skips `write_bytes`, `flush`,
/// and `abort`.
#[cfg_attr(
    not(any(all(target_os = "linux", target_env = "ohos"), test)),
    allow(dead_code)
)]
pub(crate) fn flush_with_damage_region(
    window_addr: usize,
    buffer_addr: usize,
    damage: Option<&[NativeRegionRect]>,
    write_bytes: impl FnOnce(Option<&[NativeRegionRect]>) -> Result<usize, FormaError>,
    flush: impl FnOnce(usize, usize, &[NativeRegionRect]) -> i32,
    abort: impl FnOnce(usize, usize) -> i32,
) -> Result<OhosFlushStats, FormaError> {
    if let Some(rects) = damage
        && (rects.is_empty() || rects.iter().all(|r| r.w == 0 || r.h == 0))
    {
        return Ok(OhosFlushStats {
            bytes_copied: 0,
            rect_count: 0,
            skipped: true,
        });
    }
    if window_addr == 0 || buffer_addr == 0 {
        return Err(FormaError::InvalidOperation {
            reason: "FlushBuffer 收到空 native_window 或 buffer 句柄".to_owned(),
        });
    }
    if let Some(rects) = damage
        && i32::try_from(rects.len()).is_err()
    {
        let _ = abort_buffer_if_non_null(window_addr, buffer_addr, abort);
        return Err(FormaError::InvalidOperation {
            reason: format!("OHOS 脏区矩形数量超过 i32::MAX: {}", rects.len()),
        });
    }
    let bytes_copied = match write_bytes(damage) {
        Ok(bytes) => bytes,
        Err(err) => {
            let _ = abort_buffer_if_non_null(window_addr, buffer_addr, abort);
            return Err(err);
        }
    };
    flush_or_abort_buffer(
        window_addr,
        buffer_addr,
        |w, b| flush(w, b, damage.unwrap_or(&[])),
        abort,
    )?;
    Ok(OhosFlushStats {
        bytes_copied,
        rect_count: damage.map_or(0, <[_]>::len),
        skipped: false,
    })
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
                | PlatformCapabilities::SAFE_AREA
                | PlatformCapabilities::MULTI_WINDOW
                | PlatformCapabilities::WINDOW_DECOR
                | PlatformCapabilities::MOUSE_POINTER
        );
        assert!(pc.contains(PlatformCapabilities::SAFE_AREA));
        assert!(!pc.contains(PlatformCapabilities::UDMF_DRAG_DROP));
    }

    #[test]
    fn pc_capabilities_match_wired_features() {
        let caps = capabilities_for_form_factor(HarmonyFormFactor::Pc2In1);
        assert!(!caps.contains(PlatformCapabilities::UDMF_DRAG_DROP));
        assert!(caps.contains(PlatformCapabilities::SAFE_AREA));
        assert!(caps.contains(PlatformCapabilities::PRESENT_PIXELS));
        assert!(caps.contains(PlatformCapabilities::MULTI_WINDOW));
        assert!(caps.contains(PlatformCapabilities::WINDOW_DECOR));
        assert!(caps.contains(PlatformCapabilities::MOUSE_POINTER));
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

    #[test]
    fn sanitize_damage_region_clamps_and_skips_empty() {
        use forma_kernel::Rect;

        assert!(sanitize_damage_region(&[], 100, 80).is_empty());
        let sample = [Rect {
            x: 1.0,
            y: 1.0,
            width: 5.0,
            height: 5.0,
        }];
        assert!(sanitize_damage_region(&sample, 0, 80).is_empty());
        assert!(sanitize_damage_region(&sample, 100, 0).is_empty());

        let invalid = [
            Rect {
                x: f32::NAN,
                y: 0.0,
                width: 4.0,
                height: 4.0,
            },
            Rect {
                x: f32::INFINITY,
                y: 0.0,
                width: 4.0,
                height: 4.0,
            },
            Rect {
                x: 0.0,
                y: f32::NEG_INFINITY,
                width: 4.0,
                height: 4.0,
            },
            Rect {
                x: 2.0,
                y: 2.0,
                width: 0.0,
                height: 4.0,
            },
            Rect {
                x: 2.0,
                y: 2.0,
                width: 4.0,
                height: -4.0,
            },
            Rect {
                x: 100.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            Rect {
                x: -20.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            },
            Rect {
                x: 0.0,
                y: 80.0,
                width: 10.0,
                height: 10.0,
            },
        ];
        assert!(sanitize_damage_region(&invalid, 100, 80).is_empty());

        let clamped = sanitize_damage_region(
            &[
                Rect {
                    x: -2.5,
                    y: 1.2,
                    width: 4.0,
                    height: 2.3,
                },
                Rect {
                    x: 8.0,
                    y: 3.0,
                    width: 50.0,
                    height: 50.0,
                },
            ],
            10,
            5,
        );
        assert_eq!(
            clamped,
            vec![
                NativeRegionRect {
                    x: 0,
                    y: 1,
                    w: 2,
                    h: 3,
                },
                NativeRegionRect {
                    x: 8,
                    y: 3,
                    w: 2,
                    h: 2,
                },
            ]
        );
    }

    #[test]
    fn ohos_cpu_flush_copies_less_than_full_frame_on_partial_damage() {
        use forma_kernel::{PixelBuffer, Rect};

        const W: u32 = 64;
        const H: u32 = 64;
        const ROW_BYTES: usize = (W as usize) * 4;
        const DST_STRIDE: usize = ROW_BYTES + 16;
        const FULL_FRAME_BYTES: usize = ROW_BYTES * (H as usize);

        let mut rgba = vec![0u8; FULL_FRAME_BYTES];
        for y in 0..H as usize {
            for x in 0..W as usize {
                let off = y * ROW_BYTES + x * 4;
                rgba[off] = (x as u8).wrapping_mul(2).wrapping_add(1);
                rgba[off + 1] = (y as u8).wrapping_mul(2).wrapping_add(3);
                rgba[off + 2] = ((x ^ y) as u8) | 1;
                rgba[off + 3] = 0xFF;
            }
        }
        let frame = PixelBuffer {
            width: W,
            height: H,
            rgba,
        };

        // 1. Partial damage copies strictly less than full frame and preserves outside + padding.
        let mut dst = vec![0xAAu8; DST_STRIDE * (H as usize)];
        let sanitized = sanitize_damage_region(
            &[Rect {
                x: 8.0,
                y: 8.0,
                width: 16.0,
                height: 12.0,
            }],
            W,
            H,
        );
        let mut seen_rects = Vec::new();
        let mut abort_calls = 0usize;
        let stats = flush_with_damage_region(
            0x1000,
            0x2000,
            Some(&sanitized),
            |damage| match damage {
                Some(rects) => copy_rgba_damage_regions_by_stride(
                    &frame.rgba,
                    W,
                    H,
                    rects,
                    &mut dst,
                    DST_STRIDE,
                ),
                None => {
                    copy_rgba_rows_by_stride(&frame.rgba, W, H, &mut dst, DST_STRIDE)?;
                    Ok(FULL_FRAME_BYTES)
                }
            },
            |_w, _b, rects| {
                seen_rects = rects.to_vec();
                OH_NATIVE_WINDOW_SUCCESS
            },
            |_w, _b| {
                abort_calls += 1;
                0
            },
        )
        .unwrap();

        assert_eq!(
            stats,
            OhosFlushStats {
                bytes_copied: 768,
                rect_count: 1,
                skipped: false,
            }
        );
        assert!(stats.bytes_copied < FULL_FRAME_BYTES);
        assert_eq!(
            seen_rects,
            vec![NativeRegionRect {
                x: 8,
                y: 8,
                w: 16,
                h: 12,
            }]
        );
        assert_eq!(abort_calls, 0);

        for y in 0..H as usize {
            for x in 0..W as usize {
                let dst_off = y * DST_STRIDE + x * 4;
                let src_off = y * ROW_BYTES + x * 4;
                if (8..24).contains(&x) && (8..20).contains(&y) {
                    assert_eq!(
                        &dst[dst_off..dst_off + 4],
                        &frame.rgba[src_off..src_off + 4]
                    );
                } else {
                    assert_eq!(&dst[dst_off..dst_off + 4], &[0xAA, 0xAA, 0xAA, 0xAA]);
                }
            }
            let pad_start = y * DST_STRIDE + ROW_BYTES;
            assert!(dst[pad_start..pad_start + 16].iter().all(|&b| b == 0xAA));
        }

        // 2. Empty or all-zero-area explicit damage skips write, flush, and abort.
        let oob_sanitized = sanitize_damage_region(
            &[Rect {
                x: 200.0,
                y: 200.0,
                width: 10.0,
                height: 10.0,
            }],
            W,
            H,
        );
        assert!(oob_sanitized.is_empty());
        let zero_area = [NativeRegionRect {
            x: 0,
            y: 0,
            w: 0,
            h: 5,
        }];
        for explicit in [oob_sanitized.as_slice(), zero_area.as_slice()] {
            let mut untouched = vec![0xAAu8; DST_STRIDE * (H as usize)];
            let (mut writes, mut flushes, mut aborts) = (0usize, 0usize, 0usize);
            let skipped = flush_with_damage_region(
                0x1000,
                0x2000,
                Some(explicit),
                |_d| {
                    writes += 1;
                    untouched[0] = 0;
                    Ok(0)
                },
                |_w, _b, _r| {
                    flushes += 1;
                    0
                },
                |_w, _b| {
                    aborts += 1;
                    0
                },
            )
            .unwrap();
            assert_eq!(
                skipped,
                OhosFlushStats {
                    bytes_copied: 0,
                    rect_count: 0,
                    skipped: true,
                }
            );
            assert_eq!((writes, flushes, aborts), (0, 0, 0));
            assert!(untouched.iter().all(|&b| b == 0xAA));
        }

        // 3. Full-frame None passes empty slice to flush (maps to Region { null, 0 }).
        let mut full_dst = vec![0xAAu8; DST_STRIDE * (H as usize)];
        let mut full_rects = vec![NativeRegionRect {
            x: 1,
            y: 1,
            w: 1,
            h: 1,
        }];
        let full_stats = flush_with_damage_region(
            0x1000,
            0x2000,
            None,
            |damage| {
                assert!(damage.is_none());
                copy_rgba_rows_by_stride(&frame.rgba, W, H, &mut full_dst, DST_STRIDE)?;
                Ok(FULL_FRAME_BYTES)
            },
            |_w, _b, rects| {
                full_rects = rects.to_vec();
                OH_NATIVE_WINDOW_SUCCESS
            },
            |_w, _b| panic!("unexpected abort on full-frame success"),
        )
        .unwrap();
        assert_eq!(
            full_stats,
            OhosFlushStats {
                bytes_copied: FULL_FRAME_BYTES,
                rect_count: 0,
                skipped: false,
            }
        );
        assert!(full_rects.is_empty());

        // 4. Flush failure on partial damage aborts once and preserves original error.
        let mut aborted_handles = None;
        let mut aborts = 0usize;
        let flush_err = flush_with_damage_region(
            0x1000,
            0x2000,
            Some(&sanitized),
            |_d| Ok(768),
            |_w, _b, _r| -5,
            |w, b| {
                aborted_handles = Some((w, b));
                aborts += 1;
                0
            },
        )
        .unwrap_err();
        assert_eq!(aborted_handles, Some((0x1000, 0x2000)));
        assert_eq!(aborts, 1);
        assert!(matches!(
            flush_err,
            FormaError::InvalidOperation { ref reason } if reason == "FlushBuffer 失败(-5)"
        ));

        // 5. Invalid direct NativeRegionRect is rejected and triggers abort without flush.
        for bad in [
            NativeRegionRect {
                x: -1,
                y: 0,
                w: 4,
                h: 4,
            },
            NativeRegionRect {
                x: 62,
                y: 0,
                w: 4,
                h: 4,
            },
        ] {
            let mut bad_dst = vec![0xAAu8; DST_STRIDE * (H as usize)];
            let (mut flushes, mut aborts) = (0usize, 0usize);
            let direct_err = copy_rgba_damage_regions_by_stride(
                &frame.rgba,
                W,
                H,
                &[bad],
                &mut bad_dst,
                DST_STRIDE,
            )
            .unwrap_err();
            assert!(matches!(direct_err, FormaError::InvalidOperation { .. }));

            let wrapped_err = flush_with_damage_region(
                0x1000,
                0x2000,
                Some(&[bad]),
                |damage| {
                    copy_rgba_damage_regions_by_stride(
                        &frame.rgba,
                        W,
                        H,
                        damage.unwrap_or(&[]),
                        &mut bad_dst,
                        DST_STRIDE,
                    )
                },
                |_w, _b, _r| {
                    flushes += 1;
                    0
                },
                |_w, _b| {
                    aborts += 1;
                    0
                },
            )
            .unwrap_err();
            assert!(matches!(wrapped_err, FormaError::InvalidOperation { .. }));
            assert_eq!(flushes, 0);
            assert_eq!(aborts, 1);
        }
    }
}
