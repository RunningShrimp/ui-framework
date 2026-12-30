//! Win32 绑定的全部 `unsafe`(ADR-008;与 native-macos 的 ffi 同级破例)。
//!
//! 本模块只暴露「安全形状」的窄接口:创建/销毁窗口、泵消息、贴图、标题。
//! 事件在窗口过程里翻译成 [`RawEvent`] 放入线程本地队列,由安全层消费。

#![allow(unsafe_code)]
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering, fence};
use std::sync::{Arc, Mutex, OnceLock};

use forma_kernel::{
    CommandItem, CommandTree, FileDialogRequest, FormaError, KeyModifiers, MAX_MENU_DEPTH,
    NativeBackdrop, PointerButton, Role,
};
use forma_runtime::{AxAction, ImeCursorRect};
use windows_sys::Win32::Foundation::{
    E_NOINTERFACE, E_OUTOFMEMORY, E_POINTER, ERROR_CLASS_ALREADY_EXISTS, ERROR_SUCCESS,
    GetLastError, GlobalFree, HWND, LPARAM, LRESULT, POINT, RECT, S_OK, SysAllocString,
    VARIANT_FALSE, VARIANT_TRUE, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWM_TIMING_INFO, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmFlush,
    DwmGetCompositionTimingInfo, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLORONCOLOR, DIB_RGB_COLORS, GetDC, InvalidateRect,
    ReleaseDC, SRCCOPY, ScreenToClient, SetStretchBltMode, StretchDIBits, ValidateRect,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::Variant::{VARIANT, VT_BOOL, VT_BSTR, VT_EMPTY, VT_I4};
use windows_sys::Win32::UI::Accessibility::{
    HCF_HIGHCONTRASTON, HIGHCONTRASTW, ProviderOptions, ProviderOptions_ServerSideProvider,
    ProviderOptions_UseComThreading, UIA_AutomationFocusChangedEventId, UIA_AutomationIdPropertyId,
    UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_ComboBoxControlTypeId,
    UIA_ControlTypePropertyId, UIA_DataGridControlTypeId, UIA_EditControlTypeId,
    UIA_GroupControlTypeId, UIA_HasKeyboardFocusPropertyId, UIA_HyperlinkControlTypeId,
    UIA_ImageControlTypeId, UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId,
    UIA_LayoutInvalidatedEventId, UIA_ListControlTypeId, UIA_ListItemControlTypeId,
    UIA_MenuControlTypeId, UIA_MenuItemControlTypeId, UIA_NamePropertyId, UIA_PATTERN_ID,
    UIA_PROPERTY_ID, UIA_PaneControlTypeId, UIA_ProgressBarControlTypeId,
    UIA_RadioButtonControlTypeId, UIA_SliderControlTypeId, UIA_StatusBarControlTypeId,
    UIA_TabControlTypeId, UIA_TabItemControlTypeId, UIA_TextControlTypeId,
    UIA_ToolTipControlTypeId, UIA_TreeControlTypeId, UIA_WindowControlTypeId,
    UiaHostProviderFromHwnd, UiaRaiseAutomationEvent, UiaReturnRawElementProvider, UiaRootObjectId,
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
    AppendMenuW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateMenu, CreatePopupMenu,
    CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, DrawMenuBar,
    GetClientRect, HMENU, MF_DISABLED, MF_GRAYED, MF_POPUP, MF_STRING, MSG, PM_REMOVE,
    PeekMessageW, PostQuitMessage, RegisterClassW, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST,
    SPI_SETANIMATION, SPI_SETCLIENTAREAANIMATION, SPI_SETHIGHCONTRAST, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOZORDER, SetMenu, SetWindowPos, SetWindowTextW, ShowWindow, SystemParametersInfoW,
    TranslateMessage, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_DPICHANGED, WM_GETOBJECT,
    WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP,
    WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SETTINGCHANGE, WM_SIZE,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows_sys::core::{GUID, HRESULT};

use crate::win32::decode::{
    AxUpdateDelta, DEFAULT_DPI, EnvironmentEvent, MAX_ENV_EVENT_QUEUE, SPI_SETANIMATION_CODE,
    SPI_SETCLIENTAREAANIMATION_CODE, SPI_SETHIGHCONTRAST_CODE, UIA_WINDOW_CONTROL_TYPE_ID,
    Utf16CharDecoder, Win32HostAxState, classify_imm_buffer_bytes, classify_setting_change,
    decode_apps_use_light_theme, decode_win32_modifiers, decode_win32_pointer_button,
    decode_wm_command_menu_id, dwm_backdrop_value, format_menu_label, ime_caret_point,
    logical_to_physical, push_bounded_fifo, resolve_ime_cursor_rect, setting_change_events,
    signed_hiword, signed_loword, take_ime_end_should_cancel, uia_control_type_id,
};

const _: () = {
    assert!(dwm_backdrop_value(NativeBackdrop::None) == DWMSBT_NONE);
    assert!(dwm_backdrop_value(NativeBackdrop::Mica) == DWMSBT_MAINWINDOW);
    assert!(dwm_backdrop_value(NativeBackdrop::Acrylic) == DWMSBT_TRANSIENTWINDOW);
    assert!(SPI_SETHIGHCONTRAST_CODE == SPI_SETHIGHCONTRAST);
    assert!(SPI_SETANIMATION_CODE == SPI_SETANIMATION);
    assert!(SPI_SETCLIENTAREAANIMATION_CODE == SPI_SETCLIENTAREAANIMATION);
    assert!(UIA_WINDOW_CONTROL_TYPE_ID == UIA_WindowControlTypeId);
    assert!(uia_control_type_id(Role::Button as u8) == UIA_ButtonControlTypeId);
    assert!(uia_control_type_id(Role::Switch as u8) == UIA_ButtonControlTypeId);
    assert!(uia_control_type_id(Role::TextInput as u8) == UIA_EditControlTypeId);
    assert!(uia_control_type_id(Role::Checkbox as u8) == UIA_CheckBoxControlTypeId);
    assert!(uia_control_type_id(Role::Radio as u8) == UIA_RadioButtonControlTypeId);
    assert!(uia_control_type_id(Role::Link as u8) == UIA_HyperlinkControlTypeId);
    assert!(uia_control_type_id(Role::Slider as u8) == UIA_SliderControlTypeId);
    assert!(uia_control_type_id(Role::Tab as u8) == UIA_TabItemControlTypeId);
    assert!(uia_control_type_id(Role::TabPanel as u8) == UIA_PaneControlTypeId);
    assert!(uia_control_type_id(Role::Dialog as u8) == UIA_WindowControlTypeId);
    assert!(uia_control_type_id(Role::Image as u8) == UIA_ImageControlTypeId);
    assert!(uia_control_type_id(Role::Text as u8) == UIA_TextControlTypeId);
    assert!(uia_control_type_id(Role::Heading as u8) == UIA_TextControlTypeId);
    assert!(uia_control_type_id(Role::List as u8) == UIA_ListControlTypeId);
    assert!(uia_control_type_id(Role::ListItem as u8) == UIA_ListItemControlTypeId);
    assert!(uia_control_type_id(Role::Navigation as u8) == UIA_GroupControlTypeId);
    assert!(uia_control_type_id(Role::Generic as u8) == UIA_GroupControlTypeId);
    assert!(uia_control_type_id(Role::ProgressBar as u8) == UIA_ProgressBarControlTypeId);
    assert!(uia_control_type_id(Role::Alert as u8) == UIA_GroupControlTypeId);
    assert!(uia_control_type_id(Role::Menu as u8) == UIA_MenuControlTypeId);
    assert!(uia_control_type_id(Role::MenuItem as u8) == UIA_MenuItemControlTypeId);
    assert!(uia_control_type_id(Role::Tree as u8) == UIA_TreeControlTypeId);
    assert!(uia_control_type_id(Role::Grid as u8) == UIA_DataGridControlTypeId);
    assert!(uia_control_type_id(Role::ComboBox as u8) == UIA_ComboBoxControlTypeId);
    assert!(uia_control_type_id(Role::Tooltip as u8) == UIA_ToolTipControlTypeId);
    assert!(uia_control_type_id(Role::TabList as u8) == UIA_TabControlTypeId);
    assert!(uia_control_type_id(Role::Status as u8) == UIA_StatusBarControlTypeId);
};

// Standard COM interface IDs (IUnknown and IRawElementProviderSimple from UIAutomationCore.idl).
const IID_IUNKNOWN: GUID = GUID::from_u128(0x0000_0000_0000_0000_C000_0000_0000_0046);
const IID_IRAW_ELEMENT_PROVIDER_SIMPLE: GUID =
    GUID::from_u128(0xD6DD_68D1_86FD_4332_8666_9ABE_DEA2_D24C);

#[derive(Clone, Debug)]
struct Win32UiaSnapshot {
    hwnd: isize,
    window_title: String,
    has_focused_name: bool,
    name: String,
    control_type_id: i32,
    automation_id: String,
    is_enabled: bool,
    is_keyboard_focusable: bool,
    has_keyboard_focus: bool,
}

impl Win32UiaSnapshot {
    fn for_window(hwnd: isize, title: &str) -> Self {
        Self {
            hwnd,
            window_title: title.to_owned(),
            has_focused_name: false,
            name: title.to_owned(),
            control_type_id: UIA_WindowControlTypeId,
            automation_id: "forma-window".to_owned(),
            is_enabled: true,
            is_keyboard_focusable: true,
            has_keyboard_focus: false,
        }
    }

    fn set_title(&mut self, title: &str) {
        self.window_title = title.to_owned();
        if !self.has_focused_name {
            self.name = title.to_owned();
        }
    }

    fn apply_ax_state(&mut self, ax_state: &Win32HostAxState, window_focused: bool) {
        if let Some(el) = ax_state.focused_element() {
            let has_name = !el.name.is_empty();
            self.has_focused_name = has_name;
            self.name = if has_name {
                el.name
            } else {
                self.window_title.clone()
            };
            self.control_type_id = el.control_type_id;
            self.automation_id = format!("forma-ax-{}", el.id);
            self.is_enabled = el.enabled;
            self.is_keyboard_focusable = el.enabled;
            // Only the focused HWND reports UIA keyboard focus for the shared AX focus node.
            self.has_keyboard_focus = window_focused && el.enabled;
        } else {
            self.has_focused_name = false;
            self.name = self.window_title.clone();
            self.control_type_id = UIA_WindowControlTypeId;
            self.automation_id = "forma-window".to_owned();
            self.is_enabled = true;
            self.is_keyboard_focusable = true;
            self.has_keyboard_focus = false;
        }
    }
}

static UIA_SNAPSHOTS: OnceLock<Mutex<BTreeMap<isize, Arc<Mutex<Win32UiaSnapshot>>>>> =
    OnceLock::new();

fn uia_snapshots() -> &'static Mutex<BTreeMap<isize, Arc<Mutex<Win32UiaSnapshot>>>> {
    UIA_SNAPSHOTS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn register_uia_snapshot(hwnd: isize, title: &str) {
    if let Ok(mut map) = uia_snapshots().lock() {
        map.insert(
            hwnd,
            Arc::new(Mutex::new(Win32UiaSnapshot::for_window(hwnd, title))),
        );
    }
}

fn uia_snapshot_for(hwnd: isize) -> Option<Arc<Mutex<Win32UiaSnapshot>>> {
    uia_snapshots().lock().ok()?.get(&hwnd).cloned()
}

fn clear_uia_snapshot(hwnd: isize) {
    let removed = uia_snapshots()
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&hwnd));
    if let Some(snapshot) = removed
        && let Ok(mut guard) = snapshot.lock()
    {
        // Zero hwnd inside the shared snapshot so any surviving COM client sees a detached provider.
        guard.hwnd = 0;
    }
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

fn empty_variant() -> VARIANT {
    // SAFETY: all-zero VARIANT is a valid VT_EMPTY (0) with zeroed reserved fields and payload.
    let mut variant: VARIANT = unsafe { std::mem::zeroed() };
    variant.Anonymous.Anonymous.vt = VT_EMPTY;
    variant
}

fn wide_no_embedded_nul(s: &str) -> Vec<u16> {
    s.encode_utf16()
        .filter(|&u| u != 0)
        .chain(Some(0))
        .collect()
}

fn set_variant_bstr(out: &mut VARIANT, value: &str) -> HRESULT {
    let units = wide_no_embedded_nul(value);
    // SAFETY: units is a UTF-16 buffer with no embedded NULs and one trailing NUL terminator
    // alive during SysAllocString.
    let bstr = unsafe { SysAllocString(units.as_ptr()) };
    if bstr.is_null() {
        return E_OUTOFMEMORY;
    }
    out.Anonymous.Anonymous.vt = VT_BSTR;
    out.Anonymous.Anonymous.Anonymous.bstrVal = bstr;
    S_OK
}

fn set_variant_i4(out: &mut VARIANT, value: i32) {
    out.Anonymous.Anonymous.vt = VT_I4;
    out.Anonymous.Anonymous.Anonymous.lVal = value;
}

fn set_variant_bool(out: &mut VARIANT, value: bool) {
    out.Anonymous.Anonymous.vt = VT_BOOL;
    out.Anonymous.Anonymous.Anonymous.boolVal = if value { VARIANT_TRUE } else { VARIANT_FALSE };
}

#[repr(C)]
struct IRawElementProviderSimpleVtbl {
    query_interface: unsafe extern "system" fn(
        this: *mut core::ffi::c_void,
        riid: *const GUID,
        ppv_object: *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(this: *mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(this: *mut core::ffi::c_void) -> u32,
    get_provider_options: unsafe extern "system" fn(
        this: *mut core::ffi::c_void,
        p_ret_val: *mut ProviderOptions,
    ) -> HRESULT,
    get_pattern_provider: unsafe extern "system" fn(
        this: *mut core::ffi::c_void,
        pattern_id: UIA_PATTERN_ID,
        p_ret_val: *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    get_property_value: unsafe extern "system" fn(
        this: *mut core::ffi::c_void,
        property_id: UIA_PROPERTY_ID,
        p_ret_val: *mut VARIANT,
    ) -> HRESULT,
    get_host_raw_element_provider: unsafe extern "system" fn(
        this: *mut core::ffi::c_void,
        p_ret_val: *mut *mut core::ffi::c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct UiaElementProvider {
    lp_vtbl: *const IRawElementProviderSimpleVtbl,
    ref_count: AtomicU32,
    snapshot: Arc<Mutex<Win32UiaSnapshot>>,
}

static UIA_PROVIDER_VTBL: IRawElementProviderSimpleVtbl = IRawElementProviderSimpleVtbl {
    query_interface: uia_query_interface,
    add_ref: uia_add_ref,
    release: uia_release,
    get_provider_options: uia_get_provider_options,
    get_pattern_provider: uia_get_pattern_provider,
    get_property_value: uia_get_property_value,
    get_host_raw_element_provider: uia_get_host_raw_element_provider,
};

fn new_uia_provider_with_snapshot(
    snapshot: Arc<Mutex<Win32UiaSnapshot>>,
) -> *mut UiaElementProvider {
    Box::into_raw(Box::new(UiaElementProvider {
        lp_vtbl: &raw const UIA_PROVIDER_VTBL,
        ref_count: AtomicU32::new(1),
        snapshot,
    }))
}

fn create_uia_provider(hwnd: isize) -> *mut UiaElementProvider {
    let snapshot = uia_snapshot_for(hwnd)
        .unwrap_or_else(|| Arc::new(Mutex::new(Win32UiaSnapshot::for_window(0, ""))));
    new_uia_provider_with_snapshot(snapshot)
}

unsafe fn release_uia_provider(provider: *mut UiaElementProvider) {
    // SAFETY: caller transfers one owned COM reference created by new_uia_provider_with_snapshot.
    unsafe {
        let _ = uia_release(provider.cast());
    }
}

struct UiaProviderGuard(*mut UiaElementProvider);

impl UiaProviderGuard {
    fn as_ptr(&self) -> *mut core::ffi::c_void {
        self.0.cast()
    }
}

impl Drop for UiaProviderGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: UiaProviderGuard owns the initial refcount=1 allocation exclusively.
            unsafe {
                release_uia_provider(self.0);
            }
            self.0 = null_mut();
        }
    }
}

unsafe extern "system" fn uia_query_interface(
    this: *mut core::ffi::c_void,
    riid: *const GUID,
    ppv_object: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if ppv_object.is_null() {
        return E_POINTER;
    }
    // SAFETY: ppv_object was checked non-null; COM requires clearing out-param before returning.
    unsafe {
        *ppv_object = null_mut();
    }
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    // SAFETY: riid was checked non-null and points to a valid GUID for the call duration.
    let target = unsafe { &*riid };
    if guid_eq(target, &IID_IUNKNOWN) || guid_eq(target, &IID_IRAW_ELEMENT_PROVIDER_SIMPLE) {
        // SAFETY: this is a valid live UiaElementProvider pointer.
        let _ = unsafe { uia_add_ref(this) };
        // SAFETY: ppv_object was checked non-null.
        unsafe {
            *ppv_object = this;
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn uia_add_ref(this: *mut core::ffi::c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: caller upholds COM contract that `this` points to a live UiaElementProvider.
    let provider = unsafe { &*this.cast::<UiaElementProvider>() };
    provider
        .ref_count
        .fetch_add(1, Ordering::Relaxed)
        .saturating_add(1)
}

unsafe extern "system" fn uia_release(this: *mut core::ffi::c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: caller upholds COM contract that `this` points to a live UiaElementProvider.
    let prev = unsafe {
        let provider = &*this.cast::<UiaElementProvider>();
        provider.ref_count.fetch_sub(1, Ordering::Release)
    };
    if prev == 1 {
        // Synchronize-with prior Release decrements before destroying the allocation.
        fence(Ordering::Acquire);
        // SAFETY: refcount reached zero, so this thread holds exclusive ownership of the Box.
        unsafe {
            drop(Box::from_raw(this.cast::<UiaElementProvider>()));
        }
        0
    } else {
        prev.saturating_sub(1)
    }
}

unsafe extern "system" fn uia_get_provider_options(
    this: *mut core::ffi::c_void,
    p_ret_val: *mut ProviderOptions,
) -> HRESULT {
    if this.is_null() || p_ret_val.is_null() {
        return E_POINTER;
    }
    // SAFETY: p_ret_val was checked non-null.
    unsafe {
        *p_ret_val = ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading;
    }
    S_OK
}

unsafe extern "system" fn uia_get_pattern_provider(
    this: *mut core::ffi::c_void,
    _pattern_id: UIA_PATTERN_ID,
    p_ret_val: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if p_ret_val.is_null() {
        return E_POINTER;
    }
    // SAFETY: p_ret_val was checked non-null.
    unsafe {
        *p_ret_val = null_mut();
    }
    if this.is_null() {
        return E_POINTER;
    }
    S_OK
}

unsafe extern "system" fn uia_get_property_value(
    this: *mut core::ffi::c_void,
    property_id: UIA_PROPERTY_ID,
    p_ret_val: *mut VARIANT,
) -> HRESULT {
    if p_ret_val.is_null() {
        return E_POINTER;
    }
    // SAFETY: p_ret_val was checked non-null; initialize to VT_EMPTY before early returns.
    let out = unsafe {
        *p_ret_val = empty_variant();
        &mut *p_ret_val
    };
    if this.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller guarantees `this` is a live UiaElementProvider.
    let provider = unsafe { &*this.cast::<UiaElementProvider>() };
    let Ok(snap) = provider.snapshot.lock().map(|g| g.clone()) else {
        return S_OK;
    };
    if property_id == UIA_NamePropertyId {
        set_variant_bstr(out, &snap.name)
    } else if property_id == UIA_ControlTypePropertyId {
        set_variant_i4(out, snap.control_type_id);
        S_OK
    } else if property_id == UIA_AutomationIdPropertyId {
        set_variant_bstr(out, &snap.automation_id)
    } else if property_id == UIA_IsEnabledPropertyId {
        set_variant_bool(out, snap.is_enabled);
        S_OK
    } else if property_id == UIA_IsKeyboardFocusablePropertyId {
        set_variant_bool(out, snap.is_keyboard_focusable);
        S_OK
    } else if property_id == UIA_HasKeyboardFocusPropertyId {
        set_variant_bool(out, snap.has_keyboard_focus);
        S_OK
    } else {
        S_OK
    }
}

unsafe extern "system" fn uia_get_host_raw_element_provider(
    this: *mut core::ffi::c_void,
    p_ret_val: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if p_ret_val.is_null() {
        return E_POINTER;
    }
    // SAFETY: p_ret_val was checked non-null.
    unsafe {
        *p_ret_val = null_mut();
    }
    if this.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller guarantees `this` is a live UiaElementProvider.
    let provider = unsafe { &*this.cast::<UiaElementProvider>() };
    let hwnd = provider.snapshot.lock().map(|g| g.hwnd).unwrap_or(0);
    if hwnd == 0 {
        return S_OK;
    }
    // SAFETY: hwnd is non-zero and cleared on WM_DESTROY/destroy; p_ret_val was checked non-null.
    unsafe { UiaHostProviderFromHwnd(hwnd as HWND, p_ret_val) }
}

/// 同步指定窗口的 UIA 快照并在窗口存活时按需发送 UIA 焦点/布局事件。
pub(crate) fn sync_uia_snapshot(
    hwnd: isize,
    ax_state: &Win32HostAxState,
    delta: AxUpdateDelta,
    window_focused: bool,
) {
    let Some(snapshot) = uia_snapshot_for(hwnd) else {
        return;
    };
    if let Ok(mut guard) = snapshot.lock() {
        guard.apply_ax_state(ax_state, window_focused);
    }
    if is_hwnd_live(hwnd) && (delta.focus_changed || delta.layout_changed) {
        let provider = UiaProviderGuard(new_uia_provider_with_snapshot(snapshot));
        if delta.focus_changed {
            // SAFETY: provider is a live COM IRawElementProviderSimple held by UiaProviderGuard.
            unsafe {
                let _ =
                    UiaRaiseAutomationEvent(provider.as_ptr(), UIA_AutomationFocusChangedEventId);
            }
        }
        if delta.layout_changed {
            // SAFETY: provider is a live COM IRawElementProviderSimple held by UiaProviderGuard.
            unsafe {
                let _ = UiaRaiseAutomationEvent(provider.as_ptr(), UIA_LayoutInvalidatedEventId);
            }
        }
    }
}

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
    /// 原生菜单命令触发(`WM_COMMAND`)。
    MenuCommand {
        /// `CommandItem::id`。
        command_id: String,
    },
    /// UIA 反向语义动作请求。
    #[allow(dead_code)] // Constructed by COM IInvokeProvider vtable (pending-hardware).
    SemanticAction {
        /// 目标打包节点 ID。
        node_id: u64,
        /// 动作。
        action: AxAction,
    },
}

/// Owning RAII wrapper around an unattached Win32 `HMENU`.
///
/// Stored as `isize` to keep raw pointers confined; `Drop` destroys the handle unless
/// ownership is explicitly transferred via [`Self::disarm`] after `AppendMenuW(MF_POPUP)`
/// or `SetMenu` succeeds.
struct MenuHandle(isize);

impl MenuHandle {
    fn new_bar() -> Option<Self> {
        // SAFETY: CreateMenu takes no pointers and returns null on failure.
        let handle = unsafe { CreateMenu() };
        (!handle.is_null()).then_some(Self(handle as isize))
    }

    fn new_popup() -> Option<Self> {
        // SAFETY: CreatePopupMenu takes no pointers and returns null on failure.
        let handle = unsafe { CreatePopupMenu() };
        (!handle.is_null()).then_some(Self(handle as isize))
    }

    fn as_hmenu(&self) -> HMENU {
        self.0 as HMENU
    }

    fn disarm(mut self) -> isize {
        let raw = self.0;
        self.0 = 0;
        raw
    }
}

impl Drop for MenuHandle {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: self.0 is an unattached live HMENU owned exclusively by this guard.
            unsafe {
                let _ = DestroyMenu(self.0 as HMENU);
            }
            self.0 = 0;
        }
    }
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
    env_queue: VecDeque<EnvironmentEvent>,
    windows: BTreeMap<isize, u64>,
    window_menus: BTreeMap<isize, isize>,
    menu_commands: BTreeMap<isize, BTreeMap<u16, String>>,
    utf16_decoders: BTreeMap<isize, Utf16CharDecoder>,
    ime_committed: BTreeMap<isize, bool>,
    ime_cursor_rects: BTreeMap<isize, ImeCursorRect>,
    default_ime_cursor_rect: Option<ImeCursorRect>,
}

thread_local! {
    static UI: RefCell<UiState> = const {
        RefCell::new(UiState {
            queue: VecDeque::new(),
            env_queue: VecDeque::new(),
            windows: BTreeMap::new(),
            window_menus: BTreeMap::new(),
            menu_commands: BTreeMap::new(),
            utf16_decoders: BTreeMap::new(),
            ime_committed: BTreeMap::new(),
            ime_cursor_rects: BTreeMap::new(),
            default_ime_cursor_rect: None,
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
                    clear_uia_snapshot(hwnd as isize);
                    let remaining = UI.with(|ui| {
                        let mut state = ui.borrow_mut();
                        // Windows destroys any HMENU currently attached to hwnd during WM_DESTROY,
                        // so drop tracking without calling DestroyMenu to avoid double-free.
                        clear_ime_state_for_owned_window(&mut state, id, hwnd as isize);
                        state.windows.len()
                    });
                    if remaining == 0 {
                        PostQuitMessage(0);
                    }
                    0
                }
                WM_COMMAND => {
                    if let Some(cmd_id) = decode_wm_command_menu_id(wparam, lparam) {
                        let command_id = UI.with(|ui| {
                            ui.borrow()
                                .menu_commands
                                .get(&(hwnd as isize))
                                .and_then(|map| map.get(&cmd_id).cloned())
                        });
                        if let Some(command_id) = command_id {
                            push(id, RawKind::MenuCommand { command_id });
                            return 0;
                        }
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                WM_SETTINGCHANGE => {
                    let setting = (wparam == 0).then(|| read_setting_name(lparam)).flatten();
                    let flags = classify_setting_change(wparam as u32, setting.as_deref());
                    if flags.any() {
                        let dark = flags.theme && is_dark_mode();
                        if flags.theme {
                            // Best-effort refresh: older Windows 10 builds may reject attribute 20.
                            let _ = set_dark_titlebar(hwnd as isize, dark);
                        }
                        let hc = flags.high_contrast && prefers_high_contrast();
                        let rm = flags.reduced_motion && prefers_reduced_motion();
                        let events = setting_change_events(flags, dark, hc, rm);
                        UI.with(|ui| {
                            let mut state = ui.borrow_mut();
                            for ev in events {
                                push_bounded_fifo(&mut state.env_queue, ev, MAX_ENV_EVENT_QUEUE);
                            }
                        });
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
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
                WM_GETOBJECT => {
                    if (lparam as i32) == UiaRootObjectId {
                        let provider = create_uia_provider(hwnd as isize);
                        let res =
                            UiaReturnRawElementProvider(hwnd, wparam, lparam, provider.cast());
                        // SAFETY: UiaReturnRawElementProvider takes its own COM AddRef on
                        // `provider` before returning, so release our initial allocation ref.
                        release_uia_provider(provider);
                        res
                    } else {
                        DefWindowProcW(hwnd, msg, wparam, lparam)
                    }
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
    let Some((x, y)) = UI
        .with(|ui| {
            let state = ui.borrow();
            resolve_ime_cursor_rect(
                &state.ime_cursor_rects,
                state.default_ime_cursor_rect,
                hwnd as isize,
            )
        })
        .and_then(ime_caret_point)
    else {
        return;
    };
    // SAFETY: caller provides a live HWND on the window thread.
    let himc = unsafe { ImmGetContext(hwnd) };
    if himc.is_null() {
        return;
    }
    let form = COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: POINT { x, y },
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

/// 从 `WM_SETTINGCHANGE` 的 `lParam` 有界读取 UTF-16 设置名(最多 64 单元,防无界扫描)。
///
/// # Safety
/// Windows requires `wparam == 0` on `WM_SETTINGCHANGE` for a non-null `lparam` to point to a
/// valid, readable, NUL-terminated UTF-16 string; the 64-unit cap bounds scanning.
unsafe fn read_setting_name(lparam: LPARAM) -> Option<String> {
    if lparam == 0 {
        return None;
    }
    let ptr = lparam as *const u16;
    let mut units = Vec::with_capacity(32);
    for idx in 0..64usize {
        // SAFETY: caller enforces WM_SETTINGCHANGE with wparam == 0 and non-null lparam
        // pointing to a readable NUL-terminated UTF-16 string; the 64-unit cap bounds scanning
        // and read_unaligned avoids alignment UB.
        let ch = unsafe { core::ptr::read_unaligned(ptr.add(idx)) };
        if ch == 0 {
            break;
        }
        units.push(ch);
    }
    (!units.is_empty()).then(|| String::from_utf16_lossy(&units))
}

/// 查询注册表 `HKCU\...\Themes\Personalize\AppsUseLightTheme`(读取失败或缺失时安全回退 `false`)。
pub(crate) fn is_dark_mode() -> bool {
    let subkey = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = wide("AppsUseLightTheme");
    let mut data: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: subkey/value are NUL-terminated UTF-16 buffers; data/size are stack-local valid pointers.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut data as *mut u32).cast::<core::ffi::c_void>(),
            &mut size,
        )
    };
    if status == ERROR_SUCCESS && size == std::mem::size_of::<u32>() as u32 {
        decode_apps_use_light_theme(data)
    } else {
        false
    }
}

/// 查询系统高对比度开关(`SPI_GETHIGHCONTRAST`;失败时安全回退 `false`)。
pub(crate) fn prefers_high_contrast() -> bool {
    // SAFETY: HIGHCONTRASTW is a plain C struct; cbSize is set before calling SystemParametersInfoW.
    let mut hc: HIGHCONTRASTW = unsafe { std::mem::zeroed() };
    hc.cbSize = std::mem::size_of::<HIGHCONTRASTW>() as u32;
    // SAFETY: pvParam points to initialized stack-local HIGHCONTRASTW of size cbSize.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            (&mut hc as *mut HIGHCONTRASTW).cast::<core::ffi::c_void>(),
            0,
        )
    };
    ok != 0 && (hc.dwFlags & HCF_HIGHCONTRASTON) != 0
}

/// 查询系统客户区动画开关(`SPI_GETCLIENTAREAANIMATION`;关闭时返回 `true`,失败安全回退 `false`)。
pub(crate) fn prefers_reduced_motion() -> bool {
    let mut enabled: i32 = 1;
    // SAFETY: pvParam points to a valid stack-local BOOL (i32) for SPI_GETCLIENTAREAANIMATION.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast::<core::ffi::c_void>(),
            0,
        )
    };
    ok != 0 && enabled == 0
}

/// 排空 `WM_SETTINGCHANGE` 产生的有界环境事件队列(FIFO)。
pub(crate) fn drain_env_events() -> Vec<EnvironmentEvent> {
    UI.with(|ui| ui.borrow_mut().env_queue.drain(..).collect())
}

/// 查询 `hwnd` 在当前线程窗口表中是否仍处于存活状态。
pub(crate) fn is_hwnd_live(hwnd: isize) -> bool {
    hwnd != 0 && UI.with(|ui| ui.borrow().windows.contains_key(&hwnd))
}

/// 查询 `(id, hwnd)` 在当前线程窗口表中是否仍匹配同一存活窗口。
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) fn is_window_live(id: u64, hwnd: isize) -> bool {
    hwnd != 0 && UI.with(|ui| ui.borrow().windows.get(&hwnd).copied() == Some(id))
}

fn append_menu_items(
    parent: &MenuHandle,
    items: &[CommandItem],
    next_id: &mut u16,
    commands: &mut BTreeMap<u16, String>,
    depth: u32,
) -> Result<(), FormaError> {
    for item in items {
        let mut flags = if item.enabled {
            MF_STRING
        } else {
            MF_STRING | MF_GRAYED | MF_DISABLED
        };
        let label = wide(&format_menu_label(&item.label, item.shortcut.as_deref()));
        if !item.children.is_empty() {
            if depth >= MAX_MENU_DEPTH {
                continue;
            }
            let submenu = MenuHandle::new_popup().ok_or_else(|| FormaError::InvalidOperation {
                reason: "CreatePopupMenu failed".to_owned(),
            })?;
            append_menu_items(&submenu, &item.children, next_id, commands, depth + 1)?;
            flags |= MF_POPUP;
            // SAFETY: parent and submenu are live HMENUs; label is NUL-terminated UTF-16.
            // Ownership of submenu transfers to parent iff AppendMenuW returns non-zero.
            let ok = unsafe {
                AppendMenuW(
                    parent.as_hmenu(),
                    flags,
                    submenu.as_hmenu() as usize,
                    label.as_ptr(),
                )
            };
            if ok == 0 {
                // Dropping submenu here calls DestroyMenu automatically.
                return Err(FormaError::InvalidOperation {
                    reason: "AppendMenuW(MF_POPUP) failed".to_owned(),
                });
            }
            let _ = submenu.disarm();
        } else {
            let cmd_id = *next_id;
            *next_id = cmd_id
                .checked_add(1)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: "Win32 menu command ID space exhausted".to_owned(),
                })?;
            // SAFETY: parent is a live HMENU; label is NUL-terminated UTF-16.
            let ok = unsafe {
                AppendMenuW(
                    parent.as_hmenu(),
                    flags,
                    usize::from(cmd_id),
                    label.as_ptr(),
                )
            };
            if ok == 0 {
                return Err(FormaError::InvalidOperation {
                    reason: "AppendMenuW(MF_STRING) failed".to_owned(),
                });
            }
            commands.insert(cmd_id, item.id.clone());
        }
    }
    Ok(())
}

/// 构建并挂接 Win32 原生菜单栏;替换成功后自动销毁旧 `HMENU`,失败时保持旧菜单不变。
pub(crate) fn set_menu(hwnd: isize, tree: &CommandTree) -> Result<(), FormaError> {
    if !is_hwnd_live(hwnd) {
        return Err(FormaError::InvalidOperation {
            reason: "Win32 menu target HWND is not live on this thread".to_owned(),
        });
    }
    let menu = MenuHandle::new_bar().ok_or_else(|| FormaError::InvalidOperation {
        reason: "CreateMenu failed".to_owned(),
    })?;
    let mut next_id: u16 = 1;
    let mut commands = BTreeMap::new();
    append_menu_items(&menu, &tree.items, &mut next_id, &mut commands, 0)?;

    // SAFETY: hwnd is a live window registered on this thread; menu is an unattached live HMENU.
    // Ownership transfers to hwnd iff SetMenu returns non-zero.
    let ok = unsafe { SetMenu(hwnd as HWND, menu.as_hmenu()) };
    if ok == 0 {
        return Err(FormaError::InvalidOperation {
            reason: "SetMenu failed".to_owned(),
        });
    }
    let attached = menu.disarm();
    let prev = UI.with(|ui| {
        let mut state = ui.borrow_mut();
        state.menu_commands.insert(hwnd, commands);
        state.window_menus.insert(hwnd, attached)
    });
    if let Some(old) = prev.filter(|&old| old != 0 && old != attached) {
        // Destroy the detached previous HMENU; SetMenu does not free it automatically.
        let _old_guard = MenuHandle(old);
    }
    // SAFETY: hwnd is live on this thread and now owns the newly attached menu bar.
    unsafe {
        let _ = DrawMenuBar(hwnd as HWND);
    }
    Ok(())
}

/// 将 `Win32Surface` 持有的存活 `HWND` 与当前模块 `HINSTANCE` 挂接到 `GpuWindowBackend`。
#[cfg(feature = "gpu")]
pub(crate) fn attach_gpu_window(
    hwnd: isize,
    width: u16,
    height: u16,
) -> Result<forma_render::GpuWindowBackend, FormaError> {
    if hwnd == 0 {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("render-gpu-window"),
            reason: String::from("Win32 HWND is null"),
        });
    }
    // SAFETY: GetModuleHandleW(null) returns the current module handle with no pointer deref.
    let hinstance = unsafe { GetModuleHandleW(null()) } as isize;
    if hinstance == 0 {
        return Err(FormaError::CapabilityDenied {
            extension: String::from("render-gpu-window"),
            reason: String::from("GetModuleHandleW returned null"),
        });
    }
    let source = forma_render::GpuSurfaceSource::Win32Hwnd {
        hwnd: hwnd as usize as u64,
        hinstance: hinstance as usize as u64,
    };
    // SAFETY: caller verifies `hwnd` is live in `UI` and guarantees `GpuWindowBackend` is
    // dropped before `DestroyWindow(hwnd)` is called.
    unsafe { forma_render::GpuWindowBackend::attach(source, width, height) }
}

/// 更新默认 Win32 IME 候选窗光标矩形(无窗口专属值时作为回退)。
pub fn set_ime_cursor_rect(rect: ImeCursorRect) {
    UI.with(|ui| ui.borrow_mut().default_ime_cursor_rect = Some(rect));
}

/// 更新指定 Win32 窗口的 IME 候选窗光标矩形,避免多窗口相互覆盖。
pub(crate) fn set_window_ime_cursor_rect(hwnd: isize, rect: ImeCursorRect) {
    if hwnd == 0 {
        return;
    }
    UI.with(|ui| {
        ui.borrow_mut().ime_cursor_rects.insert(hwnd, rect);
    });
}

/// 仅当 `hwnd` 仍归属 `id` 时清理该窗口的全部线程本地状态(含 IME 光标与提交状态);
/// 若为最后一个存活窗口,同步清空默认光标矩形。
fn clear_ime_state_for_owned_window(state: &mut UiState, id: u64, hwnd: isize) {
    if hwnd == 0 || state.windows.get(&hwnd).copied() != Some(id) {
        return;
    }
    state.windows.remove(&hwnd);
    state.window_menus.remove(&hwnd);
    state.menu_commands.remove(&hwnd);
    state.utf16_decoders.remove(&hwnd);
    state.ime_committed.remove(&hwnd);
    state.ime_cursor_rects.remove(&hwnd);
    if state.windows.is_empty() {
        state.default_ime_cursor_rect = None;
    }
}

#[cfg(test)]
pub(crate) fn ime_cursor_rect_for_window(hwnd: isize) -> Option<ImeCursorRect> {
    UI.with(|ui| ui.borrow().ime_cursor_rects.get(&hwnd).copied())
}

#[cfg(test)]
pub(crate) fn default_ime_cursor_rect_for_test() -> Option<ImeCursorRect> {
    UI.with(|ui| ui.borrow().default_ime_cursor_rect)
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
        crate::win32::decode::decode_clipboard_utf16_units(&units)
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
    register_uia_snapshot(hwnd as isize, title);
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
    if let Some(snapshot) = uia_snapshot_for(hwnd)
        && let Ok(mut guard) = snapshot.lock()
    {
        guard.set_title(title);
    }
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
    let detached_menu = UI.with(|ui| {
        let mut state = ui.borrow_mut();
        state.menu_commands.remove(&hwnd);
        state.window_menus.remove(&hwnd)
    });
    if let Some(old_menu) = detached_menu.filter(|&h| h != 0) {
        // SAFETY: hwnd is live and owns old_menu; detaching transfers ownership back to MenuHandle
        // so DestroyMenu runs once and DestroyWindow will not double-free it.
        let ok = unsafe { SetMenu(hwnd as HWND, null_mut()) };
        if ok != 0 {
            let _guard = MenuHandle(old_menu);
        }
    }
    // SAFETY: hwnd 当前仍登记在线程本地窗口表且归属同一窗口 id,未释放任何 RefCell 借用。
    unsafe { DestroyWindow(hwnd as HWND) };
    clear_uia_snapshot(hwnd);
    UI.with(|ui| {
        let mut state = ui.borrow_mut();
        clear_ime_state_for_owned_window(&mut state, id, hwnd);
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

/// 查询 DWM 桌面合成刷新率（Hz）。Windows 8.1+ 要求 `hwnd = NULL`，否则返回 `E_INVALIDARG`。
pub(crate) fn query_dwm_refresh_hz() -> Option<f32> {
    // SAFETY: DWM_TIMING_INFO is a plain-old-data C struct of integers and UNSIGNED_RATIO fields;
    // the all-zero bit pattern is valid and cbSize is set before calling DwmGetCompositionTimingInfo.
    let mut info: DWM_TIMING_INFO = unsafe { core::mem::zeroed() };
    info.cbSize = core::mem::size_of::<DWM_TIMING_INFO>() as u32;
    // SAFETY: info is a properly aligned, cbSize-initialized stack DWM_TIMING_INFO out-parameter
    // valid for the duration of the call; hwnd = NULL is the documented desktop-composition contract.
    let hr = unsafe { DwmGetCompositionTimingInfo(core::ptr::null_mut(), &mut info) };
    if hr < 0 {
        return None;
    }
    // Copy packed(1) ratio fields by value to avoid creating misaligned references.
    let rate = info.rateRefresh;
    let num = rate.uiNumerator;
    let den = rate.uiDenominator;
    if num == 0 || den == 0 {
        return None;
    }
    let hz = (f64::from(num) / f64::from(den)) as f32;
    Some(hz)
}

/// 阻塞等待下一 DWM 合成周期并返回单调完成时间戳（ns）；会话无合成器时返回 `None`。
pub(crate) fn dwm_flush_and_timestamp_ns() -> Option<u64> {
    // SAFETY: DwmFlush takes no pointers and synchronizes with the Windows DWM compositor;
    // a negative HRESULT reports that desktop composition is unavailable (e.g. headless/Session 0).
    let hr = unsafe { DwmFlush() };
    (hr >= 0).then(crate::monotonic_now_ns)
}

/// 构造绑定真实 DWM API 的 [`crate::win32::decode::Win32VsyncFfi`] 函数表。
pub(crate) fn dwm_vsync_ffi() -> crate::win32::decode::Win32VsyncFfi {
    crate::win32::decode::Win32VsyncFfi {
        query_refresh_hz: query_dwm_refresh_hz,
        flush_and_timestamp_ns: dwm_flush_and_timestamp_ns,
        now_ns: crate::monotonic_now_ns,
    }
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
        // Use COLORONCOLOR so downscaled frames drop scanlines cleanly without black/halftone artifacts.
        let _ = SetStretchBltMode(hdc, COLORONCOLOR);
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::{AccessibilityTree, NodeId};
    use windows_sys::Win32::Foundation::{SysFreeString, SysStringLen};
    use windows_sys::Win32::System::Variant::VariantClear;

    use super::*;

    unsafe fn read_bstr(bstr: *const u16) -> String {
        assert!(!bstr.is_null());
        let mut units = Vec::new();
        for idx in 0..512usize {
            // SAFETY: SysAllocString always produces a NUL-terminated UTF-16 buffer.
            let unit = unsafe { core::ptr::read_unaligned(bstr.add(idx)) };
            if unit == 0 {
                break;
            }
            units.push(unit);
        }
        String::from_utf16_lossy(&units)
    }

    #[test]
    fn uia_provider_query_interface_and_refcount_balance() {
        let snapshot = Arc::new(Mutex::new(Win32UiaSnapshot::for_window(0, "Test")));
        let provider = new_uia_provider_with_snapshot(snapshot);
        let raw = provider.cast::<core::ffi::c_void>();

        // Null out-ptr must fail with E_POINTER.
        assert_eq!(
            unsafe { uia_query_interface(raw, &IID_IUNKNOWN, null_mut()) },
            E_POINTER
        );
        // Null riid must clear out-ptr and fail with E_POINTER.
        let mut out: *mut core::ffi::c_void = raw;
        assert_eq!(
            unsafe { uia_query_interface(raw, null(), &mut out) },
            E_POINTER
        );
        assert!(out.is_null());

        // IUnknown succeeds and increments refcount to 2.
        assert_eq!(
            unsafe { uia_query_interface(raw, &IID_IUNKNOWN, &mut out) },
            S_OK
        );
        assert_eq!(out, raw);
        assert_eq!(unsafe { uia_release(out) }, 1);

        // IRawElementProviderSimple succeeds and increments refcount to 2.
        let mut out_simple: *mut core::ffi::c_void = null_mut();
        assert_eq!(
            unsafe { uia_query_interface(raw, &IID_IRAW_ELEMENT_PROVIDER_SIMPLE, &mut out_simple) },
            S_OK
        );
        assert_eq!(out_simple, raw);
        assert_eq!(unsafe { uia_release(out_simple) }, 1);

        // Bogus IID clears out-ptr and returns E_NOINTERFACE.
        let bogus = GUID::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);
        let mut out_bogus: *mut core::ffi::c_void = raw;
        assert_eq!(
            unsafe { uia_query_interface(raw, &bogus, &mut out_bogus) },
            E_NOINTERFACE
        );
        assert!(out_bogus.is_null());

        // Balanced AddRef/Release frees on transition to 0.
        assert_eq!(unsafe { uia_add_ref(raw) }, 2);
        assert_eq!(unsafe { uia_release(raw) }, 1);
        assert_eq!(unsafe { uia_release(raw) }, 0);
    }

    #[test]
    fn uia_provider_options_patterns_and_host_provider_guards() {
        let snapshot = Arc::new(Mutex::new(Win32UiaSnapshot::for_window(0, "Opts")));
        let guard = UiaProviderGuard(new_uia_provider_with_snapshot(snapshot));
        let raw = guard.as_ptr();

        assert_eq!(
            unsafe { uia_get_provider_options(raw, null_mut()) },
            E_POINTER
        );
        let mut opts: ProviderOptions = 0;
        assert_eq!(unsafe { uia_get_provider_options(raw, &mut opts) }, S_OK);
        assert_eq!(
            opts,
            ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading
        );

        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, 10000, null_mut()) },
            E_POINTER
        );
        let mut pattern: *mut core::ffi::c_void = raw;
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, 10000, &mut pattern) },
            S_OK
        );
        assert!(pattern.is_null());

        assert_eq!(
            unsafe { uia_get_host_raw_element_provider(raw, null_mut()) },
            E_POINTER
        );
        let mut host: *mut core::ffi::c_void = raw;
        assert_eq!(
            unsafe { uia_get_host_raw_element_provider(raw, &mut host) },
            S_OK
        );
        assert!(host.is_null());
    }

    #[test]
    fn uia_provider_property_values_cover_window_fallback_and_focused_element() {
        let snapshot = Arc::new(Mutex::new(Win32UiaSnapshot::for_window(0, "Forma Window")));
        let guard = UiaProviderGuard(new_uia_provider_with_snapshot(Arc::clone(&snapshot)));
        let raw = guard.as_ptr();

        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_NamePropertyId, null_mut()) },
            E_POINTER
        );

        // Window fallback properties.
        let mut var = empty_variant();
        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_NamePropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(var.Anonymous.Anonymous.vt, VT_BSTR);
            assert_eq!(
                read_bstr(var.Anonymous.Anonymous.Anonymous.bstrVal),
                "Forma Window"
            );
            assert_eq!(VariantClear(&mut var), S_OK);
        }

        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_ControlTypePropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(var.Anonymous.Anonymous.vt, VT_I4);
            assert_eq!(
                var.Anonymous.Anonymous.Anonymous.lVal,
                UIA_WindowControlTypeId
            );
        }

        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_AutomationIdPropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(var.Anonymous.Anonymous.vt, VT_BSTR);
            let bstr = var.Anonymous.Anonymous.Anonymous.bstrVal;
            assert_eq!(read_bstr(bstr), "forma-window");
            SysFreeString(bstr);
        }

        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_IsEnabledPropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(var.Anonymous.Anonymous.vt, VT_BOOL);
            assert_eq!(var.Anonymous.Anonymous.Anonymous.boolVal, VARIANT_TRUE);
        }

        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_HasKeyboardFocusPropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(var.Anonymous.Anonymous.vt, VT_BOOL);
            assert_eq!(var.Anonymous.Anonymous.Anonymous.boolVal, VARIANT_FALSE);
        }

        // Unknown property returns S_OK with VT_EMPTY.
        assert_eq!(unsafe { uia_get_property_value(raw, -1, &mut var) }, S_OK);
        unsafe {
            assert_eq!(var.Anonymous.Anonymous.vt, VT_EMPTY);
        }

        // Focused enabled element overrides Name, ControlType, AutomationId, and HasKeyboardFocus.
        let mut tree = AccessibilityTree::default();
        let n1 = NodeId {
            index: 7,
            generation: 2,
        };
        let packed = (u64::from(n1.index) << 32) | u64::from(n1.generation);
        tree.register(n1, Role::Button, "Submit").unwrap();
        tree.set_focus(Some(n1)).unwrap();
        let bytes = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        let mut ax = Win32HostAxState::new();
        ax.apply_accesskit(&bytes).unwrap();
        snapshot.lock().unwrap().apply_ax_state(&ax, true);

        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_NamePropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(
                read_bstr(var.Anonymous.Anonymous.Anonymous.bstrVal),
                "Submit"
            );
            assert_eq!(VariantClear(&mut var), S_OK);
        }
        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_ControlTypePropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(
                var.Anonymous.Anonymous.Anonymous.lVal,
                UIA_ButtonControlTypeId
            );
        }
        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_AutomationIdPropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(
                read_bstr(var.Anonymous.Anonymous.Anonymous.bstrVal),
                format!("forma-ax-{packed}")
            );
            assert_eq!(VariantClear(&mut var), S_OK);
        }
        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_HasKeyboardFocusPropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(var.Anonymous.Anonymous.Anonymous.boolVal, VARIANT_TRUE);
        }

        // Unfocused window still exposes focused AX metadata, but HasKeyboardFocus is FALSE.
        snapshot.lock().unwrap().apply_ax_state(&ax, false);
        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_NamePropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(
                read_bstr(var.Anonymous.Anonymous.Anonymous.bstrVal),
                "Submit"
            );
            assert_eq!(VariantClear(&mut var), S_OK);
        }
        for (prop_id, expected) in [
            (UIA_IsEnabledPropertyId, VARIANT_TRUE),
            (UIA_IsKeyboardFocusablePropertyId, VARIANT_TRUE),
            (UIA_HasKeyboardFocusPropertyId, VARIANT_FALSE),
        ] {
            assert_eq!(
                unsafe { uia_get_property_value(raw, prop_id, &mut var) },
                S_OK
            );
            unsafe {
                assert_eq!(var.Anonymous.Anonymous.vt, VT_BOOL);
                assert_eq!(var.Anonymous.Anonymous.Anonymous.boolVal, expected);
            }
        }

        // Disabled focused element reports FALSE for enabled/focusable/has-focus even if focused.
        tree.update_states(n1, forma_kernel::AxStates::DISABLED)
            .unwrap();
        let disabled_bytes =
            forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        ax.apply_accesskit(&disabled_bytes).unwrap();
        snapshot.lock().unwrap().apply_ax_state(&ax, true);
        for prop_id in [
            UIA_IsEnabledPropertyId,
            UIA_IsKeyboardFocusablePropertyId,
            UIA_HasKeyboardFocusPropertyId,
        ] {
            assert_eq!(
                unsafe { uia_get_property_value(raw, prop_id, &mut var) },
                S_OK
            );
            unsafe {
                assert_eq!(var.Anonymous.Anonymous.vt, VT_BOOL);
                assert_eq!(var.Anonymous.Anonymous.Anonymous.boolVal, VARIANT_FALSE);
            }
        }
    }

    #[test]
    fn uia_snapshot_clear_detaches_hwnd_for_surviving_provider() {
        let synthetic_hwnd: isize = -0x5A5A;
        register_uia_snapshot(synthetic_hwnd, "Detaching");
        let provider = UiaProviderGuard(create_uia_provider(synthetic_hwnd));
        assert!(uia_snapshot_for(synthetic_hwnd).is_some());

        clear_uia_snapshot(synthetic_hwnd);
        assert!(uia_snapshot_for(synthetic_hwnd).is_none());

        let mut host: *mut core::ffi::c_void = provider.as_ptr();
        assert_eq!(
            unsafe { uia_get_host_raw_element_provider(provider.as_ptr(), &mut host) },
            S_OK
        );
        assert!(host.is_null());
    }

    #[test]
    fn set_variant_bstr_strips_embedded_nul() {
        let mut var = empty_variant();
        assert_eq!(set_variant_bstr(&mut var, "Submit\0Order"), S_OK);
        unsafe {
            assert_eq!(var.Anonymous.Anonymous.vt, VT_BSTR);
            let bstr = var.Anonymous.Anonymous.Anonymous.bstrVal;
            assert!(!bstr.is_null());
            let len = SysStringLen(bstr) as usize;
            let expected: Vec<u16> = "SubmitOrder".encode_utf16().collect();
            assert_eq!(len, expected.len());
            // SAFETY: bstr is non-null and SysStringLen guarantees `len` initialized UTF-16 units.
            let actual = std::slice::from_raw_parts(bstr, len);
            assert_eq!(actual, expected.as_slice());
            assert_eq!(VariantClear(&mut var), S_OK);
        }
    }

    #[test]
    fn live_hwnd_wm_getobject_returns_uia_provider_and_syncs_all_windows() {
        use forma_runtime::{Surface, WindowSpec};
        use windows_sys::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE};
        use windows_sys::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;

        use crate::win32::surface::Win32Surface;

        struct ComInitGuard(bool);
        impl Drop for ComInitGuard {
            fn drop(&mut self) {
                if self.0 {
                    // SAFETY: balances the matching CoInitializeEx(S_OK | S_FALSE) on this thread.
                    unsafe { CoUninitialize() };
                }
            }
        }

        // SAFETY: null pvReserved and COINIT_APARTMENTTHREADED match HWND UI thread requirements.
        let hr = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        assert!(
            hr == S_OK || hr == S_FALSE || hr == RPC_E_CHANGED_MODE,
            "CoInitializeEx failed: 0x{hr:08X}"
        );
        let _com_guard = ComInitGuard(hr == S_OK || hr == S_FALSE);

        let mut surface = Win32Surface::new().expect("Win32Surface::new");
        let w1 = surface
            .open(&WindowSpec::new("UIA Window 1", 320, 240))
            .expect("open w1");
        let w2 = surface
            .open(&WindowSpec::new("UIA Window 2", 320, 240))
            .expect("open w2");
        let hwnd1 = surface.handle(w1).expect("hwnd1");
        let hwnd2 = surface.handle(w2).expect("hwnd2");
        let snap1 = uia_snapshot_for(hwnd1).expect("snapshot w1");
        let snap2 = uia_snapshot_for(hwnd2).expect("snapshot w2");

        let mut tree = AccessibilityTree::default();
        let btn = NodeId {
            index: 1,
            generation: 1,
        };
        tree.register(btn, Role::Button, "Submit Order").unwrap();
        tree.set_focus(Some(btn)).unwrap();
        let bytes = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);

        // Drain initial ShowWindow events, then focus w1 and unfocus w2 explicitly.
        surface.pump_os();
        unsafe {
            let _ = SendMessageW(hwnd1 as HWND, WM_SETFOCUS, 0, 0);
            let _ = SendMessageW(hwnd2 as HWND, WM_KILLFOCUS, 0, 0);
        }
        surface.pump_os();

        surface.apply_accesskit(&bytes).expect("apply_accesskit");

        for (hwnd, snap, expected_focus) in [(hwnd1, &snap1, true), (hwnd2, &snap2, false)] {
            let guard = snap.lock().unwrap();
            assert_eq!(guard.hwnd, hwnd);
            assert_eq!(guard.name, "Submit Order");
            assert_eq!(guard.control_type_id, UIA_ButtonControlTypeId);
            assert_eq!(guard.has_keyboard_focus, expected_focus);
        }

        // Newly opened unfocused window inherits existing AX metadata without claiming focus.
        let w3 = surface
            .open(&WindowSpec::new("UIA Window 3", 320, 240))
            .expect("open w3");
        let hwnd3 = surface.handle(w3).expect("hwnd3");
        let snap3 = uia_snapshot_for(hwnd3).expect("snapshot w3");
        {
            let guard = snap3.lock().unwrap();
            assert_eq!(guard.hwnd, hwnd3);
            assert_eq!(guard.name, "Submit Order");
            assert_eq!(guard.control_type_id, UIA_ButtonControlTypeId);
            assert!(!guard.has_keyboard_focus);
        }

        // Real-time WM_KILLFOCUS / WM_SETFOCUS updates per-window has_keyboard_focus.
        unsafe {
            let _ = SendMessageW(hwnd1 as HWND, WM_KILLFOCUS, 0, 0);
            let _ = SendMessageW(hwnd2 as HWND, WM_SETFOCUS, 0, 0);
        }
        surface.pump_os();
        assert!(!snap1.lock().unwrap().has_keyboard_focus);
        assert!(snap2.lock().unwrap().has_keyboard_focus);

        // SAFETY: hwnd1 is a live window owned by `surface` on the current thread.
        let res =
            unsafe { SendMessageW(hwnd1 as HWND, WM_GETOBJECT, 0, UiaRootObjectId as LPARAM) };
        assert_ne!(
            res, 0,
            "WM_GETOBJECT must return non-zero UIA provider token"
        );

        surface.close(w1).expect("close w1");
        surface.close(w2).expect("close w2");
        surface.close(w3).expect("close w3");
        for (hwnd, snap) in [(hwnd1, &snap1), (hwnd2, &snap2), (hwnd3, &snap3)] {
            assert!(uia_snapshot_for(hwnd).is_none());
            assert_eq!(snap.lock().unwrap().hwnd, 0);
        }
    }

    #[test]
    fn set_and_clear_window_ime_cursor_rect_isolate_state_and_guard_ownership() {
        let id1: u64 = 101;
        let id2: u64 = 102;
        let stale_id: u64 = 999;
        let h1: isize = 0x5101;
        let h2: isize = 0x5102;
        let default_rect = ImeCursorRect {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0,
        };
        let r1 = ImeCursorRect {
            x: 11.0,
            y: 22.0,
            width: 3.0,
            height: 14.0,
        };
        let r2 = ImeCursorRect {
            x: 33.0,
            y: 44.0,
            width: 3.0,
            height: 16.0,
        };

        UI.with(|ui| {
            let mut state = ui.borrow_mut();
            clear_ime_state_for_owned_window(&mut state, id1, 0);
            state.windows.insert(h1, id1);
            state.windows.insert(h2, id2);
            state.ime_committed.insert(h1, true);
            state.ime_committed.insert(h2, true);
        });
        set_window_ime_cursor_rect(0, r1);
        assert_eq!(ime_cursor_rect_for_window(0), None);

        set_ime_cursor_rect(default_rect);
        set_window_ime_cursor_rect(h1, r1);
        set_window_ime_cursor_rect(h2, r2);
        assert_eq!(ime_cursor_rect_for_window(h1), Some(r1));
        assert_eq!(ime_cursor_rect_for_window(h2), Some(r2));
        assert_eq!(default_ime_cursor_rect_for_test(), Some(default_rect));

        // Mismatched owner ID (e.g. stale handle reused by another window) must be ignored.
        destroy(stale_id, h1);
        UI.with(|ui| {
            let mut state = ui.borrow_mut();
            clear_ime_state_for_owned_window(&mut state, stale_id, h1);
            assert_eq!(state.ime_committed.get(&h1).copied(), Some(true));
        });
        assert_eq!(ime_cursor_rect_for_window(h1), Some(r1));
        assert_eq!(ime_cursor_rect_for_window(h2), Some(r2));
        assert_eq!(default_ime_cursor_rect_for_test(), Some(default_rect));

        // Closing h1 clears only h1 while h2 remains registered.
        UI.with(|ui| {
            let mut state = ui.borrow_mut();
            clear_ime_state_for_owned_window(&mut state, id1, h1);
            assert!(!state.ime_committed.contains_key(&h1));
            assert_eq!(state.ime_committed.get(&h2).copied(), Some(true));
        });
        assert_eq!(ime_cursor_rect_for_window(h1), None);
        assert_eq!(ime_cursor_rect_for_window(h2), Some(r2));
        assert_eq!(default_ime_cursor_rect_for_test(), Some(default_rect));

        // Closing the final owned window clears h2 and the shared default IME cursor rect.
        UI.with(|ui| {
            let mut state = ui.borrow_mut();
            clear_ime_state_for_owned_window(&mut state, id2, h2);
            assert!(!state.ime_committed.contains_key(&h2));
            assert!(state.windows.is_empty());
        });
        assert_eq!(ime_cursor_rect_for_window(h2), None);
        assert_eq!(default_ime_cursor_rect_for_test(), None);
    }
}
