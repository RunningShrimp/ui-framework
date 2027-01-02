//! 跨平台 Wayland 协议状态机、输入映射与 SHM 缓冲池释放追踪。

use std::collections::BTreeMap;
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};

use forma_kernel::{
    EventType, FormaError, KeyModifiers, Modifiers, PointerButton, PointerKind, PointerSample,
    Rect, ScrollDelta, ScrollPhase,
};
use forma_runtime::native::{NativeEvent, NativeKey};
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
use forma_runtime::{ImeCursorRect, ImeEvent};
use forma_runtime::{ShellEvent, WindowId};

use super::WaylandDecorationMode;

// Linux evdev keycodes and mouse button codes received over wl_seat.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
mod seat_consts {
    pub(super) const BTN_LEFT: u32 = 0x110;
    pub(in crate::linux::wayland) const BTN_RIGHT: u32 = 0x111;
    pub(super) const BTN_MIDDLE: u32 = 0x112;
    pub(super) const BTN_SIDE: u32 = 0x113;
    pub(super) const BTN_EXTRA: u32 = 0x114;

    pub(super) const EVDEV_KEY_ESC: u32 = 1;
    pub(in crate::linux::wayland) const EVDEV_KEY_BACKSPACE: u32 = 14;
    pub(in crate::linux::wayland) const EVDEV_KEY_TAB: u32 = 15;
    pub(super) const EVDEV_KEY_ENTER: u32 = 28;
    pub(in crate::linux::wayland) const EVDEV_KEY_LEFTCTRL: u32 = 29;
    pub(in crate::linux::wayland) const EVDEV_KEY_LEFTSHIFT: u32 = 42;
    pub(in crate::linux::wayland) const EVDEV_KEY_RIGHTSHIFT: u32 = 54;
    pub(in crate::linux::wayland) const EVDEV_KEY_LEFTALT: u32 = 56;
    pub(super) const EVDEV_KEY_SPACE: u32 = 57;
    pub(in crate::linux::wayland) const EVDEV_KEY_RIGHTCTRL: u32 = 97;
    pub(in crate::linux::wayland) const EVDEV_KEY_RIGHTALT: u32 = 100;
    pub(super) const EVDEV_KEY_HOME: u32 = 102;
    pub(super) const EVDEV_KEY_UP: u32 = 103;
    pub(super) const EVDEV_KEY_LEFT: u32 = 105;
    pub(super) const EVDEV_KEY_RIGHT: u32 = 106;
    pub(super) const EVDEV_KEY_END: u32 = 107;
    pub(super) const EVDEV_KEY_DOWN: u32 = 108;
    pub(super) const EVDEV_KEY_DELETE: u32 = 111;
    pub(in crate::linux::wayland) const EVDEV_KEY_LEFTMETA: u32 = 125;
    pub(in crate::linux::wayland) const EVDEV_KEY_RIGHTMETA: u32 = 126;

    // Standard XKB modifier indices emitted in wl_keyboard.modifiers on desktop layouts.
    pub(in crate::linux::wayland) const XKB_MOD_SHIFT: u32 = 1 << 0;
    pub(in crate::linux::wayland) const XKB_MOD_CTRL: u32 = 1 << 2;
    pub(super) const XKB_MOD_ALT: u32 = 1 << 3;
    pub(super) const XKB_MOD_SUPER: u32 = 1 << 6;
}
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(unused_imports)
)]
use seat_consts::*;
#[cfg(test)]
pub(super) use seat_consts::{
    BTN_RIGHT, EVDEV_KEY_BACKSPACE, EVDEV_KEY_LEFTALT, EVDEV_KEY_LEFTCTRL, EVDEV_KEY_LEFTMETA,
    EVDEV_KEY_LEFTSHIFT, EVDEV_KEY_RIGHTALT, EVDEV_KEY_RIGHTCTRL, EVDEV_KEY_RIGHTMETA,
    EVDEV_KEY_RIGHTSHIFT, EVDEV_KEY_TAB, XKB_MOD_CTRL, XKB_MOD_SHIFT,
};

const DEFAULT_REPEAT_RATE: i32 = 25;
const DEFAULT_REPEAT_DELAY_MS: i32 = 600;
/// Single-tick cap on synthesized Wayland key-repeat events to bound stall bursts.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
pub(super) const MAX_KEY_REPEATS_PER_TICK: usize = 8;

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Debug, PartialEq, Eq)]
struct ActiveKeyRepeat {
    keycode: u32,
    next_repeat_ms: u64,
}

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
const fn is_modifier_evdev_key(keycode: u32) -> bool {
    matches!(
        keycode,
        EVDEV_KEY_LEFTSHIFT
            | EVDEV_KEY_RIGHTSHIFT
            | EVDEV_KEY_LEFTCTRL
            | EVDEV_KEY_RIGHTCTRL
            | EVDEV_KEY_LEFTALT
            | EVDEV_KEY_RIGHTALT
            | EVDEV_KEY_LEFTMETA
            | EVDEV_KEY_RIGHTMETA
    )
}

/// 校验并返回可用的 `XDG_RUNTIME_DIR` 绝对路径（拒绝空串、相对路径与 `..` 遍历）。
///
/// # Errors
/// 缺失、为空、非绝对路径或含 `..` 分量时返回 [`FormaError::CapabilityDenied`]。
pub(super) fn validate_xdg_runtime_dir(runtime_dir: Option<&str>) -> Result<PathBuf, FormaError> {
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

pub(super) fn resolve_wayland_socket_path(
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
pub(super) fn clip_damage_rect(
    rect: Rect,
    width: i32,
    height: i32,
) -> Option<(i32, i32, i32, i32)> {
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
pub(super) fn rgba_to_argb8888_into(rgba: &[u8], out: &mut Vec<u8>) {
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
pub(super) const fn evdev_key_to_native(keycode: u32) -> Option<NativeKey> {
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
pub(super) const fn evdev_key_to_ascii(keycode: u32, shift: bool) -> Option<char> {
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
pub(super) const fn map_wayland_pointer_button(button: u32) -> PointerButton {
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
pub(super) struct DoubleBufferTracker {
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
    pub(super) const fn new(generation: u64) -> Self {
        Self {
            in_use: [false, false],
            generation,
            next_preferred: 0,
        }
    }

    /// 返回当前池代际号。
    #[must_use]
    pub(super) const fn generation(self) -> u64 {
        self.generation
    }

    /// 重置为下一代际并清空占用状态。
    #[cfg(test)]
    pub(super) fn rotate_generation(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.in_use = [false, false];
        self.next_preferred = 0;
    }

    /// 选择并占用一个空闲槽位；两槽均在占用中时返回 `None`。
    pub(super) fn acquire_free_slot(&mut self) -> Option<usize> {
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
    pub(super) fn release_slot(&mut self, slot: usize, generation: u64) -> bool {
        if generation != self.generation || slot >= 2 {
            return false;
        }
        self.in_use[slot] = false;
        true
    }

    /// 查询槽位是否仍被 compositor 持有。
    #[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
    #[must_use]
    pub(super) const fn is_in_use(self, slot: usize) -> bool {
        if slot >= 2 { false } else { self.in_use[slot] }
    }
}

/// 退休 `wl_shm_pool` 有界队列上限，防止快速 resize 风暴无界积压内存/fd。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
pub(super) const MAX_RETIRED_SHM_POOLS: usize = 4;

/// 判定 Wayland socket `std::io::ErrorKind` 是否为不可恢复断连错误。
///
/// `wayland-backend` 在读入缓冲遇到任意非 `WouldBlock` 错误时会永久记录 `last_error`，
/// 因此仅 `WouldBlock` 视作连接仍可继续使用。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
#[must_use]
pub(super) const fn is_fatal_wayland_io_kind(kind: std::io::ErrorKind) -> bool {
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
pub(super) struct RetiredPoolQueue<B, P> {
    entries: Vec<RetiredPoolEntry<B, P>>,
    max_len: usize,
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
impl<B, P> RetiredPoolQueue<B, P> {
    #[must_use]
    pub(super) const fn new(max_len: usize) -> Self {
        Self {
            entries: Vec::new(),
            max_len,
        }
    }

    #[must_use]
    pub(super) fn can_retire(&self) -> bool {
        self.entries.len() < self.max_len
    }

    #[cfg(test)]
    #[must_use]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    /// 尝试退休一个池：无在用缓冲时立即销毁；仍有在用缓冲时入队等待 `release`。
    /// 队列已满且仍有在用缓冲时返回 `Err`（调用方应施加背压而非提前销毁）。
    pub(super) fn try_retire(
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
    pub(super) fn release(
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
    pub(super) fn destroy_all(
        &mut self,
        mut on_destroy_buf: impl FnMut(B),
        mut on_destroy_pool: impl FnMut(P),
    ) {
        for mut entry in self.entries.drain(..) {
            entry.destroy_all(&mut on_destroy_buf, &mut on_destroy_pool);
        }
    }
}

/// `xdg_wm_base` / `xdg_surface` / `xdg_toplevel` 协议状态机（纯安全可测）。
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct WaylandConfigureState {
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
    pub(super) fn on_ping(&mut self, serial: u32) -> u32 {
        self.last_pong_serial = Some(serial);
        serial
    }

    /// 缓存 `xdg_toplevel.configure(width, height)` 建议尺寸（0 表示由客户端自定）。
    pub(super) fn on_toplevel_configure(&mut self, width: i32, height: i32) {
        if width > 0 && height > 0 {
            self.pending_size = Some((width as u32, height as u32));
        }
    }

    /// 处理 `xdg_surface.configure(serial)`：返回需 `ack_configure` 的序列号与可选新尺寸。
    pub(super) fn on_surface_configure(&mut self, serial: u32) -> (u32, Option<(u32, u32)>) {
        self.last_ack_serial = Some(serial);
        self.configured = true;
        (serial, self.pending_size.take())
    }

    /// 标记 compositor 请求关闭顶层窗口。
    pub(super) fn on_close(&mut self) {
        self.close_requested = true;
    }

    #[cfg(test)]
    pub(super) const fn last_ack_serial(&self) -> Option<u32> {
        self.last_ack_serial
    }

    #[cfg(test)]
    pub(super) const fn last_pong_serial(&self) -> Option<u32> {
        self.last_pong_serial
    }

    pub(super) const fn is_configured(&self) -> bool {
        self.configured
    }

    #[cfg(test)]
    pub(super) const fn is_close_requested(&self) -> bool {
        self.close_requested
    }
}

/// `wl_seat` 指针/键盘/触控/修饰键/按键重复状态机（将 Wayland 输入翻译为 [`ShellEvent`] / [`NativeEvent`]）。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct WaylandSeatState {
    pointer_focus: Option<WindowId>,
    last_pointer_enter_serial: Option<u32>,
    pointer_pos: (f32, f32),
    last_pointer_button: Option<PointerButton>,
    active_touch_ids: BTreeMap<i32, (WindowId, f32, f32)>,
    keyboard_focus: Option<WindowId>,
    modifiers: KeyModifiers,
    repeat_rate: i32,
    repeat_delay_ms: i32,
    pressed_keys: Vec<u32>,
    active_repeat: Option<ActiveKeyRepeat>,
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
    pub(super) const fn new() -> Self {
        Self {
            pointer_focus: None,
            last_pointer_enter_serial: None,
            pointer_pos: (0.0, 0.0),
            last_pointer_button: None,
            active_touch_ids: BTreeMap::new(),
            keyboard_focus: None,
            modifiers: KeyModifiers::from_bits(KeyModifiers::NONE),
            repeat_rate: DEFAULT_REPEAT_RATE,
            repeat_delay_ms: DEFAULT_REPEAT_DELAY_MS,
            pressed_keys: Vec::new(),
            active_repeat: None,
        }
    }

    pub(super) fn set_pointer_enter_serial(&mut self, serial: u32) {
        self.last_pointer_enter_serial = Some(serial);
    }

    #[must_use]
    pub(super) const fn pointer_enter_serial(&self) -> Option<u32> {
        self.last_pointer_enter_serial
    }

    #[cfg_attr(
        not(all(target_os = "linux", feature = "linux-wayland")),
        allow(dead_code)
    )]
    #[must_use]
    pub(super) const fn pointer_focus(&self) -> Option<WindowId> {
        self.pointer_focus
    }

    pub(super) fn on_pointer_enter(&mut self, window: WindowId, x: f64, y: f64) -> NativeEvent {
        self.pointer_focus = Some(window);
        self.pointer_pos = (x as f32, y as f32);
        NativeEvent::PointerMoved {
            id: window,
            x: self.pointer_pos.0,
            y: self.pointer_pos.1,
        }
    }

    pub(super) fn on_pointer_leave(&mut self, window: WindowId) {
        if self.pointer_focus == Some(window) {
            self.pointer_focus = None;
            self.last_pointer_enter_serial = None;
        }
    }

    #[cfg_attr(
        not(all(target_os = "linux", feature = "linux-wayland")),
        allow(dead_code)
    )]
    pub(super) fn clear_pointer_serial(&mut self) {
        self.last_pointer_enter_serial = None;
    }

    pub(super) fn on_pointer_motion(&mut self, x: f64, y: f64) -> Option<NativeEvent> {
        self.pointer_pos = (x as f32, y as f32);
        self.pointer_focus.map(|id| NativeEvent::PointerMoved {
            id,
            x: self.pointer_pos.0,
            y: self.pointer_pos.1,
        })
    }

    #[cfg(test)]
    pub(super) fn on_pointer_button(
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

    /// Multimodal pointer button emission preserving button identity and 4-modifier state.
    #[cfg_attr(
        not(all(target_os = "linux", feature = "linux-wayland")),
        allow(dead_code)
    )]
    pub(super) fn on_pointer_button_sample(
        &mut self,
        button_code: u32,
        pressed: bool,
        pointer_id: u32,
    ) -> Option<NativeEvent> {
        let button = map_wayland_pointer_button(button_code);
        self.last_pointer_button = Some(button);
        let id = self.pointer_focus?;
        let (x, y) = self.pointer_pos;
        let bit = match button {
            PointerButton::Primary => 0x01,
            PointerButton::Secondary => 0x02,
            PointerButton::Middle => 0x04,
            PointerButton::Back => 0x08,
            PointerButton::Forward => 0x10,
        };
        Some(NativeEvent::Pointer {
            id,
            event_type: if pressed {
                EventType::PointerDown
            } else {
                EventType::PointerUp
            },
            sample: PointerSample {
                pointer_id,
                kind: PointerKind::Mouse,
                button: Some(button),
                buttons_mask: if pressed { bit } else { 0 },
                x,
                y,
                pressure: if pressed { 1.0 } else { 0.0 },
                tilt_x: 0.0,
                tilt_y: 0.0,
                twist: 0.0,
            },
            modifiers: Modifiers::from_key_modifiers(self.modifiers),
        })
    }

    #[cfg(test)]
    pub(super) fn on_pointer_axis(&mut self, is_vertical: bool, value: f64) -> Option<NativeEvent> {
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

    /// Two-axis Wayland scroll emission (`+dx` = right, `+dy` = down).
    pub(super) fn on_pointer_axis_2d(
        &mut self,
        dx: f64,
        dy: f64,
        phase: ScrollPhase,
    ) -> Option<NativeEvent> {
        let id = self.pointer_focus?;
        let (x, y) = self.pointer_pos;
        Some(NativeEvent::Scroll {
            id,
            x,
            y,
            delta: ScrollDelta {
                dx: dx as f32,
                dy: dy as f32,
                phase,
            },
            modifiers: Modifiers::from_key_modifiers(self.modifiers),
        })
    }

    pub(super) fn on_touch_down(
        &mut self,
        window: WindowId,
        touch_id: i32,
        x: f64,
        y: f64,
    ) -> NativeEvent {
        let (px, py) = (x as f32, y as f32);
        self.active_touch_ids.insert(touch_id, (window, px, py));
        NativeEvent::Pointer {
            id: window,
            event_type: EventType::PointerDown,
            sample: PointerSample {
                pointer_id: touch_id.max(0) as u32,
                kind: PointerKind::Touch,
                button: Some(PointerButton::Primary),
                buttons_mask: 0x01,
                x: px,
                y: py,
                pressure: 1.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                twist: 0.0,
            },
            modifiers: Modifiers::from_key_modifiers(self.modifiers),
        }
    }

    #[cfg_attr(
        not(all(target_os = "linux", feature = "linux-wayland")),
        allow(dead_code)
    )]
    pub(super) fn on_touch_motion(&mut self, touch_id: i32, x: f64, y: f64) -> Option<NativeEvent> {
        let entry = self.active_touch_ids.get_mut(&touch_id)?;
        let (px, py) = (x as f32, y as f32);
        entry.1 = px;
        entry.2 = py;
        Some(NativeEvent::Pointer {
            id: entry.0,
            event_type: EventType::PointerMove,
            sample: PointerSample {
                pointer_id: touch_id.max(0) as u32,
                kind: PointerKind::Touch,
                button: None,
                buttons_mask: 0x01,
                x: px,
                y: py,
                pressure: 1.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                twist: 0.0,
            },
            modifiers: Modifiers::from_key_modifiers(self.modifiers),
        })
    }

    #[cfg_attr(
        not(all(target_os = "linux", feature = "linux-wayland")),
        allow(dead_code)
    )]
    pub(super) fn on_touch_up(&mut self, touch_id: i32) -> Option<NativeEvent> {
        let (id, x, y) = self.active_touch_ids.remove(&touch_id)?;
        Some(NativeEvent::Pointer {
            id,
            event_type: EventType::PointerUp,
            sample: PointerSample {
                pointer_id: touch_id.max(0) as u32,
                kind: PointerKind::Touch,
                button: Some(PointerButton::Primary),
                buttons_mask: 0,
                x,
                y,
                pressure: 0.0,
                tilt_x: 0.0,
                tilt_y: 0.0,
                twist: 0.0,
            },
            modifiers: Modifiers::from_key_modifiers(self.modifiers),
        })
    }

    pub(super) fn on_touch_cancel(&mut self) -> Vec<NativeEvent> {
        let drained = std::mem::take(&mut self.active_touch_ids);
        drained
            .into_iter()
            .map(|(touch_id, (id, _, _))| NativeEvent::PointerCancel {
                id,
                pointer_id: touch_id.max(0) as u32,
            })
            .collect()
    }

    #[cfg_attr(
        not(all(target_os = "linux", feature = "linux-wayland")),
        allow(dead_code)
    )]
    pub(super) fn clear_touches(&mut self) {
        self.active_touch_ids.clear();
    }

    pub(super) fn on_keyboard_enter(&mut self, window: WindowId) -> ShellEvent {
        self.keyboard_focus = Some(window);
        ShellEvent::FocusChanged {
            id: window,
            focused: true,
        }
    }

    pub(super) fn on_keyboard_leave(&mut self, window: WindowId) -> Option<ShellEvent> {
        if self.keyboard_focus == Some(window) {
            self.keyboard_focus = None;
            self.pressed_keys.clear();
            self.active_repeat = None;
            Some(ShellEvent::FocusChanged {
                id: window,
                focused: false,
            })
        } else {
            None
        }
    }

    pub(super) fn on_keyboard_modifiers(&mut self, depressed: u32, latched: u32, locked: u32) {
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

    pub(super) fn on_keyboard_repeat_info(&mut self, rate: i32, delay_ms: i32) {
        self.repeat_rate = rate.max(0);
        self.repeat_delay_ms = delay_ms.max(0);
        if self.repeat_rate == 0 {
            self.active_repeat = None;
        }
    }

    /// 处理带单调毫秒时间戳的 `wl_keyboard.key`，并按需布防/取消客户端按键重复状态机。
    pub(super) fn on_keyboard_key_at(
        &mut self,
        keycode: u32,
        pressed: bool,
        now_ms: u64,
    ) -> (Option<NativeEvent>, Option<ShellEvent>) {
        self.update_modifier_from_key(keycode, pressed);
        if pressed {
            if !self.pressed_keys.contains(&keycode) {
                self.pressed_keys.push(keycode);
            }
            if !is_modifier_evdev_key(keycode) {
                if self.keyboard_focus.is_some() && self.repeat_rate > 0 {
                    let delay_ms = u64::try_from(self.repeat_delay_ms.max(0)).unwrap_or(0);
                    self.active_repeat = Some(ActiveKeyRepeat {
                        keycode,
                        next_repeat_ms: now_ms.saturating_add(delay_ms),
                    });
                } else {
                    self.active_repeat = None;
                }
            }
        } else {
            self.pressed_keys.retain(|&k| k != keycode);
            if self
                .active_repeat
                .as_ref()
                .is_some_and(|r| r.keycode == keycode)
            {
                self.active_repeat = None;
            }
        }
        let Some(id) = self.keyboard_focus else {
            return (None, None);
        };
        self.translate_key_event(id, keycode, pressed)
    }

    /// 处理 `wl_keyboard.key` 并返回可选的 `(Option<NativeEvent>, Option<ShellEvent>)`。
    #[cfg(test)]
    pub(super) fn on_keyboard_key(
        &mut self,
        keycode: u32,
        pressed: bool,
    ) -> (Option<NativeEvent>, Option<ShellEvent>) {
        self.on_keyboard_key_at(keycode, pressed, 0)
    }

    /// 推进按键重复定时器，单次最多合成 [`MAX_KEY_REPEATS_PER_TICK`] 个重复事件并快进积压。
    pub(super) fn tick_key_repeat(&mut self, now_ms: u64) -> (Vec<NativeEvent>, Vec<ShellEvent>) {
        let mut native_events = Vec::new();
        let mut shell_events = Vec::new();
        let (Some(id), true) = (self.keyboard_focus, self.repeat_rate > 0) else {
            self.active_repeat = None;
            return (native_events, shell_events);
        };
        let Some(mut repeat) = self.active_repeat.take() else {
            return (native_events, shell_events);
        };
        let interval_ms = (1000u64 / self.repeat_rate as u64).max(1);
        let mut emitted = 0;
        while repeat.next_repeat_ms <= now_ms && emitted < MAX_KEY_REPEATS_PER_TICK {
            let (native, shell) = self.translate_key_event(id, repeat.keycode, true);
            if let Some(ev) = native {
                native_events.push(ev);
            }
            if let Some(ev) = shell {
                shell_events.push(ev);
            }
            repeat.next_repeat_ms = repeat.next_repeat_ms.saturating_add(interval_ms);
            emitted += 1;
        }
        // Fast-forward past stalled time so resuming never floods downstream with old repeats.
        if repeat.next_repeat_ms <= now_ms {
            repeat.next_repeat_ms = now_ms.saturating_add(interval_ms);
        }
        self.active_repeat = Some(repeat);
        (native_events, shell_events)
    }

    fn translate_key_event(
        &self,
        id: WindowId,
        keycode: u32,
        pressed: bool,
    ) -> (Option<NativeEvent>, Option<ShellEvent>) {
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

    pub(super) const fn modifiers(&self) -> KeyModifiers {
        self.modifiers
    }

    pub(super) fn set_modifiers(&mut self, modifiers: KeyModifiers) {
        self.modifiers = modifiers;
    }

    pub(super) const fn last_pointer_button(&self) -> Option<PointerButton> {
        self.last_pointer_button
    }

    pub(super) fn set_pointer_button(&mut self, button: PointerButton) {
        self.last_pointer_button = Some(button);
    }

    #[cfg(test)]
    pub(super) const fn repeat_info(&self) -> (i32, i32) {
        (self.repeat_rate, self.repeat_delay_ms)
    }
}

/// Default bounded fallback timeout (100 ms) for `wl_surface.frame` callbacks so
/// occluded or minimized windows never deadlock frame submission.
pub(super) const DEFAULT_FRAME_CALLBACK_TIMEOUT_NS: u64 = 100_000_000;

/// Computes saturated physical pixel dimensions `(logical_w * scale, logical_h * scale)`.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) const fn apply_scale_to_buffer_dims(
    logical_w: u32,
    logical_h: u32,
    scale: u32,
) -> (u32, u32) {
    let w = if logical_w == 0 { 1 } else { logical_w };
    let h = if logical_h == 0 { 1 } else { logical_h };
    let s = if scale == 0 { 1 } else { scale };
    (w.saturating_mul(s), h.saturating_mul(s))
}

/// Resolves a Wayland-safe integer `wl_surface.set_buffer_scale` value for the buffer being
/// committed, falling back to `1` if the host has not yet scaled the buffer up to avoid
/// triggering a protocol `invalid_size` error.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) const fn resolve_commit_buffer_scale(
    logical_w: u32,
    logical_h: u32,
    buf_w: u32,
    buf_h: u32,
    desired_scale: u32,
) -> u32 {
    if desired_scale <= 1 {
        return 1;
    }
    // Protocol safety: Wayland requires buffer dimensions to be exact multiples of buffer_scale.
    if !buf_w.is_multiple_of(desired_scale) || !buf_h.is_multiple_of(desired_scale) {
        return 1;
    }
    let bw = buf_w as u64;
    let bh = buf_h as u64;
    let lw = logical_w as u64;
    let lh = logical_h as u64;
    let pw = lw.saturating_mul(desired_scale as u64);
    let ph = lh.saturating_mul(desired_scale as u64);
    let dist_phys = bw.abs_diff(pw).saturating_add(bh.abs_diff(ph));
    let dist_logical = bw.abs_diff(lw).saturating_add(bh.abs_diff(lh));
    if dist_phys < dist_logical {
        desired_scale
    } else {
        1
    }
}

/// Tracks `zxdg_toplevel_decoration_v1` SSD/CSD negotiation with graceful fallback when
/// the compositor does not advertise `zxdg_decoration_manager_v1`.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WaylandDecorationState {
    manager_available: bool,
    requested_mode: WaylandDecorationMode,
    configured_mode: WaylandDecorationMode,
}

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
impl WaylandDecorationState {
    #[must_use]
    pub(super) const fn new(manager_available: bool) -> Self {
        Self {
            manager_available,
            requested_mode: WaylandDecorationMode::Unknown,
            configured_mode: if manager_available {
                WaylandDecorationMode::Unknown
            } else {
                WaylandDecorationMode::ClientSide
            },
        }
    }

    pub(super) fn on_request_server_side(&mut self) {
        if self.manager_available {
            self.requested_mode = WaylandDecorationMode::ServerSide;
        }
    }

    #[cfg_attr(
        not(all(target_os = "linux", feature = "linux-wayland")),
        allow(dead_code)
    )]
    pub(super) fn on_request_client_side(&mut self) {
        if self.manager_available {
            self.requested_mode = WaylandDecorationMode::ClientSide;
        } else {
            self.configured_mode = WaylandDecorationMode::ClientSide;
        }
    }

    pub(super) fn on_configure(&mut self, mode: WaylandDecorationMode) -> WaylandDecorationMode {
        if !self.manager_available {
            self.configured_mode = WaylandDecorationMode::ClientSide;
            return self.configured_mode;
        }
        if matches!(
            mode,
            WaylandDecorationMode::ClientSide | WaylandDecorationMode::ServerSide
        ) {
            self.configured_mode = mode;
        }
        self.configured_mode
    }

    #[must_use]
    pub(super) const fn effective_mode(self) -> WaylandDecorationMode {
        self.configured_mode
    }

    #[cfg(test)]
    #[must_use]
    pub(super) const fn requested_mode(self) -> WaylandDecorationMode {
        self.requested_mode
    }
}

/// Recorded pointer press grab metadata tied to a specific Wayland window (`surface`-local logical dp).
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WaylandGrabInfo {
    pub(super) serial: u32,
    pub(super) window_id: WindowId,
    pub(super) press_x: f32,
    pub(super) press_y: f32,
}

/// Validate a Wayland `xdg_toplevel::move` request using logical window dimensions (never dividing
/// by `scale_factor`, since `wl_pointer` surface coords and `xdg_toplevel` sizes are both logical).
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
pub(super) fn validate_wayland_interactive_move(
    window_id: WindowId,
    win_logical_size: (u32, u32),
    grab: Option<WaylandGrabInfo>,
    is_frameless: bool,
    chrome: Option<&(forma_kernel::WindowChromeSpec, Vec<Rect>)>,
) -> Result<u32, FormaError> {
    let Some(grab) = grab else {
        return Err(FormaError::InvalidOperation {
            reason: "No pointer press serial available for interactive move".to_owned(),
        });
    };
    if grab.serial == 0 || grab.window_id != window_id {
        return Err(FormaError::InvalidOperation {
            reason: "Grab serial does not match target window for interactive move".to_owned(),
        });
    }
    if let Some((spec, interactive_rects)) = chrome {
        let zone = forma_kernel::resolve_chrome_hit_zone(
            spec,
            forma_kernel::Size {
                width: win_logical_size.0 as f32,
                height: win_logical_size.1 as f32,
            },
            (grab.press_x, grab.press_y),
            interactive_rects,
        );
        if zone != forma_kernel::ChromeHitZone::Drag {
            return Err(FormaError::InvalidOperation {
                reason: "Interactive move denied outside drag region".to_owned(),
            });
        }
    } else if is_frameless {
        return Err(FormaError::InvalidOperation {
            reason: "Frameless interactive move requires WindowChromeSpec drag regions".to_owned(),
        });
    }
    Ok(grab.serial)
}

/// Tracks bound `wl_output` integer scales, `wl_output.mode` refresh rates (mHz), and
/// per-window output membership to compute effective HiDPI scale transitions and VSync Hz.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct WaylandOutputTracker {
    outputs: BTreeMap<u32, u32>,
    output_refresh_mhz: BTreeMap<u32, u32>,
    surface_outputs: BTreeMap<u64, Vec<u32>>,
    window_scales: BTreeMap<u64, u32>,
}

/// Converts a `wl_output.mode` refresh rate in millihertz to clamped integer Hz (`1..=1000`).
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) const fn refresh_mhz_to_hz(refresh_mhz: u32) -> Option<u32> {
    if refresh_mhz == 0 {
        return None;
    }
    let hz = (refresh_mhz as u64 + 500) / 1000;
    Some(if hz == 0 {
        1
    } else if hz > 1000 {
        1000
    } else {
        hz as u32
    })
}

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
impl WaylandOutputTracker {
    #[must_use]
    pub(super) const fn new() -> Self {
        Self {
            outputs: BTreeMap::new(),
            output_refresh_mhz: BTreeMap::new(),
            surface_outputs: BTreeMap::new(),
            window_scales: BTreeMap::new(),
        }
    }

    pub(super) fn register_output(&mut self, name: u32, scale: u32) {
        self.outputs.insert(name, scale.max(1));
    }

    /// Records a `wl_output.mode` refresh rate (mHz) when `is_current` is `true` and returns the
    /// updated effective refresh rate (Hz), if any.
    pub(super) fn set_output_mode_refresh_mhz(
        &mut self,
        name: u32,
        is_current: bool,
        refresh_mhz: i32,
    ) -> Option<u32> {
        if !self.outputs.contains_key(&name) || !is_current || refresh_mhz <= 0 {
            return None;
        }
        self.output_refresh_mhz.insert(name, refresh_mhz as u32);
        self.effective_refresh_hz()
    }

    /// Returns the max current refresh rate (Hz) across inhabited outputs, or across all known
    /// outputs before any `wl_surface.enter` arrives (`None` when no mode event has arrived).
    #[must_use]
    pub(super) fn effective_refresh_hz(&self) -> Option<u32> {
        let inhabited_max = self
            .surface_outputs
            .values()
            .flat_map(|outs| outs.iter())
            .filter_map(|name| self.output_refresh_mhz.get(name).copied())
            .max();
        let best_mhz = inhabited_max.or_else(|| self.output_refresh_mhz.values().copied().max())?;
        refresh_mhz_to_hz(best_mhz)
    }

    pub(super) fn register_window(&mut self, window: WindowId, initial_scale: u32) {
        self.window_scales.insert(window.0, initial_scale.max(1));
        self.surface_outputs.entry(window.0).or_default();
    }

    pub(super) fn unregister_window(&mut self, window: WindowId) {
        self.surface_outputs.remove(&window.0);
        self.window_scales.remove(&window.0);
    }

    /// Removes a hot-unplugged `wl_output` global and recomputes affected windows' scales,
    /// falling back to `1` when no active outputs remain.
    pub(super) fn unregister_output(&mut self, output_name: u32) -> Vec<(WindowId, u32)> {
        self.outputs.remove(&output_name);
        self.output_refresh_mhz.remove(&output_name);
        let mut affected = Vec::new();
        for (&win_id, outs) in &mut self.surface_outputs {
            let before = outs.len();
            outs.retain(|&o| o != output_name);
            if outs.len() != before {
                affected.push(win_id);
            }
        }
        let mut changed = Vec::new();
        for win_id in affected {
            let next = self
                .surface_outputs
                .get(&win_id)
                .and_then(|outs| {
                    outs.iter()
                        .filter_map(|name| self.outputs.get(name).copied())
                        .max()
                })
                .unwrap_or(1);
            let prev = self.window_scales.get(&win_id).copied().unwrap_or(1);
            if next != prev {
                self.window_scales.insert(win_id, next);
                changed.push((WindowId(win_id), next));
            }
        }
        changed
    }

    /// Records a `wl_output.scale` event and returns every window whose effective integer
    /// scale changed.
    pub(super) fn set_output_scale(&mut self, name: u32, factor: i32) -> Vec<(WindowId, u32)> {
        // Ignore late wl_output.scale arriving after GlobalRemove to avoid phantom entries.
        if !self.outputs.contains_key(&name) {
            return Vec::new();
        }
        let clamped = u32::try_from(factor).unwrap_or(1).max(1);
        self.outputs.insert(name, clamped);
        let affected: Vec<u64> = self
            .surface_outputs
            .iter()
            .filter_map(|(&win_id, outs)| outs.contains(&name).then_some(win_id))
            .collect();
        let mut changed = Vec::new();
        for win_id in affected {
            if let Some(new_scale) = self.recompute_window_scale(win_id) {
                changed.push((WindowId(win_id), new_scale));
            }
        }
        changed
    }

    /// Records `wl_surface.enter` on an output and returns `Some(new_scale)` if effective
    /// scale changed.
    pub(super) fn on_surface_enter(&mut self, window: WindowId, output_name: u32) -> Option<u32> {
        let outs = self.surface_outputs.entry(window.0).or_default();
        if !outs.contains(&output_name) {
            outs.push(output_name);
        }
        self.recompute_window_scale(window.0)
    }

    /// Records `wl_surface.leave` on an output and returns `Some(new_scale)` if effective
    /// scale changed. When no outputs remain, the previous scale is retained to avoid
    /// transient leave/enter thrashing to 1x.
    pub(super) fn on_surface_leave(&mut self, window: WindowId, output_name: u32) -> Option<u32> {
        let outs = self.surface_outputs.get_mut(&window.0)?;
        outs.retain(|&o| o != output_name);
        if outs.is_empty() {
            return None;
        }
        self.recompute_window_scale(window.0)
    }

    #[must_use]
    pub(super) fn effective_scale(&self, window: WindowId) -> u32 {
        self.window_scales.get(&window.0).copied().unwrap_or(1)
    }

    fn recompute_window_scale(&mut self, win_id: u64) -> Option<u32> {
        let outs = self.surface_outputs.get(&win_id)?;
        let next = outs
            .iter()
            .filter_map(|name| self.outputs.get(name).copied())
            .max()?;
        let prev = self.window_scales.get(&win_id).copied().unwrap_or(1);
        if next == prev {
            return None;
        }
        self.window_scales.insert(win_id, next);
        Some(next)
    }
}

/// Tracks `wl_surface.frame` callback pacing with a bounded fallback timeout so occluded
/// or minimized windows never stall indefinitely.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WaylandFramePacer {
    pending: bool,
    requested_at_ns: Option<u64>,
    last_callback_time_ms: Option<u32>,
    timeout_ns: u64,
}

impl Default for WaylandFramePacer {
    fn default() -> Self {
        Self::new(DEFAULT_FRAME_CALLBACK_TIMEOUT_NS)
    }
}

impl WaylandFramePacer {
    #[must_use]
    pub(super) const fn new(timeout_ns: u64) -> Self {
        Self {
            pending: false,
            requested_at_ns: None,
            last_callback_time_ms: None,
            timeout_ns: if timeout_ns == 0 {
                DEFAULT_FRAME_CALLBACK_TIMEOUT_NS
            } else {
                timeout_ns
            },
        }
    }

    #[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
    pub(super) fn on_frame_requested(&mut self, now_ns: u64) {
        self.pending = true;
        self.requested_at_ns = Some(now_ns);
    }

    #[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
    pub(super) fn on_frame_done(&mut self, callback_time_ms: u32) {
        self.pending = false;
        self.requested_at_ns = None;
        self.last_callback_time_ms = Some(callback_time_ms);
    }

    #[must_use]
    pub(super) const fn is_ready(&self, now_ns: u64) -> bool {
        if !self.pending {
            return true;
        }
        match self.requested_at_ns {
            Some(requested) => now_ns.saturating_sub(requested) >= self.timeout_ns,
            None => true,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(super) const fn is_pending(&self) -> bool {
        self.pending
    }

    #[cfg(test)]
    #[must_use]
    pub(super) const fn last_callback_time_ms(&self) -> Option<u32> {
        self.last_callback_time_ms
    }
}

/// UTF-8 byte deletion counts from `zwp_text_input_v3::delete_surrounding_text`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaylandDeleteSurrounding {
    /// Bytes to delete immediately before the caret.
    pub before_bytes: u32,
    /// Bytes to delete immediately after the caret.
    pub after_bytes: u32,
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
pub(super) const MAX_PENDING_IME_EXT_EVENTS: usize = 256;

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
pub(super) fn push_bounded_ime<T>(queue: &mut VecDeque<T>, item: T) {
    if queue.len() >= MAX_PENDING_IME_EXT_EVENTS {
        let _ = queue.pop_front();
    }
    queue.push_back(item);
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
pub(super) fn extend_bounded_ime<T>(queue: &mut VecDeque<T>, items: impl IntoIterator<Item = T>) {
    for item in items {
        push_bounded_ime(queue, item);
    }
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
fn floor_char_boundary(text: &str, byte_offset: usize) -> usize {
    let mut boundary = byte_offset.min(text.len());
    while boundary > 0 && !text.is_char_boundary(boundary) {
        boundary -= 1;
    }
    boundary
}

#[cfg(test)]
fn ceil_char_boundary_up_to(text: &str, byte_offset: usize, limit: usize) -> usize {
    let mut boundary = byte_offset.min(limit).min(text.len());
    let cap = limit.min(text.len());
    while boundary < cap && !text.is_char_boundary(boundary) {
        boundary += 1;
    }
    boundary
}

/// Computes a UTF-8 char-boundary-safe byte slice range `[start, end)` for
/// `zwp_text_input_v3::delete_surrounding_text`, never splitting multi-byte code points or
/// deleting more bytes than requested.
#[cfg(test)]
#[must_use]
pub(super) fn clamp_delete_surrounding_utf8(
    text: &str,
    cursor_byte: usize,
    before_bytes: u32,
    after_bytes: u32,
) -> (usize, usize) {
    let cur = floor_char_boundary(text, cursor_byte);
    let raw_start = cur.saturating_sub(before_bytes as usize);
    let start = ceil_char_boundary_up_to(text, raw_start, cur);
    let raw_end = cur.saturating_add(after_bytes as usize).min(text.len());
    let end = floor_char_boundary(text, raw_end).max(cur);
    (start, end)
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
fn preedit_cursor_range_utf16(
    text: &str,
    cursor_begin: i32,
    cursor_end: i32,
) -> Option<(u32, u32)> {
    // Per zwp_text_input_v3, cursor_begin == -1 && cursor_end == -1 hides the caret.
    if cursor_begin < 0 && cursor_end < 0 {
        return None;
    }
    let begin = if cursor_begin < 0 {
        0
    } else {
        floor_char_boundary(text, usize::try_from(cursor_begin).unwrap_or(0))
    };
    let end = if cursor_end < 0 {
        0
    } else {
        floor_char_boundary(text, usize::try_from(cursor_end).unwrap_or(0))
    };
    let lo = begin.min(end);
    let hi = begin.max(end);
    let lo_u16 = u32::try_from(text[..lo].encode_utf16().count()).ok()?;
    let hi_u16 = u32::try_from(text[..hi].encode_utf16().count()).ok()?;
    Some((lo_u16, hi_u16))
}

/// Double-buffered `zwp_text_input_v3` state machine translating compositor IME events
/// into [`ShellEvent`] and [`ImeEvent`] streams.
#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct WaylandTextInputState {
    focused_window: Option<WindowId>,
    composing: bool,
    pending_preedit: Option<String>,
    pending_preedit_cursor: Option<u32>,
    pending_preedit_cursor_range: Option<(u32, u32)>,
    last_preedit_cursor_range: Option<(u32, u32)>,
    pending_delete_surrounding: Option<WaylandDeleteSurrounding>,
    delete_surrounding_events: VecDeque<(WindowId, WaylandDeleteSurrounding)>,
    preedit_cursor_updates: VecDeque<(WindowId, Option<(u32, u32)>)>,
    pending_commit: Option<String>,
    cursor_rect: Option<ImeCursorRect>,
    last_serial: u32,
}

#[cfg(any(all(target_os = "linux", feature = "linux-wayland"), test))]
impl WaylandTextInputState {
    #[must_use]
    pub(super) const fn new() -> Self {
        Self {
            focused_window: None,
            composing: false,
            pending_preedit: None,
            pending_preedit_cursor: None,
            pending_preedit_cursor_range: None,
            last_preedit_cursor_range: None,
            pending_delete_surrounding: None,
            delete_surrounding_events: VecDeque::new(),
            preedit_cursor_updates: VecDeque::new(),
            pending_commit: None,
            cursor_rect: None,
            last_serial: 0,
        }
    }

    pub(super) fn on_enter(&mut self, win: WindowId) {
        self.focused_window = Some(win);
        self.pending_preedit = None;
        self.pending_preedit_cursor = None;
        self.pending_preedit_cursor_range = None;
        self.pending_delete_surrounding = None;
        self.pending_commit = None;
    }

    pub(super) fn on_leave(&mut self, win: WindowId) -> (Vec<ShellEvent>, Vec<ImeEvent>) {
        if self.focused_window != Some(win) {
            return (Vec::new(), Vec::new());
        }
        self.focused_window = None;
        self.pending_preedit = None;
        self.pending_preedit_cursor = None;
        self.pending_preedit_cursor_range = None;
        self.pending_delete_surrounding = None;
        self.pending_commit = None;
        if self.composing {
            self.composing = false;
            self.last_preedit_cursor_range = None;
            push_bounded_ime(&mut self.preedit_cursor_updates, (win, None));
            (
                vec![ShellEvent::CompositionCancelled { id: win }],
                vec![ImeEvent::Cancel],
            )
        } else {
            self.last_preedit_cursor_range = None;
            (Vec::new(), Vec::new())
        }
    }

    pub(super) fn on_delete_surrounding(&mut self, before_length: u32, after_length: u32) {
        if before_length == 0 && after_length == 0 {
            self.pending_delete_surrounding = None;
            return;
        }
        self.pending_delete_surrounding = Some(WaylandDeleteSurrounding {
            before_bytes: before_length,
            after_bytes: after_length,
        });
    }

    pub(super) fn on_preedit(&mut self, text: Option<String>, cursor_begin: i32, cursor_end: i32) {
        match text {
            Some(s) if !s.is_empty() => {
                let range = preedit_cursor_range_utf16(&s, cursor_begin, cursor_end);
                self.pending_preedit_cursor = range.map(|(lo, _)| lo);
                self.pending_preedit_cursor_range = range;
                self.pending_preedit = Some(s);
            }
            Some(_) | None => {
                self.pending_preedit_cursor = None;
                self.pending_preedit_cursor_range = None;
                self.pending_preedit = Some(String::new());
            }
        }
    }

    pub(super) fn on_commit(&mut self, text: Option<String>) {
        self.pending_commit = text;
    }

    pub(super) fn on_done(&mut self, serial: u32) -> (Vec<ShellEvent>, Vec<ImeEvent>) {
        self.last_serial = serial;
        let delete_surrounding = self.pending_delete_surrounding.take();
        let commit = self.pending_commit.take();
        let preedit = self.pending_preedit.take();
        let _cursor = self.pending_preedit_cursor.take();
        let cursor_range = self.pending_preedit_cursor_range.take();
        let Some(id) = self.focused_window else {
            return (Vec::new(), Vec::new());
        };
        let mut shell = Vec::new();
        let mut ime = Vec::new();

        // Per text-input-unstable-v3, apply delete_surrounding_text before commit and preedit.
        if let Some(del) = delete_surrounding {
            push_bounded_ime(&mut self.delete_surrounding_events, (id, del));
        }

        // Apply commit before preedit per text-input-unstable-v3 double-buffered ordering
        // so committing closes an active composition without emitting a spurious cancel.
        if let Some(text) = commit.filter(|s| !s.is_empty()) {
            if self.composing {
                self.composing = false;
                self.last_preedit_cursor_range = None;
                push_bounded_ime(&mut self.preedit_cursor_updates, (id, None));
                shell.push(ShellEvent::CompositionEnded {
                    id,
                    text: text.clone(),
                });
                ime.push(ImeEvent::Commit(text));
            } else {
                let cleaned: String = text.chars().filter(|c| !c.is_control()).collect();
                if !cleaned.is_empty() {
                    shell.push(ShellEvent::TextInput { id, text: cleaned });
                }
            }
        }

        if let Some(text) = preedit {
            if !text.is_empty() {
                if !self.composing {
                    self.composing = true;
                    shell.push(ShellEvent::CompositionBegan { id });
                    ime.push(ImeEvent::Begin);
                }
                self.last_preedit_cursor_range = cursor_range;
                push_bounded_ime(&mut self.preedit_cursor_updates, (id, cursor_range));
                shell.push(ShellEvent::CompositionUpdated {
                    id,
                    text: text.clone(),
                });
                ime.push(ImeEvent::Preedit(text));
            } else if self.composing {
                self.composing = false;
                self.last_preedit_cursor_range = None;
                push_bounded_ime(&mut self.preedit_cursor_updates, (id, None));
                shell.push(ShellEvent::CompositionCancelled { id });
                ime.push(ImeEvent::Cancel);
            }
        }

        (shell, ime)
    }

    pub(super) fn take_delete_surrounding_events(
        &mut self,
    ) -> Vec<(WindowId, WaylandDeleteSurrounding)> {
        self.delete_surrounding_events.drain(..).collect()
    }

    pub(super) fn take_preedit_cursor_updates(&mut self) -> Vec<(WindowId, Option<(u32, u32)>)> {
        self.preedit_cursor_updates.drain(..).collect()
    }

    #[cfg(test)]
    #[must_use]
    pub(super) const fn preedit_cursor_range(&self) -> Option<(u32, u32)> {
        self.last_preedit_cursor_range
    }

    pub(super) fn set_cursor_rect(&mut self, rect: ImeCursorRect) {
        self.cursor_rect = Some(rect);
    }

    #[must_use]
    pub(super) fn cursor_rect_i32(&self) -> Option<(i32, i32, i32, i32)> {
        let rect = self.cursor_rect?;
        if !rect.x.is_finite()
            || !rect.y.is_finite()
            || !rect.width.is_finite()
            || !rect.height.is_finite()
        {
            return None;
        }
        // Largest exact i32 representable in f32 (i32::MAX rounds up to 2^31 in f32).
        const MAX_F32_I32: f32 = 2_147_483_520.0;
        let x = rect.x.floor().clamp(0.0, MAX_F32_I32) as i32;
        let y = rect.y.floor().clamp(0.0, MAX_F32_I32) as i32;
        let w = rect.width.ceil().clamp(1.0, MAX_F32_I32) as i32;
        let h = rect.height.ceil().clamp(1.0, MAX_F32_I32) as i32;
        Some((x, y, w, h))
    }

    #[must_use]
    pub(super) const fn focused_window(&self) -> Option<WindowId> {
        self.focused_window
    }

    #[cfg(test)]
    #[must_use]
    pub(super) const fn is_composing(&self) -> bool {
        self.composing
    }

    #[cfg(test)]
    #[must_use]
    pub(super) const fn pending_preedit_cursor(&self) -> Option<u32> {
        self.pending_preedit_cursor
    }

    #[cfg(test)]
    #[must_use]
    pub(super) const fn last_serial(&self) -> u32 {
        self.last_serial
    }
}

/// Upper bound on MIME types tracked per incoming `wl_data_offer`.
#[cfg_attr(
    not(all(target_os = "linux", feature = "linux-wayland")),
    allow(dead_code)
)]
pub(super) const MAX_CLIPBOARD_MIMES: usize = 64;

/// Selects the preferred UTF-8 text MIME type advertised by a `wl_data_offer`.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) fn select_preferred_text_mime(mimes: &[String]) -> Option<&'static str> {
    ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
        .into_iter()
        .find(|&candidate| mimes.iter().any(|m| m == candidate))
}

/// Enforces [`forma_kernel::MAX_CLIPBOARD_BYTES`] and decodes UTF-8 clipboard bytes.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) fn decode_clipboard_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.len() > forma_kernel::MAX_CLIPBOARD_BYTES {
        return None;
    }
    std::str::from_utf8(bytes).ok().map(str::to_owned)
}

/// Selects `"text/html"` when advertised by a `wl_data_offer`.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) fn select_html_mime(mimes: &[String]) -> Option<&'static str> {
    mimes
        .iter()
        .any(|m| m == "text/html")
        .then_some("text/html")
}

/// Selects the preferred image MIME type (`image/png` when `clipboard-png` is enabled, else `image/bmp`).
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) fn select_preferred_image_mime(mimes: &[String]) -> Option<&'static str> {
    let order: &[&'static str] = if cfg!(feature = "clipboard-png") {
        &["image/png", "image/bmp", "image/x-bmp"]
    } else {
        &["image/bmp", "image/x-bmp"]
    };
    order
        .iter()
        .copied()
        .find(|&candidate| mimes.iter().any(|m| m == candidate))
}

/// Selects `"text/uri-list"` when advertised by a `wl_data_offer`.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) fn select_uri_list_mime(mimes: &[String]) -> Option<&'static str> {
    mimes
        .iter()
        .any(|m| m == "text/uri-list")
        .then_some("text/uri-list")
}

/// Deduplicates and selects at most 4 preferred MIME types across text/html/image/uri-list.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) fn collect_supported_mimes(mimes: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(4);
    for sel in [
        select_preferred_text_mime(mimes),
        select_html_mime(mimes),
        select_preferred_image_mime(mimes),
        select_uri_list_mime(mimes),
    ]
    .into_iter()
    .flatten()
    {
        if !out.iter().any(|m| m == sel) {
            out.push(sel.to_owned());
        }
    }
    out
}

/// Pre-encoded outgoing Wayland clipboard representations (zero `unsafe`).
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct EncodedClipboard {
    pub(super) payload: forma_kernel::ClipboardPayload,
    pub(super) png_bytes: Option<Vec<u8>>,
    pub(super) bmp_bytes: Option<Vec<u8>>,
    pub(super) uri_list_bytes: Option<Vec<u8>>,
}

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
impl EncodedClipboard {
    pub(super) fn encode(
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<Self, forma_kernel::FormaError> {
        payload.validate()?;
        let (png_bytes, bmp_bytes) = match payload.image_rgba.as_ref() {
            Some(img) => {
                let png = match crate::common::clipboard_codec::encode_png_rgba(img) {
                    Ok(bytes) => Some(bytes),
                    Err(forma_kernel::FormaError::CapabilityDenied { .. }) => None,
                    Err(err) => return Err(err),
                };
                let bmp = Some(crate::common::clipboard_codec::encode_bmp_rgba32(img)?);
                (png, bmp)
            }
            None => (None, None),
        };
        let uri_list_bytes = if payload.file_uris.is_empty() {
            None
        } else {
            Some(crate::common::clipboard_codec::encode_uri_list(
                &payload.file_uris,
            )?)
        };
        Ok(Self {
            payload: payload.clone(),
            png_bytes,
            bmp_bytes,
            uri_list_bytes,
        })
    }

    pub(super) fn offered_mimes(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.payload.plain_text.is_some() {
            out.push("text/plain;charset=utf-8");
            out.push("text/plain");
        }
        if self.payload.html.is_some() {
            out.push("text/html");
        }
        if self.png_bytes.is_some() {
            out.push("image/png");
        }
        if self.bmp_bytes.is_some() {
            out.push("image/bmp");
        }
        if self.uri_list_bytes.is_some() {
            out.push("text/uri-list");
        }
        out
    }

    pub(super) fn bytes_for_mime(&self, mime: &str) -> Option<Vec<u8>> {
        match mime {
            "text/plain;charset=utf-8" | "UTF8_STRING" | "text/plain" => self
                .payload
                .plain_text
                .as_ref()
                .map(|s| s.as_bytes().to_vec()),
            "text/html" => self.payload.html.as_ref().map(|s| s.as_bytes().to_vec()),
            "image/png" => self.png_bytes.clone(),
            "image/bmp" | "image/x-bmp" => self.bmp_bytes.clone(),
            "text/uri-list" => self.uri_list_bytes.clone(),
            _ => None,
        }
    }
}

/// Decodes one received Wayland MIME chunk into `payload` using bounded wire limits.
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
pub(super) fn max_wire_for_mime(mime: &str) -> usize {
    if mime == "text/html" {
        forma_kernel::MAX_CLIPBOARD_HTML_WIRE_BYTES
    } else if matches!(mime, "image/png" | "image/bmp" | "image/x-bmp") {
        forma_kernel::MAX_CLIPBOARD_IMAGE_WIRE_BYTES
    } else {
        forma_kernel::MAX_CLIPBOARD_BYTES
    }
}

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
pub(super) fn apply_mime_bytes_to_payload(
    payload: &mut forma_kernel::ClipboardPayload,
    mime: &str,
    bytes: &[u8],
) -> bool {
    if bytes.is_empty() || bytes.len() > max_wire_for_mime(mime) {
        return false;
    }
    match mime {
        "text/plain;charset=utf-8" | "UTF8_STRING" | "text/plain" => {
            if let Some(text) = decode_clipboard_bytes(bytes) {
                payload.plain_text = Some(text);
                return true;
            }
        }
        "text/html" => {
            if let Ok(html) = std::str::from_utf8(bytes)
                && html.len() <= forma_kernel::MAX_CLIPBOARD_BYTES
            {
                payload.html = Some(html.to_owned());
                return true;
            }
        }
        "image/png" => {
            if let Ok(img) = crate::common::clipboard_codec::decode_png_rgba(bytes) {
                payload.image_rgba = Some(img);
                return true;
            }
        }
        "image/bmp" | "image/x-bmp" => {
            if payload.image_rgba.is_none()
                && let Ok(img) = crate::common::clipboard_codec::decode_bmp_rgba32(bytes)
            {
                payload.image_rgba = Some(img);
                return true;
            }
        }
        "text/uri-list" => {
            if let Ok(uris) = crate::common::clipboard_codec::parse_uri_list_uris(bytes) {
                payload.file_uris = uris;
                return true;
            }
        }
        _ => {}
    }
    false
}

/// Bounded Wayland `wl_data_device` clipboard state (zero `unsafe`).
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct WaylandClipboardState {
    last_input_serial: u32,
    last_drag_serial: Option<u32>,
    outgoing: Option<EncodedClipboard>,
    outgoing_drag: Option<EncodedClipboard>,
    cached_payload: Option<forma_kernel::ClipboardPayload>,
}

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
impl WaylandClipboardState {
    #[must_use]
    pub(super) const fn new() -> Self {
        Self {
            last_input_serial: 0,
            last_drag_serial: None,
            outgoing: None,
            outgoing_drag: None,
            cached_payload: None,
        }
    }

    #[must_use]
    pub(super) const fn last_input_serial(&self) -> u32 {
        self.last_input_serial
    }

    pub(super) fn set_last_input_serial(&mut self, serial: u32) {
        self.last_input_serial = serial;
    }

    #[must_use]
    pub(super) const fn last_drag_serial(&self) -> Option<u32> {
        self.last_drag_serial
    }

    pub(super) fn set_last_drag_serial(&mut self, serial: Option<u32>) {
        self.last_drag_serial = serial;
    }

    #[must_use]
    pub(super) fn outgoing_drag_encoded(&self) -> Option<&EncodedClipboard> {
        self.outgoing_drag.as_ref()
    }

    pub(super) fn set_outgoing_drag_encoded(&mut self, encoded: Option<EncodedClipboard>) {
        self.outgoing_drag = encoded;
    }

    #[must_use]
    pub(super) fn outgoing_text(&self) -> Option<&str> {
        self.outgoing
            .as_ref()
            .and_then(|o| o.payload.plain_text.as_deref())
    }

    #[cfg_attr(
        not(all(target_os = "linux", feature = "linux-wayland")),
        allow(dead_code)
    )]
    #[must_use]
    pub(super) fn outgoing_encoded(&self) -> Option<&EncodedClipboard> {
        self.outgoing.as_ref()
    }

    #[cfg_attr(
        not(all(target_os = "linux", feature = "linux-wayland")),
        allow(dead_code)
    )]
    pub(super) fn set_outgoing_encoded(&mut self, encoded: Option<EncodedClipboard>) {
        self.outgoing = encoded;
    }

    pub(super) fn set_outgoing_text(&mut self, text: Option<String>) -> bool {
        match text {
            Some(s) if s.len() <= forma_kernel::MAX_CLIPBOARD_BYTES => {
                self.outgoing = Some(EncodedClipboard {
                    payload: forma_kernel::ClipboardPayload::from_plain_text(s),
                    png_bytes: None,
                    bmp_bytes: None,
                    uri_list_bytes: None,
                });
                true
            }
            Some(_) => false,
            None => {
                self.outgoing = None;
                true
            }
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(super) fn cached_selection(&self) -> Option<&str> {
        self.cached_payload
            .as_ref()
            .and_then(|p| p.plain_text.as_deref())
    }

    #[cfg_attr(
        not(all(target_os = "linux", feature = "linux-wayland")),
        allow(dead_code)
    )]
    pub(super) fn set_cached_payload(&mut self, payload: Option<forma_kernel::ClipboardPayload>) {
        self.cached_payload = payload;
    }

    pub(super) fn set_cached_selection(&mut self, text: Option<String>) -> bool {
        match text {
            Some(s) if s.len() <= forma_kernel::MAX_CLIPBOARD_BYTES => {
                self.cached_payload = Some(forma_kernel::ClipboardPayload::from_plain_text(s));
                true
            }
            Some(_) => false,
            None => {
                self.cached_payload = None;
                true
            }
        }
    }
}

/// Per-window pure-Rust Wayland `wl_data_device` drag-and-drop state (zero `unsafe`).
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct WaylandDndState {
    active_window: Option<WindowId>,
    last_pos: (f32, f32),
    trackers: std::collections::BTreeMap<WindowId, crate::common::drag_drop::DragDropTracker>,
}

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
impl WaylandDndState {
    #[must_use]
    pub(super) const fn new() -> Self {
        Self {
            active_window: None,
            last_pos: (0.0, 0.0),
            trackers: std::collections::BTreeMap::new(),
        }
    }

    pub(super) fn on_enter(&mut self, win: WindowId, mimes: Vec<String>, x: f32, y: f32) {
        if let Some(prev) = self.active_window.take()
            && prev != win
        {
            let _ = self
                .trackers
                .entry(prev)
                .or_default()
                .push(forma_kernel::DragDropEvent::Leave);
        }
        self.active_window = Some(win);
        self.last_pos = (x, y);
        let _ = self
            .trackers
            .entry(win)
            .or_default()
            .push(forma_kernel::DragDropEvent::Enter(mimes, x, y));
    }

    pub(super) fn on_motion(&mut self, x: f32, y: f32) {
        if let Some(win) = self.active_window {
            self.last_pos = (x, y);
            let _ = self
                .trackers
                .entry(win)
                .or_default()
                .push(forma_kernel::DragDropEvent::Over(x, y));
        }
    }

    pub(super) fn on_leave(&mut self) {
        if let Some(win) = self.active_window.take() {
            let _ = self
                .trackers
                .entry(win)
                .or_default()
                .push(forma_kernel::DragDropEvent::Leave);
        }
    }

    pub(super) fn on_drop_begin(&mut self) -> Option<(WindowId, f32, f32)> {
        let win = self.active_window.take()?;
        Some((win, self.last_pos.0, self.last_pos.1))
    }

    pub(super) fn finish_drop(
        &mut self,
        win: WindowId,
        payload: Option<forma_kernel::ClipboardPayload>,
        x: f32,
        y: f32,
    ) {
        let ev = match payload {
            Some(p) if !p.is_empty() && p.validate().is_ok() => {
                forma_kernel::DragDropEvent::Drop(p, x, y)
            }
            _ => forma_kernel::DragDropEvent::Leave,
        };
        let _ = self.trackers.entry(win).or_default().push(ev);
    }

    pub(super) fn remove_window(&mut self, win: WindowId) {
        if self.active_window == Some(win) {
            self.active_window = None;
        }
        self.trackers.remove(&win);
    }

    pub(super) fn drain_for_window(&mut self, win: WindowId) -> Vec<forma_kernel::DragDropEvent> {
        self.trackers
            .get_mut(&win)
            .map(crate::common::drag_drop::DragDropTracker::drain)
            .unwrap_or_default()
    }
}

/// 交互式窗口拖拽缩放边缘（取值对齐 `xdg_toplevel::resize_edge` 协议规范）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum WaylandResizeEdge {
    /// 无缩放边缘。
    #[default]
    None = 0,
    /// 上边缘。
    Top = 1,
    /// 下边缘。
    Bottom = 2,
    /// 左边缘。
    Left = 4,
    /// 左上角。
    TopLeft = 5,
    /// 左下角。
    BottomLeft = 6,
    /// 右边缘。
    Right = 8,
    /// 右上角。
    TopRight = 9,
    /// 右下角。
    BottomRight = 10,
}

/// `xdg_popup` 锚点位置（取值对齐 `xdg_positioner::anchor`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum WaylandPopupAnchor {
    /// 锚矩形中心。
    #[default]
    None = 0,
    /// 上边中点。
    Top = 1,
    /// 下边中点。
    Bottom = 2,
    /// 左边中点。
    Left = 3,
    /// 右边中点。
    Right = 4,
    /// 左上角。
    TopLeft = 5,
    /// 左下角。
    BottomLeft = 6,
    /// 右上角。
    TopRight = 7,
    /// 右下角。
    BottomRight = 8,
}

/// `xdg_popup` 相对锚点的展开方向（取值对齐 `xdg_positioner::gravity`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum WaylandPopupGravity {
    /// 居中对齐锚点。
    #[default]
    None = 0,
    /// 向上展开。
    Top = 1,
    /// 向下展开。
    Bottom = 2,
    /// 向左展开。
    Left = 3,
    /// 向右展开。
    Right = 4,
    /// 向左上展开。
    TopLeft = 5,
    /// 向左下展开。
    BottomLeft = 6,
    /// 向右上展开。
    TopRight = 7,
    /// 向右下展开。
    BottomRight = 8,
}

/// 经校验的 `xdg_positioner` 整型几何参数（防止非正尺寸或非有限值触发协议 `invalid_input`）。
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ValidatedPopupParams {
    pub(super) anchor_x: i32,
    pub(super) anchor_y: i32,
    pub(super) anchor_w: i32,
    pub(super) anchor_h: i32,
    pub(super) width: i32,
    pub(super) height: i32,
}

/// `xdg_popup` 创建参数（菜单、下拉框及嵌套弹窗通用，`<'a>` 无借用）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaylandPopupSpec {
    /// 相对父表面几何的逻辑锚矩形（宽高须 `>= 1`）。
    pub anchor_rect: Rect,
    /// 弹窗逻辑宽度（须 `>= 1`）。
    pub width: u32,
    /// 弹窗逻辑高度（须 `>= 1`）。
    pub height: u32,
    /// 锚矩形上的锚点位置。
    pub anchor: WaylandPopupAnchor,
    /// 弹窗相对锚点的展开方向。
    pub gravity: WaylandPopupGravity,
    /// 水平偏移（逻辑像素）。
    pub offset_x: i32,
    /// 垂直偏移（逻辑像素）。
    pub offset_y: i32,
    /// `xdg_positioner::constraint_adjustment` 位掩码。
    pub constraint_adjustment: u32,
    /// 是否在初始提交前尝试请求显式输入抓取（`xdg_popup.grab`）。
    pub grab: bool,
}

impl WaylandPopupSpec {
    /// 校验弹窗尺寸与锚矩形并转换为安全的 `xdg_positioner` 整型参数。
    ///
    /// # Errors
    /// 宽高为 0、锚矩形非有限/宽高小于 1 或超出 `i32` 范围时返回 [`FormaError::InvalidOperation`]。
    #[cfg_attr(
        not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
        allow(dead_code)
    )]
    pub(super) fn validated_positioner_params(&self) -> Result<ValidatedPopupParams, FormaError> {
        if self.width == 0 || self.height == 0 {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland popup dimensions must be non-zero".to_owned(),
            });
        }
        let width = i32::try_from(self.width).map_err(|_| FormaError::InvalidOperation {
            reason: format!("Wayland popup width {} exceeds i32::MAX", self.width),
        })?;
        let height = i32::try_from(self.height).map_err(|_| FormaError::InvalidOperation {
            reason: format!("Wayland popup height {} exceeds i32::MAX", self.height),
        })?;
        let r = self.anchor_rect;
        if !r.x.is_finite() || !r.y.is_finite() || !r.width.is_finite() || !r.height.is_finite() {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland popup anchor_rect must be finite".to_owned(),
            });
        }
        let x_f = r.x.floor();
        let y_f = r.y.floor();
        let w_f = r.width.floor();
        let h_f = r.height.floor();
        if w_f < 1.0 || h_f < 1.0 {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland popup anchor_rect width and height must be >= 1".to_owned(),
            });
        }
        const MIN_F32_I32: f32 = i32::MIN as f32;
        const MAX_F32_I32: f32 = 2_147_483_520.0;
        if x_f < MIN_F32_I32
            || x_f > MAX_F32_I32
            || y_f < MIN_F32_I32
            || y_f > MAX_F32_I32
            || w_f > MAX_F32_I32
            || h_f > MAX_F32_I32
        {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland popup anchor_rect exceeds i32 range".to_owned(),
            });
        }
        Ok(ValidatedPopupParams {
            anchor_x: x_f as i32,
            anchor_y: y_f as i32,
            anchor_w: w_f as i32,
            anchor_h: h_f as i32,
            width,
            height,
        })
    }
}

/// 按可能为小数的 `scale_factor` 计算物理像素尺寸（避免先将倍率取整丢失精度）。
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) fn physical_dims_from_scale(
    logical_w: u32,
    logical_h: u32,
    scale_factor: f32,
) -> (u32, u32) {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        f64::from(scale_factor)
    } else {
        1.0
    };
    let lw = f64::from(logical_w.max(1));
    let lh = f64::from(logical_h.max(1));
    let pw = (lw * scale).round().clamp(1.0, f64::from(u32::MAX)) as u32;
    let ph = (lh * scale).round().clamp(1.0, f64::from(u32::MAX)) as u32;
    (pw, ph)
}

/// `wp_fractional_scale_v1::preferred_scale` 状态迁移结果。
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ScaleUpdate {
    /// 有效缩放未变化。
    Unchanged,
    /// 已切换至新的分数缩放倍率。
    Fractional(f32),
    /// 合成器下发 `preferred_scale(0)`，需撤销 `wp_viewport` 目标并回退整数 `wl_output` 缩放。
    ResetToIntegerFallback,
}

/// `wp_fractional_scale_v1` + `wp_viewporter` 协商状态机，任一缺失时自动回退整数缩放。
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct WaylandScaleState {
    fractional_manager_available: bool,
    viewporter_available: bool,
    preferred_scale_120: Option<u32>,
}

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
impl WaylandScaleState {
    pub(super) const FRACTIONAL_SCALE_DENOM: u32 = 120;

    #[must_use]
    pub(super) const fn new(
        fractional_manager_available: bool,
        viewporter_available: bool,
    ) -> Self {
        Self {
            fractional_manager_available,
            viewporter_available,
            preferred_scale_120: None,
        }
    }

    #[must_use]
    pub(super) const fn is_fractional_active(self) -> bool {
        self.fractional_manager_available
            && self.viewporter_available
            && self.preferred_scale_120.is_some()
    }

    pub(super) fn set_preferred_scale(&mut self, scale_120: u32) -> ScaleUpdate {
        if scale_120 == 0 {
            return if self.preferred_scale_120.take().is_some() {
                ScaleUpdate::ResetToIntegerFallback
            } else {
                ScaleUpdate::Unchanged
            };
        }
        if !self.fractional_manager_available || !self.viewporter_available {
            return ScaleUpdate::Unchanged;
        }
        if self.preferred_scale_120 == Some(scale_120) {
            return ScaleUpdate::Unchanged;
        }
        self.preferred_scale_120 = Some(scale_120);
        ScaleUpdate::Fractional(scale_120 as f32 / Self::FRACTIONAL_SCALE_DENOM as f32)
    }

    /// 计算物理像素尺寸：分数缩放启用时按 `fractional-scale-v1.xml` 执行整数 half-away-from-zero 舍入。
    #[must_use]
    pub(super) fn physical_size(
        self,
        logical_w: u32,
        logical_h: u32,
        integer_fallback: u32,
    ) -> (u32, u32) {
        if self.is_fractional_active()
            && let Some(n) = self.preferred_scale_120
        {
            let denom = u128::from(Self::FRACTIONAL_SCALE_DENOM);
            let half = denom / 2;
            let pw = ((u128::from(logical_w.max(1)) * u128::from(n) + half) / denom)
                .clamp(1, u128::from(u32::MAX)) as u32;
            let ph = ((u128::from(logical_h.max(1)) * u128::from(n) + half) / denom)
                .clamp(1, u128::from(u32::MAX)) as u32;
            return (pw, ph);
        }
        apply_scale_to_buffer_dims(logical_w, logical_h, integer_fallback)
    }

    /// 按 `fractional-scale-v1.xml` 规则决定提交的 `wl_surface.set_buffer_scale` 值。
    #[must_use]
    pub(super) const fn commit_buffer_scale(
        self,
        logical_w: u32,
        logical_h: u32,
        buf_w: u32,
        buf_h: u32,
        integer_fallback: u32,
    ) -> u32 {
        if self.is_fractional_active() {
            return 1;
        }
        resolve_commit_buffer_scale(logical_w, logical_h, buf_w, buf_h, integer_fallback)
    }
}

/// 生产尺寸计算入口：启用分数缩放时直接使用精确 `preferred_scale_120` 整数舍入，
/// 避免 `scale_120 as f32 / 120.0` 浮点往返偏差（如 `105 * 140 / 120` 须得 `123` 而非 `122`）。
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[must_use]
pub(super) fn resolve_window_physical_size(
    scale_state: WaylandScaleState,
    logical_w: u32,
    logical_h: u32,
    fallback_scale: f32,
) -> (u32, u32) {
    if scale_state.is_fractional_active() {
        let int_fallback = if fallback_scale.is_finite() && fallback_scale > 0.0 {
            fallback_scale.round().max(1.0) as u32
        } else {
            1
        };
        return scale_state.physical_size(logical_w, logical_h, int_fallback);
    }
    physical_dims_from_scale(logical_w, logical_h, fallback_scale)
}

/// 维护 `xdg_popup` 父子层级并生成严格逆序（LIFO）销毁列表，避免触发 `not_the_topmost_popup`。
#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct WaylandPopupStack {
    entries: Vec<(WindowId, WindowId)>,
}

#[cfg_attr(
    not(any(all(target_os = "linux", feature = "linux-wayland"), test)),
    allow(dead_code)
)]
impl WaylandPopupStack {
    #[must_use]
    pub(super) const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, popup: WindowId, parent: WindowId) {
        self.entries.push((popup, parent));
    }

    pub(super) fn remove(&mut self, id: WindowId) {
        self.entries.retain(|&(popup, _)| popup != id);
    }

    #[cfg(all(target_os = "linux", feature = "linux-wayland"))]
    pub(super) fn all_popups_lifo(&self) -> Vec<WindowId> {
        self.entries.iter().rev().map(|&(popup, _)| popup).collect()
    }

    /// 返回 `target` 的所有后代弹窗及 `target` 自身，严格按创建逆序（LIFO）排列。
    #[must_use]
    pub(super) fn teardown_order_for(&self, target: WindowId) -> Vec<WindowId> {
        let mut owned = vec![target];
        let mut changed = true;
        while changed {
            changed = false;
            for &(popup, parent) in &self.entries {
                if owned.contains(&parent) && !owned.contains(&popup) {
                    owned.push(popup);
                    changed = true;
                }
            }
        }
        let mut order: Vec<WindowId> = self
            .entries
            .iter()
            .rev()
            .filter_map(|&(popup, _)| (popup != target && owned.contains(&popup)).then_some(popup))
            .collect();
        order.push(target);
        order
    }
}
