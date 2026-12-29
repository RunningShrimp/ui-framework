//! Win32 绑定的全部 `unsafe`(ADR-008;与 native-macos 的 ffi 同级破例)。
//!
//! 本模块只暴露「安全形状」的窄接口:创建/销毁窗口、泵消息、贴图、标题。
//! 事件在窗口过程里翻译成 [`RawEvent`] 放入线程本地队列,由安全层消费。

#![allow(unsafe_code)]
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use forma_kernel::{FileDialogRequest, FormaError, KeyModifiers, NativeBackdrop, PointerButton};
use forma_runtime::{AxAction, ImeCursorRect};
use windows_sys::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, GlobalFree, HWND, LPARAM, LRESULT, POINT, RECT,
    WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, InvalidateRect, ReleaseDC,
    SRCCOPY, ScreenToClient, StretchDIBits, ValidateRect,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OPENFILENAMEW,
};
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
    GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::Ime::{
    CFS_POINT, COMPOSITIONFORM, GCS_COMPSTR, GCS_RESULTSTR, ImmGetCompositionStringW,
    ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetClientRect, MSG, PM_REMOVE, PeekMessageW, PostQuitMessage, RegisterClassW,
    SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_GETOBJECT,
    WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP,
    WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SIZE, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use crate::win32::decode::{
    DEFAULT_DPI, Utf16CharDecoder, classify_imm_buffer_bytes, decode_win32_modifiers,
    decode_win32_pointer_button, dwm_backdrop_value, logical_to_physical, signed_hiword,
    signed_loword, take_ime_end_should_cancel,
};

const _: () = {
    assert!(dwm_backdrop_value(NativeBackdrop::None) == DWMSBT_NONE);
    assert!(dwm_backdrop_value(NativeBackdrop::Mica) == DWMSBT_MAINWINDOW);
    assert!(dwm_backdrop_value(NativeBackdrop::Acrylic) == DWMSBT_TRANSIENTWINDOW);
};

const CF_UNICODETEXT: u32 = 13;

/// 平台原始事件(窗口过程输出,安全层负责语义翻译)。
#[derive(Clone, Debug)]
pub struct RawEvent {
    /// 壳层分配的稳定 id。
    pub id: u64,
    /// 事件内容。
    pub kind: RawKind,
}

/// 原始事件种类。
#[derive(Clone, Debug)]
pub enum RawKind {
    /// 客户区尺寸变化(物理 px)。
    Resize {
        /// 新宽。
        width: u32,
        /// 新高。
        height: u32,
        /// 当前 DPI。
        dpi: u32,
    },
    /// DPI 变化。
    Dpi {
        /// 新 DPI。
        dpi: u32,
    },
    /// 焦点变化。
    Focus {
        /// 是否获得焦点。
        focused: bool,
    },
    /// 重绘请求。
    Redraw,
    /// 关闭请求。
    Close,
    /// 指针移动(客户区物理 px)。
    Move {
        /// x。
        x: f32,
        /// y。
        y: f32,
    },
    /// 指针按下(客户区物理 px)。
    Down {
        /// x。
        x: f32,
        /// y。
        y: f32,
        /// 按键。
        button: PointerButton,
    },
    /// 指针抬起(客户区物理 px)。
    Up {
        /// x。
        x: f32,
        /// y。
        y: f32,
        /// 按键。
        button: PointerButton,
    },
    /// 滚轮(视口物理 px,垂直增量逻辑 px)。
    Wheel {
        /// 视口 x。
        x: f32,
        /// 视口 y。
        y: f32,
        /// 垂直增量(px)。
        delta_y: f32,
    },
    /// 键按下(虚拟键码 + 全修饰键)。
    KeyDown {
        /// 虚拟键码。
        key: u32,
        /// 修饰键位掩码。
        modifiers: KeyModifiers,
    },
    /// 键抬起(虚拟键码 + 全修饰键)。
    KeyUp {
        /// 虚拟键码。
        key: u32,
        /// 修饰键位掩码。
        modifiers: KeyModifiers,
    },
    /// 可打印字符。
    Char {
        /// 字符。
        ch: char,
    },
    /// IME 开始组合。
    ImeStart,
    /// IME 预编辑文本更新。
    ImePreedit {
        /// 预编辑文本。
        text: String,
    },
    /// IME 最终提交文本。
    ImeCommit {
        /// 提交文本。
        text: String,
    },
    /// IME 结束组合。
    ImeEnd,
    /// UIA 反向语义动作请求。
    #[allow(dead_code)] // Constructed by COM IInvokeProvider vtable (pending-hardware).
    SemanticAction {
        /// 目标打包节点 ID。
        node_id: u64,
        /// 动作。
        action: AxAction,
    },
}

static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: only constructed immediately after a successful OpenClipboard call.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

struct GlobalLockGuard {
    handle: *mut core::ffi::c_void,
}

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        // SAFETY: only constructed immediately after a successful GlobalLock call on handle.
        unsafe {
            let _ = GlobalUnlock(self.handle);
        }
    }
}

struct UiState {
    queue: VecDeque<RawEvent>,
    windows: BTreeMap<isize, u64>,
    utf16_decoders: BTreeMap<isize, Utf16CharDecoder>,
    ime_committed: BTreeMap<isize, bool>,
    ime_cursor_rect: Option<ImeCursorRect>,
}

thread_local! {
    static UI: RefCell<UiState> = const {
        RefCell::new(UiState {
            queue: VecDeque::new(),
            windows: BTreeMap::new(),
            utf16_decoders: BTreeMap::new(),
            ime_committed: BTreeMap::new(),
            ime_cursor_rect: None,
        })
    };
}

fn wide(text: &str) -> Vec<u16> {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    units
}

fn push(id: u64, kind: RawKind) {
    UI.with(|ui| ui.borrow_mut().queue.push_back(RawEvent { id, kind }));
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let id = UI.with(|ui| ui.borrow().windows.get(&(hwnd as isize)).copied());
        let Some(id) = id else {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        };
        // SAFETY: 回调只在消息泵线程执行,所有指针来自系统传入的合法消息参数。
        unsafe {
            match msg {
                WM_SIZE => {
                    let mut rect: RECT = std::mem::zeroed();
                    GetClientRect(hwnd, &mut rect);
                    let phys_w = (rect.right - rect.left).max(0) as u32;
                    let phys_h = (rect.bottom - rect.top).max(0) as u32;
                    if phys_w > 0 && phys_h > 0 {
                        let raw_dpi = GetDpiForWindow(hwnd);
                        let dpi = if raw_dpi > 0 { raw_dpi } else { DEFAULT_DPI };
                        push(
                            id,
                            RawKind::Resize {
                                width: phys_w,
                                height: phys_h,
                                dpi,
                            },
                        );
                    }
                    0
                }
                WM_DPICHANGED => {
                    let dpi = (wparam & 0xFFFF) as u32;
                    let suggested = lparam as *const RECT;
                    if !suggested.is_null() {
                        let rect = &*suggested;
                        SetWindowPos(
                            hwnd,
                            null_mut(),
                            rect.left,
                            rect.top,
                            (rect.right - rect.left).max(1),
                            (rect.bottom - rect.top).max(1),
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    let raw_dpi = if dpi > 0 { dpi } else { GetDpiForWindow(hwnd) };
                    push(
                        id,
                        RawKind::Dpi {
                            dpi: if raw_dpi > 0 { raw_dpi } else { DEFAULT_DPI },
                        },
                    );
                    0
                }
                WM_SETFOCUS => {
                    push(id, RawKind::Focus { focused: true });
                    0
                }
                WM_KILLFOCUS => {
                    push(id, RawKind::Focus { focused: false });
                    0
                }
                WM_PAINT => {
                    push(id, RawKind::Redraw);
                    ValidateRect(hwnd, null());
                    0
                }
                WM_CLOSE => {
                    // Defer DestroyWindow to Win32Surface::close so hosts can veto unsaved changes
                    // and avoid double-destroying a released or reused HWND.
                    push(id, RawKind::Close);
                    0
                }
                WM_DESTROY => {
                    let remaining = UI.with(|ui| {
                        let mut state = ui.borrow_mut();
                        state.windows.remove(&(hwnd as isize));
                        state.utf16_decoders.remove(&(hwnd as isize));
                        state.ime_committed.remove(&(hwnd as isize));
                        state.windows.len()
                    });
                    if remaining == 0 {
                        PostQuitMessage(0);
                    }
                    0
                }
                WM_MOUSEMOVE => {
                    push(
                        id,
                        RawKind::Move {
                            x: signed_loword(lparam) as f32,
                            y: signed_hiword(lparam) as f32,
                        },
                    );
                    0
                }
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                    let button = decode_win32_pointer_button(msg).unwrap_or(PointerButton::Primary);
                    push(
                        id,
                        RawKind::Down {
                            x: signed_loword(lparam) as f32,
                            y: signed_hiword(lparam) as f32,
                            button,
                        },
                    );
                    0
                }
                WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                    let button = decode_win32_pointer_button(msg).unwrap_or(PointerButton::Primary);
                    push(
                        id,
                        RawKind::Up {
                            x: signed_loword(lparam) as f32,
                            y: signed_hiword(lparam) as f32,
                            button,
                        },
                    );
                    0
                }
                WM_MOUSEWHEEL => {
                    // wParam 高位是有符号滚轮增量(120 = 一格);位置是屏幕坐标,转客户区。
                    let delta = ((wparam >> 16) as u16 as i16) as f32;
                    let mut point = POINT {
                        x: signed_loword(lparam),
                        y: signed_hiword(lparam),
                    };
                    let _ = ScreenToClient(hwnd, &mut point);
                    push(
                        id,
                        RawKind::Wheel {
                            x: point.x as f32,
                            y: point.y as f32,
                            delta_y: delta / 120.0 * 40.0,
                        },
                    );
                    0
                }
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    push(
                        id,
                        RawKind::KeyDown {
                            key: wparam as u32,
                            modifiers: current_modifiers(lparam),
                        },
                    );
                    // Preserve default system-key handling (e.g. Alt+F4 / Alt+Space).
                    if msg == WM_SYSKEYDOWN {
                        DefWindowProcW(hwnd, msg, wparam, lparam)
                    } else {
                        0
                    }
                }
                WM_KEYUP | WM_SYSKEYUP => {
                    push(
                        id,
                        RawKind::KeyUp {
                            key: wparam as u32,
                            modifiers: current_modifiers(lparam),
                        },
                    );
                    if msg == WM_SYSKEYUP {
                        DefWindowProcW(hwnd, msg, wparam, lparam)
                    } else {
                        0
                    }
                }
                WM_IME_STARTCOMPOSITION => {
                    UI.with(|ui| {
                        ui.borrow_mut().ime_committed.insert(hwnd as isize, false);
                    });
                    apply_ime_window_position(hwnd);
                    push(id, RawKind::ImeStart);
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                WM_IME_COMPOSITION => {
                    apply_ime_window_position(hwnd);
                    let flags = lparam as u32;
                    let result_text = if (flags & GCS_RESULTSTR) != 0 {
                        read_imm_string(hwnd, GCS_RESULTSTR).filter(|text| !text.is_empty())
                    } else {
                        None
                    };
                    let comp_text = if (flags & GCS_COMPSTR) != 0 {
                        read_imm_string(hwnd, GCS_COMPSTR)
                    } else {
                        None
                    };
                    if let Some(text) = result_text {
                        let has_next_comp = comp_text.as_ref().is_some_and(|c| !c.is_empty());
                        UI.with(|ui| {
                            ui.borrow_mut()
                                .ime_committed
                                .insert(hwnd as isize, !has_next_comp);
                        });
                        push(id, RawKind::ImeCommit { text });
                        if let Some(comp) = comp_text.filter(|c| !c.is_empty()) {
                            push(id, RawKind::ImePreedit { text: comp });
                        }
                        // Return 0 so DefWindowProcW does not synthesize duplicate WM_CHAR events.
                        return 0;
                    }
                    if let Some(text) = comp_text {
                        push(id, RawKind::ImePreedit { text });
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                WM_IME_ENDCOMPOSITION => {
                    let should_cancel = UI.with(|ui| {
                        let mut state = ui.borrow_mut();
                        let flag = state.ime_committed.entry(hwnd as isize).or_insert(false);
                        take_ime_end_should_cancel(flag)
                    });
                    if should_cancel {
                        push(id, RawKind::ImeEnd);
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                WM_GETOBJECT => DefWindowProcW(hwnd, msg, wparam, lparam),
                WM_CHAR => {
                    let decoded = UI.with(|ui| {
                        let mut state = ui.borrow_mut();
                        let decoder = state.utf16_decoders.entry(hwnd as isize).or_default();
                        decoder.push(wparam as u16)
                    });
                    if let Some(ch) = decoded {
                        push(id, RawKind::Char { ch });
                    }
                    0
                }
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            }
        }
    }))
    .unwrap_or(0)
}

fn vk_down(vk: u16) -> bool {
    // SAFETY: GetKeyState reads thread keyboard state with no pointer arguments.
    unsafe { (GetKeyState(i32::from(vk)) & 0x8000u16 as i16) != 0 }
}

fn current_modifiers(lparam: LPARAM) -> KeyModifiers {
    // Bit 29 of lParam carries the Alt context flag for WM_SYSKEY* messages.
    let alt_context = ((lparam >> 29) & 1) != 0;
    decode_win32_modifiers(
        vk_down(VK_SHIFT),
        vk_down(VK_CONTROL),
        vk_down(VK_MENU) || alt_context,
        vk_down(VK_LWIN) || vk_down(VK_RWIN),
    )
}

unsafe fn read_imm_string(hwnd: HWND, kind: u32) -> Option<String> {
    // SAFETY: caller runs inside wnd_proc with a valid live HWND.
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc.is_null() {
        return None;
    }
    // SAFETY: querying byte length with null buffer first, then allocating exact UTF-16 slice.
    let bytes = unsafe { ImmGetCompositionStringW(himc, kind, null_mut(), 0) };
    let result = match classify_imm_buffer_bytes(bytes) {
        None => None,
        Some(0) => Some(String::new()),
        Some(len_units) => {
            let mut buf = vec![0u16; len_units];
            // SAFETY: buffer capacity matches bytes returned by IMM32.
            let written = unsafe {
                ImmGetCompositionStringW(
                    himc,
                    kind,
                    buf.as_mut_ptr().cast::<core::ffi::c_void>(),
                    (len_units * 2) as u32,
                )
            };
            classify_imm_buffer_bytes(written)
                .map(|count| String::from_utf16_lossy(&buf[..count.min(buf.len())]))
        }
    };
    // SAFETY: balances ImmGetContext above.
    unsafe {
        let _ = ImmReleaseContext(hwnd, himc);
    }
    result
}

unsafe fn apply_ime_window_position(hwnd: HWND) {
    let Some(rect) = UI.with(|ui| ui.borrow().ime_cursor_rect) else {
        return;
    };
    // SAFETY: caller provides a live HWND on the window thread.
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc.is_null() {
        return;
    }
    let form = COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: POINT {
            x: rect.x.round() as i32,
            y: (rect.y + rect.height).round() as i32,
        },
        rcArea: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
    };
    // SAFETY: form lives for the duration of the call; himc is valid and released immediately.
    unsafe {
        let _ = ImmSetCompositionWindow(himc, &form);
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

/// 更新 Win32 IME 候选窗光标矩形。
pub fn set_ime_cursor_rect(rect: ImeCursorRect) {
    UI.with(|ui| ui.borrow_mut().ime_cursor_rect = Some(rect));
}

/// 读取 Win32 剪贴板 `CF_UNICODETEXT`（按 `GlobalSize` 有界读取，防越界与 2 MiB ASCII 截断）。
pub(crate) fn read_clipboard_text(hwnd: isize) -> Option<String> {
    // SAFETY: clipboard and GlobalLock are guarded by RAII Drop guards; GlobalSize bounds all reads.
    unsafe {
        if OpenClipboard(hwnd as HWND) == 0 {
            return None;
        }
        let _clipboard_guard = ClipboardGuard;
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            return None;
        }
        let byte_len = GlobalSize(handle);
        if byte_len < 2 {
            return None;
        }
        let ptr = GlobalLock(handle).cast::<u8>();
        if ptr.is_null() {
            return None;
        }
        let _lock_guard = GlobalLockGuard { handle };
        // Read up to MAX_CLIPBOARD_BYTES + 1 UTF-16 code units (bounded by GlobalSize / 2)
        // so valid 4 MiB ASCII is preserved and >4 MiB payloads are rejected rather than truncated.
        let max_units = (byte_len / 2).min(forma_kernel::MAX_CLIPBOARD_BYTES + 1);
        let mut units = Vec::new();
        for idx in 0..max_units {
            // SAFETY: idx * 2 + 2 <= byte_len; read_unaligned handles arbitrary alignment safely.
            let unit = core::ptr::read_unaligned(ptr.add(idx * 2).cast::<u16>());
            if unit == 0 {
                break;
            }
            units.push(unit);
        }
        if units.len() > forma_kernel::MAX_CLIPBOARD_BYTES {
            None
        } else {
            let decoded = String::from_utf16_lossy(&units);
            (decoded.len() <= forma_kernel::MAX_CLIPBOARD_BYTES).then_some(decoded)
        }
    }
}

/// 写入 Win32 剪贴板 `CF_UNICODETEXT`（先分配后清空，强制授权与 4 MiB 上限）。
pub(crate) fn write_clipboard_text(
    hwnd: isize,
    text: &str,
    authorized: bool,
) -> Result<(), FormaError> {
    crate::guard_clipboard_write(authorized, text)?;
    let units = wide(text);
    let byte_len = units
        .len()
        .checked_mul(2)
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "clipboard UTF-16 byte length overflow".to_owned(),
        })?;
    // SAFETY: buffer is fully prepared before OpenClipboard/EmptyClipboard so failures never wipe existing data.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if mem.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "GlobalAlloc failed".to_owned(),
            });
        }
        {
            let dst = GlobalLock(mem).cast::<u8>();
            if dst.is_null() {
                let _ = GlobalFree(mem);
                return Err(FormaError::InvalidOperation {
                    reason: "GlobalLock failed".to_owned(),
                });
            }
            let _lock_guard = GlobalLockGuard { handle: mem };
            core::ptr::copy_nonoverlapping(units.as_ptr().cast::<u8>(), dst, byte_len);
        }

        if OpenClipboard(hwnd as HWND) == 0 {
            let _ = GlobalFree(mem);
            return Err(FormaError::InvalidOperation {
                reason: "OpenClipboard failed".to_owned(),
            });
        }
        let _clipboard_guard = ClipboardGuard;
        let _ = EmptyClipboard();
        if SetClipboardData(CF_UNICODETEXT, mem).is_null() {
            let _ = GlobalFree(mem);
            return Err(FormaError::InvalidOperation {
                reason: "SetClipboardData failed".to_owned(),
            });
        }
    }
    Ok(())
}

/// 打开 Win32 原生文件对话框（`GetOpenFileNameW`，支持扩展名筛选与多选路径规范拼接）。
pub(crate) fn open_file_dialog(
    hwnd: isize,
    req: &FileDialogRequest,
) -> Result<Vec<String>, FormaError> {
    let mut buf = vec![0u16; 32_768];
    let title = wide(&req.title);
    let cleaned_exts: Vec<String> = req
        .extensions
        .iter()
        .map(|ext| ext.trim_start_matches('.').to_owned())
        .filter(|ext| !ext.is_empty())
        .collect();
    let filter_units = if cleaned_exts.is_empty() {
        None
    } else {
        let patterns: Vec<String> = cleaned_exts.iter().map(|ext| format!("*.{ext}")).collect();
        let mut units: Vec<u16> = "Allowed Files".encode_utf16().collect();
        units.push(0);
        units.extend(patterns.join(";").encode_utf16());
        units.push(0);
        units.push(0);
        Some(units)
    };
    let mut flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR;
    if req.allow_multiple {
        flags |= OFN_ALLOWMULTISELECT;
    }
    // SAFETY: OPENFILENAMEW is a plain C struct; zeroed initializes all optional pointers and flags to null/0.
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd as HWND;
    ofn.lpstrFilter = filter_units.as_ref().map_or(null(), |u| u.as_ptr());
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrTitle = title.as_ptr();
    ofn.Flags = flags;
    // SAFETY: all pointers reference local buffers alive across GetOpenFileNameW.
    let ok = unsafe { GetOpenFileNameW(&mut ofn) };
    if ok == 0 {
        return Ok(Vec::new());
    }
    let parts: Vec<String> = buf
        .split(|&u| u == 0)
        .take_while(|slice| !slice.is_empty())
        .map(String::from_utf16_lossy)
        .collect();
    let joined = if parts.len() <= 1 {
        parts
    } else {
        let dir = parts[0].trim_end_matches(['\\', '/']);
        parts[1..]
            .iter()
            .map(|name| format!("{dir}\\{name}"))
            .collect()
    };
    Ok(joined
        .into_iter()
        .filter(|path| {
            cleaned_exts.is_empty()
                || std::path::Path::new(path)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        cleaned_exts
                            .iter()
                            .any(|allowed| allowed.eq_ignore_ascii_case(ext))
                    })
        })
        .collect())
}

/// 初始化:设置 Per-Monitor V2 DPI 感知并注册窗口类(重复/并发调用幂等)。
pub fn init() -> Result<(), String> {
    if CLASS_REGISTERED.get().is_some() {
        return Ok(());
    }
    // SAFETY: 进程级 DPI 感知设置;若已由 manifest 设置会返回 FALSE,安全忽略。
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let class_name = wide("FormaUIWin32Window");
    let hinstance = unsafe { GetModuleHandleW(null()) };
    if hinstance.is_null() {
        return Err("GetModuleHandleW 失败".to_owned());
    }
    let mut class: WNDCLASSW = unsafe { std::mem::zeroed() };
    class.style = CS_HREDRAW | CS_VREDRAW;
    class.lpfnWndProc = Some(wnd_proc);
    class.hInstance = hinstance;
    class.hbrBackground = 6 as *mut core::ffi::c_void; // (COLOR_WINDOW + 1) 作为背景刷句柄
    class.lpszClassName = class_name.as_ptr();
    // SAFETY: class/string 生命周期覆盖调用;并发注册或已存在时 GetLastError 为 ERROR_CLASS_ALREADY_EXISTS。
    let atom = unsafe { RegisterClassW(&class) };
    if atom == 0 {
        let err = unsafe { GetLastError() };
        if err != ERROR_CLASS_ALREADY_EXISTS {
            return Err(format!("RegisterClassW 失败 (error={err})"));
        }
    }
    let _ = CLASS_REGISTERED.set(());
    Ok(())
}

/// 创建窗口并登记 id;先将逻辑尺寸按系统 DPI 缩放为物理像素,再调用 `AdjustWindowRectExForDpi` 计算外框。
pub fn create_window(title: &str, width: u32, height: u32, id: u64) -> Result<isize, String> {
    let class_name = wide("FormaUIWin32Window");
    let window_name = wide(title);
    let hinstance = unsafe { GetModuleHandleW(null()) };
    let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
    // SAFETY: 无指针参数的进程 DPI 查询。
    let raw_dpi = unsafe { GetDpiForSystem() };
    let dpi = if raw_dpi > 0 { raw_dpi } else { DEFAULT_DPI };
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: logical_to_physical(width, dpi).min(i32::MAX as u32) as i32,
        bottom: logical_to_physical(height, dpi).min(i32::MAX as u32) as i32,
    };
    // SAFETY: rect 为本栈合法可变指针;dpi 无效时 AdjustWindowRectExForDpi 返回 0,保留原值。
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rect, style, 0, 0, dpi);
    }
    let outer_w = (rect.right - rect.left).max(1);
    let outer_h = (rect.bottom - rect.top).max(1);
    // SAFETY: 参数均为本函数内的合法指针;窗口过程登记在 UI 队列。
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_name.as_ptr(),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            outer_w,
            outer_h,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        )
    };
    if hwnd.is_null() {
        return Err("CreateWindowExW 失败".to_owned());
    }
    UI.with(|ui| {
        ui.borrow_mut().windows.insert(hwnd as isize, id);
    });
    Ok(hwnd as isize)
}

/// 显示窗口。
pub fn show(hwnd: isize) {
    // SAFETY: hwnd 来自 create_window。
    unsafe { ShowWindow(hwnd as HWND, SW_SHOW) };
}

/// 泵消息(非阻塞);返回本批原始事件。
pub fn pump() -> Vec<RawEvent> {
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: 标准 Win32 消息循环;PM_REMOVE 立即取走。
    unsafe {
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    UI.with(|ui| {
        let mut state = ui.borrow_mut();
        let events = state.queue.drain(..).collect::<Vec<_>>();
        events
            .into_iter()
            .filter(|event| {
                crate::win32::decode::should_keep_pumped_event(
                    matches!(event.kind, RawKind::Close),
                    state.windows.values().any(|v| *v == event.id),
                )
            })
            .collect()
    })
}

/// 更新标题。
pub fn set_title(hwnd: isize, title: &str) {
    let text = wide(title);
    // SAFETY: hwnd 有效且字符串以 NUL 结尾。
    unsafe { SetWindowTextW(hwnd as HWND, text.as_ptr()) };
}

/// 请求重绘(下一帧 WM_PAINT)。
pub fn invalidate(hwnd: isize) {
    // SAFETY: hwnd 有效;rect=None 表示全客户区。
    unsafe { InvalidateRect(hwnd as HWND, null(), 1) };
}

/// 关闭窗口(仅在当前线程登记表中仍匹配同一 `id` 时调用 `DestroyWindow`,避免双销毁或复用句柄误伤)。
pub fn destroy(id: u64, hwnd: isize) {
    let matches_live = UI.with(|ui| ui.borrow().windows.get(&hwnd).copied() == Some(id));
    if !matches_live {
        return;
    }
    // SAFETY: hwnd 当前仍登记在线程本地窗口表且归属同一窗口 id,未释放任何 RefCell 借用。
    unsafe { DestroyWindow(hwnd as HWND) };
    UI.with(|ui| {
        let mut state = ui.borrow_mut();
        if state.windows.get(&hwnd).copied() == Some(id) {
            state.windows.remove(&hwnd);
            state.utf16_decoders.remove(&hwnd);
            state.ime_committed.remove(&hwnd);
        }
    });
}

fn set_dwm_i32_attr(hwnd: isize, attr: i32, value: i32, name: &str) -> Result<(), FormaError> {
    // SAFETY: hwnd 由已打开窗口提供;value 在栈上存活至调用返回。
    let hr = unsafe {
        DwmSetWindowAttribute(
            hwnd as HWND,
            attr as u32,
            (&value as *const i32).cast::<core::ffi::c_void>(),
            std::mem::size_of::<i32>() as u32,
        )
    };
    if hr < 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("DwmSetWindowAttribute({name}) failed: 0x{hr:08X}"),
        });
    }
    Ok(())
}

/// 设置 Windows 11 DWM 系统背景材质(`DWMWA_SYSTEMBACKDROP_TYPE = 38`)。
pub(crate) fn set_backdrop(hwnd: isize, backdrop: NativeBackdrop) -> Result<(), FormaError> {
    set_dwm_i32_attr(
        hwnd,
        DWMWA_SYSTEMBACKDROP_TYPE,
        dwm_backdrop_value(backdrop),
        "DWMWA_SYSTEMBACKDROP_TYPE",
    )
}

/// 设置 Windows 11 沉浸式深色标题栏(`DWMWA_USE_IMMERSIVE_DARK_MODE = 20`)。
pub(crate) fn set_dark_titlebar(hwnd: isize, dark: bool) -> Result<(), FormaError> {
    set_dwm_i32_attr(
        hwnd,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        i32::from(dark),
        "DWMWA_USE_IMMERSIVE_DARK_MODE",
    )
}

/// 把 BGRA 帧贴到窗口(StretchDIBits,32bpp 自顶向下)。
pub fn present_bgra(hwnd: isize, bgra: &[u8], width: u32, height: u32) -> Result<(), String> {
    let width_i32 = i32::try_from(width)
        .ok()
        .filter(|&v| v > 0)
        .ok_or_else(|| "帧尺寸非法".to_owned())?;
    let height_i32 = i32::try_from(height)
        .ok()
        .filter(|&v| v > 0)
        .ok_or_else(|| "帧尺寸非法".to_owned())?;
    let _ = crate::common::blit::checked_packed_rgba_frame("Win32", width, height, bgra.len())
        .map_err(|err| err.to_string())?;
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width_i32,
        biHeight: -height_i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: 0,
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: 所有指针指向本函数持有的切片/结构;DC 一取一还。
    unsafe {
        let mut client: RECT = std::mem::zeroed();
        let (dst_w, dst_h) = if GetClientRect(hwnd as HWND, &mut client) != 0 {
            let cw = client.right.saturating_sub(client.left);
            let ch = client.bottom.saturating_sub(client.top);
            if cw > 0 && ch > 0 {
                (cw, ch)
            } else {
                (width_i32, height_i32)
            }
        } else {
            (width_i32, height_i32)
        };
        let hdc = GetDC(hwnd as HWND);
        if hdc.is_null() {
            return Err("GetDC 失败".to_owned());
        }
        let rows = StretchDIBits(
            hdc,
            0,
            0,
            dst_w,
            dst_h,
            0,
            0,
            width_i32,
            height_i32,
            bgra.as_ptr() as *const core::ffi::c_void,
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
        ReleaseDC(hwnd as HWND, hdc);
        if rows == 0 {
            return Err("StretchDIBits 失败".to_owned());
        }
    }
    Ok(())
}
