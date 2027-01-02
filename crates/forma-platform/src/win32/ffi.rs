//! Win32 绑定的全部 `unsafe`(ADR-008;与 native-macos 的 ffi 同级破例)。
//!
//! 本模块只暴露「安全形状」的窄接口:创建/销毁窗口、泵消息、贴图、标题。
//! 事件在窗口过程里翻译成 [`RawEvent`] 放入线程本地队列,由安全层消费。

#![allow(unsafe_code)]
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::num::NonZeroIsize;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering, fence};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use forma_kernel::{
    AxRelation, AxStates, ClipboardPayload, CommandItem, CommandTree, DragDropEvent,
    FileDialogRequest, FormaError, KeyModifiers, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_FILE_URIS,
    MAX_CLIPBOARD_HTML_WIRE_BYTES, MAX_CLIPBOARD_IMAGE_WIRE_BYTES, MAX_CLIPBOARD_URI_BYTES,
    MAX_MENU_DEPTH, NativeBackdrop, PointerButton, Role,
};
use forma_runtime::{AxAction, ImeCursorRect};
use windows_sys::Win32::Foundation::{
    BOOL, CloseHandle, DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP,
    DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC, E_FAIL, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL,
    E_OUTOFMEMORY, E_POINTER, ERROR_BROKEN_PIPE, ERROR_CLASS_ALREADY_EXISTS, ERROR_NO_DATA,
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, ERROR_PIPE_NOT_CONNECTED,
    ERROR_SUCCESS, FreeLibrary, GENERIC_READ, GENERIC_WRITE, GetLastError, GlobalFree, HANDLE,
    HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, LocalFree, OLE_E_ADVISENOTSUPPORTED, POINT,
    POINTL, RECT, RPC_E_CHANGED_MODE, S_FALSE, S_OK, SetLastError, SysAllocString, VARIANT_FALSE,
    VARIANT_TRUE, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWM_TIMING_INFO, DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmExtendFrameIntoClientArea,
    DwmFlush, DwmGetCompositionTimingInfo, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, COLORONCOLOR, ClientToScreen, CombineRgn, CreateRectRgn,
    CreateRoundRectRgn, DIB_RGB_COLORS, DeleteObject, GetDC, HRGN, InvalidateRect, RGN_DIFF,
    RGN_ERROR, ReleaseDC, SRCCOPY, ScreenToClient, SetStretchBltMode, SetWindowRgn, StretchDIBits,
    ValidateRect,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile,
    WriteFile,
};
use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, STGMEDIUM,
    STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows_sys::Win32::System::Ole::{
    CF_DIB, CF_DIBV5, CF_HDROP, DROPEFFECT_COPY, DoDragDrop, OleInitialize, OleUninitialize,
    RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, SafeArrayCreateVector, SafeArrayDestroy,
    SafeArrayPutElement,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_NOWAIT, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PeekNamedPipe,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::System::Variant::{
    VARIANT, VT_ARRAY, VT_BOOL, VT_BSTR, VT_EMPTY, VT_I4, VT_UNKNOWN,
};
use windows_sys::Win32::UI::Accessibility::{
    Assertive as LIVE_SETTING_ASSERTIVE, HCF_HIGHCONTRASTON, HIGHCONTRASTW,
    Off as LIVE_SETTING_OFF, Polite as LIVE_SETTING_POLITE, ProviderOptions,
    ProviderOptions_ServerSideProvider, ProviderOptions_UseComThreading, ToggleState,
    ToggleState_Indeterminate, ToggleState_Off, ToggleState_On, UIA_AutomationFocusChangedEventId,
    UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId,
    UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId, UIA_ControllerForPropertyId,
    UIA_DataGridControlTypeId, UIA_DescribedByPropertyId, UIA_E_ELEMENTNOTENABLED,
    UIA_EditControlTypeId, UIA_FullDescriptionPropertyId, UIA_GroupControlTypeId,
    UIA_HasKeyboardFocusPropertyId, UIA_HyperlinkControlTypeId, UIA_ImageControlTypeId,
    UIA_Invoke_InvokedEventId, UIA_InvokePatternId, UIA_IsEnabledPropertyId,
    UIA_IsKeyboardFocusablePropertyId, UIA_LabeledByPropertyId, UIA_LayoutInvalidatedEventId,
    UIA_ListControlTypeId, UIA_ListItemControlTypeId, UIA_LiveSettingPropertyId,
    UIA_MenuControlTypeId, UIA_MenuItemControlTypeId, UIA_NamePropertyId, UIA_PATTERN_ID,
    UIA_PROPERTY_ID, UIA_PaneControlTypeId, UIA_ProgressBarControlTypeId,
    UIA_RadioButtonControlTypeId, UIA_SelectionItem_ElementSelectedEventId,
    UIA_SelectionItemPatternId, UIA_SliderControlTypeId, UIA_StatusBarControlTypeId,
    UIA_TabControlTypeId, UIA_TabItemControlTypeId, UIA_TextControlTypeId, UIA_TogglePatternId,
    UIA_ToolTipControlTypeId, UIA_TreeControlTypeId, UIA_ValuePatternId, UIA_WindowControlTypeId,
    UiaHostProviderFromHwnd, UiaRaiseAutomationEvent, UiaReturnRawElementProvider, UiaRootObjectId,
};
use windows_sys::Win32::UI::Controls::Dialogs::{
    CDERR_DIALOGFAILURE, FNERR_BUFFERTOOSMALL, FNERR_INVALIDFILENAME, FNERR_SUBCLASSFAILURE,
};
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem,
    GetDpiForWindow, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::Ime::{
    CFS_POINT, COMPOSITIONFORM, GCS_COMPSTR, GCS_RESULTSTR, ImmGetCompositionStringW,
    ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, RegisterHotKey, UnregisterHotKey, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows_sys::Win32::UI::Shell::{
    DROPFILES, DragQueryFileW, FOS_ALLOWMULTISELECT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
    FOS_NOCHANGEDIR, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, HDROP, NIF_ICON, NIF_INFO,
    NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, SHCreateItemFromParsingName,
    SIGDN_FILESYSPATH, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ACCEL, AppendMenuW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateAcceleratorTableW,
    CreateIconFromResourceEx, CreateMenu, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyAcceleratorTable, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW,
    DrawMenuBar, FALT, FCONTROL, FSHIFT, FVIRTKEY, GetClientRect, GetCursorPos, HACCEL, HICON,
    HMENU, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP,
    HTTOPLEFT, HTTOPRIGHT, HWND_TOP, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_NO, IDC_SIZEALL,
    IDC_SIZENS, IDC_SIZEWE, IDI_APPLICATION, IsWindow, IsZoomed, LR_DEFAULTCOLOR, LoadCursorW,
    LoadIconW, MF_DISABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, NCCALCSIZE_PARAMS,
    PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassW, SM_CXFRAME,
    SM_CXPADDEDBORDER, SM_CYFRAME, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST,
    SPI_SETANIMATION, SPI_SETCLIENTAREAANIMATION, SPI_SETHIGHCONTRAST, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetMenu, SetParent, SetWindowPos,
    SetWindowTextW, ShowWindow, SystemParametersInfoW, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateAcceleratorW, TranslateMessage, WM_APP, WM_CHAR,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_DPICHANGED, WM_GETOBJECT, WM_HOTKEY, WM_IME_COMPOSITION,
    WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_NULL, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETCURSOR, WM_SETFOCUS, WM_SETTINGCHANGE, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW,
    WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
};
use windows_sys::core::{BSTR, GUID, HRESULT, PCWSTR, PWSTR};

use crate::win32::decode::{
    AxUpdateDelta, CDERR_DIALOGFAILURE_CODE, DEFAULT_DPI, EnvironmentEvent,
    FNERR_BUFFERTOOSMALL_CODE, FNERR_INVALIDFILENAME_CODE, FNERR_SUBCLASSFAILURE_CODE,
    MAX_AX_ACTION_QUEUE, MAX_ENV_EVENT_QUEUE, MAX_UIA_VALUE_UNITS, SPI_SETANIMATION_CODE,
    SPI_SETCLIENTAREAANIMATION_CODE, SPI_SETHIGHCONTRAST_CODE, TOGGLE_STATE_INDETERMINATE,
    TOGGLE_STATE_OFF, TOGGLE_STATE_ON, TrayIconFormat, TsfCompositionTracker, TsfImeTransition,
    UIA_INVOKE_PATTERN_ID, UIA_SELECTION_ITEM_PATTERN_ID, UIA_TOGGLE_PATTERN_ID,
    UIA_VALUE_PATTERN_ID, UIA_WINDOW_CONTROL_TYPE_ID, UiaPatternKind, Utf16CharDecoder,
    WIN32_E_FAIL, WIN32_E_INVALIDARG, WIN32_FALT, WIN32_FCONTROL, WIN32_FSHIFT, WIN32_FVIRTKEY,
    WIN32_MENU_BAR_CMD_MAX, WIN32_RPC_E_CHANGED_MODE, WIN32_S_FALSE, WIN32_S_OK, Win32AccelEntry,
    Win32AxElement, Win32HostAxState, Win32TrayCallbackKind, Win32TrayEvent, Win32TrayMenuItem,
    Win32UiaProbeResult, Win32UiaRelationKind, WmCommandSource, build_open_dialog_filter_specs,
    build_win32_toast_xml, check_dwm_hresult, classify_imm_buffer_bytes, classify_setting_change,
    classify_uia_pattern_id, compute_tsf_acp_from_point_logical, compute_tsf_text_ext_logical,
    decode_apps_use_light_theme, decode_bounded_utf16_z, decode_win32_modifiers,
    decode_win32_pointer_button, decode_wm_command, dwm_backdrop_margins, dwm_backdrop_value,
    format_menu_label, ime_caret_point, logical_to_physical, map_file_dialog_show_hresult,
    physical_to_logical, push_bounded_fifo, replace_retained_sink_slot, resolve_ime_cursor_rect,
    resolve_tray_callback, scale_from_dpi, setting_change_events, should_balance_com_init,
    should_reinsert_tray_accel, should_ro_uninitialize, signed_hiword, signed_loword,
    take_ime_end_should_cancel, uia_control_type_id, uia_is_read_only_from_ax_states,
    uia_is_selected_from_ax_states, uia_relation_targets, uia_toggle_state_from_ax_states,
    validate_tray_icon_bytes, validate_win32_hotkey_hwnd,
};

const _: () = {
    assert!(WIN32_S_OK == S_OK);
    assert!(WIN32_S_FALSE == S_FALSE);
    assert!(WIN32_RPC_E_CHANGED_MODE == RPC_E_CHANGED_MODE);
    assert!(WIN32_E_INVALIDARG == E_INVALIDARG);
    assert!(WIN32_E_FAIL == E_FAIL);
    assert!(WIN32_FVIRTKEY == FVIRTKEY);
    assert!(WIN32_FSHIFT == FSHIFT);
    assert!(WIN32_FCONTROL == FCONTROL);
    assert!(WIN32_FALT == FALT);
    assert!(dwm_backdrop_value(NativeBackdrop::None) == DWMSBT_NONE);
    assert!(dwm_backdrop_value(NativeBackdrop::Mica) == DWMSBT_MAINWINDOW);
    assert!(dwm_backdrop_value(NativeBackdrop::Acrylic) == DWMSBT_TRANSIENTWINDOW);
    assert!(SPI_SETHIGHCONTRAST_CODE == SPI_SETHIGHCONTRAST);
    assert!(SPI_SETANIMATION_CODE == SPI_SETANIMATION);
    assert!(SPI_SETCLIENTAREAANIMATION_CODE == SPI_SETCLIENTAREAANIMATION);
    assert!(FNERR_BUFFERTOOSMALL_CODE == FNERR_BUFFERTOOSMALL);
    assert!(FNERR_INVALIDFILENAME_CODE == FNERR_INVALIDFILENAME);
    assert!(FNERR_SUBCLASSFAILURE_CODE == FNERR_SUBCLASSFAILURE);
    assert!(CDERR_DIALOGFAILURE_CODE == CDERR_DIALOGFAILURE);
    assert!(UIA_INVOKE_PATTERN_ID == UIA_InvokePatternId);
    assert!(UIA_VALUE_PATTERN_ID == UIA_ValuePatternId);
    assert!(UIA_SELECTION_ITEM_PATTERN_ID == UIA_SelectionItemPatternId);
    assert!(UIA_TOGGLE_PATTERN_ID == UIA_TogglePatternId);
    assert!(TOGGLE_STATE_OFF == ToggleState_Off);
    assert!(TOGGLE_STATE_ON == ToggleState_On);
    assert!(TOGGLE_STATE_INDETERMINATE == ToggleState_Indeterminate);
    assert!(super::decode::uia_live_setting(forma_kernel::LiveRegion::Off) == LIVE_SETTING_OFF);
    assert!(
        super::decode::uia_live_setting(forma_kernel::LiveRegion::Polite) == LIVE_SETTING_POLITE
    );
    assert!(
        super::decode::uia_live_setting(forma_kernel::LiveRegion::Assertive)
            == LIVE_SETTING_ASSERTIVE
    );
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

// Standard COM interface IDs (from UIAutomationCore.idl).
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
}

const LOCALE_NAME_MAX_LENGTH: usize = 85;

/// 查询 Windows 当前用户默认 BCP 47 区域名（`GetUserDefaultLocaleName`）。
pub(crate) fn query_system_locale() -> Option<String> {
    let mut buf = [0u16; LOCALE_NAME_MAX_LENGTH];
    // SAFETY: `buf` holds `LOCALE_NAME_MAX_LENGTH` (85) writable UTF-16 code units matching Win32 docs.
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), LOCALE_NAME_MAX_LENGTH as i32) };
    if len <= 0 || (len as usize) > LOCALE_NAME_MAX_LENGTH {
        return None;
    }
    let slice = &buf[..(len as usize).saturating_sub(1)];
    let raw = String::from_utf16_lossy(slice);
    (!raw.is_empty()).then_some(raw)
}

fn process_memory_counters() -> Option<PROCESS_MEMORY_COUNTERS> {
    let cb = u32::try_from(core::mem::size_of::<PROCESS_MEMORY_COUNTERS>()).ok()?;
    // SAFETY: `PROCESS_MEMORY_COUNTERS` is a plain-old-data Win32 struct; `cb` is set before call.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { core::mem::zeroed() };
    counters.cb = cb;
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle valid for `K32GetProcessMemoryInfo`,
    // and `counters` holds `cb` writable bytes.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, cb) };
    (ok != 0).then_some(counters)
}

/// Query current Windows process working set bytes via `K32GetProcessMemoryInfo` (`SPEC-V6-05-R2`).
#[must_use]
pub fn resident_bytes() -> Option<u64> {
    let counters = process_memory_counters()?;
    u64::try_from(counters.WorkingSetSize)
        .ok()
        .filter(|&b| b > 0)
}

/// Query peak Windows process working set bytes via `K32GetProcessMemoryInfo` (`SPEC-V6-05-R2`).
#[must_use]
pub fn peak_resident_bytes() -> Option<u64> {
    let counters = process_memory_counters()?;
    u64::try_from(counters.PeakWorkingSetSize)
        .ok()
        .filter(|&b| b > 0)
}

const IID_IUNKNOWN: GUID = GUID::from_u128(0x0000_0000_0000_0000_C000_0000_0000_0046);
const IID_IRAW_ELEMENT_PROVIDER_SIMPLE: GUID =
    GUID::from_u128(0xD6DD_68D1_86FD_4332_8666_9ABE_DEA2_D24C);
const IID_IINVOKE_PROVIDER: GUID = GUID::from_u128(0x54FC_B24B_E18E_47A2_B4D3_ECCB_E775_99A2);
const IID_IVALUE_PROVIDER: GUID = GUID::from_u128(0xC793_5180_6FB3_4201_B174_7DF7_3ADB_F64A);
const IID_ITOGGLE_PROVIDER: GUID = GUID::from_u128(0x56D0_0BD0_C4F4_433C_A836_1A52_A57E_0892);
const IID_ISELECTION_ITEM_PROVIDER: GUID =
    GUID::from_u128(0x2ACA_D808_B2D4_452D_A407_91FF_1AD1_67B2);

type UiaActionHook = Arc<dyn Fn(u64, AxAction) + Send + Sync>;

#[derive(Clone)]
struct Win32UiaSnapshot {
    hwnd: isize,
    window_id: u64,
    window_title: String,
    has_focused_name: bool,
    focused_node_id: Option<u64>,
    states: u16,
    value: String,
    name: String,
    control_type_id: i32,
    automation_id: String,
    is_enabled: bool,
    is_keyboard_focusable: bool,
    has_keyboard_focus: bool,
    live_setting: i32,
    full_description: String,
    elements: Arc<BTreeMap<u64, Win32AxElement>>,
    relations: Vec<(AxRelation, u64)>,
    on_action: Option<UiaActionHook>,
}

impl std::fmt::Debug for Win32UiaSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Win32UiaSnapshot")
            .field("hwnd", &self.hwnd)
            .field("window_id", &self.window_id)
            .field("window_title", &self.window_title)
            .field("has_focused_name", &self.has_focused_name)
            .field("focused_node_id", &self.focused_node_id)
            .field("states", &self.states)
            .field("value", &self.value)
            .field("name", &self.name)
            .field("control_type_id", &self.control_type_id)
            .field("automation_id", &self.automation_id)
            .field("is_enabled", &self.is_enabled)
            .field("is_keyboard_focusable", &self.is_keyboard_focusable)
            .field("has_keyboard_focus", &self.has_keyboard_focus)
            .field("has_action_hook", &self.on_action.is_some())
            .finish()
    }
}

impl Win32UiaSnapshot {
    fn for_window(hwnd: isize, window_id: u64, title: &str) -> Self {
        Self {
            hwnd,
            window_id,
            window_title: title.to_owned(),
            has_focused_name: false,
            focused_node_id: None,
            states: 0,
            value: String::new(),
            name: title.to_owned(),
            control_type_id: UIA_WindowControlTypeId,
            automation_id: "forma-window".to_owned(),
            is_enabled: true,
            is_keyboard_focusable: true,
            has_keyboard_focus: false,
            live_setting: 0,
            full_description: String::new(),
            elements: Arc::new(BTreeMap::new()),
            relations: Vec::new(),
            on_action: None,
        }
    }

    /// Node-scoped UIA snapshot for relation targets: sets `hwnd = 0` and keeps `elements` empty
    /// so relation providers never alias the top-level HWND root or recurse.
    fn for_node(window_id: u64, el: &Win32AxElement) -> Self {
        let has_name = !el.name.is_empty();
        Self {
            hwnd: 0,
            window_id,
            window_title: String::new(),
            has_focused_name: has_name,
            focused_node_id: Some(el.id),
            states: el.states,
            value: String::new(),
            name: el.name.clone(),
            control_type_id: el.control_type_id,
            automation_id: format!("forma-ax-{}", el.id),
            is_enabled: el.enabled,
            is_keyboard_focusable: el.enabled,
            has_keyboard_focus: false,
            live_setting: super::decode::uia_live_setting(el.live_region),
            full_description: super::decode::format_uia_full_description(&el.agent_actions),
            elements: Arc::new(BTreeMap::new()),
            relations: Vec::new(),
            on_action: None,
        }
    }

    fn set_title(&mut self, title: &str) {
        self.window_title = title.to_owned();
        if !self.has_focused_name {
            self.name = title.to_owned();
        }
    }

    fn apply_ax_state(&mut self, ax_state: &Win32HostAxState, window_focused: bool) {
        let live_map: BTreeMap<u64, Win32AxElement> = ax_state
            .elements()
            .into_iter()
            .map(|el| (el.id, el))
            .collect();
        self.elements = Arc::new(live_map);
        if let Some(el) = ax_state.focused_element() {
            let has_name = !el.name.is_empty();
            if self.focused_node_id != Some(el.id) {
                self.value.clear();
            }
            self.has_focused_name = has_name;
            self.focused_node_id = Some(el.id);
            self.states = el.states;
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
            self.live_setting = super::decode::uia_live_setting(el.live_region);
            self.full_description = super::decode::format_uia_full_description(&el.agent_actions);
            self.relations = el.relations;
        } else {
            self.has_focused_name = false;
            self.focused_node_id = None;
            self.states = 0;
            self.value.clear();
            self.name = self.window_title.clone();
            self.control_type_id = UIA_WindowControlTypeId;
            self.automation_id = "forma-window".to_owned();
            self.is_enabled = true;
            self.is_keyboard_focusable = true;
            self.has_keyboard_focus = false;
            self.live_setting = 0;
            self.full_description.clear();
            self.relations.clear();
        }
    }
}

static PENDING_UIA_ACTIONS: OnceLock<Mutex<VecDeque<RawEvent>>> = OnceLock::new();

fn pending_uia_actions() -> &'static Mutex<VecDeque<RawEvent>> {
    PENDING_UIA_ACTIONS.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn push_uia_action(window_id: u64, node_id: u64, action: AxAction) {
    if let Ok(mut queue) = pending_uia_actions().lock() {
        push_bounded_fifo(
            &mut queue,
            RawEvent {
                id: window_id,
                kind: RawKind::SemanticAction { node_id, action },
            },
            MAX_AX_ACTION_QUEUE,
        );
    }
}

fn drain_pending_uia_actions() -> Vec<RawEvent> {
    pending_uia_actions()
        .lock()
        .map(|mut queue| queue.drain(..).collect())
        .unwrap_or_default()
}

fn com_catch_hresult<F: FnOnce() -> HRESULT>(f: F) -> HRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(E_FAIL)
}

fn com_catch_u32<F: FnOnce() -> u32>(f: F) -> u32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(0)
}

fn dispatch_uia_action(
    is_enabled: bool,
    window_id: u64,
    focused_node_id: Option<u64>,
    on_action: Option<UiaActionHook>,
    action: AxAction,
) -> HRESULT {
    if !is_enabled {
        return UIA_E_ELEMENTNOTENABLED as HRESULT;
    }
    let Some(node_id) = focused_node_id else {
        return S_OK;
    };
    if let Some(cb) = on_action {
        cb(node_id, action);
    } else if window_id != 0 {
        push_uia_action(window_id, node_id, action);
    }
    S_OK
}

static UIA_SNAPSHOTS: OnceLock<Mutex<BTreeMap<isize, Arc<Mutex<Win32UiaSnapshot>>>>> =
    OnceLock::new();

fn uia_snapshots() -> &'static Mutex<BTreeMap<isize, Arc<Mutex<Win32UiaSnapshot>>>> {
    UIA_SNAPSHOTS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn register_uia_snapshot(hwnd: isize, window_id: u64, title: &str) {
    if let Ok(mut map) = uia_snapshots().lock() {
        map.insert(
            hwnd,
            Arc::new(Mutex::new(Win32UiaSnapshot::for_window(
                hwnd, window_id, title,
            ))),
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

#[repr(C)]
struct IInvokeProviderVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    invoke: unsafe extern "system" fn(this: *mut core::ffi::c_void) -> HRESULT,
}

#[repr(C)]
struct IValueProviderVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    set_value: unsafe extern "system" fn(this: *mut core::ffi::c_void, val: PCWSTR) -> HRESULT,
    get_value:
        unsafe extern "system" fn(this: *mut core::ffi::c_void, p_ret_val: *mut BSTR) -> HRESULT,
    get_is_read_only:
        unsafe extern "system" fn(this: *mut core::ffi::c_void, p_ret_val: *mut BOOL) -> HRESULT,
}

#[repr(C)]
struct IToggleProviderVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    toggle: unsafe extern "system" fn(this: *mut core::ffi::c_void) -> HRESULT,
    get_toggle_state: unsafe extern "system" fn(
        this: *mut core::ffi::c_void,
        p_ret_val: *mut ToggleState,
    ) -> HRESULT,
}

#[repr(C)]
struct ISelectionItemProviderVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    select: unsafe extern "system" fn(this: *mut core::ffi::c_void) -> HRESULT,
    add_to_selection: unsafe extern "system" fn(this: *mut core::ffi::c_void) -> HRESULT,
    remove_from_selection: unsafe extern "system" fn(this: *mut core::ffi::c_void) -> HRESULT,
    get_is_selected:
        unsafe extern "system" fn(this: *mut core::ffi::c_void, p_ret_val: *mut BOOL) -> HRESULT,
    get_selection_container: unsafe extern "system" fn(
        this: *mut core::ffi::c_void,
        p_ret_val: *mut *mut core::ffi::c_void,
    ) -> HRESULT,
}

trait UiaPatternVtbl: 'static {
    const IID: GUID;
}

impl UiaPatternVtbl for IInvokeProviderVtbl {
    const IID: GUID = IID_IINVOKE_PROVIDER;
}

impl UiaPatternVtbl for IValueProviderVtbl {
    const IID: GUID = IID_IVALUE_PROVIDER;
}

impl UiaPatternVtbl for IToggleProviderVtbl {
    const IID: GUID = IID_ITOGGLE_PROVIDER;
}

impl UiaPatternVtbl for ISelectionItemProviderVtbl {
    const IID: GUID = IID_ISELECTION_ITEM_PROVIDER;
}

#[repr(C)]
struct UiaPatternObj<V: 'static> {
    lp_vtbl: *const V,
    ref_count: AtomicU32,
    snapshot: Arc<Mutex<Win32UiaSnapshot>>,
}

static INVOKE_PROVIDER_VTBL: IInvokeProviderVtbl = IInvokeProviderVtbl {
    query_interface: pattern_query_interface::<IInvokeProviderVtbl>,
    add_ref: pattern_add_ref::<IInvokeProviderVtbl>,
    release: pattern_release::<IInvokeProviderVtbl>,
    invoke: invoke_pattern_invoke,
};

static VALUE_PROVIDER_VTBL: IValueProviderVtbl = IValueProviderVtbl {
    query_interface: pattern_query_interface::<IValueProviderVtbl>,
    add_ref: pattern_add_ref::<IValueProviderVtbl>,
    release: pattern_release::<IValueProviderVtbl>,
    set_value: value_pattern_set_value,
    get_value: value_pattern_get_value,
    get_is_read_only: value_pattern_get_is_read_only,
};

static TOGGLE_PROVIDER_VTBL: IToggleProviderVtbl = IToggleProviderVtbl {
    query_interface: pattern_query_interface::<IToggleProviderVtbl>,
    add_ref: pattern_add_ref::<IToggleProviderVtbl>,
    release: pattern_release::<IToggleProviderVtbl>,
    toggle: toggle_pattern_toggle,
    get_toggle_state: toggle_pattern_get_toggle_state,
};

static SELECTION_ITEM_PROVIDER_VTBL: ISelectionItemProviderVtbl = ISelectionItemProviderVtbl {
    query_interface: pattern_query_interface::<ISelectionItemProviderVtbl>,
    add_ref: pattern_add_ref::<ISelectionItemProviderVtbl>,
    release: pattern_release::<ISelectionItemProviderVtbl>,
    select: selection_item_select,
    add_to_selection: selection_item_add_to_selection,
    remove_from_selection: selection_item_remove_from_selection,
    get_is_selected: selection_item_get_is_selected,
    get_selection_container: selection_item_get_selection_container,
};

fn new_pattern_obj<V: 'static>(
    vtbl: &'static V,
    snapshot: Arc<Mutex<Win32UiaSnapshot>>,
) -> *mut core::ffi::c_void {
    Box::into_raw(Box::new(UiaPatternObj {
        lp_vtbl: vtbl,
        ref_count: AtomicU32::new(1),
        snapshot,
    }))
    .cast()
}

unsafe extern "system" fn pattern_query_interface<V: UiaPatternVtbl>(
    this: *mut core::ffi::c_void,
    riid: *const GUID,
    ppv_object: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if ppv_object.is_null() {
        return E_POINTER;
    }
    // SAFETY: ppv_object was checked non-null; clear out-param before returning.
    unsafe {
        *ppv_object = null_mut();
    }
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: riid was checked non-null and valid for the call duration.
        let target = unsafe { &*riid };
        if guid_eq(target, &IID_IUNKNOWN) || guid_eq(target, &V::IID) {
            // SAFETY: this points to a live UiaPatternObj<V>.
            let _ = unsafe { pattern_add_ref::<V>(this) };
            // SAFETY: ppv_object was checked non-null.
            unsafe {
                *ppv_object = this;
            }
            S_OK
        } else {
            E_NOINTERFACE
        }
    })
}

unsafe extern "system" fn pattern_add_ref<V: 'static>(this: *mut core::ffi::c_void) -> u32 {
    com_catch_u32(|| {
        if this.is_null() {
            return 0;
        }
        // SAFETY: caller upholds COM contract that `this` points to a live UiaPatternObj<V>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<V>>() };
        obj.ref_count
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1)
    })
}

unsafe extern "system" fn pattern_release<V: 'static>(this: *mut core::ffi::c_void) -> u32 {
    com_catch_u32(|| {
        if this.is_null() {
            return 0;
        }
        // SAFETY: caller upholds COM contract that `this` points to a live UiaPatternObj<V>.
        let prev = unsafe {
            let obj = &*this.cast::<UiaPatternObj<V>>();
            obj.ref_count.fetch_sub(1, Ordering::Release)
        };
        if prev == 1 {
            fence(Ordering::Acquire);
            // SAFETY: refcount reached zero, so this thread owns the Box exclusively.
            unsafe {
                drop(Box::from_raw(this.cast::<UiaPatternObj<V>>()));
            }
            0
        } else {
            prev.saturating_sub(1)
        }
    })
}

unsafe extern "system" fn invoke_pattern_invoke(this: *mut core::ffi::c_void) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaPatternObj<IInvokeProviderVtbl>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<IInvokeProviderVtbl>>() };
        let Ok((hwnd, window_id, focused_node_id, is_enabled, on_action)) =
            obj.snapshot.lock().map(|g| {
                (
                    g.hwnd,
                    g.window_id,
                    g.focused_node_id,
                    g.is_enabled,
                    g.on_action.clone(),
                )
            })
        else {
            return E_FAIL;
        };
        let hr = dispatch_uia_action(
            is_enabled,
            window_id,
            focused_node_id,
            on_action,
            AxAction::Press,
        );
        if hr == S_OK && hwnd != 0 {
            let provider =
                UiaProviderGuard(new_uia_provider_with_snapshot(Arc::clone(&obj.snapshot)));
            // SAFETY: provider is a live IRawElementProviderSimple held by UiaProviderGuard.
            unsafe {
                let _ = UiaRaiseAutomationEvent(provider.as_ptr(), UIA_Invoke_InvokedEventId);
            }
        }
        hr
    })
}

unsafe extern "system" fn value_pattern_set_value(
    this: *mut core::ffi::c_void,
    val: PCWSTR,
) -> HRESULT {
    if this.is_null() || val.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        let mut units = Vec::new();
        for idx in 0..MAX_UIA_VALUE_UNITS {
            // SAFETY: Win32 IValueProvider::SetValue guarantees `val` points to readable
            // NUL-terminated UTF-16 memory for the call duration; MAX_UIA_VALUE_UNITS bounds scan.
            let unit = unsafe { core::ptr::read_unaligned(val.add(idx)) };
            if unit == 0 {
                break;
            }
            units.push(unit);
        }
        let text = decode_bounded_utf16_z(&units, MAX_UIA_VALUE_UNITS);
        // SAFETY: caller guarantees `this` is a live UiaPatternObj<IValueProviderVtbl>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<IValueProviderVtbl>>() };
        let Ok((window_id, focused_node_id, is_enabled, states, on_action)) =
            obj.snapshot.lock().map(|g| {
                (
                    g.window_id,
                    g.focused_node_id,
                    g.is_enabled,
                    g.states,
                    g.on_action.clone(),
                )
            })
        else {
            return E_FAIL;
        };
        if !is_enabled || uia_is_read_only_from_ax_states(states) {
            return UIA_E_ELEMENTNOTENABLED as HRESULT;
        }
        let hr = dispatch_uia_action(
            is_enabled,
            window_id,
            focused_node_id,
            on_action,
            AxAction::SetValue(text.clone()),
        );
        if hr == S_OK {
            let Ok(mut guard) = obj.snapshot.lock() else {
                return E_FAIL;
            };
            if focused_node_id.is_some()
                && guard.focused_node_id == focused_node_id
                && guard.is_enabled
                && !uia_is_read_only_from_ax_states(guard.states)
            {
                guard.value = text;
            }
        }
        hr
    })
}

unsafe extern "system" fn value_pattern_get_value(
    this: *mut core::ffi::c_void,
    p_ret_val: *mut BSTR,
) -> HRESULT {
    if p_ret_val.is_null() {
        return E_POINTER;
    }
    // SAFETY: p_ret_val was checked non-null; clear out-param before returning.
    unsafe {
        *p_ret_val = null_mut();
    }
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaPatternObj<IValueProviderVtbl>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<IValueProviderVtbl>>() };
        let Ok(value) = obj.snapshot.lock().map(|g| g.value.clone()) else {
            return E_FAIL;
        };
        let units = wide_no_embedded_nul(&value);
        // SAFETY: units has no embedded NULs and a trailing NUL terminator alive during SysAllocString.
        let bstr = unsafe { SysAllocString(units.as_ptr()) };
        if bstr.is_null() {
            return E_OUTOFMEMORY;
        }
        // SAFETY: p_ret_val was checked non-null.
        unsafe {
            *p_ret_val = bstr;
        }
        S_OK
    })
}

unsafe extern "system" fn value_pattern_get_is_read_only(
    this: *mut core::ffi::c_void,
    p_ret_val: *mut BOOL,
) -> HRESULT {
    if p_ret_val.is_null() {
        return E_POINTER;
    }
    // SAFETY: p_ret_val was checked non-null; clear out-param before returning.
    unsafe {
        *p_ret_val = 0;
    }
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaPatternObj<IValueProviderVtbl>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<IValueProviderVtbl>>() };
        let Ok(states) = obj.snapshot.lock().map(|g| g.states) else {
            return E_FAIL;
        };
        // SAFETY: p_ret_val was checked non-null.
        unsafe {
            *p_ret_val = i32::from(uia_is_read_only_from_ax_states(states));
        }
        S_OK
    })
}

unsafe extern "system" fn toggle_pattern_toggle(this: *mut core::ffi::c_void) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaPatternObj<IToggleProviderVtbl>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<IToggleProviderVtbl>>() };
        let Ok((window_id, focused_node_id, is_enabled, on_action)) =
            obj.snapshot.lock().map(|g| {
                (
                    g.window_id,
                    g.focused_node_id,
                    g.is_enabled,
                    g.on_action.clone(),
                )
            })
        else {
            return E_FAIL;
        };
        let hr = dispatch_uia_action(
            is_enabled,
            window_id,
            focused_node_id,
            on_action,
            AxAction::Press,
        );
        if hr == S_OK {
            let Ok(mut guard) = obj.snapshot.lock() else {
                return E_FAIL;
            };
            if focused_node_id.is_some() && guard.focused_node_id == focused_node_id {
                let checked_bit = AxStates::CHECKED.bits();
                let indet_bit = AxStates::INDETERMINATE.bits();
                let next_checked =
                    (guard.states & indet_bit) != 0 || (guard.states & checked_bit) == 0;
                guard.states &= !indet_bit;
                if next_checked {
                    guard.states |= checked_bit;
                } else {
                    guard.states &= !checked_bit;
                }
            }
        }
        hr
    })
}

unsafe extern "system" fn toggle_pattern_get_toggle_state(
    this: *mut core::ffi::c_void,
    p_ret_val: *mut ToggleState,
) -> HRESULT {
    if p_ret_val.is_null() {
        return E_POINTER;
    }
    // SAFETY: p_ret_val was checked non-null; clear out-param before returning.
    unsafe {
        *p_ret_val = ToggleState_Off;
    }
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaPatternObj<IToggleProviderVtbl>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<IToggleProviderVtbl>>() };
        let Ok(states) = obj.snapshot.lock().map(|g| g.states) else {
            return E_FAIL;
        };
        // SAFETY: p_ret_val was checked non-null.
        unsafe {
            *p_ret_val = uia_toggle_state_from_ax_states(states);
        }
        S_OK
    })
}

fn update_selection_item_state(
    obj: &UiaPatternObj<ISelectionItemProviderVtbl>,
    set_selected: bool,
    raise_selected_event: bool,
) -> HRESULT {
    let Ok((hwnd, window_id, focused_node_id, is_enabled, on_action)) =
        obj.snapshot.lock().map(|g| {
            (
                g.hwnd,
                g.window_id,
                g.focused_node_id,
                g.is_enabled,
                g.on_action.clone(),
            )
        })
    else {
        return E_FAIL;
    };
    let hr = dispatch_uia_action(
        is_enabled,
        window_id,
        focused_node_id,
        on_action,
        AxAction::Press,
    );
    if hr == S_OK {
        let Ok(mut guard) = obj.snapshot.lock() else {
            return E_FAIL;
        };
        let same_focus = focused_node_id.is_some() && guard.focused_node_id == focused_node_id;
        if same_focus {
            if set_selected {
                guard.states |= AxStates::SELECTED.bits();
            } else {
                guard.states &= !AxStates::SELECTED.bits();
            }
        }
        drop(guard);
        if same_focus && raise_selected_event && hwnd != 0 {
            let provider =
                UiaProviderGuard(new_uia_provider_with_snapshot(Arc::clone(&obj.snapshot)));
            // SAFETY: provider is a live IRawElementProviderSimple held by UiaProviderGuard.
            unsafe {
                let _ = UiaRaiseAutomationEvent(
                    provider.as_ptr(),
                    UIA_SelectionItem_ElementSelectedEventId,
                );
            }
        }
    }
    hr
}

unsafe extern "system" fn selection_item_select(this: *mut core::ffi::c_void) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaPatternObj<ISelectionItemProviderVtbl>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<ISelectionItemProviderVtbl>>() };
        update_selection_item_state(obj, true, true)
    })
}

unsafe extern "system" fn selection_item_add_to_selection(this: *mut core::ffi::c_void) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaPatternObj<ISelectionItemProviderVtbl>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<ISelectionItemProviderVtbl>>() };
        update_selection_item_state(obj, true, false)
    })
}

unsafe extern "system" fn selection_item_remove_from_selection(
    this: *mut core::ffi::c_void,
) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaPatternObj<ISelectionItemProviderVtbl>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<ISelectionItemProviderVtbl>>() };
        update_selection_item_state(obj, false, false)
    })
}

unsafe extern "system" fn selection_item_get_is_selected(
    this: *mut core::ffi::c_void,
    p_ret_val: *mut BOOL,
) -> HRESULT {
    if p_ret_val.is_null() {
        return E_POINTER;
    }
    // SAFETY: p_ret_val was checked non-null; clear out-param before returning.
    unsafe {
        *p_ret_val = 0;
    }
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaPatternObj<ISelectionItemProviderVtbl>.
        let obj = unsafe { &*this.cast::<UiaPatternObj<ISelectionItemProviderVtbl>>() };
        let Ok(states) = obj.snapshot.lock().map(|g| g.states) else {
            return E_FAIL;
        };
        // SAFETY: p_ret_val was checked non-null.
        unsafe {
            *p_ret_val = i32::from(uia_is_selected_from_ax_states(states));
        }
        S_OK
    })
}

unsafe extern "system" fn selection_item_get_selection_container(
    this: *mut core::ffi::c_void,
    p_ret_val: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if p_ret_val.is_null() {
        return E_POINTER;
    }
    // SAFETY: p_ret_val was checked non-null; clear out-param before returning.
    unsafe {
        *p_ret_val = null_mut();
    }
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| S_OK)
}

fn create_uia_provider(hwnd: isize) -> *mut UiaElementProvider {
    let snapshot = uia_snapshot_for(hwnd)
        .unwrap_or_else(|| Arc::new(Mutex::new(Win32UiaSnapshot::for_window(0, 0, ""))));
    new_uia_provider_with_snapshot(snapshot)
}

// SAFETY: caller transfers one owned COM reference created by `new_uia_provider_with_snapshot`.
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
            // SAFETY: UiaProviderGuard owns the initial refcount=1 allocation exclusively;
            // release through COM vtable slot 2 (`IUnknown::Release`).
            unsafe {
                let vtbl = &*(*self.0).lp_vtbl;
                let _ = (vtbl.release)(self.0.cast());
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
    com_catch_hresult(|| {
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
    })
}

unsafe extern "system" fn uia_add_ref(this: *mut core::ffi::c_void) -> u32 {
    com_catch_u32(|| {
        if this.is_null() {
            return 0;
        }
        // SAFETY: caller upholds COM contract that `this` points to a live UiaElementProvider.
        let provider = unsafe { &*this.cast::<UiaElementProvider>() };
        provider
            .ref_count
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1)
    })
}

unsafe extern "system" fn uia_release(this: *mut core::ffi::c_void) -> u32 {
    com_catch_u32(|| {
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
    })
}

unsafe extern "system" fn uia_get_provider_options(
    this: *mut core::ffi::c_void,
    p_ret_val: *mut ProviderOptions,
) -> HRESULT {
    if p_ret_val.is_null() {
        return E_POINTER;
    }
    // SAFETY: p_ret_val was checked non-null; clear out-param before returning.
    unsafe {
        *p_ret_val = 0;
    }
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: p_ret_val was checked non-null.
        unsafe {
            *p_ret_val = ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading;
        }
        S_OK
    })
}

unsafe extern "system" fn uia_get_pattern_provider(
    this: *mut core::ffi::c_void,
    pattern_id: UIA_PATTERN_ID,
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
    com_catch_hresult(|| {
        let Some(kind) = classify_uia_pattern_id(pattern_id) else {
            return S_OK;
        };
        // SAFETY: caller guarantees `this` is a live UiaElementProvider.
        let provider = unsafe { &*this.cast::<UiaElementProvider>() };
        let snapshot = Arc::clone(&provider.snapshot);
        let obj_ptr = match kind {
            UiaPatternKind::Invoke => new_pattern_obj(&INVOKE_PROVIDER_VTBL, snapshot),
            UiaPatternKind::Value => new_pattern_obj(&VALUE_PROVIDER_VTBL, snapshot),
            UiaPatternKind::Toggle => new_pattern_obj(&TOGGLE_PROVIDER_VTBL, snapshot),
            UiaPatternKind::SelectionItem => {
                new_pattern_obj(&SELECTION_ITEM_PROVIDER_VTBL, snapshot)
            }
        };
        // SAFETY: p_ret_val was checked non-null.
        unsafe {
            *p_ret_val = obj_ptr;
        }
        S_OK
    })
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
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaElementProvider.
        let provider = unsafe { &*this.cast::<UiaElementProvider>() };
        let Ok(snap) = provider.snapshot.lock().map(|g| g.clone()) else {
            return E_FAIL;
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
        } else if property_id == UIA_LiveSettingPropertyId {
            set_variant_i4(out, snap.live_setting);
            S_OK
        } else if property_id == UIA_FullDescriptionPropertyId {
            if snap.full_description.is_empty() {
                S_OK
            } else {
                set_variant_bstr(out, &snap.full_description)
            }
        } else if property_id == UIA_LabeledByPropertyId
            || property_id == UIA_DescribedByPropertyId
            || property_id == UIA_ControllerForPropertyId
        {
            let kind = if property_id == UIA_LabeledByPropertyId {
                Win32UiaRelationKind::LabeledBy
            } else if property_id == UIA_DescribedByPropertyId {
                Win32UiaRelationKind::DescribedBy
            } else {
                Win32UiaRelationKind::ControllerFor
            };
            let targets = uia_relation_targets(&snap.relations, &snap.elements, kind);
            if targets.is_empty() {
                return S_OK;
            }
            if kind == Win32UiaRelationKind::LabeledBy {
                let Some(el) = snap.elements.get(&targets[0]) else {
                    return S_OK;
                };
                let target_snap =
                    Arc::new(Mutex::new(Win32UiaSnapshot::for_node(snap.window_id, el)));
                let ptr = new_uia_provider_with_snapshot(target_snap);
                out.Anonymous.Anonymous.vt = VT_UNKNOWN;
                out.Anonymous.Anonymous.Anonymous.punkVal = ptr.cast();
                return S_OK;
            }
            let Ok(count) = u32::try_from(targets.len()) else {
                return E_FAIL;
            };
            // SAFETY: allocates a 1D SAFEARRAY of `VT_UNKNOWN` COM interface pointers.
            let psa = unsafe { SafeArrayCreateVector(VT_UNKNOWN, 0, count) };
            if psa.is_null() {
                return E_OUTOFMEMORY;
            }
            for (idx, target_id) in targets.iter().enumerate() {
                let Some(el) = snap.elements.get(target_id) else {
                    // SAFETY: destroys partially populated SAFEARRAY on unexpected missing element.
                    unsafe {
                        let _ = SafeArrayDestroy(psa);
                    }
                    return E_FAIL;
                };
                let target_snap =
                    Arc::new(Mutex::new(Win32UiaSnapshot::for_node(snap.window_id, el)));
                let elem = UiaProviderGuard(new_uia_provider_with_snapshot(target_snap));
                let i = idx as i32;
                // SAFETY: `SafeArrayPutElement` AddRefs the `VT_UNKNOWN` pointer; `UiaProviderGuard` releases our temp ref.
                let hr = unsafe { SafeArrayPutElement(psa, &i, elem.as_ptr()) };
                if hr < 0 {
                    // SAFETY: frees SAFEARRAY and releases already-stored elements on failure.
                    unsafe {
                        let _ = SafeArrayDestroy(psa);
                    }
                    return hr;
                }
            }
            out.Anonymous.Anonymous.vt = VT_ARRAY | VT_UNKNOWN;
            out.Anonymous.Anonymous.Anonymous.parray = psa;
            S_OK
        } else {
            S_OK
        }
    })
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
    com_catch_hresult(|| {
        // SAFETY: caller guarantees `this` is a live UiaElementProvider.
        let provider = unsafe { &*this.cast::<UiaElementProvider>() };
        let Ok(hwnd) = provider.snapshot.lock().map(|g| g.hwnd) else {
            return E_FAIL;
        };
        if hwnd == 0 {
            return S_OK;
        }
        // SAFETY: hwnd is non-zero and cleared on WM_DESTROY/destroy; p_ret_val was checked non-null.
        unsafe { UiaHostProviderFromHwnd(hwnd as HWND, p_ret_val) }
    })
}

/// Live UIA `IRawElementProviderSimple` + `IInvokeProvider::Invoke` probe for `live_ax_attach_e2e`.
pub(crate) fn probe_uia_simple_and_invoke(hwnd: isize) -> Result<Win32UiaProbeResult, FormaError> {
    use windows_sys::Win32::Foundation::SysStringLen;
    use windows_sys::Win32::System::Variant::VariantClear;
    use windows_sys::Win32::UI::WindowsAndMessaging::SendMessageW;

    // SAFETY: `hwnd` is a live window owned by the caller on the UI thread.
    let wm_token =
        unsafe { SendMessageW(hwnd as HWND, WM_GETOBJECT, 0, UiaRootObjectId as LPARAM) };
    let guard = UiaProviderGuard(create_uia_provider(hwnd));
    let raw = guard.as_ptr();

    let mut simple_ptr: *mut core::ffi::c_void = null_mut();
    // SAFETY: `raw` is a live `UiaElementProvider` owned by `guard`; dispatch through slot 0 (`QueryInterface`) of `IRawElementProviderSimpleVtbl`.
    let qi_hr = unsafe {
        let vtbl = &*(*guard.0).lp_vtbl;
        (vtbl.query_interface)(raw, &IID_IRAW_ELEMENT_PROVIDER_SIMPLE, &mut simple_ptr)
    };
    if qi_hr < 0 || simple_ptr.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!("QueryInterface(IRawElementProviderSimple) failed (hr=0x{qi_hr:08x})"),
        });
    }
    let simple_guard =
        ComPtr::from_raw(simple_ptr).ok_or_else(|| FormaError::InvalidOperation {
            reason: "QueryInterface(IRawElementProviderSimple) returned null".to_owned(),
        })?;
    // SAFETY: `simple_guard.raw` was returned by `QueryInterface(IID_IRAW_ELEMENT_PROVIDER_SIMPLE)` so its first field is `*const IRawElementProviderSimpleVtbl`.
    let simple_vtbl = unsafe {
        &**(simple_guard
            .raw
            .cast::<*const IRawElementProviderSimpleVtbl>())
    };

    let mut name = String::new();
    let mut name_var = empty_variant();
    // SAFETY: `simple_vtbl.get_property_value` is slot 5 of `IRawElementProviderSimpleVtbl`; `name_var` is cleared below.
    let name_hr = unsafe {
        (simple_vtbl.get_property_value)(simple_guard.raw, UIA_NamePropertyId, &mut name_var)
    };
    if name_hr >= 0 {
        // SAFETY: `name_var` initialized by `GetPropertyValue`; check `vt` before reading `bstrVal`.
        unsafe {
            if name_var.Anonymous.Anonymous.vt == VT_BSTR {
                let bstr = name_var.Anonymous.Anonymous.Anonymous.bstrVal;
                if !bstr.is_null() {
                    let len = SysStringLen(bstr) as usize;
                    let slice = core::slice::from_raw_parts(bstr, len);
                    name = String::from_utf16_lossy(slice);
                }
            }
            let _ = VariantClear(&mut name_var);
        }
    }

    let mut control_type_id = 0i32;
    let mut ct_var = empty_variant();
    // SAFETY: `simple_vtbl.get_property_value` is slot 5 of `IRawElementProviderSimpleVtbl`; `ct_var` is cleared below.
    if unsafe {
        (simple_vtbl.get_property_value)(simple_guard.raw, UIA_ControlTypePropertyId, &mut ct_var)
    } >= 0
    {
        // SAFETY: `vt == VT_I4` checked before reading `lVal`.
        unsafe {
            if ct_var.Anonymous.Anonymous.vt == VT_I4 {
                control_type_id = ct_var.Anonymous.Anonymous.Anonymous.lVal;
            }
            let _ = VariantClear(&mut ct_var);
        }
    }

    let mut is_enabled = false;
    let mut en_var = empty_variant();
    // SAFETY: `simple_vtbl.get_property_value` is slot 5 of `IRawElementProviderSimpleVtbl`; `en_var` is cleared below.
    if unsafe {
        (simple_vtbl.get_property_value)(simple_guard.raw, UIA_IsEnabledPropertyId, &mut en_var)
    } >= 0
    {
        // SAFETY: `vt == VT_BOOL` checked before reading `boolVal`.
        unsafe {
            if en_var.Anonymous.Anonymous.vt == VT_BOOL {
                is_enabled = en_var.Anonymous.Anonymous.Anonymous.boolVal == VARIANT_TRUE;
            }
            let _ = VariantClear(&mut en_var);
        }
    }

    let mut has_keyboard_focus = false;
    let mut foc_var = empty_variant();
    // SAFETY: `simple_vtbl.get_property_value` is slot 5 of `IRawElementProviderSimpleVtbl`; `foc_var` is cleared below.
    if unsafe {
        (simple_vtbl.get_property_value)(
            simple_guard.raw,
            UIA_HasKeyboardFocusPropertyId,
            &mut foc_var,
        )
    } >= 0
    {
        // SAFETY: `vt == VT_BOOL` checked before reading `boolVal`.
        unsafe {
            if foc_var.Anonymous.Anonymous.vt == VT_BOOL {
                has_keyboard_focus = foc_var.Anonymous.Anonymous.Anonymous.boolVal == VARIANT_TRUE;
            }
            let _ = VariantClear(&mut foc_var);
        }
    }

    let mut pattern_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: `simple_vtbl.get_pattern_provider` is slot 4 of `IRawElementProviderSimpleVtbl`.
    let pat_hr = unsafe {
        (simple_vtbl.get_pattern_provider)(simple_guard.raw, UIA_InvokePatternId, &mut pattern_raw)
    };
    if pat_hr < 0 || pattern_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!("GetPatternProvider(UIA_InvokePatternId) failed (hr=0x{pat_hr:08x})"),
        });
    }
    let pattern_guard =
        ComPtr::from_raw(pattern_raw).ok_or_else(|| FormaError::InvalidOperation {
            reason: "GetPatternProvider(UIA_InvokePatternId) returned null".to_owned(),
        })?;
    let mut invoke_raw: *mut core::ffi::c_void = null_mut();
    let iid_invoke = IID_IINVOKE_PROVIDER;
    // SAFETY: `pattern_guard.raw` is a live COM object whose first slot is `IUnknownVtbl::QueryInterface`.
    let inv_qi_hr = unsafe {
        let unk_vtbl = &**(pattern_guard.raw.cast::<*const IUnknownVtbl>());
        (unk_vtbl.query_interface)(
            pattern_guard.raw,
            (&raw const iid_invoke).cast(),
            &mut invoke_raw,
        )
    };
    if inv_qi_hr < 0 || invoke_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!("QueryInterface(IInvokeProvider) failed (hr=0x{inv_qi_hr:08x})"),
        });
    }
    let invoke_guard =
        ComPtr::from_raw(invoke_raw).ok_or_else(|| FormaError::InvalidOperation {
            reason: "QueryInterface(IInvokeProvider) returned null".to_owned(),
        })?;
    // SAFETY: `invoke_guard.raw` was returned by `QueryInterface(IID_IINVOKE_PROVIDER)` so slot 3 is `IInvokeProvider::Invoke`.
    let invoke_hr = unsafe {
        let invoke_vtbl = &**(invoke_guard.raw.cast::<*const IInvokeProviderVtbl>());
        (invoke_vtbl.invoke)(invoke_guard.raw)
    };

    Ok(Win32UiaProbeResult {
        wm_getobject_nonzero: wm_token != 0,
        name,
        control_type_id,
        is_enabled,
        has_keyboard_focus,
        invoke_hr,
    })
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
    /// 滚轮(视口物理 px,垂直增量逻辑 px;保持历史极性不动)。
    Wheel {
        /// 视口 x。
        x: f32,
        /// 视口 y。
        y: f32,
        /// 垂直增量(px)。
        delta_y: f32,
    },
    /// 双轴滚轮(视口物理 px,规范符号 `+dx` 向右、`+dy` 向下)。
    Wheel2D {
        /// 视口 x。
        x: f32,
        /// 视口 y。
        y: f32,
        /// 水平增量(px)。
        delta_x: f32,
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
    SemanticAction {
        /// 目标打包节点 ID。
        node_id: u64,
        /// 动作。
        action: AxAction,
    },
    /// OLE `IDropTarget` 跨应用拖放事件。
    DragDrop {
        /// 规范化拖放事件。
        event: DragDropEvent,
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
    window_cursors: BTreeMap<isize, forma_kernel::CursorIcon>,
    default_ime_cursor_rect: Option<ImeCursorRect>,
    drop_registered: BTreeMap<isize, bool>,
    ole_guard: Option<OleInitGuard>,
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
            window_cursors: BTreeMap::new(),
            default_ime_cursor_rect: None,
            drop_registered: BTreeMap::new(),
            ole_guard: None,
        })
    };
}

struct OleInitGuard {
    should_uninit: bool,
}

impl OleInitGuard {
    fn ensure_on_thread() -> bool {
        UI.with(|ui| {
            let mut state = ui.borrow_mut();
            if let Some(ref g) = state.ole_guard {
                return g.should_uninit;
            }
            // SAFETY: initializes STA OLE apartment on the UI thread; skipped on RPC_E_CHANGED_MODE.
            let hr = unsafe { OleInitialize(null()) };
            if hr == S_OK || hr == S_FALSE {
                state.ole_guard = Some(Self {
                    should_uninit: true,
                });
                true
            } else if hr == RPC_E_CHANGED_MODE {
                state.ole_guard = Some(Self {
                    should_uninit: false,
                });
                false
            } else {
                false
            }
        })
    }
}

impl Drop for OleInitGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: matched with a prior `OleInitialize` returning `S_OK` or `S_FALSE`.
            unsafe { OleUninitialize() };
        }
    }
}

/// Scoped COM apartment guard calling `CoUninitialize` strictly on `S_OK`/`S_FALSE` (never `RPC_E_CHANGED_MODE`).
struct CoInitGuard {
    should_uninit: bool,
}

impl CoInitGuard {
    fn new_sta() -> Result<Self, FormaError> {
        // SAFETY: initializes STA COM apartment on the calling thread; `CoUninitialize` is gated
        // by `should_balance_com_init(hr)` so `RPC_E_CHANGED_MODE` never uninitializes another owner.
        let hr = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        if hr == RPC_E_CHANGED_MODE || should_balance_com_init(hr) {
            return Ok(Self {
                should_uninit: should_balance_com_init(hr),
            });
        }
        Err(FormaError::InvalidOperation {
            reason: format!("CoInitializeEx(COINIT_APARTMENTTHREADED) failed (hr=0x{hr:08x})"),
        })
    }
}

impl Drop for CoInitGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: matched with a prior `CoInitializeEx` returning `S_OK` or `S_FALSE`.
            unsafe { CoUninitialize() };
        }
    }
}

struct StgMediumGuard(STGMEDIUM);

impl Drop for StgMediumGuard {
    fn drop(&mut self) {
        // SAFETY: constructed immediately after a successful `IDataObject::GetData` call.
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

const IID_IDROPTARGET: GUID = GUID::from_u128(0x0000_0122_0000_0000_C000_0000_0000_0046);

#[repr(C)]
struct IDataObjectVtbl {
    query_interface: unsafe extern "system" fn(
        *mut IDataObjectRaw,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut IDataObjectRaw) -> u32,
    release: unsafe extern "system" fn(*mut IDataObjectRaw) -> u32,
    get_data:
        unsafe extern "system" fn(*mut IDataObjectRaw, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
}

#[repr(C)]
struct IDataObjectRaw {
    vtbl: *const IDataObjectVtbl,
}

#[repr(C)]
struct IDropTargetVtbl {
    query_interface: unsafe extern "system" fn(
        *mut DropTargetObj,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut DropTargetObj) -> u32,
    release: unsafe extern "system" fn(*mut DropTargetObj) -> u32,
    drag_enter: unsafe extern "system" fn(
        *mut DropTargetObj,
        *mut IDataObjectRaw,
        u32,
        POINTL,
        *mut u32,
    ) -> HRESULT,
    drag_over: unsafe extern "system" fn(*mut DropTargetObj, u32, POINTL, *mut u32) -> HRESULT,
    drag_leave: unsafe extern "system" fn(*mut DropTargetObj) -> HRESULT,
    drop: unsafe extern "system" fn(
        *mut DropTargetObj,
        *mut IDataObjectRaw,
        u32,
        POINTL,
        *mut u32,
    ) -> HRESULT,
}

#[repr(C)]
struct DropTargetObj {
    vtbl: *const IDropTargetVtbl,
    refs: AtomicU32,
    hwnd: isize,
    window_id: u64,
}

static DROP_TARGET_VTBL: IDropTargetVtbl = IDropTargetVtbl {
    query_interface: dt_query_interface,
    add_ref: dt_add_ref,
    release: dt_release,
    drag_enter: dt_drag_enter,
    drag_over: dt_drag_over,
    drag_leave: dt_drag_leave,
    drop: dt_drop,
};

unsafe extern "system" fn dt_query_interface(
    this: *mut DropTargetObj,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` is non-null and writable per COM contract.
    unsafe { *ppv = null_mut() };
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    // SAFETY: `riid` is verified non-null; `GUID` is `#[repr(C)] Copy`.
    let iid = unsafe { *riid };
    if guid_eq(&iid, &IID_IUNKNOWN) || guid_eq(&iid, &IID_IDROPTARGET) {
        unsafe {
            *ppv = this.cast();
            let _ = dt_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn dt_add_ref(this: *mut DropTargetObj) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: `this` is a valid heap-allocated `DropTargetObj` while refcount > 0.
    unsafe { (*this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn dt_release(this: *mut DropTargetObj) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: `this` was allocated via `Box::into_raw`; free exactly once when count hits 0.
    let prev = unsafe { (*this).refs.fetch_sub(1, Ordering::Release) };
    if prev == 1 {
        fence(Ordering::Acquire);
        unsafe {
            drop(Box::from_raw(this));
        }
        0
    } else {
        prev - 1
    }
}

fn screen_point_to_logical(hwnd: isize, pt: POINTL) -> (f32, f32) {
    let mut client = POINT { x: pt.x, y: pt.y };
    // SAFETY: `client` is a valid stack `POINT`; `hwnd` is a live window handle.
    unsafe {
        let _ = ScreenToClient(hwnd as HWND, &mut client);
        let raw_dpi = GetDpiForWindow(hwnd as HWND);
        let dpi = if raw_dpi > 0 { raw_dpi } else { DEFAULT_DPI };
        let scale = f32::from(dpi as u16) / f32::from(DEFAULT_DPI as u16);
        let eff = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        (client.x as f32 / eff, client.y as f32 / eff)
    }
}

fn read_hglobal_bytes(handle: *mut core::ffi::c_void, max_bytes: usize) -> Option<Vec<u8>> {
    if handle.is_null() {
        return None;
    }
    // SAFETY: `GlobalSize` and `GlobalLock` operate on the caller's live HGLOBAL; RAII unlocks.
    unsafe {
        let size = GlobalSize(handle);
        if size == 0 || size > max_bytes {
            return None;
        }
        let ptr = GlobalLock(handle).cast::<u8>();
        if ptr.is_null() {
            return None;
        }
        let _lock = GlobalLockGuard { handle };
        let mut out = vec![0u8; size];
        core::ptr::copy_nonoverlapping(ptr, out.as_mut_ptr(), size);
        Some(out)
    }
}

fn read_hdrop_uris(handle: *mut core::ffi::c_void) -> Vec<String> {
    if handle.is_null() {
        return Vec::new();
    }
    // SAFETY: `handle` is a live `CF_HDROP` `HGLOBAL`; `DragQueryFileW` copies into bounded stack/vec buffers.
    unsafe {
        let count = DragQueryFileW(handle as HDROP, u32::MAX, null_mut(), 0);
        let capped = (count as usize).min(MAX_CLIPBOARD_FILE_URIS);
        let mut out = Vec::with_capacity(capped);
        for idx in 0..capped {
            let needed = DragQueryFileW(handle as HDROP, idx as u32, null_mut(), 0);
            if needed == 0 || needed as usize > MAX_CLIPBOARD_URI_BYTES {
                continue;
            }
            let mut buf = vec![0u16; needed as usize + 1];
            let written = DragQueryFileW(
                handle as HDROP,
                idx as u32,
                buf.as_mut_ptr(),
                buf.len() as u32,
            );
            if written > 0 {
                let path = String::from_utf16_lossy(&buf[..written as usize]);
                let uri = crate::common::clipboard_codec::path_to_file_uri(&path);
                if uri.len() <= MAX_CLIPBOARD_URI_BYTES && !uri.chars().any(char::is_control) {
                    out.push(uri);
                }
            }
        }
        out
    }
}

// SAFETY: caller passes a valid COM `IDataObject*` (or null, which returns `None`).
unsafe fn query_data_object_hglobal(
    data_obj: *mut IDataObjectRaw,
    cf: u16,
) -> Option<StgMediumGuard> {
    if data_obj.is_null() {
        return None;
    }
    // SAFETY: caller verified `data_obj` is non-null COM `IDataObject*` with standard vtable slot 3.
    unsafe {
        let vtbl = (*data_obj).vtbl;
        if vtbl.is_null() {
            return None;
        }
        let fmt = FORMATETC {
            cfFormat: cf,
            ptd: null_mut(),
            dwAspect: DVASPECT_CONTENT,
            lindex: -1,
            tymed: TYMED_HGLOBAL as u32,
        };
        let mut medium: STGMEDIUM = core::mem::zeroed();
        let hr = ((*vtbl).get_data)(data_obj, &fmt, &mut medium);
        if hr < 0 {
            return None;
        }
        // Wrap immediately on S_OK/hr >= 0 so non-TYMED_HGLOBAL mediums are still released.
        let guard = StgMediumGuard(medium);
        if guard.0.tymed != TYMED_HGLOBAL as u32 {
            return None;
        }
        Some(guard)
    }
}

fn read_data_object_payload(data_obj: *mut IDataObjectRaw) -> ClipboardPayload {
    let mut payload = ClipboardPayload::default();
    if data_obj.is_null() {
        return payload;
    }
    // SAFETY: each `StgMediumGuard` releases its medium before returning.
    unsafe {
        if let Some(med) = query_data_object_hglobal(data_obj, CF_UNICODETEXT as u16)
            && let Some(bytes) =
                read_hglobal_bytes(med.0.u.hGlobal, MAX_CLIPBOARD_BYTES.saturating_mul(2) + 2)
        {
            let mut units = Vec::with_capacity(bytes.len() / 2);
            for chunk in bytes.as_chunks::<2>().0 {
                let u = u16::from_le_bytes(*chunk);
                if u == 0 {
                    break;
                }
                units.push(u);
            }
            payload.plain_text = crate::win32::decode::decode_clipboard_utf16_units(&units);
        }
        let cf_html = register_html_format();
        if cf_html != 0
            && let Some(med) = query_data_object_hglobal(data_obj, cf_html as u16)
            && let Some(bytes) = read_hglobal_bytes(med.0.u.hGlobal, MAX_CLIPBOARD_HTML_WIRE_BYTES)
            && let Ok(html) = crate::common::clipboard_codec::decode_cf_html(&bytes)
        {
            payload.html = Some(html);
        }
        if let Some(med) = query_data_object_hglobal(data_obj, CF_DIBV5)
            .or_else(|| query_data_object_hglobal(data_obj, CF_DIB))
            && let Some(bytes) = read_hglobal_bytes(med.0.u.hGlobal, MAX_CLIPBOARD_IMAGE_WIRE_BYTES)
            && let Ok(img) = crate::common::clipboard_codec::decode_dib(&bytes)
        {
            payload.image_rgba = Some(img);
        }
        if let Some(med) = query_data_object_hglobal(data_obj, CF_HDROP) {
            payload.file_uris = read_hdrop_uris(med.0.u.hGlobal);
        }
    }
    payload
}

unsafe extern "system" fn dt_drag_enter(
    this: *mut DropTargetObj,
    data_obj: *mut IDataObjectRaw,
    _grf_key_state: u32,
    pt: POINTL,
    pdw_effect: *mut u32,
) -> HRESULT {
    if pdw_effect.is_null() {
        return E_POINTER;
    }
    if this.is_null() {
        return E_FAIL;
    }
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `this` is valid for the duration of this COM call.
        let (hwnd, win_id) = unsafe { ((*this).hwnd, (*this).window_id) };
        let payload = read_data_object_payload(data_obj);
        let (x, y) = screen_point_to_logical(hwnd, pt);
        let items = if !payload.file_uris.is_empty() {
            payload.file_uris
        } else {
            let mut m = Vec::new();
            if payload.plain_text.is_some() {
                m.push("text/plain".to_owned());
            }
            if payload.html.is_some() {
                m.push("text/html".to_owned());
            }
            if payload.image_rgba.is_some() {
                m.push("image/bmp".to_owned());
            }
            m
        };
        push(
            win_id,
            RawKind::DragDrop {
                event: DragDropEvent::Enter(items, x, y),
            },
        );
        // SAFETY: `pdw_effect` checked non-null above.
        unsafe { *pdw_effect = DROPEFFECT_COPY };
    }));
    if res.is_ok() { S_OK } else { E_FAIL }
}

unsafe extern "system" fn dt_drag_over(
    this: *mut DropTargetObj,
    _grf_key_state: u32,
    pt: POINTL,
    pdw_effect: *mut u32,
) -> HRESULT {
    if pdw_effect.is_null() {
        return E_POINTER;
    }
    if this.is_null() {
        return E_FAIL;
    }
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `this` is valid for the duration of this COM call.
        let (hwnd, win_id) = unsafe { ((*this).hwnd, (*this).window_id) };
        let (x, y) = screen_point_to_logical(hwnd, pt);
        push(
            win_id,
            RawKind::DragDrop {
                event: DragDropEvent::Over(x, y),
            },
        );
        // SAFETY: `pdw_effect` checked non-null above.
        unsafe { *pdw_effect = DROPEFFECT_COPY };
    }));
    if res.is_ok() { S_OK } else { E_FAIL }
}

unsafe extern "system" fn dt_drag_leave(this: *mut DropTargetObj) -> HRESULT {
    if this.is_null() {
        return E_FAIL;
    }
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `this` is valid for the duration of this COM call.
        let win_id = unsafe { (*this).window_id };
        push(
            win_id,
            RawKind::DragDrop {
                event: DragDropEvent::Leave,
            },
        );
    }));
    if res.is_ok() { S_OK } else { E_FAIL }
}

unsafe extern "system" fn dt_drop(
    this: *mut DropTargetObj,
    data_obj: *mut IDataObjectRaw,
    _grf_key_state: u32,
    pt: POINTL,
    pdw_effect: *mut u32,
) -> HRESULT {
    if pdw_effect.is_null() {
        return E_POINTER;
    }
    if this.is_null() {
        return E_FAIL;
    }
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `this` is valid for the duration of this COM call.
        let (hwnd, win_id) = unsafe { ((*this).hwnd, (*this).window_id) };
        let payload = read_data_object_payload(data_obj);
        let (x, y) = screen_point_to_logical(hwnd, pt);
        if !payload.is_empty() && payload.validate().is_ok() {
            push(
                win_id,
                RawKind::DragDrop {
                    event: DragDropEvent::Drop(payload, x, y),
                },
            );
            // SAFETY: `pdw_effect` checked non-null above.
            unsafe { *pdw_effect = DROPEFFECT_COPY };
        } else {
            push(
                win_id,
                RawKind::DragDrop {
                    event: DragDropEvent::Leave,
                },
            );
            // SAFETY: `pdw_effect` was checked non-null on entry to `dt_drop` and points to
            // writable COM out-storage for this synchronous call.
            unsafe { *pdw_effect = 0 };
        }
    }));
    if res.is_ok() { S_OK } else { E_FAIL }
}

fn register_html_format() -> u32 {
    static CF_HTML: OnceLock<u32> = OnceLock::new();
    *CF_HTML.get_or_init(|| {
        let name = wide("HTML Format");
        // SAFETY: `name` is NUL-terminated UTF-16.
        unsafe { RegisterClipboardFormatW(name.as_ptr()) }
    })
}

fn register_drop_target(hwnd: isize, window_id: u64) {
    if !OleInitGuard::ensure_on_thread() {
        return;
    }
    let raw = Box::into_raw(Box::new(DropTargetObj {
        vtbl: &DROP_TARGET_VTBL,
        refs: AtomicU32::new(1),
        hwnd,
        window_id,
    }));
    // SAFETY: `OleInitialize` succeeded on this thread; `raw` implements COM `IDropTarget`.
    let hr = unsafe { RegisterDragDrop(hwnd as HWND, raw.cast()) };
    // Balance our initial refcount (Windows retains its own ref on S_OK).
    unsafe {
        let _ = dt_release(raw);
    }
    if hr == S_OK {
        UI.with(|ui| {
            ui.borrow_mut().drop_registered.insert(hwnd, true);
        });
    }
}

fn revoke_drop_target_idempotent(hwnd: isize) {
    let was_registered = UI.with(|ui| {
        ui.borrow_mut()
            .drop_registered
            .remove(&hwnd)
            .unwrap_or(false)
    });
    if was_registered {
        // SAFETY: paired with a successful `RegisterDragDrop(hwnd, _)` before `DestroyWindow`.
        unsafe {
            let _ = RevokeDragDrop(hwnd as HWND);
        }
    }
}

fn apply_cursor_icon(cursor: forma_kernel::CursorIcon) {
    let idc = match cursor {
        forma_kernel::CursorIcon::Default => IDC_ARROW,
        forma_kernel::CursorIcon::Pointer
        | forma_kernel::CursorIcon::Grab
        | forma_kernel::CursorIcon::Grabbing => IDC_HAND,
        forma_kernel::CursorIcon::Text => IDC_IBEAM,
        forma_kernel::CursorIcon::Move => IDC_SIZEALL,
        forma_kernel::CursorIcon::NotAllowed => IDC_NO,
        forma_kernel::CursorIcon::ResizeHorizontal => IDC_SIZEWE,
        forma_kernel::CursorIcon::ResizeVertical => IDC_SIZENS,
    };
    // SAFETY: `LoadCursorW(null, IDC_*)` loads a documented system cursor resource;
    // `SetCursor` accepts either a valid system `HCURSOR` or null.
    unsafe {
        let hcursor = LoadCursorW(null_mut(), idc);
        if !hcursor.is_null() {
            let _ = SetCursor(hcursor);
        }
    }
}

pub(crate) fn set_window_cursor(hwnd: isize, cursor: forma_kernel::CursorIcon) {
    UI.with(|ui| {
        ui.borrow_mut().window_cursors.insert(hwnd, cursor);
    });
    apply_cursor_icon(cursor);
}

fn wide(text: &str) -> Vec<u16> {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    units
}

fn push(id: u64, kind: RawKind) {
    UI.with(|ui| ui.borrow_mut().queue.push_back(RawEvent { id, kind }));
}

#[derive(Clone)]
struct WindowChromeCache {
    spec: forma_kernel::WindowChromeSpec,
    interactive_rects: Vec<forma_kernel::Rect>,
}

/// Owned custom `HICON` created via `CreateIconFromResourceEx` (never wraps stock `IDI_*` icons).
struct OwnedIconHandle(HICON);

impl Drop for OwnedIconHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a custom icon handle returned by `CreateIconFromResourceEx`.
            unsafe {
                let _ = DestroyIcon(self.0);
            }
            self.0 = null_mut();
        }
    }
}

/// Owned Win32 `HACCEL` table freed via `DestroyAcceleratorTable`.
struct AccelTableHandle(HACCEL);

impl Drop for AccelTableHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was created by `CreateAcceleratorTableW` and is owned solely here.
            unsafe {
                let _ = DestroyAcceleratorTable(self.0);
            }
            self.0 = null_mut();
        }
    }
}

thread_local! {
    // Isolated from `UI` RefCell so SetWindowPos(SWP_FRAMECHANGED) re-entering WM_NCCALCSIZE never panics.
    static CHROME_STATE: RefCell<BTreeMap<isize, WindowChromeCache>> = const { RefCell::new(BTreeMap::new()) };
    static HOTKEY_EVENTS: RefCell<VecDeque<i32>> = const { RefCell::new(VecDeque::new()) };
    // Isolated from `UI` RefCell so TrackPopupMenuEx's modal loop never causes RefCell re-entrancy panic.
    static TRAY_MENUS: RefCell<BTreeMap<(isize, u32), Vec<Win32TrayMenuItem>>> = const { RefCell::new(BTreeMap::new()) };
    static TRAY_ICONS: RefCell<BTreeMap<(isize, u32), OwnedIconHandle>> = const { RefCell::new(BTreeMap::new()) };
    static TRAY_ACCELS: RefCell<BTreeMap<(isize, u32), AccelTableHandle>> = const { RefCell::new(BTreeMap::new()) };
    static TRAY_ACCEL_GENS: RefCell<BTreeMap<(isize, u32), u64>> = const { RefCell::new(BTreeMap::new()) };
    static NEXT_TRAY_ACCEL_GEN: Cell<u64> = const { Cell::new(1) };
    static TRAY_VERSIONS: RefCell<BTreeMap<(isize, u32), bool>> = const { RefCell::new(BTreeMap::new()) };
    static TRAY_EVENTS: RefCell<VecDeque<Win32TrayEvent>> = const { RefCell::new(VecDeque::new()) };
}

fn bump_tray_accel_gen(key: (isize, u32)) {
    let next_gen = NEXT_TRAY_ACCEL_GEN.with(|c| {
        let next = c.get().wrapping_add(1).max(1);
        c.set(next);
        next
    });
    TRAY_ACCEL_GENS.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            map.insert(key, next_gen);
        }
    });
}

const WM_FORMA_TRAY: u32 = WM_APP + 0x41;

// ---------------------------------------------------------------------------
// Minimal RAII COM helpers (`IUnknown::Release` reuses Wave 44 `IUnknownVtbl` + `ComPtr`)
// ---------------------------------------------------------------------------

// SAFETY: caller transfers one owned COM interface reference whose first vtable slot is `IUnknownVtbl` (null ignored).
unsafe fn release_com_raw(ptr: *mut core::ffi::c_void) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: caller transfers one owned COM interface reference whose first vtable slot is `IUnknownVtbl`.
    unsafe {
        let vtbl = *(ptr.cast::<*const IUnknownVtbl>());
        let _ = ((*vtbl).release)(ptr);
    }
}

/// Mirrors `COMDLG_FILTERSPEC` (`shtypes.h`) so `Cargo.toml` stays untouched (`Win32_UI_Shell_Common`).
#[repr(C)]
struct ComdlgFilterSpec {
    psz_name: PCWSTR,
    psz_spec: PCWSTR,
}

struct CoTaskMemGuard(*mut u16);

impl Drop for CoTaskMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: pointer was returned by a COM method requiring `CoTaskMemFree`.
            unsafe {
                CoTaskMemFree(self.0.cast());
            }
            self.0 = null_mut();
        }
    }
}

// ---------------------------------------------------------------------------
// IFileSaveDialog COM bridge (replaces `GetSaveFileNameW`)
// ---------------------------------------------------------------------------

const CLSID_FILE_OPEN_DIALOG: GUID = GUID::from_u128(0xdc1c_5a9c_e88a_4dde_a5a1_60f8_2a20_aef7);
const IID_IFILE_OPEN_DIALOG: GUID = GUID::from_u128(0xd57c_7288_d4ad_4768_be02_9d96_9532_d960);
const CLSID_FILE_SAVE_DIALOG: GUID = GUID::from_u128(0xc0b4_e2f3_ba21_4773_8dba_335e_c946_eb8b);
const IID_IFILE_SAVE_DIALOG: GUID = GUID::from_u128(0x84bc_cd23_5fde_4cdb_aea4_af64_b83d_78ab);
const IID_ISHELL_ITEM: GUID = GUID::from_u128(0x4382_6d1e_e718_42ee_bc55_a1e2_61c3_7bfe);

/// `IFileOpenDialog` COM vtable (`IFileDialog` slots 0..=26 + `GetResults`/`GetSelectedItems` 27..=28).
#[repr(C)]
struct IFileOpenDialogVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    show: unsafe extern "system" fn(*mut core::ffi::c_void, HWND) -> HRESULT,
    set_file_types:
        unsafe extern "system" fn(*mut core::ffi::c_void, u32, *const ComdlgFilterSpec) -> HRESULT,
    set_file_type_index: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
    get_file_type_index: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> HRESULT,
    advise: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *mut u32,
    ) -> HRESULT,
    unadvise: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
    set_options: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
    get_options: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> HRESULT,
    set_default_folder:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    set_folder:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    get_folder:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    get_current_selection:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    set_file_name: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    get_file_name: unsafe extern "system" fn(*mut core::ffi::c_void, *mut PWSTR) -> HRESULT,
    set_title: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    set_ok_button_label: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    set_file_name_label: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    get_result:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    add_place:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void, i32) -> HRESULT,
    set_default_extension: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    close: unsafe extern "system" fn(*mut core::ffi::c_void, HRESULT) -> HRESULT,
    set_client_guid: unsafe extern "system" fn(*mut core::ffi::c_void, *const GUID) -> HRESULT,
    clear_client_data: unsafe extern "system" fn(*mut core::ffi::c_void) -> HRESULT,
    set_filter:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    get_results:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    get_selected_items:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
}

/// `IShellItemArray` COM vtable (`IUnknown` slots 0..=2 + slots 3..=9).
#[repr(C)]
struct IShellItemArrayVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    bind_to_handler: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *const GUID,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    get_property_store: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    get_property_description_list: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    get_attributes:
        unsafe extern "system" fn(*mut core::ffi::c_void, i32, u32, *mut u32) -> HRESULT,
    get_count: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> HRESULT,
    get_item_at: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    enum_items:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
}

const _: () = {
    let ptr_sz = core::mem::size_of::<*const core::ffi::c_void>();
    assert!(core::mem::size_of::<IFileOpenDialogVtbl>() == 29 * ptr_sz);
    assert!(core::mem::size_of::<IShellItemArrayVtbl>() == 10 * ptr_sz);
};

#[repr(C)]
struct IFileSaveDialogVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    show: unsafe extern "system" fn(*mut core::ffi::c_void, HWND) -> HRESULT,
    set_file_types:
        unsafe extern "system" fn(*mut core::ffi::c_void, u32, *const ComdlgFilterSpec) -> HRESULT,
    set_file_type_index: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
    get_file_type_index: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> HRESULT,
    advise: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *mut u32,
    ) -> HRESULT,
    unadvise: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
    set_options: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
    get_options: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> HRESULT,
    set_default_folder:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    set_folder:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    get_folder:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    get_current_selection:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    set_file_name: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    get_file_name: unsafe extern "system" fn(*mut core::ffi::c_void, *mut PWSTR) -> HRESULT,
    set_title: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    set_ok_button_label: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    set_file_name_label: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    get_result:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    add_place:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void, i32) -> HRESULT,
    set_default_extension: unsafe extern "system" fn(*mut core::ffi::c_void, PCWSTR) -> HRESULT,
    close: unsafe extern "system" fn(*mut core::ffi::c_void, HRESULT) -> HRESULT,
    set_client_guid: unsafe extern "system" fn(*mut core::ffi::c_void, *const GUID) -> HRESULT,
    clear_client_data: unsafe extern "system" fn(*mut core::ffi::c_void) -> HRESULT,
    set_filter:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    set_save_as_item:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    set_properties:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    set_collected_properties:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void, BOOL) -> HRESULT,
    get_properties:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    apply_properties: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        HWND,
        *mut core::ffi::c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct IShellItemVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    bind_to_handler: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *const GUID,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    get_parent:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    get_display_name: unsafe extern "system" fn(*mut core::ffi::c_void, i32, *mut PWSTR) -> HRESULT,
    get_attributes: unsafe extern "system" fn(*mut core::ffi::c_void, u32, *mut u32) -> HRESULT,
    compare: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        u32,
        *mut i32,
    ) -> HRESULT,
}

// ---------------------------------------------------------------------------
// Dynamic `combase.dll` loader for WinRT Toast notifications (zero `libcombase.a` link)
// ---------------------------------------------------------------------------

const IID_ITOAST_NOTIFICATION_MANAGER_STATICS: GUID =
    GUID::from_u128(0x50ac_103f_d235_4598_bbef_98fe_4d1a_3ad4);
const IID_ITOAST_NOTIFICATION_FACTORY: GUID =
    GUID::from_u128(0x0412_4b20_82c6_4229_b109_fd9e_d466_2b53);
const IID_IXML_DOCUMENT_IO: GUID = GUID::from_u128(0x6cd0_e74e_ee65_4489_9ebf_ca43_e87b_a637);

type HString = *mut core::ffi::c_void;
type RoInitializeFn = unsafe extern "system" fn(i32) -> HRESULT;
type RoUninitializeFn = unsafe extern "system" fn();
type RoGetActivationFactoryFn =
    unsafe extern "system" fn(HString, *const GUID, *mut *mut core::ffi::c_void) -> HRESULT;
type RoActivateInstanceFn =
    unsafe extern "system" fn(HString, *mut *mut core::ffi::c_void) -> HRESULT;
type WindowsCreateStringFn = unsafe extern "system" fn(PCWSTR, u32, *mut HString) -> HRESULT;
type WindowsDeleteStringFn = unsafe extern "system" fn(HString) -> HRESULT;

struct CombaseFns {
    ro_initialize: RoInitializeFn,
    ro_uninitialize: RoUninitializeFn,
    ro_get_activation_factory: RoGetActivationFactoryFn,
    ro_activate_instance: RoActivateInstanceFn,
    windows_create_string: WindowsCreateStringFn,
    windows_delete_string: WindowsDeleteStringFn,
}

static COMBASE_FNS: OnceLock<Option<CombaseFns>> = OnceLock::new();

fn ensure_combase() -> Option<&'static CombaseFns> {
    COMBASE_FNS
        .get_or_init(|| {
            use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
            let name = wide_nul("combase.dll");
            // SAFETY: `name` is a NUL-terminated UTF-16 DLL name.
            let module = unsafe { LoadLibraryW(name.as_ptr()) };
            if module.is_null() {
                return None;
            }
            // SAFETY: `module` is live and all symbol names are static NUL-terminated ASCII strings.
            unsafe {
                let Some(ro_init) = GetProcAddress(module, c"RoInitialize".as_ptr().cast()) else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(ro_uninit) = GetProcAddress(module, c"RoUninitialize".as_ptr().cast())
                else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(ro_factory) =
                    GetProcAddress(module, c"RoGetActivationFactory".as_ptr().cast())
                else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(ro_activate) =
                    GetProcAddress(module, c"RoActivateInstance".as_ptr().cast())
                else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(win_create) =
                    GetProcAddress(module, c"WindowsCreateString".as_ptr().cast())
                else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                let Some(win_delete) =
                    GetProcAddress(module, c"WindowsDeleteString".as_ptr().cast())
                else {
                    let _ = FreeLibrary(module);
                    return None;
                };
                // Keep `combase.dll` loaded for process lifetime so function pointers stay valid.
                Some(CombaseFns {
                    ro_initialize: core::mem::transmute::<_, RoInitializeFn>(ro_init),
                    ro_uninitialize: core::mem::transmute::<_, RoUninitializeFn>(ro_uninit),
                    ro_get_activation_factory: core::mem::transmute::<_, RoGetActivationFactoryFn>(
                        ro_factory,
                    ),
                    ro_activate_instance: core::mem::transmute::<_, RoActivateInstanceFn>(
                        ro_activate,
                    ),
                    windows_create_string: core::mem::transmute::<_, WindowsCreateStringFn>(
                        win_create,
                    ),
                    windows_delete_string: core::mem::transmute::<_, WindowsDeleteStringFn>(
                        win_delete,
                    ),
                })
            }
        })
        .as_ref()
}

struct RoInitGuard {
    active: bool,
    uninit_fn: RoUninitializeFn,
}

impl RoInitGuard {
    fn new(active: bool, uninit_fn: RoUninitializeFn) -> Self {
        Self { active, uninit_fn }
    }
}

impl Drop for RoInitGuard {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: `self.active` is true iff `RoInitialize(0)` returned `S_OK` or
            // `S_FALSE` on this thread; `self.uninit_fn` resides in permanently loaded
            // `combase.dll`, and LIFO drop order releases all COM/HSTRING locals declared
            // after `_ro_guard` before `RoUninitialize` runs.
            unsafe { (self.uninit_fn)() };
            self.active = false;
        }
    }
}

struct HStringGuard {
    handle: HString,
    delete_fn: WindowsDeleteStringFn,
}

impl HStringGuard {
    fn new(fns: &CombaseFns, text: &str) -> Result<Self, FormaError> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let Ok(len) = u32::try_from(units.len()) else {
            return Err(FormaError::InvalidOperation {
                reason: "HSTRING length overflow".to_owned(),
            });
        };
        let mut handle: HString = null_mut();
        // SAFETY: `units` buffer is alive for `len` UTF-16 code units; `handle` receives ownership.
        let hr = unsafe { (fns.windows_create_string)(units.as_ptr(), len, &mut handle) };
        if hr < 0 || handle.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: format!("WindowsCreateString failed (hr=0x{:08x})", hr as u32),
            });
        }
        Ok(Self {
            handle,
            delete_fn: fns.windows_delete_string,
        })
    }
}

impl Drop for HStringGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: `handle` was allocated by `WindowsCreateString` and is owned solely by this guard.
            unsafe {
                let _ = (self.delete_fn)(self.handle);
            }
            self.handle = null_mut();
        }
    }
}

#[repr(C)]
struct IToastNotificationManagerStaticsVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    get_iids:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32, *mut *mut GUID) -> HRESULT,
    get_runtime_class_name:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut HString) -> HRESULT,
    get_trust_level: unsafe extern "system" fn(*mut core::ffi::c_void, *mut i32) -> HRESULT,
    create_toast_notifier:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    create_toast_notifier_with_id: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        HString,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    get_template_content: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        i32,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct IToastNotificationFactoryVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    get_iids:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32, *mut *mut GUID) -> HRESULT,
    get_runtime_class_name:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut HString) -> HRESULT,
    get_trust_level: unsafe extern "system" fn(*mut core::ffi::c_void, *mut i32) -> HRESULT,
    create_toast_notification: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct IToastNotifierVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    get_iids:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32, *mut *mut GUID) -> HRESULT,
    get_runtime_class_name:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut HString) -> HRESULT,
    get_trust_level: unsafe extern "system" fn(*mut core::ffi::c_void, *mut i32) -> HRESULT,
    show: unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    hide: unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    get_setting: unsafe extern "system" fn(*mut core::ffi::c_void, *mut i32) -> HRESULT,
    add_to_schedule:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    remove_from_schedule:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    get_scheduled_toast_notifications:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
}

#[repr(C)]
struct IXmlDocumentIOVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    get_iids:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32, *mut *mut GUID) -> HRESULT,
    get_runtime_class_name:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut HString) -> HRESULT,
    get_trust_level: unsafe extern "system" fn(*mut core::ffi::c_void, *mut i32) -> HRESULT,
    load_xml: unsafe extern "system" fn(*mut core::ffi::c_void, HString) -> HRESULT,
    load_xml_with_settings: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        HString,
        *mut core::ffi::c_void,
    ) -> HRESULT,
    save_to_file_async: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
}

pub(crate) fn win32_toast_available() -> bool {
    ensure_combase().is_some()
}

pub(crate) fn send_toast_notification(
    spec: &crate::shell::NotificationSpec,
) -> Result<(), FormaError> {
    let Some(fns) = ensure_combase() else {
        return Err(forma_runtime::capability_denied(
            "notifications",
            "combase.dll unavailable for WinRT Toast notifications",
        ));
    };
    // SAFETY: initializes WinRT single-threaded apartment; S_OK/S_FALSE/RPC_E_CHANGED_MODE all usable.
    let init_hr = unsafe { (fns.ro_initialize)(0) };
    if init_hr < 0 && init_hr != RPC_E_CHANGED_MODE {
        return Err(FormaError::InvalidOperation {
            reason: format!("RoInitialize failed (hr=0x{:08x})", init_hr as u32),
        });
    }
    // Declared before all HStringGuard/ComPtr locals so LIFO drop releases them before RoUninitialize.
    let _ro_guard = RoInitGuard::new(should_ro_uninitialize(init_hr), fns.ro_uninitialize);

    let xml_cls = HStringGuard::new(fns, "Windows.Data.Xml.Dom.XmlDocument")?;
    let mut xml_doc_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: activates `XmlDocument` WinRT class and transfers refcount=1 to `xml_doc`.
    let hr = unsafe { (fns.ro_activate_instance)(xml_cls.handle, &mut xml_doc_raw) };
    if hr < 0 || xml_doc_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "RoActivateInstance(XmlDocument) failed (hr=0x{:08x})",
                hr as u32
            ),
        });
    }
    let Some(xml_doc) = ComPtr::from_raw(xml_doc_raw) else {
        return Err(FormaError::InvalidOperation {
            reason: "RoActivateInstance(XmlDocument) returned null".to_owned(),
        });
    };

    let mut xml_io_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: `xml_doc` is a valid `IInspectable` COM object; queries `IXmlDocumentIO`.
    let hr = unsafe {
        let vtbl = *(xml_doc.raw.cast::<*const IUnknownVtbl>());
        ((*vtbl).query_interface)(
            xml_doc.raw,
            (&IID_IXML_DOCUMENT_IO as *const GUID).cast(),
            &mut xml_io_raw,
        )
    };
    if hr < 0 || xml_io_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "QueryInterface(IXmlDocumentIO) failed (hr=0x{:08x})",
                hr as u32
            ),
        });
    }
    let Some(xml_io) = ComPtr::from_raw(xml_io_raw) else {
        return Err(FormaError::InvalidOperation {
            reason: "QueryInterface(IXmlDocumentIO) returned null".to_owned(),
        });
    };

    let toast_xml = build_win32_toast_xml(spec);
    let xml_hstr = HStringGuard::new(fns, &toast_xml)?;
    // SAFETY: `xml_io` implements `IXmlDocumentIOVtbl`; `xml_hstr` is valid for call duration.
    let hr = unsafe {
        let vtbl = *(xml_io.raw.cast::<*const IXmlDocumentIOVtbl>());
        ((*vtbl).load_xml)(xml_io.raw, xml_hstr.handle)
    };
    if hr < 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("IXmlDocumentIO::LoadXml failed (hr=0x{:08x})", hr as u32),
        });
    }

    let factory_cls = HStringGuard::new(fns, "Windows.UI.Notifications.ToastNotification")?;
    let mut factory_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: retrieves `IToastNotificationFactory` activation factory.
    let hr = unsafe {
        (fns.ro_get_activation_factory)(
            factory_cls.handle,
            &IID_ITOAST_NOTIFICATION_FACTORY,
            &mut factory_raw,
        )
    };
    if hr < 0 || factory_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!("ToastNotificationFactory failed (hr=0x{:08x})", hr as u32),
        });
    }
    let Some(factory) = ComPtr::from_raw(factory_raw) else {
        return Err(FormaError::InvalidOperation {
            reason: "ToastNotificationFactory returned null".to_owned(),
        });
    };

    let mut toast_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: `factory` implements `IToastNotificationFactoryVtbl`; `xml_doc` is a valid `IXmlDocument`.
    let hr = unsafe {
        let vtbl = *(factory.raw.cast::<*const IToastNotificationFactoryVtbl>());
        ((*vtbl).create_toast_notification)(factory.raw, xml_doc.raw, &mut toast_raw)
    };
    if hr < 0 || toast_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!("CreateToastNotification failed (hr=0x{:08x})", hr as u32),
        });
    }
    let Some(toast) = ComPtr::from_raw(toast_raw) else {
        return Err(FormaError::InvalidOperation {
            reason: "CreateToastNotification returned null".to_owned(),
        });
    };

    let mgr_cls = HStringGuard::new(fns, "Windows.UI.Notifications.ToastNotificationManager")?;
    let mut mgr_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: retrieves `IToastNotificationManagerStatics` activation factory.
    let hr = unsafe {
        (fns.ro_get_activation_factory)(
            mgr_cls.handle,
            &IID_ITOAST_NOTIFICATION_MANAGER_STATICS,
            &mut mgr_raw,
        )
    };
    if hr < 0 || mgr_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!("ToastNotificationManager failed (hr=0x{:08x})", hr as u32),
        });
    }
    let Some(mgr) = ComPtr::from_raw(mgr_raw) else {
        return Err(FormaError::InvalidOperation {
            reason: "ToastNotificationManager returned null".to_owned(),
        });
    };

    let aumid = HStringGuard::new(fns, "FormaUI.App")?;
    let mut notifier_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: `mgr` implements `IToastNotificationManagerStaticsVtbl`.
    let hr = unsafe {
        let vtbl = *(mgr
            .raw
            .cast::<*const IToastNotificationManagerStaticsVtbl>());
        ((*vtbl).create_toast_notifier_with_id)(mgr.raw, aumid.handle, &mut notifier_raw)
    };
    if hr < 0 || notifier_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!("CreateToastNotifierWithId failed (hr=0x{:08x})", hr as u32),
        });
    }
    let Some(notifier) = ComPtr::from_raw(notifier_raw) else {
        return Err(FormaError::InvalidOperation {
            reason: "CreateToastNotifierWithId returned null".to_owned(),
        });
    };

    // SAFETY: `notifier` implements `IToastNotifierVtbl`; `toast` is a live `IToastNotification`.
    let hr = unsafe {
        let vtbl = *(notifier.raw.cast::<*const IToastNotifierVtbl>());
        ((*vtbl).show)(notifier.raw, toast.raw)
    };
    if hr < 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("IToastNotifier::Show failed (hr=0x{:08x})", hr as u32),
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// TSF IME (`ITfThreadMgr` + `ITextStoreACP` + `ITfContextOwnerCompositionSink`)
// ---------------------------------------------------------------------------

const CLSID_TF_THREAD_MGR: GUID = GUID::from_u128(0x529a_9e6b_6587_4f23_ab9e_9c7d_683e_3c50);
const IID_ITF_THREAD_MGR: GUID = GUID::from_u128(0xaa80_e801_2021_11d2_93e0_0060_b067_b86e);
const IID_ITF_SOURCE: GUID = GUID::from_u128(0x4ea4_8a35_60ae_446f_8fd6_e6a8_d824_59f7);
const IID_ITF_CONTEXT_OWNER_COMPOSITION_SINK: GUID =
    GUID::from_u128(0x5f20_aa40_b57a_4f34_96ab_3576_f377_cc79);
const IID_ITEXT_STORE_ACP: GUID = GUID::from_u128(0x2888_8fe3_c2a0_483a_a3ea_8cb1_ce51_ff3d);

const TF_POPF_ALL: u32 = 1;
const TF_INVALID_COOKIE: u32 = 0xFFFF_FFFF;
const TS_E_NOLOCK: HRESULT = 0x8004_0201u32 as i32;
const TS_E_NOLAYOUT: HRESULT = 0x8004_0206u32 as i32;
const TS_E_SYNCHRONOUS: HRESULT = 0x8004_0208u32 as i32;
const TS_LF_SYNC: u32 = 0x1;
const TS_LF_READ: u32 = 0x2;
const TS_LF_READWRITE: u32 = 0x6;
const TS_DEFAULT_SELECTION: u32 = !0u32;
const TS_AE_END: i32 = 2;
const TS_RT_PLAIN: i32 = 0;

#[repr(C)]
#[derive(Clone, Copy)]
struct TS_STATUS {
    dw_dynamic_flags: u32,
    dw_static_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TS_TEXTCHANGE {
    acp_start: i32,
    acp_old_end: i32,
    acp_new_end: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TS_SELECTIONSTYLE {
    ase: i32,
    f_interim_char: BOOL,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TS_SELECTION_ACP {
    acp_start: i32,
    acp_end: i32,
    style: TS_SELECTIONSTYLE,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TS_RUNINFO {
    u_count: u32,
    run_type: i32,
}

#[repr(C)]
struct TS_ATTRVAL {
    id_attr: GUID,
    dw_overlap_id: u32,
    var_value: VARIANT,
}

#[repr(C)]
struct ITfThreadMgrVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    activate: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> HRESULT,
    deactivate: unsafe extern "system" fn(*mut core::ffi::c_void) -> HRESULT,
    create_document_mgr:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    enum_document_mgrs:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    get_focus:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    set_focus: unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    associate_focus: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        HWND,
        *mut core::ffi::c_void,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    is_thread_focus: unsafe extern "system" fn(*mut core::ffi::c_void, *mut BOOL) -> HRESULT,
    get_function_provider: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    enum_function_providers:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    get_global_compartment:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
}

#[repr(C)]
struct ITfDocumentMgrVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    create_context: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        u32,
        *mut core::ffi::c_void,
        *mut *mut core::ffi::c_void,
        *mut u32,
    ) -> HRESULT,
    push: unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    pop: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
    get_top:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    get_base:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
    enum_contexts:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT,
}

#[repr(C)]
struct ITfSourceVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    advise_sink: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut core::ffi::c_void,
        *mut u32,
    ) -> HRESULT,
    unadvise_sink: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
}

#[repr(C)]
struct ITextStoreACPSinkVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    on_text_change:
        unsafe extern "system" fn(*mut core::ffi::c_void, u32, *const TS_TEXTCHANGE) -> HRESULT,
    on_selection_change: unsafe extern "system" fn(*mut core::ffi::c_void) -> HRESULT,
    on_layout_change: unsafe extern "system" fn(*mut core::ffi::c_void, i32, u32) -> HRESULT,
    on_status_change: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
    on_attrs_change:
        unsafe extern "system" fn(*mut core::ffi::c_void, i32, i32, u32, *const GUID) -> HRESULT,
    on_lock_granted: unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> HRESULT,
    on_start_edit_transaction: unsafe extern "system" fn(*mut core::ffi::c_void) -> HRESULT,
    on_end_edit_transaction: unsafe extern "system" fn(*mut core::ffi::c_void) -> HRESULT,
}

#[repr(C)]
struct ITextStoreACPVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    advise_sink: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut core::ffi::c_void,
        u32,
    ) -> HRESULT,
    unadvise_sink:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
    request_lock: unsafe extern "system" fn(*mut core::ffi::c_void, u32, *mut HRESULT) -> HRESULT,
    get_status: unsafe extern "system" fn(*mut core::ffi::c_void, *mut TS_STATUS) -> HRESULT,
    query_insert: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        i32,
        i32,
        u32,
        *mut i32,
        *mut i32,
    ) -> HRESULT,
    get_selection: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        u32,
        *mut TS_SELECTION_ACP,
        *mut u32,
    ) -> HRESULT,
    set_selection:
        unsafe extern "system" fn(*mut core::ffi::c_void, u32, *const TS_SELECTION_ACP) -> HRESULT,
    get_text: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        i32,
        i32,
        *mut u16,
        u32,
        *mut u32,
        *mut TS_RUNINFO,
        u32,
        *mut u32,
        *mut i32,
    ) -> HRESULT,
    set_text: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        i32,
        i32,
        PCWSTR,
        u32,
        *mut TS_TEXTCHANGE,
    ) -> HRESULT,
    get_formatted_text: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        i32,
        i32,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    get_embedded: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        i32,
        *const GUID,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    query_insert_embedded: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *const FORMATETC,
        *mut BOOL,
    ) -> HRESULT,
    insert_embedded: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        i32,
        i32,
        *mut core::ffi::c_void,
        *mut TS_TEXTCHANGE,
    ) -> HRESULT,
    insert_text_at_selection: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        PCWSTR,
        u32,
        *mut i32,
        *mut i32,
        *mut TS_TEXTCHANGE,
    ) -> HRESULT,
    insert_embedded_at_selection: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        *mut core::ffi::c_void,
        *mut i32,
        *mut i32,
        *mut TS_TEXTCHANGE,
    ) -> HRESULT,
    request_supported_attrs:
        unsafe extern "system" fn(*mut core::ffi::c_void, u32, u32, *const GUID) -> HRESULT,
    request_attrs_at_position:
        unsafe extern "system" fn(*mut core::ffi::c_void, i32, u32, *const GUID, u32) -> HRESULT,
    request_attrs_transitioning_at_position:
        unsafe extern "system" fn(*mut core::ffi::c_void, i32, u32, *const GUID, u32) -> HRESULT,
    find_next_attr_transition: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        i32,
        i32,
        u32,
        *const GUID,
        u32,
        *mut i32,
        *mut BOOL,
        *mut i32,
    ) -> HRESULT,
    retrieve_requested_attrs: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        *mut TS_ATTRVAL,
        *mut u32,
    ) -> HRESULT,
    get_end_acp: unsafe extern "system" fn(*mut core::ffi::c_void, *mut i32) -> HRESULT,
    get_active_view: unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> HRESULT,
    get_acp_from_point: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        *const POINT,
        u32,
        *mut i32,
    ) -> HRESULT,
    get_text_ext: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        u32,
        i32,
        i32,
        *mut RECT,
        *mut BOOL,
    ) -> HRESULT,
    get_screen_ext: unsafe extern "system" fn(*mut core::ffi::c_void, u32, *mut RECT) -> HRESULT,
    get_wnd: unsafe extern "system" fn(*mut core::ffi::c_void, u32, *mut HWND) -> HRESULT,
}

#[repr(C)]
struct ITfContextOwnerCompositionSinkVtbl {
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    on_start_composition: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *mut BOOL,
    ) -> HRESULT,
    on_update_composition: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
        *mut core::ffi::c_void,
    ) -> HRESULT,
    on_end_composition:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT,
}

#[repr(C)]
struct FormaTextStore {
    lp_text_store_vtbl: *const ITextStoreACPVtbl,
    lp_comp_sink_vtbl: *const ITfContextOwnerCompositionSinkVtbl,
    ref_count: AtomicU32,
    hwnd: isize,
    window_id: u64,
    tracker: RefCell<TsfCompositionTracker>,
    sink: RefCell<Option<*mut core::ffi::c_void>>,
    lock_held: Cell<bool>,
}

static TEXT_STORE_VTBL: ITextStoreACPVtbl = ITextStoreACPVtbl {
    query_interface: ts_query_interface,
    add_ref: ts_add_ref,
    release: ts_release,
    advise_sink: ts_advise_sink,
    unadvise_sink: ts_unadvise_sink,
    request_lock: ts_request_lock,
    get_status: ts_get_status,
    query_insert: ts_query_insert,
    get_selection: ts_get_selection,
    set_selection: ts_set_selection,
    get_text: ts_get_text,
    set_text: ts_set_text,
    get_formatted_text: ts_stub_not_impl_3,
    get_embedded: ts_stub_not_impl_4,
    query_insert_embedded: ts_query_insert_embedded,
    insert_embedded: ts_insert_embedded,
    insert_text_at_selection: ts_insert_text_at_selection,
    insert_embedded_at_selection: ts_insert_embedded_at_selection,
    request_supported_attrs: ts_request_supported_attrs,
    request_attrs_at_position: ts_request_attrs_at_pos,
    request_attrs_transitioning_at_position: ts_request_attrs_at_pos,
    find_next_attr_transition: ts_find_next_attr_transition,
    retrieve_requested_attrs: ts_retrieve_requested_attrs,
    get_end_acp: ts_get_end_acp,
    get_active_view: ts_get_active_view,
    get_acp_from_point: ts_get_acp_from_point,
    get_text_ext: ts_get_text_ext,
    get_screen_ext: ts_get_screen_ext,
    get_wnd: ts_get_wnd,
};

static COMP_SINK_VTBL: ITfContextOwnerCompositionSinkVtbl = ITfContextOwnerCompositionSinkVtbl {
    query_interface: comp_sink_query_interface,
    add_ref: comp_sink_add_ref,
    release: comp_sink_release,
    on_start_composition: comp_sink_on_start,
    on_update_composition: comp_sink_on_update,
    on_end_composition: comp_sink_on_end,
};

/// Adjust a secondary `ITfContextOwnerCompositionSink*` back to the primary `FormaTextStore*`.
// SAFETY: caller guarantees `this` points to the `lp_comp_sink_vtbl` field of a live `FormaTextStore`.
unsafe fn text_store_from_comp_sink(this: *mut core::ffi::c_void) -> *mut FormaTextStore {
    let offset = core::mem::offset_of!(FormaTextStore, lp_comp_sink_vtbl);
    // SAFETY: caller guarantees `this` points to the `lp_comp_sink_vtbl` field of a live `FormaTextStore`.
    unsafe { this.cast::<u8>().sub(offset).cast::<FormaTextStore>() }
}

fn emit_tsf_transition(window_id: u64, transition: Option<TsfImeTransition>) {
    match transition {
        Some(TsfImeTransition::Start) => push(window_id, RawKind::ImeStart),
        Some(TsfImeTransition::Preedit(text)) => push(window_id, RawKind::ImePreedit { text }),
        Some(TsfImeTransition::Commit(text)) => push(window_id, RawKind::ImeCommit { text }),
        Some(TsfImeTransition::Cancel) => push(window_id, RawKind::ImeEnd),
        None => {}
    }
}

fn release_retained_sink(store: &FormaTextStore) {
    if let Ok(mut slot) = store.sink.try_borrow_mut()
        && let Some(raw) = slot.take()
    {
        // SAFETY: `raw` is an owned `ITextStoreACPSink` reference retained by `ts_advise_sink`.
        unsafe {
            release_com_raw(raw);
        }
    }
}

unsafe extern "system" fn ts_query_interface(
    this: *mut core::ffi::c_void,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` checked non-null.
    unsafe {
        *ppv = null_mut();
    }
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live primary `FormaTextStore*` and `riid` is valid.
        let store = this.cast::<FormaTextStore>();
        // SAFETY: `riid` checked non-null.
        let target = unsafe { &*riid };
        // COM identity rule: `IID_IUNKNOWN` always returns the primary `FormaTextStore*`.
        if guid_eq(target, &IID_IUNKNOWN) || guid_eq(target, &IID_ITEXT_STORE_ACP) {
            // SAFETY: `store` is live and `ppv` is valid.
            unsafe {
                (*store).ref_count.fetch_add(1, Ordering::Relaxed);
                *ppv = store.cast();
            }
            S_OK
        } else if guid_eq(target, &IID_ITF_CONTEXT_OWNER_COMPOSITION_SINK) {
            // SAFETY: returns pointer to embedded `lp_comp_sink_vtbl` adjusted by secondary thunks.
            unsafe {
                (*store).ref_count.fetch_add(1, Ordering::Relaxed);
                *ppv = (&raw mut (*store).lp_comp_sink_vtbl).cast();
            }
            S_OK
        } else {
            E_NOINTERFACE
        }
    })
}

unsafe extern "system" fn ts_add_ref(this: *mut core::ffi::c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: `this` is a live primary `FormaTextStore*`.
    let store = unsafe { &*this.cast::<FormaTextStore>() };
    store.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn ts_release(this: *mut core::ffi::c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: `this` is a live primary `FormaTextStore*`.
    let prev = unsafe { &*this.cast::<FormaTextStore>() }
        .ref_count
        .fetch_sub(1, Ordering::Release);
    if prev == 1 {
        fence(Ordering::Acquire);
        // SAFETY: `this` is the primary pointer allocated by `Box::into_raw` and refcount hit 0.
        let boxed = unsafe { Box::from_raw(this.cast::<FormaTextStore>()) };
        release_retained_sink(&boxed);
        drop(boxed);
    }
    prev.saturating_sub(1)
}

unsafe extern "system" fn comp_sink_query_interface(
    this: *mut core::ffi::c_void,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    // SAFETY: adjust secondary `ITfContextOwnerCompositionSink*` back to primary `FormaTextStore*`.
    unsafe { ts_query_interface(text_store_from_comp_sink(this).cast(), riid, ppv) }
}

unsafe extern "system" fn comp_sink_add_ref(this: *mut core::ffi::c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: adjust secondary `ITfContextOwnerCompositionSink*` back to primary `FormaTextStore*`.
    unsafe { ts_add_ref(text_store_from_comp_sink(this).cast()) }
}

unsafe extern "system" fn comp_sink_release(this: *mut core::ffi::c_void) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: adjust secondary `ITfContextOwnerCompositionSink*` back to primary `FormaTextStore*`.
    unsafe { ts_release(text_store_from_comp_sink(this).cast()) }
}

unsafe extern "system" fn comp_sink_on_start(
    this: *mut core::ffi::c_void,
    _p_composition: *mut core::ffi::c_void,
    pf_ok: *mut BOOL,
) -> HRESULT {
    if this.is_null() || pf_ok.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: adjust secondary pointer back to primary `FormaTextStore*`.
        let store = unsafe { &*text_store_from_comp_sink(this) };
        let transition = store
            .tracker
            .try_borrow_mut()
            .ok()
            .and_then(|mut t| t.start_composition());
        emit_tsf_transition(store.window_id, transition);
        // SAFETY: `pf_ok` checked non-null.
        unsafe {
            *pf_ok = 1;
        }
        S_OK
    })
}

unsafe extern "system" fn comp_sink_on_update(
    this: *mut core::ffi::c_void,
    _p_composition: *mut core::ffi::c_void,
    _p_range_new: *mut core::ffi::c_void,
) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: adjust secondary pointer back to primary `FormaTextStore*`.
        let _store = unsafe { &*text_store_from_comp_sink(this) };
        S_OK
    })
}

unsafe extern "system" fn comp_sink_on_end(
    this: *mut core::ffi::c_void,
    _p_composition: *mut core::ffi::c_void,
) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: adjust secondary pointer back to primary `FormaTextStore*`.
        let store = unsafe { &*text_store_from_comp_sink(this) };
        let transition = store
            .tracker
            .try_borrow_mut()
            .ok()
            .and_then(|mut t| t.end_composition(true));
        emit_tsf_transition(store.window_id, transition);
        S_OK
    })
}

type IUnknownAddRefFn = unsafe extern "system" fn(*mut core::ffi::c_void) -> u32;

unsafe extern "system" fn ts_advise_sink(
    this: *mut core::ffi::c_void,
    _riid: *const GUID,
    punk: *mut core::ffi::c_void,
    _dw_mask: u32,
) -> HRESULT {
    if this.is_null() || punk.is_null() {
        return E_INVALIDARG;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is checked non-null and points to a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        let vtbl_slot = punk.cast::<*const IUnknownVtbl>();
        if !vtbl_slot.is_aligned() {
            return E_INVALIDARG;
        }
        // SAFETY: `punk` is non-null and `vtbl_slot` is pointer-aligned; reads the vtable
        // pointer before borrowing `store.sink` or releasing any retained sink.
        let vtbl = unsafe { *vtbl_slot };
        let add_ref_opt: Option<IUnknownAddRefFn> = if vtbl.is_null() || !vtbl.is_aligned() {
            None
        } else {
            // SAFETY: `vtbl` is non-null and aligned to `IUnknownVtbl`; reading slot 1 as
            // `Option<IUnknownAddRefFn>` avoids UB if a corrupt C vtable contains null.
            unsafe {
                (&raw const (*vtbl).add_ref)
                    .cast::<Option<IUnknownAddRefFn>>()
                    .read()
            }
        };
        let add_ref_cb = add_ref_opt.map(|add_ref_fn| {
            move |raw: *mut core::ffi::c_void| {
                // SAFETY: `add_ref_fn` was read non-null from `punk`'s `IUnknownVtbl`; `raw` is
                // the exact validated `punk` pointer passed to `replace_retained_sink_slot`.
                let _ = unsafe { add_ref_fn(raw) };
            }
        });
        match replace_retained_sink_slot(&store.sink, punk, add_ref_cb, |prev| {
            // SAFETY: `prev` is an owned `ITextStoreACPSink` reference previously retained by
            // `ts_advise_sink`; `store.sink`'s `RefCell` borrow has already been dropped.
            unsafe { release_com_raw(prev) };
        }) {
            Ok(()) => S_OK,
            Err(hr) => hr,
        }
    })
}

unsafe extern "system" fn ts_unadvise_sink(
    this: *mut core::ffi::c_void,
    _punk: *mut core::ffi::c_void,
) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        release_retained_sink(store);
        S_OK
    })
}

unsafe extern "system" fn ts_request_lock(
    this: *mut core::ffi::c_void,
    dw_lock_flags: u32,
    phr_session: *mut HRESULT,
) -> HRESULT {
    if this.is_null() || phr_session.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        if store.lock_held.get() {
            if (dw_lock_flags & TS_LF_SYNC) != 0 {
                // SAFETY: `phr_session` checked non-null.
                unsafe {
                    *phr_session = TS_E_SYNCHRONOUS;
                }
                return TS_E_SYNCHRONOUS;
            }
            // SAFETY: `phr_session` checked non-null.
            unsafe {
                *phr_session = E_FAIL;
            }
            return S_OK;
        }
        let sink_ptr = store.sink.try_borrow().ok().and_then(|s| *s);
        let Some(sink) = sink_ptr else {
            // SAFETY: `phr_session` checked non-null.
            unsafe {
                *phr_session = E_FAIL;
            }
            return S_OK;
        };
        store.lock_held.set(true);
        let grant = if (dw_lock_flags & TS_LF_READWRITE) == TS_LF_READWRITE {
            TS_LF_READWRITE
        } else {
            TS_LF_READ
        };
        // SAFETY: `sink` is a retained `ITextStoreACPSink*` with `OnLockGranted` at slot 8.
        let session_hr = unsafe {
            let vtbl = *(sink.cast::<*const ITextStoreACPSinkVtbl>());
            ((*vtbl).on_lock_granted)(sink, grant)
        };
        store.lock_held.set(false);
        // SAFETY: `phr_session` checked non-null.
        unsafe {
            *phr_session = session_hr;
        }
        S_OK
    })
}

unsafe extern "system" fn ts_get_status(
    _this: *mut core::ffi::c_void,
    pdcs: *mut TS_STATUS,
) -> HRESULT {
    if pdcs.is_null() {
        return E_POINTER;
    }
    // SAFETY: `pdcs` checked non-null.
    unsafe {
        *pdcs = TS_STATUS {
            dw_dynamic_flags: 0,
            dw_static_flags: 0,
        };
    }
    S_OK
}

unsafe extern "system" fn ts_query_insert(
    this: *mut core::ffi::c_void,
    acp_test_start: i32,
    acp_test_end: i32,
    _cch: u32,
    pacp_result_start: *mut i32,
    pacp_result_end: *mut i32,
) -> HRESULT {
    if this.is_null() || pacp_result_start.is_null() || pacp_result_end.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        if !store.lock_held.get() {
            return TS_E_NOLOCK;
        }
        let max_len = store
            .tracker
            .try_borrow()
            .map_or(0, |t| t.len_units() as i32);
        let s = acp_test_start.clamp(0, max_len);
        let e = acp_test_end.clamp(s, max_len);
        // SAFETY: output pointers checked non-null.
        unsafe {
            *pacp_result_start = s;
            *pacp_result_end = e;
        }
        S_OK
    })
}

unsafe extern "system" fn ts_get_selection(
    this: *mut core::ffi::c_void,
    ul_index: u32,
    ul_count: u32,
    p_selection: *mut TS_SELECTION_ACP,
    pc_fetched: *mut u32,
) -> HRESULT {
    if this.is_null() || p_selection.is_null() || pc_fetched.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        if !store.lock_held.get() {
            return TS_E_NOLOCK;
        }
        if ul_count == 0 || (ul_index != 0 && ul_index != TS_DEFAULT_SELECTION) {
            // SAFETY: `pc_fetched` checked non-null.
            unsafe {
                *pc_fetched = 0;
            }
            return S_OK;
        }
        let (s, e) = store.tracker.try_borrow().map_or((0, 0), |t| t.selection());
        // SAFETY: output pointers checked non-null.
        unsafe {
            *p_selection = TS_SELECTION_ACP {
                acp_start: s as i32,
                acp_end: e as i32,
                style: TS_SELECTIONSTYLE {
                    ase: TS_AE_END,
                    f_interim_char: 0,
                },
            };
            *pc_fetched = 1;
        }
        S_OK
    })
}

unsafe extern "system" fn ts_set_selection(
    this: *mut core::ffi::c_void,
    ul_count: u32,
    p_selection: *const TS_SELECTION_ACP,
) -> HRESULT {
    if this.is_null() || (ul_count > 0 && p_selection.is_null()) {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        if !store.lock_held.get() {
            return TS_E_NOLOCK;
        }
        if ul_count > 0 {
            // SAFETY: `p_selection` checked non-null when `ul_count > 0`.
            let sel = unsafe { &*p_selection };
            if let Ok(mut t) = store.tracker.try_borrow_mut() {
                t.set_selection(sel.acp_start.max(0) as usize, sel.acp_end.max(0) as usize);
            }
        }
        S_OK
    })
}

unsafe extern "system" fn ts_get_text(
    this: *mut core::ffi::c_void,
    acp_start: i32,
    acp_end: i32,
    pch_plain: *mut u16,
    cch_plain_req: u32,
    pcch_plain_ret: *mut u32,
    prg_run_info: *mut TS_RUNINFO,
    c_run_info_req: u32,
    pc_run_info_ret: *mut u32,
    pacp_next: *mut i32,
) -> HRESULT {
    if this.is_null() || pcch_plain_ret.is_null() || pacp_next.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        if !store.lock_held.get() {
            return TS_E_NOLOCK;
        }
        let Ok(t) = store.tracker.try_borrow() else {
            return E_FAIL;
        };
        let end_req = if acp_end < 0 {
            t.len_units()
        } else {
            acp_end as usize
        };
        let slice = t.slice_units(acp_start.max(0) as usize, end_req);
        let copy_len = slice.len().min(cch_plain_req as usize);
        if !pch_plain.is_null() && copy_len > 0 {
            // SAFETY: caller provides `cch_plain_req` UTF-16 slots at `pch_plain`.
            unsafe {
                core::ptr::copy_nonoverlapping(slice.as_ptr(), pch_plain, copy_len);
            }
        }
        // SAFETY: output pointers checked non-null.
        unsafe {
            *pcch_plain_ret = copy_len as u32;
            *pacp_next = acp_start.max(0).saturating_add(copy_len as i32);
        }
        if !pc_run_info_ret.is_null() {
            if !prg_run_info.is_null() && c_run_info_req > 0 && copy_len > 0 {
                // SAFETY: caller provides at least 1 `TS_RUNINFO` slot.
                unsafe {
                    *prg_run_info = TS_RUNINFO {
                        u_count: copy_len as u32,
                        run_type: TS_RT_PLAIN,
                    };
                    *pc_run_info_ret = 1;
                }
            } else {
                // SAFETY: `pc_run_info_ret` checked non-null.
                unsafe {
                    *pc_run_info_ret = 0;
                }
            }
        }
        S_OK
    })
}

unsafe extern "system" fn ts_set_text(
    this: *mut core::ffi::c_void,
    _dw_flags: u32,
    acp_start: i32,
    acp_end: i32,
    pch_text: PCWSTR,
    cch: u32,
    p_change: *mut TS_TEXTCHANGE,
) -> HRESULT {
    if this.is_null() || p_change.is_null() || (cch > 0 && pch_text.is_null()) {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        if !store.lock_held.get() {
            return TS_E_NOLOCK;
        }
        let units = if cch == 0 {
            &[][..]
        } else {
            // SAFETY: `pch_text` is non-null with `cch` UTF-16 code units.
            unsafe { core::slice::from_raw_parts(pch_text, cch as usize) }
        };
        let Ok(mut t) = store.tracker.try_borrow_mut() else {
            return E_FAIL;
        };
        let s = acp_start.max(0) as usize;
        let e = acp_end.max(s as i32) as usize;
        let Ok(transition) = t.replace_range_utf16(s, e, units) else {
            return E_OUTOFMEMORY;
        };
        emit_tsf_transition(store.window_id, transition);
        // SAFETY: `p_change` checked non-null.
        unsafe {
            *p_change = TS_TEXTCHANGE {
                acp_start: s as i32,
                acp_old_end: e as i32,
                acp_new_end: s.saturating_add(units.len()) as i32,
            };
        }
        S_OK
    })
}

unsafe extern "system" fn ts_insert_text_at_selection(
    this: *mut core::ffi::c_void,
    _dw_flags: u32,
    pch_text: PCWSTR,
    cch: u32,
    pacp_start: *mut i32,
    pacp_end: *mut i32,
    p_change: *mut TS_TEXTCHANGE,
) -> HRESULT {
    if this.is_null() || (cch > 0 && pch_text.is_null()) {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        if !store.lock_held.get() {
            return TS_E_NOLOCK;
        }
        let units = if cch == 0 {
            &[][..]
        } else {
            // SAFETY: `pch_text` is non-null with `cch` UTF-16 code units.
            unsafe { core::slice::from_raw_parts(pch_text, cch as usize) }
        };
        let Ok(mut t) = store.tracker.try_borrow_mut() else {
            return E_FAIL;
        };
        let (s, e) = t.selection();
        let Ok(transition) = t.replace_range_utf16(s, e, units) else {
            return E_OUTOFMEMORY;
        };
        let new_end = s.saturating_add(units.len()) as i32;
        emit_tsf_transition(store.window_id, transition);
        if !pacp_start.is_null() {
            // SAFETY: checked non-null.
            unsafe {
                *pacp_start = s as i32;
            }
        }
        if !pacp_end.is_null() {
            // SAFETY: checked non-null.
            unsafe {
                *pacp_end = new_end;
            }
        }
        if !p_change.is_null() {
            // SAFETY: checked non-null.
            unsafe {
                *p_change = TS_TEXTCHANGE {
                    acp_start: s as i32,
                    acp_old_end: e as i32,
                    acp_new_end: new_end,
                };
            }
        }
        S_OK
    })
}

unsafe extern "system" fn ts_stub_not_impl_3(
    _this: *mut core::ffi::c_void,
    _a: i32,
    _b: i32,
    _out: *mut *mut core::ffi::c_void,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn ts_stub_not_impl_4(
    _this: *mut core::ffi::c_void,
    _a: i32,
    _b: *const GUID,
    _c: *const GUID,
    _out: *mut *mut core::ffi::c_void,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn ts_query_insert_embedded(
    _this: *mut core::ffi::c_void,
    _a: *const GUID,
    _b: *const FORMATETC,
    pf_insertable: *mut BOOL,
) -> HRESULT {
    if !pf_insertable.is_null() {
        // SAFETY: checked non-null.
        unsafe {
            *pf_insertable = 0;
        }
    }
    S_OK
}

unsafe extern "system" fn ts_insert_embedded(
    _this: *mut core::ffi::c_void,
    _a: u32,
    _b: i32,
    _c: i32,
    _d: *mut core::ffi::c_void,
    _e: *mut TS_TEXTCHANGE,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn ts_insert_embedded_at_selection(
    _this: *mut core::ffi::c_void,
    _a: u32,
    _b: *mut core::ffi::c_void,
    _c: *mut i32,
    _d: *mut i32,
    _e: *mut TS_TEXTCHANGE,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn ts_request_supported_attrs(
    _this: *mut core::ffi::c_void,
    _a: u32,
    _b: u32,
    _c: *const GUID,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn ts_request_attrs_at_pos(
    _this: *mut core::ffi::c_void,
    _a: i32,
    _b: u32,
    _c: *const GUID,
    _d: u32,
) -> HRESULT {
    S_OK
}

unsafe extern "system" fn ts_find_next_attr_transition(
    _this: *mut core::ffi::c_void,
    _acp_start: i32,
    acp_halt: i32,
    _c: u32,
    _d: *const GUID,
    _e: u32,
    pacp_next: *mut i32,
    pf_found: *mut BOOL,
    pl_found_offset: *mut i32,
) -> HRESULT {
    if !pacp_next.is_null() {
        // SAFETY: checked non-null.
        unsafe {
            *pacp_next = acp_halt;
        }
    }
    if !pf_found.is_null() {
        // SAFETY: checked non-null.
        unsafe {
            *pf_found = 0;
        }
    }
    if !pl_found_offset.is_null() {
        // SAFETY: checked non-null.
        unsafe {
            *pl_found_offset = 0;
        }
    }
    S_OK
}

unsafe extern "system" fn ts_retrieve_requested_attrs(
    _this: *mut core::ffi::c_void,
    _ul_count: u32,
    _pa_attr_vals: *mut TS_ATTRVAL,
    pc_fetched: *mut u32,
) -> HRESULT {
    if !pc_fetched.is_null() {
        // SAFETY: checked non-null.
        unsafe {
            *pc_fetched = 0;
        }
    }
    S_OK
}

unsafe extern "system" fn ts_get_end_acp(this: *mut core::ffi::c_void, pacp: *mut i32) -> HRESULT {
    if this.is_null() || pacp.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `FormaTextStore*`.
    let store = unsafe { &*this.cast::<FormaTextStore>() };
    let len = store
        .tracker
        .try_borrow()
        .map_or(0, |t| t.len_units() as i32);
    // SAFETY: `pacp` checked non-null.
    unsafe {
        *pacp = len;
    }
    S_OK
}

unsafe extern "system" fn ts_get_active_view(
    _this: *mut core::ffi::c_void,
    pvc_view: *mut u32,
) -> HRESULT {
    if pvc_view.is_null() {
        return E_POINTER;
    }
    // SAFETY: `pvc_view` checked non-null.
    unsafe {
        *pvc_view = 1;
    }
    S_OK
}

unsafe extern "system" fn ts_get_acp_from_point(
    this: *mut core::ffi::c_void,
    _vc_view: u32,
    pt: *const POINT,
    _flags: u32,
    pacp: *mut i32,
) -> HRESULT {
    if this.is_null() || pt.is_null() || pacp.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        if !store.lock_held.get() {
            return TS_E_NOLOCK;
        }
        let Some(rect) = resolve_ime_cursor_rect_for_window(store.hwnd) else {
            return TS_E_NOLAYOUT;
        };
        let hwnd = store.hwnd as HWND;
        // SAFETY: `pt` checked non-null above.
        let mut client_pt = unsafe { *pt };
        // SAFETY: converts incoming screen-space `POINT` to client coordinates on `hwnd`.
        unsafe {
            let _ = ScreenToClient(hwnd, &mut client_pt);
        }
        // SAFETY: queries DPI for the live owner HWND.
        let raw_dpi = unsafe { GetDpiForWindow(hwnd) };
        let dpi = if raw_dpi > 0 { raw_dpi } else { DEFAULT_DPI };
        let lx = physical_to_logical(client_pt.x, dpi);
        let ly = physical_to_logical(client_pt.y, dpi);
        let len_units = store.tracker.try_borrow().map_or(0, |t| t.len_units());
        let Some(acp) = compute_tsf_acp_from_point_logical(rect, lx, ly, len_units) else {
            return TS_E_NOLAYOUT;
        };
        // SAFETY: `pacp` checked non-null above.
        unsafe {
            *pacp = acp;
        }
        S_OK
    })
}

unsafe extern "system" fn ts_get_text_ext(
    this: *mut core::ffi::c_void,
    _vc_view: u32,
    acp_start: i32,
    acp_end: i32,
    prc: *mut RECT,
    pf_clipped: *mut BOOL,
) -> HRESULT {
    if this.is_null() || prc.is_null() || pf_clipped.is_null() {
        return E_POINTER;
    }
    com_catch_hresult(|| {
        // SAFETY: `this` is a live `FormaTextStore*`.
        let store = unsafe { &*this.cast::<FormaTextStore>() };
        if !store.lock_held.get() {
            return TS_E_NOLOCK;
        }
        let Some(rect) = resolve_ime_cursor_rect_for_window(store.hwnd) else {
            return TS_E_NOLAYOUT;
        };
        let len_units = store.tracker.try_borrow().map_or(0, |t| t.len_units());
        let Some((left, top, right, bottom)) =
            compute_tsf_text_ext_logical(rect, acp_start, acp_end, len_units)
        else {
            return TS_E_NOLAYOUT;
        };
        let hwnd = store.hwnd as HWND;
        // SAFETY: queries DPI for the live owner HWND.
        let raw_dpi = unsafe { GetDpiForWindow(hwnd) };
        let dpi = if raw_dpi > 0 { raw_dpi } else { DEFAULT_DPI };
        let scale = f64::from(scale_from_dpi(dpi));
        let to_px = |v: f32| {
            (f64::from(v) * scale)
                .round()
                .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
        };
        let mut pt_tl = POINT {
            x: to_px(left),
            y: to_px(top),
        };
        let mut pt_br = POINT {
            x: to_px(right),
            y: to_px(bottom),
        };
        // SAFETY: valid stack points converted to screen coordinates for candidate window placement.
        unsafe {
            let _ = ClientToScreen(hwnd, &mut pt_tl);
            let _ = ClientToScreen(hwnd, &mut pt_br);
            *prc = RECT {
                left: pt_tl.x,
                top: pt_tl.y,
                right: pt_br.x,
                bottom: pt_br.y,
            };
            *pf_clipped = 0;
        }
        S_OK
    })
}

unsafe extern "system" fn ts_get_screen_ext(
    this: *mut core::ffi::c_void,
    _vc_view: u32,
    prc: *mut RECT,
) -> HRESULT {
    if this.is_null() || prc.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `FormaTextStore*`.
    let store = unsafe { &*this.cast::<FormaTextStore>() };
    let hwnd = store.hwnd as HWND;
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let mut tl = POINT { x: 0, y: 0 };
    let mut br = POINT { x: 0, y: 0 };
    // SAFETY: valid stack `RECT`/`POINT` buffers for `GetClientRect` + `ClientToScreen`.
    unsafe {
        if GetClientRect(hwnd, &mut rect) != 0 {
            tl = POINT {
                x: rect.left,
                y: rect.top,
            };
            br = POINT {
                x: rect.right,
                y: rect.bottom,
            };
            let _ = ClientToScreen(hwnd, &mut tl);
            let _ = ClientToScreen(hwnd, &mut br);
        }
        *prc = RECT {
            left: tl.x,
            top: tl.y,
            right: br.x,
            bottom: br.y,
        };
    }
    S_OK
}

unsafe extern "system" fn ts_get_wnd(
    this: *mut core::ffi::c_void,
    _vc_view: u32,
    phwnd: *mut HWND,
) -> HRESULT {
    if this.is_null() || phwnd.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a live `FormaTextStore*`; `phwnd` checked non-null.
    unsafe {
        let store = &*this.cast::<FormaTextStore>();
        *phwnd = store.hwnd as HWND;
    }
    S_OK
}

struct TsfWindowEntry {
    doc_mgr: *mut core::ffi::c_void,
    context: *mut core::ffi::c_void,
    source: *mut core::ffi::c_void,
    comp_sink_cookie: u32,
    text_store: *mut FormaTextStore,
}

struct TsfThreadState {
    thread_mgr: *mut core::ffi::c_void,
    client_id: u32,
    windows: BTreeMap<isize, TsfWindowEntry>,
}

thread_local! {
    static TSF_STATE: RefCell<TsfThreadState> = const {
        RefCell::new(TsfThreadState {
            thread_mgr: null_mut(),
            client_id: 0,
            windows: BTreeMap::new(),
        })
    };
}

fn is_tsf_active_for_window(hwnd: isize) -> bool {
    TSF_STATE.with(|cell| {
        cell.try_borrow()
            .is_ok_and(|st| st.windows.contains_key(&hwnd))
    })
}

fn init_tsf_for_window(hwnd: isize, window_id: u64) {
    let _ = OleInitGuard::ensure_on_thread();
    TSF_STATE.with(|cell| {
        let Ok(mut st) = cell.try_borrow_mut() else {
            return;
        };
        if st.windows.contains_key(&hwnd) {
            return;
        }
        if st.thread_mgr.is_null() {
            let mut tm_raw: *mut core::ffi::c_void = null_mut();
            // SAFETY: creates thread-local `ITfThreadMgr` COM object.
            let hr = unsafe {
                CoCreateInstance(
                    &CLSID_TF_THREAD_MGR,
                    null_mut(),
                    CLSCTX_INPROC_SERVER,
                    &IID_ITF_THREAD_MGR,
                    &mut tm_raw,
                )
            };
            if hr < 0 || tm_raw.is_null() {
                return;
            }
            let mut client_id = 0u32;
            // SAFETY: `tm_raw` implements `ITfThreadMgrVtbl`; activates TSF on this UI thread.
            let act_hr = unsafe {
                let vtbl = *(tm_raw.cast::<*const ITfThreadMgrVtbl>());
                ((*vtbl).activate)(tm_raw, &mut client_id)
            };
            if act_hr < 0 {
                // SAFETY: release `tm_raw` on failed activation.
                unsafe {
                    release_com_raw(tm_raw);
                }
                return;
            }
            st.thread_mgr = tm_raw;
            st.client_id = client_id;
        }

        let tm = st.thread_mgr;
        let mut doc_raw: *mut core::ffi::c_void = null_mut();
        // SAFETY: `tm` is a live activated `ITfThreadMgr*`.
        let doc_hr = unsafe {
            let vtbl = *(tm.cast::<*const ITfThreadMgrVtbl>());
            ((*vtbl).create_document_mgr)(tm, &mut doc_raw)
        };
        if doc_hr < 0 || doc_raw.is_null() {
            return;
        }

        let text_store = Box::into_raw(Box::new(FormaTextStore {
            lp_text_store_vtbl: &raw const TEXT_STORE_VTBL,
            lp_comp_sink_vtbl: &raw const COMP_SINK_VTBL,
            ref_count: AtomicU32::new(1),
            hwnd,
            window_id,
            tracker: RefCell::new(TsfCompositionTracker::new()),
            sink: RefCell::new(None),
            lock_held: Cell::new(false),
        }));

        let mut ctx_raw: *mut core::ffi::c_void = null_mut();
        let mut edit_cookie = 0u32;
        // SAFETY: `doc_raw` implements `ITfDocumentMgrVtbl`; passes live `ITextStoreACP*`.
        let ctx_hr = unsafe {
            let vtbl = *(doc_raw.cast::<*const ITfDocumentMgrVtbl>());
            ((*vtbl).create_context)(
                doc_raw,
                st.client_id,
                0,
                text_store.cast(),
                &mut ctx_raw,
                &mut edit_cookie,
            )
        };
        if ctx_hr < 0 || ctx_raw.is_null() {
            // SAFETY: release allocated `text_store` and `doc_raw` on failure.
            unsafe {
                let _ = ts_release(text_store.cast());
                release_com_raw(doc_raw);
            }
            return;
        }

        // SAFETY: pushes context onto document manager stack.
        let push_hr = unsafe {
            let vtbl = *(doc_raw.cast::<*const ITfDocumentMgrVtbl>());
            ((*vtbl).push)(doc_raw, ctx_raw)
        };
        if push_hr < 0 {
            // SAFETY: release allocated context, text store, and document manager.
            unsafe {
                release_com_raw(ctx_raw);
                let _ = ts_release(text_store.cast());
                release_com_raw(doc_raw);
            }
            return;
        }

        let mut source_raw: *mut core::ffi::c_void = null_mut();
        let mut comp_sink_cookie = TF_INVALID_COOKIE;
        // SAFETY: queries `ITfSource` from `ctx_raw` and advises secondary composition sink vtable.
        let qi_hr = unsafe {
            let vtbl = *(ctx_raw.cast::<*const IUnknownVtbl>());
            ((*vtbl).query_interface)(
                ctx_raw,
                (&IID_ITF_SOURCE as *const GUID).cast(),
                &mut source_raw,
            )
        };
        if qi_hr >= 0 && !source_raw.is_null() {
            // SAFETY: passes secondary `lp_comp_sink_vtbl` pointer adjusted in every secondary thunk.
            let adv_hr = unsafe {
                let comp_ptr = (&raw mut (*text_store).lp_comp_sink_vtbl).cast();
                let vtbl = *(source_raw.cast::<*const ITfSourceVtbl>());
                ((*vtbl).advise_sink)(
                    source_raw,
                    &IID_ITF_CONTEXT_OWNER_COMPOSITION_SINK,
                    comp_ptr,
                    &mut comp_sink_cookie,
                )
            };
            if adv_hr < 0 {
                comp_sink_cookie = TF_INVALID_COOKIE;
                // SAFETY: release `source_raw` when `AdviseSink` fails.
                unsafe {
                    release_com_raw(source_raw);
                }
                source_raw = null_mut();
            }
        }

        let mut prev_dim: *mut core::ffi::c_void = null_mut();
        // SAFETY: associates `doc_raw` with `hwnd`; releases owning `[out] ppdimPrev` if returned.
        let _assoc_hr = unsafe {
            let vtbl = *(tm.cast::<*const ITfThreadMgrVtbl>());
            ((*vtbl).associate_focus)(tm, hwnd as HWND, doc_raw, &mut prev_dim)
        };
        if !prev_dim.is_null() {
            // SAFETY: `AssociateFocus` returns an owned `ITfDocumentMgr*` in `ppdimPrev`.
            unsafe {
                release_com_raw(prev_dim);
            }
        }

        st.windows.insert(
            hwnd,
            TsfWindowEntry {
                doc_mgr: doc_raw,
                context: ctx_raw,
                source: source_raw,
                comp_sink_cookie,
                text_store,
            },
        );
    });
}

fn teardown_tsf_for_window(hwnd: isize) {
    TSF_STATE.with(|cell| {
        let Ok(mut st) = cell.try_borrow_mut() else {
            return;
        };
        let Some(entry) = st.windows.remove(&hwnd) else {
            return;
        };
        // 1. Unadvise composition sink & release ITfSource.
        if !entry.source.is_null() {
            if entry.comp_sink_cookie != TF_INVALID_COOKIE {
                // SAFETY: `entry.source` is live and owns `comp_sink_cookie`.
                unsafe {
                    let vtbl = *(entry.source.cast::<*const ITfSourceVtbl>());
                    let _ = ((*vtbl).unadvise_sink)(entry.source, entry.comp_sink_cookie);
                }
            }
            // SAFETY: releases owned `ITfSource*`.
            unsafe {
                release_com_raw(entry.source);
            }
        }
        // 2. Detach focus association & release owning `[out] ppdimPrev`.
        if !st.thread_mgr.is_null() {
            let mut prev_dim: *mut core::ffi::c_void = null_mut();
            // SAFETY: clears focus association for `hwnd`; releases returned `[out] ppdimPrev`.
            unsafe {
                let vtbl = *(st.thread_mgr.cast::<*const ITfThreadMgrVtbl>());
                let _ = ((*vtbl).associate_focus)(
                    st.thread_mgr,
                    hwnd as HWND,
                    null_mut(),
                    &mut prev_dim,
                );
            }
            if !prev_dim.is_null() {
                // SAFETY: `AssociateFocus` transfers ownership of `ppdimPrev`.
                unsafe {
                    release_com_raw(prev_dim);
                }
            }
        }
        // 3. Pop all contexts from doc_mgr.
        if !entry.doc_mgr.is_null() {
            // SAFETY: `entry.doc_mgr` is a live `ITfDocumentMgr*`.
            unsafe {
                let vtbl = *(entry.doc_mgr.cast::<*const ITfDocumentMgrVtbl>());
                let _ = ((*vtbl).pop)(entry.doc_mgr, TF_POPF_ALL);
            }
        }
        // 4. Release context, doc_mgr, any retained ITextStoreACPSink, and text_store.
        if !entry.context.is_null() {
            // SAFETY: releases owned `ITfContext*`.
            unsafe {
                release_com_raw(entry.context);
            }
        }
        if !entry.doc_mgr.is_null() {
            // SAFETY: releases owned `ITfDocumentMgr*`.
            unsafe {
                release_com_raw(entry.doc_mgr);
            }
        }
        if !entry.text_store.is_null() {
            // SAFETY: `entry.text_store` is still live for our refcount; release any retained sink first.
            unsafe {
                release_retained_sink(&*entry.text_store);
                let _ = ts_release(entry.text_store.cast());
            }
        }
        // 5. Deactivate & release ITfThreadMgr when last TSF window closes.
        if st.windows.is_empty() && !st.thread_mgr.is_null() {
            let tm = st.thread_mgr;
            st.thread_mgr = null_mut();
            st.client_id = 0;
            // SAFETY: last window torn down; deactivate and release `ITfThreadMgr*`.
            unsafe {
                let vtbl = *(tm.cast::<*const ITfThreadMgrVtbl>());
                let _ = ((*vtbl).deactivate)(tm);
                release_com_raw(tm);
            }
        }
    });
}

fn copy_utf16_fixed<const N: usize>(dst: &mut [u16; N], text: &str) {
    let mut idx = 0usize;
    for unit in text.encode_utf16() {
        if idx + 1 >= N {
            break;
        }
        dst[idx] = unit;
        idx += 1;
    }
    dst[idx] = 0;
}

pub(crate) fn apply_window_chrome_cache(hwnd: isize, spec: &forma_kernel::WindowChromeSpec) {
    CHROME_STATE.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            let entry = map.entry(hwnd).or_insert_with(|| WindowChromeCache {
                spec: spec.clone(),
                interactive_rects: Vec::new(),
            });
            entry.spec = spec.clone();
        }
    });
    if !is_hwnd_live(hwnd) {
        return;
    }
    // SAFETY: hwnd verified live via is_hwnd_live; zero-sized reposition triggers WM_NCCALCSIZE.
    unsafe {
        let _ = SetWindowPos(
            hwnd as HWND,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

pub(crate) fn set_chrome_interactive_rects(hwnd: isize, rects: &[forma_kernel::Rect]) {
    CHROME_STATE.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            let entry = map.entry(hwnd).or_insert_with(|| WindowChromeCache {
                spec: forma_kernel::WindowChromeSpec::default(),
                interactive_rects: Vec::new(),
            });
            entry.interactive_rects = rects.to_vec();
        }
    });
}

pub(crate) fn create_popup_window(
    parent_hwnd: isize,
    id: u64,
    anchor_x: f32,
    anchor_y_bottom: f32,
    width: u32,
    height: u32,
) -> Result<isize, FormaError> {
    let class_name = wide("FormaUIWin32Window");
    // SAFETY: `parent_hwnd` is verified live by caller; returns 0 on error which falls back to DEFAULT_DPI.
    let raw_dpi = unsafe { GetDpiForWindow(parent_hwnd as HWND) };
    let dpi = if raw_dpi > 0 { raw_dpi } else { DEFAULT_DPI };
    let (client_x, client_y, phys_w, phys_h) = crate::win32::decode::scale_win32_popup_geometry(
        anchor_x,
        anchor_y_bottom,
        width,
        height,
        dpi,
    );
    let mut pt = POINT {
        x: client_x,
        y: client_y,
    };
    // SAFETY: `pt` is a valid stack POINT and `parent_hwnd` is live for the call.
    if unsafe { ClientToScreen(parent_hwnd as HWND, &mut pt) } == 0 {
        return Err(FormaError::InvalidOperation {
            reason: "ClientToScreen failed for popup anchor".to_owned(),
        });
    }
    // SAFETY: no pointer arguments; returns current module HINSTANCE.
    let hinstance = unsafe { GetModuleHandleW(null()) };
    // SAFETY: class_name is NUL-terminated for the call; parent_hwnd is live owner HWND.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class_name.as_ptr(),
            null(),
            WS_POPUP | WS_VISIBLE,
            pt.x,
            pt.y,
            phys_w.max(1).min(i32::MAX as u32) as i32,
            phys_h.max(1).min(i32::MAX as u32) as i32,
            parent_hwnd as HWND,
            null_mut(),
            hinstance,
            null(),
        )
    };
    if hwnd.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "CreateWindowExW popup failed".to_owned(),
        });
    }
    UI.with(|ui| {
        ui.borrow_mut().windows.insert(hwnd as isize, id);
    });
    Ok(hwnd as isize)
}

pub(crate) fn save_file_dialog(
    hwnd: isize,
    spec: &crate::shell::SaveFileDialogSpec,
) -> Result<Option<String>, FormaError> {
    let _co_init = CoInitGuard::new_sta()?;
    let mut dialog_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: instantiates COM `FileSaveDialog` implementing `IFileSaveDialogVtbl`.
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_FILE_SAVE_DIALOG,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_IFILE_SAVE_DIALOG,
            &mut dialog_raw,
        )
    };
    if hr < 0 || dialog_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "CoCreateInstance(CLSID_FileSaveDialog) failed (hr=0x{:08x})",
                hr as u32
            ),
        });
    }
    let Some(dialog) = ComPtr::from_raw(dialog_raw) else {
        return Err(FormaError::InvalidOperation {
            reason: "CoCreateInstance(CLSID_FileSaveDialog) returned null".to_owned(),
        });
    };
    // SAFETY: `dialog` implements `IFileSaveDialogVtbl` (32 slots verified against `shobjidl.h`).
    let vtbl = unsafe { &**(dialog.raw.cast::<*const IFileSaveDialogVtbl>()) };

    let mut opts = FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR;
    if spec.overwrite_prompt {
        opts |= FOS_OVERWRITEPROMPT;
    }
    // SAFETY: `dialog` is live; `opts` contains standard `FILEOPENDIALOGOPTIONS` flags.
    let hr = unsafe { (vtbl.set_options)(dialog.raw, opts) };
    if hr < 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "IFileSaveDialog::SetOptions failed (hr=0x{:08x})",
                hr as u32
            ),
        });
    }

    let title_w = wide(&spec.title);
    // SAFETY: `title_w` is NUL-terminated UTF-16 alive throughout the synchronous COM call.
    let _ = unsafe { (vtbl.set_title)(dialog.raw, title_w.as_ptr()) };

    if let Some(name) = spec.default_name.as_deref() {
        let name_w = wide(name);
        // SAFETY: `name_w` is NUL-terminated UTF-16 alive throughout the synchronous COM call.
        let _ = unsafe { (vtbl.set_file_name)(dialog.raw, name_w.as_ptr()) };
    }

    let cleaned_exts: Vec<String> = spec
        .extensions
        .iter()
        .map(|ext| ext.trim_start_matches('.').to_owned())
        .filter(|ext| !ext.is_empty())
        .collect();
    if !cleaned_exts.is_empty() {
        let filter_name = wide("Allowed Files");
        let patterns: Vec<String> = cleaned_exts.iter().map(|ext| format!("*.{ext}")).collect();
        let pattern_w = wide(&patterns.join(";"));
        let filters = [ComdlgFilterSpec {
            psz_name: filter_name.as_ptr(),
            psz_spec: pattern_w.as_ptr(),
        }];
        // SAFETY: `filters` and both UTF-16 buffers stay alive for the synchronous call.
        let _ = unsafe { (vtbl.set_file_types)(dialog.raw, 1, filters.as_ptr()) };
        if cleaned_exts.len() == 1 {
            let def_ext = wide(&cleaned_exts[0]);
            // SAFETY: `def_ext` is NUL-terminated UTF-16 alive for the synchronous call.
            let _ = unsafe { (vtbl.set_default_extension)(dialog.raw, def_ext.as_ptr()) };
        }
    }

    if let Some(dir) = spec.default_dir.as_deref() {
        let dir_w = wide(dir);
        let mut item_raw: *mut core::ffi::c_void = null_mut();
        // SAFETY: `dir_w` is NUL-terminated UTF-16; returns optional `IShellItem*` owned by `ComPtr`.
        let dir_hr = unsafe {
            SHCreateItemFromParsingName(dir_w.as_ptr(), null_mut(), &IID_ISHELL_ITEM, &mut item_raw)
        };
        if dir_hr >= 0
            && let Some(item) = ComPtr::from_raw(item_raw)
        {
            // SAFETY: `item` is a live `IShellItem*` for the synchronous `SetDefaultFolder` call.
            let _ = unsafe { (vtbl.set_default_folder)(dialog.raw, item.raw) };
        }
    }

    // SAFETY: displays modal Save dialog owned by `hwnd` (or 0 for unowned).
    let show_hr = unsafe { (vtbl.show)(dialog.raw, hwnd as HWND) };
    if !map_file_dialog_show_hresult("IFileSaveDialog", show_hr)? {
        return Ok(None);
    }

    let mut result_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: `Show` succeeded; fetches owning `IShellItem*` result.
    let res_hr = unsafe { (vtbl.get_result)(dialog.raw, &mut result_raw) };
    if res_hr < 0 || result_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "IFileSaveDialog::GetResult failed (hr=0x{:08x})",
                res_hr as u32
            ),
        });
    }
    let Some(result_item) = ComPtr::from_raw(result_raw) else {
        return Err(FormaError::InvalidOperation {
            reason: "IFileSaveDialog::GetResult returned null".to_owned(),
        });
    };
    let path = shell_item_display_path(&result_item)?;
    Ok((!path.is_empty()).then_some(path))
}

fn shell_item_display_path(item: &ComPtr) -> Result<String, FormaError> {
    let mut psz_path: PWSTR = null_mut();
    // SAFETY: `item` implements `IShellItemVtbl`; `psz_path` freed by `CoTaskMemGuard`.
    let name_hr = unsafe {
        let item_vtbl = &**(item.raw.cast::<*const IShellItemVtbl>());
        (item_vtbl.get_display_name)(item.raw, SIGDN_FILESYSPATH, &mut psz_path)
    };
    if name_hr < 0 || psz_path.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "IShellItem::GetDisplayName failed (hr=0x{:08x})",
                name_hr as u32
            ),
        });
    }
    let _path_guard = CoTaskMemGuard(psz_path);
    let mut len = 0usize;
    while len < 32_768 {
        // SAFETY: `psz_path` is a NUL-terminated UTF-16 buffer returned by `GetDisplayName`.
        if unsafe { *psz_path.add(len) } == 0 {
            break;
        }
        len += 1;
    }
    // SAFETY: `len` stops before the terminating NUL and is bounded by 32_768.
    let units = unsafe { core::slice::from_raw_parts(psz_path, len) };
    Ok(decode_bounded_utf16_z(units, 32_768))
}

pub(crate) fn create_tray_icon(
    hwnd: isize,
    uid: u32,
    tooltip: &str,
    icon_bytes: Option<&[u8]>,
) -> Result<(), FormaError> {
    let custom_icon = icon_bytes.and_then(|bytes| match validate_tray_icon_bytes(bytes)? {
        TrayIconFormat::Png => {
            let len_u32 = u32::try_from(bytes.len()).ok()?;
            // SAFETY: `bytes` is validated PNG data (<= 1 MiB); `CreateIconFromResourceEx` reads
            // `len_u32` bytes and returns NULL on malformed PNG bodies without panicking.
            let raw = unsafe {
                CreateIconFromResourceEx(
                    bytes.as_ptr(),
                    len_u32,
                    1,
                    0x0003_0000,
                    0,
                    0,
                    LR_DEFAULTCOLOR,
                )
            };
            (!raw.is_null()).then_some(OwnedIconHandle(raw))
        }
    });
    // SAFETY: NOTIFYICONDATAW is plain C data; zeroed initializes unused handles and buffers.
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd as HWND;
    let masked = uid & 0xFFFF;
    nid.uID = masked;
    nid.uFlags = NIF_TIP | NIF_MESSAGE | NIF_ICON | NIF_SHOWTIP;
    nid.uCallbackMessage = WM_FORMA_TRAY;
    nid.hIcon = match custom_icon.as_ref() {
        Some(owned) => owned.0,
        // SAFETY: loads shared stock application icon handle (must NOT be passed to DestroyIcon).
        None => unsafe { LoadIconW(null_mut(), IDI_APPLICATION) },
    };
    copy_utf16_fixed(&mut nid.szTip, tooltip);
    // SAFETY: `nid` lives for the synchronous Shell_NotifyIconW call.
    if unsafe { Shell_NotifyIconW(NIM_ADD, &nid) } == 0 {
        return Err(FormaError::InvalidOperation {
            reason: "Shell_NotifyIconW(NIM_ADD) failed".to_owned(),
        });
    }
    nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    // SAFETY: best-effort opt-in to `NOTIFYICON_VERSION_4` callbacks on the just-added icon.
    let is_v4 = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &nid) } != 0;
    TRAY_VERSIONS.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            map.insert((hwnd, masked), is_v4);
        }
    });
    TRAY_ICONS.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            if let Some(owned) = custom_icon {
                map.insert((hwnd, masked), owned);
            } else {
                map.remove(&(hwnd, masked));
            }
        }
    });
    Ok(())
}

pub(crate) fn set_tray_menu_items(
    hwnd: isize,
    uid: u32,
    items: Vec<Win32TrayMenuItem>,
    accels: Vec<Win32AccelEntry>,
) {
    let masked = uid & 0xFFFF;
    bump_tray_accel_gen((hwnd, masked));
    TRAY_MENUS.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            map.insert((hwnd, masked), items);
        }
    });
    let table = if accels.is_empty() {
        None
    } else {
        let raw_accels: Vec<ACCEL> = accels
            .into_iter()
            .map(|a| ACCEL {
                fVirt: a.f_virt,
                key: a.key,
                cmd: a.cmd,
            })
            .collect();
        if let Ok(count) = i32::try_from(raw_accels.len()) {
            // SAFETY: `raw_accels` contains `count` initialized `ACCEL` structs alive for the call.
            let haccel = unsafe { CreateAcceleratorTableW(raw_accels.as_ptr(), count) };
            (!haccel.is_null()).then_some(AccelTableHandle(haccel))
        } else {
            None
        }
    };
    TRAY_ACCELS.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            if let Some(handle) = table {
                map.insert((hwnd, masked), handle);
            } else {
                map.remove(&(hwnd, masked));
            }
        }
    });
}

pub(crate) fn set_tray_menu(hwnd: isize, uid: u32, items: Vec<(u32, String)>) {
    let converted = items
        .into_iter()
        .map(|(command_id, label)| Win32TrayMenuItem {
            id: u64::from(command_id),
            command_id,
            label,
            enabled: true,
            separator: false,
            accel: None,
        })
        .collect();
    set_tray_menu_items(hwnd, uid, converted, Vec::new());
}

pub(crate) fn clear_tray_menu(hwnd: isize, uid: u32) {
    let masked = uid & 0xFFFF;
    TRAY_ACCEL_GENS.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            map.remove(&(hwnd, masked));
        }
    });
    TRAY_MENUS.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            map.remove(&(hwnd, masked));
        }
    });
    TRAY_ACCELS.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            map.remove(&(hwnd, masked));
        }
    });
}

pub(crate) fn drain_tray_events() -> Vec<Win32TrayEvent> {
    TRAY_EVENTS.with(|cell| {
        if let Ok(mut q) = cell.try_borrow_mut() {
            q.drain(..).collect()
        } else {
            Vec::new()
        }
    })
}

#[cfg(test)]
pub(crate) fn push_tray_and_hotkey_events_for_test(uid: u32, command_id: u32, hkid: i32) {
    TRAY_EVENTS.with(|cell| {
        if let Ok(mut q) = cell.try_borrow_mut() {
            push_bounded_fifo(
                &mut q,
                Win32TrayEvent::Activated { uid },
                MAX_ENV_EVENT_QUEUE,
            );
            push_bounded_fifo(
                &mut q,
                Win32TrayEvent::MenuCommand { uid, command_id },
                MAX_ENV_EVENT_QUEUE,
            );
        }
    });
    HOTKEY_EVENTS.with(|cell| {
        if let Ok(mut q) = cell.try_borrow_mut() {
            push_bounded_fifo(&mut q, hkid, MAX_ENV_EVENT_QUEUE);
        }
    });
}

pub(crate) fn remove_tray_icon(hwnd: isize, uid: u32) -> Result<(), FormaError> {
    let masked = uid & 0xFFFF;
    clear_tray_menu(hwnd, masked);
    TRAY_VERSIONS.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            map.remove(&(hwnd, masked));
        }
    });
    // SAFETY: NOTIFYICONDATAW is plain C data; zeroed initializes unused fields.
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd as HWND;
    nid.uID = masked;
    // SAFETY: `nid` lives for the synchronous Shell_NotifyIconW call.
    let ok = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
    // Drop any owned custom HICON only after NIM_DELETE; stock icons are never in `TRAY_ICONS`.
    TRAY_ICONS.with(|cell| {
        if let Ok(mut map) = cell.try_borrow_mut() {
            map.remove(&(hwnd, masked));
        }
    });
    if ok == 0 {
        return Err(FormaError::InvalidOperation {
            reason: "Shell_NotifyIconW(NIM_DELETE) failed".to_owned(),
        });
    }
    Ok(())
}

pub(crate) fn send_balloon_notification(
    hwnd: isize,
    uid: u32,
    title: &str,
    subtitle: Option<&str>,
    body: &str,
    silent: bool,
) -> Result<(), FormaError> {
    // SAFETY: NOTIFYICONDATAW is plain C data; zeroed initializes unused fields.
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd as HWND;
    nid.uID = uid;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = if silent {
        NIIF_INFO | NIIF_NOSOUND
    } else {
        NIIF_INFO
    };
    let full_body = crate::win32::decode::format_win32_balloon_body(subtitle, body);
    copy_utf16_fixed(&mut nid.szInfoTitle, title);
    copy_utf16_fixed(&mut nid.szInfo, &full_body);
    // SAFETY: `nid` lives for the synchronous Shell_NotifyIconW call.
    if unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) } == 0 {
        return Err(FormaError::InvalidOperation {
            reason: "Shell_NotifyIconW(NIM_MODIFY) notification failed".to_owned(),
        });
    }
    Ok(())
}

pub(crate) fn register_global_hotkey(
    hwnd: isize,
    id: i32,
    shortcut: &str,
) -> Result<(), FormaError> {
    let (mods, vk) = validate_win32_hotkey_hwnd(hwnd, shortcut)?;
    // SAFETY: `hwnd` is validated non-zero and `mods`/`vk` are validated above.
    if unsafe { RegisterHotKey(hwnd as HWND, id, mods, vk) } == 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("RegisterHotKey failed for `{shortcut}`"),
        });
    }
    Ok(())
}

pub(crate) fn unregister_global_hotkey(hwnd: isize, id: i32) -> Result<(), FormaError> {
    // SAFETY: matches a prior RegisterHotKey call on the same owner thread/hwnd.
    if unsafe { UnregisterHotKey(hwnd as HWND, id) } == 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("UnregisterHotKey failed for id {id}"),
        });
    }
    Ok(())
}

pub(crate) fn drain_hotkey_events() -> Vec<i32> {
    HOTKEY_EVENTS.with(|cell| {
        if let Ok(mut q) = cell.try_borrow_mut() {
            q.drain(..).collect()
        } else {
            Vec::new()
        }
    })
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
            // SAFETY: invoked by the Win32 dispatcher on the window thread with valid message
            // args; forwards unhandled/untracked messages (incl. pre-insert/post-destroy).
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        };
        // SAFETY: 回调只在消息泵线程执行,所有指针来自系统传入的合法消息参数。
        unsafe {
            match msg {
                WM_NCCALCSIZE => {
                    let cache = CHROME_STATE.with(|cell| {
                        cell.try_borrow()
                            .ok()
                            .and_then(|m| m.get(&(hwnd as isize)).cloned())
                    });
                    if let Some(cache) = cache
                        && !cache.spec.decorations
                        && wparam != 0
                    {
                        // SAFETY: Win32 guarantees lparam points to a valid NCCALCSIZE_PARAMS when wparam != 0.
                        let params = lparam as *mut NCCALCSIZE_PARAMS;
                        if !params.is_null() && IsZoomed(hwnd) != 0 {
                            let raw_dpi = GetDpiForWindow(hwnd);
                            let dpi = if raw_dpi > 0 { raw_dpi } else { DEFAULT_DPI };
                            let frame_x = GetSystemMetricsForDpi(SM_CXFRAME, dpi)
                                + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                            let frame_y = GetSystemMetricsForDpi(SM_CYFRAME, dpi)
                                + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                            (*params).rgrc[0].left += frame_x;
                            (*params).rgrc[0].top += frame_y;
                            (*params).rgrc[0].right -= frame_x;
                            (*params).rgrc[0].bottom -= frame_y;
                        }
                        return 0;
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                WM_NCHITTEST => {
                    let cache = CHROME_STATE.with(|cell| {
                        cell.try_borrow()
                            .ok()
                            .and_then(|m| m.get(&(hwnd as isize)).cloned())
                    });
                    if let Some(cache) = cache
                        && (!cache.spec.decorations || cache.spec.transparent_titlebar)
                    {
                        let mut pt = POINT {
                            x: signed_loword(lparam),
                            y: signed_hiword(lparam),
                        };
                        let _ = ScreenToClient(hwnd, &mut pt);
                        let mut rc: RECT = std::mem::zeroed();
                        GetClientRect(hwnd, &mut rc);
                        let raw_dpi = GetDpiForWindow(hwnd);
                        let dpi = if raw_dpi > 0 { raw_dpi } else { DEFAULT_DPI };
                        let logical_pt =
                            crate::win32::decode::logical_point_from_physical(pt.x, pt.y, dpi);
                        let logical_size = crate::win32::decode::logical_size_from_physical(
                            rc.right - rc.left,
                            rc.bottom - rc.top,
                            dpi,
                        );
                        return match crate::win32::decode::classify_win32_nchittest(
                            &cache.spec,
                            logical_size,
                            logical_pt,
                            &cache.interactive_rects,
                        ) {
                            crate::win32::decode::Win32NcHitResult::DefWindowProc => {
                                DefWindowProcW(hwnd, msg, wparam, lparam)
                            }
                            crate::win32::decode::Win32NcHitResult::Client => HTCLIENT as LRESULT,
                            crate::win32::decode::Win32NcHitResult::Caption => HTCAPTION as LRESULT,
                            crate::win32::decode::Win32NcHitResult::Resize(edge) => match edge {
                                forma_kernel::ResizeEdge::Top => HTTOP as LRESULT,
                                forma_kernel::ResizeEdge::Bottom => HTBOTTOM as LRESULT,
                                forma_kernel::ResizeEdge::Left => HTLEFT as LRESULT,
                                forma_kernel::ResizeEdge::Right => HTRIGHT as LRESULT,
                                forma_kernel::ResizeEdge::TopLeft => HTTOPLEFT as LRESULT,
                                forma_kernel::ResizeEdge::TopRight => HTTOPRIGHT as LRESULT,
                                forma_kernel::ResizeEdge::BottomLeft => HTBOTTOMLEFT as LRESULT,
                                forma_kernel::ResizeEdge::BottomRight => HTBOTTOMRIGHT as LRESULT,
                            },
                        };
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                WM_HOTKEY => {
                    HOTKEY_EVENTS.with(|cell| {
                        if let Ok(mut q) = cell.try_borrow_mut() {
                            push_bounded_fifo(&mut q, wparam as i32, MAX_ENV_EVENT_QUEUE);
                        }
                    });
                    0
                }
                WM_FORMA_TRAY => {
                    let resolved = TRAY_VERSIONS.with(|cell| {
                        let Ok(versions) = cell.try_borrow() else {
                            return None;
                        };
                        resolve_tray_callback(wparam, lparam, |uid| {
                            versions.get(&(hwnd as isize, uid)).copied()
                        })
                    });
                    match resolved {
                        Some((uid, Win32TrayCallbackKind::Activate)) => {
                            TRAY_EVENTS.with(|cell| {
                                if let Ok(mut q) = cell.try_borrow_mut() {
                                    push_bounded_fifo(
                                        &mut q,
                                        Win32TrayEvent::Activated { uid },
                                        MAX_ENV_EVENT_QUEUE,
                                    );
                                }
                            });
                        }
                        Some((uid, Win32TrayCallbackKind::ContextMenu)) => {
                            let items = TRAY_MENUS.with(|cell| {
                                cell.try_borrow()
                                    .ok()
                                    .and_then(|m| m.get(&(hwnd as isize, uid)).cloned())
                                    .unwrap_or_default()
                            });
                            if !items.is_empty()
                                && let Some(menu) = MenuHandle::new_popup()
                            {
                                for item in &items {
                                    if item.separator {
                                        // SAFETY: `menu` is live; separator takes id=0 and null label.
                                        let _ =
                                            AppendMenuW(menu.as_hmenu(), MF_SEPARATOR, 0, null());
                                        continue;
                                    }
                                    let flags = if item.enabled {
                                        MF_STRING
                                    } else {
                                        MF_STRING | MF_GRAYED | MF_DISABLED
                                    };
                                    let label_w = wide(&item.label);
                                    // SAFETY: `menu` is live and `label_w` is NUL-terminated UTF-16.
                                    let _ = AppendMenuW(
                                        menu.as_hmenu(),
                                        flags,
                                        item.command_id as usize,
                                        label_w.as_ptr(),
                                    );
                                }
                                let mut pt = POINT {
                                    x: i32::from(signed_loword(wparam as isize)),
                                    y: i32::from(signed_hiword(wparam as isize)),
                                };
                                // SAFETY: `pt` is a valid stack POINT; fallback keeps v4 anchor.
                                let _ = GetCursorPos(&mut pt);
                                // SAFETY: MSDN Q135788 dismiss protocol for tray popup menus.
                                let _ = SetForegroundWindow(hwnd);
                                // SAFETY: `menu` is live for modal `TrackPopupMenuEx`.
                                let cmd = TrackPopupMenuEx(
                                    menu.as_hmenu(),
                                    TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                                    pt.x,
                                    pt.y,
                                    hwnd,
                                    null(),
                                );
                                // SAFETY: MSDN Q135788 forces clean menu dismissal.
                                let _ = PostMessageW(hwnd, WM_NULL, 0, 0);
                                if cmd != 0 {
                                    TRAY_EVENTS.with(|cell| {
                                        if let Ok(mut q) = cell.try_borrow_mut() {
                                            push_bounded_fifo(
                                                &mut q,
                                                Win32TrayEvent::MenuCommand {
                                                    uid,
                                                    command_id: cmd as u32,
                                                },
                                                MAX_ENV_EVENT_QUEUE,
                                            );
                                        }
                                    });
                                }
                            }
                        }
                        None => {}
                    }
                    0
                }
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
                    revoke_drop_target_idempotent(hwnd as isize);
                    teardown_tsf_for_window(hwnd as isize);
                    clear_uia_snapshot(hwnd as isize);
                    TRAY_VERSIONS.with(|cell| {
                        if let Ok(mut map) = cell.try_borrow_mut() {
                            map.retain(|&(h, _), _| h != hwnd as isize);
                        }
                    });
                    TRAY_MENUS.with(|cell| {
                        if let Ok(mut map) = cell.try_borrow_mut() {
                            map.retain(|&(h, _), _| h != hwnd as isize);
                        }
                    });
                    TRAY_ICONS.with(|cell| {
                        if let Ok(mut map) = cell.try_borrow_mut() {
                            map.retain(|&(h, _), _| h != hwnd as isize);
                        }
                    });
                    TRAY_ACCELS.with(|cell| {
                        if let Ok(mut map) = cell.try_borrow_mut() {
                            map.retain(|&(h, _), _| h != hwnd as isize);
                        }
                    });
                    TRAY_ACCEL_GENS.with(|cell| {
                        if let Ok(mut map) = cell.try_borrow_mut() {
                            map.retain(|&(h, _), _| h != hwnd as isize);
                        }
                    });
                    CHROME_STATE.with(|cell| {
                        if let Ok(mut map) = cell.try_borrow_mut() {
                            map.remove(&(hwnd as isize));
                        }
                    });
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
                    if let Some((source, cmd_id)) = decode_wm_command(wparam, lparam) {
                        if matches!(source, WmCommandSource::Menu) {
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
                        let cmd_id_u32 = u32::from(cmd_id);
                        let tray_uid = TRAY_MENUS.with(|cell| {
                            cell.try_borrow().ok().and_then(|map| {
                                map.iter()
                                    .find(|((h, _), items)| {
                                        *h == hwnd as isize
                                            && items.iter().any(|it| {
                                                it.enabled
                                                    && !it.separator
                                                    && it.command_id == cmd_id_u32
                                            })
                                    })
                                    .map(|((_, uid), _)| *uid)
                            })
                        });
                        if let Some(uid) = tray_uid {
                            TRAY_EVENTS.with(|cell| {
                                if let Ok(mut q) = cell.try_borrow_mut() {
                                    push_bounded_fifo(
                                        &mut q,
                                        Win32TrayEvent::MenuCommand {
                                            uid,
                                            command_id: cmd_id_u32,
                                        },
                                        MAX_ENV_EVENT_QUEUE,
                                    );
                                }
                            });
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
                WM_MOUSEHWHEEL => {
                    // Win32 +120 = wheel tilt right, matching canonical +dx = scroll right.
                    let delta = ((wparam >> 16) as u16 as i16) as f32;
                    let mut point = POINT {
                        x: signed_loword(lparam),
                        y: signed_hiword(lparam),
                    };
                    let _ = ScreenToClient(hwnd, &mut point);
                    push(
                        id,
                        RawKind::Wheel2D {
                            x: point.x as f32,
                            y: point.y as f32,
                            delta_x: delta / 120.0 * 40.0,
                            delta_y: 0.0,
                        },
                    );
                    0
                }
                WM_SETCURSOR => {
                    if signed_loword(lparam) == HTCLIENT as i32 {
                        let cursor = UI.with(|ui| {
                            ui.borrow()
                                .window_cursors
                                .get(&(hwnd as isize))
                                .copied()
                                .unwrap_or(forma_kernel::CursorIcon::Default)
                        });
                        apply_cursor_icon(cursor);
                        1
                    } else {
                        DefWindowProcW(hwnd, msg, wparam, lparam)
                    }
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
                    if !is_tsf_active_for_window(hwnd as isize) {
                        UI.with(|ui| {
                            ui.borrow_mut().ime_committed.insert(hwnd as isize, false);
                        });
                        apply_ime_window_position(hwnd);
                        push(id, RawKind::ImeStart);
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                WM_IME_COMPOSITION => {
                    if is_tsf_active_for_window(hwnd as isize) {
                        return DefWindowProcW(hwnd, msg, wparam, lparam);
                    }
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
                    if !is_tsf_active_for_window(hwnd as isize) {
                        let should_cancel = UI.with(|ui| {
                            let mut state = ui.borrow_mut();
                            let flag = state.ime_committed.entry(hwnd as isize).or_insert(false);
                            take_ime_end_should_cancel(flag)
                        });
                        if should_cancel {
                            push(id, RawKind::ImeEnd);
                        }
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

// SAFETY: caller runs on the window thread with a valid live `HWND` for IMM32 queries.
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

// SAFETY: caller runs on the window thread with a valid live `HWND` for IMM32 updates.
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
// SAFETY: caller enforces `wparam == 0` so non-null `lparam` points to a readable NUL-terminated UTF-16 string.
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

#[cfg(feature = "cpu")]
const SPI_GETFONTSMOOTHING_CODE: u32 = 0x004A;
#[cfg(feature = "cpu")]
const SPI_GETFONTSMOOTHINGTYPE_CODE: u32 = 0x200A;
#[cfg(feature = "cpu")]
const SPI_GETFONTSMOOTHINGORIENTATION_CODE: u32 = 0x2012;
#[cfg(feature = "cpu")]
const FE_FONTSMOOTHINGCLEARTYPE_CODE: u32 = 0x0002;

/// Query ClearType LCD subpixel order via `SystemParametersInfoW` (`SPEC-V6-05-R3`, `IC-02`).
/// Returns `None` when any OS query fails or reports an unrecognized orientation.
#[cfg(feature = "cpu")]
pub(crate) fn query_cleartype_subpixel_order() -> Option<forma_render::subpixel::SubpixelOrder> {
    let mut enabled: i32 = 0;
    // SAFETY: pvParam points to an initialized stack-local BOOL (i32) for SPI_GETFONTSMOOTHING.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETFONTSMOOTHING_CODE,
            0,
            (&mut enabled as *mut i32).cast::<core::ffi::c_void>(),
            0,
        )
    };
    if ok == 0 {
        return None;
    }
    if enabled == 0 {
        return Some(forma_render::subpixel::SubpixelOrder::Grayscale);
    }
    let mut smoothing_type: u32 = 0;
    // SAFETY: pvParam points to an initialized stack-local UINT (u32) for SPI_GETFONTSMOOTHINGTYPE.
    let ok_type = unsafe {
        SystemParametersInfoW(
            SPI_GETFONTSMOOTHINGTYPE_CODE,
            0,
            (&mut smoothing_type as *mut u32).cast::<core::ffi::c_void>(),
            0,
        )
    };
    if ok_type == 0 {
        return None;
    }
    if smoothing_type != FE_FONTSMOOTHINGCLEARTYPE_CODE {
        return Some(forma_render::subpixel::SubpixelOrder::Grayscale);
    }
    let mut orientation: u32 = 0;
    // SAFETY: pvParam points to an initialized stack-local UINT (u32) for SPI_GETFONTSMOOTHINGORIENTATION.
    let ok_ori = unsafe {
        SystemParametersInfoW(
            SPI_GETFONTSMOOTHINGORIENTATION_CODE,
            0,
            (&mut orientation as *mut u32).cast::<core::ffi::c_void>(),
            0,
        )
    };
    if ok_ori == 0 {
        return None;
    }
    crate::win32::decode::decode_cleartype_orientation(orientation)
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
            if cmd_id > WIN32_MENU_BAR_CMD_MAX {
                return Err(FormaError::InvalidOperation {
                    reason: "Win32 menu bar command ID space exhausted (max 0x7FFF)".to_owned(),
                });
            }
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
    state.window_cursors.remove(&hwnd);
    if state.windows.is_empty() {
        state.default_ime_cursor_rect = None;
    }
}

#[cfg(test)]
pub(crate) fn ime_cursor_rect_for_window(hwnd: isize) -> Option<ImeCursorRect> {
    UI.with(|ui| ui.borrow().ime_cursor_rects.get(&hwnd).copied())
}

fn resolve_ime_cursor_rect_for_window(hwnd: isize) -> Option<ImeCursorRect> {
    UI.with(|ui| {
        let state = ui.borrow();
        resolve_ime_cursor_rect(&state.ime_cursor_rects, state.default_ime_cursor_rect, hwnd)
    })
}

// ---------------------------------------------------------------------------
// Hybrid native view child-HWND carrier & optional DirectComposition (`SPEC-V5-03-R1`)
// ---------------------------------------------------------------------------

// Verified against mingw-w64 `dcomp.h` (`_WIN32_WINNT >= 0x0603`):
// - `IDCompositionDevice2` (`75F6468D-1B8E-447C-9BC6-75FEA80B5B25`): slots 3..=23
// - `IDCompositionDesktopDevice` (`5F4633FE-1E08-4CB8-8C75-CE24333F5602`): slot 24 `CreateTargetForHwnd`
// - `IDCompositionTarget` (`eacdd04c-117e-4e17-88f4-d1b12b0e3d89`): slot 3 `SetRoot`
const IID_IDCOMPOSITION_DESKTOP_DEVICE: GUID =
    GUID::from_u128(0x5f46_33fe_1e08_4cb8_8c75_ce24_333f_5602);

#[repr(C)]
struct IUnknownVtbl {
    #[allow(dead_code)]
    query_interface: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        *const core::ffi::c_void,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    #[allow(dead_code)]
    add_ref: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
    release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32,
}

#[repr(C)]
struct IDCompositionDevice2Vtbl {
    base: IUnknownVtbl,                                                   // 0..=2
    commit: unsafe extern "system" fn(*mut core::ffi::c_void) -> HRESULT, // 3
    #[allow(dead_code)]
    wait_for_commit_completion: unsafe extern "system" fn(*mut core::ffi::c_void) -> HRESULT, // 4
    #[allow(dead_code)]
    get_frame_statistics:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT, // 5
    create_visual:
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> HRESULT, // 6
    #[allow(dead_code)]
    _reserved_7_to_23: [*const core::ffi::c_void; 17], // 7..=23
}

#[repr(C)]
struct IDCompositionDesktopDeviceVtbl {
    base: IDCompositionDevice2Vtbl, // 0..=23
    create_target_for_hwnd: unsafe extern "system" fn(
        *mut core::ffi::c_void,
        HWND,
        BOOL,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT, // 24
}

#[repr(C)]
struct IDCompositionTargetVtbl {
    base: IUnknownVtbl, // 0..=2
    set_root: unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> HRESULT, // 3
}

const _: () = {
    let ptr_sz = core::mem::size_of::<*const core::ffi::c_void>();
    assert!(core::mem::size_of::<IUnknownVtbl>() == 3 * ptr_sz);
    assert!(core::mem::size_of::<IDCompositionDevice2Vtbl>() == 24 * ptr_sz);
    assert!(core::mem::size_of::<IDCompositionDesktopDeviceVtbl>() == 25 * ptr_sz);
    assert!(core::mem::size_of::<IDCompositionTargetVtbl>() == 4 * ptr_sz);
};

type DCompositionCreateDevice2Fn = unsafe extern "system" fn(
    *mut core::ffi::c_void,
    *const GUID,
    *mut *mut core::ffi::c_void,
) -> HRESULT;

/// Owned COM interface pointer invoking `IUnknown::Release` on `Drop` (`unknwn.h` slots 0..=2).
#[derive(Debug)]
struct ComPtr {
    raw: *mut core::ffi::c_void,
}

impl ComPtr {
    fn from_raw(raw: *mut core::ffi::c_void) -> Option<Self> {
        (!raw.is_null()).then_some(Self { raw })
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` points to a COM object whose first field is a valid `IUnknownVtbl` pointer.
            unsafe {
                let vtbl = *(self.raw as *const *const IUnknownVtbl);
                if !vtbl.is_null() {
                    let _ = ((*vtbl).release)(self.raw);
                }
            }
            self.raw = null_mut();
        }
    }
}

/// RAII wrapper for a hybrid child or lazy root `HWND` (`!Send + !Sync` owner-thread affinity).
#[derive(Debug)]
pub(crate) struct OwnedHwnd(HWND);

impl OwnedHwnd {
    pub(crate) fn as_raw(&self) -> isize {
        self.0 as isize
    }
}

impl Drop for OwnedHwnd {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `OwnedHwnd` is `!Send + !Sync` (owner-thread affinity) and `IsWindow` guards against double-destroy.
            unsafe {
                if IsWindow(self.0) != 0 {
                    let _ = DestroyWindow(self.0);
                }
            }
            self.0 = null_mut();
        }
    }
}

/// RAII guard for an `HRGN` before ownership transfers to `SetWindowRgn`.
struct GdiRgnGuard(HRGN);

impl GdiRgnGuard {
    fn disarm(mut self) {
        self.0 = null_mut();
    }
}

impl Drop for GdiRgnGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` is a valid GDI region handle that was not transferred to `SetWindowRgn`.
            unsafe {
                let _ = DeleteObject(self.0);
            }
        }
    }
}

/// RAII wrapper for an optional `IDCompositionDesktopDevice`.
#[derive(Debug)]
pub(crate) struct DCompDeviceHandle(ComPtr);

/// Owned Win32 nested child `HWND` pair + optional DComp target/visual (declaration order = drop order).
#[derive(Debug)]
pub(crate) struct Win32HybridView {
    dcomp_visual: Option<ComPtr>,
    dcomp_target: Option<ComPtr>,
    content_hwnd: OwnedHwnd,
    container_hwnd: OwnedHwnd,
    mount_seq: u64,
    applied_content_rgn: Option<(i32, i32, i32)>,
    applied_container_rgn_set: bool,
    last_geom: crate::win32::hybrid::Win32HybridGeometry,
}

impl Win32HybridView {
    pub(crate) fn mount_seq(&self) -> u64 {
        self.mount_seq
    }

    pub(crate) fn z_order(&self) -> i32 {
        self.last_geom.z_order
    }

    pub(crate) fn container_hwnd_raw(&self) -> isize {
        self.container_hwnd.as_raw()
    }
}

impl Drop for Win32HybridView {
    fn drop(&mut self) {
        // Fallback for standalone drops outside `win32_hybrid_unmount` / `Win32HybridSurfaceHost::drop`.
        detach_dcomp_target(&mut self.dcomp_target, &mut self.dcomp_visual, None);
    }
}

struct Win32HybridLibs {
    dcomp_create_device2: Option<DCompositionCreateDevice2Fn>,
}

static WIN32_HYBRID_LIBS: OnceLock<Win32HybridLibs> = OnceLock::new();
static HYBRID_HOST_CLASS_REGISTERED: OnceLock<Result<(), u32>> = OnceLock::new();

const HYBRID_HOST_CLASS_NAME: &str = "FormaUIWin32HybridHost";

fn wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

fn ensure_win32_hybrid_libs() -> &'static Win32HybridLibs {
    WIN32_HYBRID_LIBS.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        // Per ADR-030 (Branch B), Win32 hybrid host scope is nested child HWND + DirectComposition (`dcomp.dll`).
        let dcomp_name = wide_nul("dcomp.dll");
        // SAFETY: `dcomp_name` is a NUL-terminated UTF-16 DLL name.
        let dcomp = unsafe { LoadLibraryW(dcomp_name.as_ptr()) };
        let dcomp_create_device2 = if dcomp.is_null() {
            None
        } else {
            // SAFETY: `dcomp` is a live module handle and symbol name is static NUL-terminated ASCII.
            let proc =
                unsafe { GetProcAddress(dcomp, c"DCompositionCreateDevice2".as_ptr().cast()) };
            match proc {
                Some(raw_fn) => {
                    // Keep `dcomp.dll` loaded for process lifetime so `DCompositionCreateDevice2` remains valid.
                    // SAFETY: `DCompositionCreateDevice2` matches `dcomp.h` `STDAPI` signature.
                    let typed: DCompositionCreateDevice2Fn =
                        unsafe { core::mem::transmute(raw_fn) };
                    Some(typed)
                }
                None => {
                    // SAFETY: `dcomp` was loaded in this initializer and no function pointer is retained.
                    unsafe {
                        let _ = FreeLibrary(dcomp);
                    }
                    None
                }
            }
        };

        Win32HybridLibs {
            dcomp_create_device2,
        }
    })
}

fn win32_last_error(op: &str) -> FormaError {
    // SAFETY: `GetLastError` takes no arguments and reads thread-local last error.
    let code = unsafe { GetLastError() };
    FormaError::Platform {
        code,
        message: format!("{op} failed (win32 error {code})"),
    }
}

fn dcomp_device_commit(device: &DCompDeviceHandle) -> HRESULT {
    // SAFETY: `device.0.raw` is a live `IDCompositionDesktopDevice` whose base `IDCompositionDevice2` slot 3 is `Commit`.
    unsafe {
        let vtbl = *(device.0.raw as *const *const IDCompositionDevice2Vtbl);
        ((*vtbl).commit)(device.0.raw)
    }
}

fn dcomp_device_create_visual(device: &DCompDeviceHandle) -> Option<ComPtr> {
    let mut raw_visual: *mut core::ffi::c_void = null_mut();
    // SAFETY: `device.0.raw` is a live `IDCompositionDesktopDevice` (slot 6 = `CreateVisual`); out-ptr is valid stack memory.
    let hr = unsafe {
        let vtbl = *(device.0.raw as *const *const IDCompositionDevice2Vtbl);
        ((*vtbl).create_visual)(device.0.raw, &mut raw_visual)
    };
    if hr < 0 {
        return None;
    }
    ComPtr::from_raw(raw_visual)
}

fn dcomp_desktop_create_target_for_hwnd(device: &DCompDeviceHandle, hwnd: HWND) -> Option<ComPtr> {
    let mut raw_target: *mut core::ffi::c_void = null_mut();
    // SAFETY: `device.0.raw` is a live `IDCompositionDesktopDevice` (slot 24 = `CreateTargetForHwnd`); `hwnd` is live.
    let hr = unsafe {
        let vtbl = *(device.0.raw as *const *const IDCompositionDesktopDeviceVtbl);
        ((*vtbl).create_target_for_hwnd)(device.0.raw, hwnd, 0, &mut raw_target)
    };
    if hr < 0 {
        return None;
    }
    ComPtr::from_raw(raw_target)
}

fn dcomp_target_set_root(target: &ComPtr, visual: *mut core::ffi::c_void) -> HRESULT {
    // SAFETY: `target.raw` is a live `IDCompositionTarget` (slot 3 = `SetRoot`); `visual` is null or a live `IDCompositionVisual2`.
    unsafe {
        let vtbl = *(target.raw as *const *const IDCompositionTargetVtbl);
        ((*vtbl).set_root)(target.raw, visual)
    }
}

fn detach_dcomp_target(
    dcomp_target: &mut Option<ComPtr>,
    dcomp_visual: &mut Option<ComPtr>,
    dcomp: Option<&DCompDeviceHandle>,
) {
    if let Some(target) = dcomp_target.as_ref() {
        let _ = dcomp_target_set_root(target, null_mut());
        if let Some(device) = dcomp {
            let _ = dcomp_device_commit(device);
        }
    }
    // Release visual before target so the composition tree clears before `DestroyWindow`.
    let _ = dcomp_visual.take();
    let _ = dcomp_target.take();
}

fn try_attach_dcomp(
    device: &DCompDeviceHandle,
    container_hwnd: HWND,
) -> (Option<ComPtr>, Option<ComPtr>) {
    let Some(target) = dcomp_desktop_create_target_for_hwnd(device, container_hwnd) else {
        return (None, None);
    };
    let Some(visual) = dcomp_device_create_visual(device) else {
        let mut target = Some(target);
        let mut visual = None;
        detach_dcomp_target(&mut target, &mut visual, Some(device));
        return (None, None);
    };
    if dcomp_target_set_root(&target, visual.raw) < 0 || dcomp_device_commit(device) < 0 {
        let mut target = Some(target);
        let mut visual = Some(visual);
        detach_dcomp_target(&mut target, &mut visual, Some(device));
        return (None, None);
    }
    (Some(target), Some(visual))
}

unsafe extern "system" fn hybrid_host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: forwards all messages directly to `DefWindowProcW` without touching `UI.windows`.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn ensure_hybrid_host_class() -> Result<(), FormaError> {
    let res = *HYBRID_HOST_CLASS_REGISTERED.get_or_init(|| {
        let class_name = wide_nul(HYBRID_HOST_CLASS_NAME);
        // SAFETY: `GetModuleHandleW(null())` returns the current module handle with no side effects.
        let hinstance = unsafe { GetModuleHandleW(null()) };
        // SAFETY: `WNDCLASSW` is plain C data; all fields used by `RegisterClassW` are initialized below.
        let mut class: WNDCLASSW = unsafe { core::mem::zeroed() };
        class.lpfnWndProc = Some(hybrid_host_wnd_proc);
        class.hInstance = hinstance;
        class.lpszClassName = class_name.as_ptr();
        // SAFETY: `class` and its NUL-terminated UTF-16 `class_name` stay live across `RegisterClassW`.
        let atom = unsafe { RegisterClassW(&class) };
        if atom == 0 {
            // SAFETY: reads thread-local error immediately after `RegisterClassW` returned 0.
            let err = unsafe { GetLastError() };
            if err == ERROR_CLASS_ALREADY_EXISTS {
                Ok(())
            } else {
                Err(err)
            }
        } else {
            Ok(())
        }
    });
    res.map_err(|code| FormaError::Platform {
        code,
        message: format!("RegisterClassW({HYBRID_HOST_CLASS_NAME}) failed (win32 error {code})"),
    })
}

pub(crate) fn is_live_window(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    // SAFETY: `IsWindow` safely validates any candidate `HWND` value.
    unsafe { IsWindow(hwnd as HWND) != 0 }
}

pub(crate) fn create_hidden_hybrid_root() -> Result<OwnedHwnd, FormaError> {
    ensure_hybrid_host_class()?;
    let class_name = wide_nul(HYBRID_HOST_CLASS_NAME);
    // SAFETY: `GetModuleHandleW(null())` returns the current executable module handle.
    let hinstance = unsafe { GetModuleHandleW(null()) };
    // SAFETY: NUL-terminated UTF-16 class name is registered above; hidden popup has no parent or menu.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name.as_ptr(),
            null(),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        )
    };
    if hwnd.is_null() {
        return Err(win32_last_error("CreateWindowExW(hybrid root)"));
    }
    Ok(OwnedHwnd(hwnd))
}

pub(crate) fn try_create_dcomp_device() -> Option<DCompDeviceHandle> {
    let create_fn = ensure_win32_hybrid_libs().dcomp_create_device2?;
    let mut raw_dev: *mut core::ffi::c_void = null_mut();
    // SAFETY: `create_fn` is `DCompositionCreateDevice2`; `IID_IDCOMPOSITION_DESKTOP_DEVICE` matches `dcomp.h`; `raw_dev` is valid stack memory.
    let hr = unsafe { create_fn(null_mut(), &IID_IDCOMPOSITION_DESKTOP_DEVICE, &mut raw_dev) };
    if hr < 0 {
        return None;
    }
    ComPtr::from_raw(raw_dev).map(DCompDeviceHandle)
}

pub(crate) fn win32_hybrid_runtime_available() -> bool {
    ensure_win32_hybrid_libs().dcomp_create_device2.is_some()
}

fn visible_rect_i32(rect: forma_kernel::Rect) -> (i32, i32, i32, i32) {
    use crate::win32::hybrid::clamp_win32_coord;
    (
        clamp_win32_coord(rect.x),
        clamp_win32_coord(rect.y),
        clamp_win32_coord(rect.width).max(1),
        clamp_win32_coord(rect.height).max(1),
    )
}

fn apply_content_round_region(
    content_hwnd: HWND,
    cont_w: i32,
    cont_h: i32,
    clip_radius: f32,
    applied: &mut Option<(i32, i32, i32)>,
) -> Result<(), FormaError> {
    use crate::win32::hybrid::clamp_win32_coord;
    let diam = if clip_radius > 0.0 {
        clamp_win32_coord(clip_radius * 2.0).clamp(0, cont_w.min(cont_h))
    } else {
        0
    };
    let target = (diam > 0).then_some((cont_w, cont_h, diam));
    if *applied == target {
        return Ok(());
    }
    match target {
        Some((w, h, d)) => {
            // Win32 excludes right/bottom edges on `CreateRoundRectRgn`, so add +1 to match `(0, 0, w, h)`.
            // SAFETY: coordinates are clamped within `[-2^24, 2^24]` and dimensions are `>= 1`.
            let hrgn = unsafe { CreateRoundRectRgn(0, 0, w + 1, h + 1, d, d) };
            if hrgn.is_null() {
                return Err(win32_last_error("CreateRoundRectRgn"));
            }
            let guard = GdiRgnGuard(hrgn);
            // SAFETY: `content_hwnd` is verified live and `guard.0` is an owned HRGN transferred iff return != 0.
            let ok = unsafe { SetWindowRgn(content_hwnd, guard.0, 1) };
            if ok == 0 {
                return Err(win32_last_error("SetWindowRgn(content)"));
            }
            guard.disarm();
            *applied = Some((w, h, d));
        }
        None => {
            // SAFETY: `content_hwnd` is verified live; null HRGN clears the window region.
            let ok = unsafe { SetWindowRgn(content_hwnd, null_mut(), 1) };
            if ok == 0 {
                return Err(win32_last_error("SetWindowRgn(content clear)"));
            }
            *applied = None;
        }
    }
    Ok(())
}

fn apply_container_occlusion_region(
    container_hwnd: HWND,
    vis_x: i32,
    vis_y: i32,
    vis_w: i32,
    vis_h: i32,
    occluding_rects: &[forma_kernel::Rect],
    applied_set: &mut bool,
) -> Result<(), FormaError> {
    use crate::win32::hybrid::{clamp_win32_coord, clamp_win32_edge};
    let cutouts: Vec<(i32, i32, i32, i32)> = occluding_rects
        .iter()
        .filter_map(|occ| {
            // Subtract exact rounded `vis_x`/`vis_y` passed to `SetWindowPos` to prevent 1px drift.
            let left = clamp_win32_coord(occ.x).saturating_sub(vis_x);
            let top = clamp_win32_coord(occ.y).saturating_sub(vis_y);
            let right = clamp_win32_edge(occ.x, occ.width).saturating_sub(vis_x);
            let bottom = clamp_win32_edge(occ.y, occ.height).saturating_sub(vis_y);
            (right > left && bottom > top).then_some((left, top, right, bottom))
        })
        .collect();
    if cutouts.is_empty() {
        if *applied_set {
            // SAFETY: `container_hwnd` is verified live; null HRGN clears the window region.
            let ok = unsafe { SetWindowRgn(container_hwnd, null_mut(), 1) };
            if ok == 0 {
                return Err(win32_last_error("SetWindowRgn(container clear)"));
            }
            *applied_set = false;
        }
        return Ok(());
    }
    // SAFETY: `vis_w`/`vis_h` are clamped within `[1, 2^24]`.
    let base_raw = unsafe { CreateRectRgn(0, 0, vis_w, vis_h) };
    if base_raw.is_null() {
        return Err(win32_last_error("CreateRectRgn(container)"));
    }
    let base = GdiRgnGuard(base_raw);
    for (left, top, right, bottom) in cutouts {
        // SAFETY: cutout coordinates are clamped integers with `right > left && bottom > top`.
        let cut_raw = unsafe { CreateRectRgn(left, top, right, bottom) };
        if cut_raw.is_null() {
            return Err(win32_last_error("CreateRectRgn(occluder)"));
        }
        let cut = GdiRgnGuard(cut_raw);
        // SAFETY: both `base.0` and `cut.0` are live owned HRGNs; `NULLREGION` (1) is valid.
        let kind = unsafe { CombineRgn(base.0, base.0, cut.0, RGN_DIFF) };
        if kind == RGN_ERROR {
            return Err(win32_last_error("CombineRgn(RGN_DIFF)"));
        }
    }
    // SAFETY: `container_hwnd` is verified live and `base.0` transfers ownership iff return != 0.
    let ok = unsafe { SetWindowRgn(container_hwnd, base.0, 1) };
    if ok == 0 {
        return Err(win32_last_error("SetWindowRgn(container)"));
    }
    base.disarm();
    *applied_set = true;
    Ok(())
}

fn insert_after_hwnd(insert_after: Option<isize>) -> HWND {
    match insert_after {
        Some(raw) if is_live_window(raw) => raw as HWND,
        _ => HWND_TOP,
    }
}

pub(crate) fn win32_hybrid_mount(
    parent_hwnd: isize,
    geom: &crate::win32::hybrid::Win32HybridGeometry,
    insert_after: Option<isize>,
    mount_seq: u64,
    dcomp: Option<&DCompDeviceHandle>,
) -> Result<Win32HybridView, FormaError> {
    if !is_live_window(parent_hwnd) {
        return Err(FormaError::StaleNode);
    }
    ensure_hybrid_host_class()?;
    let class_name = wide_nul(HYBRID_HOST_CLASS_NAME);
    // SAFETY: `GetModuleHandleW(null())` returns the current module handle.
    let hinstance = unsafe { GetModuleHandleW(null()) };
    let (init_x, init_y, init_w, init_h) = if geom.hidden {
        (0, 0, 0, 0)
    } else {
        visible_rect_i32(geom.visible_rect)
    };
    // Create hidden first so child bounds, rounded/occlusion regions, and Z-order apply before reveal.
    // SAFETY: class is registered above; `parent_hwnd` was just validated via `IsWindow`.
    let container_raw = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            null(),
            WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            init_x,
            init_y,
            init_w,
            init_h,
            parent_hwnd as HWND,
            null_mut(),
            hinstance,
            null(),
        )
    };
    if container_raw.is_null() {
        return Err(win32_last_error("CreateWindowExW(hybrid container)"));
    }
    let container_hwnd = OwnedHwnd(container_raw);

    // SAFETY: `container_hwnd.0` is a live child window just created above.
    let content_raw = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            null(),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            init_w,
            init_h,
            container_hwnd.0,
            null_mut(),
            hinstance,
            null(),
        )
    };
    if content_raw.is_null() {
        return Err(win32_last_error("CreateWindowExW(hybrid content)"));
    }
    let content_hwnd = OwnedHwnd(content_raw);

    let mut applied_content_rgn = None;
    let mut applied_container_rgn_set = false;
    if !geom.hidden {
        use crate::win32::hybrid::clamp_win32_coord;
        let off_x = clamp_win32_coord(geom.content_offset.0);
        let off_y = clamp_win32_coord(geom.content_offset.1);
        let cont_w = clamp_win32_coord(geom.content_size.0).max(1);
        let cont_h = clamp_win32_coord(geom.content_size.1).max(1);
        // SAFETY: `content_hwnd.0` is live; positions content inside container without activating.
        let ok = unsafe {
            SetWindowPos(
                content_hwnd.0,
                HWND_TOP,
                off_x,
                off_y,
                cont_w,
                cont_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if ok == 0 {
            return Err(win32_last_error("SetWindowPos(hybrid content mount)"));
        }
        apply_content_round_region(
            content_hwnd.0,
            cont_w,
            cont_h,
            geom.clip_radius,
            &mut applied_content_rgn,
        )?;
        apply_container_occlusion_region(
            container_hwnd.0,
            init_x,
            init_y,
            init_w,
            init_h,
            &geom.occluding_rects,
            &mut applied_container_rgn_set,
        )?;
        // SAFETY: `content_hwnd.0` is live; parent container is still hidden so no unclipped flash occurs.
        unsafe {
            let _ = ShowWindow(content_hwnd.0, SW_SHOWNOACTIVATE);
        }
    }

    let show_flag = if geom.hidden { 0 } else { SWP_SHOWWINDOW };
    let z_anchor = insert_after_hwnd(insert_after);
    // SAFETY: `container_hwnd.0` is live; positions and sets Z-order without stealing focus.
    let ok = unsafe {
        SetWindowPos(
            container_hwnd.0,
            z_anchor,
            init_x,
            init_y,
            init_w,
            init_h,
            SWP_NOACTIVATE | show_flag,
        )
    };
    if ok == 0 {
        return Err(win32_last_error("SetWindowPos(hybrid container mount)"));
    }

    let (dcomp_target, dcomp_visual) = match dcomp {
        Some(device) => try_attach_dcomp(device, container_hwnd.0),
        None => (None, None),
    };

    Ok(Win32HybridView {
        dcomp_visual,
        dcomp_target,
        content_hwnd,
        container_hwnd,
        mount_seq,
        applied_content_rgn,
        applied_container_rgn_set,
        last_geom: geom.clone(),
    })
}

pub(crate) fn win32_hybrid_sync(
    view: &mut Win32HybridView,
    geom: &crate::win32::hybrid::Win32HybridGeometry,
    insert_after: Option<isize>,
) -> Result<(), FormaError> {
    if !is_live_window(view.container_hwnd.as_raw()) || !is_live_window(view.content_hwnd.as_raw())
    {
        return Err(FormaError::StaleNode);
    }
    if geom.hidden {
        // Hide without overwriting previous bounds/region to `1x1` or altering Z-order.
        // SAFETY: `content_hwnd.0` was verified live above.
        unsafe {
            let _ = ShowWindow(view.content_hwnd.0, SW_HIDE);
        }
        // SAFETY: `container_hwnd.0` was verified live above.
        let ok = unsafe {
            SetWindowPos(
                view.container_hwnd.0,
                HWND_TOP,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_HIDEWINDOW | SWP_NOACTIVATE,
            )
        };
        if ok == 0 {
            return Err(win32_last_error("SetWindowPos(hybrid hide)"));
        }
        view.last_geom.hidden = true;
        return Ok(());
    }

    use crate::win32::hybrid::clamp_win32_coord;
    let was_hidden = view.last_geom.hidden;
    let (vis_x, vis_y, vis_w, vis_h) = visible_rect_i32(geom.visible_rect);
    let off_x = clamp_win32_coord(geom.content_offset.0);
    let off_y = clamp_win32_coord(geom.content_offset.1);
    let cont_w = clamp_win32_coord(geom.content_size.0).max(1);
    let cont_h = clamp_win32_coord(geom.content_size.1).max(1);

    // SAFETY: `content_hwnd.0` was verified live above.
    let ok = unsafe {
        SetWindowPos(
            view.content_hwnd.0,
            HWND_TOP,
            off_x,
            off_y,
            cont_w,
            cont_h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    if ok == 0 {
        return Err(win32_last_error("SetWindowPos(hybrid content sync)"));
    }
    apply_content_round_region(
        view.content_hwnd.0,
        cont_w,
        cont_h,
        geom.clip_radius,
        &mut view.applied_content_rgn,
    )?;
    apply_container_occlusion_region(
        view.container_hwnd.0,
        vis_x,
        vis_y,
        vis_w,
        vis_h,
        &geom.occluding_rects,
        &mut view.applied_container_rgn_set,
    )?;
    if was_hidden {
        // SAFETY: `content_hwnd.0` was verified live above.
        unsafe {
            let _ = ShowWindow(view.content_hwnd.0, SW_SHOWNOACTIVATE);
        }
    }
    let show_flag = if was_hidden { SWP_SHOWWINDOW } else { 0 };
    let z_anchor = insert_after_hwnd(insert_after);
    // SAFETY: `container_hwnd.0` was verified live above.
    let ok = unsafe {
        SetWindowPos(
            view.container_hwnd.0,
            z_anchor,
            vis_x,
            vis_y,
            vis_w,
            vis_h,
            SWP_NOACTIVATE | show_flag,
        )
    };
    if ok == 0 {
        return Err(win32_last_error("SetWindowPos(hybrid container sync)"));
    }
    view.last_geom = geom.clone();
    Ok(())
}

pub(crate) fn win32_hybrid_reparent(
    view: &mut Win32HybridView,
    parent_hwnd: isize,
    insert_after: Option<isize>,
) -> Result<(), FormaError> {
    if !is_live_window(view.container_hwnd.as_raw()) || !is_live_window(parent_hwnd) {
        return Err(FormaError::StaleNode);
    }
    // SAFETY: clears thread-local last error so a null return from `SetParent` reports the exact failure code.
    unsafe {
        SetLastError(0);
    }
    // SAFETY: both `container_hwnd.0` and `parent_hwnd` were verified live above.
    let prev = unsafe { SetParent(view.container_hwnd.0, parent_hwnd as HWND) };
    if prev.is_null() {
        return Err(win32_last_error("SetParent(hybrid container)"));
    }
    let z_anchor = insert_after_hwnd(insert_after);
    // SAFETY: `container_hwnd.0` is live; preserves bounds while placing at exact sibling Z-order.
    let ok = unsafe {
        SetWindowPos(
            view.container_hwnd.0,
            z_anchor,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    if ok == 0 {
        let err = win32_last_error("SetWindowPos(hybrid reparent)");
        // Best-effort rollback so this view does not stay stranded on `parent_hwnd`.
        let restore_note = if is_live_window(prev as isize) {
            // SAFETY: clears thread-local error so rollback failure reports its exact Win32 code.
            unsafe {
                SetLastError(0);
            }
            // SAFETY: both `container_hwnd.0` and `prev` are verified live HWNDs.
            let restored = unsafe { SetParent(view.container_hwnd.0, prev) };
            if restored.is_null() {
                // SAFETY: reads thread-local error immediately after rollback `SetParent` returned null.
                let rb_code = unsafe { GetLastError() };
                Some(format!("rollback SetParent failed (win32 error {rb_code})"))
            } else {
                None
            }
        } else {
            Some("rollback SetParent skipped (previous parent no longer live)".to_owned())
        };
        return Err(match (err, restore_note) {
            (FormaError::Platform { code, message }, Some(note)) => FormaError::Platform {
                code,
                message: format!("{message}; {note}"),
            },
            (orig, _) => orig,
        });
    }
    Ok(())
}

pub(crate) fn win32_hybrid_unmount(mut view: Win32HybridView, dcomp: Option<&DCompDeviceHandle>) {
    detach_dcomp_target(&mut view.dcomp_target, &mut view.dcomp_visual, dcomp);
    // Dropping `view` now destroys `content_hwnd` then `container_hwnd`.
}

#[cfg(test)]
use windows_sys::Win32::Graphics::Gdi::{GetWindowRgnBox, MapWindowPoints};
#[cfg(test)]
use windows_sys::Win32::System::Threading::{GR_GDIOBJECTS, GR_USEROBJECTS, GetGuiResources};
#[cfg(test)]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GW_CHILD, GW_HWNDNEXT, GWL_STYLE, GetParent, GetWindow, GetWindowLongW, GetWindowRect,
    IsWindowVisible,
};

#[cfg(test)]
pub(crate) struct Win32HybridViewProbe {
    pub(crate) container_hwnd: isize,
    pub(crate) content_hwnd: isize,
    pub(crate) parent_hwnd: isize,
    pub(crate) container_alive: bool,
    pub(crate) content_alive: bool,
    pub(crate) container_visible_style: bool,
    pub(crate) container_window_visible: bool,
    pub(crate) container_rect_in_parent: (i32, i32, i32, i32),
    pub(crate) content_rect_in_container: (i32, i32, i32, i32),
    pub(crate) container_rgn_kind: i32,
    pub(crate) content_rgn_kind: i32,
    pub(crate) content_rgn_box: (i32, i32, i32, i32),
}

#[cfg(test)]
fn rect_in_parent(child: HWND, parent: HWND) -> (i32, i32, i32, i32) {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `child` and `parent` are valid HWNDs and `pts` is a valid stack array of 2 `POINT`s.
    unsafe {
        if GetWindowRect(child, &mut r) == 0 {
            return (0, 0, 0, 0);
        }
        let mut pts = [
            POINT {
                x: r.left,
                y: r.top,
            },
            POINT {
                x: r.right,
                y: r.bottom,
            },
        ];
        let _ = MapWindowPoints(null_mut(), parent, pts.as_mut_ptr(), 2);
        (pts[0].x, pts[0].y, pts[1].x, pts[1].y)
    }
}

#[cfg(test)]
fn window_rgn_info(hwnd: HWND) -> (i32, (i32, i32, i32, i32)) {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `hwnd` is a valid window and `r` is valid stack memory.
    let kind = unsafe { GetWindowRgnBox(hwnd, &mut r) };
    (kind, (r.left, r.top, r.right, r.bottom))
}

#[cfg(test)]
pub(crate) fn probe_hybrid_view(view: &Win32HybridView) -> Win32HybridViewProbe {
    let container = view.container_hwnd.0;
    let content = view.content_hwnd.0;
    // SAFETY: queries window metadata for live handles owned by `view`.
    let (parent, style, win_visible) = unsafe {
        (
            GetParent(container),
            GetWindowLongW(container, GWL_STYLE) as u32,
            IsWindowVisible(container) != 0,
        )
    };
    let (container_rgn_kind, _) = window_rgn_info(container);
    let (content_rgn_kind, content_rgn_box) = window_rgn_info(content);
    Win32HybridViewProbe {
        container_hwnd: container as isize,
        content_hwnd: content as isize,
        parent_hwnd: parent as isize,
        container_alive: is_live_window(container as isize),
        content_alive: is_live_window(content as isize),
        container_visible_style: (style & WS_VISIBLE) != 0,
        container_window_visible: win_visible,
        container_rect_in_parent: rect_in_parent(container, parent),
        content_rect_in_container: rect_in_parent(content, container),
        container_rgn_kind,
        content_rgn_kind,
        content_rgn_box,
    }
}

#[cfg(test)]
pub(crate) fn hybrid_child_z_order(parent_hwnd: isize) -> Vec<isize> {
    let mut result = Vec::new();
    // SAFETY: walks immediate children of `parent_hwnd` in topmost-to-bottommost order.
    let mut child = unsafe { GetWindow(parent_hwnd as HWND, GW_CHILD) };
    while !child.is_null() {
        result.push(child as isize);
        // SAFETY: `child` is a valid sibling returned by `GetWindow`.
        child = unsafe { GetWindow(child, GW_HWNDNEXT) };
    }
    result
}

#[cfg(test)]
pub(crate) fn is_raw_hwnd_alive(hwnd: isize) -> bool {
    is_live_window(hwnd)
}

#[cfg(test)]
pub(crate) fn gui_resource_counts() -> (u32, u32) {
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle valid for `GetGuiResources`.
    unsafe {
        let proc_handle = GetCurrentProcess();
        (
            GetGuiResources(proc_handle, GR_USEROBJECTS),
            GetGuiResources(proc_handle, GR_GDIOBJECTS),
        )
    }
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

fn alloc_hglobal(bytes: &[u8]) -> Result<*mut core::ffi::c_void, FormaError> {
    if bytes.is_empty() {
        return Err(FormaError::InvalidOperation {
            reason: "cannot allocate empty HGLOBAL".to_owned(),
        });
    }
    // SAFETY: allocates moveable global memory and copies `bytes` under RAII GlobalLockGuard.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if mem.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: "GlobalAlloc failed".to_owned(),
            });
        }
        let dst = GlobalLock(mem).cast::<u8>();
        if dst.is_null() {
            let _ = GlobalFree(mem);
            return Err(FormaError::InvalidOperation {
                reason: "GlobalLock failed".to_owned(),
            });
        }
        let _lock = GlobalLockGuard { handle: mem };
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
        Ok(mem)
    }
}

/// 读取 Win32 富剪贴板载荷（单次 `OpenClipboard` 读取 `CF_UNICODETEXT` / `HTML Format` / `CF_DIBV5|CF_DIB` / `CF_HDROP`）。
pub(crate) fn read_clipboard_payload(hwnd: isize) -> Option<ClipboardPayload> {
    // SAFETY: clipboard and every GlobalLock are guarded by RAII Drop guards; GlobalSize bounds all reads.
    unsafe {
        if OpenClipboard(hwnd as HWND) == 0 {
            return None;
        }
        let _clipboard_guard = ClipboardGuard;
        let mut payload = ClipboardPayload::default();

        let txt_h = GetClipboardData(CF_UNICODETEXT);
        if !txt_h.is_null()
            && let Some(bytes) =
                read_hglobal_bytes(txt_h, MAX_CLIPBOARD_BYTES.saturating_mul(2) + 2)
        {
            let mut units = Vec::with_capacity(bytes.len() / 2);
            for chunk in bytes.as_chunks::<2>().0 {
                let u = u16::from_le_bytes(*chunk);
                if u == 0 {
                    break;
                }
                units.push(u);
            }
            payload.plain_text = crate::win32::decode::decode_clipboard_utf16_units(&units);
        }

        let cf_html = register_html_format();
        if cf_html != 0 {
            let html_h = GetClipboardData(cf_html);
            if !html_h.is_null()
                && let Some(bytes) = read_hglobal_bytes(html_h, MAX_CLIPBOARD_HTML_WIRE_BYTES)
                && let Ok(html) = crate::common::clipboard_codec::decode_cf_html(&bytes)
            {
                payload.html = Some(html);
            }
        }

        let mut img_h = GetClipboardData(u32::from(CF_DIBV5));
        if img_h.is_null() {
            img_h = GetClipboardData(u32::from(CF_DIB));
        }
        if !img_h.is_null()
            && let Some(bytes) = read_hglobal_bytes(img_h, MAX_CLIPBOARD_IMAGE_WIRE_BYTES)
            && let Ok(img) = crate::common::clipboard_codec::decode_dib(&bytes)
        {
            payload.image_rgba = Some(img);
        }

        let hdrop_h = GetClipboardData(u32::from(CF_HDROP));
        if !hdrop_h.is_null() {
            payload.file_uris = read_hdrop_uris(hdrop_h);
        }

        (!payload.is_empty()).then_some(payload)
    }
}

fn encode_clipboard_payload_formats(
    payload: &ClipboardPayload,
) -> Result<Vec<(u32, Vec<u8>)>, FormaError> {
    let mut formats: Vec<(u32, Vec<u8>)> = Vec::new();
    if let Some(text) = payload.plain_text.as_deref() {
        let units = wide(text);
        let mut bytes = Vec::with_capacity(units.len() * 2);
        for u in units {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        formats.push((CF_UNICODETEXT, bytes));
    }
    if let Some(html) = payload.html.as_deref() {
        let cf_html = register_html_format();
        if cf_html == 0 {
            return Err(FormaError::InvalidOperation {
                reason: "RegisterClipboardFormatW(HTML Format) failed".to_owned(),
            });
        }
        let mut bytes = crate::common::clipboard_codec::encode_cf_html(html)?;
        bytes.push(0);
        formats.push((cf_html, bytes));
    }
    if let Some(img) = payload.image_rgba.as_ref() {
        let bytes = crate::common::clipboard_codec::encode_dib_v5(img)?;
        formats.push((u32::from(CF_DIBV5), bytes));
    }
    if !payload.file_uris.is_empty() {
        let hdr_len = core::mem::size_of::<DROPFILES>();
        let mut bytes = vec![0u8; hdr_len];
        let hdr = DROPFILES {
            pFiles: hdr_len as u32,
            pt: POINT { x: 0, y: 0 },
            fNC: 0,
            fWide: 1,
        };
        // SAFETY: `DROPFILES` is `#[repr(C)]` POD; copying into `bytes[..hdr_len]`.
        unsafe {
            core::ptr::copy_nonoverlapping(
                (&raw const hdr).cast::<u8>(),
                bytes.as_mut_ptr(),
                hdr_len,
            );
        }
        for uri in &payload.file_uris {
            let Some(path) = crate::common::clipboard_codec::file_uri_to_local_path(uri, true)
            else {
                return Err(FormaError::InvalidOperation {
                    reason: format!("unsupported non-local URI for CF_HDROP: {uri}"),
                });
            };
            for u in wide(&path) {
                bytes.extend_from_slice(&u.to_le_bytes());
            }
        }
        bytes.extend_from_slice(&0u16.to_le_bytes()); // double-NUL terminator
        formats.push((u32::from(CF_HDROP), bytes));
    }
    Ok(formats)
}

fn free_staged_hglobals(items: &mut Vec<(u32, *mut core::ffi::c_void)>) {
    for (_, h) in items.drain(..) {
        // SAFETY: only frees untransferred handles still owned by this staging buffer.
        unsafe {
            let _ = GlobalFree(h);
        }
    }
}

fn stage_clipboard_payload_hglobals(
    payload: &ClipboardPayload,
) -> Result<Vec<(u32, *mut core::ffi::c_void)>, FormaError> {
    let encoded = encode_clipboard_payload_formats(payload)?;
    let mut staged: Vec<(u32, *mut core::ffi::c_void)> = Vec::with_capacity(encoded.len());
    for (fmt, bytes) in encoded {
        match alloc_hglobal(&bytes) {
            Ok(h) => staged.push((fmt, h)),
            Err(e) => {
                free_staged_hglobals(&mut staged);
                return Err(e);
            }
        }
    }
    Ok(staged)
}

/// 原子写入 Win32 富剪贴板载荷（所有 `HGLOBAL` 预分配成功后才调用 `OpenClipboard`/`EmptyClipboard`）。
pub(crate) fn write_clipboard_payload(
    hwnd: isize,
    payload: &ClipboardPayload,
    authorized: bool,
) -> Result<(), FormaError> {
    crate::guard_clipboard_payload_write(authorized, payload)?;
    let mut staged = stage_clipboard_payload_hglobals(payload)?;

    // SAFETY: all handles are staged prior to OpenClipboard/EmptyClipboard.
    unsafe {
        if OpenClipboard(hwnd as HWND) == 0 {
            free_staged_hglobals(&mut staged);
            return Err(FormaError::InvalidOperation {
                reason: "OpenClipboard failed".to_owned(),
            });
        }
        let _clipboard_guard = ClipboardGuard;
        let _ = EmptyClipboard();
        let mut iter = staged.into_iter();
        while let Some((fmt, h)) = iter.next() {
            if SetClipboardData(fmt, h).is_null() {
                let _ = GlobalFree(h);
                for (_, rem) in iter {
                    let _ = GlobalFree(rem);
                }
                return Err(FormaError::InvalidOperation {
                    reason: format!("SetClipboardData({fmt}) failed"),
                });
            }
        }
    }
    Ok(())
}

const IID_IDATAOBJECT: GUID = GUID::from_u128(0x0000_010E_0000_0000_C000_0000_0000_0046);
const IID_IDROPSOURCE: GUID = GUID::from_u128(0x0000_0121_0000_0000_C000_0000_0000_0046);
const IID_IENUMFORMATETC: GUID = GUID::from_u128(0x0000_0103_0000_0000_C000_0000_0000_0046);
const MK_LBUTTON_FLAG: u32 = 0x0001;

#[repr(C)]
struct IEnumFormatEtcVtbl {
    query_interface: unsafe extern "system" fn(
        *mut OutboundEnumFormatEtc,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut OutboundEnumFormatEtc) -> u32,
    release: unsafe extern "system" fn(*mut OutboundEnumFormatEtc) -> u32,
    next: unsafe extern "system" fn(
        *mut OutboundEnumFormatEtc,
        u32,
        *mut FORMATETC,
        *mut u32,
    ) -> HRESULT,
    skip: unsafe extern "system" fn(*mut OutboundEnumFormatEtc, u32) -> HRESULT,
    reset: unsafe extern "system" fn(*mut OutboundEnumFormatEtc) -> HRESULT,
    clone_enum: unsafe extern "system" fn(
        *mut OutboundEnumFormatEtc,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
}

#[repr(C)]
struct OutboundEnumFormatEtc {
    vtbl: *const IEnumFormatEtcVtbl,
    refs: AtomicU32,
    formats: Vec<u32>,
    cursor: Cell<usize>,
}

static OUTBOUND_ENUM_FORMATETC_VTBL: IEnumFormatEtcVtbl = IEnumFormatEtcVtbl {
    query_interface: enum_fmt_query_interface,
    add_ref: enum_fmt_add_ref,
    release: enum_fmt_release,
    next: enum_fmt_next,
    skip: enum_fmt_skip,
    reset: enum_fmt_reset,
    clone_enum: enum_fmt_clone,
};

fn make_formatetc(cf: u32) -> FORMATETC {
    FORMATETC {
        cfFormat: cf as u16,
        ptd: null_mut(),
        dwAspect: DVASPECT_CONTENT,
        lindex: -1,
        tymed: TYMED_HGLOBAL as u32,
    }
}

unsafe extern "system" fn enum_fmt_query_interface(
    this: *mut OutboundEnumFormatEtc,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` is non-null and writable per COM contract.
    unsafe { *ppv = null_mut() };
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    // SAFETY: `riid` is non-null per COM contract.
    let iid = unsafe { *riid };
    if guid_eq(&iid, &IID_IUNKNOWN) || guid_eq(&iid, &IID_IENUMFORMATETC) {
        // SAFETY: `this` is valid and `ppv` is writable.
        unsafe {
            let _ = enum_fmt_add_ref(this);
            *ppv = this.cast();
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn enum_fmt_add_ref(this: *mut OutboundEnumFormatEtc) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: `this` is a live `Box<OutboundEnumFormatEtc>` COM object.
    unsafe { (*this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn enum_fmt_release(this: *mut OutboundEnumFormatEtc) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: matching refcount decrement with Acquire fence before reclaiming allocation.
    let prev = unsafe { (*this).refs.fetch_sub(1, Ordering::Release) };
    if prev == 1 {
        fence(Ordering::Acquire);
        // SAFETY: refcount reached 0; sole remaining owner drops the Box.
        unsafe {
            drop(Box::from_raw(this));
        }
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn enum_fmt_next(
    this: *mut OutboundEnumFormatEtc,
    celt: u32,
    rgelt: *mut FORMATETC,
    pcelt_fetched: *mut u32,
) -> HRESULT {
    if this.is_null() || (celt > 0 && rgelt.is_null()) || (celt > 1 && pcelt_fetched.is_null()) {
        return E_POINTER;
    }
    // SAFETY: `this` is a valid live `OutboundEnumFormatEtc`.
    let obj = unsafe { &*this };
    let mut fetched = 0u32;
    let mut idx = obj.cursor.get();
    while fetched < celt && idx < obj.formats.len() {
        // SAFETY: caller guarantees `rgelt` holds at least `celt` elements.
        unsafe {
            rgelt
                .add(fetched as usize)
                .write(make_formatetc(obj.formats[idx]));
        }
        idx += 1;
        fetched += 1;
    }
    obj.cursor.set(idx);
    if !pcelt_fetched.is_null() {
        // SAFETY: caller provided writable `pcelt_fetched`.
        unsafe { *pcelt_fetched = fetched };
    }
    if fetched == celt { S_OK } else { S_FALSE }
}

unsafe extern "system" fn enum_fmt_skip(this: *mut OutboundEnumFormatEtc, celt: u32) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a valid live `OutboundEnumFormatEtc`.
    let obj = unsafe { &*this };
    let next = obj.cursor.get().saturating_add(celt as usize);
    if next <= obj.formats.len() {
        obj.cursor.set(next);
        S_OK
    } else {
        obj.cursor.set(obj.formats.len());
        S_FALSE
    }
}

unsafe extern "system" fn enum_fmt_reset(this: *mut OutboundEnumFormatEtc) -> HRESULT {
    if this.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a valid live `OutboundEnumFormatEtc`.
    unsafe { (*this).cursor.set(0) };
    S_OK
}

unsafe extern "system" fn enum_fmt_clone(
    this: *mut OutboundEnumFormatEtc,
    ppenum: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if ppenum.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppenum` is non-null and writable.
    unsafe { *ppenum = null_mut() };
    if this.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is a valid live `OutboundEnumFormatEtc`.
    let src = unsafe { &*this };
    let cloned = Box::into_raw(Box::new(OutboundEnumFormatEtc {
        vtbl: &OUTBOUND_ENUM_FORMATETC_VTBL,
        refs: AtomicU32::new(1),
        formats: src.formats.clone(),
        cursor: Cell::new(src.cursor.get()),
    }));
    // SAFETY: `ppenum` is writable.
    unsafe { *ppenum = cloned.cast() };
    S_OK
}

/// Full 12-slot COM `IDataObject` vtable in exact `objidl.h` ABI order.
#[repr(C)]
struct OutboundDataObjectVtbl {
    query_interface: unsafe extern "system" fn(
        *mut OutboundDataObject,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut OutboundDataObject) -> u32,
    release: unsafe extern "system" fn(*mut OutboundDataObject) -> u32,
    get_data: unsafe extern "system" fn(
        *mut OutboundDataObject,
        *const FORMATETC,
        *mut STGMEDIUM,
    ) -> HRESULT,
    get_data_here: unsafe extern "system" fn(
        *mut OutboundDataObject,
        *const FORMATETC,
        *mut STGMEDIUM,
    ) -> HRESULT,
    query_get_data: unsafe extern "system" fn(*mut OutboundDataObject, *const FORMATETC) -> HRESULT,
    get_canonical_format_etc: unsafe extern "system" fn(
        *mut OutboundDataObject,
        *const FORMATETC,
        *mut FORMATETC,
    ) -> HRESULT,
    set_data: unsafe extern "system" fn(
        *mut OutboundDataObject,
        *const FORMATETC,
        *const STGMEDIUM,
        BOOL,
    ) -> HRESULT,
    enum_format_etc: unsafe extern "system" fn(
        *mut OutboundDataObject,
        u32,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    d_advise: unsafe extern "system" fn(
        *mut OutboundDataObject,
        *const FORMATETC,
        u32,
        *mut core::ffi::c_void,
        *mut u32,
    ) -> HRESULT,
    d_unadvise: unsafe extern "system" fn(*mut OutboundDataObject, u32) -> HRESULT,
    enum_d_advise:
        unsafe extern "system" fn(*mut OutboundDataObject, *mut *mut core::ffi::c_void) -> HRESULT,
}

#[repr(C)]
struct OutboundDataObject {
    vtbl: *const OutboundDataObjectVtbl,
    refs: AtomicU32,
    formats: Vec<(u32, Vec<u8>)>,
}

static OUTBOUND_DATA_OBJECT_VTBL: OutboundDataObjectVtbl = OutboundDataObjectVtbl {
    query_interface: odo_query_interface,
    add_ref: odo_add_ref,
    release: odo_release,
    get_data: odo_get_data,
    get_data_here: odo_get_data_here,
    query_get_data: odo_query_get_data,
    get_canonical_format_etc: odo_get_canonical_format_etc,
    set_data: odo_set_data,
    enum_format_etc: odo_enum_format_etc,
    d_advise: odo_d_advise,
    d_unadvise: odo_d_unadvise,
    enum_d_advise: odo_enum_d_advise,
};

unsafe extern "system" fn odo_query_interface(
    this: *mut OutboundDataObject,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` is non-null and writable.
    unsafe { *ppv = null_mut() };
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    // SAFETY: `riid` is non-null per COM contract.
    let iid = unsafe { *riid };
    if guid_eq(&iid, &IID_IUNKNOWN) || guid_eq(&iid, &IID_IDATAOBJECT) {
        // SAFETY: `this` is valid and `ppv` is writable.
        unsafe {
            let _ = odo_add_ref(this);
            *ppv = this.cast();
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn odo_add_ref(this: *mut OutboundDataObject) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: `this` is a valid live `OutboundDataObject`.
    unsafe { (*this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn odo_release(this: *mut OutboundDataObject) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: Release/Acquire fence synchronizes drop across threads per COM contract.
    let prev = unsafe { (*this).refs.fetch_sub(1, Ordering::Release) };
    if prev == 1 {
        fence(Ordering::Acquire);
        // SAFETY: refcount reached 0; sole owner reclaims allocation.
        unsafe {
            drop(Box::from_raw(this));
        }
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn odo_get_data(
    this: *mut OutboundDataObject,
    pformatetc: *const FORMATETC,
    pmedium: *mut STGMEDIUM,
) -> HRESULT {
    if this.is_null() || pformatetc.is_null() || pmedium.is_null() {
        return E_POINTER;
    }
    // SAFETY: caller provides writable `pmedium` and readable `pformatetc`.
    unsafe {
        *pmedium = STGMEDIUM {
            tymed: 0,
            u: STGMEDIUM_0 {
                hGlobal: null_mut(),
            },
            pUnkForRelease: null_mut(),
        };
    }
    // SAFETY: pointers checked non-null above.
    let (obj, fe) = unsafe { (&*this, &*pformatetc) };
    if fe.dwAspect != DVASPECT_CONTENT || (fe.tymed & (TYMED_HGLOBAL as u32)) == 0 {
        return DV_E_FORMATETC;
    }
    let Some((_, bytes)) = obj
        .formats
        .iter()
        .find(|(cf, _)| *cf == u32::from(fe.cfFormat))
    else {
        return DV_E_FORMATETC;
    };
    // Unconditional fresh HGLOBAL clone per GetData so pUnkForRelease=null never UAFs/double-frees.
    let Ok(hglobal) = alloc_hglobal(bytes) else {
        return E_OUTOFMEMORY;
    };
    // SAFETY: `pmedium` is non-null and writable; ownership transfers to caller with null punk.
    unsafe {
        *pmedium = STGMEDIUM {
            tymed: TYMED_HGLOBAL as u32,
            u: STGMEDIUM_0 { hGlobal: hglobal },
            pUnkForRelease: null_mut(),
        };
    }
    S_OK
}

unsafe extern "system" fn odo_get_data_here(
    _this: *mut OutboundDataObject,
    _pformatetc: *const FORMATETC,
    _pmedium: *mut STGMEDIUM,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn odo_query_get_data(
    this: *mut OutboundDataObject,
    pformatetc: *const FORMATETC,
) -> HRESULT {
    if this.is_null() || pformatetc.is_null() {
        return E_POINTER;
    }
    // SAFETY: non-null pointers checked above.
    let (obj, fe) = unsafe { (&*this, &*pformatetc) };
    if fe.dwAspect != DVASPECT_CONTENT || (fe.tymed & (TYMED_HGLOBAL as u32)) == 0 {
        return DV_E_FORMATETC;
    }
    if obj
        .formats
        .iter()
        .any(|(cf, _)| *cf == u32::from(fe.cfFormat))
    {
        S_OK
    } else {
        DV_E_FORMATETC
    }
}

unsafe extern "system" fn odo_get_canonical_format_etc(
    _this: *mut OutboundDataObject,
    pformatetc_in: *const FORMATETC,
    pformatetc_out: *mut FORMATETC,
) -> HRESULT {
    if pformatetc_in.is_null() || pformatetc_out.is_null() {
        return E_POINTER;
    }
    // SAFETY: both pointers are non-null per check above.
    unsafe {
        *pformatetc_out = *pformatetc_in;
        (*pformatetc_out).ptd = null_mut();
    }
    DATA_S_SAMEFORMATETC
}

unsafe extern "system" fn odo_set_data(
    _this: *mut OutboundDataObject,
    _pformatetc: *const FORMATETC,
    _pmedium: *const STGMEDIUM,
    _f_release: BOOL,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn odo_enum_format_etc(
    this: *mut OutboundDataObject,
    dw_direction: u32,
    ppenum: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if ppenum.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppenum` is non-null and writable.
    unsafe { *ppenum = null_mut() };
    if this.is_null() {
        return E_POINTER;
    }
    if dw_direction != DATADIR_GET as u32 {
        return E_NOTIMPL;
    }
    // SAFETY: `this` is a valid live `OutboundDataObject`.
    let obj = unsafe { &*this };
    let formats: Vec<u32> = obj.formats.iter().map(|(cf, _)| *cf).collect();
    let enumerator = Box::into_raw(Box::new(OutboundEnumFormatEtc {
        vtbl: &OUTBOUND_ENUM_FORMATETC_VTBL,
        refs: AtomicU32::new(1),
        formats,
        cursor: Cell::new(0),
    }));
    // SAFETY: `ppenum` is non-null and writable.
    unsafe { *ppenum = enumerator.cast() };
    S_OK
}

unsafe extern "system" fn odo_d_advise(
    _this: *mut OutboundDataObject,
    _pformatetc: *const FORMATETC,
    _advf: u32,
    _padv_sink: *mut core::ffi::c_void,
    _pdw_connection: *mut u32,
) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

unsafe extern "system" fn odo_d_unadvise(_this: *mut OutboundDataObject, _dw_conn: u32) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

unsafe extern "system" fn odo_enum_d_advise(
    _this: *mut OutboundDataObject,
    ppenum: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if !ppenum.is_null() {
        // SAFETY: `ppenum` checked non-null.
        unsafe { *ppenum = null_mut() };
    }
    OLE_E_ADVISENOTSUPPORTED
}

/// Full 5-slot COM `IDropSource` vtable in exact `oleidl.h` ABI order.
#[repr(C)]
struct OutboundDropSourceVtbl {
    query_interface: unsafe extern "system" fn(
        *mut OutboundDropSource,
        *const GUID,
        *mut *mut core::ffi::c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut OutboundDropSource) -> u32,
    release: unsafe extern "system" fn(*mut OutboundDropSource) -> u32,
    query_continue_drag: unsafe extern "system" fn(*mut OutboundDropSource, BOOL, u32) -> HRESULT,
    give_feedback: unsafe extern "system" fn(*mut OutboundDropSource, u32) -> HRESULT,
}

#[repr(C)]
struct OutboundDropSource {
    vtbl: *const OutboundDropSourceVtbl,
    refs: AtomicU32,
}

static OUTBOUND_DROP_SOURCE_VTBL: OutboundDropSourceVtbl = OutboundDropSourceVtbl {
    query_interface: ods_query_interface,
    add_ref: ods_add_ref,
    release: ods_release,
    query_continue_drag: ods_query_continue_drag,
    give_feedback: ods_give_feedback,
};

unsafe extern "system" fn ods_query_interface(
    this: *mut OutboundDropSource,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    // SAFETY: `ppv` is non-null and writable.
    unsafe { *ppv = null_mut() };
    if this.is_null() || riid.is_null() {
        return E_POINTER;
    }
    // SAFETY: `riid` is non-null per COM contract.
    let iid = unsafe { *riid };
    if guid_eq(&iid, &IID_IUNKNOWN) || guid_eq(&iid, &IID_IDROPSOURCE) {
        // SAFETY: `this` is valid and `ppv` is writable.
        unsafe {
            let _ = ods_add_ref(this);
            *ppv = this.cast();
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn ods_add_ref(this: *mut OutboundDropSource) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: `this` is a valid live `OutboundDropSource`.
    unsafe { (*this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn ods_release(this: *mut OutboundDropSource) -> u32 {
    if this.is_null() {
        return 0;
    }
    // SAFETY: Release/Acquire fence synchronizes drop across threads per COM contract.
    let prev = unsafe { (*this).refs.fetch_sub(1, Ordering::Release) };
    if prev == 1 {
        fence(Ordering::Acquire);
        // SAFETY: refcount reached 0; sole owner reclaims allocation.
        unsafe {
            drop(Box::from_raw(this));
        }
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn ods_query_continue_drag(
    _this: *mut OutboundDropSource,
    f_escape_pressed: BOOL,
    grf_key_state: u32,
) -> HRESULT {
    if f_escape_pressed != 0 {
        DRAGDROP_S_CANCEL
    } else if (grf_key_state & MK_LBUTTON_FLAG) == 0 {
        DRAGDROP_S_DROP
    } else {
        S_OK
    }
}

unsafe extern "system" fn ods_give_feedback(
    _this: *mut OutboundDropSource,
    _dw_effect: u32,
) -> HRESULT {
    DRAGDROP_S_USEDEFAULTCURSORS
}

/// Initiate a synchronous Win32 OLE `DoDragDrop` session carrying `payload` (`SPEC-V5-06-R4`).
pub(crate) fn start_drag(payload: &ClipboardPayload) -> Result<(), FormaError> {
    crate::common::drag_drop::validate_outbound_drag_payload(payload)?;
    if !OleInitGuard::ensure_on_thread() {
        return Err(forma_runtime::capability_denied(
            "drag_drop",
            "OLE STA apartment unavailable or RPC_E_CHANGED_MODE",
        ));
    }
    let formats = encode_clipboard_payload_formats(payload)?;
    let data_obj = Box::into_raw(Box::new(OutboundDataObject {
        vtbl: &OUTBOUND_DATA_OBJECT_VTBL,
        refs: AtomicU32::new(1),
        formats,
    }));
    let drop_src = Box::into_raw(Box::new(OutboundDropSource {
        vtbl: &OUTBOUND_DROP_SOURCE_VTBL,
        refs: AtomicU32::new(1),
    }));
    let mut effect = 0u32;
    // SAFETY: `data_obj` and `drop_src` are valid refcounted COM objects implementing full
    // `IDataObject` (12 slots) and `IDropSource` (5 slots) vtables on an initialized STA thread.
    let hr = unsafe {
        DoDragDrop(
            data_obj.cast(),
            drop_src.cast(),
            DROPEFFECT_COPY,
            &mut effect,
        )
    };
    // SAFETY: release our initial owning reference to both COM objects.
    unsafe {
        let _ = odo_release(data_obj);
        let _ = ods_release(drop_src);
    }
    if hr == DRAGDROP_S_DROP || hr == DRAGDROP_S_CANCEL {
        Ok(())
    } else {
        Err(FormaError::InvalidOperation {
            reason: format!("DoDragDrop failed with HRESULT 0x{:08x}", hr as u32),
        })
    }
}

/// Non-blocking COM contract probe for `tests/win32_clipboard.rs` verifying fresh `HGLOBAL`
/// clones on repeated `GetData`, `EnumFormatEtc::Next`, and `IDropSource::QueryContinueDrag`.
#[doc(hidden)]
pub fn probe_outbound_drag_object(payload: &ClipboardPayload) -> Result<bool, FormaError> {
    crate::common::drag_drop::validate_outbound_drag_payload(payload)?;
    let formats = encode_clipboard_payload_formats(payload)?;
    let expected_count = formats.len();
    let data_obj = Box::into_raw(Box::new(OutboundDataObject {
        vtbl: &OUTBOUND_DATA_OBJECT_VTBL,
        refs: AtomicU32::new(1),
        formats,
    }));
    let drop_src = Box::into_raw(Box::new(OutboundDropSource {
        vtbl: &OUTBOUND_DROP_SOURCE_VTBL,
        refs: AtomicU32::new(1),
    }));
    let mut ok = true;
    // SAFETY: both objects are newly created valid COM pointers owned by this probe.
    unsafe {
        let mut enum_ptr: *mut core::ffi::c_void = null_mut();
        if odo_enum_format_etc(data_obj, DATADIR_GET as u32, &mut enum_ptr) != S_OK
            || enum_ptr.is_null()
        {
            ok = false;
        } else {
            let enum_obj = enum_ptr.cast::<OutboundEnumFormatEtc>();
            let mut fetched = 0u32;
            let mut list = vec![make_formatetc(0); expected_count];
            let hr = enum_fmt_next(
                enum_obj,
                expected_count as u32,
                list.as_mut_ptr(),
                &mut fetched,
            );
            if hr != S_OK || fetched as usize != expected_count {
                ok = false;
            }
            if expected_count > 0 {
                let mut m1 = STGMEDIUM {
                    tymed: 0,
                    u: STGMEDIUM_0 {
                        hGlobal: null_mut(),
                    },
                    pUnkForRelease: null_mut(),
                };
                let mut m2 = STGMEDIUM {
                    tymed: 0,
                    u: STGMEDIUM_0 {
                        hGlobal: null_mut(),
                    },
                    pUnkForRelease: null_mut(),
                };
                let h1 = odo_get_data(data_obj, &list[0], &mut m1);
                let h2 = odo_get_data(data_obj, &list[0], &mut m2);
                if h1 != S_OK || h2 != S_OK || m1.u.hGlobal == m2.u.hGlobal {
                    ok = false;
                }
                if h1 == S_OK {
                    let _ = StgMediumGuard(m1);
                }
                if h2 == S_OK {
                    let _ = StgMediumGuard(m2);
                }
            }
            let _ = enum_fmt_release(enum_obj);
        }
        if ods_query_continue_drag(drop_src, 1, MK_LBUTTON_FLAG) != DRAGDROP_S_CANCEL
            || ods_query_continue_drag(drop_src, 0, 0) != DRAGDROP_S_DROP
            || ods_query_continue_drag(drop_src, 0, MK_LBUTTON_FLAG) != S_OK
        {
            ok = false;
        }
        let _ = odo_release(data_obj);
        let _ = ods_release(drop_src);
    }
    Ok(ok)
}

/// 仅供 `tests/win32_clipboard.rs` 验证 `IDropTarget` 虚表序列与 `pdwEffect` 空指针守卫。
pub(crate) fn probe_drop_target_sequence(
    hwnd: isize,
    window_id: u64,
    uris: &[String],
    x: i32,
    y: i32,
) -> Result<(), FormaError> {
    let hdr_len = core::mem::size_of::<DROPFILES>();
    let mut hdrop_bytes = vec![0u8; hdr_len];
    let hdr = DROPFILES {
        pFiles: hdr_len as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: 0,
        fWide: 1,
    };
    // SAFETY: `DROPFILES` is POD copied into a correctly sized buffer.
    unsafe {
        core::ptr::copy_nonoverlapping(
            (&raw const hdr).cast::<u8>(),
            hdrop_bytes.as_mut_ptr(),
            hdr_len,
        );
    }
    for uri in uris {
        let local =
            crate::common::clipboard_codec::file_uri_to_local_path(uri, true).ok_or_else(|| {
                FormaError::InvalidOperation {
                    reason: format!("invalid URI for Win32 mock CF_HDROP: {uri}"),
                }
            })?;
        for u in wide(&local) {
            hdrop_bytes.extend_from_slice(&u.to_le_bytes());
        }
    }
    hdrop_bytes.extend_from_slice(&0u16.to_le_bytes());

    #[repr(C)]
    struct MockDataObject {
        vtbl: *const IDataObjectVtbl,
        bytes: Vec<u8>,
    }
    unsafe extern "system" fn m_qi(
        _this: *mut IDataObjectRaw,
        _riid: *const GUID,
        ppv: *mut *mut core::ffi::c_void,
    ) -> HRESULT {
        if !ppv.is_null() {
            // SAFETY: `ppv` was checked non-null on the line above and points to the COM
            // out-pointer slot for this `QueryInterface` call.
            unsafe { *ppv = null_mut() };
        }
        E_NOINTERFACE
    }
    unsafe extern "system" fn m_addref(_this: *mut IDataObjectRaw) -> u32 {
        1
    }
    unsafe extern "system" fn m_release(_this: *mut IDataObjectRaw) -> u32 {
        1
    }
    unsafe extern "system" fn m_get_data(
        this: *mut IDataObjectRaw,
        fmt: *const FORMATETC,
        med: *mut STGMEDIUM,
    ) -> HRESULT {
        if this.is_null() || fmt.is_null() || med.is_null() {
            return E_POINTER;
        }
        // SAFETY: `this` is a valid `MockDataObject` pointer passed inside this function.
        let mock = unsafe { &*this.cast::<MockDataObject>() };
        let cf = unsafe { (*fmt).cfFormat };
        if cf != CF_HDROP {
            return E_FAIL;
        }
        let Ok(h) = alloc_hglobal(&mock.bytes) else {
            return E_OUTOFMEMORY;
        };
        // SAFETY: `med` was checked non-null at entry to `m_get_data` and receives ownership of
        // freshly allocated `HGLOBAL` `h` on `S_OK`.
        unsafe {
            *med = STGMEDIUM {
                tymed: TYMED_HGLOBAL as u32,
                u: STGMEDIUM_0 { hGlobal: h },
                pUnkForRelease: null_mut(),
            };
        }
        S_OK
    }
    static MOCK_VTBL: IDataObjectVtbl = IDataObjectVtbl {
        query_interface: m_qi,
        add_ref: m_addref,
        release: m_release,
        get_data: m_get_data,
    };
    let mut mock = MockDataObject {
        vtbl: &MOCK_VTBL,
        bytes: hdrop_bytes,
    };
    let target = Box::into_raw(Box::new(DropTargetObj {
        vtbl: &DROP_TARGET_VTBL,
        refs: AtomicU32::new(1),
        hwnd,
        window_id,
    }));
    let pt = POINTL { x, y };
    let mut effect = 0u32;
    // SAFETY: calls our own COM vtable directly with verified pointers.
    unsafe {
        let null_hr = dt_drag_enter(target, (&raw mut mock).cast(), 0, pt, null_mut());
        if null_hr != E_POINTER {
            let _ = dt_release(target);
            return Err(FormaError::InvalidOperation {
                reason: "IDropTarget::DragEnter must return E_POINTER on null pdwEffect".to_owned(),
            });
        }
        let _ = dt_drag_enter(target, (&raw mut mock).cast(), 0, pt, &mut effect);
        let _ = dt_drag_over(target, 0, pt, &mut effect);
        let _ = dt_drop(target, (&raw mut mock).cast(), 0, pt, &mut effect);
        let _ = dt_release(target);
    }
    Ok(())
}

/// 打开 Win32 原生文件对话框（COM `IFileOpenDialog`，支持扩展名筛选与多选，Vista+）。
pub(crate) fn open_file_dialog(
    hwnd: isize,
    req: &FileDialogRequest,
) -> Result<Vec<String>, FormaError> {
    const MAX_OPEN_DIALOG_RESULTS: u32 = 4096;

    let _co_guard = CoInitGuard::new_sta()?;
    let mut dialog_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: instantiates COM `FileOpenDialog` implementing `IFileOpenDialogVtbl`.
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_FILE_OPEN_DIALOG,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_IFILE_OPEN_DIALOG,
            &mut dialog_raw,
        )
    };
    if hr < 0 || dialog_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "CoCreateInstance(CLSID_FileOpenDialog) failed (hr=0x{:08x})",
                hr as u32
            ),
        });
    }
    let Some(dialog) = ComPtr::from_raw(dialog_raw) else {
        return Err(FormaError::InvalidOperation {
            reason: "CoCreateInstance(CLSID_FileOpenDialog) returned null".to_owned(),
        });
    };
    // SAFETY: `dialog` implements `IFileOpenDialogVtbl` (29 slots verified against `shobjidl.h`).
    let vtbl = unsafe { &**(dialog.raw.cast::<*const IFileOpenDialogVtbl>()) };

    let mut opts = FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR | FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST;
    if req.allow_multiple {
        opts |= FOS_ALLOWMULTISELECT;
    }
    // SAFETY: `dialog` is live; `opts` contains standard `FILEOPENDIALOGOPTIONS` flags.
    let hr = unsafe { (vtbl.set_options)(dialog.raw, opts) };
    if hr < 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "IFileOpenDialog::SetOptions failed (hr=0x{:08x})",
                hr as u32
            ),
        });
    }

    let title_w = wide(&req.title);
    // SAFETY: `title_w` is NUL-terminated UTF-16 alive throughout the synchronous COM call.
    let hr = unsafe { (vtbl.set_title)(dialog.raw, title_w.as_ptr()) };
    if hr < 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!("IFileOpenDialog::SetTitle failed (hr=0x{:08x})", hr as u32),
        });
    }

    if let Some((filter_name, pattern)) = build_open_dialog_filter_specs(&req.extensions) {
        let name_w = wide(&filter_name);
        let pattern_w = wide(&pattern);
        let filters = [ComdlgFilterSpec {
            psz_name: name_w.as_ptr(),
            psz_spec: pattern_w.as_ptr(),
        }];
        // SAFETY: `filters` and both UTF-16 buffers stay alive for the synchronous call.
        let hr = unsafe { (vtbl.set_file_types)(dialog.raw, 1, filters.as_ptr()) };
        if hr < 0 {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "IFileOpenDialog::SetFileTypes failed (hr=0x{:08x})",
                    hr as u32
                ),
            });
        }
    }

    // SAFETY: displays modal Open dialog owned by `hwnd` (or 0 for unowned).
    let show_hr = unsafe { (vtbl.show)(dialog.raw, hwnd as HWND) };
    if !map_file_dialog_show_hresult("IFileOpenDialog", show_hr)? {
        return Ok(Vec::new());
    }

    if !req.allow_multiple {
        let mut item_raw: *mut core::ffi::c_void = null_mut();
        // SAFETY: `Show` succeeded; fetches owning `IShellItem*` result.
        let res_hr = unsafe { (vtbl.get_result)(dialog.raw, &mut item_raw) };
        if res_hr < 0 || item_raw.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "IFileOpenDialog::GetResult failed (hr=0x{:08x})",
                    res_hr as u32
                ),
            });
        }
        let Some(item) = ComPtr::from_raw(item_raw) else {
            return Err(FormaError::InvalidOperation {
                reason: "IFileOpenDialog::GetResult returned null".to_owned(),
            });
        };
        let path = shell_item_display_path(&item)?;
        return Ok(if path.is_empty() {
            Vec::new()
        } else {
            vec![path]
        });
    }

    let mut array_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: `Show` succeeded with `FOS_ALLOWMULTISELECT`; fetches owning `IShellItemArray*`.
    let arr_hr = unsafe { (vtbl.get_results)(dialog.raw, &mut array_raw) };
    if arr_hr < 0 || array_raw.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "IFileOpenDialog::GetResults failed (hr=0x{:08x})",
                arr_hr as u32
            ),
        });
    }
    let Some(array) = ComPtr::from_raw(array_raw) else {
        return Err(FormaError::InvalidOperation {
            reason: "IFileOpenDialog::GetResults returned null".to_owned(),
        });
    };
    // SAFETY: `array` implements `IShellItemArrayVtbl` (10 slots verified against `shobjidl.h`).
    let arr_vtbl = unsafe { &**(array.raw.cast::<*const IShellItemArrayVtbl>()) };
    let mut count: u32 = 0;
    // SAFETY: `count` is a valid stack out-param.
    let count_hr = unsafe { (arr_vtbl.get_count)(array.raw, &mut count) };
    if count_hr < 0 {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "IShellItemArray::GetCount failed (hr=0x{:08x})",
                count_hr as u32
            ),
        });
    }
    if count > MAX_OPEN_DIALOG_RESULTS {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "IFileOpenDialog returned {count} items exceeding cap {MAX_OPEN_DIALOG_RESULTS}"
            ),
        });
    }
    let mut paths = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let mut item_raw: *mut core::ffi::c_void = null_mut();
        // SAFETY: `idx < count`; fetches owning `IShellItem*` element.
        let item_hr = unsafe { (arr_vtbl.get_item_at)(array.raw, idx, &mut item_raw) };
        if item_hr < 0 || item_raw.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "IShellItemArray::GetItemAt({idx}) failed (hr=0x{:08x})",
                    item_hr as u32
                ),
            });
        }
        let Some(item) = ComPtr::from_raw(item_raw) else {
            return Err(FormaError::InvalidOperation {
                reason: format!("IShellItemArray::GetItemAt({idx}) returned null"),
            });
        };
        let path = shell_item_display_path(&item)?;
        if !path.is_empty() {
            paths.push(path);
        }
    }
    Ok(paths)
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
    // SAFETY: passing `null()` to `GetModuleHandleW` returns the current executable's module handle.
    let hinstance = unsafe { GetModuleHandleW(null()) };
    if hinstance.is_null() {
        return Err("GetModuleHandleW 失败".to_owned());
    }
    // SAFETY: `WNDCLASSW` is a `#[repr(C)]` Win32 POD struct where all-zero is valid (null
    // fn/ptr/handles); required fields are set before `RegisterClassW`.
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
    // SAFETY: null `lpModuleName` queries the current process image handle with no pointer
    // dereference; returned `HMODULE` stays valid for process lifetime.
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
    register_uia_snapshot(hwnd as isize, id, title);
    register_drop_target(hwnd as isize, id);
    init_tsf_for_window(hwnd as isize, id);
    Ok(hwnd as isize)
}

/// 显示窗口。
pub fn show(hwnd: isize) {
    // SAFETY: hwnd 来自 create_window。
    unsafe { ShowWindow(hwnd as HWND, SW_SHOW) };
}

/// 泵消息(非阻塞);返回本批原始事件。
pub fn pump() -> Vec<RawEvent> {
    // SAFETY: `MSG` is a `#[repr(C)]` Win32 POD struct where all-zero is valid; populated by
    // `PeekMessageW` before reading.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    // SAFETY: 标准 Win32 消息循环;PM_REMOVE 立即取走。
    unsafe {
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            let mut translated = false;
            if !msg.hwnd.is_null() {
                let target_hwnd = msg.hwnd as isize;
                let accel_keys: Vec<(isize, u32)> = TRAY_ACCELS.with(|cell| {
                    cell.try_borrow().map_or_else(
                        |_| Vec::new(),
                        |map| {
                            map.keys()
                                .copied()
                                .filter(|&(h, _)| h == target_hwnd)
                                .collect()
                        },
                    )
                });
                for key in accel_keys {
                    // Move handle out and capture generation before TranslateAcceleratorW so re-entrant
                    // remove_tray/clear_tray_menu/WM_DESTROY cannot alias, UAF, or resurrect a stale HACCEL.
                    let saved_gen = TRAY_ACCEL_GENS.with(|cell| {
                        cell.try_borrow()
                            .ok()
                            .and_then(|map| map.get(&key).copied())
                    });
                    let removed = TRAY_ACCELS.with(|cell| {
                        cell.try_borrow_mut()
                            .ok()
                            .and_then(|mut map| map.remove(&key))
                    });
                    if let Some(handle) = removed {
                        // SAFETY: `msg.hwnd` is non-null, `handle.0` is exclusively owned here, and `msg` is initialized.
                        let hit = TranslateAcceleratorW(msg.hwnd, handle.0, &msg) != 0;
                        let has_menu = TRAY_MENUS
                            .with(|cell| cell.try_borrow().is_ok_and(|map| map.contains_key(&key)));
                        let current_gen = TRAY_ACCEL_GENS.with(|cell| {
                            cell.try_borrow()
                                .ok()
                                .and_then(|map| map.get(&key).copied())
                        });
                        if let Some(prev_gen) = saved_gen
                            && is_hwnd_live(key.0)
                            && should_reinsert_tray_accel(has_menu, prev_gen, current_gen)
                        {
                            TRAY_ACCELS.with(|cell| {
                                if let Ok(mut map) = cell.try_borrow_mut() {
                                    map.entry(key).or_insert(handle);
                                }
                            });
                        }
                        if hit {
                            translated = true;
                            break;
                        }
                    }
                }
            }
            if !translated {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    let uia_events = drain_pending_uia_actions();
    UI.with(|ui| {
        let mut state = ui.borrow_mut();
        let mut events = state.queue.drain(..).collect::<Vec<_>>();
        events.extend(uia_events);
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
    revoke_drop_target_idempotent(hwnd);
    teardown_tsf_for_window(hwnd);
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
    check_dwm_hresult(&format!("DwmSetWindowAttribute({name})"), hr)
}

/// 设置 Windows 11 DWM 系统背景材质(`DwmExtendFrameIntoClientArea` + `DWMWA_SYSTEMBACKDROP_TYPE = 38`)。
pub(crate) fn set_backdrop(hwnd: isize, backdrop: NativeBackdrop) -> Result<(), FormaError> {
    let (left, right, top, bottom) = dwm_backdrop_margins(backdrop);
    let margins = MARGINS {
        cxLeftWidth: left,
        cxRightWidth: right,
        cyTopHeight: top,
        cyBottomHeight: bottom,
    };
    // SAFETY: `margins` is initialized stack memory valid for the synchronous DWM call.
    let ext_hr = unsafe { DwmExtendFrameIntoClientArea(hwnd as HWND, &margins) };
    check_dwm_hresult("DwmExtendFrameIntoClientArea", ext_hr)?;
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
    // SAFETY: `BITMAPINFO` is a `#[repr(C)]` Win32 POD struct where all-zero is valid;
    // `bmiHeader` is immediately overwritten below.
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: width_i32,
        biHeight: -height_i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        biSizeImage: 0,
        // SAFETY: remaining `BITMAPINFOHEADER` integer fields are `#[repr(C)]` POD where zero
        // is valid for `BI_RGB` (`biSize` set above).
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

// ============================================================================
// Windows Local Named-Pipe Transport (`SPEC-V4-02-R3`, ADR-018 single-point FFI)
// ============================================================================

const PIPE_BUFFER_BYTES: u32 = 65_536;
const PIPE_POLL_SLICE: Duration = Duration::from_millis(1);
const PIPE_BUSY_RETRY_SLICE: Duration = Duration::from_millis(5);
const MAX_SID_UNITS: usize = 256;

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: HandleGuard owns the Win32 kernel handle exclusively and closes it once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct LocalFreeGuard(*mut core::ffi::c_void);

impl Drop for LocalFreeGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: LocalFreeGuard owns a non-null buffer allocated by Advapi32 (LocalAlloc).
            unsafe {
                let _ = LocalFree(self.0);
            }
        }
    }
}

fn build_owner_only_sddl() -> Result<String, FormaError> {
    let mut raw_token: HANDLE = null_mut();
    // SAFETY: GetCurrentProcess returns a pseudo-handle; raw_token is a valid stack out-param.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) };
    if ok == 0 || raw_token.is_null() {
        // SAFETY: GetLastError takes no arguments.
        let err = unsafe { GetLastError() };
        return Err(FormaError::Platform {
            code: err,
            message: format!("OpenProcessToken failed: {err}"),
        });
    }
    let token_guard = HandleGuard(raw_token);

    let mut needed: u32 = 0;
    // SAFETY: querying required buffer length with null buffer is the documented contract.
    unsafe {
        let _ = GetTokenInformation(token_guard.0, TokenUser, null_mut(), 0, &mut needed);
    }
    if needed == 0 {
        // SAFETY: reads the calling thread's last-error code set by `GetTokenInformation` above.
        let err = unsafe { GetLastError() };
        return Err(FormaError::Platform {
            code: err,
            message: format!("GetTokenInformation(size) failed: {err}"),
        });
    }
    // Guarantee pointer alignment for TOKEN_USER (avoid Vec<u8> misalignment UB).
    let words = (needed as usize)
        .div_ceil(core::mem::size_of::<usize>())
        .max(1);
    let mut buf = vec![0usize; words];
    let buf_bytes = (words * core::mem::size_of::<usize>()) as u32;
    // SAFETY: buf is pointer-aligned and holds at least `needed` bytes.
    let ok = unsafe {
        GetTokenInformation(
            token_guard.0,
            TokenUser,
            buf.as_mut_ptr().cast::<core::ffi::c_void>(),
            buf_bytes,
            &mut needed,
        )
    };
    if ok == 0 {
        // SAFETY: reads thread-local last-error immediately after `GetTokenInformation` returned
        // `0`, with no intervening Win32 call.
        let err = unsafe { GetLastError() };
        return Err(FormaError::Platform {
            code: err,
            message: format!("GetTokenInformation(TokenUser) failed: {err}"),
        });
    }
    // SAFETY: GetTokenInformation succeeded and filled a valid TOKEN_USER at the aligned start.
    let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
    let mut sid_ptr: PWSTR = null_mut();
    // SAFETY: user.User.Sid points into `buf`, which stays alive for this call.
    let ok = unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid_ptr) };
    if ok == 0 || sid_ptr.is_null() {
        let err = unsafe { GetLastError() };
        return Err(FormaError::Platform {
            code: err,
            message: format!("ConvertSidToStringSidW failed: {err}"),
        });
    }
    let _sid_guard = LocalFreeGuard(sid_ptr.cast::<core::ffi::c_void>());
    let mut units = Vec::new();
    for idx in 0..MAX_SID_UNITS {
        // SAFETY: Advapi32 returns a NUL-terminated UTF-16 SID string; MAX_SID_UNITS bounds scan.
        let unit = unsafe { core::ptr::read_unaligned(sid_ptr.add(idx)) };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    if units.is_empty() {
        return Err(FormaError::InvalidOperation {
            reason: "empty SID string from ConvertSidToStringSidW".to_owned(),
        });
    }
    Ok(format!("D:P(A;;GA;;;{})", String::from_utf16_lossy(&units)))
}

fn create_pipe_instance(pipe_name: &str, first_instance: bool) -> Result<NonZeroIsize, FormaError> {
    let sddl = wide(&build_owner_only_sddl()?);
    let mut sd_raw: *mut core::ffi::c_void = null_mut();
    // SAFETY: sddl is NUL-terminated UTF-16; sd_raw receives a LocalAlloc security descriptor.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd_raw,
            null_mut(),
        )
    };
    if ok == 0 || sd_raw.is_null() {
        // SAFETY: reads thread-local last-error immediately after
        // `ConvertStringSecurityDescriptorToSecurityDescriptorW` returned `0` or null `sd_raw`.
        let err = unsafe { GetLastError() };
        return Err(FormaError::Platform {
            code: err,
            message: format!("ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {err}"),
        });
    }
    let _sd_guard = LocalFreeGuard(sd_raw);
    let sa = SECURITY_ATTRIBUTES {
        nLength: core::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd_raw,
        bInheritHandle: 0,
    };
    let wide_name = wide(pipe_name);
    let open_mode = PIPE_ACCESS_DUPLEX
        | if first_instance {
            FILE_FLAG_FIRST_PIPE_INSTANCE
        } else {
            0
        };
    let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS;
    // SAFETY: wide_name and sa (plus its security descriptor) stay alive during CreateNamedPipeW.
    let handle = unsafe {
        CreateNamedPipeW(
            wide_name.as_ptr(),
            open_mode,
            pipe_mode,
            PIPE_UNLIMITED_INSTANCES,
            PIPE_BUFFER_BYTES,
            PIPE_BUFFER_BYTES,
            0,
            &sa,
        )
    };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        // SAFETY: reads thread-local last-error immediately after `CreateNamedPipeW` returned
        // null or `INVALID_HANDLE_VALUE`.
        let err = unsafe { GetLastError() };
        return Err(FormaError::Platform {
            code: err,
            message: format!("CreateNamedPipeW({pipe_name}) failed: {err}"),
        });
    }
    NonZeroIsize::new(handle as isize).ok_or_else(|| FormaError::InvalidOperation {
        reason: "CreateNamedPipeW returned null handle".to_owned(),
    })
}

/// Safe Windows local named-pipe server listener (`\\.\pipe\forma-ax-<id>`, owner-only DACL,
/// `PIPE_REJECT_REMOTE_CLIENTS`).
pub struct NamedPipeListener {
    pipe_name: String,
    pending_handle: Option<NonZeroIsize>,
    _not_sync: std::marker::PhantomData<std::cell::Cell<()>>,
}

impl NamedPipeListener {
    /// Binds the first instance of a strictly local Windows named pipe with an owner-only DACL.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] / [`FormaError::InvalidOperation`] for invalid
    /// pipe names, or [`FormaError::Platform`] if Win32 pipe creation fails.
    pub fn bind(pipe_name: &str) -> Result<Self, FormaError> {
        let validated = forma_runtime::validate_windows_pipe_name(pipe_name)?;
        let handle = create_pipe_instance(&validated, true)?;
        Ok(Self {
            pipe_name: validated,
            pending_handle: Some(handle),
            _not_sync: std::marker::PhantomData,
        })
    }

    /// Returns the validated named-pipe path bound by this listener.
    #[must_use]
    pub fn pipe_name(&self) -> String {
        self.pipe_name.clone()
    }

    /// Non-blocking accept: returns `Ok(Some(stream))` when a client connects, `Ok(None)` while
    /// still listening. Pre-creates the replacement listening instance before handing off the
    /// accepted handle so clients never observe a transient accept gap.
    ///
    /// # Errors
    /// Returns an [`std::io::Error`] if Win32 pipe accept or replacement creation fails.
    pub fn try_accept(&mut self) -> std::io::Result<Option<NamedPipeStream>> {
        let handle = match self.pending_handle {
            Some(h) => h,
            None => {
                let fresh = create_pipe_instance(&self.pipe_name, false)
                    .map_err(|err| std::io::Error::other(err.to_string()))?;
                self.pending_handle = Some(fresh);
                fresh
            }
        };
        // SAFETY: `handle` is a live listening named-pipe instance owned by `self`.
        let connected = unsafe { ConnectNamedPipe(handle.get() as HANDLE, null_mut()) };
        if connected == 0 {
            // SAFETY: GetLastError reads this thread's last Win32 error.
            let err = unsafe { GetLastError() };
            match err {
                ERROR_PIPE_LISTENING => return Ok(None),
                ERROR_NO_DATA | ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED => {
                    // Client connected and closed before ConnectNamedPipe polled; reset this
                    // instance to listening (or replace it if reset fails) so accept never wedges.
                    // SAFETY: `handle` is exclusively owned by `self.pending_handle`.
                    let reset_ok = unsafe { DisconnectNamedPipe(handle.get() as HANDLE) };
                    if reset_ok == 0 {
                        let reset_err = unsafe { GetLastError() };
                        if reset_err != ERROR_PIPE_NOT_CONNECTED
                            && let Some(stale) = self.pending_handle.take()
                        {
                            let _guard = HandleGuard(stale.get() as HANDLE);
                        }
                    }
                    return Ok(None);
                }
                ERROR_PIPE_CONNECTED => {}
                _ => return Err(std::io::Error::from_raw_os_error(err as i32)),
            }
        }
        // Pre-create replacement instance before removing the accepted handle so there is no gap.
        let replacement = create_pipe_instance(&self.pipe_name, false);
        let Some(accepted) = self.pending_handle.take() else {
            return Ok(None);
        };
        match replacement {
            Ok(next) => {
                self.pending_handle = Some(next);
                Ok(Some(NamedPipeStream {
                    handle: accepted.get(),
                    nonblocking: true,
                    read_timeout: None,
                    write_timeout: None,
                    _not_sync: std::marker::PhantomData,
                }))
            }
            Err(err) => {
                let _guard = HandleGuard(accepted.get() as HANDLE);
                // SAFETY: `_guard` owns `accepted` exclusively and closes it after disconnect.
                unsafe {
                    let _ = DisconnectNamedPipe(accepted.get() as HANDLE);
                }
                Err(std::io::Error::other(err.to_string()))
            }
        }
    }
}

impl Drop for NamedPipeListener {
    fn drop(&mut self) {
        if let Some(handle) = self.pending_handle.take() {
            let _guard = HandleGuard(handle.get() as HANDLE);
        }
    }
}

/// Safe Windows local named-pipe stream supporting deadline-bounded `Read` / `Write` and
/// non-blocking mode (`SPEC-V4-02-R3`).
pub struct NamedPipeStream {
    handle: isize,
    nonblocking: bool,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
    _not_sync: std::marker::PhantomData<std::cell::Cell<()>>,
}

impl NamedPipeStream {
    /// Sets non-blocking I/O behavior for subsequent reads and writes.
    ///
    /// # Errors
    /// Infallible in the current implementation; returns `std::io::Result<()>` to mirror sockets.
    pub fn set_nonblocking(&mut self, nonblocking: bool) -> std::io::Result<()> {
        self.nonblocking = nonblocking;
        Ok(())
    }

    /// Sets the deadline applied to blocking reads.
    ///
    /// # Errors
    /// Infallible in the current implementation; returns `std::io::Result<()>` to mirror sockets.
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> std::io::Result<()> {
        self.read_timeout = timeout;
        Ok(())
    }

    /// Sets the deadline applied to blocking writes.
    ///
    /// # Errors
    /// Infallible in the current implementation; returns `std::io::Result<()>` to mirror sockets.
    pub fn set_write_timeout(&mut self, timeout: Option<Duration>) -> std::io::Result<()> {
        self.write_timeout = timeout;
        Ok(())
    }

    /// Non-blocking no-op preserving the socket-like shutdown interface.
    ///
    /// Neither `FlushFileBuffers` (can block indefinitely on stalled clients) nor
    /// `DisconnectNamedPipe` (discards unread buffered bytes before clients drain HTTP replies)
    /// is called here; dropping the handle invokes `CloseHandle`, letting Windows `npfs.sys`
    /// deliver buffered bytes until the peer drains them and observes `ERROR_BROKEN_PIPE`.
    ///
    /// # Errors
    /// Infallible in the current implementation; returns `std::io::Result<()>` to mirror sockets.
    pub fn shutdown(&self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Read for NamedPipeStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let deadline = self.read_timeout.map(|d| Instant::now() + d);
        loop {
            if self.nonblocking || deadline.is_some() {
                let mut avail: u32 = 0;
                // SAFETY: `self.handle` is a live pipe handle; null read buffer queries avail bytes.
                let ok = unsafe {
                    PeekNamedPipe(
                        self.handle as HANDLE,
                        null_mut(),
                        0,
                        null_mut(),
                        &mut avail,
                        null_mut(),
                    )
                };
                if ok == 0 {
                    // SAFETY: reads thread-local last-error immediately after `PeekNamedPipe`
                    // returned `0`, with no intervening Win32 call.
                    let err = unsafe { GetLastError() };
                    return match err {
                        ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED => Ok(0),
                        ERROR_NO_DATA => {
                            if self.nonblocking {
                                return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock));
                            }
                            if let Some(dl) = deadline
                                && Instant::now() >= dl
                            {
                                return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
                            }
                            std::thread::sleep(PIPE_POLL_SLICE);
                            continue;
                        }
                        _ => Err(std::io::Error::from_raw_os_error(err as i32)),
                    };
                }
                if avail == 0 {
                    if self.nonblocking {
                        return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock));
                    }
                    if let Some(dl) = deadline
                        && Instant::now() >= dl
                    {
                        return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
                    }
                    std::thread::sleep(PIPE_POLL_SLICE);
                    continue;
                }
            }
            let to_read = buf.len().min(u32::MAX as usize) as u32;
            let mut bytes_read: u32 = 0;
            // SAFETY: `buf` is valid writable memory of at least `to_read` bytes.
            let ok = unsafe {
                ReadFile(
                    self.handle as HANDLE,
                    buf.as_mut_ptr(),
                    to_read,
                    &mut bytes_read,
                    null_mut(),
                )
            };
            if ok != 0 {
                if bytes_read > 0 {
                    return Ok(bytes_read as usize);
                }
                if self.nonblocking {
                    return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock));
                }
                if let Some(dl) = deadline
                    && Instant::now() >= dl
                {
                    return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
                }
                std::thread::sleep(PIPE_POLL_SLICE);
                continue;
            }
            // SAFETY: reads thread-local last-error immediately after `ReadFile` returned `0`,
            // with no intervening Win32 call.
            let err = unsafe { GetLastError() };
            match err {
                ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED => return Ok(0),
                ERROR_NO_DATA => {
                    if self.nonblocking {
                        return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock));
                    }
                    if let Some(dl) = deadline
                        && Instant::now() >= dl
                    {
                        return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
                    }
                    std::thread::sleep(PIPE_POLL_SLICE);
                }
                _ => return Err(std::io::Error::from_raw_os_error(err as i32)),
            }
        }
    }
}

impl Write for NamedPipeStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let deadline = self.write_timeout.map(|d| Instant::now() + d);
        let to_write = buf.len().min(u32::MAX as usize) as u32;
        loop {
            let mut written: u32 = 0;
            // SAFETY: `buf` is valid readable memory of at least `to_write` bytes.
            let ok = unsafe {
                WriteFile(
                    self.handle as HANDLE,
                    buf.as_ptr(),
                    to_write,
                    &mut written,
                    null_mut(),
                )
            };
            if ok != 0 {
                if written > 0 {
                    return Ok(written as usize);
                }
                if self.nonblocking {
                    return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock));
                }
                if let Some(dl) = deadline
                    && Instant::now() >= dl
                {
                    return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
                }
                std::thread::sleep(PIPE_POLL_SLICE);
                continue;
            }
            // SAFETY: reads thread-local last-error immediately after `WriteFile` returned `0`,
            // with no intervening Win32 call.
            let err = unsafe { GetLastError() };
            match err {
                ERROR_BROKEN_PIPE | ERROR_PIPE_NOT_CONNECTED => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::BrokenPipe,
                        "named pipe disconnected",
                    ));
                }
                ERROR_NO_DATA => {
                    if self.nonblocking {
                        return Err(std::io::Error::from(std::io::ErrorKind::WouldBlock));
                    }
                    if let Some(dl) = deadline
                        && Instant::now() >= dl
                    {
                        return Err(std::io::Error::from(std::io::ErrorKind::TimedOut));
                    }
                    std::thread::sleep(PIPE_POLL_SLICE);
                }
                _ => return Err(std::io::Error::from_raw_os_error(err as i32)),
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for NamedPipeStream {
    fn drop(&mut self) {
        if self.handle != 0 && self.handle != INVALID_HANDLE_VALUE as isize {
            let _guard = HandleGuard(self.handle as HANDLE);
            self.handle = 0;
        }
    }
}

/// Connects to a strictly local Windows named pipe (`\\.\pipe\forma-ax-<id>`), retrying
/// `ERROR_PIPE_BUSY` until `timeout` expires.
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] / [`FormaError::InvalidOperation`] for invalid
/// pipe names, or [`FormaError::Platform`] if `CreateFileW` fails or times out.
pub fn connect_named_pipe(
    pipe_name: &str,
    timeout: Duration,
) -> Result<NamedPipeStream, FormaError> {
    let validated = forma_runtime::validate_windows_pipe_name(pipe_name)?;
    let wide_name = wide(&validated);
    let deadline = Instant::now() + timeout;
    loop {
        // SAFETY: wide_name is NUL-terminated UTF-16 and alive for CreateFileW.
        let handle = unsafe {
            CreateFileW(
                wide_name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            )
        };
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            return Ok(NamedPipeStream {
                handle: handle as isize,
                nonblocking: false,
                read_timeout: Some(timeout),
                write_timeout: Some(timeout),
                _not_sync: std::marker::PhantomData,
            });
        }
        // SAFETY: reads thread-local last-error immediately after `CreateFileW` returned null
        // or `INVALID_HANDLE_VALUE`.
        let err = unsafe { GetLastError() };
        if err == ERROR_PIPE_BUSY && Instant::now() < deadline {
            std::thread::sleep(PIPE_BUSY_RETRY_SLICE);
            continue;
        }
        return Err(FormaError::Platform {
            code: err,
            message: format!("CreateFileW({validated}) failed: {err}"),
        });
    }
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
        let snapshot = Arc::new(Mutex::new(Win32UiaSnapshot::for_window(0, 0, "Test")));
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
        let snapshot = Arc::new(Mutex::new(Win32UiaSnapshot::for_window(0, 0, "Opts")));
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
            unsafe { uia_get_pattern_provider(raw, UIA_InvokePatternId, null_mut()) },
            E_POINTER
        );
        let mut pattern: *mut core::ffi::c_void = null_mut();
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, UIA_InvokePatternId, &mut pattern) },
            S_OK
        );
        assert!(!pattern.is_null());
        assert_eq!(
            unsafe { pattern_release::<IInvokeProviderVtbl>(pattern) },
            0
        );

        let mut unsupported: *mut core::ffi::c_void = raw;
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, 99_999, &mut unsupported) },
            S_OK
        );
        assert!(unsupported.is_null());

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
        let snapshot = Arc::new(Mutex::new(Win32UiaSnapshot::for_window(
            0,
            0,
            "Forma Window",
        )));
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
        register_uia_snapshot(synthetic_hwnd, 0, "Detaching");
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

    #[test]
    fn win32_tsf_geometry_uses_real_layout_rect() {
        let hwnd: isize = 0x7711;
        let rect = ImeCursorRect {
            x: 10.0,
            y: 20.0,
            width: 120.0,
            height: 24.0,
        };
        UI.with(|ui| {
            ui.borrow_mut().ime_cursor_rects.insert(hwnd, rect);
        });
        let mut tracker = TsfCompositionTracker::new();
        let _ = tracker.start_composition();
        let _ = tracker.replace_range(0, 0, "abcd");
        let store = Box::new(FormaTextStore {
            lp_text_store_vtbl: &raw const TEXT_STORE_VTBL,
            lp_comp_sink_vtbl: &raw const COMP_SINK_VTBL,
            ref_count: AtomicU32::new(1),
            hwnd,
            window_id: 77,
            tracker: RefCell::new(tracker),
            sink: RefCell::new(None),
            lock_held: Cell::new(true),
        });
        let raw = (&raw const *store).cast_mut().cast::<core::ffi::c_void>();
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let mut clipped: BOOL = 1;
        // SAFETY: `raw` points to a heap-allocated `FormaTextStore` initialized with valid vtables
        // and `lock_held == true`; `rc` and `clipped` are valid writable stack locals.
        let hr = unsafe { ts_get_text_ext(raw, 1, 0, 4, &mut rc, &mut clipped) };
        assert_eq!(hr, S_OK);
        assert_eq!(clipped, 0);
        assert!(
            rc.right - rc.left >= 100,
            "expected multi-pixel span width, got ({}, {}, {}, {})",
            rc.left,
            rc.top,
            rc.right,
            rc.bottom
        );
        assert!(
            rc.bottom - rc.top >= 20,
            "expected real line height, got ({}, {}, {}, {})",
            rc.left,
            rc.top,
            rc.right,
            rc.bottom
        );

        let mid_pt = POINT {
            x: (rc.left + rc.right) / 2,
            y: (rc.top + rc.bottom) / 2,
        };
        let mut acp: i32 = -1;
        // SAFETY: `raw` points to a live `FormaTextStore` with `lock_held == true`; `mid_pt` and
        // `acp` are valid stack locals for the duration of the call.
        let acp_hr = unsafe { ts_get_acp_from_point(raw, 1, &mid_pt, 0, &mut acp) };
        assert_eq!(acp_hr, S_OK);
        assert_eq!(acp, 2, "midpoint must map to character index 2, got {acp}");

        UI.with(|ui| {
            ui.borrow_mut().ime_cursor_rects.remove(&hwnd);
        });
    }

    #[test]
    fn uia_get_pattern_provider_returns_four_patterns_and_catches_panic() {
        let mut tree = AccessibilityTree::default();
        let node = NodeId {
            index: 5,
            generation: 1,
        };
        let packed = (u64::from(node.index) << 32) | u64::from(node.generation);
        tree.register(node, Role::Button, "Action").unwrap();
        tree.set_focus(Some(node)).unwrap();
        let bytes = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        let mut ax = Win32HostAxState::new();
        ax.apply_accesskit(&bytes).unwrap();

        let snapshot = Arc::new(Mutex::new(Win32UiaSnapshot::for_window(0, 42, "Pat")));
        let recorded = Arc::new(Mutex::new(Vec::<(u64, AxAction)>::new()));
        let rec_clone = Arc::clone(&recorded);
        {
            let mut g = snapshot.lock().unwrap();
            g.apply_ax_state(&ax, true);
            g.on_action = Some(Arc::new(move |id, act| {
                rec_clone.lock().unwrap().push((id, act));
            }));
        }

        let guard = UiaProviderGuard(new_uia_provider_with_snapshot(Arc::clone(&snapshot)));
        let raw = guard.as_ptr();
        let bogus = GUID::from_u128(0xDEAD_BEEF_1111_2222_3333_4444_5555_6666);

        // 1. IInvokeProvider
        let mut inv_ptr: *mut core::ffi::c_void = null_mut();
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, UIA_InvokePatternId, &mut inv_ptr) },
            S_OK
        );
        assert!(!inv_ptr.is_null());
        let mut qi: *mut core::ffi::c_void = null_mut();
        assert_eq!(
            unsafe {
                pattern_query_interface::<IInvokeProviderVtbl>(inv_ptr, &IID_IUNKNOWN, &mut qi)
            },
            S_OK
        );
        assert_eq!(unsafe { pattern_release::<IInvokeProviderVtbl>(qi) }, 1);
        assert_eq!(
            unsafe {
                pattern_query_interface::<IInvokeProviderVtbl>(
                    inv_ptr,
                    &IID_IINVOKE_PROVIDER,
                    &mut qi,
                )
            },
            S_OK
        );
        assert_eq!(unsafe { pattern_release::<IInvokeProviderVtbl>(qi) }, 1);
        qi = inv_ptr;
        assert_eq!(
            unsafe { pattern_query_interface::<IInvokeProviderVtbl>(inv_ptr, &bogus, &mut qi) },
            E_NOINTERFACE
        );
        assert!(qi.is_null());
        assert_eq!(unsafe { invoke_pattern_invoke(inv_ptr) }, S_OK);
        assert_eq!(
            unsafe { pattern_release::<IInvokeProviderVtbl>(inv_ptr) },
            0
        );

        // 2. IValueProvider
        let mut val_ptr: *mut core::ffi::c_void = null_mut();
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, UIA_ValuePatternId, &mut val_ptr) },
            S_OK
        );
        assert!(!val_ptr.is_null());
        assert_eq!(
            unsafe { value_pattern_set_value(val_ptr, null()) },
            E_POINTER
        );
        let hello = wide("hello");
        assert_eq!(
            unsafe { value_pattern_set_value(val_ptr, hello.as_ptr()) },
            S_OK
        );
        let mut bstr: BSTR = null_mut();
        assert_eq!(unsafe { value_pattern_get_value(val_ptr, &mut bstr) }, S_OK);
        unsafe {
            assert_eq!(read_bstr(bstr), "hello");
            SysFreeString(bstr);
        }
        let mut is_ro: BOOL = 1;
        assert_eq!(
            unsafe { value_pattern_get_is_read_only(val_ptr, &mut is_ro) },
            S_OK
        );
        assert_eq!(is_ro, 0);
        assert_eq!(
            unsafe { value_pattern_get_value(val_ptr, null_mut()) },
            E_POINTER
        );
        assert_eq!(unsafe { pattern_release::<IValueProviderVtbl>(val_ptr) }, 0);

        // 3. IToggleProvider
        let mut tog_ptr: *mut core::ffi::c_void = null_mut();
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, UIA_TogglePatternId, &mut tog_ptr) },
            S_OK
        );
        assert!(!tog_ptr.is_null());
        let mut tstate: ToggleState = -1;
        assert_eq!(
            unsafe { toggle_pattern_get_toggle_state(tog_ptr, &mut tstate) },
            S_OK
        );
        assert_eq!(tstate, ToggleState_Off);
        assert_eq!(unsafe { toggle_pattern_toggle(tog_ptr) }, S_OK);
        assert_eq!(
            unsafe { toggle_pattern_get_toggle_state(tog_ptr, &mut tstate) },
            S_OK
        );
        assert_eq!(tstate, ToggleState_On);
        assert_eq!(
            unsafe { pattern_release::<IToggleProviderVtbl>(tog_ptr) },
            0
        );

        // 4. ISelectionItemProvider
        let mut sel_ptr: *mut core::ffi::c_void = null_mut();
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, UIA_SelectionItemPatternId, &mut sel_ptr) },
            S_OK
        );
        assert!(!sel_ptr.is_null());
        assert_eq!(unsafe { selection_item_select(sel_ptr) }, S_OK);
        let mut is_sel: BOOL = 0;
        assert_eq!(
            unsafe { selection_item_get_is_selected(sel_ptr, &mut is_sel) },
            S_OK
        );
        assert_eq!(is_sel, 1);
        assert_eq!(
            unsafe { selection_item_remove_from_selection(sel_ptr) },
            S_OK
        );
        assert_eq!(
            unsafe { selection_item_get_is_selected(sel_ptr, &mut is_sel) },
            S_OK
        );
        assert_eq!(is_sel, 0);
        assert_eq!(unsafe { selection_item_add_to_selection(sel_ptr) }, S_OK);
        assert_eq!(
            unsafe { selection_item_get_is_selected(sel_ptr, &mut is_sel) },
            S_OK
        );
        assert_eq!(is_sel, 1);
        let mut container: *mut core::ffi::c_void = sel_ptr;
        assert_eq!(
            unsafe { selection_item_get_selection_container(sel_ptr, &mut container) },
            S_OK
        );
        assert!(container.is_null());
        assert_eq!(
            unsafe { pattern_release::<ISelectionItemProviderVtbl>(sel_ptr) },
            0
        );

        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 6);
        assert_eq!(calls[0], (packed, AxAction::Press));
        assert_eq!(calls[1], (packed, AxAction::SetValue("hello".to_owned())));
        drop(calls);

        // Simulated panic inside action hook must return E_FAIL without unwinding or poisoning.
        snapshot.lock().unwrap().on_action = Some(Arc::new(|_, _| panic!("boom")));
        let mut p_inv: *mut core::ffi::c_void = null_mut();
        let mut p_val: *mut core::ffi::c_void = null_mut();
        let mut p_tog: *mut core::ffi::c_void = null_mut();
        let mut p_sel: *mut core::ffi::c_void = null_mut();
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, UIA_InvokePatternId, &mut p_inv) },
            S_OK
        );
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, UIA_ValuePatternId, &mut p_val) },
            S_OK
        );
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, UIA_TogglePatternId, &mut p_tog) },
            S_OK
        );
        assert_eq!(
            unsafe { uia_get_pattern_provider(raw, UIA_SelectionItemPatternId, &mut p_sel) },
            S_OK
        );
        let should_not_persist = wide("mutated");
        assert_eq!(unsafe { invoke_pattern_invoke(p_inv) }, E_FAIL);
        assert_eq!(
            unsafe { value_pattern_set_value(p_val, should_not_persist.as_ptr()) },
            E_FAIL
        );
        assert_eq!(unsafe { toggle_pattern_toggle(p_tog) }, E_FAIL);
        assert_eq!(unsafe { selection_item_select(p_sel) }, E_FAIL);
        assert_eq!(snapshot.lock().unwrap().value, "hello");
        assert_eq!(unsafe { pattern_release::<IInvokeProviderVtbl>(p_inv) }, 0);
        assert_eq!(unsafe { pattern_release::<IValueProviderVtbl>(p_val) }, 0);
        assert_eq!(unsafe { pattern_release::<IToggleProviderVtbl>(p_tog) }, 0);
        assert_eq!(
            unsafe { pattern_release::<ISelectionItemProviderVtbl>(p_sel) },
            0
        );

        // Disabled & readonly guards return UIA_E_ELEMENTNOTENABLED.
        {
            let mut g = snapshot.lock().unwrap();
            g.on_action = None;
            g.is_enabled = false;
        }
        assert_eq!(
            dispatch_uia_action(false, 42, Some(packed), None, AxAction::Press),
            UIA_E_ELEMENTNOTENABLED as HRESULT
        );

        // Worker-thread action delivery drains via ffi::pump() on UI thread.
        let win_id = 777u64;
        UI.with(|ui| {
            ui.borrow_mut().windows.insert(0x7777, win_id);
        });
        std::thread::spawn(move || {
            let _ = dispatch_uia_action(true, win_id, Some(packed), None, AxAction::Press);
        })
        .join()
        .unwrap();
        let pumped = pump();
        assert!(pumped.iter().any(|ev| {
            ev.id == win_id
                && matches!(
                    ev.kind,
                    RawKind::SemanticAction {
                        node_id,
                        action: AxAction::Press
                    } if node_id == packed
                )
        }));
        UI.with(|ui| {
            ui.borrow_mut().windows.remove(&0x7777);
        });
    }

    #[test]
    fn uia_get_property_value_returns_non_empty_relation_providers() {
        use forma_kernel::{AccessibilityTree, AxRelation, NodeId, Role};
        use windows_sys::Win32::System::Ole::SafeArrayGetElement;
        use windows_sys::Win32::System::Variant::{VT_ARRAY, VT_UNKNOWN};

        let mut tree = AccessibilityTree::default();
        let n_input = NodeId {
            index: 1,
            generation: 1,
        };
        let n_label = NodeId {
            index: 2,
            generation: 1,
        };
        let n_desc = NodeId {
            index: 3,
            generation: 1,
        };
        let n_ctrl = NodeId {
            index: 4,
            generation: 1,
        };
        tree.register(n_input, Role::TextInput, "Email").unwrap();
        tree.register(n_label, Role::Text, "Email Address").unwrap();
        tree.register(n_desc, Role::Text, "Work email required")
            .unwrap();
        tree.register(n_ctrl, Role::Generic, "Validation Banner")
            .unwrap();
        tree.set_relation(n_input, AxRelation::LabelledBy, Some(n_label))
            .unwrap();
        tree.set_relation(n_input, AxRelation::DescribedBy, Some(n_desc))
            .unwrap();
        tree.set_relation(n_input, AxRelation::Controls, Some(n_ctrl))
            .unwrap();
        tree.set_focus(Some(n_input)).unwrap();
        let bytes = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        let mut ax = Win32HostAxState::new();
        ax.apply_accesskit(&bytes).unwrap();

        let snapshot = Arc::new(Mutex::new(Win32UiaSnapshot::for_window(
            0x4444, 1, "Dialog",
        )));
        snapshot.lock().unwrap().apply_ax_state(&ax, true);
        let provider = UiaProviderGuard(new_uia_provider_with_snapshot(snapshot));
        let raw = provider.as_ptr();

        // LabeledBy -> VT_UNKNOWN target provider exposing "Email Address" and hwnd == 0.
        let mut var: VARIANT = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe { uia_get_property_value(raw, UIA_LabeledByPropertyId, &mut var) },
            S_OK
        );
        unsafe {
            assert_eq!(var.Anonymous.Anonymous.vt, VT_UNKNOWN);
            let target = var.Anonymous.Anonymous.Anonymous.punkVal;
            assert!(!target.is_null());
            let target_struct = &*target.cast::<UiaElementProvider>();
            assert_eq!(target_struct.snapshot.lock().unwrap().hwnd, 0);
            assert!(target_struct.snapshot.lock().unwrap().elements.is_empty());
            let mut name_var: VARIANT = std::mem::zeroed();
            assert_eq!(
                uia_get_property_value(target, UIA_NamePropertyId, &mut name_var),
                S_OK
            );
            assert_eq!(
                read_bstr(name_var.Anonymous.Anonymous.Anonymous.bstrVal),
                "Email Address"
            );
            assert_eq!(VariantClear(&mut name_var), S_OK);
            assert_eq!(VariantClear(&mut var), S_OK);
        }

        // DescribedBy / ControllerFor -> SAFEARRAY(VT_UNKNOWN) of exact live count 1.
        for (prop_id, expected_name) in [
            (UIA_DescribedByPropertyId, "Work email required"),
            (UIA_ControllerForPropertyId, "Validation Banner"),
        ] {
            let mut arr_var: VARIANT = unsafe { std::mem::zeroed() };
            assert_eq!(
                unsafe { uia_get_property_value(raw, prop_id, &mut arr_var) },
                S_OK
            );
            unsafe {
                assert_eq!(arr_var.Anonymous.Anonymous.vt, VT_ARRAY | VT_UNKNOWN);
                let psa = arr_var.Anonymous.Anonymous.Anonymous.parray;
                assert!(!psa.is_null());
                let idx = 0i32;
                let mut elem: *mut core::ffi::c_void = null_mut();
                assert_eq!(
                    SafeArrayGetElement(
                        psa,
                        &idx,
                        (&mut elem as *mut *mut core::ffi::c_void).cast(),
                    ),
                    S_OK
                );
                assert!(!elem.is_null());
                let mut name_var: VARIANT = std::mem::zeroed();
                assert_eq!(
                    uia_get_property_value(elem, UIA_NamePropertyId, &mut name_var),
                    S_OK
                );
                assert_eq!(
                    read_bstr(name_var.Anonymous.Anonymous.Anonymous.bstrVal),
                    expected_name
                );
                assert_eq!(VariantClear(&mut name_var), S_OK);
                release_uia_provider(elem.cast());
                assert_eq!(VariantClear(&mut arr_var), S_OK);
            }
        }

        // Element with no relations keeps VT_EMPTY.
        tree.set_focus(Some(n_label)).unwrap();
        let bytes2 = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);
        ax.apply_accesskit(&bytes2).unwrap();
        let snap2 = Arc::new(Mutex::new(Win32UiaSnapshot::for_window(
            0x4445, 2, "Dialog",
        )));
        snap2.lock().unwrap().apply_ax_state(&ax, true);
        let provider2 = UiaProviderGuard(new_uia_provider_with_snapshot(snap2));
        let mut empty_var: VARIANT = unsafe { std::mem::zeroed() };
        assert_eq!(
            unsafe {
                uia_get_property_value(provider2.as_ptr(), UIA_LabeledByPropertyId, &mut empty_var)
            },
            S_OK
        );
        unsafe {
            assert_eq!(empty_var.Anonymous.Anonymous.vt, VT_EMPTY);
        }
    }
}
