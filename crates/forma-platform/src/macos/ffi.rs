//! AppKit 绑定:全部 `unsafe` 集中于此模块(ADR-008 边界)。
//!
//! 本模块只做「创建/查询/提交」三类薄封装,不含任何布局或业务逻辑;
//! 安全层(surface)只以安全函数调用这里。

#![allow(unsafe_code)]
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use forma_kernel::{
    ClipboardPayload, CommandItem, CommandTree, CursorIcon, DragDropEvent, FileDialogRequest,
    FilePickerRequest, FormaError, ImageBuffer, KeyModifiers, MAX_CLIPBOARD_BYTES,
    MAX_CLIPBOARD_FILE_URIS, MAX_CLIPBOARD_IMAGE_BYTES, MAX_CLIPBOARD_IMAGE_DIM,
    MAX_CLIPBOARD_IMAGE_WIRE_BYTES, MAX_CLIPBOARD_URI_BYTES, PixelBuffer, PointerButton,
    PointerKind, ScrollPhase,
};
use forma_runtime::{AxAction, ImeCursorRect, ImeEvent, ImeHitTestSnapshot};
use objc2::AllocAnyThread;
use objc2::ClassType;
use objc2::MainThreadMarker;
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{DefinedClass, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibilityCustomAction, NSAccessibilityElement, NSApplication,
    NSApplicationActivationPolicy, NSAutoresizingMaskOptions, NSBackgroundColorAttributeName,
    NSBackingStoreType, NSBitmapFormat, NSBitmapImageFileType, NSBitmapImageRep, NSButton,
    NSCursor, NSDeviceRGBColorSpace, NSDragOperation, NSDraggingContext, NSDraggingDestination,
    NSDraggingInfo, NSDraggingItem, NSDraggingSession, NSDraggingSource, NSEvent, NSEventMask,
    NSEventModifierFlags, NSEventPhase, NSEventSubtype, NSEventType,
    NSForegroundColorAttributeName, NSImage, NSImageScaling, NSImageView,
    NSMarkedClauseSegmentAttributeName, NSMenu, NSMenuItem, NSModalResponseOK, NSOpenPanel,
    NSPanel, NSPasteboard, NSPasteboardItem, NSPasteboardReadingOptionKey, NSPasteboardTypeFileURL,
    NSPasteboardTypeHTML, NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
    NSPasteboardURLReadingFileURLsOnlyKey, NSPasteboardWriting, NSSavePanel, NSStatusBar,
    NSStatusItem, NSTextInputClient, NSUnderlineColorAttributeName, NSUnderlineStyleAttributeName,
    NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState,
    NSVisualEffectView, NSWindow, NSWindowButton, NSWindowOrderingMode, NSWindowStyleMask,
    NSWindowTitleVisibility,
};
use objc2_core_foundation::CGSize;
use objc2_foundation::{
    NSArray, NSAttributedString, NSAttributedStringKey, NSData, NSDate, NSDefaultRunLoopMode,
    NSDictionary, NSNotFound, NSNumber, NSPoint, NSRange, NSRangePointer, NSRect, NSSize, NSString,
    NSUInteger, NSURL,
};
use objc2_quartz_core::{CALayer, CAMetalLayer};

use crate::ImeBridgeState;

struct MenuTable {
    next_tag: isize,
    entries: BTreeMap<isize, (u64, String)>,
}

impl MenuTable {
    const fn new() -> Self {
        Self {
            next_tag: 0,
            entries: BTreeMap::new(),
        }
    }
}

struct TrayMenuTable {
    next_tag: isize,
    entries: BTreeMap<isize, (u64, u64, u64)>,
}

impl TrayMenuTable {
    const fn new() -> Self {
        Self {
            next_tag: 0,
            entries: BTreeMap::new(),
        }
    }

    fn insert(&mut self, surface_id: u64, tray_id: u64, item_id: u64) -> isize {
        let mut candidate = self.next_tag;
        while self.entries.contains_key(&candidate) {
            candidate = candidate.checked_add(1).unwrap_or(0);
        }
        self.next_tag = candidate.checked_add(1).unwrap_or(0);
        self.entries
            .insert(candidate, (surface_id, tray_id, item_id));
        candidate
    }

    fn get(&self, tag: isize) -> Option<(u64, u64, u64)> {
        self.entries.get(&tag).copied()
    }

    fn remove_tray(&mut self, surface_id: u64, tray_id: u64) {
        self.entries.retain(|_, (owner_surface, owner_tray, _)| {
            *owner_surface != surface_id || *owner_tray != tray_id
        });
    }
}

const MAX_TRAY_SHELL_EVENTS: usize = 256;

/// `NSTextInputClient` 回调产生、供 `MacSurface` 翻译为 `ShellEvent` 的中间派发项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MacImeDispatch {
    CompositionBegan,
    CompositionUpdated {
        preedit: String,
        #[allow(dead_code)]
        cursor_utf16: usize,
    },
    CompositionEnded(String),
    CompositionCancelled,
    TextInput(String),
    Command {
        key: forma_runtime::native::NativeKey,
        modifiers: KeyModifiers,
    },
}

thread_local! {
    static MENU_COMMANDS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static MENU_TABLE: RefCell<MenuTable> = const { RefCell::new(MenuTable::new()) };
    static TRAY_MENU_TABLE: RefCell<TrayMenuTable> = const { RefCell::new(TrayMenuTable::new()) };
    static TRAY_SHELL_EVENTS: RefCell<VecDeque<(u64, crate::shell::ShellEvent)>> =
        const { RefCell::new(VecDeque::new()) };
    static AX_ACTIONS: RefCell<Vec<(u64, AxAction)>> = const { RefCell::new(Vec::new()) };
    static AX_CUSTOM_ACTIONS: RefCell<VecDeque<(u64, String)>> =
        const { RefCell::new(VecDeque::new()) };
    static MAC_IME_STATES: RefCell<BTreeMap<u64, ImeBridgeState>> = const { RefCell::new(BTreeMap::new()) };
    static MAC_IME_DEFAULT_RECT: Cell<Option<ImeCursorRect>> = const { Cell::new(None) };
    static MAC_IME_HIT_TESTS: RefCell<BTreeMap<u64, ImeHitTestSnapshot>> = const { RefCell::new(BTreeMap::new()) };
    static MAC_IME_DISPATCHES: RefCell<Vec<(u64, MacImeDispatch)>> = const { RefCell::new(Vec::new()) };
    static IME_EVENTS: RefCell<Vec<ImeEvent>> = const { RefCell::new(Vec::new()) };
    static IME_CONSUMED_KEYDOWN: Cell<bool> = const { Cell::new(false) };
    static MAC_DRAG_DROP_EVENTS: RefCell<BTreeMap<u64, VecDeque<DragDropEvent>>> =
        const { RefCell::new(BTreeMap::new()) };
}

static NEXT_MAC_WINDOW_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_MAC_SURFACE_ID: AtomicU64 = AtomicU64::new(1);

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFLocaleCopyPreferredLanguages() -> *const c_void;
    fn CFArrayGetCount(the_array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
    fn CFStringGetLength(the_string: *const c_void) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut core::ffi::c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> u8;
    fn CFRelease(cf: *const c_void);
}

const K_CFSTRING_ENCODING_UTF8: u32 = 0x0800_0100;

/// 读取 macOS `CFLocaleCopyPreferredLanguages()` 首项为 UTF-8 字符串。
pub(crate) fn query_system_locale() -> Option<String> {
    // SAFETY: CoreFoundation `CFLocaleCopyPreferredLanguages` follows the Create/Copy rule and
    // returns either null or a CFArray owned by the caller that must be released once.
    let arr = unsafe { CFLocaleCopyPreferredLanguages() };
    if arr.is_null() {
        return None;
    }
    let result = (|| {
        // SAFETY: `arr` is a non-null CFArray returned by `CFLocaleCopyPreferredLanguages`.
        let count = unsafe { CFArrayGetCount(arr) };
        if count <= 0 {
            return None;
        }
        // SAFETY: `0 < count` guarantees index 0 is in bounds; elements are CFString instances.
        let elem = unsafe { CFArrayGetValueAtIndex(arr, 0) };
        if elem.is_null() {
            return None;
        }
        // SAFETY: `elem` is a non-null CFString owned by `arr` for the duration of this call.
        let len = unsafe { CFStringGetLength(elem) };
        if len < 0 {
            return None;
        }
        // SAFETY: `elem` is valid and `len >= 0`.
        let max_len = unsafe { CFStringGetMaximumSizeForEncoding(len, K_CFSTRING_ENCODING_UTF8) };
        if max_len < 0 {
            return None;
        }
        let cap = usize::try_from(max_len).ok()?.checked_add(1)?;
        let cap_isize = isize::try_from(cap).ok()?;
        let mut buf = vec![0u8; cap];
        // SAFETY: `buf` provides `cap_isize` writable bytes for the NUL-terminated UTF-8 output.
        let ok = unsafe {
            CFStringGetCString(
                elem,
                buf.as_mut_ptr().cast::<core::ffi::c_char>(),
                cap_isize,
                K_CFSTRING_ENCODING_UTF8,
            )
        };
        if ok == 0 {
            return None;
        }
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        std::str::from_utf8(&buf[..nul]).ok().map(str::to_owned)
    })();
    // SAFETY: Matches the single owning reference returned by `CFLocaleCopyPreferredLanguages`.
    unsafe { CFRelease(arr) };
    result
}

const TASK_VM_INFO: u32 = 22;
const TASK_VM_INFO_REV7_WORDS: usize = 93;
const TASK_VM_INFO_RESIDENT_SIZE_WORD: usize = 4; // offset 16 (rev0)
const TASK_VM_INFO_RESIDENT_SIZE_PEAK_WORD: usize = 6; // offset 24 (rev0)
const TASK_VM_INFO_PHYS_FOOTPRINT_WORD: usize = 36; // offset 144 (rev1)
const TASK_VM_INFO_LEDGER_FOOTPRINT_PEAK_WORD: usize = 42; // offset 168 (rev3)
const KERN_SUCCESS: i32 = 0;
const RUSAGE_SELF: std::ffi::c_int = 0;

/// 64-bit Darwin `struct rusage` storage (`sizeof == 144`, `align == 8`, `ru_maxrss` at byte 32).
#[repr(C)]
struct MacRusage {
    words: [i64; 18],
}

const _: () = assert!(core::mem::size_of::<MacRusage>() == 144);
const _: () = assert!(core::mem::align_of::<MacRusage>() == 8);

// SAFETY: Standard Darwin libSystem declarations (`mach_task_self_`, `task_info`, `getrusage`)
// matching `<mach/task.h>`, `<mach/task_info.h>`, and `<sys/resource.h>` on 64-bit macOS.
unsafe extern "C" {
    static mach_task_self_: u32;
    fn task_info(
        target_task: u32,
        flavor: u32,
        task_info_out: *mut u32,
        task_info_out_cnt: *mut u32,
    ) -> i32;
    fn getrusage(who: std::ffi::c_int, usage: *mut MacRusage) -> std::ffi::c_int;
}

fn read_u64_pair(
    words: &[u32; TASK_VM_INFO_REV7_WORDS],
    count: u32,
    word_idx: usize,
) -> Option<u64> {
    if usize::try_from(count).ok()? < word_idx.checked_add(2)? {
        return None;
    }
    let lo = u64::from(words[word_idx]);
    let hi = u64::from(words[word_idx + 1]);
    Some(if cfg!(target_endian = "little") {
        lo | (hi << 32)
    } else {
        (lo << 32) | hi
    })
}

fn read_non_negative_i64_pair(
    words: &[u32; TASK_VM_INFO_REV7_WORDS],
    count: u32,
    word_idx: usize,
) -> Option<u64> {
    let raw = read_u64_pair(words, count, word_idx)?;
    u64::try_from(i64::from_ne_bytes(raw.to_ne_bytes()))
        .ok()
        .filter(|&b| b > 0)
}

fn query_task_vm_info() -> Option<([u32; TASK_VM_INFO_REV7_WORDS], u32)> {
    let mut words = [0u32; TASK_VM_INFO_REV7_WORDS];
    let mut count = TASK_VM_INFO_REV7_WORDS as u32;
    // SAFETY: `mach_task_self_` names the calling task; `words` holds `count` `natural_t` (u32)
    // slots matching `#pragma pack(push, 4)` XNU `task_vm_info` layout.
    let kr = unsafe {
        task_info(
            mach_task_self_,
            TASK_VM_INFO,
            words.as_mut_ptr(),
            &mut count,
        )
    };
    (kr == KERN_SUCCESS).then_some((words, count))
}

/// Query current macOS process physical footprint (falling back to `resident_size`) via
/// `mach task_info(TASK_VM_INFO)` (`SPEC-V6-05-R2`). Using `phys_footprint` excludes clean
/// shared/executable mmap pages, matching Activity Monitor and Jetsam reporting.
#[must_use]
pub fn resident_bytes() -> Option<u64> {
    let (words, count) = query_task_vm_info()?;
    read_u64_pair(&words, count, TASK_VM_INFO_PHYS_FOOTPRINT_WORD)
        .filter(|&b| b > 0)
        .or_else(|| {
            read_u64_pair(&words, count, TASK_VM_INFO_RESIDENT_SIZE_WORD).filter(|&b| b > 0)
        })
}

/// Query peak macOS process physical footprint via `mach task_info(TASK_VM_INFO)` (`ledger_phys_footprint_peak`),
/// falling back to `resident_size_peak` and `getrusage(RUSAGE_SELF)` (`ru_maxrss` is bytes on Darwin, `SPEC-V6-05-R2`).
#[must_use]
pub fn peak_resident_bytes() -> Option<u64> {
    if let Some((words, count)) = query_task_vm_info() {
        if let Some(peak) =
            read_non_negative_i64_pair(&words, count, TASK_VM_INFO_LEDGER_FOOTPRINT_PEAK_WORD)
        {
            return Some(peak);
        }
        if let Some(peak) =
            read_u64_pair(&words, count, TASK_VM_INFO_RESIDENT_SIZE_PEAK_WORD).filter(|&b| b > 0)
        {
            return Some(peak);
        }
    }
    let mut usage = MacRusage { words: [0; 18] };
    // SAFETY: `usage` is a zeroed 144-byte, 8-byte-aligned buffer matching Darwin 64-bit `struct rusage`.
    let rc = unsafe { getrusage(RUSAGE_SELF, &mut usage) };
    if rc != 0 {
        return None;
    }
    u64::try_from(usage.words[4]).ok().filter(|&b| b > 0)
}

/// 分配进程级唯一的 macOS 窗口 ID（避免多 `MacSurface` 实例共享线程局部表时冲突）。
pub(crate) fn alloc_window_id() -> u64 {
    NEXT_MAC_WINDOW_ID.fetch_add(1, Ordering::Relaxed)
}

/// Allocate a process-unique macOS surface ID for per-surface tray event routing.
pub(crate) fn alloc_surface_id() -> u64 {
    NEXT_MAC_SURFACE_ID.fetch_add(1, Ordering::Relaxed)
}

pub(crate) struct FormaAxCustomActionTargetIvars {
    node_id: u64,
    action_name: String,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = FormaAxCustomActionTargetIvars]
    #[name = "FormaAxCustomActionTarget"]
    pub(crate) struct FormaAxCustomActionTarget;

    impl FormaAxCustomActionTarget {
        #[unsafe(method(performCustomAction))]
        fn perform_custom_action(&self) -> bool {
            let ivars = self.ivars();
            AX_CUSTOM_ACTIONS.with(|queue| {
                let Ok(mut q) = queue.try_borrow_mut() else {
                    return false;
                };
                if q.len() >= MAX_TRAY_SHELL_EVENTS {
                    let _ = q.pop_front();
                }
                q.push_back((ivars.node_id, ivars.action_name.clone()));
                true
            })
        }
    }

    // SAFETY: `FormaAxCustomActionTarget` subclasses `NSObject`, satisfying `NSObjectProtocol`.
    unsafe impl NSObjectProtocol for FormaAxCustomActionTarget {}
);

impl FormaAxCustomActionTarget {
    fn new(mtm: MainThreadMarker, node_id: u64, action_name: String) -> Retained<Self> {
        let this = mtm
            .alloc::<Self>()
            .set_ivars(FormaAxCustomActionTargetIvars {
                node_id,
                action_name,
            });
        // SAFETY: `NSObject` designated `init` on main thread after ivar initialization.
        unsafe { msg_send![super(this), init] }
    }
}

pub(crate) struct FormaAxElementIvars {
    node_id: Cell<u64>,
    // Keeps weak-referenced `NSAccessibilityCustomAction` targets alive for this element's lifetime
    // with no back-reference cycle.
    custom_targets: RefCell<Vec<Retained<FormaAxCustomActionTarget>>>,
}

define_class!(
    #[unsafe(super = NSAccessibilityElement)]
    #[thread_kind = MainThreadOnly]
    #[ivars = FormaAxElementIvars]
    #[name = "FormaAxElement"]
    pub(crate) struct FormaAxElement;

    impl FormaAxElement {
        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_perform_press(&self) -> bool {
            let node_id = self.ivars().node_id.get();
            AX_ACTIONS.with(|queue| {
                let Ok(mut q) = queue.try_borrow_mut() else {
                    return false;
                };
                q.push((node_id, AxAction::Press));
                true
            })
        }
    }
);

impl FormaAxElement {
    pub(crate) fn new(mtm: MainThreadMarker, node_id: u64) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(FormaAxElementIvars {
            node_id: Cell::new(node_id),
            custom_targets: RefCell::new(Vec::new()),
        });
        // SAFETY: NSAccessibilityElement inherits NSObject init; ivars are initialized above on main thread.
        unsafe { msg_send![super(this), init] }
    }
}

/// 排空 VoiceOver 反向动作回调队列。
pub(crate) fn take_ax_actions() -> Vec<(u64, AxAction)> {
    AX_ACTIONS.with(|queue| std::mem::take(&mut *queue.borrow_mut()))
}

/// Drain queued executable `NSAccessibilityCustomAction` invocations `(packed_node_id, name)`.
pub(crate) fn take_ax_custom_actions() -> Vec<(u64, String)> {
    AX_CUSTOM_ACTIONS.with(|queue| {
        queue
            .try_borrow_mut()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    })
}

/// 计算字符串的 UTF-16 码元长度（emoji 代理对计为 2）。
pub(crate) fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// 将 AppKit 传入的 UTF-16 光标偏移安全钳制到 `preedit` 长度内。
pub(crate) fn clamp_utf16_cursor(preedit: &str, selected_location: usize) -> usize {
    let max_len = utf16_len(preedit);
    if selected_location == NSNotFound as usize {
        max_len
    } else {
        selected_location.min(max_len)
    }
}

/// Maps a UTF-16 code-unit range onto UTF-8 byte bounds snapped outward to scalar boundaries
/// so surrogate pairs are never split (`SPEC-V6-04-R1`).
pub(crate) fn utf16_range_to_utf8_bounds(
    s: &str,
    location: usize,
    length: usize,
) -> Option<(usize, usize, usize, usize)> {
    if location == NSNotFound as usize {
        return None;
    }
    let total_u16 = utf16_len(s);
    if location > total_u16 || (location == total_u16 && length > 0) {
        return None;
    }
    if length == 0 {
        let mut cur_u16 = 0usize;
        for (byte_idx, ch) in s.char_indices() {
            let ch_u16 = ch.len_utf16();
            let next_u16 = cur_u16 + ch_u16;
            if location == cur_u16 {
                return Some((byte_idx, byte_idx, cur_u16, cur_u16));
            }
            if location < next_u16 {
                // Interior of a surrogate pair: snap outward to cover the full scalar.
                return Some((byte_idx, byte_idx + ch.len_utf8(), cur_u16, next_u16));
            }
            cur_u16 = next_u16;
        }
        return Some((s.len(), s.len(), total_u16, total_u16));
    }
    let raw_end = location.saturating_add(length).min(total_u16);
    let mut byte_start = s.len();
    let mut byte_end = s.len();
    let mut u16_start = total_u16;
    let mut u16_end = total_u16;
    let mut found_start = false;
    let mut found_end = false;
    let mut cur_u16 = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        let ch_u16 = ch.len_utf16();
        let next_u16 = cur_u16 + ch_u16;
        if !found_start && location < next_u16 {
            byte_start = byte_idx;
            u16_start = cur_u16;
            found_start = true;
        }
        if found_start && !found_end && raw_end <= next_u16 {
            byte_end = byte_idx + ch.len_utf8();
            u16_end = next_u16;
            found_end = true;
            break;
        }
        cur_u16 = next_u16;
    }
    if !found_start {
        byte_start = s.len();
        u16_start = total_u16;
    }
    if !found_end {
        byte_end = s.len();
        u16_end = total_u16;
    }
    if byte_end < byte_start {
        byte_end = byte_start;
        u16_end = u16_start;
    }
    Some((byte_start, byte_end, u16_start, u16_end))
}

/// Replaces `range` (UTF-16 units) in `base` with `replacement`, returning `(merged, start_u16)`.
///
/// `location == NSNotFound` replaces all of `base`. Out-of-bounds non-`NSNotFound` ranges are
/// ignored (returning `base` unchanged rather than silently appending).
pub(crate) fn apply_utf16_replacement(
    base: &str,
    range: NSRange,
    replacement: &str,
) -> (String, usize) {
    if range.location == NSNotFound as usize {
        return (replacement.to_owned(), 0);
    }
    let Some((byte_start, byte_end, u16_start, _u16_end)) =
        utf16_range_to_utf8_bounds(base, range.location, range.length)
    else {
        return (base.to_owned(), utf16_len(base));
    };
    let mut merged =
        String::with_capacity(byte_start + replacement.len() + (base.len() - byte_end));
    merged.push_str(&base[..byte_start]);
    merged.push_str(replacement);
    merged.push_str(&base[byte_end..]);
    (merged, u16_start)
}

/// 把 FormaUI 视图左上原点光标矩形转换为 AppKit 视图左下原点 `NSRect`；
/// 非有限或负坐标/尺寸安全钳制为 `0.0`，避免候选窗定位到 NaN/Inf。
pub(crate) fn ime_caret_to_appkit_local(rect: ImeCursorRect, view_height: f64) -> NSRect {
    let vh = if view_height.is_finite() && view_height > 0.0 {
        view_height
    } else {
        0.0
    };
    let x = if rect.x.is_finite() {
        f64::from(rect.x).max(0.0)
    } else {
        0.0
    };
    let y = if rect.y.is_finite() {
        f64::from(rect.y).max(0.0)
    } else {
        0.0
    };
    let w = if rect.width.is_finite() {
        f64::from(rect.width).max(0.0)
    } else {
        0.0
    };
    let h = if rect.height.is_finite() {
        f64::from(rect.height).max(0.0)
    } else {
        0.0
    };
    let flipped_y = (vh - y - h).max(0.0);
    NSRect::new(NSPoint::new(x, flipped_y), NSSize::new(w, h))
}

/// 从 `NSTextInputClient` 的 `id` 参数安全提取 UTF-8 文本（支持 `NSString` 与 `NSAttributedString`）。
fn extract_objc_text(obj: &AnyObject) -> String {
    if let Some(ns_str) = obj.downcast_ref::<NSString>() {
        ns_str.to_string()
    } else if let Some(attr_str) = obj.downcast_ref::<NSAttributedString>() {
        attr_str.string().to_string()
    } else {
        String::new()
    }
}

fn ime_dispatch_len() -> usize {
    MAC_IME_DISPATCHES.with(|q| q.try_borrow().map_or(0, |v| v.len()))
}

fn record_ime_dispatch(window_id: u64, dispatch: MacImeDispatch, ime_event: Option<ImeEvent>) {
    MAC_IME_DISPATCHES.with(|q| {
        if let Ok(mut v) = q.try_borrow_mut() {
            v.push((window_id, dispatch));
        }
    });
    if let Some(ev) = ime_event {
        IME_EVENTS.with(|q| {
            if let Ok(mut v) = q.try_borrow_mut() {
                v.push(ev);
            }
        });
    }
}

fn ime_has_marked_text(window_id: u64) -> bool {
    MAC_IME_STATES.with(|states| {
        states
            .try_borrow()
            .ok()
            .and_then(|map| map.get(&window_id).map(ImeBridgeState::is_composing))
            .unwrap_or(false)
    })
}

fn ime_marked_range(window_id: u64) -> NSRange {
    MAC_IME_STATES.with(|states| {
        states
            .try_borrow()
            .ok()
            .and_then(|map| {
                let state = map.get(&window_id)?;
                if !state.is_composing() {
                    return None;
                }
                Some(NSRange::new(0, utf16_len(&state.preedit())))
            })
            .unwrap_or_else(|| NSRange::new(NSNotFound as usize, 0))
    })
}

fn ime_selected_range(window_id: u64) -> NSRange {
    let cursor = MAC_IME_STATES.with(|states| {
        states
            .try_borrow()
            .ok()
            .and_then(|map| map.get(&window_id).map(ImeBridgeState::cursor_utf16))
            .unwrap_or(0)
    });
    NSRange::new(cursor as usize, 0)
}

fn ime_cursor_rect_for_window(window_id: u64) -> ImeCursorRect {
    let per_win = MAC_IME_STATES.with(|states| {
        states
            .try_borrow()
            .ok()
            .and_then(|map| map.get(&window_id).and_then(ImeBridgeState::cursor_rect))
    });
    per_win
        .or_else(|| MAC_IME_DEFAULT_RECT.with(Cell::get))
        .unwrap_or(ImeCursorRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        })
}

fn handle_insert_text_with_range(window_id: u64, text: &str, replacement_range: NSRange) {
    let prev = MAC_IME_STATES.with(|states| {
        states.try_borrow().ok().and_then(|map| {
            let state = map.get(&window_id)?;
            state.is_composing().then(|| state.preedit().to_owned())
        })
    });
    if let Some(preedit) = prev {
        let effective = if replacement_range.location != NSNotFound as usize {
            if utf16_range_to_utf8_bounds(
                &preedit,
                replacement_range.location,
                replacement_range.length,
            )
            .is_none()
            {
                return;
            }
            apply_utf16_replacement(&preedit, replacement_range, text).0
        } else {
            text.to_owned()
        };
        handle_insert_text(window_id, &effective);
    } else {
        handle_insert_text(window_id, text);
    }
}

fn handle_insert_text(window_id: u64, text: &str) {
    let was_composing = ime_has_marked_text(window_id);
    if was_composing {
        if text.is_empty() {
            handle_unmark_text(window_id);
            return;
        }
        let ev = MAC_IME_STATES.with(|states| {
            let Ok(mut map) = states.try_borrow_mut() else {
                return None;
            };
            Some(map.entry(window_id).or_default().commit(text))
        });
        if let Some(ev) = ev {
            record_ime_dispatch(
                window_id,
                MacImeDispatch::CompositionEnded(text.to_owned()),
                Some(ev),
            );
        }
    } else if !text.is_empty() && !text.chars().all(char::is_control) {
        record_ime_dispatch(window_id, MacImeDispatch::TextInput(text.to_owned()), None);
    }
}

fn handle_set_marked_text_with_range(
    window_id: u64,
    text: &str,
    selected_location: usize,
    replacement_range: NSRange,
) {
    let prev = MAC_IME_STATES.with(|states| {
        states.try_borrow().ok().and_then(|map| {
            let state = map.get(&window_id)?;
            state.is_composing().then(|| state.preedit().to_owned())
        })
    });
    if let Some(preedit) = prev
        && replacement_range.location != NSNotFound as usize
    {
        if utf16_range_to_utf8_bounds(
            &preedit,
            replacement_range.location,
            replacement_range.length,
        )
        .is_none()
        {
            return;
        }
        let (merged, start_u16) = apply_utf16_replacement(&preedit, replacement_range, text);
        let cursor = start_u16.saturating_add(clamp_utf16_cursor(text, selected_location));
        handle_set_marked_text(window_id, &merged, cursor);
    } else {
        handle_set_marked_text(window_id, text, selected_location);
    }
}

fn handle_set_marked_text(window_id: u64, text: &str, selected_location: usize) {
    let cursor_utf16 = clamp_utf16_cursor(text, selected_location);
    let cursor_u32 = u32::try_from(cursor_utf16).unwrap_or(u32::MAX);
    let (was_composing, ime_event) = MAC_IME_STATES.with(|states| {
        let Ok(mut map) = states.try_borrow_mut() else {
            return (false, None);
        };
        let state = map.entry(window_id).or_default();
        let was_composing = state.is_composing();
        let ev = state.set_preedit(text, cursor_u32);
        (was_composing, Some(ev))
    });
    let Some(ime_event) = ime_event else {
        return;
    };
    if text.is_empty() {
        if was_composing {
            record_ime_dispatch(
                window_id,
                MacImeDispatch::CompositionCancelled,
                Some(ime_event),
            );
        }
        return;
    }
    if !was_composing {
        record_ime_dispatch(
            window_id,
            MacImeDispatch::CompositionBegan,
            Some(ImeEvent::Begin),
        );
    }
    record_ime_dispatch(
        window_id,
        MacImeDispatch::CompositionUpdated {
            preedit: text.to_owned(),
            cursor_utf16,
        },
        Some(ime_event),
    );
}

fn handle_unmark_text(window_id: u64) {
    let ev = MAC_IME_STATES.with(|states| {
        let Ok(mut map) = states.try_borrow_mut() else {
            return None;
        };
        let state = map.get_mut(&window_id)?;
        if !state.is_composing() {
            return None;
        }
        Some(state.cancel())
    });
    if let Some(ev) = ev {
        record_ime_dispatch(window_id, MacImeDispatch::CompositionCancelled, Some(ev));
    }
}

/// 判断 `keyDown:` 是否应交给 AppKit `interpretKeyEvents:` 处理：
/// 活跃组合态优先交给输入法；非组合态下 `Cmd`/`Ctrl` 快捷键与未按 `Option` 的
/// `Space` (`keyCode == 49`) 直通 `MacSurface::translate`，保留快捷键与
/// `NativeKey::Space` 激活语义，同时允许 `Option+Space` 经输入法输出 NBSP (`\u{a0}`)。
pub(crate) fn should_route_keydown_to_ime(
    has_marked_text: bool,
    mods: KeyModifiers,
    key_code: u16,
) -> bool {
    if has_marked_text {
        return true;
    }
    if mods.contains(KeyModifiers::META) || mods.contains(KeyModifiers::CTRL) {
        return false;
    }
    key_code != 49 || mods.contains(KeyModifiers::ALT)
}

pub(crate) struct FormaContentViewIvars {
    window_id: Cell<u64>,
}

define_class!(
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[ivars = FormaContentViewIvars]
    #[name = "FormaContentView"]
    pub(crate) struct FormaContentView;

    impl FormaContentView {
        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            let window_id = self.ivars().window_id.get();
            let mods = event_modifiers(event);
            let key_code = event_key_code(event);
            let was_composing = ime_has_marked_text(window_id);
            if !should_route_keydown_to_ime(was_composing, mods, key_code) {
                return;
            }
            let before_len = ime_dispatch_len();
            self.interpretKeyEvents(&NSArray::from_slice(&[event]));
            let after_len = ime_dispatch_len();
            let is_composing = ime_has_marked_text(window_id);
            if was_composing || is_composing || after_len > before_len {
                IME_CONSUMED_KEYDOWN.with(|c| c.set(true));
            }
        }
    }

    // SAFETY: `FormaContentView` is a `MainThreadOnly` `NSView` subclass implementing AppKit
    // `NSTextInputClient` methods with exact Objective-C selector signatures on the main thread.
    unsafe impl NSTextInputClient for FormaContentView {
        #[unsafe(method(insertText:replacementRange:))]
        // SAFETY: invoked by AppKit on the main thread with a valid `NSString`/`NSAttributedString` object.
        unsafe fn insert_text_replacement_range(
            &self,
            string: &AnyObject,
            replacement_range: NSRange,
        ) {
            let text = extract_objc_text(string);
            handle_insert_text_with_range(self.ivars().window_id.get(), &text, replacement_range);
        }

        #[unsafe(method(doCommandBySelector:))]
        // SAFETY: invoked by AppKit on the main thread with a valid Objective-C `Sel`.
        unsafe fn do_command_by_selector(&self, selector: Sel) {
            let name = selector.name().to_string_lossy();
            if let Some((key, modifiers)) = map_ime_selector_to_command(&name) {
                record_ime_dispatch(
                    self.ivars().window_id.get(),
                    MacImeDispatch::Command { key, modifiers },
                    None,
                );
            }
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        // SAFETY: invoked by AppKit on the main thread with a valid `NSString`/`NSAttributedString` object.
        unsafe fn set_marked_text_selected_range_replacement_range(
            &self,
            string: &AnyObject,
            selected_range: NSRange,
            replacement_range: NSRange,
        ) {
            let text = extract_objc_text(string);
            handle_set_marked_text_with_range(
                self.ivars().window_id.get(),
                &text,
                selected_range.location,
                replacement_range,
            );
        }

        #[unsafe(method(unmarkText))]
        fn unmark_text(&self) {
            handle_unmark_text(self.ivars().window_id.get());
        }

        #[unsafe(method(selectedRange))]
        fn selected_range(&self) -> NSRange {
            ime_selected_range(self.ivars().window_id.get())
        }

        #[unsafe(method(markedRange))]
        fn marked_range(&self) -> NSRange {
            ime_marked_range(self.ivars().window_id.get())
        }

        #[unsafe(method(hasMarkedText))]
        fn has_marked_text(&self) -> bool {
            ime_has_marked_text(self.ivars().window_id.get())
        }

        #[unsafe(method(attributedSubstringForProposedRange:actualRange:))]
        // SAFETY: invoked by AppKit on the main thread; non-null `actual_range` must be writable.
        unsafe fn attributed_substring_for_proposed_range_actual_range(
            &self,
            range: NSRange,
            actual_range: NSRangePointer,
        ) -> *mut NSAttributedString {
            let window_id = self.ivars().window_id.get();
            let preedit = MAC_IME_STATES.with(|states| {
                states.try_borrow().ok().and_then(|map| {
                    let state = map.get(&window_id)?;
                    state.is_composing().then(|| state.preedit().to_owned())
                })
            });
            let resolved = preedit.as_deref().and_then(|text| {
                let (b_start, b_end, u_start, u_end) =
                    utf16_range_to_utf8_bounds(text, range.location, range.length)?;
                Some((&text[b_start..b_end], NSRange::new(u_start, u_end - u_start)))
            });
            let Some((slice, out_range)) = resolved else {
                if !actual_range.is_null() {
                    // SAFETY: caller guarantees `actual_range` is writable when non-null per NSTextInputClient.
                    unsafe {
                        actual_range.write(NSRange::new(NSNotFound as usize, 0));
                    }
                }
                return core::ptr::null_mut();
            };
            if !actual_range.is_null() {
                // SAFETY: caller guarantees `actual_range` is writable when non-null per NSTextInputClient.
                unsafe {
                    actual_range.write(out_range);
                }
            }
            let attr = NSAttributedString::initWithString(
                NSAttributedString::alloc(),
                &NSString::from_str(slice),
            );
            Retained::autorelease_return(attr)
        }

        #[unsafe(method(validAttributesForMarkedText))]
        fn valid_attributes_for_marked_text(&self) -> *mut NSArray<NSAttributedStringKey> {
            // SAFETY: AppKit attribute-key constants are immutable static references.
            let keys = unsafe {
                [
                    NSUnderlineStyleAttributeName,
                    NSUnderlineColorAttributeName,
                    NSMarkedClauseSegmentAttributeName,
                    NSForegroundColorAttributeName,
                    NSBackgroundColorAttributeName,
                ]
            };
            Retained::autorelease_return(NSArray::from_slice(&keys))
        }

        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        // SAFETY: invoked by AppKit on the main thread; non-null `actual_range` must be writable.
        unsafe fn first_rect_for_character_range_actual_range(
            &self,
            range: NSRange,
            actual_range: NSRangePointer,
        ) -> NSRect {
            let window_id = self.ivars().window_id.get();
            if !actual_range.is_null() {
                let out_range = MAC_IME_STATES.with(|states| {
                    states
                        .try_borrow()
                        .ok()
                        .and_then(|map| {
                            let state = map.get(&window_id)?;
                            if !state.is_composing() {
                                return None;
                            }
                            Some(NSRange::new(0, utf16_len(&state.preedit())))
                        })
                        .unwrap_or(range)
                });
                // SAFETY: caller guarantees `actual_range` is writable when non-null per NSTextInputClient.
                unsafe {
                    actual_range.write(out_range);
                }
            }
            let caret = ime_cursor_rect_for_window(window_id);
            let local = ime_caret_to_appkit_local(caret, self.bounds().size.height);
            let win_rect = self.convertRect_toView(local, None);
            if let Some(window) = self.window() {
                window.convertRectToScreen(win_rect)
            } else {
                win_rect
            }
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn character_index_for_point(&self, point: NSPoint) -> NSUInteger {
            if !point.x.is_finite() || !point.y.is_finite() {
                return NSNotFound as NSUInteger;
            }
            let win_pt = if let Some(window) = self.window() {
                window.convertPointFromScreen(point)
            } else {
                point
            };
            let local = self.convertPoint_fromView(win_pt, None);
            let view_h = self.bounds().size.height;
            if !local.x.is_finite() || !local.y.is_finite() || !view_h.is_finite() {
                return NSNotFound as NSUInteger;
            }
            let view_x = local.x as f32;
            let view_y = (view_h - local.y) as f32;
            let window_id = self.ivars().window_id.get();
            if let Some(idx) = MAC_IME_HIT_TESTS.with(|tables| {
                tables
                    .try_borrow()
                    .ok()
                    .and_then(|map| map.get(&window_id).and_then(|s| s.hit_test(view_x, view_y)))
            }) {
                return idx as NSUInteger;
            }
            // Detached-probe fallback when no ImeHitTestSnapshot has been pushed yet.
            let preedit = MAC_IME_STATES.with(|states| {
                states
                    .try_borrow()
                    .ok()
                    .and_then(|map| map.get(&window_id).map(|s| s.preedit().to_owned()))
                    .unwrap_or_default()
            });
            let caret = ime_cursor_rect_for_window(window_id);
            fallback_utf16_index_for_x(&preedit, caret, f64::from(view_x)) as NSUInteger
        }
    }

    // SAFETY: `FormaContentView` inherits from `NSView`/`NSObject`, satisfying `NSObjectProtocol`.
    unsafe impl NSObjectProtocol for FormaContentView {}

    // SAFETY: `FormaContentView` is a `MainThreadOnly` `NSView` implementing `NSDraggingDestination`
    // callbacks with exact AppKit selector signatures on the main thread.
    unsafe impl NSDraggingDestination for FormaContentView {
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            let pb = sender.draggingPasteboard();
            let items = read_pasteboard_drag_items(&pb);
            let (x, y) = drag_point_to_top_left(self, sender.draggingLocation());
            push_mac_drag_drop_event(
                self.ivars().window_id.get(),
                DragDropEvent::Enter(items, x, y),
            );
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> NSDragOperation {
            let (x, y) = drag_point_to_top_left(self, sender.draggingLocation());
            push_mac_drag_drop_event(self.ivars().window_id.get(), DragDropEvent::Over(x, y));
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _sender: Option<&ProtocolObject<dyn NSDraggingInfo>>) {
            push_mac_drag_drop_event(self.ivars().window_id.get(), DragDropEvent::Leave);
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, sender: &ProtocolObject<dyn NSDraggingInfo>) -> bool {
            let pb = sender.draggingPasteboard();
            if let Some(payload) = read_pasteboard_payload_from(&pb)
                && !payload.is_empty()
                && payload.validate().is_ok()
            {
                let (x, y) = drag_point_to_top_left(self, sender.draggingLocation());
                push_mac_drag_drop_event(
                    self.ivars().window_id.get(),
                    DragDropEvent::Drop(payload, x, y),
                );
                true
            } else {
                push_mac_drag_drop_event(self.ivars().window_id.get(), DragDropEvent::Leave);
                false
            }
        }
    }
);

impl FormaContentView {
    pub(crate) fn new(mtm: MainThreadMarker, window_id: u64, frame: NSRect) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(FormaContentViewIvars {
            window_id: Cell::new(window_id),
        });
        // SAFETY: NSView designated initializer initWithFrame:; ivars are initialized above on main thread.
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        // SAFETY: AppKit global pasteboard type constants are immutable static references.
        let drag_types = unsafe {
            NSArray::from_slice(&[
                NSPasteboardTypeString,
                NSPasteboardTypeHTML,
                NSPasteboardTypePNG,
                NSPasteboardTypeTIFF,
                NSPasteboardTypeFileURL,
            ])
        };
        view.registerForDraggedTypes(&drag_types);
        view
    }
}

fn drag_point_to_top_left(view: &NSView, win_pt: NSPoint) -> (f32, f32) {
    let local = view.convertPoint_fromView(win_pt, None);
    let h = view.bounds().size.height;
    let x = if local.x.is_finite() {
        local.x as f32
    } else {
        0.0
    };
    let y_raw = h - local.y;
    let y = if y_raw.is_finite() { y_raw as f32 } else { 0.0 };
    (x, y)
}

fn push_mac_drag_drop_event(window_id: u64, event: DragDropEvent) {
    if event.validate().is_err() {
        return;
    }
    MAC_DRAG_DROP_EVENTS.with(|map| {
        if let Ok(mut guard) = map.try_borrow_mut() {
            let queue = guard.entry(window_id).or_default();
            if queue.len() >= crate::common::drag_drop::MAX_DRAG_DROP_QUEUE {
                let _ = queue.pop_front();
            }
            queue.push_back(event);
        }
    });
}

/// 排空指定窗口的 `NSDraggingDestination` 原始拖放事件。
pub(crate) fn take_drag_drop_events_for_window(window_id: u64) -> Vec<DragDropEvent> {
    MAC_DRAG_DROP_EVENTS.with(|map| {
        map.try_borrow_mut()
            .ok()
            .and_then(|mut guard| guard.get_mut(&window_id).map(|q| q.drain(..).collect()))
            .unwrap_or_default()
    })
}

/// 清理已关闭窗口在 `MAC_DRAG_DROP_EVENTS` 中的残留队列。
pub(crate) fn clear_drag_drop_events_for_window(window_id: u64) {
    MAC_DRAG_DROP_EVENTS.with(|map| {
        if let Ok(mut guard) = map.try_borrow_mut() {
            guard.remove(&window_id);
        }
    });
}

/// 更新 macOS IME 全局回退候选窗光标矩形。
pub(crate) fn set_ime_cursor_rect(rect: ImeCursorRect) {
    MAC_IME_DEFAULT_RECT.with(|slot| slot.set(Some(rect)));
}

/// 更新指定窗口的 macOS IME 候选窗光标矩形（隔离多窗口状态）。
pub(crate) fn set_ime_cursor_rect_for_window(window_id: u64, rect: ImeCursorRect) {
    MAC_IME_STATES.with(|states| {
        if let Ok(mut map) = states.try_borrow_mut() {
            map.entry(window_id).or_default().set_cursor_rect(rect);
        }
    });
}

/// 更新指定窗口的 macOS IME 命中测试快照(`characterIndexForPoint:`)。
pub(crate) fn set_ime_hit_test_for_window(window_id: u64, snapshot: Option<ImeHitTestSnapshot>) {
    MAC_IME_HIT_TESTS.with(|tables| {
        if let Ok(mut map) = tables.try_borrow_mut() {
            match snapshot {
                Some(snap) => {
                    map.insert(window_id, snap);
                }
                None => {
                    map.remove(&window_id);
                }
            }
        }
    });
}

fn is_wide_ime_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x1100..=0x115F
            | 0x2E80..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    )
}

fn fallback_utf16_index_for_x(preedit: &str, caret: ImeCursorRect, view_x: f64) -> usize {
    if preedit.is_empty() || !caret.height.is_finite() || caret.height <= 0.0 || !view_x.is_finite()
    {
        return 0;
    }
    let h = f64::from(caret.height);
    let mut cursor_x = if caret.x.is_finite() {
        f64::from(caret.x)
    } else {
        0.0
    };
    let mut utf16_offset = 0usize;
    let mut best_offset = 0usize;
    let mut best_dist = (view_x - cursor_x).abs();
    for ch in preedit.chars() {
        let step = if is_wide_ime_char(ch) { h } else { h * 0.55 };
        cursor_x += step;
        utf16_offset = utf16_offset.saturating_add(ch.len_utf16());
        let dist = (view_x - cursor_x).abs();
        if dist < best_dist {
            best_dist = dist;
            best_offset = utf16_offset;
        }
    }
    best_offset
}

/// 将 AppKit `doCommandBySelector:` 选择器名映射为 `(NativeKey, KeyModifiers)`。
pub(crate) fn map_ime_selector_to_command(
    selector_name: &str,
) -> Option<(forma_runtime::native::NativeKey, KeyModifiers)> {
    use forma_runtime::native::NativeKey as K;
    let none = KeyModifiers::default();
    let shift = KeyModifiers::from_bits(KeyModifiers::SHIFT);
    let alt = KeyModifiers::from_bits(KeyModifiers::ALT);
    let alt_shift = KeyModifiers::from_bits(KeyModifiers::ALT | KeyModifiers::SHIFT);
    Some(match selector_name {
        "deleteBackward:" => (K::Backspace, none),
        "deleteForward:" => (K::Delete, none),
        "deleteWordBackward:" => (K::Backspace, alt),
        "deleteWordForward:" => (K::Delete, alt),
        "moveLeft:" => (K::ArrowLeft, none),
        "moveRight:" => (K::ArrowRight, none),
        "moveUp:" => (K::ArrowUp, none),
        "moveDown:" => (K::ArrowDown, none),
        "moveWordLeft:" => (K::ArrowLeft, alt),
        "moveWordRight:" => (K::ArrowRight, alt),
        "moveLeftAndModifySelection:" => (K::ArrowLeft, shift),
        "moveRightAndModifySelection:" => (K::ArrowRight, shift),
        "moveUpAndModifySelection:" => (K::ArrowUp, shift),
        "moveDownAndModifySelection:" => (K::ArrowDown, shift),
        "moveWordLeftAndModifySelection:" => (K::ArrowLeft, alt_shift),
        "moveWordRightAndModifySelection:" => (K::ArrowRight, alt_shift),
        "moveToBeginningOfLine:" | "moveToLeftEndOfLine:" => (K::Home, none),
        "moveToEndOfLine:" | "moveToRightEndOfLine:" => (K::End, none),
        "moveToBeginningOfLineAndModifySelection:" | "moveToLeftEndOfLineAndModifySelection:" => {
            (K::Home, shift)
        }
        "moveToEndOfLineAndModifySelection:" | "moveToRightEndOfLineAndModifySelection:" => {
            (K::End, shift)
        }
        "insertNewline:" | "insertNewlineIgnoringFieldEditor:" => (K::Enter, none),
        "insertTab:" => (K::Tab, none),
        "insertBacktab:" => (K::Tab, shift),
        "cancelOperation:" => (K::Escape, none),
        _ => return None,
    })
}

/// 清理已关闭窗口在 `MAC_IME_STATES`、`MAC_IME_HIT_TESTS` 与 `MAC_IME_DISPATCHES` 中的组合、派发与光标状态；
/// 仅当 `clear_default_rect` 为 `true` 且所有窗口状态均已清空时，才清除全局回退矩形 `MAC_IME_DEFAULT_RECT`。
pub(crate) fn clear_ime_state_for_window(window_id: u64, clear_default_rect: bool) {
    let is_empty = MAC_IME_STATES.with(|states| {
        let Ok(mut map) = states.try_borrow_mut() else {
            return false;
        };
        map.remove(&window_id);
        map.is_empty()
    });
    MAC_IME_HIT_TESTS.with(|tables| {
        if let Ok(mut map) = tables.try_borrow_mut() {
            map.remove(&window_id);
        }
    });
    MAC_IME_DISPATCHES.with(|q| {
        if let Ok(mut v) = q.try_borrow_mut() {
            v.retain(|(wid, _)| *wid != window_id);
        }
    });
    if clear_default_rect && is_empty {
        MAC_IME_DEFAULT_RECT.with(|slot| slot.set(None));
    }
}

/// 清除最近一次 `keyDown:` 的 IME 消费标记。
pub(crate) fn clear_consumed_keydown() {
    IME_CONSUMED_KEYDOWN.with(|c| c.set(false));
}

/// 取出并重置最近一次 `keyDown:` 的 IME 消费标记。
pub(crate) fn take_consumed_keydown() -> bool {
    IME_CONSUMED_KEYDOWN.with(|c| c.replace(false))
}

/// 排空来自 `FormaContentView` 的 `ShellEvent` 级 IME / 文本输入派发队列。
pub(crate) fn take_mac_ime_dispatches() -> Vec<(u64, MacImeDispatch)> {
    MAC_IME_DISPATCHES.with(|q| {
        q.try_borrow_mut()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    })
}

/// 排空 macOS IME 预编辑/提交/取消事件队列。
pub(crate) fn take_ime_events() -> Vec<ImeEvent> {
    IME_EVENTS.with(|q| {
        q.try_borrow_mut()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    })
}

/// 仅供 `tests/macos_ime.rs` 通过真实 Objective-C 选择器验证 `NSTextInputClient` 协议一致性。
#[doc(hidden)]
pub fn ime_probe_conforms_to_client(view: &NSView) -> bool {
    let Some(protocol) = objc2::runtime::AnyProtocol::get(c"NSTextInputClient") else {
        return false;
    };
    // SAFETY: `conformsToProtocol:` is implemented on `NSObject` and `protocol` is a live runtime protocol.
    unsafe { msg_send![view, conformsToProtocol: protocol] }
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `setMarkedText:selectedRange:replacementRange:`。
#[doc(hidden)]
pub fn ime_probe_set_marked_text(view: &NSView, text: &str, cursor_utf16: usize, attributed: bool) {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    let ns = NSString::from_str(text);
    let selected = NSRange::new(cursor_utf16, 0);
    let replacement = NSRange::new(NSNotFound as usize, 0);
    if attributed {
        let attr = NSAttributedString::initWithString(NSAttributedString::alloc(), &ns);
        let obj: &AnyObject = attr.as_ref();
        // SAFETY: dispatches the `NSTextInputClient` selector with a valid `NSAttributedString`.
        unsafe {
            let _: () = msg_send![
                view,
                setMarkedText: obj,
                selectedRange: selected,
                replacementRange: replacement,
            ];
        }
    } else {
        let obj: &AnyObject = ns.as_ref();
        // SAFETY: dispatches the `NSTextInputClient` selector with a valid `NSString`.
        unsafe {
            let _: () = msg_send![
                view,
                setMarkedText: obj,
                selectedRange: selected,
                replacementRange: replacement,
            ];
        }
    }
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `insertText:replacementRange:`。
#[doc(hidden)]
pub fn ime_probe_insert_text(view: &NSView, text: &str, attributed: bool) {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    let ns = NSString::from_str(text);
    let replacement = NSRange::new(NSNotFound as usize, 0);
    if attributed {
        let attr = NSAttributedString::initWithString(NSAttributedString::alloc(), &ns);
        let obj: &AnyObject = attr.as_ref();
        // SAFETY: dispatches the `NSTextInputClient` selector with a valid `NSAttributedString`.
        unsafe {
            let _: () = msg_send![
                view,
                insertText: obj,
                replacementRange: replacement,
            ];
        }
    } else {
        let obj: &AnyObject = ns.as_ref();
        // SAFETY: dispatches the `NSTextInputClient` selector with a valid `NSString`.
        unsafe {
            let _: () = msg_send![
                view,
                insertText: obj,
                replacementRange: replacement,
            ];
        }
    }
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `unmarkText`。
#[doc(hidden)]
pub fn ime_probe_unmark_text(view: &NSView) {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    // SAFETY: dispatches `NSTextInputClient::unmarkText`.
    unsafe {
        let _: () = msg_send![view, unmarkText];
    }
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `hasMarkedText`。
#[doc(hidden)]
pub fn ime_probe_has_marked_text(view: &NSView) -> bool {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    // SAFETY: dispatches `NSTextInputClient::hasMarkedText`.
    unsafe { msg_send![view, hasMarkedText] }
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `markedRange`。
#[doc(hidden)]
pub fn ime_probe_marked_range(view: &NSView) -> (usize, usize) {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    // SAFETY: dispatches `NSTextInputClient::markedRange`.
    let range: NSRange = unsafe { msg_send![view, markedRange] };
    (range.location, range.length)
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `selectedRange`。
#[doc(hidden)]
pub fn ime_probe_selected_range(view: &NSView) -> (usize, usize) {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    // SAFETY: dispatches `NSTextInputClient::selectedRange`.
    let range: NSRange = unsafe { msg_send![view, selectedRange] };
    (range.location, range.length)
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `firstRectForCharacterRange:actualRange:`。
#[doc(hidden)]
pub fn ime_probe_first_rect(view: &NSView, loc: usize, len: usize) -> ([f64; 4], (usize, usize)) {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    let range = NSRange::new(loc, len);
    let mut actual = NSRange::new(NSNotFound as usize, 0);
    let ptr: NSRangePointer = &mut actual;
    // SAFETY: `ptr` points to a valid mutable `NSRange` on the stack for the duration of the call.
    let rect: NSRect = unsafe {
        msg_send![
            view,
            firstRectForCharacterRange: range,
            actualRange: ptr,
        ]
    };
    (
        [
            rect.origin.x,
            rect.origin.y,
            rect.size.width,
            rect.size.height,
        ],
        (actual.location, actual.length),
    )
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `characterIndexForPoint:`。
#[doc(hidden)]
pub fn ime_probe_character_index_for_point(view: &NSView, screen_x: f64, screen_y: f64) -> usize {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    let point = NSPoint::new(screen_x, screen_y);
    // SAFETY: `view` conforms to `NSTextInputClient` (asserted above) and `point` is a valid `NSPoint`.
    let idx: NSUInteger = unsafe { msg_send![view, characterIndexForPoint: point] };
    idx as usize
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `setMarkedText:selectedRange:replacementRange:`（含替换范围）。
#[doc(hidden)]
pub fn ime_probe_set_marked_text_with_range(
    view: &NSView,
    text: &str,
    cursor_utf16: usize,
    rep_loc: usize,
    rep_len: usize,
) {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    let ns = NSString::from_str(text);
    let obj: &AnyObject = ns.as_ref();
    let selected = NSRange::new(cursor_utf16, 0);
    let replacement = NSRange::new(rep_loc, rep_len);
    // SAFETY: dispatches the `NSTextInputClient` selector with a valid `NSString` and `NSRange`s.
    unsafe {
        let _: () = msg_send![
            view,
            setMarkedText: obj,
            selectedRange: selected,
            replacementRange: replacement,
        ];
    }
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `insertText:replacementRange:`（含替换范围）。
#[doc(hidden)]
pub fn ime_probe_insert_text_with_range(view: &NSView, text: &str, rep_loc: usize, rep_len: usize) {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    let ns = NSString::from_str(text);
    let obj: &AnyObject = ns.as_ref();
    let replacement = NSRange::new(rep_loc, rep_len);
    // SAFETY: dispatches the `NSTextInputClient` selector with a valid `NSString` and `NSRange`.
    unsafe {
        let _: () = msg_send![
            view,
            insertText: obj,
            replacementRange: replacement,
        ];
    }
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `attributedSubstringForProposedRange:actualRange:`。
#[doc(hidden)]
pub fn ime_probe_attributed_substring(
    view: &NSView,
    loc: usize,
    len: usize,
) -> Option<(String, (usize, usize))> {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    let proposed = NSRange::new(loc, len);
    let mut actual = NSRange::new(NSNotFound as usize, 0);
    let ptr: NSRangePointer = &mut actual;
    // SAFETY: `view` conforms to `NSTextInputClient` and `ptr` points to writable stack `NSRange`.
    let attr: Option<Retained<NSAttributedString>> = unsafe {
        msg_send![
            view,
            attributedSubstringForProposedRange: proposed,
            actualRange: ptr,
        ]
    };
    attr.map(|s| (s.string().to_string(), (actual.location, actual.length)))
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `validAttributesForMarkedText`。
#[doc(hidden)]
pub fn ime_probe_valid_attributes(view: &NSView) -> Vec<String> {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    // SAFETY: `view` conforms to `NSTextInputClient` and method returns an `NSArray<NSAttributedStringKey>`.
    let attrs: Option<Retained<NSArray<NSAttributedStringKey>>> =
        unsafe { msg_send![view, validAttributesForMarkedText] };
    attrs
        .map(|arr| arr.iter().map(|k| k.to_string()).collect())
        .unwrap_or_default()
}

/// 仅供 `tests/macos_ime.rs` 向视图派发 `doCommandBySelector:`。
#[doc(hidden)]
pub fn ime_probe_do_command_by_selector(view: &NSView, selector_name: &str) {
    assert!(
        ime_probe_conforms_to_client(view),
        "view must conform to NSTextInputClient"
    );
    let Ok(cstr) = std::ffi::CString::new(selector_name) else {
        return;
    };
    let selector = Sel::register(&cstr);
    // SAFETY: `view` conforms to `NSTextInputClient` (asserted above) and `selector` is registered.
    unsafe {
        let _: () = msg_send![view, doCommandBySelector: selector];
    }
}

/// 读取系统剪贴板纯文本（`NSPasteboard::generalPasteboard`，仅限主线程）。
pub(crate) fn read_pasteboard_text(_mtm: MainThreadMarker) -> Option<String> {
    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: NSPasteboardTypeString is an immutable AppKit global string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    pasteboard
        .stringForType(string_type)
        .map(|s| s.to_string())
        .filter(|s| s.len() <= forma_kernel::MAX_CLIPBOARD_BYTES)
}

/// 写入系统剪贴板纯文本（强制 `<= 4 MiB` 校验，仅限主线程）。
pub(crate) fn write_pasteboard_text(_mtm: MainThreadMarker, text: &str) -> Result<(), FormaError> {
    crate::guard_clipboard_write(true, text)?;
    let pasteboard = NSPasteboard::generalPasteboard();
    let _ = pasteboard.clearContents();
    // SAFETY: NSPasteboardTypeString is an immutable AppKit global string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    if pasteboard.setString_forType(&NSString::from_str(text), string_type) {
        Ok(())
    } else {
        Err(FormaError::InvalidOperation {
            reason: "NSPasteboard setString failed".to_owned(),
        })
    }
}

/// 严格校验 `NSBitmapImageRep` 并解码为非预乘 RGBA8 [`ImageBuffer`]。
fn decode_bitmap_rep(rep: &NSBitmapImageRep) -> Option<ImageBuffer> {
    if rep.isPlanar() {
        return None;
    }
    if rep.bitsPerSample() != 8 {
        return None;
    }
    let fmt = rep.bitmapFormat();
    if fmt.contains(NSBitmapFormat::FloatingPointSamples) {
        return None;
    }
    let samples = usize::try_from(rep.samplesPerPixel()).ok()?;
    if samples != 3 && samples != 4 {
        return None;
    }
    let width = u32::try_from(rep.pixelsWide()).ok()?;
    let height = u32::try_from(rep.pixelsHigh()).ok()?;
    if width == 0
        || height == 0
        || width > MAX_CLIPBOARD_IMAGE_DIM
        || height > MAX_CLIPBOARD_IMAGE_DIM
    {
        return None;
    }
    let rgba_len = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if rgba_len > MAX_CLIPBOARD_IMAGE_BYTES {
        return None;
    }
    let bytes_per_row = usize::try_from(rep.bytesPerRow()).ok()?;
    let min_row = (width as usize).checked_mul(samples)?;
    if bytes_per_row < min_row {
        return None;
    }
    let total_src = bytes_per_row.checked_mul(height as usize)?;
    let ptr = rep.bitmapData();
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `ptr` is owned by `rep` (alive for this function) and `bytes_per_row * height`
    // is overflow-checked against `rep`'s reported pixel dimensions and row stride.
    let src = unsafe { core::slice::from_raw_parts(ptr, total_src) };
    let alpha_first = fmt.contains(NSBitmapFormat::AlphaFirst);
    let nonpremul = fmt.contains(NSBitmapFormat::AlphaNonpremultiplied);
    let unpremul = |c: u8, a: u8| -> u8 {
        if a == 0 {
            0
        } else {
            ((u16::from(c) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8
        }
    };

    let mut rgba = Vec::with_capacity(rgba_len);
    for y in 0..(height as usize) {
        let row = &src[y * bytes_per_row..y * bytes_per_row + min_row];
        if samples == 3 {
            for px in row.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        } else {
            for px in row.as_chunks::<4>().0 {
                let (mut r, mut g, mut b, a) = if alpha_first {
                    (px[1], px[2], px[3], px[0])
                } else {
                    (px[0], px[1], px[2], px[3])
                };
                if !nonpremul && a < 255 {
                    r = unpremul(r, a);
                    g = unpremul(g, a);
                    b = unpremul(b, a);
                }
                rgba.extend_from_slice(&[r, g, b, a]);
            }
        }
    }
    Some(ImageBuffer::new(width, height, rgba))
}

fn read_pasteboard_file_uris(pb: &NSPasteboard) -> Vec<String> {
    // SAFETY: `NSPasteboardURLReadingFileURLsOnlyKey` is an immutable AppKit constant.
    let key: &NSPasteboardReadingOptionKey = unsafe { NSPasteboardURLReadingFileURLsOnlyKey };
    let flag = NSNumber::numberWithBool(true);
    let flag_obj: &AnyObject = flag.as_ref();
    let options: Retained<NSDictionary<NSPasteboardReadingOptionKey, AnyObject>> =
        NSDictionary::from_slices(&[key], &[flag_obj]);
    let classes = NSArray::from_slice(&[NSURL::class()]);
    // SAFETY: `NSURL` implements `NSPasteboardReading` and `options` maps the documented key to `NSNumber`.
    let Some(objs) = (unsafe { pb.readObjectsForClasses_options(&classes, Some(&options)) }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for obj in objs.iter() {
        if out.len() >= MAX_CLIPBOARD_FILE_URIS {
            break;
        }
        let Some(url) = obj.downcast_ref::<NSURL>() else {
            continue;
        };
        if !url.isFileURL() {
            continue;
        }
        if let Some(abs) = url.absoluteString() {
            let s = abs.to_string();
            if !s.is_empty()
                && s.len() <= MAX_CLIPBOARD_URI_BYTES
                && !s.chars().any(char::is_control)
            {
                out.push(s);
            }
        }
    }
    out
}

fn read_pasteboard_drag_items(pb: &NSPasteboard) -> Vec<String> {
    let uris = read_pasteboard_file_uris(pb);
    if !uris.is_empty() {
        return uris;
    }
    let mut mimes = Vec::new();
    // SAFETY: AppKit global pasteboard type constants are immutable static references.
    unsafe {
        if pb.dataForType(NSPasteboardTypeString).is_some() {
            mimes.push("text/plain".to_owned());
        }
        if pb.dataForType(NSPasteboardTypeHTML).is_some() {
            mimes.push("text/html".to_owned());
        }
        if pb.dataForType(NSPasteboardTypePNG).is_some() {
            mimes.push("image/png".to_owned());
        } else if pb.dataForType(NSPasteboardTypeTIFF).is_some() {
            mimes.push("image/tiff".to_owned());
        }
    }
    mimes
}

fn read_pasteboard_payload_from(pb: &NSPasteboard) -> Option<ClipboardPayload> {
    // SAFETY: AppKit global pasteboard type constants are immutable static references.
    let (string_type, html_type, png_type, tiff_type) = unsafe {
        (
            NSPasteboardTypeString,
            NSPasteboardTypeHTML,
            NSPasteboardTypePNG,
            NSPasteboardTypeTIFF,
        )
    };
    let plain_text = pb
        .stringForType(string_type)
        .map(|s| s.to_string())
        .filter(|s| s.len() <= MAX_CLIPBOARD_BYTES);
    let html = pb
        .stringForType(html_type)
        .map(|s| s.to_string())
        .or_else(|| {
            pb.dataForType(html_type).and_then(|d| {
                // SAFETY: `d` is owned locally and `to_vec()` copies immediately.
                let bytes = unsafe { d.as_bytes_unchecked() };
                (bytes.len() <= MAX_CLIPBOARD_BYTES)
                    .then(|| std::str::from_utf8(bytes).ok().map(str::to_owned))
                    .flatten()
            })
        })
        .filter(|s| s.len() <= MAX_CLIPBOARD_BYTES);
    let image_rgba = pb
        .dataForType(png_type)
        .or_else(|| pb.dataForType(tiff_type))
        .and_then(|data| {
            let len = data.len();
            if len == 0 || len > MAX_CLIPBOARD_IMAGE_WIRE_BYTES {
                return None;
            }
            let rep = NSBitmapImageRep::imageRepWithData(&data)?;
            decode_bitmap_rep(&rep)
        });
    let file_uris = read_pasteboard_file_uris(pb);
    let payload = ClipboardPayload {
        plain_text,
        html,
        image_rgba,
        file_uris,
    };
    (!payload.is_empty()).then_some(payload)
}

fn encode_image_to_png_data(img: &ImageBuffer) -> Result<Retained<NSData>, FormaError> {
    let mut raw = img.rgba.to_vec();
    let row_bytes = (img.width as usize)
        .checked_mul(4)
        .and_then(|v| isize::try_from(v).ok())
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "macOS pasteboard image row stride overflow".to_owned(),
        })?;
    let mut planes = [raw.as_mut_ptr()];
    // SAFETY: `planes` points to `raw` (valid for the duration of `representationUsingType_properties`),
    // dimensions match `img.rgba.len() == width * height * 4`, and `color_space_name` is an AppKit static constant.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            planes.as_mut_ptr(),
            img.width as isize,
            img.height as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            NSBitmapFormat::AlphaNonpremultiplied,
            row_bytes,
            32,
        )
    }
    .ok_or_else(|| FormaError::InvalidOperation {
        reason: "NSBitmapImageRep allocation failed".to_owned(),
    })?;
    let empty_props = NSDictionary::new();
    // SAFETY: `empty_props` is a valid empty dictionary matching `representationUsingType:properties:`.
    let data =
        unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &empty_props) }
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "NSBitmapImageRep PNG encoding failed".to_owned(),
            })?;
    Ok(data)
}

fn build_pasteboard_items(
    payload: &ClipboardPayload,
) -> Result<Vec<Retained<NSPasteboardItem>>, FormaError> {
    let png_data = match payload.image_rgba.as_ref() {
        Some(img) => Some(encode_image_to_png_data(img)?),
        None => None,
    };
    let mut file_url_strings = Vec::with_capacity(payload.file_uris.len());
    for uri in &payload.file_uris {
        let local_path = crate::common::clipboard_codec::file_uri_to_local_path(uri, false)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("unsupported non-file URI for macOS pasteboard: {uri}"),
            })?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(&local_path));
        if !url.isFileURL() {
            return Err(FormaError::InvalidOperation {
                reason: format!("constructed NSURL is not a file URL: {uri}"),
            });
        }
        let abs = url
            .absoluteString()
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: format!("NSURL absoluteString missing for: {uri}"),
            })?;
        file_url_strings.push(abs);
    }

    // SAFETY: AppKit global pasteboard type constants are immutable static references.
    let (string_type, html_type, png_type, file_url_type) = unsafe {
        (
            NSPasteboardTypeString,
            NSPasteboardTypeHTML,
            NSPasteboardTypePNG,
            NSPasteboardTypeFileURL,
        )
    };
    let mut items: Vec<Retained<NSPasteboardItem>> = Vec::new();
    let has_primary = payload.plain_text.is_some()
        || payload.html.is_some()
        || png_data.is_some()
        || !file_url_strings.is_empty();
    if has_primary {
        let primary = NSPasteboardItem::new();
        if let Some(text) = payload.plain_text.as_deref()
            && !primary.setString_forType(&NSString::from_str(text), string_type)
        {
            return Err(FormaError::InvalidOperation {
                reason: "NSPasteboardItem setString (plain_text) failed".to_owned(),
            });
        }
        if let Some(html) = payload.html.as_deref()
            && !primary.setString_forType(&NSString::from_str(html), html_type)
        {
            return Err(FormaError::InvalidOperation {
                reason: "NSPasteboardItem setString (html) failed".to_owned(),
            });
        }
        if let Some(data) = png_data.as_ref()
            && !primary.setData_forType(data, png_type)
        {
            return Err(FormaError::InvalidOperation {
                reason: "NSPasteboardItem setData (png) failed".to_owned(),
            });
        }
        if let Some(first_url) = file_url_strings.first()
            && !primary.setString_forType(first_url, file_url_type)
        {
            return Err(FormaError::InvalidOperation {
                reason: "NSPasteboardItem setString (file_url) failed".to_owned(),
            });
        }
        items.push(primary);
    }
    for extra_url in file_url_strings.iter().skip(1) {
        let item = NSPasteboardItem::new();
        if !item.setString_forType(extra_url, file_url_type) {
            return Err(FormaError::InvalidOperation {
                reason: "NSPasteboardItem setString (extra file_url) failed".to_owned(),
            });
        }
        items.push(item);
    }
    Ok(items)
}

fn write_pasteboard_payload_to(
    pb: &NSPasteboard,
    payload: &ClipboardPayload,
) -> Result<(), FormaError> {
    crate::guard_clipboard_payload_write(true, payload)?;
    let built = build_pasteboard_items(payload)?;
    let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = built
        .into_iter()
        .map(ProtocolObject::from_retained)
        .collect();

    let _ = pb.clearContents();
    if items.is_empty() {
        return Ok(());
    }
    let refs: Vec<&ProtocolObject<dyn NSPasteboardWriting>> =
        items.iter().map(|i| i.as_ref()).collect();
    let arr = NSArray::from_slice(&refs);
    if pb.writeObjects(&arr) {
        Ok(())
    } else {
        Err(FormaError::InvalidOperation {
            reason: "NSPasteboard writeObjects failed".to_owned(),
        })
    }
}

pub(crate) struct FormaDragSourceIvars {
    ended: Cell<bool>,
}

define_class!(
    // SAFETY:
    // - NSObject subclass with no extra drop side effects.
    // - MainThreadOnly matches AppKit NSDraggingSource requirement.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = FormaDragSourceIvars]
    pub(crate) struct FormaDragSource;

    // SAFETY: `FormaDragSource` inherits from `NSObject`, satisfying `NSObjectProtocol`.
    unsafe impl NSObjectProtocol for FormaDragSource {}

    // SAFETY: `FormaDragSource` is a `MainThreadOnly` `NSObject` implementing `NSDraggingSource`
    // callbacks with exact AppKit selector signatures on the main thread.
    unsafe impl NSDraggingSource for FormaDragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn dragging_session_source_operation_mask(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn dragging_session_ended(
            &self,
            _session: &NSDraggingSession,
            _screen_point: NSPoint,
            _operation: NSDragOperation,
        ) {
            self.ivars().ended.set(true);
        }
    }
);

impl FormaDragSource {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(FormaDragSourceIvars {
            ended: Cell::new(false),
        });
        // SAFETY: NSObject designated init on main thread after ivar initialization.
        unsafe { msg_send![super(this), init] }
    }

    pub(crate) fn is_ended(&self) -> bool {
        self.ivars().ended.get()
    }
}

/// Start a real AppKit outbound dragging session on `view`, returning a `FormaDragSource`
/// that the caller MUST retain until `is_ended()` is `true` or the owning window closes.
pub(crate) fn start_dragging_session(
    mtm: MainThreadMarker,
    view: &NSView,
    event: &NSEvent,
    payload: &ClipboardPayload,
) -> Result<Retained<FormaDragSource>, FormaError> {
    crate::common::drag_drop::validate_outbound_drag_payload(payload)?;
    let pb_items = build_pasteboard_items(payload)?;
    let loc = view.convertPoint_fromView(event.locationInWindow(), None);
    let drag_img = NSImage::initWithSize(NSImage::alloc(), NSSize::new(1.0, 1.0));
    let mut drag_items: Vec<Retained<NSDraggingItem>> = Vec::with_capacity(pb_items.len());
    for item in pb_items {
        let writer = ProtocolObject::from_retained(item);
        let d_item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &writer);
        let frame = NSRect::new(loc, NSSize::new(1.0, 1.0));
        // SAFETY: `drag_img` is a valid 1x1 `NSImage` kept alive across this call; AppKit retains it.
        unsafe {
            d_item.setDraggingFrame_contents(frame, Some(drag_img.as_ref()));
        }
        drag_items.push(d_item);
    }
    let refs: Vec<&NSDraggingItem> = drag_items.iter().map(|i| i.as_ref()).collect();
    let arr = NSArray::from_slice(&refs);
    let source = FormaDragSource::new(mtm);
    let source_proto: &ProtocolObject<dyn NSDraggingSource> = ProtocolObject::from_ref(&*source);
    let _session = view.beginDraggingSessionWithItems_event_source(&arr, event, source_proto);
    Ok(source)
}

/// Main-thread probe exercising outbound `NSDraggingItem` / `NSDraggingSource` creation and
/// `beginDraggingSessionWithItems:event:source:` (`SPEC-V5-06-R4`).
#[doc(hidden)]
pub fn dnd_probe_start_drag(
    mtm: MainThreadMarker,
    view: &NSView,
    window: &NSWindow,
    payload: &ClipboardPayload,
) -> Result<bool, FormaError> {
    let cls = NSEvent::class();
    let null_ctx: *const AnyObject = core::ptr::null();
    // SAFETY: `+[NSEvent mouseEventWithType:...]` accepts a nil `NSGraphicsContext*` and returns
    // an autoreleased `NSEvent*` or nil on the main thread.
    let event: Option<Retained<NSEvent>> = unsafe {
        msg_send![
            cls,
            mouseEventWithType: NSEventType::LeftMouseDown,
            location: NSPoint::new(12.0, 12.0),
            modifierFlags: NSEventModifierFlags::empty(),
            timestamp: 0.0f64,
            windowNumber: window.windowNumber(),
            context: null_ctx,
            eventNumber: 1isize,
            clickCount: 1isize,
            pressure: 1.0f32
        ]
    };
    let event = event.ok_or_else(|| FormaError::InvalidOperation {
        reason: "failed to construct synthetic LeftMouseDown NSEvent".to_owned(),
    })?;
    let _source = start_dragging_session(mtm, view, &event, payload)?;
    Ok(true)
}

/// 读取系统富剪贴板载荷（`NSPasteboard::generalPasteboard`，仅限主线程）。
pub(crate) fn read_pasteboard_payload(_mtm: MainThreadMarker) -> Option<ClipboardPayload> {
    let pasteboard = NSPasteboard::generalPasteboard();
    read_pasteboard_payload_from(&pasteboard)
}

/// 写入系统富剪贴板载荷（先校验与编码再清空，仅限主线程）。
pub(crate) fn write_pasteboard_payload(
    _mtm: MainThreadMarker,
    payload: &ClipboardPayload,
) -> Result<(), FormaError> {
    let pasteboard = NSPasteboard::generalPasteboard();
    write_pasteboard_payload_to(&pasteboard, payload)
}

struct TestDraggingInfoIvars {
    pasteboard: Retained<NSPasteboard>,
    location: Cell<NSPoint>,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = TestDraggingInfoIvars]
    #[name = "FormaTestDraggingInfo"]
    struct FormaTestDraggingInfo;

    impl FormaTestDraggingInfo {
        #[unsafe(method(draggingPasteboard))]
        fn dragging_pasteboard(&self) -> *mut NSPasteboard {
            Retained::autorelease_return(self.ivars().pasteboard.clone())
        }

        #[unsafe(method(draggingLocation))]
        fn dragging_location(&self) -> NSPoint {
            self.ivars().location.get()
        }

        #[unsafe(method(draggingSourceOperationMask))]
        fn dragging_source_operation_mask(&self) -> NSDragOperation {
            NSDragOperation::Copy
        }
    }
);

impl FormaTestDraggingInfo {
    fn new(
        mtm: MainThreadMarker,
        pasteboard: Retained<NSPasteboard>,
        location: NSPoint,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(TestDraggingInfoIvars {
            pasteboard,
            location: Cell::new(location),
        });
        // SAFETY: NSObject designated initializer `init`; ivars initialized above on main thread.
        unsafe { msg_send![super(this), init] }
    }
}

/// 仅供 `tests/macos_main_thread.rs` 在独立 `NSPasteboard::pasteboardWithUniqueName()` 上验证富载荷读写。
#[doc(hidden)]
pub fn pasteboard_probe_roundtrip_unique(
    _mtm: MainThreadMarker,
    payload: &ClipboardPayload,
    extra_non_file_url: Option<&str>,
) -> Result<Option<ClipboardPayload>, FormaError> {
    let pb = NSPasteboard::pasteboardWithUniqueName();
    write_pasteboard_payload_to(&pb, payload)?;
    if let Some(non_file) = extra_non_file_url {
        let item = NSPasteboardItem::new();
        // SAFETY: `NSPasteboardTypeFileURL` is an immutable AppKit constant.
        let file_url_type = unsafe { NSPasteboardTypeFileURL };
        let _ = item.setString_forType(&NSString::from_str(non_file), file_url_type);
        let obj: Retained<ProtocolObject<dyn NSPasteboardWriting>> =
            ProtocolObject::from_retained(item);
        let _ = pb.writeObjects(&NSArray::from_slice(&[obj.as_ref()]));
    }
    Ok(read_pasteboard_payload_from(&pb))
}

/// 仅供 `tests/macos_main_thread.rs` 验证 `NSBitmapImageRep` 拒收 planar 并正确解预乘。
#[doc(hidden)]
pub fn pasteboard_probe_decode_bitmap_rep(
    _mtm: MainThreadMarker,
    planar: bool,
) -> Option<ImageBuffer> {
    let mut plane0 = [128u8, 0, 0, 128];
    let mut plane1 = [0u8];
    let mut plane2 = [0u8];
    let mut plane3 = [128u8];
    let mut planes = if planar {
        vec![
            plane0.as_mut_ptr(),
            plane1.as_mut_ptr(),
            plane2.as_mut_ptr(),
            plane3.as_mut_ptr(),
        ]
    } else {
        vec![plane0.as_mut_ptr()]
    };
    let row_bytes = if planar { 1 } else { 4 };
    let bpp = if planar { 8 } else { 32 };
    // SAFETY: `planes` pointers remain valid for the lifetime of `rep` inside this call.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            planes.as_mut_ptr(),
            1,
            1,
            8,
            4,
            true,
            planar,
            NSDeviceRGBColorSpace,
            NSBitmapFormat(0), // premultiplied RGBA
            row_bytes,
            bpp,
        )
    }?;
    decode_bitmap_rep(&rep)
}

/// 仅供 `tests/macos_main_thread.rs` 通过真实 Objective-C `NSDraggingDestination` 选择子喂入拖放序列。
#[doc(hidden)]
pub fn dnd_probe_feed_sequence(
    mtm: MainThreadMarker,
    view: &NSView,
    payload: &ClipboardPayload,
    x: f64,
    y: f64,
    drop_it: bool,
) -> Result<bool, FormaError> {
    let pb = NSPasteboard::pasteboardWithUniqueName();
    write_pasteboard_payload_to(&pb, payload)?;
    let sender = FormaTestDraggingInfo::new(mtm, pb, NSPoint { x, y });
    // SAFETY: dispatches real `NSDraggingDestination` selectors on `FormaContentView`.
    let dropped = unsafe {
        let _: NSDragOperation = msg_send![view, draggingEntered: &*sender];
        let _: NSDragOperation = msg_send![view, draggingUpdated: &*sender];
        if drop_it {
            msg_send![view, performDragOperation: &*sender]
        } else {
            let _: () = msg_send![view, draggingExited: &*sender];
            false
        }
    };
    Ok(dropped)
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "FormaMenuTarget"]
    pub(crate) struct FormaMenuTarget;

    impl FormaMenuTarget {
        #[unsafe(method(formaCommand:))]
        fn forma_command(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            if tag < 0 {
                return;
            }
            let command_id = MENU_TABLE.with(|table| {
                table
                    .try_borrow()
                    .ok()
                    .and_then(|t| t.entries.get(&tag).map(|(_, id)| id.clone()))
            });
            if let Some(id) = command_id {
                MENU_COMMANDS.with(|queue| {
                    if let Ok(mut q) = queue.try_borrow_mut() {
                        q.push(id);
                    }
                });
            }
        }
    }
);

impl FormaMenuTarget {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        // SAFETY: `this` is freshly allocated by `mtm.alloc::<FormaMenuTarget>()` on the main
        // thread; `FormaMenuTarget` subclasses `NSObject` whose `init` returns ObjC `Self *`
        // bridged to `Retained<Self>` by `msg_send!`.
        unsafe { msg_send![this, init] }
    }
}

/// 排空已触发的原生菜单命令 ID。
pub(crate) fn take_menu_commands() -> Vec<String> {
    MENU_COMMANDS.with(|queue| std::mem::take(&mut *queue.borrow_mut()))
}

/// 弹一次原生打开面板并返回选中的文件路径(取消/失败返回空表)。
pub(crate) fn run_open_panel(mtm: MainThreadMarker, req: &FilePickerRequest) -> Vec<String> {
    let dialog_req = FileDialogRequest {
        title: String::from("Open"),
        allow_multiple: req.allow_multiple,
        extensions: Vec::new(),
    };
    run_open_panel_dialog(mtm, &dialog_req)
}

fn filter_dialog_paths_by_extensions(paths: Vec<String>, extensions: &[String]) -> Vec<String> {
    paths
        .into_iter()
        .map(|path| {
            std::fs::canonicalize(&path)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or(path)
        })
        .filter(|path| {
            extensions.is_empty()
                || std::path::Path::new(path)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        extensions
                            .iter()
                            .map(|allowed| allowed.trim_start_matches('.'))
                            .any(|allowed| allowed.eq_ignore_ascii_case(ext))
                    })
        })
        .collect()
}

/// 弹一次带标题与扩展名过滤的原生 `NSOpenPanel`（取消/失败返回空表）。
pub(crate) fn run_open_panel_dialog(mtm: MainThreadMarker, req: &FileDialogRequest) -> Vec<String> {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setTitle(Some(&NSString::from_str(&req.title)));
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(req.allow_multiple);
    let response = panel.runModal();
    if response != NSModalResponseOK {
        return Vec::new();
    }
    let urls = panel.URLs();
    let paths: Vec<String> = urls
        .iter()
        .filter_map(|url| url.path().map(|path| path.to_string()))
        .collect();
    filter_dialog_paths_by_extensions(paths, &req.extensions)
}

/// Present a modal `NSSavePanel` on the main thread, reusing post-modal extension filtering
/// (avoids deprecated `setAllowedFileTypes:`).
pub(crate) fn run_save_panel_dialog(
    mtm: MainThreadMarker,
    spec: &crate::shell::SaveFileDialogSpec,
) -> Option<String> {
    let panel = NSSavePanel::savePanel(mtm);
    panel.setTitle(Some(&NSString::from_str(&spec.title)));
    if let Some(name) = spec.default_name.as_deref()
        && !name.is_empty()
    {
        panel.setNameFieldStringValue(&NSString::from_str(name));
    }
    if let Some(dir) = spec.default_dir.as_deref()
        && !dir.is_empty()
    {
        let url = NSURL::fileURLWithPath(&NSString::from_str(dir));
        panel.setDirectoryURL(Some(&url));
    }
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    let url = panel.URL()?;
    let path = url.path()?.to_string();
    filter_dialog_paths_by_extensions(vec![path], &spec.extensions)
        .into_iter()
        .next()
}

/// Returns whether standard macOS traffic-light buttons should be visible for `spec`.
pub(crate) fn should_show_traffic_lights(spec: &forma_kernel::WindowChromeSpec) -> bool {
    spec.decorations
}

/// Explicitly shows or hides the macOS close, miniaturize, and zoom standard window buttons.
pub(crate) fn set_traffic_lights_visible(window: &NSWindow, visible: bool) {
    for kind in [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ] {
        if let Some(button) = window.standardWindowButton(kind) {
            button.setHidden(!visible);
        }
    }
}

/// Apply bidirectional window chrome flags (always disables `isMovableByWindowBackground`).
pub(crate) fn apply_window_chrome_flags(window: &NSWindow, spec: &forma_kernel::WindowChromeSpec) {
    let mut style = window.styleMask();
    if !spec.decorations {
        style |= NSWindowStyleMask::FullSizeContentView;
        window.setStyleMask(style);
        window.setTitlebarAppearsTransparent(true);
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    } else if spec.transparent_titlebar {
        style |= NSWindowStyleMask::FullSizeContentView;
        window.setStyleMask(style);
        window.setTitlebarAppearsTransparent(true);
        window.setTitleVisibility(NSWindowTitleVisibility::Visible);
    } else {
        style.remove(NSWindowStyleMask::FullSizeContentView);
        window.setStyleMask(style);
        window.setTitlebarAppearsTransparent(false);
        window.setTitleVisibility(NSWindowTitleVisibility::Visible);
    }
    // `setStyleMask:` can reset standard button state, so apply visibility afterward.
    set_traffic_lights_visible(window, should_show_traffic_lights(spec));
    window.setMovableByWindowBackground(false);
}

/// Trigger native macOS window drag for `event` (caller suppresses `PointerDown`).
pub(crate) fn perform_window_drag(window: &NSWindow, event: &NSEvent) {
    window.performWindowDragWithEvent(event);
}

/// Create a borderless floating `NSPanel` popup owned by `Retained<NSWindow>` (safe Drop).
pub(crate) fn create_popup_panel(
    mtm: MainThreadMarker,
    window_id: u64,
    width: f32,
    height: f32,
    x: f64,
    y: f64,
) -> Result<NativeWindowParts, FormaError> {
    if width < 1.0 || height < 1.0 {
        return Err(FormaError::InvalidOperation {
            reason: "popup dimensions must be >= 1".to_owned(),
        });
    }
    let rect = NSRect {
        origin: NSPoint { x, y },
        size: NSSize {
            width: f64::from(width),
            height: f64::from(height),
        },
    };
    let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
    let panel: Retained<NSPanel> = NSPanel::initWithContentRect_styleMask_backing_defer(
        mtm.alloc::<NSPanel>(),
        rect,
        style,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setFloatingPanel(true);
    // SAFETY: `Retained` exclusively owns `panel`; disabling auto-release prevents double-free on close.
    unsafe { panel.setReleasedWhenClosed(false) };
    let content_frame = NSRect {
        origin: NSPoint { x: 0.0, y: 0.0 },
        size: rect.size,
    };
    let content_view = FormaContentView::new(mtm, window_id, content_frame);
    let container: Retained<NSView> = Retained::into_super(content_view);
    let view = NSImageView::new(mtm);
    view.setImageScaling(NSImageScaling::ScaleNone);
    view.setFrame(content_frame);
    container.addSubview(&view);
    panel.setContentView(Some(&container));
    panel.orderFrontRegardless();
    let window: Retained<NSWindow> = Retained::into_super(panel);
    Ok((window, container, view))
}

/// Returns whether a tray button action event should pop up the context menu rather than emit
/// `TrayActivated` (right-click or control-click).
pub(crate) const fn should_popup_tray_menu(
    is_right_mouse_up: bool,
    has_control_modifier: bool,
) -> bool {
    is_right_mouse_up || has_control_modifier
}

pub(crate) struct FormaTrayTargetIvars {
    mtm: MainThreadMarker,
    surface_id: Cell<u64>,
    tray_id: Cell<u64>,
    // Weak reference to the menu owned by `MacTrayItem` prevents any retain cycle.
    menu: RefCell<Option<objc2::rc::Weak<NSMenu>>>,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = FormaTrayTargetIvars]
    #[name = "FormaTrayTarget"]
    pub(crate) struct FormaTrayTarget;

    impl FormaTrayTarget {
        #[unsafe(method(formaTrayActivated:))]
        fn forma_tray_activated(&self, sender: &AnyObject) {
            let ivars = self.ivars();
            let app = NSApplication::sharedApplication(ivars.mtm);
            let popup = app.currentEvent().is_some_and(|ev| {
                should_popup_tray_menu(
                    ev.r#type() == NSEventType::RightMouseUp,
                    ev.modifierFlags().contains(NSEventModifierFlags::Control),
                )
            });
            // Bind before the `if` so the RefCell borrow drops before entering the modal menu loop.
            let menu = if popup {
                ivars
                    .menu
                    .try_borrow()
                    .ok()
                    .and_then(|slot| slot.as_ref().and_then(objc2::rc::Weak::load))
            } else {
                None
            };
            if let Some(menu) = menu {
                let view = sender.downcast_ref::<NSView>();
                let _ = menu.popUpMenuPositioningItem_atLocation_inView(
                    None,
                    NSPoint::new(0.0, 0.0),
                    view,
                );
                return;
            }
            push_tray_shell_event(
                ivars.surface_id.get(),
                crate::shell::ShellEvent::TrayActivated {
                    tray_id: ivars.tray_id.get(),
                },
            );
        }

        #[unsafe(method(formaTrayMenuItem:))]
        fn forma_tray_menu_item(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            if tag < 0 {
                return;
            }
            let expected_surface = self.ivars().surface_id.get();
            let expected_tray = self.ivars().tray_id.get();
            let hit = TRAY_MENU_TABLE.with(|table| {
                table
                    .try_borrow()
                    .ok()
                    .and_then(|t| t.get(tag))
                    .filter(|(owner_surface, owner_tray, _)| {
                        *owner_surface == expected_surface && *owner_tray == expected_tray
                    })
            });
            if let Some((surface_id, tray_id, item_id)) = hit {
                push_tray_shell_event(
                    surface_id,
                    crate::shell::ShellEvent::MenuItemTriggered { tray_id, item_id },
                );
            }
        }
    }
);

impl FormaTrayTarget {
    fn new(mtm: MainThreadMarker, surface_id: u64, tray_id: u64) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(FormaTrayTargetIvars {
            mtm,
            surface_id: Cell::new(surface_id),
            tray_id: Cell::new(tray_id),
            menu: RefCell::new(None),
        });
        // SAFETY: `FormaTrayTarget` subclasses `NSObject`; ivars are initialized above on main thread.
        unsafe { msg_send![super(this), init] }
    }

    fn set_menu(&self, menu: Option<&NSMenu>) {
        let weak = menu.map(objc2::rc::Weak::new);
        if let Ok(mut slot) = self.ivars().menu.try_borrow_mut() {
            *slot = weak;
        }
    }
}

/// Owned bundle keeping a live `NSStatusItem`, its dispatcher, and its popup-only `NSMenu`.
///
/// The menu is intentionally NOT attached via `item.setMenu(...)` so real left-clicks invoke
/// `formaTrayActivated:` → `ShellEvent::TrayActivated`, while right/control-clicks pop it up.
pub(crate) struct MacTrayItem {
    item: Retained<NSStatusItem>,
    _target: Retained<FormaTrayTarget>,
    menu: Option<Retained<NSMenu>>,
}

fn push_tray_shell_event(surface_id: u64, event: crate::shell::ShellEvent) {
    TRAY_SHELL_EVENTS.with(|queue| {
        if let Ok(mut q) = queue.try_borrow_mut() {
            if q.len() >= MAX_TRAY_SHELL_EVENTS {
                let _ = q.pop_front();
            }
            q.push_back((surface_id, event));
        }
    });
}

/// Drain OS shell events emitted by live `NSStatusItem` buttons and menus owned by `surface_id`,
/// preserving events belonging to other surfaces in FIFO order.
pub(crate) fn drain_tray_shell_events_for_surface(
    surface_id: u64,
) -> Vec<crate::shell::ShellEvent> {
    TRAY_SHELL_EVENTS.with(|queue| {
        let Ok(mut q) = queue.try_borrow_mut() else {
            return Vec::new();
        };
        let mut matched = Vec::new();
        let mut remaining = VecDeque::with_capacity(q.len());
        while let Some((owner, event)) = q.pop_front() {
            if owner == surface_id {
                matched.push(event);
            } else {
                remaining.push_back((owner, event));
            }
        }
        *q = remaining;
        matched
    })
}

/// Drop any queued tray shell events belonging to `surface_id` when that surface is torn down.
pub(crate) fn remove_tray_shell_events_for_surface(surface_id: u64) {
    TRAY_SHELL_EVENTS.with(|queue| {
        if let Ok(mut q) = queue.try_borrow_mut() {
            q.retain(|(owner, _)| *owner != surface_id);
        }
    });
}

#[cfg(test)]
pub(crate) fn probe_oob_insert_keeps_preedit(
    window_id: u64,
    preedit: &str,
    insert: &str,
    rep_loc: usize,
    rep_len: usize,
) -> bool {
    handle_set_marked_text(window_id, preedit, 0);
    let _ = take_mac_ime_dispatches();
    let _ = take_ime_events();
    handle_insert_text_with_range(window_id, insert, NSRange::new(rep_loc, rep_len));
    let still_composing = ime_has_marked_text(window_id);
    let dispatches = take_mac_ime_dispatches();
    let _ = take_ime_events();
    clear_ime_state_for_window(window_id, false);
    still_composing && dispatches.is_empty()
}

#[cfg(test)]
pub(crate) fn tray_menu_table_roundtrip_probe(
    surface_a: u64,
    tray_a: u64,
    item_a: u64,
    surface_b: u64,
    tray_b: u64,
    item_b: u64,
) -> [Option<(u64, u64, u64)>; 2] {
    let mut table = TrayMenuTable::new();
    let tag_a = table.insert(surface_a, tray_a, item_a);
    let tag_b = table.insert(surface_b, tray_b, item_b);
    table.remove_tray(surface_b, tray_b);
    [table.get(tag_a), table.get(tag_b)]
}

/// Safely decode raw image bytes into a valid, non-empty `NSImage` (never panics on bad data).
pub(crate) fn decode_tray_icon(bytes: &[u8]) -> Option<Retained<NSImage>> {
    if bytes.is_empty() {
        return None;
    }
    let data = NSData::with_bytes(bytes);
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    let size = image.size();
    if !image.isValid()
        || !size.width.is_finite()
        || !size.height.is_finite()
        || size.width <= 0.0
        || size.height <= 0.0
    {
        return None;
    }
    Some(image)
}

/// Create an `NSStatusItem` with optional decoded icon, retained popup `NSMenu`, and
/// left/right-click target/action dispatch (leaves `item.menu()` as `None`).
pub(crate) fn create_status_item(
    mtm: MainThreadMarker,
    surface_id: u64,
    tray_id: u64,
    spec: &crate::shell::TraySpec,
) -> Result<MacTrayItem, FormaError> {
    const NS_VARIABLE_STATUS_ITEM_LENGTH: f64 = -1.0;
    let bar = NSStatusBar::systemStatusBar();
    let item = bar.statusItemWithLength(NS_VARIABLE_STATUS_ITEM_LENGTH);
    let target = FormaTrayTarget::new(mtm, surface_id, tray_id);
    if let Some(button) = item.button(mtm) {
        if let Some(icon_bytes) = spec.icon.as_deref()
            && let Some(image) = decode_tray_icon(icon_bytes)
        {
            button.setImage(Some(&image));
        }
        if let Some(title) = spec.title.as_deref() {
            let as_button: &NSButton = &button;
            as_button.setTitle(&NSString::from_str(title));
        }
        if !spec.tooltip.is_empty() {
            button.setToolTip(Some(&NSString::from_str(&spec.tooltip)));
        }
        let _ = button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
        // SAFETY: `target` is stored inside `MacTrayItem` alongside `item` and cleared on teardown;
        // `formaTrayActivated:` matches `FormaTrayTarget`.
        unsafe {
            let target_obj: &AnyObject = target.as_ref();
            button.setTarget(Some(target_obj));
            button.setAction(Some(sel!(formaTrayActivated:)));
        }
    }
    let menu = if spec.menu.is_empty() {
        None
    } else {
        // Pre-allocate all non-separator menu tags atomically upfront so a borrow conflict
        // cannot leave partially inserted orphan tags in `TRAY_MENU_TABLE`.
        let non_sep_count = spec.menu.iter().filter(|e| !e.separator).count();
        let mut allocated_tags = Vec::with_capacity(non_sep_count);
        let alloc_res = TRAY_MENU_TABLE.with(|table| {
            table.try_borrow_mut().map(|mut t| {
                for entry in spec.menu.iter().filter(|e| !e.separator) {
                    allocated_tags.push(t.insert(surface_id, tray_id, entry.id));
                }
            })
        });
        if alloc_res.is_err() {
            if let Some(button) = item.button(mtm) {
                // SAFETY: clearing weak target/action before returning `Err` and dropping `target`.
                unsafe {
                    button.setTarget(None);
                    button.setAction(None);
                }
            }
            bar.removeStatusItem(&item);
            return Err(FormaError::InvalidOperation {
                reason: "macOS tray menu table is already borrowed".to_owned(),
            });
        }
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&spec.tooltip));
        menu.setAutoenablesItems(false);
        let mut tag_iter = allocated_tags.into_iter();
        for entry in &spec.menu {
            if entry.separator {
                menu.addItem(&NSMenuItem::separatorItem(mtm));
                continue;
            }
            // SAFETY: `sel!(formaTrayMenuItem:)` matches `FormaTrayTarget` on the main thread.
            let mi = unsafe {
                NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm),
                    &NSString::from_str(&entry.label),
                    Some(sel!(formaTrayMenuItem:)),
                    &NSString::from_str(""),
                )
            };
            if let Some(tag) = tag_iter.next() {
                mi.setTag(tag);
            }
            // SAFETY: `target` stays alive inside `MacTrayItem` and is cleared in `remove_status_item`.
            unsafe {
                let target_obj: &AnyObject = target.as_ref();
                mi.setTarget(Some(target_obj));
            }
            mi.setEnabled(entry.enabled);
            if let Some(shortcut) = entry.shortcut.as_deref()
                && let Some((key, mods)) = parse_shortcut(shortcut)
            {
                mi.setKeyEquivalent(&NSString::from_str(&key));
                mi.setKeyEquivalentModifierMask(mods);
            }
            menu.addItem(&mi);
        }
        target.set_menu(Some(&menu));
        Some(menu)
    };
    Ok(MacTrayItem {
        item,
        _target: target,
        menu,
    })
}

/// Snapshot of one entry in a tray item's retained popup `NSMenu` (`SPEC-V6-04-R1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacTrayMenuEntrySnapshot {
    /// Entry title (empty for separators).
    pub label: String,
    /// Whether the entry is enabled.
    pub enabled: bool,
    /// Whether the entry is a separator item.
    pub is_separator: bool,
    /// Assigned keyboard equivalent string (empty if none).
    pub key_equivalent: String,
    /// Assigned `NSEventModifierFlags` raw bits for the keyboard equivalent.
    pub key_equivalent_modifier_mask: usize,
}

/// Snapshot of live AppKit `NSStatusItem` state for tests (`SPEC-V6-04-R1`).
#[derive(Clone, Debug, PartialEq)]
pub struct MacTrayStateSnapshot {
    /// Whether `button.image()` is present, valid, and has positive dimensions.
    pub has_valid_image: bool,
    /// `button.title()` text.
    pub title: String,
    /// `button.toolTip()` text, if set.
    pub tooltip: Option<String>,
    /// Number of items in the retained popup `NSMenu`, or `0` when absent.
    pub menu_item_count: usize,
    /// Metadata for each entry in the retained popup `NSMenu`.
    pub menu_entries: Vec<MacTrayMenuEntrySnapshot>,
    /// Whether `item.menu()` is `None` (required so left clicks trigger `button.action`).
    pub item_menu_is_none: bool,
    /// Whether `button.target()` and `button.action()` are wired.
    pub has_button_action: bool,
}

/// Inspect live `NSStatusItem` and retained popup `NSMenu` state on the main thread.
pub(crate) fn snapshot_status_item(
    mtm: MainThreadMarker,
    tray: &MacTrayItem,
) -> MacTrayStateSnapshot {
    let (has_valid_image, title, tooltip, has_button_action) =
        if let Some(button) = tray.item.button(mtm) {
            let has_img = button.image().is_some_and(|img| {
                let sz = img.size();
                img.isValid()
                    && sz.width.is_finite()
                    && sz.height.is_finite()
                    && sz.width > 0.0
                    && sz.height > 0.0
            });
            let as_button: &NSButton = &button;
            let title = as_button.title().to_string();
            let tooltip = button.toolTip().map(|s| s.to_string());
            let has_action = button.target().is_some() && button.action().is_some();
            (has_img, title, tooltip, has_action)
        } else {
            (false, String::new(), None, false)
        };
    let mut menu_entries = Vec::new();
    if let Some(menu) = tray.menu.as_ref() {
        for idx in 0..menu.numberOfItems() {
            if let Some(mi) = menu.itemAtIndex(idx) {
                menu_entries.push(MacTrayMenuEntrySnapshot {
                    label: mi.title().to_string(),
                    enabled: mi.isEnabled(),
                    is_separator: mi.isSeparatorItem(),
                    key_equivalent: mi.keyEquivalent().to_string(),
                    key_equivalent_modifier_mask: mi.keyEquivalentModifierMask().bits(),
                });
            }
        }
    }
    MacTrayStateSnapshot {
        has_valid_image,
        title,
        tooltip,
        menu_item_count: menu_entries.len(),
        menu_entries,
        item_menu_is_none: tray.item.menu(mtm).is_none(),
        has_button_action,
    }
}

/// Dispatch the status bar button's real Objective-C target/action.
pub(crate) fn trigger_status_item_action(mtm: MainThreadMarker, tray: &MacTrayItem) -> bool {
    let Some(button) = tray.item.button(mtm) else {
        return false;
    };
    let (Some(target), Some(action)) = (button.target(), button.action()) else {
        return false;
    };
    // SAFETY: `target` and `action` were read directly from the live `NSStatusBarButton` on the
    // main thread; `sendAction:to:` invokes the configured AppKit selector safely.
    unsafe { button.sendAction_to(Some(action), Some(&target)) }
}

/// Dispatch a retained tray popup menu entry's real Objective-C action by index.
pub(crate) fn trigger_status_item_menu_action(tray: &MacTrayItem, index: usize) -> bool {
    let Some(menu) = tray.menu.as_ref() else {
        return false;
    };
    let Ok(idx) = isize::try_from(index) else {
        return false;
    };
    if idx < 0 || idx >= menu.numberOfItems() {
        return false;
    }
    menu.performActionForItemAtIndex(idx);
    true
}

/// Remove an `NSStatusItem` and detach all target/action references before drop.
pub(crate) fn remove_status_item(
    mtm: MainThreadMarker,
    surface_id: u64,
    tray_id: u64,
    tray: &MacTrayItem,
) {
    TRAY_MENU_TABLE.with(|table| {
        if let Ok(mut t) = table.try_borrow_mut() {
            t.remove_tray(surface_id, tray_id);
        }
    });
    tray._target.set_menu(None);
    if let Some(menu) = tray.menu.as_ref() {
        for idx in 0..menu.numberOfItems() {
            if let Some(mi) = menu.itemAtIndex(idx) {
                // SAFETY: clearing weak/assign target and action before `FormaTrayTarget` drops.
                unsafe {
                    mi.setTarget(None);
                    mi.setAction(None);
                }
            }
        }
    }
    tray.item.setMenu(None);
    if let Some(button) = tray.item.button(mtm) {
        // SAFETY: clearing button target/action prevents dangling references after tray teardown.
        unsafe {
            button.setTarget(None);
            button.setAction(None);
        }
    }
    let bar = NSStatusBar::systemStatusBar();
    bar.removeStatusItem(&tray.item);
}

// ---------------------------------------------------------------------------
// Global Hotkeys (Carbon HIToolbox) — `SPEC-V5-05-R2`, `PC-05`
// ---------------------------------------------------------------------------

const HOTKEY_SIGNATURE: u32 = u32::from_be_bytes(*b"FRMA");
const K_EVENT_CLASS_KEYBOARD: u32 = u32::from_be_bytes(*b"keyb");
const K_EVENT_HOT_KEY_PRESSED: u32 = 5;
const K_EVENT_PARAM_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const TYPE_EVENT_HOT_KEY_ID: u32 = u32::from_be_bytes(*b"hkid");
const CMD_KEY: u32 = 1 << 8;
const SHIFT_KEY: u32 = 1 << 9;
const OPTION_KEY: u32 = 1 << 11;
const CONTROL_KEY: u32 = 1 << 12;
const MAX_MAC_HOTKEY_EVENTS: usize = 256;

#[repr(C)]
#[derive(Clone, Copy)]
struct EventHotKeyID {
    signature: u32,
    id: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        in_target: *mut c_void,
        in_handler: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
        in_num_types: usize,
        in_list: *const EventTypeSpec,
        in_user_data: *mut c_void,
        out_ref: *mut *mut c_void,
    ) -> i32;
    fn GetEventParameter(
        in_event: *mut c_void,
        in_name: u32,
        in_desired_type: u32,
        out_actual_type: *mut u32,
        in_buffer_size: usize,
        out_actual_size: *mut usize,
        out_data: *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        in_hot_key_code: u32,
        in_hot_key_modifiers: u32,
        in_hot_key_id: EventHotKeyID,
        in_target: *mut c_void,
        in_options: u32,
        out_ref: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(in_hot_key: *mut c_void) -> i32;
}

static MAC_HOTKEY_EVENTS: OnceLock<Mutex<VecDeque<u32>>> = OnceLock::new();
static MAC_HOTKEY_HANDLER_ONCE: std::sync::Once = std::sync::Once::new();
static MAC_HOTKEY_HANDLER_STATUS: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(0);

fn mac_hotkey_queue() -> &'static Mutex<VecDeque<u32>> {
    MAC_HOTKEY_EVENTS.get_or_init(|| Mutex::new(VecDeque::new()))
}

unsafe extern "C" fn hotkey_event_handler(
    _next_handler: *mut c_void,
    in_event: *mut c_void,
    _user_data: *mut c_void,
) -> i32 {
    let res = std::panic::catch_unwind(|| {
        if in_event.is_null() {
            return -50; // paramErr
        }
        let mut hk_id = EventHotKeyID {
            signature: 0,
            id: 0,
        };
        let mut actual_size = 0usize;
        // SAFETY: `in_event` is checked non-null; `hk_id` is initialized stack storage sized to `EventHotKeyID`.
        let status = unsafe {
            GetEventParameter(
                in_event,
                K_EVENT_PARAM_DIRECT_OBJECT,
                TYPE_EVENT_HOT_KEY_ID,
                std::ptr::null_mut(),
                core::mem::size_of::<EventHotKeyID>(),
                &mut actual_size,
                (&mut hk_id as *mut EventHotKeyID).cast::<c_void>(),
            )
        };
        if status == 0 && hk_id.signature == HOTKEY_SIGNATURE {
            let mut q = mac_hotkey_queue()
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if q.len() >= MAX_MAC_HOTKEY_EVENTS {
                let _ = q.pop_front();
            }
            q.push_back(hk_id.id);
        }
        status
    });
    res.unwrap_or(-1)
}

fn ensure_hotkey_handler_installed() -> Result<(), FormaError> {
    MAC_HOTKEY_HANDLER_ONCE.call_once(|| {
        let spec = EventTypeSpec {
            event_class: K_EVENT_CLASS_KEYBOARD,
            event_kind: K_EVENT_HOT_KEY_PRESSED,
        };
        let mut out_ref: *mut c_void = std::ptr::null_mut();
        // SAFETY: Called on main thread via `MainThreadMarker`; `spec` is valid for the synchronous call.
        let target = unsafe { GetApplicationEventTarget() };
        if target.is_null() {
            MAC_HOTKEY_HANDLER_STATUS.store(-1, Ordering::Release);
            return;
        }
        // SAFETY: `target` is non-null, `hotkey_event_handler` has exact Carbon C ABI and catches panics.
        let status = unsafe {
            InstallEventHandler(
                target,
                hotkey_event_handler,
                1,
                &spec,
                std::ptr::null_mut(),
                &mut out_ref,
            )
        };
        MAC_HOTKEY_HANDLER_STATUS.store(status, Ordering::Release);
    });
    let status = MAC_HOTKEY_HANDLER_STATUS.load(Ordering::Acquire);
    if status == 0 {
        Ok(())
    } else {
        Err(FormaError::InvalidOperation {
            reason: format!("InstallEventHandler failed (OSStatus={status})"),
        })
    }
}

/// Parses a shortcut descriptor into `(carbon_modifiers, kVK_keycode)`.
#[must_use]
pub(crate) fn parse_mac_hotkey(shortcut: &str) -> Option<(u32, u32)> {
    let parts: Vec<&str> = shortcut
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() < 2 {
        return None;
    }
    let mut mods = 0u32;
    for m in &parts[..parts.len() - 1] {
        match m.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" => mods |= CMD_KEY,
            "shift" => mods |= SHIFT_KEY,
            "alt" | "option" | "opt" => mods |= OPTION_KEY,
            "ctrl" | "control" => mods |= CONTROL_KEY,
            _ => return None,
        }
    }
    let raw_key = parts[parts.len() - 1];
    let keycode = match raw_key.to_ascii_uppercase().as_str() {
        "A" => 0x00,
        "S" => 0x01,
        "D" => 0x02,
        "F" => 0x03,
        "H" => 0x04,
        "G" => 0x05,
        "Z" => 0x06,
        "X" => 0x07,
        "C" => 0x08,
        "V" => 0x09,
        "B" => 0x0B,
        "Q" => 0x0C,
        "W" => 0x0D,
        "E" => 0x0E,
        "R" => 0x0F,
        "Y" => 0x10,
        "T" => 0x11,
        "1" => 0x12,
        "2" => 0x13,
        "3" => 0x14,
        "4" => 0x15,
        "6" => 0x16,
        "5" => 0x17,
        "9" => 0x19,
        "7" => 0x1A,
        "8" => 0x1C,
        "0" => 0x1D,
        "O" => 0x1F,
        "U" => 0x20,
        "I" => 0x22,
        "P" => 0x23,
        "RETURN" | "ENTER" => 0x24,
        "L" => 0x25,
        "J" => 0x26,
        "K" => 0x28,
        "N" => 0x2D,
        "M" => 0x2E,
        "TAB" => 0x30,
        "SPACE" => 0x31,
        "ESCAPE" | "ESC" => 0x35,
        "F5" => 0x60,
        "F6" => 0x61,
        "F7" => 0x62,
        "F3" => 0x63,
        "F8" => 0x64,
        "F9" => 0x65,
        "F11" => 0x67,
        "F10" => 0x6D,
        "F12" => 0x6F,
        "F4" => 0x76,
        "F2" => 0x78,
        "F1" => 0x7A,
        _ => return None,
    };
    Some((mods, keycode))
}

/// Registers a global hotkey on the main thread via Carbon `RegisterEventHotKey`.
/// Returns an opaque `usize` wrapping `EventHotKeyRef` (zero raw pointers escape `ffi.rs`).
pub(crate) fn register_global_hotkey(
    _mtm: MainThreadMarker,
    carbon_id: u32,
    shortcut: &str,
) -> Result<usize, FormaError> {
    let Some((mods, keycode)) = parse_mac_hotkey(shortcut) else {
        return Err(FormaError::InvalidOperation {
            reason: format!("unsupported macOS global hotkey `{shortcut}`"),
        });
    };
    ensure_hotkey_handler_installed()?;
    // SAFETY: Main thread guaranteed by `_mtm`; returns the application event target.
    let target = unsafe { GetApplicationEventTarget() };
    if target.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "GetApplicationEventTarget returned null (OSStatus=-1)".to_owned(),
        });
    }
    let hk_id = EventHotKeyID {
        signature: HOTKEY_SIGNATURE,
        id: carbon_id,
    };
    let mut hk_ref: *mut c_void = std::ptr::null_mut();
    // SAFETY: `target` is non-null, `hk_id` is copy POD, `out_ref` is a valid stack slot.
    let status = unsafe { RegisterEventHotKey(keycode, mods, hk_id, target, 0, &mut hk_ref) };
    if status != 0 || hk_ref.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: format!("RegisterEventHotKey failed (OSStatus={status})"),
        });
    }
    Ok(hk_ref as usize)
}

/// Unregisters a previously registered Carbon hotkey (caller MUST hold `MainThreadMarker`).
pub(crate) fn unregister_global_hotkey(_mtm: MainThreadMarker, handle: usize) {
    if handle == 0 {
        return;
    }
    // SAFETY: `handle` came from a successful `RegisterEventHotKey` and caller holds `MainThreadMarker`.
    unsafe {
        let _ = UnregisterEventHotKey(handle as *mut c_void);
    }
}

/// Drains Carbon `EventHotKeyID.id` values queued by `hotkey_event_handler`.
pub(crate) fn drain_hotkey_events() -> Vec<u32> {
    mac_hotkey_queue()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .drain(..)
        .collect()
}

// ---------------------------------------------------------------------------
// UNUserNotificationCenter with strict unbundled .app crash guard (`SPEC-V5-05-R2`)
// ---------------------------------------------------------------------------

static MAC_NOTIF_FRAMEWORK_LOADED: OnceLock<bool> = OnceLock::new();
static MAC_NOTIF_SEQ: AtomicU64 = AtomicU64::new(1);

fn is_valid_notification_bundle(bundle_id: Option<&str>, path_ext: Option<&str>) -> bool {
    let has_id = bundle_id.is_some_and(|s| !s.trim().is_empty());
    let is_app = path_ext.is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
    has_id && is_app
}

fn has_app_bundle_for_notifications() -> bool {
    let Some(ns_bundle_cls) = AnyClass::get(c"NSBundle") else {
        return false;
    };
    // SAFETY: `+[NSBundle mainBundle]` is a standard Foundation class method returning nullable `NSBundle*`.
    let main_bundle: *mut AnyObject = unsafe { msg_send![ns_bundle_cls, mainBundle] };
    if main_bundle.is_null() {
        return false;
    }
    // SAFETY: `main_bundle` is verified non-null; `bundleIdentifier` returns nullable `NSString*`.
    let bundle_id_obj: *mut NSString = unsafe { msg_send![main_bundle, bundleIdentifier] };
    let bundle_id = if bundle_id_obj.is_null() {
        None
    } else {
        // SAFETY: `bundle_id_obj` is a valid non-null `NSString*`.
        Some(unsafe { (*bundle_id_obj).to_string() })
    };
    // SAFETY: `main_bundle` is verified non-null; `bundleURL` returns nullable `NSURL*`.
    let bundle_url: *mut NSURL = unsafe { msg_send![main_bundle, bundleURL] };
    let path_ext = if bundle_url.is_null() {
        None
    } else {
        // SAFETY: `bundle_url` is a valid non-null `NSURL*`; `pathExtension` returns nullable `NSString*`.
        let ext_obj: *mut NSString = unsafe { msg_send![bundle_url, pathExtension] };
        if ext_obj.is_null() {
            None
        } else {
            // SAFETY: `ext_obj` is a valid non-null `NSString*`.
            Some(unsafe { (*ext_obj).to_string() })
        }
    };
    is_valid_notification_bundle(bundle_id.as_deref(), path_ext.as_deref())
}

/// Returns `true` only when running inside a real `.app` bundle with non-empty `CFBundleIdentifier`
/// AND `UserNotifications.framework` classes are loaded.
pub(crate) fn notifications_available() -> bool {
    if !has_app_bundle_for_notifications() {
        return false;
    }
    *MAC_NOTIF_FRAMEWORK_LOADED.get_or_init(|| {
        // SAFETY: Static NUL-terminated system framework path with valid `RTLD_LAZY` flag.
        let handle = unsafe {
            dlopen(
                c"/System/Library/Frameworks/UserNotifications.framework/UserNotifications"
                    .as_ptr(),
                RTLD_LAZY,
            )
        };
        if handle.is_null() {
            return false;
        }
        AnyClass::get(c"UNUserNotificationCenter").is_some()
            && AnyClass::get(c"UNMutableNotificationContent").is_some()
            && AnyClass::get(c"UNNotificationRequest").is_some()
    })
}

fn current_notification_center() -> Result<*mut AnyObject, FormaError> {
    if !notifications_available() {
        return Err(forma_runtime::capability_denied(
            "notifications",
            "UNUserNotificationCenter requires a bundled .app with CFBundleIdentifier",
        ));
    }
    let Some(center_cls) = AnyClass::get(c"UNUserNotificationCenter") else {
        return Err(forma_runtime::capability_denied(
            "notifications",
            "UNUserNotificationCenter class unavailable",
        ));
    };
    // SAFETY: Strict `.app` + `CFBundleIdentifier` guard passed above so ObjC will not throw.
    let center: *mut AnyObject = unsafe { msg_send![center_cls, currentNotificationCenter] };
    if center.is_null() {
        return Err(forma_runtime::capability_denied(
            "notifications",
            "currentNotificationCenter returned null",
        ));
    }
    Ok(center)
}

// Objective-C global block descriptor (`BLOCK_IS_GLOBAL = 1 << 28`, Apple Block ABI).
// Used for `requestAuthorizationWithOptions:completionHandler:`, whose handler is non-null
// under `NS_ASSUME_NONNULL_BEGIN..END` in `UNUserNotificationCenter.h`.
const BLOCK_IS_GLOBAL: i32 = 1 << 28;

#[repr(C)]
struct ObjCBlockDescriptor {
    reserved: usize,
    size: usize,
}

#[repr(C)]
struct ObjCGlobalBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*const ObjCGlobalBlock, objc2::runtime::Bool, *mut AnyObject),
    descriptor: *const ObjCBlockDescriptor,
}

// SAFETY: `_NSConcreteGlobalBlock` is immutable process-lifetime storage from `libSystem`;
// `ObjCGlobalBlock` contains only static pointers and integer metadata and is never mutated.
unsafe impl Sync for ObjCGlobalBlock {}
// SAFETY: same immutability invariant as `Sync` above.
unsafe impl Send for ObjCGlobalBlock {}

unsafe extern "C" {
    static _NSConcreteGlobalBlock: c_void;
}

static NOTIF_AUTH_BLOCK_DESCRIPTOR: ObjCBlockDescriptor = ObjCBlockDescriptor {
    reserved: 0,
    size: core::mem::size_of::<ObjCGlobalBlock>(),
};

static NOTIF_AUTH_GLOBAL_BLOCK: OnceLock<&'static ObjCGlobalBlock> = OnceLock::new();

static NOTIF_AUTH_STATUS: std::sync::atomic::AtomicI8 = std::sync::atomic::AtomicI8::new(-1);

fn map_un_auth_status(raw: i8) -> crate::shell::PermissionStatus {
    // Matches `UNAuthorizationStatus` in `UNNotificationSettings.h`:
    // 0 = NotDetermined, 1 = Denied, 2 = Authorized, 3 = Provisional, 4 = Ephemeral.
    match raw {
        1 => crate::shell::PermissionStatus::Denied,
        2..=4 => crate::shell::PermissionStatus::Granted,
        _ => crate::shell::PermissionStatus::PromptRequired,
    }
}

#[repr(C)]
struct ObjCSettingsGlobalBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*const ObjCSettingsGlobalBlock, *mut AnyObject),
    descriptor: *const ObjCBlockDescriptor,
}

// SAFETY: `_NSConcreteGlobalBlock` is immutable process-lifetime storage from `libSystem`;
// `ObjCSettingsGlobalBlock` holds only static pointers and integer metadata.
unsafe impl Sync for ObjCSettingsGlobalBlock {}
// SAFETY: same immutability invariant as `Sync` above.
unsafe impl Send for ObjCSettingsGlobalBlock {}

static NOTIF_SETTINGS_BLOCK_DESCRIPTOR: ObjCBlockDescriptor = ObjCBlockDescriptor {
    reserved: 0,
    size: core::mem::size_of::<ObjCSettingsGlobalBlock>(),
};

static NOTIF_SETTINGS_GLOBAL_BLOCK: OnceLock<&'static ObjCSettingsGlobalBlock> = OnceLock::new();

// SAFETY: Objective-C block ABI callback matching `void (^)(UNNotificationSettings *)` in
// `UNUserNotificationCenter.h:60`; `settings` is checked for null before messaging.
unsafe extern "C" fn record_notification_settings_completion(
    _block: *const ObjCSettingsGlobalBlock,
    settings: *mut AnyObject,
) {
    if settings.is_null() {
        NOTIF_AUTH_STATUS.store(-1, Ordering::Release);
        return;
    }
    // SAFETY: `UNUserNotificationCenter.h:60` guarantees a live `UNNotificationSettings *`
    // for the duration of the completion callback; `authorizationStatus` returns `NSInteger`.
    let status: isize = unsafe { msg_send![settings, authorizationStatus] };
    let clamped = i8::try_from(status).unwrap_or(-1);
    NOTIF_AUTH_STATUS.store(clamped, Ordering::Release);
}

fn static_notif_settings_block() -> &'static ObjCSettingsGlobalBlock {
    NOTIF_SETTINGS_GLOBAL_BLOCK.get_or_init(|| {
        let isa: *const c_void = &raw const _NSConcreteGlobalBlock;
        Box::leak(Box::new(ObjCSettingsGlobalBlock {
            isa,
            flags: BLOCK_IS_GLOBAL,
            reserved: 0,
            invoke: record_notification_settings_completion,
            descriptor: &raw const NOTIF_SETTINGS_BLOCK_DESCRIPTOR,
        }))
    })
}

// SAFETY: Objective-C block ABI callback matching `void (^)(BOOL, NSError * _Nullable)` in
// `UNUserNotificationCenter.h:53`; writes only to the lock-free `NOTIF_AUTH_STATUS` atomic.
unsafe extern "C" fn record_notification_auth_completion(
    _block: *const ObjCGlobalBlock,
    granted: objc2::runtime::Bool,
    error: *mut AnyObject,
) {
    if error.is_null() {
        NOTIF_AUTH_STATUS.store(if granted.as_bool() { 2 } else { 1 }, Ordering::Release);
    } else {
        NOTIF_AUTH_STATUS.store(-1, Ordering::Release);
    }
}

fn static_notif_auth_block() -> &'static ObjCGlobalBlock {
    NOTIF_AUTH_GLOBAL_BLOCK.get_or_init(|| {
        let isa: *const c_void = &raw const _NSConcreteGlobalBlock;
        Box::leak(Box::new(ObjCGlobalBlock {
            isa,
            flags: BLOCK_IS_GLOBAL,
            reserved: 0,
            invoke: record_notification_auth_completion,
            descriptor: &raw const NOTIF_AUTH_BLOCK_DESCRIPTOR,
        }))
    })
}

/// Queries macOS notification authorization status asynchronously without blocking the main thread.
///
/// Dispatches `getNotificationSettingsWithCompletionHandler:` (deadlock-safe) and immediately
/// returns the cached `NOTIF_AUTH_STATUS` value: the first call returns
/// [`PermissionStatus::PromptRequired`], and subsequent calls reflect the latest completed OS
/// callback (never fakes `Granted`).
pub(crate) fn query_notification_permission(
    _mtm: MainThreadMarker,
) -> Result<crate::shell::PermissionStatus, FormaError> {
    let center = current_notification_center()?;
    let completion: *const c_void =
        (static_notif_settings_block() as *const ObjCSettingsGlobalBlock).cast();
    // SAFETY: `center` is verified non-null; `UNUserNotificationCenter.h:60` requires a non-null
    // `(UNNotificationSettings *) -> void` block, satisfied by the `'static` global block above.
    let _: () = unsafe {
        msg_send![
            center,
            getNotificationSettingsWithCompletionHandler: completion
        ]
    };
    Ok(map_un_auth_status(
        NOTIF_AUTH_STATUS.load(Ordering::Acquire),
    ))
}

/// Requests macOS notification authorization asynchronously via `record_notification_auth_completion`.
///
/// Records the OS decision into `NOTIF_AUTH_STATUS` when the completion callback fires and returns
/// `Ok(PermissionStatus::PromptRequired)` while the prompt is unresolved — never fakes `Granted`.
pub(crate) fn request_notification_permission(
    _mtm: MainThreadMarker,
) -> Result<crate::shell::PermissionStatus, FormaError> {
    let center = current_notification_center()?;
    // UNAuthorizationOptionBadge (1<<0) | Sound (1<<1) | Alert (1<<2) = 0x7.
    let options: usize = 0x7;
    let completion: *const c_void = (static_notif_auth_block() as *const ObjCGlobalBlock).cast();
    // SAFETY: `center` is verified non-null; `UNUserNotificationCenter.h:53` requires a non-null
    // `(BOOL, NSError * _Nullable) -> void` block, satisfied by the `'static` `_NSConcreteGlobalBlock`.
    let _: () = unsafe {
        msg_send![
            center,
            requestAuthorizationWithOptions: options,
            completionHandler: completion
        ]
    };
    // `PermissionStatus` has no `NotDetermined` variant in `shell.rs`; `PromptRequired`
    // honestly represents an unresolved async prompt (never fake `Granted`).
    Ok(crate::shell::PermissionStatus::PromptRequired)
}

/// Enqueues a notification via `UNUserNotificationCenter` (strictly guarded against unbundled abort).
pub(crate) fn send_notification(
    _mtm: MainThreadMarker,
    spec: &crate::shell::NotificationSpec,
) -> Result<(), FormaError> {
    spec.validate()?;
    let center = current_notification_center()?;
    let Some(content_cls) = AnyClass::get(c"UNMutableNotificationContent") else {
        return Err(forma_runtime::capability_denied(
            "notifications",
            "UNMutableNotificationContent unavailable",
        ));
    };
    let Some(req_cls) = AnyClass::get(c"UNNotificationRequest") else {
        return Err(forma_runtime::capability_denied(
            "notifications",
            "UNNotificationRequest unavailable",
        ));
    };
    // SAFETY: Alloc/init returns a retained `UNMutableNotificationContent` wrapped immediately in `Retained`.
    let content: Option<Retained<AnyObject>> = unsafe {
        let raw: *mut AnyObject = msg_send![content_cls, new];
        Retained::from_raw(raw)
    };
    let Some(content) = content else {
        return Err(FormaError::InvalidOperation {
            reason: "failed to allocate UNMutableNotificationContent".to_owned(),
        });
    };
    let ns_title = NSString::from_str(&spec.title);
    let ns_body = NSString::from_str(&spec.body);
    // SAFETY: Standard `UNMutableNotificationContent` setters with live `NSString` references.
    unsafe {
        let _: () = msg_send![&*content, setTitle: &*ns_title];
        let _: () = msg_send![&*content, setBody: &*ns_body];
    }
    if let Some(sub) = spec.subtitle.as_deref() {
        let ns_sub = NSString::from_str(sub);
        // SAFETY: Standard `setSubtitle:` setter with live `NSString` reference.
        unsafe {
            let _: () = msg_send![&*content, setSubtitle: &*ns_sub];
        }
    }
    if !spec.silent
        && let Some(sound_cls) = AnyClass::get(c"UNNotificationSound")
    {
        // SAFETY: `+[UNNotificationSound defaultSound]` returns a nullable autoreleased sound object.
        let sound: *mut AnyObject = unsafe { msg_send![sound_cls, defaultSound] };
        if !sound.is_null() {
            // SAFETY: `sound` is checked non-null and matches `setSound:` contract.
            unsafe {
                let _: () = msg_send![&*content, setSound: sound];
            }
        }
    }
    let req_id = if spec.id.trim().is_empty() {
        let seq = MAC_NOTIF_SEQ.fetch_add(1, Ordering::Relaxed);
        format!("formaui-notif-{seq}")
    } else {
        spec.id.clone()
    };
    let ns_id = NSString::from_str(&req_id);
    let nil_trigger: *mut AnyObject = std::ptr::null_mut();
    // SAFETY: `requestWithIdentifier:content:trigger:` accepts nullable trigger for immediate delivery.
    let request: *mut AnyObject = unsafe {
        msg_send![
            req_cls,
            requestWithIdentifier: &*ns_id,
            content: &*content,
            trigger: nil_trigger
        ]
    };
    if request.is_null() {
        return Err(FormaError::InvalidOperation {
            reason: "UNNotificationRequest creation returned null".to_owned(),
        });
    }
    let nil_handler: *mut c_void = std::ptr::null_mut();
    // SAFETY: `center` and `request` are verified non-null; completion handler is nullable per SDK.
    let _: () = unsafe {
        msg_send![
            center,
            addNotificationRequest: request,
            withCompletionHandler: nil_handler
        ]
    };
    Ok(())
}

/// 解析如 `"Cmd+S"`、`"Cmd+Shift+Z"`、`"Ctrl+K"`、`"Alt+Enter"` 的快捷键字符串为
/// `(键等价字符, NSEventModifierFlags)`。
///
/// AppKit 会把大写 `keyEquivalent` 隐式视为包含 Shift，因此字母键统一规范化为小写，
/// 仅在显式出现 `Shift` 修饰词时置位 `NSEventModifierFlags::Shift`。
pub(crate) fn parse_shortcut(shortcut: &str) -> Option<(String, NSEventModifierFlags)> {
    let mut parts: Vec<&str> = shortcut.split('+').collect();
    if parts.len() < 2 {
        return None;
    }
    // 支持 `"Cmd++"` 等加号键写法（split 后末尾为 `["", ""]`）。
    let key_token = if parts.len() >= 3
        && parts[parts.len() - 1].is_empty()
        && parts[parts.len() - 2].is_empty()
    {
        parts.truncate(parts.len() - 2);
        "+"
    } else {
        parts.pop()?
    };
    if parts.is_empty() || key_token.is_empty() {
        return None;
    }
    let mut flags = NSEventModifierFlags::empty();
    for mod_token in parts {
        match mod_token.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" => flags |= NSEventModifierFlags::Command,
            "shift" => flags |= NSEventModifierFlags::Shift,
            "ctrl" | "control" => flags |= NSEventModifierFlags::Control,
            "alt" | "option" | "opt" => flags |= NSEventModifierFlags::Option,
            _ => return None,
        }
    }
    if flags.is_empty() {
        return None;
    }
    let key_eq = match key_token.to_ascii_lowercase().as_str() {
        "enter" | "return" => String::from("\r"),
        "tab" => String::from("\t"),
        "esc" | "escape" => String::from("\u{1b}"),
        "space" => String::from(" "),
        "backspace" => String::from("\u{08}"),
        "delete" | "del" => String::from("\u{7f}"),
        _ if key_token.chars().count() == 1 => key_token.to_lowercase(),
        _ => return None,
    };
    Some((key_eq, flags))
}

/// 递归构造菜单项;depth 超过 [`forma_kernel::MAX_MENU_DEPTH`] 截断
/// (E-M12m §2.1 守护),并绑定真实 [`FormaMenuTarget`] 回调。
fn build_items_into(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    target: &FormaMenuTarget,
    window_id: u64,
    items: &[CommandItem],
    depth: u32,
) {
    if depth >= forma_kernel::MAX_MENU_DEPTH {
        return;
    }
    for item in items {
        // SAFETY: `NSMenuItem::alloc(mtm)` is allocated on the main thread,
        // `sel!(formaCommand:)` matches `FormaMenuTarget`, and both `NSString` args stay live
        // across init.
        let mi = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(&item.label),
                Some(sel!(formaCommand:)),
                &NSString::from_str(""),
            )
        };
        let tag = MENU_TABLE.with(|table| {
            let mut table = table.borrow_mut();
            let mut candidate = table.next_tag;
            while table.entries.contains_key(&candidate) {
                candidate = candidate.checked_add(1).unwrap_or(0);
            }
            table.next_tag = candidate.checked_add(1).unwrap_or(0);
            table
                .entries
                .insert(candidate, (window_id, item.id.clone()));
            candidate
        });
        mi.setTag(tag);
        // SAFETY: target 由 MacSurface 持有并在菜单存活期保持有效。
        unsafe {
            let obj: &AnyObject = target.as_ref();
            mi.setTarget(Some(obj));
        }
        mi.setEnabled(item.enabled);
        if let Some(shortcut) = &item.shortcut
            && let Some((key, mods)) = parse_shortcut(shortcut)
        {
            mi.setKeyEquivalent(&NSString::from_str(&key));
            mi.setKeyEquivalentModifierMask(mods);
        }
        if !item.children.is_empty() {
            let submenu =
                NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&item.label));
            submenu.setAutoenablesItems(false);
            build_items_into(mtm, &submenu, target, window_id, &item.children, depth + 1);
            mi.setSubmenu(Some(&submenu));
        }
        menu.addItem(&mi);
    }
}

/// 构造应用主菜单并绑定真实动作目标回调;仅替换指定窗口的旧菜单项。
pub(crate) fn build_menu(
    mtm: MainThreadMarker,
    target: &FormaMenuTarget,
    window_id: u64,
    tree: &CommandTree,
) -> Retained<NSMenu> {
    clear_menu_for_window(window_id);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&tree.root_label));
    menu.setAutoenablesItems(false);
    build_items_into(mtm, &menu, target, window_id, &tree.items, 0);
    menu
}

/// 清理已关闭窗口在 `MENU_TABLE` 中注册的菜单命令映射。
pub(crate) fn clear_menu_for_window(window_id: u64) {
    MENU_TABLE.with(|table| {
        if let Ok(mut t) = table.try_borrow_mut() {
            t.entries.retain(|_, (owner, _)| *owner != window_id);
        }
    });
}

/// 取共享应用实例:常规激活策略 + 完成启动。
pub(crate) fn make_app(mtm: MainThreadMarker) -> Retained<NSApplication> {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.activate();
    app.finishLaunching();
    app
}

/// `make_window` 的三件套返回(窗口 + 容器视图 + CPU 帧视图)。
pub(crate) type NativeWindowParts = (Retained<NSWindow>, Retained<NSView>, Retained<NSImageView>);

/// 建窗口:逻辑尺寸即内容尺寸,容器实现 `NSTextInputClient`,内嵌 `NSImageView`(CPU 帧承载)。
pub(crate) fn make_window(
    mtm: MainThreadMarker,
    window_id: u64,
    title: &str,
    width: f32,
    height: f32,
) -> Result<NativeWindowParts, FormaError> {
    if width < 1.0 || height < 1.0 {
        return Err(FormaError::InvalidOperation {
            reason: "窗口尺寸必须为正".to_owned(),
        });
    }
    let rect = NSRect {
        origin: NSPoint { x: 120.0, y: 120.0 },
        size: NSSize {
            width: width as f64,
            height: height as f64,
        },
    };
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    // SAFETY: alloc + init 配对;contentRect/style/backing 均为合法值,defer=false 立即分配后备缓冲。
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc::<NSWindow>(),
            rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: `window` 由 `Retained<NSWindow>` 独占拥有;关闭 AppKit 遗留的关窗自动释放
    // 可避免 `close()` 后与 `Retained::drop` 发生双重释放 UB。
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(title));
    window.setAcceptsMouseMovedEvents(true);
    // 内容容器:实现 NSTextInputClient,合成器背景(NSVisualEffectView)插在下层,图像视图在上层。
    let content_frame = NSRect {
        origin: NSPoint { x: 0.0, y: 0.0 },
        size: NSSize {
            width: width as f64,
            height: height as f64,
        },
    };
    let content_view = FormaContentView::new(mtm, window_id, content_frame);
    // FormaContentView inherits directly from NSView.
    let container: Retained<NSView> = Retained::into_super(content_view);
    let view = NSImageView::new(mtm);
    view.setImageScaling(NSImageScaling::ScaleNone);
    view.setFrame(content_frame);
    container.addSubview(&view);
    window.setContentView(Some(&container));
    window.makeKeyAndOrderFront(None);
    let _ = window.makeFirstResponder(Some(&container));
    Ok((window, container, view))
}

/// Sets `NSVisualEffectView` autoresizing mask: width+height sizable only for full-window backdrops.
pub(crate) fn set_effect_autoresizing(view: &NSVisualEffectView, is_full: bool) {
    let mask = if is_full {
        NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable
    } else {
        NSAutoresizingMaskOptions::ViewNotSizable
    };
    view.setAutoresizingMask(mask);
}

/// 建合成器背景视图:behindWindow 混合 + 常驻激活态 + 仅全窗模式随父视图缩放(E-M12j §2.2, `SPEC-V6-04-R1`)。
pub(crate) fn make_effect_view(
    mtm: MainThreadMarker,
    material: NSVisualEffectMaterial,
    is_full: bool,
) -> Retained<NSVisualEffectView> {
    let view = NSVisualEffectView::new(mtm);
    view.setMaterial(material);
    view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    view.setState(NSVisualEffectState::Active);
    set_effect_autoresizing(&view, is_full);
    view
}

/// 给视图加圆角(wantsLayer + CALayer.cornerRadius,E-M12j §2.2)。
pub(crate) fn set_rounded(view: &NSView, radius: f32) {
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setCornerRadius(radius as f64);
        layer.setMasksToBounds(true);
    }
}

/// Creates a `CAMetalLayer` sized to `(width, height)` for `tests/macos_main_thread.rs`.
#[doc(hidden)]
pub fn make_metal_layer(width: f64, height: f64) -> Retained<CAMetalLayer> {
    let layer = CAMetalLayer::new();
    layer.setDrawableSize(CGSize::new(width, height));
    layer
}

/// Attaches `layer` to `view` (`setLayer` + `wantsLayer`) for `tests/macos_main_thread.rs`.
#[doc(hidden)]
pub fn attach_layer(view: &NSView, layer: &CAMetalLayer) {
    view.setLayer(Some(layer));
    view.setWantsLayer(true);
}

#[allow(dead_code)]
/// 取层内部指针地址(仅供 `GpuSurfaceSource` 一次性取用;生命周期由持有方保活)。
pub(crate) fn layer_ptr(layer: &CAMetalLayer) -> u64 {
    // SAFETY: 只读借用转裸指针取地址,不 deref。
    let ptr: *const CAMetalLayer = layer as *const CAMetalLayer;
    ptr.cast::<core::ffi::c_void>() as u64
}

/// Probes the window's active `NSScreen` for DisplayP3 gamut and EDR headroom, returning a
/// [`forma_render::GpuWindowConfig`] honoring `FORMA_COLOR_SPACE` overrides (`SPEC-V5-04-R3`, `IC-07`).
#[cfg(feature = "gpu")]
pub(crate) fn window_gpu_config(window: &NSWindow) -> forma_render::GpuWindowConfig {
    // Verified in macOS SDK `NSGraphics.h`: `NSDisplayGamutP3 = 2` (`NSInteger` -> `isize`).
    const NS_DISPLAY_GAMUT_P3: isize = 2;

    // SAFETY: Caller runs on the main thread with a live `NSWindow`; `screen` is explicitly
    // checked for `nil` before messaging; `respondsToSelector:` guards macOS 10.12+/10.15+
    // selectors; non-variadic ObjC signatures match `canRepresentDisplayGamut:(isize)->bool`
    // and `maximumPotentialExtendedDynamicRangeColorComponentValue()->f64` (`CGFloat` on 64-bit).
    let (supports_p3, supports_edr) = unsafe {
        let screen: Option<Retained<AnyObject>> = msg_send![window, screen];
        let Some(screen) = screen else {
            return crate::common::resolve_apple_gpu_window_config(false, false);
        };
        let can_gamut: bool =
            msg_send![&*screen, respondsToSelector: sel!(canRepresentDisplayGamut:)];
        let p3 = if can_gamut {
            msg_send![&*screen, canRepresentDisplayGamut: NS_DISPLAY_GAMUT_P3]
        } else {
            false
        };
        let can_edr: bool = msg_send![
            &*screen,
            respondsToSelector: sel!(maximumPotentialExtendedDynamicRangeColorComponentValue)
        ];
        let max_edr: f64 = if can_edr {
            msg_send![
                &*screen,
                maximumPotentialExtendedDynamicRangeColorComponentValue
            ]
        } else {
            1.0
        };
        (p3, max_edr.is_finite() && max_edr > 1.0)
    };
    crate::common::resolve_apple_gpu_window_config(supports_p3, supports_edr)
}

/// 将 `MacWindow` 持有的 `CAMetalLayer` 安全挂接到 `GpuWindowBackend`。
#[cfg(feature = "gpu")]
pub(crate) fn attach_gpu_window(
    layer: &Retained<CAMetalLayer>,
    width: u16,
    height: u16,
    config: forma_render::GpuWindowConfig,
) -> Result<forma_render::GpuWindowBackend, FormaError> {
    let source = forma_render::GpuSurfaceSource::from_apple_calayer(layer_ptr(layer));
    // SAFETY: `layer` 是 `MacWindow` 持有的存活 `Retained<CAMetalLayer>`;
    // `MacWindow` 将 `gpu_backend` 声明在 `gpu_layer` 之前,且 `close()` 先清空 `gpu_backend`,
    // 确保层寿命严格覆盖 `wgpu::Surface`。
    unsafe { forma_render::GpuWindowBackend::attach_with_config(source, width, height, config) }
}

#[cfg(all(feature = "gpu", target_os = "macos"))]
#[repr(C)]
struct CGColorSpace {
    _private: [u8; 0],
}

// SAFETY: Matches CoreGraphics' opaque `struct CGColorSpace` (`^{CGColorSpace=}`) so `objc2`
// runtime signature verification succeeds for `-[CAMetalLayer setColorspace:]`.
#[cfg(all(feature = "gpu", target_os = "macos"))]
unsafe impl objc2::encode::RefEncode for CGColorSpace {
    const ENCODING_REF: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColorSpace", &[]));
}

#[cfg(all(feature = "gpu", target_os = "macos"))]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceExtendedLinearDisplayP3: *const c_void;
    static kCGColorSpaceDisplayP3: *const c_void;
    static kCGColorSpaceSRGB: *const c_void;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *const CGColorSpace;
    fn CGColorSpaceRelease(space: *const CGColorSpace);
}

/// Configures `CAMetalLayer` EDR flag and CoreGraphics colorspace to match the negotiated
/// swapchain [`forma_render::ColorSpacePreference`] (`SPEC-V4-06-R2`).
#[cfg(all(feature = "gpu", target_os = "macos"))]
pub(crate) fn configure_metal_layer_color_space(
    layer: &CAMetalLayer,
    color_space: forma_render::ColorSpacePreference,
) {
    let wants_edr = matches!(
        color_space,
        forma_render::ColorSpacePreference::HdrExtendedLinear
    );
    layer.setWantsExtendedDynamicRangeContent(wants_edr);
    // SAFETY: CoreGraphics global color space name constants are valid static CFStringRefs;
    // `CGColorSpaceCreateWithName` returns an owned CGColorSpaceRef or null, released once below.
    unsafe {
        let name = match color_space {
            forma_render::ColorSpacePreference::HdrExtendedLinear => {
                kCGColorSpaceExtendedLinearDisplayP3
            }
            forma_render::ColorSpacePreference::DisplayP3 => kCGColorSpaceDisplayP3,
            forma_render::ColorSpacePreference::SdrSrgb => kCGColorSpaceSRGB,
        };
        if name.is_null() {
            return;
        }
        let cs_ptr = CGColorSpaceCreateWithName(name);
        if !cs_ptr.is_null() {
            // SAFETY: `layer` is a live `CAMetalLayer` on the main thread; `setColorspace:` retains `cs_ptr`.
            let _: () = msg_send![layer, setColorspace: cs_ptr];
            CGColorSpaceRelease(cs_ptr);
        }
    }
}

/// 取下一个事件(最多等待 `timeout_secs` 秒;超时返回 `None`)。
pub(crate) fn next_event(app: &NSApplication, timeout_secs: f64) -> Option<Retained<NSEvent>> {
    let date = NSDate::dateWithTimeIntervalSinceNow(timeout_secs);
    // SAFETY: NSDefaultRunLoopMode 是 AppKit 提供的全局常量,只读访问;调用线程为主线程。
    let mode = unsafe { NSDefaultRunLoopMode };
    app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&date), mode, true)
}

/// 把事件交给 AppKit 自身分发(窗口按钮/菜单等系统行为)。
pub(crate) fn send_event(app: &NSApplication, event: &NSEvent) {
    app.sendEvent(event);
}

/// 把 PNG 字节解码为 `NSImage` 并挂到图像视图,随即重绘窗口。
/// 让图像视图铺满窗口内容区(窗口 resize 后保持 1:1)。
pub(crate) fn fit_view_to_content(view: &NSImageView, window: &NSWindow) {
    // contentView 在窗口正常存在时恒为 Some;缺失时保持原 frame。
    if let Some(content) = window.contentView() {
        view.setFrame(content.bounds());
    }
}

/// 按缩放系数将逻辑尺寸换算为物理像素尺寸（非有限或非正缩放系数回退为 `1.0`）。
pub(crate) fn physical_dims(width: f32, height: f32, scale: f32) -> (f32, f32) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    ((width * s).round().max(1.0), (height * s).round().max(1.0))
}

/// 把帧像素尺寸换算为 AppKit `NSImage` 的逻辑点尺寸。
///
/// 在 `scale > 1.0` 且窗口尺寸有效时，按帧尺寸与逻辑窗口尺寸 / Retina 物理尺寸的
/// 曼哈顿距离判定帧 density：仅当帧严格更接近物理像素尺寸时除以 `scale` 以保持 2×
/// 清晰度；否则按逻辑 1× 原样提交，避免窗口实时缩小时 1× 帧被误除导致 ¼ 面积闪烁。
/// 非有限或非正缩放系数回退为 `1.0`。
pub(crate) fn image_size_points(
    px_w: u32,
    px_h: u32,
    win_w: u32,
    win_h: u32,
    scale: f32,
) -> (f64, f64) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let (phys_w, phys_h) = physical_dims(win_w as f32, win_h as f32, s);
    let logical_dist =
        (f64::from(px_w) - f64::from(win_w)).abs() + (f64::from(px_h) - f64::from(win_h)).abs();
    let physical_dist =
        (f64::from(px_w) - f64::from(phys_w)).abs() + (f64::from(px_h) - f64::from(phys_h)).abs();
    let is_hidpi_frame = s > 1.0 && win_w > 0 && win_h > 0 && physical_dist < logical_dist;
    if is_hidpi_frame {
        (
            f64::from(px_w) / f64::from(s),
            f64::from(px_h) / f64::from(s),
        )
    } else {
        (f64::from(px_w), f64::from(px_h))
    }
}

/// 直接把 RGBA8 像素缓冲提交到 `NSImageView`(通过 `NSBitmapImageRep`,无逐帧 PNG 编解码)。
pub(crate) fn show_rgba(
    view: &NSImageView,
    window: &NSWindow,
    frame: &PixelBuffer,
    win_w: u32,
    win_h: u32,
    scale_factor: f32,
) -> Result<(), FormaError> {
    let expected = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "RGBA 帧尺寸溢出".to_owned(),
        })?;
    if frame.width == 0 || frame.height == 0 || frame.rgba.len() < expected {
        return Err(FormaError::InvalidOperation {
            reason: "RGBA 帧缓冲尺寸不匹配".to_owned(),
        });
    }
    fit_view_to_content(view, window);
    let width = frame.width as isize;
    let height = frame.height as isize;
    let row_bytes = (frame.width as usize * 4) as isize;
    // SAFETY: planes 传 null 由 AppKit 分配自有像素缓冲; color space 常量为全局只读静态。
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            core::ptr::null_mut(),
            width,
            height,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            NSBitmapFormat::AlphaNonpremultiplied,
            row_bytes,
            32,
        )
    }
    .ok_or_else(|| FormaError::CapabilityDenied {
        extension: "shell.macos".to_owned(),
        reason: "NSBitmapImageRep 分配失败".to_owned(),
    })?;
    let dst = rep.bitmapData();
    if dst.is_null() {
        return Err(FormaError::CapabilityDenied {
            extension: "shell.macos".to_owned(),
            reason: "NSBitmapImageRep 位图指针为空".to_owned(),
        });
    }
    let rep_width = rep.pixelsWide();
    let rep_height = rep.pixelsHigh();
    if rep_width != width || rep_height != height {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "NSBitmapImageRep 尺寸不匹配({rep_width}x{rep_height} != {width}x{height})"
            ),
        });
    }
    let row_bytes_usize = usize::try_from(row_bytes).map_err(|_| FormaError::InvalidOperation {
        reason: format!("NSBitmapImageRep row_bytes 非法({row_bytes})"),
    })?;
    let rep_stride = rep.bytesPerRow();
    let stride = usize::try_from(rep_stride).map_err(|_| FormaError::InvalidOperation {
        reason: format!("NSBitmapImageRep bytesPerRow 非法({rep_stride})"),
    })?;
    if stride < row_bytes_usize {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "NSBitmapImageRep bytesPerRow({stride}) < row_bytes({row_bytes_usize})"
            ),
        });
    }
    let dst_total =
        stride
            .checked_mul(frame.height as usize)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "NSBitmapImageRep 位图总字节数溢出".to_owned(),
            })?;
    if dst_total > isize::MAX as usize {
        return Err(FormaError::InvalidOperation {
            reason: "NSBitmapImageRep 位图总字节数超出 isize::MAX".to_owned(),
        });
    }
    for y in 0..frame.height as usize {
        let src_off = y * row_bytes_usize;
        let dst_off = y * stride;
        // SAFETY: 已校验 rep 尺寸匹配、`stride >= row_bytes`、`dst_total <= isize::MAX`
        // 且 `frame.rgba.len() >= expected`,逐行拷贝避免 AppKit 行填充越界或错位。
        unsafe {
            core::ptr::copy_nonoverlapping(
                frame.rgba[src_off..src_off + row_bytes_usize].as_ptr(),
                dst.add(dst_off),
                row_bytes_usize,
            );
        }
    }
    let (logical_w, logical_h) =
        image_size_points(frame.width, frame.height, win_w, win_h, scale_factor);
    let image = NSImage::initWithSize(
        NSImage::alloc(),
        NSSize {
            width: logical_w,
            height: logical_h,
        },
    );
    image.addRepresentation(&rep);
    view.setImage(Some(&image));
    window.display();
    Ok(())
}

pub(crate) fn event_type(event: &NSEvent) -> NSEventType {
    event.r#type()
}

pub(crate) fn event_window(event: &NSEvent, mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
    event.window(mtm)
}

pub(crate) fn set_layer_drawable_size(layer: &CAMetalLayer, width: f64, height: f64) {
    layer.setDrawableSize(CGSize::new(width, height));
}

#[cfg(feature = "gpu")]
pub(crate) fn set_layer_contents_scale(layer: &CAMetalLayer, scale: f64) {
    layer.setContentsScale(scale);
}

/// 若 `candidate` 为有限正数则采用之，否则采用有效 `fallback`，最终兜底 `1.0`。
pub(crate) fn resolve_scale_factor(candidate: f32, fallback: f32) -> f32 {
    if candidate.is_finite() && candidate > 0.0 {
        candidate
    } else if fallback.is_finite() && fallback > 0.0 {
        fallback
    } else {
        1.0
    }
}

pub(crate) fn window_backing_scale_raw(window: &NSWindow) -> f32 {
    window.backingScaleFactor() as f32
}

pub(crate) fn window_backing_scale(window: &NSWindow) -> f32 {
    resolve_scale_factor(window_backing_scale_raw(window), 1.0)
}

/// 窗口内坐标(原点左下,单位逻辑像素)。
pub(crate) fn event_point(event: &NSEvent) -> (f32, f32) {
    let p = event.locationInWindow();
    (p.x as f32, p.y as f32)
}

pub(crate) fn event_scroll_x(event: &NSEvent) -> f32 {
    -(event.scrollingDeltaX() as f32)
}

pub(crate) fn event_scroll_y_canonical(event: &NSEvent) -> f32 {
    -(event.scrollingDeltaY() as f32)
}

pub(crate) fn event_scroll_phase(event: &NSEvent) -> ScrollPhase {
    let momentum = event.momentumPhase();
    if momentum != NSEventPhase::None {
        return ScrollPhase::Momentum;
    }
    let phase = event.phase();
    if phase.contains(NSEventPhase::Began) {
        ScrollPhase::Begin
    } else if phase.contains(NSEventPhase::Ended) || phase.contains(NSEventPhase::Cancelled) {
        ScrollPhase::End
    } else {
        ScrollPhase::Update
    }
}

fn is_mouse_event_type(ty: NSEventType) -> bool {
    matches!(
        ty,
        NSEventType::LeftMouseDown
            | NSEventType::LeftMouseUp
            | NSEventType::LeftMouseDragged
            | NSEventType::RightMouseDown
            | NSEventType::RightMouseUp
            | NSEventType::RightMouseDragged
            | NSEventType::OtherMouseDown
            | NSEventType::OtherMouseUp
            | NSEventType::OtherMouseDragged
            | NSEventType::MouseMoved
    )
}

fn is_tablet_point_event(event: &NSEvent) -> bool {
    let ty = event.r#type();
    ty == NSEventType::TabletPoint
        || (is_mouse_event_type(ty) && event.subtype() == NSEventSubtype::TabletPoint)
}

pub(crate) fn event_pressure(event: &NSEvent) -> f32 {
    // AppKit forbids querying `pressure()` on `MouseMoved` and non-button/non-tablet events.
    if matches!(
        event.r#type(),
        NSEventType::LeftMouseDown
            | NSEventType::LeftMouseUp
            | NSEventType::LeftMouseDragged
            | NSEventType::RightMouseDown
            | NSEventType::RightMouseUp
            | NSEventType::RightMouseDragged
            | NSEventType::OtherMouseDown
            | NSEventType::OtherMouseUp
            | NSEventType::OtherMouseDragged
            | NSEventType::TabletPoint
            | NSEventType::Pressure
    ) {
        event.pressure()
    } else {
        0.0
    }
}

pub(crate) fn event_tilt(event: &NSEvent) -> (f32, f32) {
    // AppKit raises NSInternalInconsistencyException if `tilt()` is called off a TabletPoint event.
    if is_tablet_point_event(event) {
        let t = event.tilt();
        ((t.x as f32) * 90.0, (t.y as f32) * 90.0)
    } else {
        (0.0, 0.0)
    }
}

pub(crate) fn event_rotation(event: &NSEvent) -> f32 {
    // AppKit raises NSInternalInconsistencyException if `rotation()` is called off a TabletPoint event.
    if is_tablet_point_event(event) {
        event.rotation()
    } else {
        0.0
    }
}

pub(crate) fn event_pointer_kind(event: &NSEvent) -> PointerKind {
    let ty = event.r#type();
    if is_tablet_point_event(event)
        || ty == NSEventType::TabletProximity
        || (is_mouse_event_type(ty) && event.subtype() == NSEventSubtype::TabletProximity)
    {
        PointerKind::Pen
    } else {
        PointerKind::Mouse
    }
}

pub(crate) fn event_buttons_mask() -> u16 {
    NSEvent::pressedMouseButtons() as u16
}

/// Builds a real AppKit mouse `NSEvent` without pulling in `NSGraphicsContext` feature (test-only).
pub(crate) fn make_mouse_event_for_test(
    event_type: NSEventType,
    x: f64,
    y: f64,
    pressure: f32,
) -> Option<Retained<NSEvent>> {
    let cls = objc2::class!(NSEvent);
    let loc = NSPoint::new(x, y);
    let flags = NSEventModifierFlags::empty();
    let null_ctx: Option<&AnyObject> = None;
    let event_num: isize = if event_type == NSEventType::MouseMoved {
        0
    } else {
        1
    };
    let click_count: isize = if event_type == NSEventType::MouseMoved {
        0
    } else {
        1
    };
    // SAFETY: `+[NSEvent mouseEventWithType:...]` accepts a nil `NSGraphicsContext*` and returns
    // an autoreleased `NSEvent*` or nil.
    unsafe {
        msg_send![
            cls,
            mouseEventWithType: event_type,
            location: loc,
            modifierFlags: flags,
            timestamp: 0.0f64,
            windowNumber: 0isize,
            context: null_ctx,
            eventNumber: event_num,
            clickCount: click_count,
            pressure: pressure
        ]
    }
}

/// Applies the platform `NSCursor` on the main thread (`SPEC-V4-04-R1`).
pub(crate) fn set_cursor(_mtm: MainThreadMarker, cursor: CursorIcon) {
    let ns_cursor = match cursor {
        CursorIcon::Default => NSCursor::arrowCursor(),
        CursorIcon::Pointer => NSCursor::pointingHandCursor(),
        CursorIcon::Text => NSCursor::IBeamCursor(),
        CursorIcon::Move => NSCursor::crosshairCursor(),
        CursorIcon::Grab => NSCursor::openHandCursor(),
        CursorIcon::Grabbing => NSCursor::closedHandCursor(),
        CursorIcon::NotAllowed => NSCursor::operationNotAllowedCursor(),
        // `columnResizeCursor`/`rowResizeCursor` require macOS 15+; keep legacy selectors for older targets.
        #[allow(deprecated)]
        CursorIcon::ResizeHorizontal => NSCursor::resizeLeftRightCursor(),
        #[allow(deprecated)]
        CursorIcon::ResizeVertical => NSCursor::resizeUpDownCursor(),
    };
    ns_cursor.set();
}

pub(crate) fn event_key_chars(event: &NSEvent) -> Option<String> {
    event
        .characters()
        .or_else(|| event.charactersIgnoringModifiers())
        .map(|s| s.to_string())
}

pub(crate) fn event_key_chars_unmodified(event: &NSEvent) -> Option<String> {
    event.charactersIgnoringModifiers().map(|s| s.to_string())
}

pub(crate) fn event_key_code(event: &NSEvent) -> u16 {
    event.keyCode()
}

/// `Shift` 是否按下(Shift+Tab 反向遍历焦点)。
pub(crate) fn event_shift(event: &NSEvent) -> bool {
    event
        .modifierFlags()
        .contains(objc2_app_kit::NSEventModifierFlags::Shift)
}

/// 解析 AppKit 全部 4 个标准修饰键为跨端 [`KeyModifiers`]。
pub(crate) fn event_modifiers(event: &NSEvent) -> KeyModifiers {
    let flags = event.modifierFlags();
    let mut bits = KeyModifiers::NONE;
    if flags.contains(NSEventModifierFlags::Shift) {
        bits |= KeyModifiers::SHIFT;
    }
    if flags.contains(NSEventModifierFlags::Control) {
        bits |= KeyModifiers::CTRL;
    }
    if flags.contains(NSEventModifierFlags::Option) {
        bits |= KeyModifiers::ALT;
    }
    if flags.contains(NSEventModifierFlags::Command) {
        bits |= KeyModifiers::META;
    }
    KeyModifiers::from_bits(bits)
}

/// 解析 AppKit 鼠标事件按键为跨端 [`PointerButton`]。
pub(crate) fn event_button(event: &NSEvent) -> PointerButton {
    match event.r#type() {
        NSEventType::RightMouseDown
        | NSEventType::RightMouseUp
        | NSEventType::RightMouseDragged => PointerButton::Secondary,
        NSEventType::OtherMouseDown
        | NSEventType::OtherMouseUp
        | NSEventType::OtherMouseDragged => match event.buttonNumber() {
            2 => PointerButton::Middle,
            3 => PointerButton::Back,
            4 => PointerButton::Forward,
            _ => PointerButton::Middle,
        },
        _ => PointerButton::Primary,
    }
}

pub(crate) fn window_visible(window: &NSWindow) -> bool {
    window.isVisible()
}

pub(crate) fn window_miniaturized(window: &NSWindow) -> bool {
    window.isMiniaturized()
}

pub(crate) fn app_hidden(app: &NSApplication) -> bool {
    app.isHidden()
}

/// 通过 `NSAppearance` 检测应用当前有效外观是否为深色模式（主线程调用）。
pub(crate) fn is_dark_mode(mtm: MainThreadMarker) -> bool {
    use objc2_app_kit::{NSAppearanceNameAqua, NSAppearanceNameDarkAqua};
    let app = NSApplication::sharedApplication(mtm);
    let appearance = app.effectiveAppearance();
    // SAFETY: AppKit 外观名称常量为全局不可变 NSString。
    let (aqua, dark_aqua) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    let names = objc2_foundation::NSArray::from_slice(&[aqua, dark_aqua]);
    appearance
        .bestMatchFromAppearancesWithNames(&names)
        .map_or_else(
            || appearance.name().to_string().contains("Dark"),
            |matched| matched.to_string().contains("Dark"),
        )
}

pub(crate) fn window_is_key(window: &NSWindow) -> bool {
    window.isKeyWindow()
}

/// 配置单个 `FormaAxElement` 的 VoiceOver 层级与属性（集中 `unsafe` 于 `ffi.rs`）。
///
/// `accessibilityParent` 在 AppKit 中声明为 `@property (nullable, weak)`
/// （`NSAccessibilityProtocols.h` / `objc2-app-kit` `setAccessibilityParent:`），
/// 不会与容器持有的 `accessibilityChildren` 构成强引用环。
#[allow(clippy::too_many_arguments)]
pub(crate) fn configure_ax_element(
    el: &FormaAxElement,
    parent: &NSView,
    role: &str,
    label: &str,
    frame: NSRect,
    enabled: bool,
    focused: bool,
    selected: bool,
    value: Option<&str>,
    help: Option<&str>,
    identifier: &str,
) {
    use objc2_app_kit::NSAccessibility;

    el.setAccessibilityRole(Some(&NSString::from_str(role)));
    el.setAccessibilityLabel(Some(&NSString::from_str(label)));
    el.setAccessibilityFrame(frame);
    // SAFETY: `NSAccessibilityElement.accessibilityParent` is declared weak in AppKit;
    // pointing to the owning container `NSView` establishes hierarchy without a retain cycle.
    unsafe {
        let parent_obj: &AnyObject = parent.as_ref();
        el.setAccessibilityParent(Some(parent_obj));
    }
    el.setAccessibilityEnabled(enabled);
    el.setAccessibilityFocused(focused);
    el.setAccessibilitySelected(selected);
    if let Some(val) = value
        && !val.is_empty()
    {
        let ns_val = NSString::from_str(val);
        // SAFETY: `ns_val` is a valid immutable `NSString` accepted by `accessibilityValue`
        // (`@property (nullable, strong) id`).
        unsafe {
            let val_obj: &AnyObject = ns_val.as_ref();
            el.setAccessibilityValue(Some(val_obj));
        }
    }
    if let Some(help_text) = help
        && !help_text.is_empty()
    {
        el.setAccessibilityHelp(Some(&NSString::from_str(help_text)));
    }
    el.setAccessibilityIdentifier(Some(&NSString::from_str(identifier)));
}

/// Posts a VoiceOver live-region announcement (`Medium=50` for polite, `High=90` for assertive).
pub(crate) fn post_ax_announcement(container: &NSView, text: &str, priority: isize) {
    use objc2_app_kit::{
        NSAccessibilityAnnouncementKey, NSAccessibilityAnnouncementRequestedNotification,
        NSAccessibilityPostNotificationWithUserInfo, NSAccessibilityPriorityKey,
    };
    use objc2_foundation::{NSDictionary, NSNumber};
    let msg = NSString::from_str(text);
    let prio = NSNumber::new_isize(priority);
    // SAFETY: AppKit notification keys and constant are immutable globals; `container` is a live
    // `NSView` on the main thread and `user_info` holds valid ObjC values.
    unsafe {
        let keys = [NSAccessibilityAnnouncementKey, NSAccessibilityPriorityKey];
        let msg_obj: &AnyObject = msg.as_ref();
        let prio_obj: &AnyObject = prio.as_ref();
        let user_info = NSDictionary::from_slices(&keys, &[msg_obj, prio_obj]);
        let target: &AnyObject = container.as_ref();
        NSAccessibilityPostNotificationWithUserInfo(
            target,
            NSAccessibilityAnnouncementRequestedNotification,
            Some(&user_info),
        );
    }
}

/// 发布 VoiceOver 焦点变更通知（`focused` 为 `None` 时投递到容器视图）。
pub(crate) fn post_ax_focus_changed(container: &NSView, focused: Option<&NSAccessibilityElement>) {
    use objc2_app_kit::{
        NSAccessibilityFocusedUIElementChangedNotification, NSAccessibilityPostNotification,
    };
    let target: &AnyObject = focused.map_or_else(|| container.as_ref(), AsRef::as_ref);
    // SAFETY: `NSAccessibilityFocusedUIElementChangedNotification` is an immutable AppKit
    // global constant; `target` is a live `NSView` or `NSAccessibilityElement` on the main thread.
    unsafe {
        NSAccessibilityPostNotification(target, NSAccessibilityFocusedUIElementChangedNotification);
    }
}

/// 发布 VoiceOver 布局/树变更通知到容器视图。
pub(crate) fn post_ax_layout_changed(container: &NSView) {
    use objc2_app_kit::{
        NSAccessibilityLayoutChangedNotification, NSAccessibilityPostNotification,
    };
    // SAFETY: `NSAccessibilityLayoutChangedNotification` is an immutable AppKit global
    // constant; `container` is a live `NSView` on the main thread.
    unsafe {
        let target: &AnyObject = container.as_ref();
        NSAccessibilityPostNotification(target, NSAccessibilityLayoutChangedNotification);
    }
}

/// Projects semantic relations onto AppKit `accessibilityTitleUIElement` (weak) and
/// `accessibilityLinkedUIElements` (copied array cleared on container teardown to prevent cycles).
pub(crate) fn configure_ax_relations(
    el: &FormaAxElement,
    title_ui_element: Option<&NSAccessibilityElement>,
    linked_ui_elements: &[&NSAccessibilityElement],
) {
    use objc2_app_kit::NSAccessibility;

    // SAFETY: `accessibilityTitleUIElement` is declared weak in AppKit; passing a live sibling
    // element or `None` avoids any retain cycle.
    unsafe {
        let target: Option<&AnyObject> = title_ui_element.map(AsRef::as_ref);
        el.setAccessibilityTitleUIElement(target);
    }
    if linked_ui_elements.is_empty() {
        // SAFETY: clearing `accessibilityLinkedUIElements` on main thread.
        unsafe { el.setAccessibilityLinkedUIElements(None) };
        return;
    }
    let typed = objc2_foundation::NSArray::from_slice(linked_ui_elements);
    // SAFETY: `NSArray<NSAccessibilityElement>` and `NSArray<AnyObject>` share the same ObjC class.
    let array: Retained<objc2_foundation::NSArray> = unsafe { Retained::cast_unchecked(typed) };
    // SAFETY: all array entries are live `NSAccessibilityElement` instances on the main thread.
    unsafe { el.setAccessibilityLinkedUIElements(Some(&array)) };
}

/// Projects `agent_actions` into executable `NSAccessibilityCustomAction` items on `el`.
///
/// Target instances are retained in `el.ivars().custom_targets` so AppKit's weak `target` remains
/// valid for `el`'s lifetime without creating a retain cycle.
pub(crate) fn configure_ax_custom_actions(
    mtm: MainThreadMarker,
    el: &FormaAxElement,
    node_id: u64,
    action_names: &[String],
) {
    use objc2_app_kit::NSAccessibility;

    let mut targets = Vec::with_capacity(action_names.len());
    let mut actions = Vec::with_capacity(action_names.len());
    for name in action_names {
        let target = FormaAxCustomActionTarget::new(mtm, node_id, name.clone());
        let proto: &ProtocolObject<dyn NSObjectProtocol> = ProtocolObject::from_ref(&*target);
        // SAFETY: `proto` stays retained in `el.ivars().custom_targets`, and `performCustomAction`
        // matches `FormaAxCustomActionTarget`'s registered method on the main thread.
        let action = unsafe {
            NSAccessibilityCustomAction::initWithName_target_selector(
                NSAccessibilityCustomAction::alloc(),
                &NSString::from_str(name),
                proto,
                sel!(performCustomAction),
            )
        };
        targets.push(target);
        actions.push(action);
    }
    *el.ivars().custom_targets.borrow_mut() = targets;
    if actions.is_empty() {
        el.setAccessibilityCustomActions(None);
    } else {
        let array = NSArray::from_retained_slice(&actions);
        el.setAccessibilityCustomActions(Some(&array));
    }
}

fn clear_ax_relations_on_children(container: &NSView) {
    use objc2_app_kit::NSAccessibility;

    let Some(existing) = container.accessibilityChildren() else {
        return;
    };
    for idx in 0..existing.len() {
        if let Ok(el) = existing
            .objectAtIndex(idx)
            .downcast::<NSAccessibilityElement>()
        {
            // SAFETY: breaking copied `accessibilityLinkedUIElements` arrays and weak title links
            // before dropping children prevents retain cycles between sibling AX elements.
            unsafe {
                el.setAccessibilityTitleUIElement(None);
                el.setAccessibilityLinkedUIElements(None);
            }
            el.setAccessibilityCustomActions(None);
        }
    }
}

/// 把元素数组安全挂载到窗口容器的无障碍子节点列表(集中 unsafe 于 ffi.rs)。
pub(crate) fn set_accessibility_children(
    container: &NSView,
    elements: &[Retained<objc2_app_kit::NSAccessibilityElement>],
) {
    use objc2_app_kit::NSAccessibility;
    use std::ops::Deref as _;
    clear_ax_relations_on_children(container);
    if elements.is_empty() {
        // SAFETY: 主线程标记由调用方持有,AppKit 无障碍属性清空。
        unsafe { container.setAccessibilityChildren(None) };
        return;
    }
    let typed = objc2_foundation::NSArray::from_retained_slice(elements);
    // SAFETY: NSArray<AnyObject> 与 NSArray<NSAccessibilityElement> 同一 ObjC 类,
    // 元素均已构造为 NSAccessibilityElement 实例。
    let array: Retained<objc2_foundation::NSArray> = unsafe { Retained::cast_unchecked(typed) };
    // SAFETY: 主线程标记由调用方持有,AppKit 无障碍属性写入。
    unsafe { container.setAccessibilityChildren(Some(array.deref())) };
}

/// Owned snapshot of one live AppKit `NSAccessibilityElement` child on an owned `NSView`
/// (`SPEC-V5-05-R4`). Flat API with zero borrowed lifetimes and zero raw pointers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacAxNodeSnapshot {
    /// AppKit `accessibilityIdentifier` (e.g. `"forma-ax-<packed_id>"`).
    pub identifier: String,
    /// AppKit `accessibilityRole` string (e.g. `"AXButton"`, `"AXCheckBox"`).
    pub role: String,
    /// AppKit `accessibilityLabel` readable name.
    pub label: String,
    /// Whether `isAccessibilityEnabled` reports `true`.
    pub enabled: bool,
    /// Whether `isAccessibilityFocused` reports `true`.
    pub focused: bool,
    /// Whether `isAccessibilitySelected` reports `true`.
    pub selected: bool,
    /// Whether `accessibilityParent` points to the owning container `NSView`.
    pub parent_matches_container: bool,
    /// Optional string representation of `accessibilityValue`.
    pub value: Option<String>,
    /// Live `accessibilityTitleUIElement` identifier projected from `AxRelation::LabelledBy`.
    pub title_ui_element: Option<String>,
    /// Live `accessibilityLinkedUIElements` identifiers projected from `DescribedBy`/`ErrorMessage`/`Controls`.
    pub linked_ui_elements: Vec<String>,
    /// Live `accessibilityCustomActions` names projected from `agent_actions`.
    pub custom_actions: Vec<String>,
}

/// Queries live `container.accessibilityChildren()` via AppKit `NSAccessibility` getters.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if any child is not an `NSAccessibilityElement`.
pub(crate) fn snapshot_ax_children(
    container: &NSView,
) -> Result<Vec<MacAxNodeSnapshot>, FormaError> {
    use objc2_app_kit::NSAccessibility;

    let Some(children) = container.accessibilityChildren() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(children.len());
    for idx in 0..children.len() {
        let obj = children.objectAtIndex(idx);
        let el =
            obj.downcast::<NSAccessibilityElement>()
                .map_err(|_| FormaError::InvalidOperation {
                    reason: format!("accessibility child {idx} is not an NSAccessibilityElement"),
                })?;
        let identifier = el
            .accessibilityIdentifier()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let role = el
            .accessibilityRole()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let label = el
            .accessibilityLabel()
            .map(|s| s.to_string())
            .unwrap_or_default();
        let parent_matches_container = el.accessibilityParent().is_some_and(|parent| {
            core::ptr::eq(
                Retained::as_ptr(&parent).cast::<NSView>(),
                core::ptr::from_ref(container),
            )
        });
        let value = el
            .accessibilityValue()
            .and_then(|v| v.downcast::<NSString>().ok())
            .map(|s| s.to_string());
        let title_ui_element = el
            .accessibilityTitleUIElement()
            .and_then(|t| t.downcast::<NSAccessibilityElement>().ok())
            .and_then(|t| t.accessibilityIdentifier())
            .map(|s| s.to_string());
        let linked_ui_elements = el
            .accessibilityLinkedUIElements()
            .map(|arr| {
                (0..arr.len())
                    .filter_map(|i| {
                        arr.objectAtIndex(i)
                            .downcast::<NSAccessibilityElement>()
                            .ok()
                            .and_then(|item| item.accessibilityIdentifier())
                            .map(|s| s.to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let custom_actions = el
            .accessibilityCustomActions()
            .map(|arr| arr.iter().map(|a| a.name().to_string()).collect())
            .unwrap_or_default();
        out.push(MacAxNodeSnapshot {
            identifier,
            role,
            label,
            enabled: el.isAccessibilityEnabled(),
            focused: el.isAccessibilityFocused(),
            selected: el.isAccessibilitySelected(),
            parent_matches_container,
            value,
            title_ui_element,
            linked_ui_elements,
            custom_actions,
        });
    }
    Ok(out)
}

/// Invokes the named `NSAccessibilityCustomAction`'s live target/selector on the AX child matching
/// `identifier` attached to `container`.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if the child or custom action is missing or returns `false`.
pub(crate) fn perform_ax_custom_action_by_identifier(
    container: &NSView,
    identifier: &str,
    action_name: &str,
) -> Result<(), FormaError> {
    use objc2_app_kit::NSAccessibility;

    let Some(children) = container.accessibilityChildren() else {
        return Err(FormaError::InvalidOperation {
            reason: format!("no NSAccessibility children attached for '{identifier}'"),
        });
    };
    for idx in 0..children.len() {
        let obj = children.objectAtIndex(idx);
        let Some(el_ref) = obj.downcast_ref::<NSAccessibilityElement>() else {
            continue;
        };
        if !el_ref
            .accessibilityIdentifier()
            .is_some_and(|id| id.to_string() == identifier)
        {
            continue;
        }
        let Some(actions) = el_ref.accessibilityCustomActions() else {
            return Err(FormaError::InvalidOperation {
                reason: format!("AX child '{identifier}' has no custom actions"),
            });
        };
        for a_idx in 0..actions.len() {
            let action = actions.objectAtIndex(a_idx);
            if action.name().to_string() != action_name {
                continue;
            }
            let (Some(target), Some(selector)) = (action.target(), action.selector()) else {
                return Err(FormaError::InvalidOperation {
                    reason: format!("custom action '{action_name}' missing target or selector"),
                });
            };
            let Ok(forma_target) = target.downcast::<FormaAxCustomActionTarget>() else {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "custom action '{action_name}' target is not a FormaAxCustomActionTarget"
                    ),
                });
            };
            if selector != sel!(performCustomAction) {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "custom action '{action_name}' unexpected selector '{}'",
                        selector.name().to_string_lossy()
                    ),
                });
            }
            // SAFETY: `forma_target` is verified to be a `FormaAxCustomActionTarget` and
            // `selector` is verified equal to `sel!(performCustomAction)` returning `bool`.
            let ok: bool = unsafe { msg_send![&forma_target, performCustomAction] };
            if !ok {
                return Err(FormaError::InvalidOperation {
                    reason: format!("custom action '{action_name}' returned false"),
                });
            }
            return Ok(());
        }
        return Err(FormaError::InvalidOperation {
            reason: format!("custom action '{action_name}' not found on '{identifier}'"),
        });
    }
    Err(FormaError::InvalidOperation {
        reason: format!("AX child '{identifier}' not found on container"),
    })
}

/// Invokes `accessibilityPerformPress` selector on the live [`FormaAxElement`] matching
/// `identifier` attached to `container`.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if no matching element exists, the matched child is
/// not a `FormaAxElement`, or `accessibilityPerformPress` returns `false`.
pub(crate) fn perform_ax_press_by_identifier(
    container: &NSView,
    identifier: &str,
) -> Result<(), FormaError> {
    use objc2_app_kit::NSAccessibility;

    let Some(children) = container.accessibilityChildren() else {
        return Err(FormaError::InvalidOperation {
            reason: format!("no NSAccessibility children attached for '{identifier}'"),
        });
    };
    for idx in 0..children.len() {
        let obj = children.objectAtIndex(idx);
        let Some(el_ref) = obj.downcast_ref::<NSAccessibilityElement>() else {
            continue;
        };
        let matches = el_ref
            .accessibilityIdentifier()
            .is_some_and(|id| id.to_string() == identifier);
        if !matches {
            continue;
        }
        let forma_el =
            obj.downcast::<FormaAxElement>()
                .map_err(|_| FormaError::InvalidOperation {
                    reason: format!("AX child '{identifier}' is not a FormaAxElement"),
                })?;
        // SAFETY: `forma_el` has been checked via Objective-C class downcast to be a
        // `FormaAxElement`, matching its registered `#[unsafe(method(accessibilityPerformPress))]`
        // returning `bool` on the main thread.
        let pressed: bool = unsafe { msg_send![&forma_el, accessibilityPerformPress] };
        if !pressed {
            return Err(FormaError::InvalidOperation {
                reason: format!("accessibilityPerformPress returned false for '{identifier}'"),
            });
        }
        return Ok(());
    }
    Err(FormaError::InvalidOperation {
        reason: format!("AX child '{identifier}' not found on container"),
    })
}

pub(crate) fn window_close(window: &NSWindow) {
    window.close();
}

pub(crate) fn window_set_title(window: &NSWindow, title: &str) {
    window.setTitle(&NSString::from_str(title));
    window.setAcceptsMouseMovedEvents(true);
}

/// Executes the VoiceOver AX element configuration, `accessibilityPerformPress` selector
/// forwarding, and weak-ref parent-cycle deallocation check on the main thread
/// (for `tests/macos_main_thread.rs`; SPEC-V4-01-R1).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if any AX property, action dispatch,
/// or deallocation invariant fails.
#[doc(hidden)]
pub fn ax_probe_voiceover_and_parent_cycle(mtm: MainThreadMarker) -> Result<(), FormaError> {
    use objc2::rc::{Weak, autoreleasepool};
    use objc2_app_kit::NSAccessibility;

    let fail = |reason: &str| FormaError::InvalidOperation {
        reason: reason.to_owned(),
    };
    let _ = take_ax_actions();
    let (weak_container, weak_child): (Weak<NSView>, Weak<NSAccessibilityElement>) =
        autoreleasepool(|_| -> Result<_, FormaError> {
            let container = NSView::new(mtm);
            let frame = NSRect::new(NSPoint::new(10.0, 20.0), NSSize::new(80.0, 32.0));
            let el = FormaAxElement::new(mtm, 42);
            configure_ax_element(
                &el,
                &container,
                "AXButton",
                "Save",
                frame,
                false,
                true,
                true,
                Some("ready"),
                None,
                "forma-ax-42",
            );

            let parent = el
                .accessibilityParent()
                .ok_or_else(|| fail("parent not set"))?;
            if !core::ptr::eq(
                Retained::as_ptr(&parent).cast::<NSView>(),
                Retained::as_ptr(&container),
            ) {
                return Err(fail("accessibilityParent did not point to container"));
            }
            drop(parent);
            if el.isAccessibilityEnabled() {
                return Err(fail("expected disabled AX element"));
            }
            if !el.isAccessibilityFocused() {
                return Err(fail("expected focused AX element"));
            }
            if !el.isAccessibilitySelected() {
                return Err(fail("expected selected AX element"));
            }
            let value = el
                .accessibilityValue()
                .ok_or_else(|| fail("value not set"))?
                .downcast::<NSString>()
                .map_err(|_| fail("value was not NSString"))?;
            if value.to_string() != "ready" {
                return Err(fail("unexpected accessibilityValue"));
            }
            let ident = el
                .accessibilityIdentifier()
                .ok_or_else(|| fail("identifier not set"))?;
            if ident.to_string() != "forma-ax-42" {
                return Err(fail("unexpected accessibilityIdentifier"));
            }

            // Empty value leaves accessibilityValue unset.
            let empty_el = FormaAxElement::new(mtm, 43);
            configure_ax_element(
                &empty_el,
                &container,
                "AXButton",
                "Empty",
                frame,
                true,
                false,
                false,
                Some(""),
                None,
                "forma-ax-43",
            );
            if empty_el.accessibilityValue().is_some() {
                return Err(fail("empty value must leave accessibilityValue unset"));
            }

            // accessibilityPerformPress forwards cleanly into AX_ACTIONS.
            // SAFETY: selector matches FormaAxElement's registered method.
            let pressed: bool = unsafe { objc2::msg_send![&el, accessibilityPerformPress] };
            if !pressed {
                return Err(fail("accessibilityPerformPress returned false"));
            }
            if take_ax_actions() != vec![(42, forma_runtime::AxAction::Press)] {
                return Err(fail("AX press action was not recorded"));
            }

            let base: Retained<NSAccessibilityElement> = Retained::into_super(el);
            let weak_container = Weak::from_retained(&container);
            let weak_child = Weak::from_retained(&base);

            set_accessibility_children(&container, &[base]);
            post_ax_layout_changed(&container);
            let children = container
                .accessibilityChildren()
                .ok_or_else(|| fail("children not attached"))?;
            if children.len() != 1 {
                return Err(fail("expected 1 accessibility child"));
            }
            drop(children);
            post_ax_focus_changed(&container, weak_child.load().as_deref());
            post_ax_focus_changed(&container, None);

            set_accessibility_children(&container, &[]);
            if !container
                .accessibilityChildren()
                .is_none_or(|c| c.is_empty())
            {
                return Err(fail("accessibilityChildren did not clear"));
            }
            Ok((weak_container, weak_child))
        })?;

    if weak_child.load().is_some() {
        return Err(fail(
            "AX child must deallocate cleanly after clearing children",
        ));
    }
    if weak_container.load().is_some() {
        return Err(fail(
            "Container view must deallocate cleanly without parent retain cycle",
        ));
    }
    Ok(())
}

/// 读取 NSWorkspace 无障碍偏好快照(E-M12l §2.1):三开关同步读取,主线程调用。
pub(crate) fn read_accessibility_snapshot(
    _mtm: objc2::MainThreadMarker,
) -> crate::macos::bridge::SignalSnapshot {
    use objc2_app_kit::NSWorkspace;
    let workspace = NSWorkspace::sharedWorkspace();
    crate::macos::bridge::SignalSnapshot {
        contrast: workspace.accessibilityDisplayShouldIncreaseContrast(),
        reduce_motion: workspace.accessibilityDisplayShouldReduceMotion(),
        reduce_transparency: workspace.accessibilityDisplayShouldReduceTransparency(),
    }
}

// ---------------------------------------------------------------------------
// CoreVideo CVDisplayLink (SPEC-V4-01-R4)
// ---------------------------------------------------------------------------

type CVDisplayLink = c_void;
type CVReturn = i32;
type CVOptionFlags = u64;

const K_CVRETURN_SUCCESS: CVReturn = 0;
const K_CVTIME_IS_INDEFINITE: i32 = 1 << 0;
const K_CVTIMESTAMP_HOST_TIME_VALID: u64 = 1 << 1;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct CVTime {
    pub(crate) time_value: i64,
    pub(crate) time_scale: i32,
    pub(crate) flags: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CVSMPTETime {
    subframes: i16,
    subframe_divisor: i16,
    counter: u32,
    kind: u32,
    flags: u32,
    hours: i16,
    minutes: i16,
    seconds: i16,
    frames: i16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CVTimeStamp {
    version: u32,
    video_time_scale: i32,
    video_time: i64,
    host_time: u64,
    rate_scalar: f64,
    video_refresh_period: i64,
    smpte_time: CVSMPTETime,
    flags: u64,
    reserved: u64,
}

const _: () = {
    assert!(core::mem::size_of::<CVTime>() == 16);
    assert!(core::mem::size_of::<CVSMPTETime>() == 24);
    assert!(core::mem::size_of::<CVTimeStamp>() == 80);
};

#[repr(C)]
struct MachTimebaseInfo {
    numer: u32,
    denom: u32,
}

type CVDisplayLinkOutputCallback = Option<
    unsafe extern "C" fn(
        display_link: *mut CVDisplayLink,
        in_now: *const CVTimeStamp,
        in_output_time: *const CVTimeStamp,
        flags_in: CVOptionFlags,
        flags_out: *mut CVOptionFlags,
        display_link_context: *mut c_void,
    ) -> CVReturn,
>;

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVDisplayLinkCreateWithActiveCGDisplays(
        display_link_out: *mut *mut CVDisplayLink,
    ) -> CVReturn;
    fn CVDisplayLinkSetOutputCallback(
        display_link: *mut CVDisplayLink,
        callback: CVDisplayLinkOutputCallback,
        user_info: *mut c_void,
    ) -> CVReturn;
    fn CVDisplayLinkStart(display_link: *mut CVDisplayLink) -> CVReturn;
    fn CVDisplayLinkStop(display_link: *mut CVDisplayLink) -> CVReturn;
    fn CVDisplayLinkGetNominalOutputVideoRefreshPeriod(display_link: *mut CVDisplayLink) -> CVTime;
    fn CVDisplayLinkRelease(display_link: *mut CVDisplayLink);
}

unsafe extern "C" {
    fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32;
    fn mach_absolute_time() -> u64;
}

pub(crate) fn cv_time_period_ns(time: CVTime) -> Option<u64> {
    if (time.flags & K_CVTIME_IS_INDEFINITE) != 0 || time.time_value <= 0 || time.time_scale <= 0 {
        return None;
    }
    let period =
        (time.time_value as u128).saturating_mul(1_000_000_000u128) / (time.time_scale as u128);
    let period_ns = u64::try_from(period).ok()?;
    (crate::MIN_VSYNC_PERIOD_NS..=crate::MAX_VSYNC_PERIOD_NS)
        .contains(&period_ns)
        .then_some(period_ns)
}

struct MacVsyncShared {
    timebase_numer: u32,
    timebase_denom: u32,
    tick_requested: AtomicBool,
    // 0 = empty; non-zero = captured monotonic timestamp in ns (clamped .max(1)).
    pending_tick_ns: AtomicU64,
}

struct OwnedDisplayLink {
    link: *mut CVDisplayLink,
    context_ptr: *const MacVsyncShared,
    shared: Arc<MacVsyncShared>,
    started: bool,
}

// SAFETY: `CVDisplayLink` is CoreFoundation ref-counted and supports stop/release/period queries
// from non-callback threads; `shared` is `Arc<MacVsyncShared>` containing only immutable timebase
// integers and atomics. Access is serialized by `DISPLAY_LINKS` and unique ownership on Drop.
unsafe impl Send for OwnedDisplayLink {}

impl Drop for OwnedDisplayLink {
    fn drop(&mut self) {
        if self.started {
            // SAFETY: `self.link` is valid and started; CoreVideo waits for any in-flight callback
            // before `CVDisplayLinkStop` returns.
            unsafe {
                let _ = CVDisplayLinkStop(self.link);
            }
            self.started = false;
        }
        // SAFETY: Callback is stopped above; detach before releasing the display link.
        unsafe {
            let _ = CVDisplayLinkSetOutputCallback(self.link, None, core::ptr::null_mut());
            CVDisplayLinkRelease(self.link);
        }
        // SAFETY: Reclaim the raw Arc reference only after Stop -> SetOutputCallback(None) ->
        // Release, guaranteeing the realtime CoreVideo thread can no longer dereference it.
        drop(unsafe { Arc::from_raw(self.context_ptr) });
    }
}

static DISPLAY_LINKS: OnceLock<Mutex<BTreeMap<u64, OwnedDisplayLink>>> = OnceLock::new();
static NEXT_DISPLAY_LINK_ID: AtomicU64 = AtomicU64::new(1);

fn display_links() -> &'static Mutex<BTreeMap<u64, OwnedDisplayLink>> {
    DISPLAY_LINKS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

unsafe extern "C" fn display_link_callback(
    _display_link: *mut CVDisplayLink,
    _in_now: *const CVTimeStamp,
    in_output_time: *const CVTimeStamp,
    _flags_in: CVOptionFlags,
    _flags_out: *mut CVOptionFlags,
    display_link_context: *mut c_void,
) -> CVReturn {
    if display_link_context.is_null() {
        return K_CVRETURN_SUCCESS;
    }
    // SAFETY: `display_link_context` points to the live `MacVsyncShared` kept alive by the Arc
    // reclaimed only after `CVDisplayLinkStop` + `SetOutputCallback(None)` + `Release`.
    let shared = unsafe { &*display_link_context.cast::<MacVsyncShared>() };
    if !shared.tick_requested.swap(false, Ordering::AcqRel) {
        return K_CVRETURN_SUCCESS;
    }
    let host_ticks = if !in_output_time.is_null() {
        // SAFETY: `in_output_time` was checked non-null and is provided by CoreVideo for the call.
        let output = unsafe { &*in_output_time };
        if (output.flags & K_CVTIMESTAMP_HOST_TIME_VALID) != 0 {
            output.host_time
        } else {
            // SAFETY: `mach_absolute_time` takes no pointers and is safe on realtime threads.
            unsafe { mach_absolute_time() }
        }
    } else {
        // SAFETY: `mach_absolute_time` takes no pointers and is safe on realtime threads.
        unsafe { mach_absolute_time() }
    };
    // Avoid `OnceLock` and clock-domain mixing inside the realtime CoreVideo callback.
    let ns = (u128::from(host_ticks).saturating_mul(u128::from(shared.timebase_numer))
        / u128::from(shared.timebase_denom))
    .min(u128::from(u64::MAX)) as u64;
    shared.pending_tick_ns.store(ns.max(1), Ordering::Release);
    K_CVRETURN_SUCCESS
}

fn cv_display_link_create() -> u64 {
    let mut tb = MachTimebaseInfo { numer: 0, denom: 0 };
    // SAFETY: `tb` is a valid stack `MachTimebaseInfo` out-parameter.
    if unsafe { mach_timebase_info(&raw mut tb) } != 0 || tb.denom == 0 || tb.numer == 0 {
        return 0;
    }
    let mut link: *mut CVDisplayLink = core::ptr::null_mut();
    // SAFETY: `link` is a valid stack out-parameter for CoreVideo.
    if unsafe { CVDisplayLinkCreateWithActiveCGDisplays(&raw mut link) } != K_CVRETURN_SUCCESS
        || link.is_null()
    {
        return 0;
    }
    let shared = Arc::new(MacVsyncShared {
        timebase_numer: tb.numer,
        timebase_denom: tb.denom,
        tick_requested: AtomicBool::new(false),
        pending_tick_ns: AtomicU64::new(0),
    });
    let context_ptr = Arc::into_raw(Arc::clone(&shared));
    // SAFETY: `link` is valid, `display_link_callback` matches `CVDisplayLinkOutputCallback`,
    // and `context_ptr` stays alive until after Stop/detach/Release.
    let cb_rc = unsafe {
        CVDisplayLinkSetOutputCallback(
            link,
            Some(display_link_callback),
            context_ptr.cast_mut().cast::<c_void>(),
        )
    };
    if cb_rc != K_CVRETURN_SUCCESS {
        // SAFETY: Callback attachment failed so CoreVideo cannot invoke it; reclaim both cleanly.
        drop(unsafe { Arc::from_raw(context_ptr) });
        unsafe { CVDisplayLinkRelease(link) };
        return 0;
    }
    let mut owned = OwnedDisplayLink {
        link,
        context_ptr,
        shared,
        started: false,
    };
    // SAFETY: `owned.link` is initialized with its callback and timebase before starting.
    if unsafe { CVDisplayLinkStart(owned.link) } != K_CVRETURN_SUCCESS {
        return 0;
    }
    owned.started = true;
    let id = NEXT_DISPLAY_LINK_ID.fetch_add(1, Ordering::Relaxed);
    let mut table = display_links()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    table.insert(id, owned);
    id
}

fn cv_display_link_destroy(handle: u64) {
    // Drop the registry MutexGuard BEFORE running OwnedDisplayLink::drop so CVDisplayLinkStop
    // cannot deadlock on any callback synchronization.
    let removed = {
        let mut table = display_links()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        table.remove(&handle)
    };
    drop(removed);
}

fn cv_display_link_get_period_ns(handle: u64) -> Option<u64> {
    let table = display_links()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let owned = table.get(&handle)?;
    // SAFETY: `owned.link` is live while `table` mutex is held.
    let period = unsafe { CVDisplayLinkGetNominalOutputVideoRefreshPeriod(owned.link) };
    cv_time_period_ns(period)
}

fn cv_display_link_request_frame(handle: u64) -> i32 {
    let shared = {
        let table = display_links()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        table.get(&handle).map(|o| Arc::clone(&o.shared))
    };
    let Some(shared) = shared else {
        return -1;
    };
    shared.tick_requested.store(true, Ordering::Release);
    K_CVRETURN_SUCCESS
}

fn cv_display_link_take_frame_ns(handle: u64) -> Option<u64> {
    let shared = {
        let table = display_links()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        table.get(&handle).map(|o| Arc::clone(&o.shared))
    }?;
    let raw = shared.pending_tick_ns.swap(0, Ordering::AcqRel);
    (raw != 0).then_some(raw)
}

/// 构造绑定真实 `CVDisplayLink` 的 [`crate::macos::MacVsyncFfi`] 函数表。
pub(crate) fn cv_display_link_ffi() -> crate::macos::MacVsyncFfi {
    crate::macos::MacVsyncFfi {
        create: cv_display_link_create,
        destroy: cv_display_link_destroy,
        get_period_ns: cv_display_link_get_period_ns,
        request_frame: cv_display_link_request_frame,
        take_frame_ns: cv_display_link_take_frame_ns,
        now_ns: crate::monotonic_now_ns,
    }
}

// ---------------------------------------------------------------------------
// Hybrid native view lazy framework loader (`WKWebView` / `IOSurface`, SPEC-V4-06-R1)
// ---------------------------------------------------------------------------

const RTLD_LAZY: std::ffi::c_int = 1;

unsafe extern "C" {
    fn dlopen(filename: *const std::ffi::c_char, flags: std::ffi::c_int) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> std::ffi::c_int;
}

struct MacHybridFrameworks {
    _webkit_loaded: bool,
    _iosurface_loaded: bool,
}

static MAC_HYBRID_FRAMEWORKS: OnceLock<Option<MacHybridFrameworks>> = OnceLock::new();

fn ensure_mac_hybrid_frameworks() -> Option<&'static MacHybridFrameworks> {
    MAC_HYBRID_FRAMEWORKS
        .get_or_init(|| {
            // SAFETY: Static NUL-terminated framework paths with valid `RTLD_LAZY` flag.
            let webkit = unsafe {
                dlopen(
                    c"/System/Library/Frameworks/WebKit.framework/WebKit".as_ptr(),
                    RTLD_LAZY,
                )
            };
            if webkit.is_null() {
                return None;
            }
            // SAFETY: Static NUL-terminated framework path with valid `RTLD_LAZY` flag.
            let iosurface = unsafe {
                dlopen(
                    c"/System/Library/Frameworks/IOSurface.framework/IOSurface".as_ptr(),
                    RTLD_LAZY,
                )
            };
            if iosurface.is_null() {
                // SAFETY: `webkit` is a valid non-null handle returned by `dlopen` above and is not cached.
                unsafe {
                    let _ = dlclose(webkit);
                }
                return None;
            }
            // Intentionally keep both framework handles open for process lifetime so Objective-C classes stay valid.
            Some(MacHybridFrameworks {
                _webkit_loaded: true,
                _iosurface_loaded: true,
            })
        })
        .as_ref()
}

pub(crate) fn mac_hybrid_frameworks_available() -> bool {
    ensure_mac_hybrid_frameworks().is_some()
}

#[repr(C)]
struct CGColor {
    _private: [u8; 0],
}

// SAFETY: Matches CoreGraphics' opaque `struct CGColor` (`^{CGColor=}`) so `objc2`
// runtime signature verification succeeds for `-[CALayer setBackgroundColor:]`.
unsafe impl objc2::encode::RefEncode for CGColor {
    const ENCODING_REF: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColor", &[]));
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorCreateGenericRGB(
        red: objc2_core_foundation::CGFloat,
        green: objc2_core_foundation::CGFloat,
        blue: objc2_core_foundation::CGFloat,
        alpha: objc2_core_foundation::CGFloat,
    ) -> *mut CGColor;
    fn CGColorRelease(color: *mut CGColor);
}

#[derive(Debug)]
pub(crate) enum MacHybridParent {
    Unbound,
    Attached(objc2::rc::Weak<NSView>),
    OwnedRoot(Retained<NSView>),
}

/// Owned AppKit container/content `NSView` pair and optional rounded `CALayer` mask.
#[derive(Debug)]
pub(crate) struct MacHybridLayer {
    container_view: Retained<NSView>,
    content_view: Retained<NSView>,
    mask_layer: Option<Retained<CALayer>>,
    pub(crate) z_order: i32,
    mount_seq: u64,
    detached: bool,
}

impl Drop for MacHybridLayer {
    fn drop(&mut self) {
        if !self.detached && MainThreadMarker::new().is_some() {
            if let Some(container_layer) = self.container_view.layer() {
                // SAFETY: Main thread verified; clears `CALayer.mask` before releasing the mask layer.
                unsafe { container_layer.setMask(None) };
            }
            self.content_view.removeFromSuperview();
            self.container_view.removeFromSuperview();
            self.detached = true;
        }
    }
}

pub(crate) fn layer_has_background_color(layer: &CALayer) -> bool {
    // SAFETY: `layer` is a live `CALayer` reference; `backgroundColor` returns a nullable
    // borrowed `CGColorRef` whose encoding matches `^{CGColor=}`.
    let color: *mut CGColor = unsafe { msg_send![layer, backgroundColor] };
    !color.is_null()
}

fn ns_rect_from_forma(r: forma_kernel::Rect) -> NSRect {
    NSRect::new(
        NSPoint::new(f64::from(r.x), f64::from(r.y)),
        NSSize::new(f64::from(r.width), f64::from(r.height)),
    )
}

fn apply_mac_hybrid_geometry(
    layer: &mut MacHybridLayer,
    geom: &crate::macos::hybrid::MacHybridGeometry,
    z_order: i32,
) {
    let visible = ns_rect_from_forma(geom.visible_frame);
    let content = ns_rect_from_forma(geom.content_frame);
    layer.container_view.setFrame(visible);
    layer.container_view.setHidden(geom.hidden);
    layer.content_view.setFrame(content);
    if let Some(content_layer) = layer.content_view.layer() {
        content_layer.setCornerRadius(f64::from(geom.corner_radius));
        content_layer.setMasksToBounds(geom.corner_radius > 0.0);
    }
    if let Some(container_layer) = layer.container_view.layer() {
        container_layer.setMasksToBounds(true);
        container_layer.setZPosition(f64::from(z_order));
        if geom.corner_radius > 0.0 && !geom.hidden {
            let mask = if let Some(existing) = layer.mask_layer.clone() {
                existing
            } else {
                let created = CALayer::new();
                // SAFETY: Finite RGBA floats; returns an owned `CGColorRef` or null.
                let cg = unsafe { CGColorCreateGenericRGB(0.0, 0.0, 0.0, 1.0) };
                if !cg.is_null() {
                    // SAFETY: `created` is a live `CALayer` on the main thread; QuartzCore retains
                    // `cg` on `setBackgroundColor:`, so releasing our owned reference once is sound.
                    unsafe {
                        let _: () = msg_send![&*created, setBackgroundColor: cg];
                        CGColorRelease(cg);
                    }
                }
                layer.mask_layer = Some(created.clone());
                created
            };
            mask.setFrame(content);
            mask.setCornerRadius(f64::from(geom.corner_radius));
            mask.setMasksToBounds(true);
            // SAFETY: Main thread verified; `mask` is retained by `layer.mask_layer` and cleared
            // before drop.
            unsafe { container_layer.setMask(Some(&mask)) };
        } else {
            // SAFETY: Main thread verified; `None` detaches any existing `CALayer.mask`.
            unsafe { container_layer.setMask(None) };
            layer.mask_layer = None;
        }
    }
    layer.z_order = z_order;
}

pub(crate) fn mac_hybrid_mount(
    parent: &NSView,
    geom: &crate::macos::hybrid::MacHybridGeometry,
    z_order: i32,
    mount_seq: u64,
    kind: crate::macos::hybrid::MacHybridViewKind,
) -> Result<MacHybridLayer, FormaError> {
    let mtm = MainThreadMarker::new().ok_or_else(|| {
        forma_runtime::capability_denied(
            "hybrid.macos",
            "WKWebView/CALayer mount requires AppKit main thread",
        )
    })?;
    if objc2::runtime::AnyClass::get(c"CALayer").is_none() {
        return Err(forma_runtime::capability_denied(
            "hybrid.macos",
            "CALayer class unavailable",
        ));
    }
    let content_frame = ns_rect_from_forma(geom.content_frame);
    let content_view = match kind {
        crate::macos::hybrid::MacHybridViewKind::ContainerView => NSView::new(mtm),
        crate::macos::hybrid::MacHybridViewKind::WebView => {
            if ensure_mac_hybrid_frameworks().is_none() {
                return Err(forma_runtime::capability_denied(
                    "hybrid.macos",
                    "WebKit.framework or IOSurface.framework unavailable",
                ));
            }
            let Some(config_cls) = objc2::runtime::AnyClass::get(c"WKWebViewConfiguration") else {
                return Err(forma_runtime::capability_denied(
                    "hybrid.macos",
                    "WKWebViewConfiguration class unavailable",
                ));
            };
            let Some(wv_cls) = objc2::runtime::AnyClass::get(c"WKWebView") else {
                return Err(forma_runtime::capability_denied(
                    "hybrid.macos",
                    "WKWebView class unavailable",
                ));
            };
            // SAFETY: `WebKit.framework` was loaded above on the main thread; both class pointers
            // are valid, returned instances are null-checked before `Retained::from_raw`, and
            // `isKindOfClass:[NSView class]` is asserted before casting to `NSView`.
            unsafe {
                let config_raw: *mut AnyObject = msg_send![config_cls, alloc];
                let config_raw: *mut AnyObject = msg_send![config_raw, init];
                let Some(config) = Retained::from_raw(config_raw) else {
                    return Err(forma_runtime::capability_denied(
                        "hybrid.macos",
                        "WKWebViewConfiguration allocation failed",
                    ));
                };
                let wv_raw: *mut AnyObject = msg_send![wv_cls, alloc];
                let wv_raw: *mut AnyObject =
                    msg_send![wv_raw, initWithFrame: content_frame, configuration: &*config];
                let Some(wv) = Retained::from_raw(wv_raw) else {
                    return Err(forma_runtime::capability_denied(
                        "hybrid.macos",
                        "WKWebView allocation failed",
                    ));
                };
                let is_view: bool = msg_send![&*wv, isKindOfClass: NSView::class()];
                if !is_view {
                    return Err(forma_runtime::capability_denied(
                        "hybrid.macos",
                        "WKWebView instance is not an NSView subclass",
                    ));
                }
                Retained::cast_unchecked::<NSView>(wv)
            }
        }
    };
    let container_view = NSView::new(mtm);
    container_view.setWantsLayer(true);
    content_view.setWantsLayer(true);
    container_view.addSubview(&content_view);
    let mut layer = MacHybridLayer {
        container_view,
        content_view,
        mask_layer: None,
        z_order,
        mount_seq,
        detached: false,
    };
    apply_mac_hybrid_geometry(&mut layer, geom, z_order);
    parent.addSubview(&layer.container_view);
    Ok(layer)
}

pub(crate) fn mac_hybrid_sync(
    layer: &mut MacHybridLayer,
    geom: &crate::macos::hybrid::MacHybridGeometry,
    z_order: i32,
) -> Result<(), FormaError> {
    let _mtm = MainThreadMarker::new().ok_or_else(|| {
        forma_runtime::capability_denied(
            "hybrid.macos",
            "WKWebView/CALayer sync requires AppKit main thread",
        )
    })?;
    apply_mac_hybrid_geometry(layer, geom, z_order);
    Ok(())
}

pub(crate) fn mac_hybrid_restack(
    parent: &NSView,
    layers: &BTreeMap<forma_kernel::NativeViewId, MacHybridLayer>,
) {
    let mut sorted: Vec<&MacHybridLayer> = layers.values().collect();
    sorted.sort_by_key(|layer| (layer.z_order, layer.mount_seq));
    for (idx, layer) in sorted.iter().enumerate() {
        let rel = idx.checked_sub(1).map(|i| &*sorted[i].container_view);
        parent.addSubview_positioned_relativeTo(
            &layer.container_view,
            NSWindowOrderingMode::Above,
            rel,
        );
    }
}

pub(crate) fn mac_hybrid_unmount(layer: MacHybridLayer) {
    // `MacHybridLayer::drop` clears mask and removes content/container views on the main thread.
    drop(layer);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::{
        BLOCK_IS_GLOBAL, CMD_KEY, CONTROL_KEY, CVTime, Cell, ImeCursorRect, K_CVTIME_IS_INDEFINITE,
        KeyModifiers, MAC_IME_DEFAULT_RECT, MacImeDispatch, NSEventModifierFlags, OPTION_KEY,
        ObjCGlobalBlock, SHIFT_KEY, TASK_VM_INFO_LEDGER_FOOTPRINT_PEAK_WORD,
        TASK_VM_INFO_REV7_WORDS, alloc_window_id, clamp_utf16_cursor, clear_ime_state_for_window,
        cv_time_period_ns, handle_insert_text, handle_set_marked_text, handle_unmark_text,
        image_size_points, ime_caret_to_appkit_local, ime_cursor_rect_for_window,
        ime_has_marked_text, ime_marked_range, ime_selected_range, is_valid_notification_bundle,
        parse_mac_hotkey, parse_shortcut, read_non_negative_i64_pair, resolve_scale_factor,
        set_ime_cursor_rect, set_ime_cursor_rect_for_window, should_route_keydown_to_ime,
        static_notif_auth_block, take_ime_events, take_mac_ime_dispatches, utf16_len,
    };
    use forma_runtime::ImeEvent;
    use objc2_foundation::NSNotFound;

    #[test]
    fn parse_shortcut_keeps_cmd_letter_lowercase_without_implicit_shift() {
        assert_eq!(
            parse_shortcut("Cmd+S"),
            Some((String::from("s"), NSEventModifierFlags::Command))
        );
        assert_eq!(
            parse_shortcut("Cmd++"),
            Some((String::from("+"), NSEventModifierFlags::Command))
        );
    }

    #[test]
    fn parse_shortcut_supports_multi_modifiers_and_named_keys() {
        assert_eq!(
            parse_shortcut("Cmd+Shift+Z"),
            Some((
                String::from("z"),
                NSEventModifierFlags::Command | NSEventModifierFlags::Shift
            ))
        );
        assert_eq!(
            parse_shortcut("Ctrl+K"),
            Some((String::from("k"), NSEventModifierFlags::Control))
        );
        assert_eq!(
            parse_shortcut("Alt+Enter"),
            Some((String::from("\r"), NSEventModifierFlags::Option))
        );
        assert_eq!(
            parse_shortcut("Command+Option+Escape"),
            Some((
                String::from("\u{1b}"),
                NSEventModifierFlags::Command | NSEventModifierFlags::Option
            ))
        );
    }

    #[test]
    fn parse_shortcut_rejects_invalid_specs() {
        assert_eq!(parse_shortcut("S"), None);
        assert_eq!(parse_shortcut("Cmd+"), None);
        assert_eq!(parse_shortcut("Hyper+S"), None);
        assert_eq!(parse_shortcut("Cmd+UnknownKey"), None);
    }

    #[test]
    fn image_size_points_distinguishes_logical_1x_from_retina_2x_and_guards_scale() {
        // Logical 1x frame on a 2x Retina window fills the full window instead of shrinking to 1/4 area.
        assert_eq!(image_size_points(800, 600, 800, 600, 2.0), (800.0, 600.0));
        // Native 2x physical frame on a 2x Retina window scales down to crisp logical points.
        assert_eq!(image_size_points(1600, 1200, 800, 600, 2.0), (800.0, 600.0));
        // Fractional HiDPI physical frame matching rounded physical_dims divides by scale.
        assert_eq!(image_size_points(1200, 900, 800, 600, 1.5), (800.0, 600.0));
        // Frame larger than logical window at scale > 1.0 divides by scale (e.g. live shrink of 2x frame).
        assert_eq!(image_size_points(1600, 1200, 790, 600, 2.0), (800.0, 600.0));
        // Logical 1x frame during a live Retina window shrink stays at logical 1x (no 1/4 shrink flicker).
        assert_eq!(image_size_points(800, 600, 790, 590, 2.0), (800.0, 600.0));
        assert_eq!(image_size_points(800, 600, 799, 599, 2.0), (800.0, 600.0));
        assert_eq!(image_size_points(800, 600, 780, 590, 1.5), (800.0, 600.0));
        // Physical 1.5x frame during a live window shrink stays HiDPI.
        assert_eq!(image_size_points(1200, 900, 780, 590, 1.5), (800.0, 600.0));
        // Physical 2x frame during a live window grow stays HiDPI.
        assert_eq!(image_size_points(1600, 1200, 820, 610, 2.0), (800.0, 600.0));
        // Degenerate fractional rounding where physical_dims equals logical dims stays 1x.
        assert_eq!(image_size_points(1, 1, 1, 1, 1.4), (1.0, 1.0));
        // 1x display and degenerate window dimensions preserve pixel dimensions.
        assert_eq!(image_size_points(800, 600, 800, 600, 1.0), (800.0, 600.0));
        assert_eq!(image_size_points(1, 1, 0, 0, 2.0), (1.0, 1.0));
        // Invalid scale factors fall back to 1.0 without dividing.
        assert_eq!(image_size_points(800, 600, 800, 600, 0.0), (800.0, 600.0));
        assert_eq!(
            image_size_points(1600, 1200, 800, 600, 0.0),
            (1600.0, 1200.0)
        );
        assert_eq!(image_size_points(800, 600, 800, 600, -2.0), (800.0, 600.0));
        assert_eq!(
            image_size_points(1600, 1200, 800, 600, f32::NAN),
            (1600.0, 1200.0)
        );
        assert_eq!(
            image_size_points(1600, 1200, 800, 600, f32::INFINITY),
            (1600.0, 1200.0)
        );
    }

    #[test]
    fn resolve_scale_factor_prefers_candidate_then_fallback_then_one() {
        assert_eq!(resolve_scale_factor(2.0, 1.5), 2.0);
        assert_eq!(resolve_scale_factor(0.0, 2.0), 2.0);
        assert_eq!(resolve_scale_factor(f32::NAN, 1.5), 1.5);
        assert_eq!(resolve_scale_factor(-1.0, 0.0), 1.0);
    }

    #[test]
    fn ime_caret_to_appkit_local_flips_y_and_clamps_invalid_values() {
        let rect = ime_caret_to_appkit_local(
            ImeCursorRect {
                x: 40.0,
                y: 60.0,
                width: 2.0,
                height: 20.0,
            },
            240.0,
        );
        assert_eq!(rect.origin.x, 40.0);
        assert_eq!(rect.origin.y, 160.0);
        assert_eq!(rect.size.width, 2.0);
        assert_eq!(rect.size.height, 20.0);

        let clamped = ime_caret_to_appkit_local(
            ImeCursorRect {
                x: f32::NAN,
                y: -12.0,
                width: f32::INFINITY,
                height: -5.0,
            },
            -100.0,
        );
        assert_eq!(clamped.origin.x, 0.0);
        assert_eq!(clamped.origin.y, 0.0);
        assert_eq!(clamped.size.width, 0.0);
        assert_eq!(clamped.size.height, 0.0);

        let below_bottom = ime_caret_to_appkit_local(
            ImeCursorRect {
                x: 10.0,
                y: 250.0,
                width: 3.0,
                height: 20.0,
            },
            240.0,
        );
        assert_eq!(below_bottom.origin.y, 0.0);
    }

    #[test]
    fn utf16_len_and_cursor_clamp_handle_cjk_surrogate_pairs_and_nsnotfound() {
        assert_eq!(utf16_len("abc"), 3);
        assert_eq!(utf16_len("你好"), 2);
        assert_eq!(utf16_len("😀"), 2);
        assert_eq!(utf16_len("a你好😀"), 5);

        assert_eq!(clamp_utf16_cursor("你好", 1), 1);
        assert_eq!(clamp_utf16_cursor("😀", 2), 2);
        assert_eq!(clamp_utf16_cursor("😀", 99), 2);
        assert_eq!(clamp_utf16_cursor("😀", NSNotFound as usize), 2);
    }

    #[test]
    fn ime_window_states_stay_isolated_and_clear_on_close() {
        let _ = take_mac_ime_dispatches();
        let _ = take_ime_events();
        let win_a = 9_001;
        let win_b = 9_002;
        clear_ime_state_for_window(win_a, false);
        clear_ime_state_for_window(win_b, true);

        handle_set_marked_text(win_a, "你好", 1);
        assert!(ime_has_marked_text(win_a));
        assert!(!ime_has_marked_text(win_b));
        assert_eq!(ime_marked_range(win_a).location, 0);
        assert_eq!(ime_marked_range(win_a).length, 2);
        assert_eq!(ime_selected_range(win_a).location, 1);
        assert_eq!(ime_marked_range(win_b).location, NSNotFound as usize);

        let rect_a = ImeCursorRect {
            x: 12.0,
            y: 34.0,
            width: 2.0,
            height: 18.0,
        };
        set_ime_cursor_rect_for_window(win_a, rect_a);
        assert_eq!(ime_cursor_rect_for_window(win_a), rect_a);

        // Empty marked text while composing cancels without emitting commit.
        handle_set_marked_text(win_a, "", 0);
        assert!(!ime_has_marked_text(win_a));

        // Empty commit mid-composition cancels instead of committing "".
        handle_set_marked_text(win_a, "拼", 1);
        assert!(ime_has_marked_text(win_a));
        handle_insert_text(win_a, "");
        assert!(!ime_has_marked_text(win_a));

        // Non-composing insertText emits TextInput; unmarkText while idle is a no-op.
        handle_insert_text(win_b, "a");
        handle_unmark_text(win_b);

        let dispatches = take_mac_ime_dispatches();
        assert_eq!(
            dispatches,
            vec![
                (win_a, MacImeDispatch::CompositionBegan),
                (
                    win_a,
                    MacImeDispatch::CompositionUpdated {
                        preedit: String::from("你好"),
                        cursor_utf16: 1,
                    }
                ),
                (win_a, MacImeDispatch::CompositionCancelled),
                (win_a, MacImeDispatch::CompositionBegan),
                (
                    win_a,
                    MacImeDispatch::CompositionUpdated {
                        preedit: String::from("拼"),
                        cursor_utf16: 1,
                    }
                ),
                (win_a, MacImeDispatch::CompositionCancelled),
                (win_b, MacImeDispatch::TextInput(String::from("a"))),
            ]
        );
        assert_eq!(
            take_ime_events(),
            vec![
                ImeEvent::Begin,
                ImeEvent::Preedit(String::from("你好")),
                ImeEvent::Cancel,
                ImeEvent::Begin,
                ImeEvent::Preedit(String::from("拼")),
                ImeEvent::Cancel,
            ]
        );

        clear_ime_state_for_window(win_a, false);
        clear_ime_state_for_window(win_b, true);
    }

    #[test]
    fn alloc_window_id_returns_distinct_ids_and_clear_purges_dispatches_and_default_rect() {
        let id_a = alloc_window_id();
        let id_b = alloc_window_id();
        let id_c = alloc_window_id();
        assert!(id_a > 0);
        assert_ne!(id_a, id_b);
        assert_ne!(id_b, id_c);
        assert_ne!(id_a, id_c);

        let _ = take_mac_ime_dispatches();
        let _ = take_ime_events();
        let fallback = ImeCursorRect {
            x: 5.0,
            y: 6.0,
            width: 7.0,
            height: 8.0,
        };
        let rect_b = ImeCursorRect {
            x: 20.0,
            y: 30.0,
            width: 2.0,
            height: 16.0,
        };
        set_ime_cursor_rect(fallback);
        handle_set_marked_text(id_a, "你", 1);
        handle_set_marked_text(id_b, "好", 1);
        set_ime_cursor_rect_for_window(id_b, rect_b);

        // Closing window A purges only window A's dispatches while window B keeps its rect and dispatches.
        clear_ime_state_for_window(id_a, true);
        assert!(!ime_has_marked_text(id_a));
        assert!(ime_has_marked_text(id_b));
        assert_eq!(ime_cursor_rect_for_window(id_b), rect_b);
        assert_eq!(MAC_IME_DEFAULT_RECT.with(Cell::get), Some(fallback));
        let remaining = take_mac_ime_dispatches();
        assert!(!remaining.is_empty());
        assert!(remaining.iter().all(|(wid, _)| *wid == id_b));

        // Clearing with clear_default_rect = false preserves MAC_IME_DEFAULT_RECT even when MAC_IME_STATES is empty.
        clear_ime_state_for_window(id_b, false);
        assert_eq!(MAC_IME_DEFAULT_RECT.with(Cell::get), Some(fallback));
        assert_eq!(ime_cursor_rect_for_window(id_b), fallback);

        // Clearing with clear_default_rect = true once MAC_IME_STATES is empty clears MAC_IME_DEFAULT_RECT.
        clear_ime_state_for_window(id_b, true);
        assert_eq!(MAC_IME_DEFAULT_RECT.with(Cell::get), None);
        assert_eq!(
            ime_cursor_rect_for_window(id_b),
            ImeCursorRect {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            }
        );
        let _ = take_ime_events();
    }

    #[test]
    fn should_route_keydown_to_ime_preserves_shortcuts_and_non_composing_space() {
        let none = KeyModifiers::default();
        let meta = KeyModifiers::from_bits(KeyModifiers::META);
        let ctrl = KeyModifiers::from_bits(KeyModifiers::CTRL);
        let shift = KeyModifiers::from_bits(KeyModifiers::SHIFT);
        let alt = KeyModifiers::from_bits(KeyModifiers::ALT);

        // Active composition always routes to IME, including Space and Cmd/Ctrl.
        assert!(should_route_keydown_to_ime(true, none, 49));
        assert!(should_route_keydown_to_ime(true, meta, 0));
        assert!(should_route_keydown_to_ime(true, ctrl, 0));

        // Outside composition, Cmd/Ctrl shortcuts and plain/Shift Space bypass interpretKeyEvents:.
        assert!(!should_route_keydown_to_ime(false, meta, 1));
        assert!(!should_route_keydown_to_ime(false, ctrl, 40));
        assert!(!should_route_keydown_to_ime(
            false,
            KeyModifiers::from_bits(KeyModifiers::META | KeyModifiers::ALT),
            49
        ));
        assert!(!should_route_keydown_to_ime(
            false,
            KeyModifiers::from_bits(KeyModifiers::CTRL | KeyModifiers::ALT),
            49
        ));
        assert!(!should_route_keydown_to_ime(false, none, 49));
        assert!(!should_route_keydown_to_ime(false, shift, 49));

        // Option+Space routes to IME (NBSP \u{a0}), as do regular keys (including Shift/Alt letters).
        assert!(should_route_keydown_to_ime(false, alt, 49));
        assert!(should_route_keydown_to_ime(false, none, 0));
        assert!(should_route_keydown_to_ime(false, shift, 0));
        assert!(should_route_keydown_to_ime(false, alt, 0));
    }

    #[test]
    fn cv_time_period_ns_validates_indefinite_and_120hz() {
        assert_eq!(
            cv_time_period_ns(CVTime {
                time_value: 1,
                time_scale: 120,
                flags: 0,
            }),
            Some(8_333_333)
        );
        assert_eq!(
            cv_time_period_ns(CVTime {
                time_value: 1001,
                time_scale: 60_000,
                flags: 0,
            }),
            Some(16_683_333)
        );
        for bad in [
            CVTime {
                time_value: 1,
                time_scale: 120,
                flags: K_CVTIME_IS_INDEFINITE,
            },
            CVTime {
                time_value: 0,
                time_scale: 120,
                flags: 0,
            },
            CVTime {
                time_value: 1,
                time_scale: 0,
                flags: 0,
            },
            CVTime {
                time_value: -1,
                time_scale: 120,
                flags: 0,
            },
            CVTime {
                time_value: 1,
                time_scale: -120,
                flags: 0,
            },
        ] {
            assert_eq!(cv_time_period_ns(bad), None);
        }
    }

    #[test]
    fn parse_mac_hotkey_maps_modifiers_and_verified_keycodes() {
        assert_eq!(
            parse_mac_hotkey("Cmd+Shift+K"),
            Some((CMD_KEY | SHIFT_KEY, 0x28))
        );
        assert_eq!(parse_mac_hotkey("Ctrl+F5"), Some((CONTROL_KEY, 0x60)));
        assert_eq!(parse_mac_hotkey("Alt+0"), Some((OPTION_KEY, 0x1D)));
        assert_eq!(parse_mac_hotkey("Alt+1"), Some((OPTION_KEY, 0x12)));
        assert_eq!(parse_mac_hotkey("Alt+5"), Some((OPTION_KEY, 0x17)));
        assert_eq!(parse_mac_hotkey("Alt+6"), Some((OPTION_KEY, 0x16)));
        assert_eq!(parse_mac_hotkey("Alt+9"), Some((OPTION_KEY, 0x19)));
        assert_eq!(parse_mac_hotkey("Cmd+Escape"), Some((CMD_KEY, 0x35)));
        assert_eq!(parse_mac_hotkey(""), None);
        assert_eq!(parse_mac_hotkey("K"), None);
        assert_eq!(parse_mac_hotkey("Cmd+Unknown"), None);
    }

    #[test]
    fn unbundled_notification_guard_rejects_without_app_bundle() {
        assert!(!is_valid_notification_bundle(None, None));
        assert!(!is_valid_notification_bundle(Some(""), Some("app")));
        assert!(!is_valid_notification_bundle(Some("   "), Some("app")));
        assert!(!is_valid_notification_bundle(
            Some("com.forma.test"),
            Some("xctest")
        ));
        assert!(!is_valid_notification_bundle(Some("com.forma.test"), None));
        assert!(is_valid_notification_bundle(
            Some("com.forma.app"),
            Some("app")
        ));
        assert!(is_valid_notification_bundle(
            Some("com.forma.app"),
            Some("APP")
        ));
    }

    #[test]
    fn static_notif_auth_block_has_valid_global_layout_and_invokes_safely() {
        let block = static_notif_auth_block();
        let block2 = static_notif_auth_block();
        assert!(
            std::ptr::eq(block, block2),
            "global block must be singleton"
        );
        assert!(!block.isa.is_null(), "block isa must be non-null");
        assert_eq!(block.flags, BLOCK_IS_GLOBAL);
        assert_eq!(block.reserved, 0);
        // SAFETY: descriptor points to static `NOTIF_AUTH_BLOCK_DESCRIPTOR`.
        let size = unsafe { (*block.descriptor).size };
        assert_eq!(size, core::mem::size_of::<ObjCGlobalBlock>());
        // SAFETY: invoke points to `record_notification_auth_completion` matching `(block, BOOL, NSError*)`.
        unsafe {
            (block.invoke)(block, objc2::runtime::Bool::NO, std::ptr::null_mut());
        }
    }

    #[test]
    fn read_non_negative_i64_pair_rejects_negative_sentinels_and_zero() {
        let write_i64 = |words: &mut [u32; TASK_VM_INFO_REV7_WORDS], idx: usize, val: i64| {
            let bits = u64::from_ne_bytes(val.to_ne_bytes());
            let (first, second) = if cfg!(target_endian = "little") {
                (bits as u32, (bits >> 32) as u32)
            } else {
                ((bits >> 32) as u32, bits as u32)
            };
            words[idx] = first;
            words[idx + 1] = second;
        };

        let mut words = [0u32; TASK_VM_INFO_REV7_WORDS];
        let count = TASK_VM_INFO_REV7_WORDS as u32;
        let idx = TASK_VM_INFO_LEDGER_FOOTPRINT_PEAK_WORD;

        write_i64(&mut words, idx, -1);
        assert_eq!(read_non_negative_i64_pair(&words, count, idx), None);

        write_i64(&mut words, idx, i64::MIN);
        assert_eq!(read_non_negative_i64_pair(&words, count, idx), None);

        write_i64(&mut words, idx, 0);
        assert_eq!(read_non_negative_i64_pair(&words, count, idx), None);

        write_i64(&mut words, idx, 4_096);
        assert_eq!(read_non_negative_i64_pair(&words, count, idx), Some(4_096));

        write_i64(&mut words, idx, i64::MAX);
        assert_eq!(
            read_non_negative_i64_pair(&words, count, idx),
            Some(i64::MAX as u64)
        );
    }
}
