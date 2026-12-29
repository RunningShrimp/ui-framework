//! 轻量 Linux Wayland 桌面后端（基于 `wayland-client 0.31` + `wayland-protocols 0.32`）。
//!
//! 职责边界：
//! - 零 `unsafe`：全部 Wayland 协议通信经由 `wayland-client` 与 `wayland-protocols` (`xdg_shell`)，
//!   `wl_shm` 双缓冲通过 `XDG_RUNTIME_DIR` 下创建后立即 `unlink` 的匿名临时文件 + `std::io::{Seek, Write}` 实现；
//! - 协议状态机（`WaylandConfigureState` / `WaylandSeatState` / `DoubleBufferTracker` /
//!   `resolve_wayland_socket_path` / `validate_xdg_runtime_dir`）、`wl_shm` 缓冲生命周期、
//!   `zwp_text_input_v3` IME 桥接、有界剪贴板与 AT-SPI2 反向动作分派在所有宿主平台均可编译与单测；
//! - 未配置 `WAYLAND_DISPLAY`、socket 不可达、缺少必需全局协议或未启用
//!   `target_os = "linux" + linux-wayland` 时，[`WaylandWindowSurface::connect_display`]
//!   显式返回 [`FormaError::CapabilityDenied`]，绝不伪造成功。

use std::path::{Component, Path, PathBuf};

use forma_kernel::{
    FileDialogRequest, FormaError, KeyModifiers, NodeId, PointerButton, Rect, TouchBatch,
};
use forma_runtime::native::{NativeEvent, NativeKey};
use forma_runtime::{
    AxAction, ImeCursorRect, ImeEvent, PlatformCapabilities, PresentFrame, PresentOutcome,
    PresentTarget, ShellEvent, Size, Surface, WindowId, WindowSpec,
};

use crate::ImeBridgeState;
use crate::VsyncScheduler;
use crate::common::blit::checked_packed_rgba_frame;
use crate::common::surface_core::SurfaceCore;

// Linux evdev keycodes and mouse button codes received over wl_seat.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
mod seat_consts {
    pub(super) const BTN_LEFT: u32 = 0x110;
    pub(super) const BTN_RIGHT: u32 = 0x111;
    pub(super) const BTN_MIDDLE: u32 = 0x112;
    pub(super) const BTN_SIDE: u32 = 0x113;
    pub(super) const BTN_EXTRA: u32 = 0x114;

    pub(super) const EVDEV_KEY_ESC: u32 = 1;
    pub(super) const EVDEV_KEY_BACKSPACE: u32 = 14;
    pub(super) const EVDEV_KEY_TAB: u32 = 15;
    pub(super) const EVDEV_KEY_ENTER: u32 = 28;
    pub(super) const EVDEV_KEY_LEFTCTRL: u32 = 29;
    pub(super) const EVDEV_KEY_LEFTSHIFT: u32 = 42;
    pub(super) const EVDEV_KEY_RIGHTSHIFT: u32 = 54;
    pub(super) const EVDEV_KEY_LEFTALT: u32 = 56;
    pub(super) const EVDEV_KEY_SPACE: u32 = 57;
    pub(super) const EVDEV_KEY_RIGHTCTRL: u32 = 97;
    pub(super) const EVDEV_KEY_RIGHTALT: u32 = 100;
    pub(super) const EVDEV_KEY_HOME: u32 = 102;
    pub(super) const EVDEV_KEY_UP: u32 = 103;
    pub(super) const EVDEV_KEY_LEFT: u32 = 105;
    pub(super) const EVDEV_KEY_RIGHT: u32 = 106;
    pub(super) const EVDEV_KEY_END: u32 = 107;
    pub(super) const EVDEV_KEY_DOWN: u32 = 108;
    pub(super) const EVDEV_KEY_DELETE: u32 = 111;
    pub(super) const EVDEV_KEY_LEFTMETA: u32 = 125;
    pub(super) const EVDEV_KEY_RIGHTMETA: u32 = 126;

    // Standard XKB modifier indices emitted in wl_keyboard.modifiers on desktop layouts.
    pub(super) const XKB_MOD_SHIFT: u32 = 1 << 0;
    pub(super) const XKB_MOD_CTRL: u32 = 1 << 2;
    pub(super) const XKB_MOD_ALT: u32 = 1 << 3;
    pub(super) const XKB_MOD_SUPER: u32 = 1 << 6;
}
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(unused_imports)
)]
use seat_consts::*;

const DEFAULT_REPEAT_RATE: i32 = 25;
const DEFAULT_REPEAT_DELAY_MS: i32 = 600;

/// 校验并返回可用的 `XDG_RUNTIME_DIR` 绝对路径（拒绝空串、相对路径与 `..` 遍历）。
///
/// # Errors
/// 缺失、为空、非绝对路径或含 `..` 分量时返回 [`FormaError::CapabilityDenied`]。
pub(crate) fn validate_xdg_runtime_dir(runtime_dir: Option<&str>) -> Result<PathBuf, FormaError> {
    let Some(raw) = runtime_dir.filter(|s| !s.trim().is_empty()) else {
        return Err(forma_runtime::capability_denied(
            "shell.linux.wayland",
            "XDG_RUNTIME_DIR is unset; cannot allocate Wayland SHM pool",
        ));
    };
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(forma_runtime::capability_denied(
            "shell.linux.wayland",
            format!("XDG_RUNTIME_DIR '{raw}' must be an absolute path"),
        ));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(forma_runtime::capability_denied(
            "shell.linux.wayland",
            format!("XDG_RUNTIME_DIR '{raw}' must not contain '..' traversal"),
        ));
    }
    Ok(path.to_path_buf())
}

fn resolve_wayland_socket_path(
    display: Option<&str>,
    runtime_dir: Option<&str>,
) -> Result<(String, PathBuf), FormaError> {
    let Some(display) = display.filter(|d| !d.trim().is_empty()) else {
        return Err(forma_runtime::capability_denied(
            "shell.linux.wayland",
            "WAYLAND_DISPLAY is unset; Wayland compositor unavailable",
        ));
    };
    let display_path = Path::new(display);
    if display_path.is_absolute() {
        if display_path
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!(
                    "Invalid absolute WAYLAND_DISPLAY '{display}': path traversal ('..') is forbidden"
                ),
            ));
        }
        return Ok((display.to_owned(), display_path.to_path_buf()));
    }
    let mut comps = display_path.components();
    if !matches!(
        (comps.next(), comps.next()),
        (Some(Component::Normal(_)), None)
    ) {
        return Err(forma_runtime::capability_denied(
            "shell.linux.wayland",
            format!("Invalid relative WAYLAND_DISPLAY '{display}': must be a single path segment"),
        ));
    }
    let runtime_path = validate_xdg_runtime_dir(runtime_dir)?;
    Ok((display.to_owned(), runtime_path.join(display_path)))
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
fn clip_damage_rect(rect: Rect, width: i32, height: i32) -> Option<(i32, i32, i32, i32)> {
    if !rect.x.is_finite()
        || !rect.y.is_finite()
        || !rect.width.is_finite()
        || !rect.height.is_finite()
    {
        return None;
    }
    let max_w = width as f32;
    let max_h = height as f32;
    let x0 = rect.x.floor().clamp(0.0, max_w) as i32;
    let y0 = rect.y.floor().clamp(0.0, max_h) as i32;
    let x1 = (rect.x + rect.width).ceil().clamp(0.0, max_w) as i32;
    let y1 = (rect.y + rect.height).ceil().clamp(0.0, max_h) as i32;
    let w = x1.saturating_sub(x0);
    let h = y1.saturating_sub(y0);
    (w > 0 && h > 0).then_some((x0, y0, w, h))
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
fn rgba_to_argb8888_into(rgba: &[u8], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(rgba.len());
    let (pixels, _) = rgba.as_chunks::<4>();
    for px in pixels {
        // Little-endian WL_SHM_FORMAT_ARGB8888 stores bytes as [B, G, R, A].
        out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
}

/// 将 Linux evdev 按键码映射为平台无关 [`NativeKey`]；未知键返回 `None`。
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(crate) const fn evdev_key_to_native(keycode: u32) -> Option<NativeKey> {
    match keycode {
        EVDEV_KEY_ESC => Some(NativeKey::Escape),
        EVDEV_KEY_BACKSPACE => Some(NativeKey::Backspace),
        EVDEV_KEY_TAB => Some(NativeKey::Tab),
        EVDEV_KEY_ENTER => Some(NativeKey::Enter),
        EVDEV_KEY_SPACE => Some(NativeKey::Space),
        EVDEV_KEY_HOME => Some(NativeKey::Home),
        EVDEV_KEY_UP => Some(NativeKey::ArrowUp),
        EVDEV_KEY_LEFT => Some(NativeKey::ArrowLeft),
        EVDEV_KEY_RIGHT => Some(NativeKey::ArrowRight),
        EVDEV_KEY_END => Some(NativeKey::End),
        EVDEV_KEY_DOWN => Some(NativeKey::ArrowDown),
        EVDEV_KEY_DELETE => Some(NativeKey::Delete),
        _ => None,
    }
}

/// 无 `libxkbcommon` 时的基础 US-QWERTY evdev → 可打印 ASCII 字符回退映射。
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(crate) const fn evdev_key_to_ascii(keycode: u32, shift: bool) -> Option<char> {
    let pair: (char, char) = match keycode {
        2 => ('1', '!'),
        3 => ('2', '@'),
        4 => ('3', '#'),
        5 => ('4', '$'),
        6 => ('5', '%'),
        7 => ('6', '^'),
        8 => ('7', '&'),
        9 => ('8', '*'),
        10 => ('9', '('),
        11 => ('0', ')'),
        12 => ('-', '_'),
        13 => ('=', '+'),
        16 => ('q', 'Q'),
        17 => ('w', 'W'),
        18 => ('e', 'E'),
        19 => ('r', 'R'),
        20 => ('t', 'T'),
        21 => ('y', 'Y'),
        22 => ('u', 'U'),
        23 => ('i', 'I'),
        24 => ('o', 'O'),
        25 => ('p', 'P'),
        26 => ('[', '{'),
        27 => (']', '}'),
        30 => ('a', 'A'),
        31 => ('s', 'S'),
        32 => ('d', 'D'),
        33 => ('f', 'F'),
        34 => ('g', 'G'),
        35 => ('h', 'H'),
        36 => ('j', 'J'),
        37 => ('k', 'K'),
        38 => ('l', 'L'),
        39 => (';', ':'),
        40 => ('\'', '"'),
        41 => ('`', '~'),
        43 => ('\\', '|'),
        44 => ('z', 'Z'),
        45 => ('x', 'X'),
        46 => ('c', 'C'),
        47 => ('v', 'V'),
        48 => ('b', 'B'),
        49 => ('n', 'N'),
        50 => ('m', 'M'),
        51 => (',', '<'),
        52 => ('.', '>'),
        53 => ('/', '?'),
        _ => return None,
    };
    Some(if shift { pair.1 } else { pair.0 })
}

/// 将 Linux evdev 指针按键码映射为 [`PointerButton`]。
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(crate) const fn map_wayland_pointer_button(button: u32) -> PointerButton {
    match button {
        BTN_LEFT => PointerButton::Primary,
        BTN_RIGHT => PointerButton::Secondary,
        BTN_MIDDLE => PointerButton::Middle,
        BTN_SIDE => PointerButton::Back,
        BTN_EXTRA => PointerButton::Forward,
        _ => PointerButton::Primary,
    }
}

/// 双缓冲 `wl_shm_pool` 槽位释放追踪器（以 `generation` 隔离旧池过期 `release` 事件）。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DoubleBufferTracker {
    in_use: [bool; 2],
    generation: u64,
    next_preferred: usize,
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
impl Default for DoubleBufferTracker {
    fn default() -> Self {
        Self::new(1)
    }
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
impl DoubleBufferTracker {
    #[must_use]
    pub(crate) const fn new(generation: u64) -> Self {
        Self {
            in_use: [false, false],
            generation,
            next_preferred: 0,
        }
    }

    /// 返回当前池代际号。
    #[must_use]
    pub(crate) const fn generation(self) -> u64 {
        self.generation
    }

    /// 重置为下一代际并清空占用状态。
    #[cfg(test)]
    pub(crate) fn rotate_generation(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.in_use = [false, false];
        self.next_preferred = 0;
    }

    /// 选择并占用一个空闲槽位；两槽均在占用中时返回 `None`。
    pub(crate) fn acquire_free_slot(&mut self) -> Option<usize> {
        let first = self.next_preferred & 1;
        let second = first ^ 1;
        for slot in [first, second] {
            if !self.in_use[slot] {
                self.in_use[slot] = true;
                self.next_preferred = slot ^ 1;
                return Some(slot);
            }
        }
        None
    }

    /// 处理 `wl_buffer.release`：仅当 `generation` 与当前池一致时归还槽位。
    pub(crate) fn release_slot(&mut self, slot: usize, generation: u64) -> bool {
        if generation != self.generation || slot >= 2 {
            return false;
        }
        self.in_use[slot] = false;
        true
    }

    /// 查询槽位是否仍被 compositor 持有。
    #[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
    #[must_use]
    pub(crate) const fn is_in_use(self, slot: usize) -> bool {
        if slot >= 2 { false } else { self.in_use[slot] }
    }
}

/// 退休 `wl_shm_pool` 有界队列上限，防止快速 resize 风暴无界积压内存/fd。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
pub(crate) const MAX_RETIRED_SHM_POOLS: usize = 4;

/// 判定 Wayland socket `std::io::ErrorKind` 是否为不可恢复断连错误。
///
/// `wayland-backend` 在读入缓冲遇到任意非 `WouldBlock` 错误时会永久记录 `last_error`，
/// 因此仅 `WouldBlock` 视作连接仍可继续使用。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
#[must_use]
pub(crate) const fn is_fatal_wayland_io_kind(kind: std::io::ErrorKind) -> bool {
    !matches!(kind, std::io::ErrorKind::WouldBlock)
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
struct RetiredPoolEntry<B, P> {
    tracker: DoubleBufferTracker,
    buffers: [Option<B>; 2],
    pool: Option<P>,
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
impl<B, P> RetiredPoolEntry<B, P> {
    fn has_live_busy_buffer(&self) -> bool {
        (0..2).any(|slot| self.tracker.is_in_use(slot) && self.buffers[slot].is_some())
    }

    fn destroy_all(
        &mut self,
        mut on_destroy_buf: impl FnMut(B),
        mut on_destroy_pool: impl FnMut(P),
    ) {
        for slot in &mut self.buffers {
            if let Some(buf) = slot.take() {
                on_destroy_buf(buf);
            }
        }
        if let Some(pool) = self.pool.take() {
            on_destroy_pool(pool);
        }
    }
}

/// 有界退休 SHM 池队列：在 `wl_buffer.release` 到达前保留在用缓冲与底层池句柄。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
pub(crate) struct RetiredPoolQueue<B, P> {
    entries: Vec<RetiredPoolEntry<B, P>>,
    max_len: usize,
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
impl<B, P> RetiredPoolQueue<B, P> {
    #[must_use]
    pub(crate) const fn new(max_len: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_len,
        }
    }

    #[must_use]
    pub(crate) fn can_retire(&self) -> bool {
        self.entries.len() < self.max_len
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// 尝试退休一个池：无在用缓冲时立即销毁；仍有在用缓冲时入队等待 `release`。
    /// 队列已满且仍有在用缓冲时返回 `Err`（调用方应施加背压而非提前销毁）。
    pub(crate) fn try_retire(
        &mut self,
        tracker: DoubleBufferTracker,
        mut buffers: [Option<B>; 2],
        pool: P,
        mut on_destroy_buf: impl FnMut(B),
        on_destroy_pool: impl FnOnce(P),
    ) -> Result<(), (DoubleBufferTracker, [Option<B>; 2], P)> {
        let has_busy = (0..2).any(|slot| tracker.is_in_use(slot) && buffers[slot].is_some());
        if !has_busy {
            for slot in &mut buffers {
                if let Some(buf) = slot.take() {
                    on_destroy_buf(buf);
                }
            }
            on_destroy_pool(pool);
            return Ok(());
        }
        if self.entries.len() >= self.max_len {
            return Err((tracker, buffers, pool));
        }
        for (slot, buf_slot) in buffers.iter_mut().enumerate() {
            if !tracker.is_in_use(slot)
                && let Some(buf) = buf_slot.take()
            {
                on_destroy_buf(buf);
            }
        }
        self.entries.push(RetiredPoolEntry {
            tracker,
            buffers,
            pool: Some(pool),
        });
        Ok(())
    }

    /// 处理退休池的 `wl_buffer.release`：按 `(generation, slot)` 与 `matches_buf` 匹配并销毁。
    /// 若该池所有在用缓冲均已释放，则立即销毁底层池并移除记录。
    pub(crate) fn release(
        &mut self,
        slot: usize,
        generation: u64,
        matches_buf: impl Fn(&B) -> bool,
        mut on_destroy_buf: impl FnMut(B),
        on_destroy_pool: impl FnOnce(P),
    ) -> bool {
        let Some(idx) = self.entries.iter().position(|entry| {
            entry.tracker.generation() == generation
                && slot < 2
                && entry.tracker.is_in_use(slot)
                && entry.buffers[slot].as_ref().is_some_and(&matches_buf)
        }) else {
            return false;
        };
        let entry = &mut self.entries[idx];
        if !entry.tracker.release_slot(slot, generation) {
            return false;
        }
        if let Some(buf) = entry.buffers[slot].take() {
            on_destroy_buf(buf);
        }
        if !entry.has_live_busy_buffer() {
            if let Some(pool) = entry.pool.take() {
                on_destroy_pool(pool);
            }
            let _ = self.entries.swap_remove(idx);
        }
        true
    }

    /// 表面销毁或连接关闭时清理全部退休缓冲与池。
    pub(crate) fn destroy_all(
        &mut self,
        mut on_destroy_buf: impl FnMut(B),
        mut on_destroy_pool: impl FnMut(P),
    ) {
        for mut entry in self.entries.drain(..) {
            entry.destroy_all(&mut on_destroy_buf, &mut on_destroy_pool);
        }
    }
}

/// 仅在 wire 提交成功后更新本地 CPU 备份与 `commit_count`，并清空脏区防无界增长。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
fn commit_cpu_backup_after_wire(
    shm: &mut WaylandShmBuffer,
    rgba: &[u8],
    width: u32,
    height: u32,
    damage: &[Rect],
    wire_result: Result<(), FormaError>,
) -> Result<(), FormaError> {
    wire_result?;
    shm.commit_rgba_with_damage(rgba, width, height, damage, false)
}

/// `xdg_wm_base` / `xdg_surface` / `xdg_toplevel` 协议状态机（纯安全可测）。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WaylandConfigureState {
    pending_size: Option<(u32, u32)>,
    last_ack_serial: Option<u32>,
    #[cfg(test)]
    last_pong_serial: Option<u32>,
    close_requested: bool,
    configured: bool,
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
impl WaylandConfigureState {
    /// 响应 `xdg_wm_base.ping`，记录并返回应回复的 `pong(serial)`。
    #[cfg(test)]
    pub(crate) fn on_ping(&mut self, serial: u32) -> u32 {
        self.last_pong_serial = Some(serial);
        serial
    }

    /// 缓存 `xdg_toplevel.configure(width, height)` 建议尺寸（0 表示由客户端自定）。
    pub(crate) fn on_toplevel_configure(&mut self, width: i32, height: i32) {
        if width > 0 && height > 0 {
            self.pending_size = Some((width as u32, height as u32));
        }
    }

    /// 处理 `xdg_surface.configure(serial)`：返回需 `ack_configure` 的序列号与可选新尺寸。
    pub(crate) fn on_surface_configure(&mut self, serial: u32) -> (u32, Option<(u32, u32)>) {
        self.last_ack_serial = Some(serial);
        self.configured = true;
        (serial, self.pending_size.take())
    }

    /// 标记 compositor 请求关闭顶层窗口。
    pub(crate) fn on_close(&mut self) {
        self.close_requested = true;
    }

    #[cfg(test)]
    pub(crate) const fn last_ack_serial(&self) -> Option<u32> {
        self.last_ack_serial
    }

    #[cfg(test)]
    pub(crate) const fn last_pong_serial(&self) -> Option<u32> {
        self.last_pong_serial
    }

    #[cfg(test)]
    pub(crate) const fn is_configured(&self) -> bool {
        self.configured
    }

    #[cfg(test)]
    pub(crate) const fn is_close_requested(&self) -> bool {
        self.close_requested
    }
}

/// `wl_seat` 指针/键盘/修饰键/按键重复状态机（将 Wayland 输入翻译为 [`ShellEvent`] / [`NativeEvent`]）。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WaylandSeatState {
    pointer_focus: Option<WindowId>,
    pointer_pos: (f32, f32),
    last_pointer_button: Option<PointerButton>,
    keyboard_focus: Option<WindowId>,
    modifiers: KeyModifiers,
    repeat_rate: i32,
    repeat_delay_ms: i32,
    pressed_keys: Vec<u32>,
}

impl Default for WaylandSeatState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
impl WaylandSeatState {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            pointer_focus: None,
            pointer_pos: (0.0, 0.0),
            last_pointer_button: None,
            keyboard_focus: None,
            modifiers: KeyModifiers::from_bits(KeyModifiers::NONE),
            repeat_rate: DEFAULT_REPEAT_RATE,
            repeat_delay_ms: DEFAULT_REPEAT_DELAY_MS,
            pressed_keys: Vec::new(),
        }
    }

    pub(crate) fn on_pointer_enter(&mut self, window: WindowId, x: f64, y: f64) -> NativeEvent {
        self.pointer_focus = Some(window);
        self.pointer_pos = (x as f32, y as f32);
        NativeEvent::PointerMoved {
            id: window,
            x: self.pointer_pos.0,
            y: self.pointer_pos.1,
        }
    }

    pub(crate) fn on_pointer_leave(&mut self, window: WindowId) {
        if self.pointer_focus == Some(window) {
            self.pointer_focus = None;
        }
    }

    pub(crate) fn on_pointer_motion(&mut self, x: f64, y: f64) -> Option<NativeEvent> {
        self.pointer_pos = (x as f32, y as f32);
        self.pointer_focus.map(|id| NativeEvent::PointerMoved {
            id,
            x: self.pointer_pos.0,
            y: self.pointer_pos.1,
        })
    }

    pub(crate) fn on_pointer_button(
        &mut self,
        button_code: u32,
        pressed: bool,
    ) -> Option<NativeEvent> {
        self.last_pointer_button = Some(map_wayland_pointer_button(button_code));
        let id = self.pointer_focus?;
        let (x, y) = self.pointer_pos;
        Some(if pressed {
            NativeEvent::PointerPressed { id, x, y }
        } else {
            NativeEvent::PointerReleased { id, x, y }
        })
    }

    pub(crate) fn on_pointer_axis(&mut self, is_vertical: bool, value: f64) -> Option<NativeEvent> {
        if !is_vertical {
            return None;
        }
        let id = self.pointer_focus?;
        let (x, y) = self.pointer_pos;
        Some(NativeEvent::Wheel {
            id,
            x,
            y,
            delta_y: value as f32,
        })
    }

    pub(crate) fn on_keyboard_enter(&mut self, window: WindowId) -> ShellEvent {
        self.keyboard_focus = Some(window);
        ShellEvent::FocusChanged {
            id: window,
            focused: true,
        }
    }

    pub(crate) fn on_keyboard_leave(&mut self, window: WindowId) -> Option<ShellEvent> {
        if self.keyboard_focus == Some(window) {
            self.keyboard_focus = None;
            self.pressed_keys.clear();
            Some(ShellEvent::FocusChanged {
                id: window,
                focused: false,
            })
        } else {
            None
        }
    }

    pub(crate) fn on_keyboard_modifiers(&mut self, depressed: u32, latched: u32, locked: u32) {
        let active = depressed | latched | locked;
        let mut bits = KeyModifiers::NONE;
        if (active & XKB_MOD_SHIFT) != 0 {
            bits |= KeyModifiers::SHIFT;
        }
        if (active & XKB_MOD_CTRL) != 0 {
            bits |= KeyModifiers::CTRL;
        }
        if (active & XKB_MOD_ALT) != 0 {
            bits |= KeyModifiers::ALT;
        }
        if (active & XKB_MOD_SUPER) != 0 {
            bits |= KeyModifiers::META;
        }
        self.modifiers = KeyModifiers::from_bits(bits);
    }

    pub(crate) fn on_keyboard_repeat_info(&mut self, rate: i32, delay_ms: i32) {
        self.repeat_rate = rate.max(0);
        self.repeat_delay_ms = delay_ms.max(0);
    }

    /// 处理 `wl_keyboard.key` 并返回可选的 `(Option<NativeEvent>, Option<ShellEvent>)`。
    pub(crate) fn on_keyboard_key(
        &mut self,
        keycode: u32,
        pressed: bool,
    ) -> (Option<NativeEvent>, Option<ShellEvent>) {
        self.update_modifier_from_key(keycode, pressed);
        if pressed {
            if !self.pressed_keys.contains(&keycode) {
                self.pressed_keys.push(keycode);
            }
        } else {
            self.pressed_keys.retain(|&k| k != keycode);
        }
        let Some(id) = self.keyboard_focus else {
            return (None, None);
        };
        let shift = self.modifiers.contains(KeyModifiers::SHIFT);
        let shortcut = self.modifiers.contains(KeyModifiers::CTRL)
            || self.modifiers.contains(KeyModifiers::ALT)
            || self.modifiers.contains(KeyModifiers::META);

        let native = evdev_key_to_native(keycode).map(|key| {
            if pressed {
                NativeEvent::KeyPressed { id, key, shift }
            } else {
                NativeEvent::KeyReleased { id, key, shift }
            }
        });
        let shell = if pressed && !shortcut {
            evdev_key_to_ascii(keycode, shift).map(|ch| ShellEvent::TextInput {
                id,
                text: ch.to_string(),
            })
        } else {
            None
        };
        (native, shell)
    }

    fn update_modifier_from_key(&mut self, keycode: u32, pressed: bool) {
        let mask = match keycode {
            EVDEV_KEY_LEFTSHIFT | EVDEV_KEY_RIGHTSHIFT => KeyModifiers::SHIFT,
            EVDEV_KEY_LEFTCTRL | EVDEV_KEY_RIGHTCTRL => KeyModifiers::CTRL,
            EVDEV_KEY_LEFTALT | EVDEV_KEY_RIGHTALT => KeyModifiers::ALT,
            EVDEV_KEY_LEFTMETA | EVDEV_KEY_RIGHTMETA => KeyModifiers::META,
            _ => return,
        };
        let mut bits = self.modifiers.bits();
        if pressed {
            bits |= mask;
        } else {
            bits &= !mask;
        }
        self.modifiers = KeyModifiers::from_bits(bits);
    }

    pub(crate) const fn modifiers(&self) -> KeyModifiers {
        self.modifiers
    }

    pub(crate) fn set_modifiers(&mut self, modifiers: KeyModifiers) {
        self.modifiers = modifiers;
    }

    pub(crate) const fn last_pointer_button(&self) -> Option<PointerButton> {
        self.last_pointer_button
    }

    pub(crate) fn set_pointer_button(&mut self, button: PointerButton) {
        self.last_pointer_button = Some(button);
    }

    #[cfg(test)]
    pub(crate) const fn repeat_info(&self) -> (i32, i32) {
        (self.repeat_rate, self.repeat_delay_ms)
    }
}

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
mod wire {
    use std::collections::{BTreeMap, HashMap};
    use std::fs::{File, OpenOptions};
    use std::io::{ErrorKind, Seek, SeekFrom, Write};
    use std::os::fd::AsFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    use forma_kernel::{FormaError, Rect};
    use forma_runtime::native::NativeEvent;
    use forma_runtime::{ShellEvent, WindowId};
    use wayland_client::backend::WaylandError;
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    };
    use wayland_client::{
        Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle, WEnum,
    };
    use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

    use super::{
        DoubleBufferTracker, MAX_RETIRED_SHM_POOLS, RetiredPoolQueue, WaylandConfigureState,
        WaylandProtocolState, WaylandSeatState, clip_damage_rect, is_fatal_wayland_io_kind,
        rgba_to_argb8888_into, validate_xdg_runtime_dir,
    };

    static SHM_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

    pub(super) fn is_fatal_wayland_error(err: &WaylandError) -> bool {
        match err {
            WaylandError::Io(io_err) => is_fatal_wayland_io_kind(io_err.kind()),
            WaylandError::Protocol(_) => true,
        }
    }

    pub(super) fn is_fatal_dispatch_error(err: &DispatchError) -> bool {
        match err {
            DispatchError::BadMessage { .. } => true,
            DispatchError::Backend(backend_err) => is_fatal_wayland_error(backend_err),
        }
    }

    pub(super) struct ShmPoolResource {
        file: File,
        pool: wl_shm_pool::WlShmPool,
    }

    fn destroy_retired_buffer(buf: wl_buffer::WlBuffer) {
        buf.destroy();
    }

    fn destroy_retired_pool(res: ShmPoolResource) {
        res.pool.destroy();
        drop(res.file);
    }

    /// `wl_buffer` user data identifying which window, slot, and pool generation owns it.
    #[derive(Clone, Copy, Debug)]
    pub(super) struct BufferSlotKey {
        window: WindowId,
        slot: usize,
        generation: u64,
    }

    /// Double-buffered `wl_shm_pool` backed by an unlinked tempfile inside `XDG_RUNTIME_DIR`.
    pub(super) struct DoubleShmPool {
        resource: Option<ShmPoolResource>,
        width: u32,
        height: u32,
        stride: usize,
        slot_size: usize,
        buffers: [Option<wl_buffer::WlBuffer>; 2],
        tracker: DoubleBufferTracker,
        scratch: Vec<u8>,
        destroyed: bool,
    }

    impl DoubleShmPool {
        fn create(
            shm: &wl_shm::WlShm,
            qh: &QueueHandle<DispatchState>,
            width: u32,
            height: u32,
            stride: usize,
            generation: u64,
        ) -> Result<Self, FormaError> {
            let slot_size = usize::try_from(height)
                .ok()
                .and_then(|h| stride.checked_mul(h))
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: "Wayland SHM slot size overflow".to_owned(),
                })?;
            let pool_bytes =
                slot_size
                    .checked_mul(2)
                    .ok_or_else(|| FormaError::InvalidOperation {
                        reason: "Wayland double-buffer SHM pool size overflow".to_owned(),
                    })?;
            let pool_i32 = i32::try_from(pool_bytes).map_err(|_| FormaError::InvalidOperation {
                reason: format!("Wayland SHM pool size {pool_bytes} exceeds i32::MAX"),
            })?;
            if pool_i32 <= 0 {
                return Err(FormaError::InvalidOperation {
                    reason: "Wayland SHM pool size must be positive".to_owned(),
                });
            }

            let file = create_unlinked_shm_file(pool_bytes as u64)?;
            let pool = shm.create_pool(file.as_fd(), pool_i32, qh, ());
            Ok(Self {
                resource: Some(ShmPoolResource { file, pool }),
                width,
                height,
                stride,
                slot_size,
                buffers: [None, None],
                tracker: DoubleBufferTracker::new(generation),
                scratch: Vec::with_capacity(slot_size),
                destroyed: false,
            })
        }

        fn matches_geometry(&self, width: u32, height: u32, stride: usize) -> bool {
            self.width == width && self.height == height && self.stride == stride
        }

        fn has_live_busy_buffer(&self) -> bool {
            (0..2).any(|slot| self.tracker.is_in_use(slot) && self.buffers[slot].is_some())
        }

        fn write_next_buffer(
            &mut self,
            window: WindowId,
            rgba: &[u8],
            qh: &QueueHandle<DispatchState>,
        ) -> Result<Option<wl_buffer::WlBuffer>, FormaError> {
            let Some(slot) = self.tracker.acquire_free_slot() else {
                return Ok(None);
            };
            let offset_bytes =
                slot.checked_mul(self.slot_size)
                    .ok_or_else(|| FormaError::InvalidOperation {
                        reason: "Wayland SHM slot offset overflow".to_owned(),
                    })?;
            let offset_i32 =
                i32::try_from(offset_bytes).map_err(|_| FormaError::InvalidOperation {
                    reason: "Wayland SHM slot offset exceeds i32::MAX".to_owned(),
                })?;
            let w_i32 = i32::try_from(self.width).map_err(|_| FormaError::InvalidOperation {
                reason: "Wayland SHM width exceeds i32::MAX".to_owned(),
            })?;
            let h_i32 = i32::try_from(self.height).map_err(|_| FormaError::InvalidOperation {
                reason: "Wayland SHM height exceeds i32::MAX".to_owned(),
            })?;
            let stride_i32 =
                i32::try_from(self.stride).map_err(|_| FormaError::InvalidOperation {
                    reason: "Wayland SHM stride exceeds i32::MAX".to_owned(),
                })?;

            let Some(resource) = self.resource.as_mut() else {
                let _ = self.tracker.release_slot(slot, self.tracker.generation());
                return Err(FormaError::InvalidOperation {
                    reason: "Wayland SHM pool is no longer active".to_owned(),
                });
            };

            rgba_to_argb8888_into(&rgba[..self.slot_size], &mut self.scratch);
            if let Err(err) = resource
                .file
                .seek(SeekFrom::Start(offset_bytes as u64))
                .and_then(|_| resource.file.write_all(&self.scratch))
            {
                let _ = self.tracker.release_slot(slot, self.tracker.generation());
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland SHM tempfile write failed: {err}"),
                });
            }

            if self.buffers[slot].is_none() {
                let buf = resource.pool.create_buffer(
                    offset_i32,
                    w_i32,
                    h_i32,
                    stride_i32,
                    wl_shm::Format::Argb8888,
                    qh,
                    BufferSlotKey {
                        window,
                        slot,
                        generation: self.tracker.generation(),
                    },
                );
                self.buffers[slot] = Some(buf);
            }
            Ok(self.buffers[slot].clone())
        }

        fn retire_into(
            &mut self,
            queue: &mut RetiredPoolQueue<wl_buffer::WlBuffer, ShmPoolResource>,
        ) -> Result<(), FormaError> {
            if self.destroyed {
                return Ok(());
            }
            if !self.has_live_busy_buffer() {
                self.destroy_objects();
                return Ok(());
            }
            if !queue.can_retire() {
                return Err(FormaError::InvalidOperation {
                    reason:
                        "Wayland SHM retired pool limit reached; waiting for compositor wl_buffer.release"
                            .to_owned(),
                });
            }
            let Some(resource) = self.resource.take() else {
                self.destroyed = true;
                return Ok(());
            };
            let buffers = [self.buffers[0].take(), self.buffers[1].take()];
            match queue.try_retire(
                self.tracker,
                buffers,
                resource,
                destroy_retired_buffer,
                destroy_retired_pool,
            ) {
                Ok(()) => {
                    self.destroyed = true;
                    Ok(())
                }
                Err((_tracker, returned_bufs, returned_res)) => {
                    self.buffers = returned_bufs;
                    self.resource = Some(returned_res);
                    Err(FormaError::InvalidOperation {
                        reason:
                            "Wayland SHM retired pool limit reached; waiting for compositor wl_buffer.release"
                                .to_owned(),
                    })
                }
            }
        }

        fn destroy_objects(&mut self) {
            if self.destroyed {
                return;
            }
            self.destroyed = true;
            for slot in &mut self.buffers {
                if let Some(buf) = slot.take() {
                    buf.destroy();
                }
            }
            if let Some(res) = self.resource.take() {
                destroy_retired_pool(res);
            }
        }
    }

    impl Drop for DoubleShmPool {
        fn drop(&mut self) {
            self.destroy_objects();
        }
    }

    fn create_unlinked_shm_file(len: u64) -> Result<File, FormaError> {
        let runtime_dir = std::env::var("XDG_RUNTIME_DIR").ok();
        let base_dir = validate_xdg_runtime_dir(runtime_dir.as_deref())?;
        let pid = std::process::id();
        for _ in 0..16 {
            let seq = SHM_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = base_dir.join(format!("forma-wl-shm-{pid}-{seq}"));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => {
                    // Unlink immediately so the backing file leaves no stale entry on exit/crash.
                    if let Err(err) = std::fs::remove_file(&path) {
                        drop(file);
                        return Err(FormaError::InvalidOperation {
                            reason: format!(
                                "Failed to unlink Wayland SHM tempfile '{}': {err}",
                                path.display()
                            ),
                        });
                    }
                    file.set_len(len)
                        .map_err(|err| FormaError::InvalidOperation {
                            reason: format!(
                                "Failed to size Wayland SHM tempfile to {len} bytes: {err}"
                            ),
                        })?;
                    return Ok(file);
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(FormaError::InvalidOperation {
                        reason: format!(
                            "Failed to create Wayland SHM tempfile in '{}': {err}",
                            base_dir.display()
                        ),
                    });
                }
            }
        }
        Err(FormaError::InvalidOperation {
            reason: "Exhausted attempts creating unique Wayland SHM tempfile".to_owned(),
        })
    }

    pub(super) struct WireWindow {
        wl_surface: wl_surface::WlSurface,
        xdg_surface: xdg_surface::XdgSurface,
        xdg_toplevel: xdg_toplevel::XdgToplevel,
        pool: Option<DoubleShmPool>,
        retired_pools: RetiredPoolQueue<wl_buffer::WlBuffer, ShmPoolResource>,
        pool_gen: u64,
        configure: WaylandConfigureState,
        width: u32,
        height: u32,
        scale_factor: f32,
    }

    impl WireWindow {
        fn destroy(&mut self) {
            // Destroy surface roles before backing buffers/pools so no attached buffer is freed early.
            self.xdg_toplevel.destroy();
            self.xdg_surface.destroy();
            self.wl_surface.destroy();
            if let Some(mut pool) = self.pool.take() {
                pool.destroy_objects();
            }
            self.retired_pools
                .destroy_all(destroy_retired_buffer, destroy_retired_pool);
        }
    }

    /// Internal `wayland-client` event dispatch state.
    pub(super) struct DispatchState {
        pub(super) seat_state: WaylandSeatState,
        pub(super) surface_to_window: HashMap<wayland_client::backend::ObjectId, WindowId>,
        pub(super) windows: BTreeMap<u64, WireWindow>,
        pub(super) shell_events: Vec<ShellEvent>,
        pub(super) native_events: Vec<NativeEvent>,
        pointer: Option<wl_pointer::WlPointer>,
        keyboard: Option<wl_keyboard::WlKeyboard>,
    }

    impl DispatchState {
        fn new() -> Self {
            Self {
                seat_state: WaylandSeatState::new(),
                surface_to_window: HashMap::new(),
                windows: BTreeMap::new(),
                shell_events: Vec::new(),
                native_events: Vec::new(),
                pointer: None,
                keyboard: None,
            }
        }

        fn register_surface(&mut self, surface: &wl_surface::WlSurface, id: WindowId) {
            self.surface_to_window.insert(surface.id(), id);
        }

        fn unregister_surface(&mut self, surface: &wl_surface::WlSurface) {
            self.surface_to_window.remove(&surface.id());
        }
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for DispatchState {
        fn event(
            _state: &mut Self,
            _proxy: &wl_registry::WlRegistry,
            _event: wl_registry::Event,
            _data: &GlobalListContents,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_compositor::WlCompositor, ()> for DispatchState {
        fn event(
            _state: &mut Self,
            _proxy: &wl_compositor::WlCompositor,
            _event: wl_compositor::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_shm::WlShm, ()> for DispatchState {
        fn event(
            _state: &mut Self,
            _proxy: &wl_shm::WlShm,
            _event: wl_shm::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_shm_pool::WlShmPool, ()> for DispatchState {
        fn event(
            _state: &mut Self,
            _proxy: &wl_shm_pool::WlShmPool,
            _event: wl_shm_pool::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_buffer::WlBuffer, BufferSlotKey> for DispatchState {
        fn event(
            state: &mut Self,
            proxy: &wl_buffer::WlBuffer,
            event: wl_buffer::Event,
            data: &BufferSlotKey,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            if !matches!(event, wl_buffer::Event::Release) {
                return;
            }
            let Some(win) = state.windows.get_mut(&data.window.0) else {
                return;
            };
            if let Some(pool) = win.pool.as_mut()
                && pool.tracker.release_slot(data.slot, data.generation)
            {
                return;
            }
            let proxy_id = proxy.id();
            let _ = win.retired_pools.release(
                data.slot,
                data.generation,
                |buf| buf.id() == proxy_id,
                destroy_retired_buffer,
                destroy_retired_pool,
            );
        }
    }

    impl Dispatch<wl_surface::WlSurface, WindowId> for DispatchState {
        fn event(
            _state: &mut Self,
            _proxy: &wl_surface::WlSurface,
            _event: wl_surface::Event,
            _data: &WindowId,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<wl_seat::WlSeat, ()> for DispatchState {
        fn event(
            state: &mut Self,
            seat: &wl_seat::WlSeat,
            event: wl_seat::Event,
            _data: &(),
            _conn: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_seat::Event::Capabilities {
                capabilities: WEnum::Value(caps),
            } = event
            {
                if caps.contains(wl_seat::Capability::Pointer) {
                    if state.pointer.is_none() {
                        state.pointer = Some(seat.get_pointer(qh, ()));
                    }
                } else if let Some(pointer) = state.pointer.take() {
                    pointer.release();
                }

                if caps.contains(wl_seat::Capability::Keyboard) {
                    if state.keyboard.is_none() {
                        state.keyboard = Some(seat.get_keyboard(qh, ()));
                    }
                } else if let Some(keyboard) = state.keyboard.take() {
                    keyboard.release();
                }
            }
        }
    }

    impl Dispatch<wl_pointer::WlPointer, ()> for DispatchState {
        fn event(
            state: &mut Self,
            _proxy: &wl_pointer::WlPointer,
            event: wl_pointer::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            match event {
                wl_pointer::Event::Enter {
                    surface,
                    surface_x,
                    surface_y,
                    ..
                } => {
                    if let Some(&win_id) = state.surface_to_window.get(&surface.id()) {
                        let ev = state
                            .seat_state
                            .on_pointer_enter(win_id, surface_x, surface_y);
                        state.native_events.push(ev);
                    }
                }
                wl_pointer::Event::Leave { surface, .. } => {
                    if let Some(&win_id) = state.surface_to_window.get(&surface.id()) {
                        state.seat_state.on_pointer_leave(win_id);
                    }
                }
                wl_pointer::Event::Motion {
                    surface_x,
                    surface_y,
                    ..
                } => {
                    if let Some(ev) = state.seat_state.on_pointer_motion(surface_x, surface_y) {
                        state.native_events.push(ev);
                    }
                }
                wl_pointer::Event::Button {
                    button,
                    state: WEnum::Value(btn_state),
                    ..
                } => {
                    let pressed = matches!(btn_state, wl_pointer::ButtonState::Pressed);
                    if let Some(ev) = state.seat_state.on_pointer_button(button, pressed) {
                        state.native_events.push(ev);
                    }
                }
                wl_pointer::Event::Axis {
                    axis: WEnum::Value(axis),
                    value,
                    ..
                } => {
                    let is_vertical = matches!(axis, wl_pointer::Axis::VerticalScroll);
                    if let Some(ev) = state.seat_state.on_pointer_axis(is_vertical, value) {
                        state.native_events.push(ev);
                    }
                }
                _ => {}
            }
        }
    }

    impl Dispatch<wl_keyboard::WlKeyboard, ()> for DispatchState {
        fn event(
            state: &mut Self,
            _proxy: &wl_keyboard::WlKeyboard,
            event: wl_keyboard::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            match event {
                wl_keyboard::Event::Enter { surface, .. } => {
                    if let Some(&win_id) = state.surface_to_window.get(&surface.id()) {
                        let ev = state.seat_state.on_keyboard_enter(win_id);
                        state.shell_events.push(ev);
                    }
                }
                wl_keyboard::Event::Leave { surface, .. } => {
                    if let Some(&win_id) = state.surface_to_window.get(&surface.id())
                        && let Some(ev) = state.seat_state.on_keyboard_leave(win_id)
                    {
                        state.shell_events.push(ev);
                    }
                }
                wl_keyboard::Event::Modifiers {
                    mods_depressed,
                    mods_latched,
                    mods_locked,
                    ..
                } => {
                    state.seat_state.on_keyboard_modifiers(
                        mods_depressed,
                        mods_latched,
                        mods_locked,
                    );
                }
                wl_keyboard::Event::RepeatInfo { rate, delay } => {
                    state.seat_state.on_keyboard_repeat_info(rate, delay);
                }
                wl_keyboard::Event::Key {
                    key,
                    state: WEnum::Value(key_state),
                    ..
                } => {
                    let pressed = matches!(key_state, wl_keyboard::KeyState::Pressed);
                    let (native, shell) = state.seat_state.on_keyboard_key(key, pressed);
                    if let Some(ev) = native {
                        state.native_events.push(ev);
                    }
                    if let Some(ev) = shell {
                        state.shell_events.push(ev);
                    }
                }
                _ => {}
            }
        }
    }

    impl Dispatch<xdg_wm_base::XdgWmBase, ()> for DispatchState {
        fn event(
            _state: &mut Self,
            wm_base: &xdg_wm_base::XdgWmBase,
            event: xdg_wm_base::Event,
            _data: &(),
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            if let xdg_wm_base::Event::Ping { serial } = event {
                wm_base.pong(serial);
            }
        }
    }

    impl Dispatch<xdg_surface::XdgSurface, WindowId> for DispatchState {
        fn event(
            state: &mut Self,
            xdg_surface: &xdg_surface::XdgSurface,
            event: xdg_surface::Event,
            &window_id: &WindowId,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            if let xdg_surface::Event::Configure { serial } = event {
                let Some(win) = state.windows.get_mut(&window_id.0) else {
                    xdg_surface.ack_configure(serial);
                    return;
                };
                let (ack, resized) = win.configure.on_surface_configure(serial);
                xdg_surface.ack_configure(ack);
                if let Some((w, h)) = resized
                    && (w != win.width || h != win.height)
                {
                    win.width = w;
                    win.height = h;
                    state.shell_events.push(ShellEvent::Resized {
                        id: window_id,
                        width: w,
                        height: h,
                        scale_factor: win.scale_factor,
                    });
                }
            }
        }
    }

    impl Dispatch<xdg_toplevel::XdgToplevel, WindowId> for DispatchState {
        fn event(
            state: &mut Self,
            _toplevel: &xdg_toplevel::XdgToplevel,
            event: xdg_toplevel::Event,
            &window_id: &WindowId,
            _conn: &Connection,
            _qh: &QueueHandle<Self>,
        ) {
            match event {
                xdg_toplevel::Event::Configure { width, height, .. } => {
                    if let Some(win) = state.windows.get_mut(&window_id.0) {
                        win.configure.on_toplevel_configure(width, height);
                    }
                }
                xdg_toplevel::Event::Close => {
                    if let Some(win) = state.windows.get_mut(&window_id.0) {
                        win.configure.on_close();
                    }
                    state
                        .shell_events
                        .push(ShellEvent::CloseRequested { id: window_id });
                }
                _ => {}
            }
        }
    }

    /// Safe `wayland-client` + `xdg_shell` connection wrapper.
    pub(super) struct WaylandClient {
        conn: Connection,
        queue: EventQueue<DispatchState>,
        qh: QueueHandle<DispatchState>,
        compositor: wl_compositor::WlCompositor,
        shm: wl_shm::WlShm,
        wm_base: xdg_wm_base::XdgWmBase,
        _seat: Option<wl_seat::WlSeat>,
        disconnected: bool,
        pub(super) state: DispatchState,
    }

    impl std::fmt::Debug for WaylandClient {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("WaylandClient")
                .field("windows", &self.state.windows.len())
                .finish_non_exhaustive()
        }
    }

    impl WaylandClient {
        pub(super) fn connect_and_bind(
            socket_path: &Path,
        ) -> Result<(Self, WaylandProtocolState), FormaError> {
            let stream = UnixStream::connect(socket_path).map_err(|err| {
                forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    format!(
                        "Failed to connect Wayland socket '{}': {err}",
                        socket_path.display()
                    ),
                )
            })?;
            let conn = Connection::from_socket(stream).map_err(|err| {
                forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    format!("Failed to initialize wayland-client connection: {err}"),
                )
            })?;
            let mut state = DispatchState::new();
            let (globals, mut queue) =
                registry_queue_init::<DispatchState>(&conn).map_err(|err| {
                    forma_runtime::capability_denied(
                        "shell.linux.wayland",
                        format!("Failed to initialize Wayland registry: {err}"),
                    )
                })?;
            let qh = queue.handle();

            let compositor: wl_compositor::WlCompositor =
                globals.bind(&qh, 1..=4, ()).map_err(|err| {
                    forma_runtime::capability_denied(
                        "shell.linux.wayland",
                        format!("Wayland compositor missing required global wl_compositor: {err}"),
                    )
                })?;
            let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(|err| {
                forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    format!("Wayland compositor missing required global wl_shm: {err}"),
                )
            })?;
            let wm_base: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=5, ()).map_err(|err| {
                forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    format!("Wayland compositor missing required global xdg_wm_base: {err}"),
                )
            })?;

            let seat: Option<wl_seat::WlSeat> = globals.bind(&qh, 1..=7, ()).ok();
            let has_text_input = globals.contents().with_list(|list| {
                list.iter()
                    .any(|g| g.interface == "zwp_text_input_manager_v3")
            });
            let has_data_device = globals
                .contents()
                .with_list(|list| list.iter().any(|g| g.interface == "wl_data_device_manager"));

            queue.roundtrip(&mut state).map_err(|err| {
                forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    format!("Wayland initial roundtrip failed: {err}"),
                )
            })?;

            let proto = WaylandProtocolState {
                compositor: true,
                xdg_wm_base: true,
                seat: seat.is_some(),
                text_input_v3: has_text_input,
                data_device_manager: has_data_device,
                logical_width: 0,
                logical_height: 0,
                scale_factor: 1,
            };
            Ok((
                Self {
                    conn,
                    queue,
                    qh,
                    compositor,
                    shm,
                    wm_base,
                    _seat: seat,
                    disconnected: false,
                    state,
                },
                proto,
            ))
        }

        pub(super) fn create_toplevel(
            &mut self,
            window_id: WindowId,
            title: &str,
            width: u32,
            height: u32,
            scale_factor: f32,
        ) -> Result<(), FormaError> {
            let wl_surface = self.compositor.create_surface(&self.qh, window_id);
            let xdg_surface = self
                .wm_base
                .get_xdg_surface(&wl_surface, &self.qh, window_id);
            let xdg_toplevel = xdg_surface.get_toplevel(&self.qh, window_id);
            xdg_toplevel.set_title(title.to_owned());
            // Initial empty commit triggers xdg_surface.configure per xdg-shell specification.
            wl_surface.commit();

            self.state.register_surface(&wl_surface, window_id);
            self.state.windows.insert(
                window_id.0,
                WireWindow {
                    wl_surface,
                    xdg_surface,
                    xdg_toplevel,
                    pool: None,
                    retired_pools: RetiredPoolQueue::new(MAX_RETIRED_SHM_POOLS),
                    pool_gen: 0,
                    configure: WaylandConfigureState::default(),
                    width: width.max(1),
                    height: height.max(1),
                    scale_factor,
                },
            );

            if let Err(err) = self.queue.roundtrip(&mut self.state) {
                self.destroy_window(window_id);
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland xdg_toplevel initial roundtrip failed: {err}"),
                });
            }
            Ok(())
        }

        pub(super) fn set_title(&self, window_id: WindowId, title: &str) {
            if let Some(win) = self.state.windows.get(&window_id.0) {
                win.xdg_toplevel.set_title(title.to_owned());
                let _ = self.conn.flush();
            }
        }

        pub(super) const fn is_disconnected(&self) -> bool {
            self.disconnected
        }

        fn roundtrip_checked(&mut self) -> Result<(), FormaError> {
            if let Err(err) = self.queue.roundtrip(&mut self.state) {
                if is_fatal_dispatch_error(&err) {
                    self.disconnected = true;
                }
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland roundtrip failed: {err}"),
                });
            }
            Ok(())
        }

        fn rotate_pool_and_write(
            &mut self,
            window_id: WindowId,
            rgba: &[u8],
            width: u32,
            height: u32,
            stride: usize,
        ) -> Result<wl_buffer::WlBuffer, FormaError> {
            let (next_gen, needs_retire_capacity) = {
                let win = self.state.windows.get(&window_id.0).ok_or_else(|| {
                    FormaError::InvalidOperation {
                        reason: format!("Wayland wire window {window_id:?} not found"),
                    }
                })?;
                let old_busy = win
                    .pool
                    .as_ref()
                    .is_some_and(DoubleShmPool::has_live_busy_buffer);
                (
                    win.pool_gen.saturating_add(1),
                    old_busy && !win.retired_pools.can_retire(),
                )
            };
            if needs_retire_capacity {
                return Err(FormaError::InvalidOperation {
                    reason:
                        "Wayland SHM retired pool limit reached; waiting for compositor wl_buffer.release"
                            .to_owned(),
                });
            }

            let mut fresh =
                DoubleShmPool::create(&self.shm, &self.qh, width, height, stride, next_gen)?;
            let buf = fresh
                .write_next_buffer(window_id, rgba, &self.qh)?
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: "Wayland double-buffered SHM pool failed to acquire a free buffer"
                        .to_owned(),
                })?;

            let win = self.state.windows.get_mut(&window_id.0).ok_or_else(|| {
                FormaError::InvalidOperation {
                    reason: format!("Wayland wire window {window_id:?} not found"),
                }
            })?;
            if let Some(old_pool) = win.pool.as_mut() {
                old_pool.retire_into(&mut win.retired_pools)?;
            }
            win.pool_gen = next_gen;
            win.pool = Some(fresh);
            Ok(buf)
        }

        pub(super) fn commit_shm_frame(
            &mut self,
            window_id: WindowId,
            rgba: &[u8],
            width: u32,
            height: u32,
            stride: usize,
            damage: &[Rect],
        ) -> Result<(), FormaError> {
            let w_i32 = i32::try_from(width).map_err(|_| FormaError::InvalidOperation {
                reason: format!("Wayland frame width {width} exceeds i32::MAX"),
            })?;
            let h_i32 = i32::try_from(height).map_err(|_| FormaError::InvalidOperation {
                reason: format!("Wayland frame height {height} exceeds i32::MAX"),
            })?;

            // Collect any pending wl_buffer.release events before acquiring a slot.
            self.dispatch_nonblocking()?;

            let compositor_version = self.compositor.version();
            let (needs_new_pool, retire_full_for_busy_old) = {
                let win = self.state.windows.get(&window_id.0).ok_or_else(|| {
                    FormaError::InvalidOperation {
                        reason: format!("Wayland wire window {window_id:?} not found"),
                    }
                })?;
                let needs_new = win
                    .pool
                    .as_ref()
                    .is_none_or(|p| !p.matches_geometry(width, height, stride));
                let old_busy = win
                    .pool
                    .as_ref()
                    .is_some_and(DoubleShmPool::has_live_busy_buffer);
                (needs_new, old_busy && !win.retired_pools.can_retire())
            };

            let buffer = if needs_new_pool {
                if retire_full_for_busy_old {
                    // Give the compositor one sync roundtrip to release retired buffers first.
                    self.roundtrip_checked()?;
                }
                self.rotate_pool_and_write(window_id, rgba, width, height, stride)?
            } else {
                let acquired = {
                    let win = self.state.windows.get_mut(&window_id.0).ok_or_else(|| {
                        FormaError::InvalidOperation {
                            reason: format!("Wayland wire window {window_id:?} not found"),
                        }
                    })?;
                    match win.pool.as_mut() {
                        Some(pool) => pool.write_next_buffer(window_id, rgba, &self.qh)?,
                        None => None,
                    }
                };
                if let Some(buf) = acquired {
                    buf
                } else {
                    // Give the compositor one sync roundtrip to emit wl_buffer.release before rotating.
                    self.roundtrip_checked()?;
                    let retried = {
                        let win = self.state.windows.get_mut(&window_id.0).ok_or_else(|| {
                            FormaError::InvalidOperation {
                                reason: format!("Wayland wire window {window_id:?} not found"),
                            }
                        })?;
                        match win.pool.as_mut() {
                            Some(pool) => pool.write_next_buffer(window_id, rgba, &self.qh)?,
                            None => None,
                        }
                    };
                    match retried {
                        Some(buf) => buf,
                        None => {
                            self.rotate_pool_and_write(window_id, rgba, width, height, stride)?
                        }
                    }
                }
            };

            let win = self.state.windows.get_mut(&window_id.0).ok_or_else(|| {
                FormaError::InvalidOperation {
                    reason: format!("Wayland wire window {window_id:?} not found"),
                }
            })?;

            win.wl_surface.attach(Some(&buffer), 0, 0);
            if damage.is_empty() {
                send_damage(&win.wl_surface, compositor_version, 0, 0, w_i32, h_i32);
            } else {
                for &rect in damage {
                    if let Some((x, y, w, h)) = clip_damage_rect(rect, w_i32, h_i32) {
                        send_damage(&win.wl_surface, compositor_version, x, y, w, h);
                    }
                }
            }
            win.wl_surface.commit();
            self.conn.flush().map_err(|err| {
                if is_fatal_wayland_error(&err) {
                    self.disconnected = true;
                }
                FormaError::InvalidOperation {
                    reason: format!("Wayland connection flush failed: {err}"),
                }
            })?;
            Ok(())
        }

        pub(super) fn destroy_window(&mut self, window_id: WindowId) {
            if let Some(mut win) = self.state.windows.remove(&window_id.0) {
                self.state.unregister_surface(&win.wl_surface);
                win.destroy();
                let _ = self.conn.flush();
            }
        }

        pub(super) fn dispatch_nonblocking(&mut self) -> Result<(), FormaError> {
            if let Err(err) = self.queue.dispatch_pending(&mut self.state)
                && is_fatal_dispatch_error(&err)
            {
                self.disconnected = true;
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland event dispatch failed: {err}"),
                });
            }
            if let Err(err) = self.conn.flush()
                && is_fatal_wayland_error(&err)
            {
                self.disconnected = true;
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland connection flush failed: {err}"),
                });
            }
            if let Some(guard) = self.conn.prepare_read()
                && let Err(err) = guard.read()
                && is_fatal_wayland_error(&err)
            {
                self.disconnected = true;
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland socket read failed: {err}"),
                });
            }
            if let Err(err) = self.queue.dispatch_pending(&mut self.state)
                && is_fatal_dispatch_error(&err)
            {
                self.disconnected = true;
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland event dispatch failed: {err}"),
                });
            }
            Ok(())
        }
    }

    impl Drop for WaylandClient {
        fn drop(&mut self) {
            let ids: Vec<u64> = self.state.windows.keys().copied().collect();
            for id in ids {
                if let Some(mut win) = self.state.windows.remove(&id) {
                    win.destroy();
                }
            }
            if let Some(pointer) = self.state.pointer.take() {
                pointer.release();
            }
            if let Some(keyboard) = self.state.keyboard.take() {
                keyboard.release();
            }
            self.wm_base.destroy();
            let _ = self.conn.flush();
        }
    }

    fn send_damage(
        surface: &wl_surface::WlSurface,
        compositor_version: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    ) {
        if compositor_version >= 4 {
            surface.damage_buffer(x, y, w, h);
        } else {
            surface.damage(x, y, w, h);
        }
    }
}

/// Wayland 全局协议绑定状态（`wl_compositor` / `xdg_wm_base` / `wl_seat` / `zwp_text_input_v3` / `wl_data_device_manager`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaylandProtocolState {
    /// `wl_compositor` 已绑定。
    pub compositor: bool,
    /// `xdg_wm_base` 已绑定。
    pub xdg_wm_base: bool,
    /// `wl_seat` 已绑定。
    pub seat: bool,
    /// `zwp_text_input_v3` 已绑定。
    pub text_input_v3: bool,
    /// `wl_data_device_manager` 已绑定。
    pub data_device_manager: bool,
    /// 逻辑宽度（dp）。
    pub logical_width: u32,
    /// 逻辑高度（dp）。
    pub logical_height: u32,
    /// 缓冲缩放倍率（`>= 1`）。
    pub scale_factor: u32,
}

impl WaylandProtocolState {
    /// 构造默认已就绪的桌面协议绑定快照。
    #[must_use]
    pub const fn desktop_defaults(width: u32, height: u32, scale_factor: u32) -> Self {
        Self {
            compositor: true,
            xdg_wm_base: true,
            seat: true,
            text_input_v3: true,
            data_device_manager: true,
            logical_width: if width == 0 { 1 } else { width },
            logical_height: if height == 0 { 1 } else { height },
            scale_factor: if scale_factor == 0 { 1 } else { scale_factor },
        }
    }

    /// 计算物理像素尺寸 `(width * scale, height * scale)`（饱和防溢出）。
    #[must_use]
    pub const fn physical_size(self) -> (u32, u32) {
        let scale = if self.scale_factor == 0 {
            1
        } else {
            self.scale_factor
        };
        (
            self.logical_width.saturating_mul(scale),
            self.logical_height.saturating_mul(scale),
        )
    }

    /// 核心显示协议是否完备。
    #[must_use]
    pub const fn is_ready(self) -> bool {
        self.compositor && self.xdg_wm_base
    }
}

/// 轻量 `wl_shm` 像素缓冲生命周期与脏区队列（无 GTK4/GLib/Pango 依赖）。
#[derive(Debug, Default)]
pub struct WaylandShmBuffer {
    width: u32,
    height: u32,
    stride: usize,
    pixels: Vec<u8>,
    damage: Vec<Rect>,
    commit_count: u64,
}

impl WaylandShmBuffer {
    /// 构造指定物理像素尺寸的 SHM 缓冲。
    ///
    /// # Errors
    /// 尺寸为 0 或字节数溢出时返回 [`FormaError::InvalidOperation`]。
    pub fn new(width: u32, height: u32) -> Result<Self, FormaError> {
        let mut buf = Self::default();
        buf.resize(width, height)?;
        Ok(buf)
    }

    /// 重新分配缓冲尺寸并清空旧脏区（保留已分配容量以减少堆抖动）。
    ///
    /// # Errors
    /// 尺寸为 0 或字节数溢出时返回 [`FormaError::InvalidOperation`]。
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), FormaError> {
        let stride = usize::try_from(width)
            .ok()
            .and_then(|w| w.checked_mul(4))
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Wayland SHM stride overflow".to_owned(),
            })?;
        let total = usize::try_from(height)
            .ok()
            .and_then(|h| stride.checked_mul(h))
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Wayland SHM buffer size overflow".to_owned(),
            })?;
        if width == 0 || height == 0 {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland SHM dimensions must be non-zero".to_owned(),
            });
        }
        self.width = width;
        self.height = height;
        self.stride = stride;
        self.pixels.resize(total, 0);
        self.damage.clear();
        Ok(())
    }

    /// 上传一帧 RGBA8 像素并记录脏区。
    ///
    /// # Errors
    /// 输入帧尺寸/字节长度非法时返回 [`FormaError::InvalidOperation`]。
    pub fn commit_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        damage: &[Rect],
    ) -> Result<(), FormaError> {
        self.commit_rgba_with_damage(rgba, width, height, damage, true)
    }

    fn commit_rgba_with_damage(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        damage: &[Rect],
        queue_damage: bool,
    ) -> Result<(), FormaError> {
        let (stride, expected) = checked_packed_rgba_frame("Wayland", width, height, rgba.len())?;
        if self.width != width || self.height != height || self.stride != stride {
            self.resize(width, height)?;
        }
        self.pixels[..expected].copy_from_slice(&rgba[..expected]);
        if queue_damage {
            if damage.is_empty() {
                self.damage.push(Rect {
                    x: 0.0,
                    y: 0.0,
                    width: width as f32,
                    height: height as f32,
                });
            } else {
                self.damage.extend_from_slice(damage);
            }
        } else {
            // Wire present already forwards damage directly; clear to avoid unbounded Vec growth.
            self.damage.clear();
        }
        self.commit_count = self.commit_count.saturating_add(1);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn pending_damage_len(&self) -> usize {
        self.damage.len()
    }

    #[cfg(test)]
    pub(crate) fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// 取走待提交给 `wl_surface.damage_buffer` 的脏矩形。
    pub fn take_damage(&mut self) -> Vec<Rect> {
        core::mem::take(&mut self.damage)
    }

    /// 当前物理像素尺寸。
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// 当前行字节跨距。
    #[must_use]
    pub const fn stride(&self) -> usize {
        self.stride
    }

    /// 缓冲字节总数。
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.pixels.len()
    }

    /// 累计提交帧数。
    #[must_use]
    pub const fn commit_count(&self) -> u64 {
        self.commit_count
    }
}

/// 轻量 Wayland 窗口表面（纯安全 `wayland-client` + `xdg_shell`，双缓冲 `wl_shm` 呈现）。
pub struct WaylandWindowSurface {
    core: SurfaceCore<WaylandShmBuffer>,
    protocol: WaylandProtocolState,
    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    wire: Option<wire::WaylandClient>,
    wire_frames_committed: u64,
    ime: ImeBridgeState,
    vsync: VsyncScheduler,
    seat: WaylandSeatState,
    active_touches: TouchBatch,
    clipboard: Option<String>,
    clipboard_authorized: bool,
    file_dialog_authorized: bool,
    pending_ax_actions: Vec<(NodeId, AxAction)>,
    pending_ime_events: Vec<ImeEvent>,
}

impl Default for WaylandWindowSurface {
    fn default() -> Self {
        Self::new()
    }
}

impl WaylandWindowSurface {
    /// 构造未连接的 Wayland 表面（`capabilities()` 为 [`PlatformCapabilities::NONE`]）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            core: SurfaceCore::new(),
            protocol: WaylandProtocolState::default(),
            #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
            wire: None,
            wire_frames_committed: 0,
            ime: ImeBridgeState::new(),
            vsync: VsyncScheduler::new(60),
            seat: WaylandSeatState::new(),
            active_touches: TouchBatch::new(),
            clipboard: None,
            clipboard_authorized: true,
            file_dialog_authorized: false,
            pending_ax_actions: Vec::new(),
            pending_ime_events: Vec::new(),
        }
    }

    /// 尝试按环境变量（`WAYLAND_DISPLAY` / `XDG_RUNTIME_DIR`）连接真实 Wayland compositor。
    ///
    /// # Errors
    /// 未检测到 `WAYLAND_DISPLAY`、socket 不可达、缺少必需全局协议或当前目标未启用
    /// `target_os = "linux" + linux-wayland` 时返回 [`FormaError::CapabilityDenied`]。
    pub fn connect_display() -> Result<Self, FormaError> {
        let display = std::env::var("WAYLAND_DISPLAY").ok();
        let runtime_dir = std::env::var("XDG_RUNTIME_DIR").ok();
        Self::connect_display_with(display.as_deref(), runtime_dir.as_deref())
    }

    /// 使用显式 `display` 与 `runtime_dir` 连接真实 Wayland compositor（便于无全局状态单测）。
    ///
    /// # Errors
    /// 参数为空、相对路径缺少 `runtime_dir`、socket 不可达、缺少 `wl_compositor` / `wl_shm` /
    /// `xdg_wm_base` 或未启用 `target_os = "linux" + linux-wayland` 时返回
    /// [`FormaError::CapabilityDenied`]。
    pub fn connect_display_with(
        display: Option<&str>,
        runtime_dir: Option<&str>,
    ) -> Result<Self, FormaError> {
        let (display_name, socket_path) = resolve_wayland_socket_path(display, runtime_dir)?;
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            let _ = display_name;
            let (wire, proto) = wire::WaylandClient::connect_and_bind(&socket_path)?;
            let mut surface = Self::new();
            surface.protocol = proto;
            surface.wire = Some(wire);
            Ok(surface)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!(
                    "Wayland client transport requires target_os=linux and feature linux-wayland (display='{display_name}', socket='{}')",
                    socket_path.display()
                ),
            ))
        }
    }

    /// 是否已连接到真实 Wayland compositor 并完成核心全局协议绑定。
    #[must_use]
    pub fn is_compositor_connected(&self) -> bool {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            self.wire.is_some()
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            false
        }
    }

    /// 已成功通过真实 Wayland wire (`wl_shm` + `wl_surface.commit`) 提交的帧数。
    #[must_use]
    pub fn wire_frames_committed(&self) -> u64 {
        self.wire_frames_committed
    }

    /// 当前协议绑定状态快照。
    #[must_use]
    pub const fn protocol_state(&self) -> WaylandProtocolState {
        self.protocol
    }

    /// 排空累积的原生指针/滚轮/按键事件（供 `tick_with_inputs` 消费）。
    pub fn take_native_events(&mut self) -> Vec<NativeEvent> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        self.pump_wire_events();
        self.core.drain_native()
    }

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    fn disconnect_wire(&mut self) {
        self.wire = None;
        self.protocol = WaylandProtocolState::default();
    }

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    fn pump_wire_events(&mut self) {
        let Some(wire) = self.wire.as_mut() else {
            return;
        };
        let dispatch_res = wire.dispatch_nonblocking();
        for ev in wire.state.shell_events.drain(..) {
            if let ShellEvent::Resized {
                id,
                width,
                height,
                scale_factor,
            } = ev
                && let Some(entry) = self.core.get_mut(id)
            {
                entry.width = width;
                entry.height = height;
                entry.scale_factor = scale_factor;
            }
            self.core.push_event(ev);
        }
        for ev in wire.state.native_events.drain(..) {
            self.core.push_native(ev);
        }
        if dispatch_res.is_err() {
            self.disconnect_wire();
        }
    }

    /// 更新 `zwp_text_input_v3` 预编辑文本（空串取消组合并保持 Undo 干净）。
    pub fn push_ime_preedit(&mut self, text: &str, cursor_utf16: u32) {
        let ev = self.ime.set_preedit(text, cursor_utf16);
        self.pending_ime_events.push(ev);
    }

    /// 提交 `zwp_text_input_v3` 最终文本。
    pub fn push_ime_commit(&mut self, text: &str) {
        let ev = self.ime.commit(text);
        self.pending_ime_events.push(ev);
    }

    /// 更新候选窗光标矩形（`zwp_text_input_v3.set_cursor_rectangle`）。
    pub fn update_ime_caret_rect(&mut self, rect: ImeCursorRect) {
        self.ime.set_cursor_rect(rect);
    }

    /// 排空 IME 事件队列。
    #[must_use]
    pub fn take_ime_events(&mut self) -> Vec<ImeEvent> {
        core::mem::take(&mut self.pending_ime_events)
    }

    /// 注入键盘修饰键快照。
    pub fn set_modifiers(&mut self, modifiers: KeyModifiers) {
        self.seat.set_modifiers(modifiers);
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            wire.state.seat_state.set_modifiers(modifiers);
        }
    }

    /// 最近一次修饰键位掩码。
    #[must_use]
    pub const fn last_modifiers(&self) -> KeyModifiers {
        self.seat.modifiers()
    }

    /// 注入指针按键快照。
    pub fn set_pointer_button(&mut self, button: PointerButton) {
        self.seat.set_pointer_button(button);
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_mut() {
            wire.state.seat_state.set_pointer_button(button);
        }
    }

    /// 最近一次指针按键。
    #[must_use]
    pub const fn last_pointer_button(&self) -> Option<PointerButton> {
        self.seat.last_pointer_button()
    }

    /// 更新有界多指触控快照（最多 10 点）。
    pub fn set_touch_batch(&mut self, batch: TouchBatch) {
        self.active_touches = batch;
    }

    /// 最近一次触控快照。
    #[must_use]
    pub const fn active_touches(&self) -> TouchBatch {
        self.active_touches
    }

    /// 读取剪贴板文本（受授权开关保护）。
    #[must_use]
    pub fn read_clipboard(&self) -> Option<String> {
        self.clipboard_authorized
            .then(|| self.clipboard.clone())
            .flatten()
    }

    /// 写入剪贴板文本（强制授权与 `<= 4 MiB` 上限校验）。
    ///
    /// # Errors
    /// 未授权或载荷超限时返回 [`FormaError`]。
    pub fn write_clipboard(&mut self, text: &str) -> Result<(), FormaError> {
        crate::guard_clipboard_write(self.clipboard_authorized, text)?;
        self.clipboard = Some(text.to_owned());
        Ok(())
    }

    /// 设置剪贴板授权状态。
    pub fn set_clipboard_authorized(&mut self, authorized: bool) {
        self.clipboard_authorized = authorized;
    }

    /// 打开 XDG Portal 文件对话框（默认拒绝未授权上下文）。
    ///
    /// # Errors
    /// 未授权或当前无 Portal 会话时返回 [`FormaError::CapabilityDenied`]。
    pub fn open_file_dialog(&self, req: &FileDialogRequest) -> Result<Vec<String>, FormaError> {
        crate::guard_file_dialog(self.file_dialog_authorized, req)?;
        Err(forma_runtime::capability_denied(
            "file_dialog",
            "XDG desktop portal transport pending-hardware",
        ))
    }

    /// 接收 AT-SPI2 `Action::DoAction` 反向调用并过滤过期节点 ID。
    pub fn handle_atspi_action(
        &mut self,
        node_id: u64,
        action_index: i32,
        live_nodes: &[u64],
    ) -> bool {
        let Some(action) = crate::linux::keymap::map_atspi_action(action_index) else {
            return false;
        };
        let Some(resolved) = crate::resolve_a11y_reverse_action(node_id, live_nodes, action) else {
            return false;
        };
        self.pending_ax_actions.push(resolved);
        true
    }

    /// 排空已确认有效的 AT-SPI2 反向语义动作。
    #[must_use]
    pub fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        core::mem::take(&mut self.pending_ax_actions)
    }

    /// 按 Wayland 帧回调节拍检查是否应提交下一帧。
    #[must_use]
    pub const fn should_present(&self, now_ns: u64) -> bool {
        self.vsync.should_present(now_ns)
    }

    /// 标记帧提交时间戳并返回下一理想截止时间。
    pub fn mark_presented(&mut self, now_ns: u64) -> u64 {
        self.vsync.mark_presented(now_ns)
    }

    /// 调整指定窗口 SHM 缓冲与逻辑尺寸。
    ///
    /// # Errors
    /// 窗口不存在或尺寸非法时返回 [`FormaError::InvalidOperation`]。
    pub fn resize_window(
        &mut self,
        id: WindowId,
        width: u32,
        height: u32,
        scale_factor: u32,
    ) -> Result<(), FormaError> {
        let scale = scale_factor.max(1);
        let entry = self.core.get_mut(id).filter(|w| w.open).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("Wayland window {id:?} not open"),
            }
        })?;
        let phys_w = width.max(1).saturating_mul(scale);
        let phys_h = height.max(1).saturating_mul(scale);
        entry.handle.resize(phys_w, phys_h)?;
        entry.width = width.max(1);
        entry.height = height.max(1);
        entry.scale_factor = scale as f32;
        let (resized_w, resized_h, resized_scale) = (entry.width, entry.height, entry.scale_factor);
        if self.is_compositor_connected() {
            self.protocol.logical_width = resized_w;
            self.protocol.logical_height = resized_h;
            self.protocol.scale_factor = scale;
        } else {
            self.protocol = WaylandProtocolState::desktop_defaults(width, height, scale);
        }
        self.core.push_event(ShellEvent::Resized {
            id,
            width: resized_w,
            height: resized_h,
            scale_factor: resized_scale,
        });
        Ok(())
    }

    /// 取走指定窗口挂起的脏区矩形（供 `wl_surface.damage_buffer` 消费）。
    pub fn take_window_damage(&mut self, id: WindowId) -> Vec<Rect> {
        self.core
            .get_mut(id)
            .map(|w| w.handle.take_damage())
            .unwrap_or_default()
    }
}

impl Surface for WaylandWindowSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            if self.wire.is_none() {
                return Err(forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            }
            let scale = spec.scale_factor.round().max(1.0) as u32;
            let phys_w = spec.width.max(1).saturating_mul(scale);
            let phys_h = spec.height.max(1).saturating_mul(scale);
            let placeholder = WaylandShmBuffer::default();
            let wire = self.wire.as_mut();
            let id = self
                .core
                .insert_window_with(placeholder, spec, true, |win_id| {
                    let Some(wire) = wire else {
                        return Err(forma_runtime::capability_denied(
                            "shell.linux.wayland",
                            "WaylandWindowSurface is not connected to a compositor",
                        ));
                    };
                    wire.create_toplevel(
                        win_id,
                        &spec.title,
                        spec.width,
                        spec.height,
                        spec.scale_factor,
                    )?;
                    WaylandShmBuffer::new(phys_w, phys_h)
                })?;
            self.protocol.logical_width = spec.width.max(1);
            self.protocol.logical_height = spec.height.max(1);
            self.protocol.scale_factor = scale;
            Ok(id)
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = spec;
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ))
        }
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        self.pump_wire_events();
        self.core.drain_events()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        let was_open = self.core.close_window_checked(id, "Wayland")?.is_some();
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if was_open && let Some(wire) = self.wire.as_mut() {
            wire.destroy_window(id);
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        let _ = was_open;
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let _ = self.core.set_title_checked(id, title, "Wayland")?;
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        if let Some(wire) = self.wire.as_ref() {
            wire.set_title(id, title);
        }
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.core.request_redraw_checked(id, "Wayland")
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.core.size(id)
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.core.scale_factor(id)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.core.is_open(id)
    }

    fn capabilities(&self) -> PlatformCapabilities {
        if self.is_compositor_connected() {
            PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::MULTI_WINDOW
        } else {
            PlatformCapabilities::NONE
        }
    }
}

impl PresentTarget for WaylandWindowSurface {
    fn size(&self, window: WindowId) -> Option<Size<f32>> {
        self.core.size(window)
    }

    fn present_frame(
        &mut self,
        window: WindowId,
        frame: PresentFrame,
    ) -> Result<PresentOutcome, FormaError> {
        if !self.is_compositor_connected() {
            return Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ));
        }
        let (pixels, damage) = match frame {
            PresentFrame::CpuPixels { pixels, damage } => (pixels, damage),
            PresentFrame::SceneDirect { .. } => {
                return Err(forma_runtime::capability_denied(
                    "platform.linux.wayland",
                    "WaylandWindowSurface falls back to wl_shm when GPU compositor is unavailable",
                ));
            }
        };
        #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
        {
            let (stride, expected) = checked_packed_rgba_frame(
                "Wayland",
                pixels.width,
                pixels.height,
                pixels.rgba.len(),
            )?;
            if !self.core.is_open(window) {
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland window {window:?} not open"),
                });
            }
            let (wire_result, disconnected) = if let Some(wire) = self.wire.as_mut() {
                let res = wire.commit_shm_frame(
                    window,
                    &pixels.rgba[..expected],
                    pixels.width,
                    pixels.height,
                    stride,
                    &damage,
                );
                (res, wire.is_disconnected())
            } else {
                return Err(forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    "WaylandWindowSurface is not connected to a compositor",
                ));
            };
            if disconnected {
                self.disconnect_wire();
            }
            let entry = self
                .core
                .get_mut(window)
                .filter(|w| w.open)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("Wayland window {window:?} not open"),
                })?;
            commit_cpu_backup_after_wire(
                &mut entry.handle,
                &pixels.rgba,
                pixels.width,
                pixels.height,
                &damage,
                wire_result,
            )?;
            self.wire_frames_committed = self.wire_frames_committed.saturating_add(1);
            if damage.is_empty() {
                Ok(PresentOutcome::PresentedFull)
            } else {
                Ok(PresentOutcome::PresentedPartial {
                    rects: u32::try_from(damage.len()).unwrap_or(u32::MAX),
                })
            }
        }
        #[cfg(not(all(target_os = "linux", feature = "linux-wayland")))]
        {
            let _ = (window, &pixels, &damage);
            Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "WaylandWindowSurface is not connected to a compositor",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use forma_kernel::PixelBuffer;

    use super::*;

    #[test]
    fn wayland_shm_buffer_lifecycle_and_resize_zero_panic() {
        let mut shm = WaylandShmBuffer::new(100, 50).unwrap();
        assert_eq!(shm.size(), (100, 50));

        shm.resize(240, 120).unwrap();
        assert_eq!(shm.size(), (240, 120));

        let damage_rect = Rect {
            x: 10.0,
            y: 20.0,
            width: 30.0,
            height: 15.0,
        };
        let rgba = vec![0xAA; 240 * 120 * 4];
        shm.commit_rgba(&rgba, 240, 120, &[damage_rect]).unwrap();
        assert_eq!(shm.commit_count(), 1);
        assert_eq!(shm.take_damage(), vec![damage_rect]);
        assert!(shm.take_damage().is_empty());
    }

    #[test]
    fn double_buffer_tracker_alternates_slots_and_ignores_stale_releases() {
        let mut tracker = DoubleBufferTracker::new(1);
        assert_eq!(tracker.acquire_free_slot(), Some(0));
        assert_eq!(tracker.acquire_free_slot(), Some(1));
        assert_eq!(tracker.acquire_free_slot(), None);
        assert!(tracker.is_in_use(0) && tracker.is_in_use(1));

        // Stale generation release must be ignored.
        assert!(!tracker.release_slot(0, 0));
        assert!(tracker.is_in_use(0));
        assert!(!tracker.release_slot(2, 1));

        assert!(tracker.release_slot(0, 1));
        assert_eq!(tracker.acquire_free_slot(), Some(0));

        tracker.rotate_generation();
        assert_eq!(tracker.generation(), 2);
        assert!(!tracker.release_slot(1, 1));
        assert!(!tracker.is_in_use(0) && !tracker.is_in_use(1));
    }

    #[test]
    fn xdg_configure_ping_pong_and_close_state_machine() {
        let mut cfg = WaylandConfigureState::default();
        assert!(!cfg.is_configured());
        assert_eq!(cfg.on_ping(42), 42);
        assert_eq!(cfg.last_pong_serial(), Some(42));

        // Zero dimensions mean client-chosen size.
        cfg.on_toplevel_configure(0, 0);
        let (ack1, sz1) = cfg.on_surface_configure(100);
        assert_eq!((ack1, sz1), (100, None));
        assert!(cfg.is_configured());
        assert_eq!(cfg.last_ack_serial(), Some(100));

        cfg.on_toplevel_configure(800, 600);
        let (ack2, sz2) = cfg.on_surface_configure(101);
        assert_eq!((ack2, sz2), (101, Some((800, 600))));

        cfg.on_close();
        assert!(cfg.is_close_requested());
    }

    #[test]
    fn wl_seat_state_maps_pointer_keyboard_modifiers_and_repeat_info() {
        let mut seat = WaylandSeatState::new();
        let win = WindowId(7);

        // Pointer enter / motion / button / axis / leave.
        assert_eq!(
            seat.on_pointer_enter(win, 10.5, 20.0),
            NativeEvent::PointerMoved {
                id: win,
                x: 10.5,
                y: 20.0,
            }
        );
        assert_eq!(
            seat.on_pointer_motion(30.0, 40.0),
            Some(NativeEvent::PointerMoved {
                id: win,
                x: 30.0,
                y: 40.0,
            })
        );
        assert_eq!(
            seat.on_pointer_button(BTN_RIGHT, true),
            Some(NativeEvent::PointerPressed {
                id: win,
                x: 30.0,
                y: 40.0,
            })
        );
        assert_eq!(seat.last_pointer_button(), Some(PointerButton::Secondary));
        assert_eq!(
            seat.on_pointer_button(BTN_RIGHT, false),
            Some(NativeEvent::PointerReleased {
                id: win,
                x: 30.0,
                y: 40.0,
            })
        );
        assert_eq!(
            seat.on_pointer_axis(true, -15.0),
            Some(NativeEvent::Wheel {
                id: win,
                x: 30.0,
                y: 40.0,
                delta_y: -15.0,
            })
        );
        assert_eq!(seat.on_pointer_axis(false, 12.0), None);
        seat.on_pointer_leave(win);
        assert_eq!(seat.on_pointer_motion(1.0, 2.0), None);

        // Keyboard enter / repeat / modifiers / key / text / leave.
        assert_eq!(
            seat.on_keyboard_enter(win),
            ShellEvent::FocusChanged {
                id: win,
                focused: true,
            }
        );
        seat.on_keyboard_repeat_info(30, 400);
        assert_eq!(seat.repeat_info(), (30, 400));
        seat.on_keyboard_repeat_info(-5, -10);
        assert_eq!(seat.repeat_info(), (0, 0));

        // Plain 'a' emits TextInput, no NativeEvent.
        assert_eq!(
            seat.on_keyboard_key(30, true),
            (
                None,
                Some(ShellEvent::TextInput {
                    id: win,
                    text: "a".to_owned(),
                })
            )
        );
        // Shift + 'a' emits uppercase 'A'.
        seat.on_keyboard_modifiers(XKB_MOD_SHIFT, 0, 0);
        assert!(seat.modifiers().contains(KeyModifiers::SHIFT));
        assert_eq!(
            seat.on_keyboard_key(30, true),
            (
                None,
                Some(ShellEvent::TextInput {
                    id: win,
                    text: "A".to_owned(),
                })
            )
        );
        // Shift + Tab emits NativeEvent::KeyPressed with shift=true, no TextInput.
        assert_eq!(
            seat.on_keyboard_key(EVDEV_KEY_TAB, true),
            (
                Some(NativeEvent::KeyPressed {
                    id: win,
                    key: NativeKey::Tab,
                    shift: true,
                }),
                None
            )
        );
        // Ctrl shortcut suppresses TextInput.
        seat.on_keyboard_modifiers(XKB_MOD_CTRL, 0, 0);
        assert_eq!(seat.on_keyboard_key(30, true), (None, None));
        assert_eq!(seat.on_keyboard_key(30, false), (None, None));

        // Modifier key tracking via evdev keycodes.
        seat.on_keyboard_modifiers(0, 0, 0);
        assert_eq!(seat.on_keyboard_key(EVDEV_KEY_LEFTMETA, true), (None, None));
        assert!(seat.modifiers().contains(KeyModifiers::META));
        assert_eq!(
            seat.on_keyboard_key(EVDEV_KEY_LEFTMETA, false),
            (None, None)
        );
        assert!(!seat.modifiers().contains(KeyModifiers::META));

        // Unknown evdev keycode never maps to Escape.
        assert_eq!(evdev_key_to_native(999), None);
        assert_eq!(
            seat.on_keyboard_leave(win),
            Some(ShellEvent::FocusChanged {
                id: win,
                focused: false,
            })
        );
    }

    #[test]
    #[cfg(unix)]
    fn xdg_runtime_dir_validation_rejects_missing_relative_and_traversal() {
        for bad in [
            None,
            Some(""),
            Some("   "),
            Some("rel/dir"),
            Some("/run/../tmp"),
        ] {
            assert!(matches!(
                validate_xdg_runtime_dir(bad),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
        assert_eq!(
            validate_xdg_runtime_dir(Some("/run/user/1000")).unwrap(),
            PathBuf::from("/run/user/1000")
        );
    }

    #[test]
    fn rgba_to_argb8888_swaps_red_and_blue_channels() {
        let mut out = Vec::new();
        rgba_to_argb8888_into(&[0x11, 0x22, 0x33, 0xFF, 0xAA, 0xBB, 0xCC, 0x80], &mut out);
        assert_eq!(out, vec![0x33, 0x22, 0x11, 0xFF, 0xCC, 0xBB, 0xAA, 0x80]);
    }

    #[test]
    fn clip_damage_rect_clamps_and_discards_empty_or_nonfinite() {
        assert_eq!(
            clip_damage_rect(
                Rect {
                    x: -2.0,
                    y: 1.2,
                    width: 10.5,
                    height: 20.3,
                },
                100,
                50
            ),
            Some((0, 1, 9, 21))
        );
        assert_eq!(
            clip_damage_rect(
                Rect {
                    x: f32::NAN,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
                100,
                50
            ),
            None
        );
    }

    #[test]
    fn wayland_disconnected_surface_reports_empty_caps_and_denies_open_present() {
        let mut surface = WaylandWindowSurface::new();
        assert!(!surface.is_compositor_connected());
        assert_eq!(surface.capabilities(), PlatformCapabilities::NONE);
        assert!(surface.capabilities().is_empty());
        assert!(matches!(
            surface.open(&WindowSpec::new("wayland-test", 100, 50)),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.present_frame(
                WindowId(1),
                PresentFrame::CpuPixels {
                    pixels: Arc::new(PixelBuffer {
                        width: 2,
                        height: 2,
                        rgba: vec![0; 16],
                    }),
                    damage: Vec::new(),
                },
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.close(WindowId(99)),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.set_title(WindowId(99), "x"),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            surface.request_redraw(WindowId(99)),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[test]
    fn wayland_clipboard_ime_and_atspi_reverse_actions_behave_safely() {
        let mut surface = WaylandWindowSurface::new();
        surface.write_clipboard("你好 Wayland").unwrap();
        assert_eq!(surface.read_clipboard().as_deref(), Some("你好 Wayland"));

        let oversized = "z".repeat(forma_kernel::MAX_CLIPBOARD_BYTES + 1);
        assert!(matches!(
            surface.write_clipboard(&oversized),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert_eq!(surface.read_clipboard().as_deref(), Some("你好 Wayland"));

        surface.push_ime_preedit("zhong", 5);
        surface.push_ime_commit("中");
        surface.push_ime_preedit("ni", 2);
        surface.push_ime_preedit("", 0);
        let events = surface.take_ime_events();
        assert_eq!(events.last(), Some(&ImeEvent::Cancel));

        let live = [(2u64 << 32) | 5];
        assert!(surface.handle_atspi_action(live[0], 0, &live));
        assert!(!surface.handle_atspi_action((9u64 << 32) | 1, 0, &live));
        assert_eq!(surface.take_semantic_actions().len(), 1);
    }

    #[test]
    fn wayland_connect_display_never_fakes_ok_without_socket() {
        for (display, runtime_dir) in [
            (None, None),
            (Some("   "), Some("/tmp")),
            (Some("wayland-0"), Some("   ")),
            (Some("wayland-0"), Some("relative/dir")),
            (Some("../wayland-0"), Some("/tmp")),
            (Some("../../tmp/x.sock"), Some("/tmp")),
            (Some("/tmp/../wayland-0"), Some("/tmp")),
            (Some("sub/wayland-0"), Some("/tmp")),
        ] {
            assert!(
                matches!(
                    resolve_wayland_socket_path(display, runtime_dir),
                    Err(FormaError::CapabilityDenied { .. })
                ),
                "expected resolve_wayland_socket_path to reject display={display:?} runtime_dir={runtime_dir:?}"
            );
            assert!(matches!(
                WaylandWindowSurface::connect_display_with(display, runtime_dir),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
        assert!(matches!(
            WaylandWindowSurface::connect_display_with(
                Some("nonexistent-forma-wl.sock"),
                Some("/tmp")
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }

    #[test]
    fn wire_present_drains_damage_and_skips_state_mutation_on_failure() {
        let mut shm = WaylandShmBuffer::new(4, 4).unwrap();
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 2.0,
            height: 2.0,
        };
        let frame_ok = vec![0x33; 4 * 4 * 4];
        for _ in 0..500 {
            commit_cpu_backup_after_wire(&mut shm, &frame_ok, 4, 4, &[rect], Ok(())).unwrap();
            assert_eq!(shm.pending_damage_len(), 0);
        }
        assert_eq!(shm.commit_count(), 500);
        assert!(shm.pixels().iter().all(|&b| b == 0x33));

        let frame_fail = vec![0xEE; 4 * 4 * 4];
        let err = commit_cpu_backup_after_wire(
            &mut shm,
            &frame_fail,
            4,
            4,
            &[rect],
            Err(FormaError::InvalidOperation {
                reason: "simulated wire failure".to_owned(),
            }),
        );
        assert!(matches!(err, Err(FormaError::InvalidOperation { .. })));
        assert_eq!(shm.commit_count(), 500);
        assert_eq!(shm.pending_damage_len(), 0);
        assert!(shm.pixels().iter().all(|&b| b == 0x33));
    }

    #[test]
    fn retired_pool_queue_defers_destroy_until_release_and_enforces_bound() {
        #[derive(Debug, PartialEq, Eq)]
        struct FakeBuf(u64, usize);
        #[derive(Debug, PartialEq, Eq)]
        struct FakePool(u64);

        let mut destroyed_bufs = Vec::new();
        let mut destroyed_pools = Vec::new();
        let mut queue = RetiredPoolQueue::<FakeBuf, FakePool>::new(MAX_RETIRED_SHM_POOLS);

        // Retire a pool with both slots busy: nothing may be destroyed yet.
        let mut t1 = DoubleBufferTracker::new(1);
        assert_eq!(t1.acquire_free_slot(), Some(0));
        assert_eq!(t1.acquire_free_slot(), Some(1));
        assert!(
            queue
                .try_retire(
                    t1,
                    [Some(FakeBuf(1, 0)), Some(FakeBuf(1, 1))],
                    FakePool(1),
                    |b| destroyed_bufs.push(b),
                    |p| destroyed_pools.push(p),
                )
                .is_ok()
        );
        assert_eq!(queue.len(), 1);
        assert!(destroyed_bufs.is_empty());
        assert!(destroyed_pools.is_empty());

        // Stale release for another generation or mismatched ObjectId must be ignored.
        assert!(!queue.release(
            0,
            99,
            |_| true,
            |b| destroyed_bufs.push(b),
            |p| destroyed_pools.push(p),
        ));
        assert!(!queue.release(
            0,
            1,
            |b| b.0 == 42,
            |b| destroyed_bufs.push(b),
            |p| destroyed_pools.push(p),
        ));
        assert!(destroyed_bufs.is_empty());
        assert!(destroyed_pools.is_empty());

        // Release slot 0: destroys only slot 0 buffer; pool remains alive for slot 1.
        assert!(queue.release(
            0,
            1,
            |b| b.0 == 1 && b.1 == 0,
            |b| destroyed_bufs.push(b),
            |p| destroyed_pools.push(p),
        ));
        assert_eq!(destroyed_bufs, vec![FakeBuf(1, 0)]);
        assert!(destroyed_pools.is_empty());
        assert_eq!(queue.len(), 1);

        // Release slot 1: destroys slot 1 buffer and backing pool, removing entry.
        assert!(queue.release(
            1,
            1,
            |b| b.0 == 1 && b.1 == 1,
            |b| destroyed_bufs.push(b),
            |p| destroyed_pools.push(p),
        ));
        assert_eq!(destroyed_bufs, vec![FakeBuf(1, 0), FakeBuf(1, 1)]);
        assert_eq!(destroyed_pools, vec![FakePool(1)]);
        assert_eq!(queue.len(), 0);

        // Pool with only slot 0 busy destroys free slot 1 immediately.
        destroyed_bufs.clear();
        destroyed_pools.clear();
        let mut t2 = DoubleBufferTracker::new(2);
        assert_eq!(t2.acquire_free_slot(), Some(0));
        assert!(
            queue
                .try_retire(
                    t2,
                    [Some(FakeBuf(2, 0)), Some(FakeBuf(2, 1))],
                    FakePool(2),
                    |b| destroyed_bufs.push(b),
                    |p| destroyed_pools.push(p),
                )
                .is_ok()
        );
        assert_eq!(destroyed_bufs, vec![FakeBuf(2, 1)]);
        assert!(destroyed_pools.is_empty());
        assert_eq!(queue.len(), 1);

        // Fill queue to MAX_RETIRED_SHM_POOLS and verify backpressure without destruction.
        for g in 3..(2 + MAX_RETIRED_SHM_POOLS as u64) {
            let mut tg = DoubleBufferTracker::new(g);
            assert_eq!(tg.acquire_free_slot(), Some(0));
            assert!(
                queue
                    .try_retire(
                        tg,
                        [Some(FakeBuf(g, 0)), None],
                        FakePool(g),
                        |b| destroyed_bufs.push(b),
                        |p| destroyed_pools.push(p),
                    )
                    .is_ok()
            );
        }
        assert!(!queue.can_retire());
        let mut t_over = DoubleBufferTracker::new(100);
        assert_eq!(t_over.acquire_free_slot(), Some(0));
        assert!(
            queue
                .try_retire(
                    t_over,
                    [Some(FakeBuf(100, 0)), None],
                    FakePool(100),
                    |b| destroyed_bufs.push(b),
                    |p| destroyed_pools.push(p),
                )
                .is_err()
        );

        // Idle pool with zero busy buffers still destroys immediately even when queue is full.
        let t_idle = DoubleBufferTracker::new(101);
        assert!(
            queue
                .try_retire(
                    t_idle,
                    [Some(FakeBuf(101, 0)), Some(FakeBuf(101, 1))],
                    FakePool(101),
                    |b| destroyed_bufs.push(b),
                    |p| destroyed_pools.push(p),
                )
                .is_ok()
        );
        assert!(destroyed_pools.contains(&FakePool(101)));

        // Teardown cleans all remaining retired buffers and pools.
        queue.destroy_all(|b| destroyed_bufs.push(b), |p| destroyed_pools.push(p));
        assert_eq!(queue.len(), 0);
        assert!(destroyed_pools.contains(&FakePool(2)));
    }

    #[test]
    fn wayland_io_error_classification_distinguishes_wouldblock_from_fatal() {
        use std::io::ErrorKind;

        assert!(!is_fatal_wayland_io_kind(ErrorKind::WouldBlock));
        for fatal in [
            ErrorKind::BrokenPipe,
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::NotConnected,
            ErrorKind::UnexpectedEof,
            ErrorKind::Interrupted,
            ErrorKind::Other,
        ] {
            assert!(
                is_fatal_wayland_io_kind(fatal),
                "expected {fatal:?} to be classified as fatal"
            );
        }
    }

    #[test]
    fn resize_window_rejects_closed_and_unknown_windows() {
        let mut surface = WaylandWindowSurface::new();
        assert!(matches!(
            surface.resize_window(WindowId(999), 100, 100, 1),
            Err(FormaError::InvalidOperation { .. })
        ));

        let spec = WindowSpec::new("resize-guard", 64, 48);
        let id = surface
            .core
            .insert_window(WaylandShmBuffer::new(64, 48).unwrap(), &spec, true);
        surface.resize_window(id, 128, 96, 1).unwrap();
        assert_eq!(
            Surface::size(&surface, id),
            Some(Size {
                width: 128.0,
                height: 96.0,
            })
        );

        surface.close(id).unwrap();
        assert!(!surface.is_open(id));
        assert!(matches!(
            surface.resize_window(id, 200, 150, 1),
            Err(FormaError::InvalidOperation { .. })
        ));
    }

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    #[test]
    fn wayland_dispatch_error_classification_and_eof_disconnect() {
        use std::io::ErrorKind;
        use std::os::unix::net::UnixStream;
        use wayland_client::backend::WaylandError;
        use wayland_client::backend::protocol::ProtocolError;
        use wayland_client::{Connection, DispatchError, Proxy};

        assert!(!wire::is_fatal_wayland_error(&WaylandError::Io(
            ErrorKind::WouldBlock.into()
        )));
        for kind in [
            ErrorKind::BrokenPipe,
            ErrorKind::ConnectionReset,
            ErrorKind::UnexpectedEof,
        ] {
            assert!(wire::is_fatal_wayland_error(&WaylandError::Io(kind.into())));
        }
        assert!(wire::is_fatal_wayland_error(&WaylandError::Protocol(
            ProtocolError {
                code: 1,
                object_id: 1,
                object_interface: "wl_display".to_owned(),
                message: "test".to_owned(),
            }
        )));
        assert!(!wire::is_fatal_dispatch_error(&DispatchError::Backend(
            WaylandError::Io(ErrorKind::WouldBlock.into())
        )));
        assert!(wire::is_fatal_dispatch_error(&DispatchError::Backend(
            WaylandError::Io(ErrorKind::BrokenPipe.into())
        )));

        let (client_sock, server_sock) = UnixStream::pair().unwrap();
        drop(server_sock);
        let conn = Connection::from_socket(client_sock).unwrap();
        let display_id = conn.display().id();
        assert!(wire::is_fatal_dispatch_error(&DispatchError::BadMessage {
            sender_id: display_id,
            interface: "wl_display",
            opcode: 0,
        }));
        let guard = conn.prepare_read().unwrap();
        let err = guard.read().unwrap_err();
        assert!(wire::is_fatal_wayland_error(&err));
    }

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    #[test]
    fn wayland_live_compositor_shm_roundtrip_when_display_available() {
        if std::env::var("WAYLAND_DISPLAY")
            .unwrap_or_default()
            .is_empty()
        {
            return;
        }
        let mut surface = WaylandWindowSurface::connect_display().unwrap();
        assert!(surface.is_compositor_connected());
        assert!(surface.protocol_state().is_ready());
        assert_eq!(
            surface.capabilities(),
            PlatformCapabilities::PRESENT_PIXELS | PlatformCapabilities::MULTI_WINDOW
        );

        let mut spec = WindowSpec::new("forma-live-wl", 320, 240);
        spec.scale_factor = 1.0;
        let id = surface.open(&spec).unwrap();

        let frame1 = PixelBuffer {
            width: 320,
            height: 240,
            rgba: vec![0x44; 320 * 240 * 4],
        };
        assert_eq!(
            surface
                .present_frame(
                    id,
                    PresentFrame::CpuPixels {
                        pixels: Arc::new(frame1),
                        damage: Vec::new(),
                    },
                )
                .unwrap(),
            PresentOutcome::PresentedFull
        );

        let frame2 = PixelBuffer {
            width: 320,
            height: 240,
            rgba: vec![0x88; 320 * 240 * 4],
        };
        let dmg = Rect {
            x: 16.0,
            y: 16.0,
            width: 64.0,
            height: 48.0,
        };
        assert_eq!(
            surface
                .present_frame(
                    id,
                    PresentFrame::CpuPixels {
                        pixels: Arc::new(frame2),
                        damage: vec![dmg],
                    },
                )
                .unwrap(),
            PresentOutcome::PresentedPartial { rects: 1 }
        );
        assert_eq!(surface.wire_frames_committed(), 2);

        surface.resize_window(id, 400, 300, 1).unwrap();
        let frame3 = PixelBuffer {
            width: 400,
            height: 300,
            rgba: vec![0xCC; 400 * 300 * 4],
        };
        assert_eq!(
            surface
                .present_frame(
                    id,
                    PresentFrame::CpuPixels {
                        pixels: Arc::new(frame3),
                        damage: Vec::new(),
                    },
                )
                .unwrap(),
            PresentOutcome::PresentedFull
        );
        assert_eq!(surface.wire_frames_committed(), 3);

        surface.set_title(id, "forma-live-wl-renamed").unwrap();
        let _ = surface.poll();
        let _ = surface.take_native_events();
        surface.close(id).unwrap();
        assert!(!surface.is_open(id));
    }
}
