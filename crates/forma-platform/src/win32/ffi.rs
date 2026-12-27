//! Win32 绑定的全部 `unsafe`(ADR-008;与 native-macos 的 ffi 同级破例)。
//!
//! 本模块只暴露「安全形状」的窄接口:创建/销毁窗口、泵消息、贴图、标题。
//! 事件在窗口过程里翻译成 [`RawEvent`] 放入线程本地队列,由安全层消费。

#![allow(unsafe_code)]
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, InvalidateRect, ReleaseDC,
    SRCCOPY, ScreenToClient, StretchDIBits, ValidateRect,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
    GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetClientRect, MSG, PM_REMOVE, PeekMessageW, PostQuitMessage, RegisterClassW,
    SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN, WM_KEYUP,
    WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETFOCUS,
    WM_SIZE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use crate::win32::decode::{Utf16CharDecoder, signed_hiword, signed_loword};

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
    /// 客户区尺寸变化(逻辑 px)。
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
    /// 指针移动(客户区逻辑 px)。
    Move {
        /// x。
        x: f32,
        /// y。
        y: f32,
    },
    /// 指针按下。
    Down {
        /// x。
        x: f32,
        /// y。
        y: f32,
    },
    /// 指针抬起。
    Up {
        /// x。
        x: f32,
        /// y。
        y: f32,
    },
    /// 滚轮。
    Wheel {
        /// 视口 x。
        x: f32,
        /// 视口 y。
        y: f32,
        /// 垂直增量(px)。
        delta_y: f32,
    },
    /// 键按下(虚拟键码)。
    KeyDown {
        /// 虚拟键码。
        key: u32,
        /// Shift 组合。
        shift: bool,
    },
    /// 键抬起。
    KeyUp {
        /// 虚拟键码。
        key: u32,
        /// Shift 组合。
        shift: bool,
    },
    /// 可打印字符。
    Char {
        /// 字符。
        ch: char,
    },
}

struct UiState {
    queue: VecDeque<RawEvent>,
    windows: BTreeMap<isize, u64>,
    utf16_decoders: BTreeMap<isize, Utf16CharDecoder>,
    class_registered: bool,
}

thread_local! {
    static UI: RefCell<UiState> = const {
        RefCell::new(UiState {
            queue: VecDeque::new(),
            windows: BTreeMap::new(),
            utf16_decoders: BTreeMap::new(),
            class_registered: false,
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
                    push(
                        id,
                        RawKind::Resize {
                            width: (rect.right - rect.left).max(0) as u32,
                            height: (rect.bottom - rect.top).max(0) as u32,
                            dpi: GetDpiForWindow(hwnd),
                        },
                    );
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
                    push(
                        id,
                        RawKind::Dpi {
                            dpi: if dpi > 0 { dpi } else { GetDpiForWindow(hwnd) },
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
                    push(id, RawKind::Close);
                    DestroyWindow(hwnd);
                    0
                }
                WM_DESTROY => {
                    let remaining = UI.with(|ui| {
                        let mut state = ui.borrow_mut();
                        state.windows.remove(&(hwnd as isize));
                        state.utf16_decoders.remove(&(hwnd as isize));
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
                WM_LBUTTONDOWN => {
                    push(
                        id,
                        RawKind::Down {
                            x: signed_loword(lparam) as f32,
                            y: signed_hiword(lparam) as f32,
                        },
                    );
                    0
                }
                WM_LBUTTONUP => {
                    push(
                        id,
                        RawKind::Up {
                            x: signed_loword(lparam) as f32,
                            y: signed_hiword(lparam) as f32,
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
                WM_KEYDOWN => {
                    push(
                        id,
                        RawKind::KeyDown {
                            key: wparam as u32,
                            shift: shift_down(),
                        },
                    );
                    0
                }
                WM_KEYUP => {
                    push(
                        id,
                        RawKind::KeyUp {
                            key: wparam as u32,
                            shift: shift_down(),
                        },
                    );
                    0
                }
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

fn shift_down() -> bool {
    // SAFETY: GetKeyState 只读线程输入状态,无指针参数。
    unsafe { (GetKeyState(i32::from(VK_SHIFT)) & 0x8000u16 as i16) != 0 }
}

/// 初始化:设置 Per-Monitor V2 DPI 感知并注册窗口类(重复调用幂等)。
pub fn init() -> Result<(), String> {
    let already = UI.with(|ui| ui.borrow().class_registered);
    if already {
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
    // SAFETY: class/string 生命周期覆盖调用;失败返回 0。
    let atom = unsafe { RegisterClassW(&class) };
    if atom == 0 {
        return Err("RegisterClassW 失败(窗口类已存在或参数非法)".to_owned());
    }
    UI.with(|ui| ui.borrow_mut().class_registered = true);
    Ok(())
}

/// 创建窗口并登记 id;按系统 DPI 通过 `AdjustWindowRectExForDpi` 计算外框。
pub fn create_window(title: &str, width: u32, height: u32, id: u64) -> Result<isize, String> {
    let class_name = wide("FormaUIWin32Window");
    let window_name = wide(title);
    let hinstance = unsafe { GetModuleHandleW(null()) };
    let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: width as i32,
        bottom: height as i32,
    };
    // SAFETY: rect 为本栈合法可变指针;dpi 无效时 AdjustWindowRectExForDpi 返回 0,保留原值。
    unsafe {
        let dpi = GetDpiForSystem().max(96);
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

/// 关闭窗口。
pub fn destroy(hwnd: isize) {
    // SAFETY: hwnd 来自 create_window。
    unsafe { DestroyWindow(hwnd as HWND) };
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
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "帧尺寸溢出".to_owned())?;
    if bgra.len() < expected {
        return Err("帧尺寸非法".to_owned());
    }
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
        let hdc = GetDC(hwnd as HWND);
        if hdc.is_null() {
            return Err("GetDC 失败".to_owned());
        }
        let rows = StretchDIBits(
            hdc,
            0,
            0,
            width_i32,
            height_i32,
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
