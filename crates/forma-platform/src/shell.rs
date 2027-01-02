//! Unified desktop/OS shell integration trait, specs, and sound RAII handles (`SPEC-V4-04-R5`).
//!
//! Safety and ownership model:
//! - Zero `unsafe` code.
//! - [`TrayHandle`] and [`GlobalHotkeyHandle`] store **no** raw pointers and **no** `!Send` OS
//!   objects. Explicit teardown runs through [`OsShell::remove_tray`] and
//!   [`OsShell::unregister_global_hotkey`], returning real [`Result<(), FormaError>`].
//! - Dropping a handle from any thread without explicit removal queues its `u64` ID onto the
//!   owning surface's `Arc<Mutex<Vec<u64>>>`, drained safely on the owner thread.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use forma_kernel::{FormaError, Rect, WindowChromeSpec};
use forma_runtime::{WindowId, capability_denied};

/// Maximum UTF-8 byte length for a notification title.
pub const MAX_NOTIFICATION_TITLE_BYTES: usize = 256;
/// Maximum UTF-8 byte length for a notification body.
pub const MAX_NOTIFICATION_BODY_BYTES: usize = 4096;
/// Maximum UTF-8 byte length for a global hotkey shortcut string.
pub const MAX_GLOBAL_HOTKEY_BYTES: usize = 64;
/// Maximum allowed extension filter entries in a save dialog.
pub const MAX_SAVE_DIALOG_EXTENSIONS: usize = 64;
/// Maximum UTF-8 byte length for a deep-link URI delivered via [`OsShell::dispatch_deep_link`].
pub const MAX_DEEP_LINK_URI_BYTES: usize = 2048;
/// Maximum queued [`ShellEvent`] entries retained per surface (drop-oldest FIFO).
pub const MAX_SHELL_EVENT_QUEUE: usize = 256;

/// Schemes blocked regardless of host platform due to script/payload execution risk.
const BLOCKED_DEEP_LINK_SCHEMES: &[&str] = &["javascript", "vbscript", "data"];

fn invalid(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

/// System tray context menu entry specification (`SPEC-V6-04-R1`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrayMenuItem {
    /// Stable caller-assigned menu item identifier echoed in [`ShellEvent::MenuItemTriggered`].
    pub id: u64,
    /// Display label (ignored when `separator` is `true`).
    pub label: String,
    /// Whether the menu item is interactive.
    pub enabled: bool,
    /// Whether this entry renders as a visual separator line.
    pub separator: bool,
    /// Optional keyboard shortcut descriptor (e.g. `"Cmd+Q"`).
    pub shortcut: Option<String>,
}

/// System tray item creation specification (`SPEC-V4-04-R5`, `SPEC-V6-04-R1`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TraySpec {
    /// Accessibility / tooltip label.
    pub tooltip: String,
    /// Optional short text title displayed in status bar (e.g. macOS menu bar).
    pub title: Option<String>,
    /// Optional encoded image bytes (PNG/TIFF/etc.) decoded into a native tray icon.
    pub icon: Option<Vec<u8>>,
    /// Ordered context menu entries attached to the tray item.
    pub menu: Vec<TrayMenuItem>,
}

/// OS shell callback event emitted by tray icons, menus, global hotkeys, or deep links (`SPEC-V6-04-R1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellEvent {
    /// Primary activation/click on a system tray item.
    TrayActivated {
        /// Identifier matching [`TrayHandle::id`].
        tray_id: u64,
    },
    /// User triggered an item from a tray item's context menu.
    MenuItemTriggered {
        /// Identifier matching [`TrayHandle::id`].
        tray_id: u64,
        /// Identifier matching [`TrayMenuItem::id`].
        item_id: u64,
    },
    /// System-wide global hotkey fired.
    GlobalHotkeyTriggered {
        /// Identifier matching [`GlobalHotkeyHandle::id`].
        hotkey_id: u64,
    },
    /// OS routed a deep-link URI to this application.
    DeepLinkOpened {
        /// Raw URI string delivered by the OS.
        uri: String,
    },
}

/// Validate and normalize an OS-delivered deep-link URI (`SPEC-V6-04-R6`).
///
/// Enforces:
/// - non-empty input within [`MAX_DEEP_LINK_URI_BYTES`];
/// - no Unicode whitespace, control characters, or bidi override/isolate controls;
/// - RFC 3986 scheme syntax (`[A-Za-z][A-Za-z0-9+.-]*:`) with non-empty scheme-specific part
///   (bare `scheme://`, `scheme://?q`, and `scheme://#f` are rejected while `https://...` Universal
///   Links, `file:///...` desktop URIs, opaque `scheme:value`, and custom app schemes are accepted);
/// - rejection of `javascript:`, `vbscript:`, and `data:` schemes.
///
/// The scheme prefix is lowercased per RFC 3986 §3.1; path, query, and fragment preserve case.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `uri` violates any rule above.
pub fn parse_deep_link_uri(uri: &str) -> Result<String, FormaError> {
    if uri.is_empty() || uri.trim().is_empty() {
        return Err(invalid("deep-link URI must not be empty"));
    }
    if uri.len() > MAX_DEEP_LINK_URI_BYTES {
        return Err(invalid(format!(
            "deep-link URI exceeds {MAX_DEEP_LINK_URI_BYTES} bytes"
        )));
    }
    if uri.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
    }) {
        return Err(invalid(
            "deep-link URI must not contain control, bidi, or whitespace characters",
        ));
    }
    let Some((scheme, rest)) = uri.split_once(':') else {
        return Err(invalid("deep-link URI must include a ':' scheme separator"));
    };
    let mut scheme_bytes = scheme.bytes();
    let Some(first) = scheme_bytes.next() else {
        return Err(invalid("deep-link URI scheme must not be empty"));
    };
    if !first.is_ascii_alphabetic()
        || !scheme_bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    {
        return Err(invalid("deep-link URI scheme violates RFC 3986 syntax"));
    }
    let lower_scheme = scheme.to_ascii_lowercase();
    if BLOCKED_DEEP_LINK_SCHEMES.contains(&lower_scheme.as_str()) {
        return Err(invalid(format!(
            "deep-link URI scheme `{lower_scheme}` is disallowed"
        )));
    }
    if rest.is_empty()
        || rest
            .strip_prefix("//")
            .is_some_and(|after| after.is_empty() || after.starts_with(['?', '#']))
    {
        return Err(invalid(
            "deep-link URI must include a non-empty scheme-specific part",
        ));
    }
    Ok(format!("{lower_scheme}:{rest}"))
}

/// Push a [`ShellEvent`] onto a bounded drop-oldest FIFO capped at [`MAX_SHELL_EVENT_QUEUE`].
pub(crate) fn push_shell_event_bounded(queue: &mut VecDeque<ShellEvent>, event: ShellEvent) {
    if queue.len() >= MAX_SHELL_EVENT_QUEUE {
        let overflow = queue.len() + 1 - MAX_SHELL_EVENT_QUEUE;
        queue.drain(..overflow);
    }
    queue.push_back(event);
}

/// Validate `uri` via [`parse_deep_link_uri`] and enqueue [`ShellEvent::DeepLinkOpened`].
pub(crate) fn enqueue_deep_link(
    queue: &mut VecDeque<ShellEvent>,
    uri: &str,
) -> Result<(), FormaError> {
    let normalized = parse_deep_link_uri(uri)?;
    push_shell_event_bounded(queue, ShellEvent::DeepLinkOpened { uri: normalized });
    Ok(())
}

/// Host callback bridge for mobile and HarmonyOS permission queries/requests (`SPEC-V6-04-R6`).
///
/// Implementations MUST report real OS authorization state and never fabricate
/// [`PermissionStatus::Granted`].
pub trait OsPermissionBridge: Send + Sync {
    /// Query current OS permission status for `kind`.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] when unsupported or unavailable.
    fn query_permission(&self, kind: PermissionKind) -> Result<PermissionStatus, FormaError>;

    /// Request an OS permission prompt for `kind`.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] when unsupported or unavailable.
    fn request_permission(&self, kind: PermissionKind) -> Result<PermissionStatus, FormaError>;
}

#[cfg_attr(
    not(any(
        target_os = "android",
        target_os = "ios",
        all(target_os = "linux", target_env = "ohos"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn query_permission_via_bridge(
    bridge: Option<&dyn OsPermissionBridge>,
    platform: &str,
    kind: PermissionKind,
) -> Result<PermissionStatus, FormaError> {
    let Some(bridge) = bridge else {
        return Err(capability_denied(
            "permissions",
            format!("{platform} permission bridge not attached"),
        ));
    };
    bridge.query_permission(kind)
}

#[cfg_attr(
    not(any(
        target_os = "android",
        target_os = "ios",
        all(target_os = "linux", target_env = "ohos"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn request_permission_via_bridge(
    bridge: Option<&dyn OsPermissionBridge>,
    platform: &str,
    kind: PermissionKind,
) -> Result<PermissionStatus, FormaError> {
    let Some(bridge) = bridge else {
        return Err(capability_denied(
            "permissions",
            format!("{platform} permission bridge not attached"),
        ));
    };
    bridge.request_permission(kind)
}

/// Owned handle for a live OS tray item.
///
/// Contains only a stable `u64` identifier and an optional `Arc<Mutex<Vec<u64>>>` deferred
/// removal queue — never a `!Send` OS object or raw pointer.
#[derive(Debug)]
pub struct TrayHandle {
    id: u64,
    removed: bool,
    pending_remove: Option<Arc<Mutex<Vec<u64>>>>,
}

impl TrayHandle {
    /// Construct a handle linked to `pending_remove` (for platform backends and unit tests).
    #[must_use]
    pub fn new(id: u64, pending_remove: Option<Arc<Mutex<Vec<u64>>>>) -> Self {
        Self {
            id,
            removed: false,
            pending_remove,
        }
    }

    /// Stable tray identifier within its owning surface.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// Mark explicitly removed after [`OsShell::remove_tray`] succeeds so `Drop` skips enqueue.
    pub fn mark_removed(&mut self) {
        self.removed = true;
        self.pending_remove = None;
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        if !self.removed
            && let Some(queue) = self.pending_remove.take()
            && let Ok(mut guard) = queue.lock()
        {
            guard.push(self.id);
        }
    }
}

/// Global hotkey registration specification (`SPEC-V4-04-R5`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GlobalHotkeySpec {
    /// Shortcut descriptor such as `"Ctrl+Alt+K"` or `"Cmd+Shift+P"`.
    pub shortcut: String,
}

impl GlobalHotkeySpec {
    /// Validate syntax, ASCII-only charset, length cap, and modifier+key structure.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `shortcut` is empty, non-ASCII, contains
    /// control chars, exceeds [`MAX_GLOBAL_HOTKEY_BYTES`], or lacks a modifier+key pair.
    pub fn validate(&self) -> Result<(), FormaError> {
        let s = self.shortcut.trim();
        if s.is_empty() {
            return Err(invalid("global hotkey shortcut must not be empty"));
        }
        if s.len() > MAX_GLOBAL_HOTKEY_BYTES {
            return Err(invalid(format!(
                "global hotkey shortcut exceeds {MAX_GLOBAL_HOTKEY_BYTES} bytes"
            )));
        }
        if !s.is_ascii() || s.chars().any(|c| c.is_control() || c == '\0') {
            return Err(invalid("global hotkey shortcut must be printable ASCII"));
        }
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
            return Err(invalid(
                "global hotkey shortcut must specify at least one modifier and key separated by '+'",
            ));
        }
        Ok(())
    }
}

/// Owned handle for a registered OS global hotkey.
///
/// Uses the same sound `u64` ID + `Arc<Mutex<Vec<u64>>>` deferred-cleanup pattern as [`TrayHandle`].
#[derive(Debug)]
pub struct GlobalHotkeyHandle {
    id: u64,
    shortcut: String,
    removed: bool,
    pending_remove: Option<Arc<Mutex<Vec<u64>>>>,
}

impl GlobalHotkeyHandle {
    /// Construct a handle linked to `pending_remove`.
    #[must_use]
    pub fn new(id: u64, shortcut: String, pending_remove: Option<Arc<Mutex<Vec<u64>>>>) -> Self {
        Self {
            id,
            shortcut,
            removed: false,
            pending_remove,
        }
    }

    /// Stable hotkey identifier within its owning surface.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// Registered shortcut descriptor.
    #[must_use]
    pub fn shortcut(&self) -> &str {
        &self.shortcut
    }

    /// Mark explicitly unregistered after [`OsShell::unregister_global_hotkey`] succeeds.
    pub fn mark_removed(&mut self) {
        self.removed = true;
        self.pending_remove = None;
    }
}

impl Drop for GlobalHotkeyHandle {
    fn drop(&mut self) {
        if !self.removed
            && let Some(queue) = self.pending_remove.take()
            && let Ok(mut guard) = queue.lock()
        {
            guard.push(self.id);
        }
    }
}

/// Native popup/panel semantic kind (`SPEC-V4-04-R5`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NativePopupKind {
    /// Context/dropdown menu popup.
    #[default]
    Menu,
    /// Anchored popover panel.
    Popover,
    /// Hover tooltip panel.
    Tooltip,
}

/// Native OS popup window creation specification (`SPEC-V4-04-R5`).
#[derive(Clone, Debug, PartialEq)]
pub struct NativePopupSpec {
    /// Popup semantic kind.
    pub kind: NativePopupKind,
    /// Anchor rectangle relative to the parent window (logical dp).
    pub anchor: Rect,
    /// Logical width in dp (must be `>= 1`).
    pub width: u32,
    /// Logical height in dp (must be `>= 1`).
    pub height: u32,
    /// Request an interactive pointer grab where supported.
    pub grab: bool,
}

/// Handle returned by [`OsShell::open_popup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NativePopupHandle {
    /// Created child window identifier.
    pub window: WindowId,
    /// Parent window identifier.
    pub parent: WindowId,
}

/// Native save-file dialog specification (`SPEC-V4-04-R5`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveFileDialogSpec {
    /// Dialog title text.
    pub title: String,
    /// Optional suggested file name.
    pub default_name: Option<String>,
    /// Optional initial directory path.
    pub default_dir: Option<String>,
    /// Allowed extension filters (without or with leading `.`).
    pub extensions: Vec<String>,
    /// Prompt before overwriting an existing file.
    pub overwrite_prompt: bool,
}

impl SaveFileDialogSpec {
    /// Validate title, control characters, NUL bytes, and extension count caps.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on empty title, control chars, NUL bytes,
    /// or more than [`MAX_SAVE_DIALOG_EXTENSIONS`] extensions.
    pub fn validate(&self) -> Result<(), FormaError> {
        if self.title.trim().is_empty() {
            return Err(invalid("save dialog title must not be empty"));
        }
        if self.title.chars().any(char::is_control) {
            return Err(invalid("save dialog title contains control characters"));
        }
        if let Some(name) = self.default_name.as_deref()
            && name.chars().any(char::is_control)
        {
            return Err(invalid(
                "save dialog default_name contains control characters",
            ));
        }
        if let Some(dir) = self.default_dir.as_deref()
            && dir.chars().any(char::is_control)
        {
            return Err(invalid(
                "save dialog default_dir contains control characters",
            ));
        }
        if self.extensions.len() > MAX_SAVE_DIALOG_EXTENSIONS {
            return Err(invalid(format!(
                "save dialog extensions exceed {MAX_SAVE_DIALOG_EXTENSIONS}"
            )));
        }
        for ext in &self.extensions {
            if ext.chars().any(char::is_control) || ext.contains('\0') {
                return Err(invalid("save dialog extension contains control characters"));
            }
        }
        Ok(())
    }
}

/// Native OS notification specification (`SPEC-V4-04-R5`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NotificationSpec {
    /// Optional stable identifier for deduplication/replacement.
    pub id: String,
    /// Notification title (required, `<= 256` bytes).
    pub title: String,
    /// Notification body text (`<= 4096` bytes).
    pub body: String,
    /// Optional subtitle text.
    pub subtitle: Option<String>,
    /// Suppress notification sound when supported.
    pub silent: bool,
}

impl NotificationSpec {
    /// Validate required title, byte limits, and control characters in `id`.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on invalid or oversized notification fields.
    pub fn validate(&self) -> Result<(), FormaError> {
        if self.id.chars().any(char::is_control) {
            return Err(invalid("notification id contains control characters"));
        }
        if self.title.trim().is_empty() {
            return Err(invalid("notification title must not be empty"));
        }
        if self.title.len() > MAX_NOTIFICATION_TITLE_BYTES {
            return Err(invalid(format!(
                "notification title exceeds {MAX_NOTIFICATION_TITLE_BYTES} bytes"
            )));
        }
        if self.title.chars().any(char::is_control) {
            return Err(invalid("notification title contains control characters"));
        }
        if self.body.len() > MAX_NOTIFICATION_BODY_BYTES {
            return Err(invalid(format!(
                "notification body exceeds {MAX_NOTIFICATION_BODY_BYTES} bytes"
            )));
        }
        if self.body.contains('\0') {
            return Err(invalid("notification body contains NUL byte"));
        }
        if let Some(sub) = self.subtitle.as_deref()
            && sub.contains('\0')
        {
            return Err(invalid("notification subtitle contains NUL byte"));
        }
        Ok(())
    }
}

/// System permission category queried via [`OsShell::query_permission`] / [`OsShell::request_permission`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PermissionKind {
    /// Desktop/OS notification delivery permission.
    Notifications,
    /// Microphone audio capture permission.
    Microphone,
    /// Camera video capture permission.
    Camera,
    /// Geolocation access permission.
    Location,
    /// User-selected filesystem access permission.
    FileAccess,
}

/// Reported OS permission authorization state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PermissionStatus {
    /// Permission granted by the user or OS.
    Granted,
    /// Permission explicitly denied.
    Denied,
    /// User has not yet been prompted.
    PromptRequired,
    /// Capability restricted by OS policy or sandbox.
    Restricted,
}

/// Unified desktop/OS shell integration trait (`SPEC-V4-04-R5`, `PC-05`, `PC-10`).
///
/// All methods default to [`FormaError::CapabilityDenied`] so unsupported backends and stubs
/// never fake `Ok(())`.
pub trait OsShell {
    /// Apply window chrome specification (decorations, transparent titlebar, drag regions,
    /// resize border, backdrop) to `window`.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `WINDOW_CHROME` is unsupported.
    fn apply_window_chrome(
        &mut self,
        _window: WindowId,
        _spec: &WindowChromeSpec,
    ) -> Result<(), FormaError> {
        Err(capability_denied(
            "window_chrome",
            "window chrome not supported on this platform",
        ))
    }

    /// Update live interactive client hit rects (logical dp) that must yield clicks instead of
    /// triggering OS window drag.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `WINDOW_CHROME` is unsupported.
    fn set_chrome_interactive_rects(
        &mut self,
        _window: WindowId,
        _rects: &[Rect],
    ) -> Result<(), FormaError> {
        Err(capability_denied(
            "window_chrome",
            "chrome interactive rects not supported on this platform",
        ))
    }

    /// Open a native popup/panel attached to `parent`.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `NATIVE_POPUP` is unsupported.
    fn open_popup(
        &mut self,
        _parent: WindowId,
        _spec: &NativePopupSpec,
    ) -> Result<NativePopupHandle, FormaError> {
        Err(capability_denied(
            "native_popup",
            "native popups not supported on this platform",
        ))
    }

    /// Create a native system tray item.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `SYSTEM_TRAY` is unsupported.
    fn create_tray(&mut self, _spec: &TraySpec) -> Result<TrayHandle, FormaError> {
        Err(capability_denied(
            "system_tray",
            "system tray not supported on this platform",
        ))
    }

    /// Explicitly remove a live tray item synchronously on the owner thread.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `SYSTEM_TRAY` is unsupported.
    fn remove_tray(&mut self, _handle: TrayHandle) -> Result<(), FormaError> {
        Err(capability_denied(
            "system_tray",
            "system tray not supported on this platform",
        ))
    }

    /// Register a system-wide global hotkey.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `GLOBAL_HOTKEY` is unsupported.
    fn register_global_hotkey(
        &mut self,
        _spec: &GlobalHotkeySpec,
    ) -> Result<GlobalHotkeyHandle, FormaError> {
        Err(capability_denied(
            "global_hotkey",
            "global hotkeys not supported on this platform",
        ))
    }

    /// Explicitly unregister a global hotkey synchronously on the owner thread.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `GLOBAL_HOTKEY` is unsupported.
    fn unregister_global_hotkey(&mut self, _handle: GlobalHotkeyHandle) -> Result<(), FormaError> {
        Err(capability_denied(
            "global_hotkey",
            "global hotkeys not supported on this platform",
        ))
    }

    /// Present a native save-file dialog (`authorized == false` returns `CapabilityDenied`).
    ///
    /// Returns `Ok(None)` when the user cancels.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] when unauthorized or `FILE_DIALOG` is unsupported.
    fn save_file_dialog(
        &mut self,
        _authorized: bool,
        _spec: &SaveFileDialogSpec,
    ) -> Result<Option<String>, FormaError> {
        Err(capability_denied(
            "file_dialog",
            "save file dialog not supported on this platform",
        ))
    }

    /// Send a native OS notification.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `NOTIFICATIONS` is unsupported.
    fn send_notification(&mut self, _spec: &NotificationSpec) -> Result<(), FormaError> {
        Err(capability_denied(
            "notifications",
            "OS notifications not supported on this platform",
        ))
    }

    /// Query current OS permission status.
    ///
    /// On platforms whose OS permission API delivers results via asynchronous callbacks (e.g.
    /// macOS `UNUserNotificationCenter`), this returns the cached status without blocking the
    /// main thread and is therefore eventually consistent (the first call may return
    /// [`PermissionStatus::PromptRequired`] until the OS callback completes).
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `PERMISSIONS` is unsupported.
    fn query_permission(&self, _kind: PermissionKind) -> Result<PermissionStatus, FormaError> {
        Err(capability_denied(
            "permissions",
            "permission query not supported on this platform",
        ))
    }

    /// Request an OS permission prompt.
    ///
    /// # Errors
    /// Returns [`FormaError::CapabilityDenied`] if `PERMISSIONS` is unsupported.
    fn request_permission(
        &mut self,
        _kind: PermissionKind,
    ) -> Result<PermissionStatus, FormaError> {
        Err(capability_denied(
            "permissions",
            "permission request not supported on this platform",
        ))
    }

    /// Begin an OS outbound cross-application drag session carrying `payload` from `window`
    /// (`SPEC-V5-06-R4`). Default returns [`FormaError::CapabilityDenied`].
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `payload` fails validation (empty, oversized,
    /// or interior NUL bytes), or [`FormaError::CapabilityDenied`] if outbound drag is
    /// unsupported or no active pointer gesture/window exists.
    fn start_drag(
        &mut self,
        _window: WindowId,
        _payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        Err(capability_denied(
            "drag_drop",
            "outbound drag-and-drop not supported on this platform",
        ))
    }

    /// Validate and enqueue an OS-delivered deep-link URI as [`ShellEvent::DeepLinkOpened`].
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `uri` fails [`parse_deep_link_uri`], or
    /// [`FormaError::CapabilityDenied`] if deep-link dispatch is unsupported on this platform.
    fn dispatch_deep_link(&mut self, uri: &str) -> Result<(), FormaError> {
        let _ = parse_deep_link_uri(uri)?;
        Err(capability_denied(
            "deep_link",
            "deep-link dispatch not supported on this platform",
        ))
    }

    /// Drain pending OS shell callback events (tray activation, menu triggers, hotkeys, deep links).
    fn drain_shell_events(&mut self) -> Vec<ShellEvent> {
        Vec::new()
    }
}

/// Shared test assertion verifying that every [`OsShell`] method on an unsupported surface
/// returns [`FormaError::CapabilityDenied`].
#[cfg(test)]
pub(crate) fn assert_all_os_shell_denied<S: OsShell + forma_runtime::Surface>(surface: &mut S) {
    use forma_runtime::PlatformCapabilities;

    let caps = surface.capabilities();
    let chrome = WindowChromeSpec::with_title("t");
    if !caps.contains(PlatformCapabilities::WINDOW_CHROME) {
        assert!(matches!(
            surface.apply_window_chrome(WindowId(1), &chrome),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.set_chrome_interactive_rects(WindowId(1), &[]),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
    if !caps.contains(PlatformCapabilities::NATIVE_POPUP) {
        assert!(matches!(
            surface.open_popup(
                WindowId(1),
                &NativePopupSpec {
                    kind: NativePopupKind::Menu,
                    anchor: Rect {
                        x: 0.0,
                        y: 0.0,
                        width: 10.0,
                        height: 10.0,
                    },
                    width: 100,
                    height: 80,
                    grab: false,
                },
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
    if !caps.contains(PlatformCapabilities::SYSTEM_TRAY) {
        assert!(matches!(
            surface.create_tray(&TraySpec::default()),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.remove_tray(TrayHandle::new(1, None)),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
    if !caps.contains(PlatformCapabilities::GLOBAL_HOTKEY) {
        assert!(matches!(
            surface.register_global_hotkey(&GlobalHotkeySpec {
                shortcut: "Ctrl+K".to_owned(),
            }),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.unregister_global_hotkey(GlobalHotkeyHandle::new(1, "Ctrl+K".to_owned(), None)),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
    if !caps.contains(PlatformCapabilities::FILE_DIALOG) {
        assert!(matches!(
            surface.save_file_dialog(
                true,
                &SaveFileDialogSpec {
                    title: "Save".to_owned(),
                    ..Default::default()
                },
            ),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
    if !caps.contains(PlatformCapabilities::NOTIFICATIONS) {
        assert!(matches!(
            surface.send_notification(&NotificationSpec {
                title: "Hi".to_owned(),
                body: "Body".to_owned(),
                ..Default::default()
            }),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
    if !caps.contains(PlatformCapabilities::PERMISSIONS) {
        assert!(matches!(
            surface.query_permission(PermissionKind::Notifications),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(matches!(
            surface.request_permission(PermissionKind::Notifications),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
    if !caps.contains(PlatformCapabilities::UDMF_DRAG_DROP) {
        let payload = forma_kernel::ClipboardPayload::from_plain_text("drag");
        assert!(matches!(
            surface.start_drag(WindowId(1), &payload),
            Err(FormaError::CapabilityDenied { .. })
        ));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn tray_and_hotkey_handle_drop_queues_id_cross_thread() {
        let tray_q = Arc::new(Mutex::new(Vec::new()));
        let hotkey_q = Arc::new(Mutex::new(Vec::new()));

        let tray = TrayHandle::new(42, Some(Arc::clone(&tray_q)));
        let removed_tray = TrayHandle::new(99, Some(Arc::clone(&tray_q)));
        let mut explicit_tray = removed_tray;
        explicit_tray.mark_removed();

        let hotkey =
            GlobalHotkeyHandle::new(7, "Ctrl+Alt+K".to_owned(), Some(Arc::clone(&hotkey_q)));
        let mut explicit_hotkey =
            GlobalHotkeyHandle::new(8, "Ctrl+Shift+P".to_owned(), Some(Arc::clone(&hotkey_q)));
        explicit_hotkey.mark_removed();

        let t = std::thread::spawn(move || {
            drop(tray);
            drop(explicit_tray);
            drop(hotkey);
            drop(explicit_hotkey);
        });
        t.join().unwrap();

        assert_eq!(*tray_q.lock().unwrap(), vec![42]);
        assert_eq!(*hotkey_q.lock().unwrap(), vec![7]);
    }

    #[test]
    fn save_dialog_notification_and_hotkey_validation_rejects_bad_inputs() {
        // Save dialog validation
        assert!(
            SaveFileDialogSpec {
                title: "Save File".to_owned(),
                default_name: Some("out.txt".to_owned()),
                extensions: vec!["txt".to_owned()],
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
        assert!(SaveFileDialogSpec::default().validate().is_err());
        assert!(
            SaveFileDialogSpec {
                title: "Bad\0Title".to_owned(),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            SaveFileDialogSpec {
                title: "TooMany".to_owned(),
                extensions: vec!["txt".to_owned(); MAX_SAVE_DIALOG_EXTENSIONS + 1],
                ..Default::default()
            }
            .validate()
            .is_err()
        );

        // Notification validation
        assert!(
            NotificationSpec {
                id: "n1".to_owned(),
                title: "Hello".to_owned(),
                body: "World".to_owned(),
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
        assert!(
            NotificationSpec {
                title: " ".to_owned(),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            NotificationSpec {
                id: "bad\nid".to_owned(),
                title: "Ok".to_owned(),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            NotificationSpec {
                title: "a".repeat(MAX_NOTIFICATION_TITLE_BYTES + 1),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            NotificationSpec {
                title: "Ok".to_owned(),
                body: "b".repeat(MAX_NOTIFICATION_BODY_BYTES + 1),
                ..Default::default()
            }
            .validate()
            .is_err()
        );

        // Global hotkey validation
        assert!(
            GlobalHotkeySpec {
                shortcut: "Ctrl+Alt+K".to_owned(),
            }
            .validate()
            .is_ok()
        );
        for bad in ["", "K", "Ctrl+", "+K", "Ctrl+ß", "Ctrl+\nK"] {
            assert!(
                GlobalHotkeySpec {
                    shortcut: bad.to_owned(),
                }
                .validate()
                .is_err(),
                "hotkey `{bad}` should fail validation"
            );
        }
        assert!(
            GlobalHotkeySpec {
                shortcut: format!("Ctrl+{}", "A".repeat(MAX_GLOBAL_HOTKEY_BYTES)),
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn os_shell_permission_query_honest_across_7_platforms() {
        use std::sync::Arc;

        struct FixedPermissionBridge(PermissionStatus);
        impl OsPermissionBridge for FixedPermissionBridge {
            fn query_permission(
                &self,
                _kind: PermissionKind,
            ) -> Result<PermissionStatus, FormaError> {
                Ok(self.0)
            }
            fn request_permission(
                &self,
                _kind: PermissionKind,
            ) -> Result<PermissionStatus, FormaError> {
                Ok(self.0)
            }
        }

        let all_kinds = [
            PermissionKind::Notifications,
            PermissionKind::Microphone,
            PermissionKind::Camera,
            PermissionKind::Location,
            PermissionKind::FileAccess,
        ];

        // 1. macOS (live surface when on main thread; otherwise contract checked in macos_main_thread).
        #[cfg(target_os = "macos")]
        if let Some(mtm) = crate::macos::MainThreadMarker::new() {
            let mut mac = crate::macos::MacSurface::new(mtm);
            for kind in all_kinds {
                assert!(!matches!(
                    mac.query_permission(kind),
                    Ok(PermissionStatus::Granted)
                ));
                assert!(!matches!(
                    mac.request_permission(kind),
                    Ok(PermissionStatus::Granted)
                ));
            }
        }

        // 2. Win32 (real surface on Windows, honest stub elsewhere).
        #[cfg(not(windows))]
        {
            let mut win = crate::win32::Win32Surface;
            for kind in all_kinds {
                assert!(matches!(
                    win.query_permission(kind),
                    Err(FormaError::CapabilityDenied { .. })
                ));
                assert!(matches!(
                    win.request_permission(kind),
                    Err(FormaError::CapabilityDenied { .. })
                ));
            }
        }
        #[cfg(windows)]
        {
            let mut win = crate::win32::Win32Surface::default();
            for kind in all_kinds {
                assert!(matches!(
                    win.query_permission(kind),
                    Err(FormaError::CapabilityDenied { .. })
                ));
                assert!(matches!(
                    win.request_permission(kind),
                    Err(FormaError::CapabilityDenied { .. })
                ));
            }
        }

        // 3. Linux (WaylandWindowSurface + LinuxSurface).
        let mut wayland = crate::linux::WaylandWindowSurface::new();
        let mut linux_gtk = crate::linux::LinuxSurface::new();
        for kind in all_kinds {
            assert!(matches!(
                wayland.query_permission(kind),
                Err(FormaError::CapabilityDenied { .. })
            ));
            assert!(matches!(
                wayland.request_permission(kind),
                Err(FormaError::CapabilityDenied { .. })
            ));
            assert!(matches!(
                linux_gtk.query_permission(kind),
                Err(FormaError::CapabilityDenied { .. })
            ));
            assert!(matches!(
                linux_gtk.request_permission(kind),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }

        // 4. Android: detached => CapabilityDenied; attached => delegates without fake Granted.
        let mut android = crate::android::AndroidSurface::new();
        for kind in all_kinds {
            assert!(matches!(
                android.query_permission(kind),
                Err(FormaError::CapabilityDenied { .. })
            ));
            assert!(matches!(
                android.request_permission(kind),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
        android.set_permission_bridge(Some(Arc::new(FixedPermissionBridge(
            PermissionStatus::PromptRequired,
        ))));
        assert_eq!(
            android.query_permission(PermissionKind::Notifications),
            Ok(PermissionStatus::PromptRequired)
        );
        android.set_permission_bridge(Some(Arc::new(FixedPermissionBridge(
            PermissionStatus::Denied,
        ))));
        assert_eq!(
            android.request_permission(PermissionKind::Camera),
            Ok(PermissionStatus::Denied)
        );
        android.set_permission_bridge(None);
        assert!(matches!(
            android.query_permission(PermissionKind::Camera),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // 5. iOS: detached => CapabilityDenied; attached => delegates honestly.
        let mut ios = crate::ios::IosSurface::new();
        for kind in all_kinds {
            assert!(matches!(
                ios.query_permission(kind),
                Err(FormaError::CapabilityDenied { .. })
            ));
            assert!(matches!(
                ios.request_permission(kind),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
        ios.set_permission_bridge(Some(Arc::new(FixedPermissionBridge(
            PermissionStatus::Restricted,
        ))));
        assert_eq!(
            ios.query_permission(PermissionKind::Location),
            Ok(PermissionStatus::Restricted)
        );
        ios.set_permission_bridge(None);
        assert!(matches!(
            ios.request_permission(PermissionKind::Location),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // 6. HarmonyOS-PC & 7. HarmonyOS-Mobile: both form factors honest + bridge-delegated.
        for form_factor in [
            crate::harmonyos::HarmonyFormFactor::Pc2In1,
            crate::harmonyos::HarmonyFormFactor::Mobile,
        ] {
            let mut ohos = crate::harmonyos::HarmonyosSurface::with_form_factor(form_factor);
            for kind in all_kinds {
                assert!(matches!(
                    ohos.query_permission(kind),
                    Err(FormaError::CapabilityDenied { .. })
                ));
                assert!(matches!(
                    ohos.request_permission(kind),
                    Err(FormaError::CapabilityDenied { .. })
                ));
            }
            ohos.set_permission_bridge(Some(Arc::new(FixedPermissionBridge(
                PermissionStatus::Denied,
            ))));
            assert_eq!(
                ohos.query_permission(PermissionKind::Microphone),
                Ok(PermissionStatus::Denied)
            );
            ohos.set_permission_bridge(Some(Arc::new(FixedPermissionBridge(
                PermissionStatus::Granted,
            ))));
            assert_eq!(
                ohos.request_permission(PermissionKind::FileAccess),
                Ok(PermissionStatus::Granted)
            );
            ohos.set_permission_bridge(None);
            assert!(matches!(
                ohos.query_permission(PermissionKind::FileAccess),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
    }

    #[test]
    fn os_shell_deeplink_dispatch_parses_uri_scheme() {
        // Valid URIs (custom scheme normalized to lowercase, Universal Link, opaque, file URI).
        assert_eq!(
            parse_deep_link_uri("FORMA://open/item?id=42#top").unwrap(),
            "forma://open/item?id=42#top"
        );
        assert_eq!(
            parse_deep_link_uri("https://example.com/settings?tab=theme").unwrap(),
            "https://example.com/settings?tab=theme"
        );
        assert_eq!(
            parse_deep_link_uri("my.app+v1-beta:route").unwrap(),
            "my.app+v1-beta:route"
        );
        assert_eq!(
            parse_deep_link_uri("file:///tmp/demo.txt").unwrap(),
            "file:///tmp/demo.txt"
        );
        assert_eq!(
            parse_deep_link_uri("forma://host:8080/path").unwrap(),
            "forma://host:8080/path"
        );
        assert_eq!(
            parse_deep_link_uri("FORMA://open/路径/文件?k=值").unwrap(),
            "forma://open/路径/文件?k=值"
        );
        let prefix = "forma://a/";
        let exact_limit = format!(
            "{prefix}{}",
            "x".repeat(MAX_DEEP_LINK_URI_BYTES - prefix.len())
        );
        assert_eq!(exact_limit.len(), MAX_DEEP_LINK_URI_BYTES);
        assert_eq!(parse_deep_link_uri(&exact_limit).unwrap(), exact_limit);

        // Invalid URIs (empty, missing scheme, bad RFC 3986 scheme, script schemes, control/bidi/whitespace, empty authority, overlong).
        let overlong = format!("{exact_limit}x");
        assert_eq!(overlong.len(), MAX_DEEP_LINK_URI_BYTES + 1);
        for bad in [
            "",
            "   ",
            "noscheme",
            "://empty-scheme",
            "1abc://leading-digit",
            "bad_scheme://underscore",
            "forma://",
            "forma://?q=1",
            "forma://#f",
            "forma:",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "vbscript:msgbox(1)",
            "data:text/html,<script>",
            "forma://bad\nnewline",
            "forma://bad\rreturn",
            "forma://bad\0nul",
            "forma://bad space",
            "forma://bad\ttab",
            "forma://bad\u{00A0}nbsp",
            "forma://bad\u{202E}rlo",
            "forma://bad\u{2066}lri",
            overlong.as_str(),
        ] {
            assert!(
                matches!(
                    parse_deep_link_uri(bad),
                    Err(FormaError::InvalidOperation { .. })
                ),
                "URI `{bad}` must be rejected"
            );
        }

        // Dispatch across surfaces into bounded `drain_shell_events()` FIFO.
        let mut wayland = crate::linux::WaylandWindowSurface::new();
        assert!(matches!(
            wayland.dispatch_deep_link("forma://bad\0nul"),
            Err(FormaError::InvalidOperation { .. })
        ));
        wayland.dispatch_deep_link("FORMA://docs/home").unwrap();
        assert_eq!(
            wayland.drain_shell_events(),
            vec![ShellEvent::DeepLinkOpened {
                uri: "forma://docs/home".to_owned(),
            }]
        );
        assert!(wayland.drain_shell_events().is_empty());

        let mut android = crate::android::AndroidSurface::new();
        let mut ios = crate::ios::IosSurface::new();
        let mut ohos_pc = crate::harmonyos::HarmonyosSurface::with_form_factor(
            crate::harmonyos::HarmonyFormFactor::Pc2In1,
        );
        let mut ohos_mobile = crate::harmonyos::HarmonyosSurface::with_form_factor(
            crate::harmonyos::HarmonyFormFactor::Mobile,
        );
        for surface in [
            &mut android as &mut dyn OsShell,
            &mut ios as &mut dyn OsShell,
            &mut ohos_pc as &mut dyn OsShell,
            &mut ohos_mobile as &mut dyn OsShell,
        ] {
            assert!(matches!(
                surface.dispatch_deep_link(""),
                Err(FormaError::InvalidOperation { .. })
            ));
            surface
                .dispatch_deep_link("forma://shell/route?k=v")
                .unwrap();
            assert_eq!(
                surface.drain_shell_events(),
                vec![ShellEvent::DeepLinkOpened {
                    uri: "forma://shell/route?k=v".to_owned(),
                }]
            );
        }

        // Verify bounded FIFO eviction at `MAX_SHELL_EVENT_QUEUE`.
        for i in 0..(MAX_SHELL_EVENT_QUEUE + 5) {
            android
                .dispatch_deep_link(&format!("forma://ev/{i}"))
                .unwrap();
        }
        let drained = android.drain_shell_events();
        assert_eq!(drained.len(), MAX_SHELL_EVENT_QUEUE);
        assert_eq!(
            drained.first(),
            Some(&ShellEvent::DeepLinkOpened {
                uri: "forma://ev/5".to_owned(),
            })
        );
        assert_eq!(
            drained.last(),
            Some(&ShellEvent::DeepLinkOpened {
                uri: format!("forma://ev/{}", MAX_SHELL_EVENT_QUEUE + 4),
            })
        );

        // Stub/unsupported surfaces still reject invalid URIs with InvalidOperation and valid URIs honestly.
        #[cfg(not(windows))]
        {
            let mut win = crate::win32::Win32Surface;
            assert!(matches!(
                win.dispatch_deep_link("invalid"),
                Err(FormaError::InvalidOperation { .. })
            ));
            assert!(matches!(
                win.dispatch_deep_link("forma://ok"),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
        #[cfg(not(all(target_os = "linux", any(feature = "gtk", feature = "gtk-ffi"))))]
        {
            let mut linux = crate::linux::LinuxSurface::new();
            assert!(matches!(
                linux.dispatch_deep_link("invalid"),
                Err(FormaError::InvalidOperation { .. })
            ));
            assert!(matches!(
                linux.dispatch_deep_link("forma://ok"),
                Err(FormaError::CapabilityDenied { .. })
            ));
        }
    }
}
