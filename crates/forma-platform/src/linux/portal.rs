//! Pure-Rust XDG Desktop Portal D-Bus 1.0 client (`SPEC-V4-04-R5`, `PC-05`, `PC-10`).
//!
//! Shares [`crate::linux::dbus_wire`] with `atspi_dbus.rs` (`ADR-017`) and reuses
//! [`crate::common::clipboard_codec`] for `file://` URI decoding.
//!
//! Compiled strictly under `#[cfg(any(all(target_os = "linux", not(target_env = "ohos"), feature = "linux-portal"), test))]`
//! so `wasm32` and `ohos` targets incur zero bytes.

use std::sync::atomic::{AtomicU64, Ordering};

use forma_kernel::{FileDialogRequest, FormaError};
#[cfg(not(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal"
)))]
use forma_runtime::capability_denied;

use crate::common::clipboard_codec::{file_uri_to_local_path, parse_uri_list_paths};
use crate::linux::dbus_wire::{
    DbusMessage, DbusMessageType, DbusValue, is_valid_object_path, parse_dbus_unix_path_for,
};
use crate::shell::{NotificationSpec, SaveFileDialogSpec};

/// Extension tag reported in `FormaError::CapabilityDenied`.
pub const PORTAL_EXT: &str = "shell.linux.portal";

/// XDG Desktop Portal well-known bus name.
pub const PORTAL_BUS_NAME: &str = "org.freedesktop.portal.Desktop";
/// XDG Desktop Portal desktop object path.
pub const PORTAL_OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";
/// FileChooser interface name.
pub const IFACE_FILE_CHOOSER: &str = "org.freedesktop.portal.FileChooser";
/// Request signal interface name.
pub const IFACE_REQUEST: &str = "org.freedesktop.portal.Request";
/// Notification interface name.
pub const IFACE_NOTIFICATION: &str = "org.freedesktop.portal.Notification";
/// Settings interface name.
pub const IFACE_SETTINGS: &str = "org.freedesktop.portal.Settings";
/// GlobalShortcuts portal interface name (`SPEC-V5-05-R2`).
pub const IFACE_GLOBAL_SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";
/// Portal Session interface name (`SPEC-V5-05-R2`).
pub const IFACE_SESSION: &str = "org.freedesktop.portal.Session";
/// XDG appearance settings namespace (`SPEC-V4-05-R1`).
pub const APPEARANCE_NAMESPACE: &str = "org.freedesktop.appearance";
/// XDG color-scheme key (`0` = no preference, `1` = dark, `2` = light).
pub const KEY_COLOR_SCHEME: &str = "color-scheme";
/// XDG contrast key (`0` = standard, `1` = high contrast).
pub const KEY_CONTRAST: &str = "contrast";
/// XDG reduced-motion key (`0` = no preference, `1` = reduce).
pub const KEY_REDUCED_MOTION: &str = "reduced-motion";
/// Maximum nested `DbusValue::Variant` depth unwrapped by appearance decoders (well below `MAX_DBUS_DEPTH = 32`).
const MAX_APPEARANCE_VARIANT_DEPTH: usize = 4;
/// D-Bus daemon bus name / path / interface.
const DBUS_BUS_NAME: &str = "org.freedesktop.DBus";
const DBUS_OBJECT_PATH: &str = "/org/freedesktop/DBus";

/// Portal `Request::Response` timeout (`30s`).
#[cfg_attr(
    not(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    )),
    allow(dead_code)
)]
const PORTAL_RESPONSE_TIMEOUT_SECS: u64 = 30;

static HANDLE_SEQ: AtomicU64 = AtomicU64::new(1);

fn invalid_op(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

/// Generate a unique XDG Portal `handle_token` (`[A-Za-z0-9_]+`).
#[must_use]
pub fn next_handle_token() -> String {
    let seq = HANDLE_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("formaui_{}_{}", std::process::id(), seq)
}

/// Sanitize a D-Bus `unique_name` (`:1.42` -> `1_42`) and build the expected
/// `/org/freedesktop/portal/desktop/request/<sender>/<handle_token>` path.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `unique_name` or `handle_token` is invalid.
pub fn expected_request_path(unique_name: &str, handle_token: &str) -> Result<String, FormaError> {
    let trimmed = unique_name.strip_prefix(':').unwrap_or(unique_name);
    if trimmed.is_empty() {
        return Err(invalid_op("portal unique_name must not be empty"));
    }
    let sanitized: String = trimmed
        .chars()
        .map(|c| if c == '.' { '_' } else { c })
        .collect();
    if !sanitized
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(invalid_op("portal unique_name contains invalid characters"));
    }
    if handle_token.is_empty()
        || !handle_token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(invalid_op(
            "portal handle_token must be non-empty [A-Za-z0-9_]",
        ));
    }
    let path = format!("/org/freedesktop/portal/desktop/request/{sanitized}/{handle_token}");
    if !is_valid_object_path(&path) {
        return Err(invalid_op("constructed portal request path is invalid"));
    }
    Ok(path)
}

fn match_rule_for_request_response(request_path: &str) -> String {
    format!("type='signal',interface='{IFACE_REQUEST}',path='{request_path}',member='Response'")
}

/// Build `org.freedesktop.DBus.AddMatch` subscribing to `Request::Response` for `request_path`.
#[must_use]
pub fn build_add_match_request_response(serial: u32, request_path: &str) -> DbusMessage {
    DbusMessage::method_call(
        serial,
        Some(DBUS_BUS_NAME.to_owned()),
        DBUS_OBJECT_PATH,
        Some(DBUS_BUS_NAME.to_owned()),
        "AddMatch",
        "s",
        vec![DbusValue::String(match_rule_for_request_response(
            request_path,
        ))],
    )
}

/// Build `org.freedesktop.DBus.RemoveMatch` unsubscribing from `Request::Response`.
#[must_use]
pub fn build_remove_match_request_response(serial: u32, request_path: &str) -> DbusMessage {
    DbusMessage::method_call(
        serial,
        Some(DBUS_BUS_NAME.to_owned()),
        DBUS_OBJECT_PATH,
        Some(DBUS_BUS_NAME.to_owned()),
        "RemoveMatch",
        "s",
        vec![DbusValue::String(match_rule_for_request_response(
            request_path,
        ))],
    )
}

fn dict_entry_sv(key: &str, value: DbusValue) -> DbusValue {
    DbusValue::DictEntry(
        Box::new(DbusValue::String(key.to_owned())),
        Box::new(DbusValue::Variant(Box::new(value))),
    )
}

/// Build `org.freedesktop.portal.FileChooser.OpenFile` call with `handle_token` and filters.
#[must_use]
pub fn build_open_file_call(
    serial: u32,
    req: &FileDialogRequest,
    handle_token: &str,
) -> DbusMessage {
    let mut options = vec![
        dict_entry_sv("handle_token", DbusValue::String(handle_token.to_owned())),
        dict_entry_sv("multiple", DbusValue::Bool(req.allow_multiple)),
    ];
    if !req.extensions.is_empty() {
        let patterns: Vec<DbusValue> = req
            .extensions
            .iter()
            .map(|ext| ext.trim_start_matches('.'))
            .filter(|ext| !ext.is_empty())
            .map(|ext| {
                DbusValue::Struct(vec![
                    DbusValue::Uint32(0),
                    DbusValue::String(format!("*.{ext}")),
                ])
            })
            .collect();
        if !patterns.is_empty() {
            let filter_entry = DbusValue::Struct(vec![
                DbusValue::String("Allowed Files".to_owned()),
                DbusValue::Array {
                    elem_sig: "(us)".to_owned(),
                    items: patterns,
                },
            ]);
            options.push(dict_entry_sv(
                "filters",
                DbusValue::Array {
                    elem_sig: "(sa(us))".to_owned(),
                    items: vec![filter_entry],
                },
            ));
        }
    }
    DbusMessage::method_call(
        serial,
        Some(PORTAL_BUS_NAME.to_owned()),
        PORTAL_OBJECT_PATH,
        Some(IFACE_FILE_CHOOSER.to_owned()),
        "OpenFile",
        "ssa{sv}",
        vec![
            DbusValue::String(String::new()),
            DbusValue::String(req.title.clone()),
            DbusValue::Array {
                elem_sig: "{sv}".to_owned(),
                items: options,
            },
        ],
    )
}

/// Build `org.freedesktop.portal.FileChooser.SaveFile` call with `handle_token`, `current_name`,
/// and `current_folder` options.
#[must_use]
pub fn build_save_file_call(
    serial: u32,
    spec: &SaveFileDialogSpec,
    handle_token: &str,
) -> DbusMessage {
    let mut options = vec![dict_entry_sv(
        "handle_token",
        DbusValue::String(handle_token.to_owned()),
    )];
    if let Some(name) = spec.default_name.as_deref()
        && !name.is_empty()
    {
        options.push(dict_entry_sv(
            "current_name",
            DbusValue::String(name.to_owned()),
        ));
    }
    if let Some(dir) = spec.default_dir.as_deref()
        && !dir.is_empty()
    {
        let mut bytes = dir.as_bytes().to_vec();
        if !bytes.ends_with(&[0]) {
            bytes.push(0);
        }
        options.push(dict_entry_sv(
            "current_folder",
            DbusValue::Array {
                elem_sig: "y".to_owned(),
                items: bytes.into_iter().map(DbusValue::Byte).collect(),
            },
        ));
    }
    DbusMessage::method_call(
        serial,
        Some(PORTAL_BUS_NAME.to_owned()),
        PORTAL_OBJECT_PATH,
        Some(IFACE_FILE_CHOOSER.to_owned()),
        "SaveFile",
        "ssa{sv}",
        vec![
            DbusValue::String(String::new()),
            DbusValue::String(spec.title.clone()),
            DbusValue::Array {
                elem_sig: "{sv}".to_owned(),
                items: options,
            },
        ],
    )
}

/// Build `org.freedesktop.portal.Notification.AddNotification` call.
#[must_use]
pub fn build_add_notification_call(serial: u32, spec: &NotificationSpec) -> DbusMessage {
    let id = if spec.id.is_empty() {
        format!("formaui-notif-{serial}")
    } else {
        spec.id.clone()
    };
    let mut payload = vec![
        dict_entry_sv("title", DbusValue::String(spec.title.clone())),
        dict_entry_sv("body", DbusValue::String(spec.body.clone())),
    ];
    if spec.silent {
        payload.push(dict_entry_sv(
            "priority",
            DbusValue::String("low".to_owned()),
        ));
    }
    DbusMessage::method_call(
        serial,
        Some(PORTAL_BUS_NAME.to_owned()),
        PORTAL_OBJECT_PATH,
        Some(IFACE_NOTIFICATION.to_owned()),
        "AddNotification",
        "sa{sv}",
        vec![
            DbusValue::String(id),
            DbusValue::Array {
                elem_sig: "{sv}".to_owned(),
                items: payload,
            },
        ],
    )
}

/// Build `org.freedesktop.portal.Settings.Read` call.
#[must_use]
pub fn build_settings_read_call(serial: u32, namespace: &str, key: &str) -> DbusMessage {
    DbusMessage::method_call(
        serial,
        Some(PORTAL_BUS_NAME.to_owned()),
        PORTAL_OBJECT_PATH,
        Some(IFACE_SETTINGS.to_owned()),
        "Read",
        "ss",
        vec![
            DbusValue::String(namespace.to_owned()),
            DbusValue::String(key.to_owned()),
        ],
    )
}

/// Appearance preference update decoded from `org.freedesktop.portal.Settings` (`SPEC-V4-05-R1`, `SPEC-V6-04-R4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalAppearanceEvent {
    /// OS light/dark preference changed.
    ColorScheme(forma_kernel::ColorScheme),
    /// OS high-contrast preference changed.
    Contrast(forma_kernel::ContrastMode),
    /// OS reduced-motion preference changed (`SPEC-V6-04-R4`).
    ReducedMotion(bool),
}

fn unwrap_variant_bounded(mut val: &DbusValue) -> Option<&DbusValue> {
    let mut depth = 0usize;
    while let DbusValue::Variant(inner) = val {
        if depth >= MAX_APPEARANCE_VARIANT_DEPTH {
            return None;
        }
        val = inner.as_ref();
        depth += 1;
    }
    Some(val)
}

/// Decode `org.freedesktop.appearance` `color-scheme` (`1` = Dark, `2` = Light, `0`/other = `None`).
#[must_use]
pub fn decode_color_scheme_setting(val: &DbusValue) -> Option<forma_kernel::ColorScheme> {
    match unwrap_variant_bounded(val)? {
        DbusValue::Uint32(1) => Some(forma_kernel::ColorScheme::Dark),
        DbusValue::Uint32(2) => Some(forma_kernel::ColorScheme::Light),
        _ => None,
    }
}

/// Decode `org.freedesktop.appearance` `contrast` (`1` = High, `0` = Standard, other = `None`).
#[must_use]
pub fn decode_contrast_setting(val: &DbusValue) -> Option<forma_kernel::ContrastMode> {
    match unwrap_variant_bounded(val)? {
        DbusValue::Uint32(1) => Some(forma_kernel::ContrastMode::High),
        DbusValue::Uint32(0) => Some(forma_kernel::ContrastMode::Standard),
        _ => None,
    }
}

/// Decode `org.freedesktop.appearance` `reduced-motion` (`1` = reduced, `0` = normal, other/absent = `None`).
#[must_use]
pub fn decode_reduced_motion_setting(val: &DbusValue) -> Option<bool> {
    match unwrap_variant_bounded(val)? {
        DbusValue::Uint32(1) => Some(true),
        DbusValue::Uint32(0) => Some(false),
        _ => None,
    }
}

/// Build `org.freedesktop.DBus.AddMatch` subscribing to `org.freedesktop.portal.Settings.SettingChanged`.
#[must_use]
pub fn build_add_match_settings_changed(serial: u32) -> DbusMessage {
    let rule = format!(
        "type='signal',interface='{IFACE_SETTINGS}',path='{PORTAL_OBJECT_PATH}',member='SettingChanged'"
    );
    DbusMessage::method_call(
        serial,
        Some(DBUS_BUS_NAME.to_owned()),
        DBUS_OBJECT_PATH,
        Some(DBUS_BUS_NAME.to_owned()),
        "AddMatch",
        "s",
        vec![DbusValue::String(rule)],
    )
}

/// Parse an `org.freedesktop.portal.Settings.SettingChanged` signal for `org.freedesktop.appearance`.
#[must_use]
pub fn parse_setting_changed_signal(msg: &DbusMessage) -> Option<PortalAppearanceEvent> {
    if msg.msg_type != DbusMessageType::Signal {
        return None;
    }
    if msg.interface.as_deref() != Some(IFACE_SETTINGS)
        || msg.member.as_deref() != Some("SettingChanged")
    {
        return None;
    }
    let [DbusValue::String(namespace), DbusValue::String(key), value] = msg.body.as_slice() else {
        return None;
    };
    if namespace != APPEARANCE_NAMESPACE {
        return None;
    }
    match key.as_str() {
        KEY_COLOR_SCHEME => {
            decode_color_scheme_setting(value).map(PortalAppearanceEvent::ColorScheme)
        }
        KEY_CONTRAST => decode_contrast_setting(value).map(PortalAppearanceEvent::Contrast),
        KEY_REDUCED_MOTION => {
            decode_reduced_motion_setting(value).map(PortalAppearanceEvent::ReducedMotion)
        }
        _ => None,
    }
}

/// Route a decoded [`PortalAppearanceEvent`] idempotently into [`forma_runtime::ThemeProvider`].
///
/// [`PortalAppearanceEvent::ReducedMotion`] is owned by `AdaptiveEnvironment` rather than
/// `ThemeProvider`, so it returns `false` here and must be forwarded separately.
pub fn apply_portal_appearance_event(
    provider: &mut forma_runtime::ThemeProvider,
    event: PortalAppearanceEvent,
) -> bool {
    match event {
        PortalAppearanceEvent::ColorScheme(scheme) => {
            provider.set_dark_mode(matches!(scheme, forma_kernel::ColorScheme::Dark))
        }
        PortalAppearanceEvent::Contrast(contrast) => provider.set_contrast_mode(contrast),
        PortalAppearanceEvent::ReducedMotion(_) => false,
    }
}

/// Read `org.freedesktop.appearance` `reduced-motion` (`1` = `Some(true)`, `0` = `Some(false)`,
/// absent/unsupported = `None` without fabricating a default).
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] when `linux-portal` is unavailable or session bus
/// cannot be reached.
pub fn read_reduced_motion_setting() -> Result<Option<bool>, FormaError> {
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        runtime::read_reduced_motion_setting_until(runtime::appearance_deadline())
    }
    #[cfg(not(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    )))]
    {
        Err(capability_denied(
            PORTAL_EXT,
            "XDG portal requires target_os=linux (non-OHOS) and feature linux-portal",
        ))
    }
}

/// Read `org.freedesktop.appearance` `(color-scheme, contrast)` over a single D-Bus connection.
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] when `linux-portal` is unavailable or session bus
/// cannot be reached.
pub fn read_appearance_settings() -> Result<
    (
        Option<forma_kernel::ColorScheme>,
        Option<forma_kernel::ContrastMode>,
    ),
    FormaError,
> {
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        runtime::read_appearance_settings_until(runtime::appearance_deadline())
    }
    #[cfg(not(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    )))]
    {
        Err(capability_denied(
            PORTAL_EXT,
            "XDG portal requires target_os=linux (non-OHOS) and feature linux-portal",
        ))
    }
}

/// Decode an XDG Portal `Request::Response` signal (`ua{sv}`).
///
/// Response codes:
/// - `0` (success) -> `Ok(Some(local_paths))` using [`crate::common::clipboard_codec`]
/// - `1` (user cancelled) -> `Ok(None)`
/// - `2` or other (portal failure) -> `Err(FormaError::InvalidOperation)`
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `msg` is malformed or reports response code `>= 2`.
pub fn parse_request_response_uris(msg: &DbusMessage) -> Result<Option<Vec<String>>, FormaError> {
    if msg.msg_type != DbusMessageType::Signal {
        return Err(invalid_op("expected portal Request::Response signal"));
    }
    let [DbusValue::Uint32(code), DbusValue::Array { items, .. }] = msg.body.as_slice() else {
        return Err(invalid_op("malformed portal Request::Response body"));
    };
    match *code {
        0 => {
            let mut raw_uris = Vec::new();
            for item in items {
                if let DbusValue::DictEntry(k, v) = item
                    && matches!(k.as_ref(), DbusValue::String(s) if s == "uris")
                    && let DbusValue::Variant(inner) = v.as_ref()
                    && let DbusValue::Array { items: uris, .. } = inner.as_ref()
                {
                    for entry in uris {
                        if let DbusValue::String(u) = entry {
                            raw_uris.push(u.as_str());
                        }
                    }
                }
            }
            let joined = raw_uris.join("\r\n");
            let mut paths = parse_uri_list_paths(joined.as_bytes());
            if paths.is_empty() && !raw_uris.is_empty() {
                for u in raw_uris {
                    if let Some(p) = file_uri_to_local_path(u, false) {
                        paths.push(p);
                    }
                }
            }
            Ok(Some(paths))
        }
        1 => Ok(None),
        other => Err(invalid_op(format!(
            "portal Request::Response failed with code {other}"
        ))),
    }
}

/// Fast, non-blocking check whether `DBUS_SESSION_BUS_ADDRESS` resolves to an existing Unix socket
/// (verifies `FileTypeExt::is_socket()` metadata rather than mere path existence).
#[must_use]
pub fn is_session_bus_reachable() -> bool {
    let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS") else {
        return false;
    };
    if addr.trim().is_empty() {
        return false;
    }
    let Ok(path) = parse_dbus_unix_path_for(&addr, PORTAL_EXT) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        std::fs::metadata(&path).is_ok_and(|meta| meta.file_type().is_socket())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal"
))]
pub(crate) use runtime::PortalAppearanceListener;
#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal"
))]
pub(crate) use runtime::appearance_deadline;
#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal",
    feature = "linux-x11"
))]
pub(crate) use runtime::read_appearance_settings_until;
#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal"
))]
#[cfg_attr(not(feature = "linux-wayland"), allow(unused_imports))]
pub(crate) use runtime::read_appearance_with_reduced_motion_until;

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal"
))]
mod runtime {
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    use forma_kernel::{ColorScheme, ContrastMode, FileDialogRequest, FormaError};
    use forma_runtime::capability_denied;

    use crate::linux::dbus_wire::transport::{
        FrameReader, HANDSHAKE_IO_TIMEOUT, HANDSHAKE_TIMEOUT, ReadOutcome, clamp_socket_timeouts,
        read_reply_for_serial, sasl_external_handshake, write_all_until,
    };
    use crate::linux::dbus_wire::{
        DbusMessage, DbusMessageType, DbusValue, parse_dbus_unix_path_for,
    };
    use crate::shell::{NotificationSpec, SaveFileDialogSpec};

    use super::{
        APPEARANCE_NAMESPACE, IFACE_GLOBAL_SHORTCUTS, IFACE_REQUEST, KEY_COLOR_SCHEME,
        KEY_CONTRAST, KEY_REDUCED_MOTION, PORTAL_BUS_NAME, PORTAL_EXT, PORTAL_OBJECT_PATH,
        PORTAL_RESPONSE_TIMEOUT_SECS, build_add_match_gs_activated,
        build_add_match_request_response, build_add_match_settings_changed,
        build_add_notification_call, build_gs_bind_shortcuts_call, build_gs_create_session_call,
        build_gs_session_close_call, build_open_file_call, build_remove_match_gs_activated,
        build_remove_match_request_response, build_save_file_call, build_settings_read_call,
        decode_color_scheme_setting, decode_contrast_setting, decode_reduced_motion_setting,
        expected_request_path, is_session_bus_reachable, next_handle_token,
        parse_gs_activated_signal, parse_gs_create_session_response, parse_request_response_uris,
        shortcut_to_xdg_trigger,
    };

    const APPEARANCE_TIMEOUT: Duration = Duration::from_millis(500);
    const MAX_PORTAL_POLL_FRAMES: usize = 64;
    const DBUS_ERR_SERVICE_UNKNOWN: &str = "org.freedesktop.DBus.Error.ServiceUnknown";

    pub(crate) fn appearance_deadline() -> Instant {
        Instant::now() + APPEARANCE_TIMEOUT
    }

    fn connect_session_bus_at(
        addr: &str,
        deadline: Instant,
    ) -> Result<(UnixStream, FrameReader, String), FormaError> {
        if deadline.saturating_duration_since(Instant::now()).is_zero() {
            return Err(capability_denied(
                PORTAL_EXT,
                "session bus deadline expired",
            ));
        }
        let path = parse_dbus_unix_path_for(addr, PORTAL_EXT)?;
        let mut stream = UnixStream::connect(&path).map_err(|e| {
            capability_denied(
                PORTAL_EXT,
                format!("failed to connect session bus '{path}': {e}"),
            )
        })?;
        clamp_socket_timeouts(&stream, deadline, HANDSHAKE_IO_TIMEOUT, PORTAL_EXT)?;
        sasl_external_handshake(&mut stream, deadline, PORTAL_EXT)?;
        let mut reader = FrameReader::new();
        let hello = DbusMessage::method_call(
            1,
            Some("org.freedesktop.DBus".to_owned()),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus".to_owned()),
            "Hello",
            "",
            Vec::new(),
        );
        write_all_until(&mut stream, &hello.encode()?, deadline, PORTAL_EXT)?;
        let reply = read_reply_for_serial(&mut reader, &mut stream, 1, deadline, PORTAL_EXT)?;
        if reply.msg_type == DbusMessageType::Error {
            return Err(capability_denied(
                PORTAL_EXT,
                format!(
                    "session bus Hello error: {}",
                    reply.error_name.as_deref().unwrap_or("unknown")
                ),
            ));
        }
        let unique_name = match reply.body.as_slice() {
            [DbusValue::String(name)] if !name.is_empty() => name.clone(),
            _ => {
                return Err(capability_denied(
                    PORTAL_EXT,
                    "session bus Hello reply missing unique name",
                ));
            }
        };
        Ok((stream, reader, unique_name))
    }

    fn connect_session_bus(
        deadline: Instant,
    ) -> Result<(UnixStream, FrameReader, String), FormaError> {
        let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .map_err(|_| capability_denied(PORTAL_EXT, "DBUS_SESSION_BUS_ADDRESS is not set"))?;
        connect_session_bus_at(&addr, deadline)
    }

    fn read_setting_on(
        stream: &mut UnixStream,
        reader: &mut FrameReader,
        serial: u32,
        namespace: &str,
        key: &str,
        deadline: Instant,
    ) -> Result<(Option<DbusValue>, bool), FormaError> {
        let msg = build_settings_read_call(serial, namespace, key);
        write_all_until(stream, &msg.encode()?, deadline, PORTAL_EXT)?;
        let reply = read_reply_for_serial(reader, stream, serial, deadline, PORTAL_EXT)?;
        if reply.msg_type == DbusMessageType::Error {
            let service_unknown = reply.error_name.as_deref() == Some(DBUS_ERR_SERVICE_UNKNOWN);
            return Ok((None, service_unknown));
        }
        Ok((reply.body.into_iter().next(), false))
    }

    fn wait_request_response(
        reader: &mut FrameReader,
        stream: &mut UnixStream,
        expected_path: &str,
        deadline: Instant,
    ) -> Result<Option<Vec<String>>, FormaError> {
        loop {
            if Instant::now() >= deadline {
                return Err(FormaError::InvalidOperation {
                    reason: "timed out waiting for portal Request::Response".to_owned(),
                });
            }
            match reader.poll_frame(stream) {
                Ok(None) => continue,
                Ok(Some(msg)) => {
                    if msg.msg_type == DbusMessageType::Signal
                        && msg.interface.as_deref() == Some(IFACE_REQUEST)
                        && msg.member.as_deref() == Some("Response")
                        && msg.path.as_deref() == Some(expected_path)
                    {
                        return parse_request_response_uris(&msg);
                    }
                }
                Err(ReadOutcome::Disconnected) => {
                    return Err(capability_denied(
                        PORTAL_EXT,
                        "session bus disconnected waiting for portal Response",
                    ));
                }
                Err(ReadOutcome::ProtocolError) => {
                    return Err(FormaError::InvalidOperation {
                        reason: "D-Bus protocol error waiting for portal Response".to_owned(),
                    });
                }
            }
        }
    }

    fn run_file_chooser(
        build_call: impl FnOnce(u32, &str) -> DbusMessage,
    ) -> Result<Option<Vec<String>>, FormaError> {
        let handshake_deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        let (mut stream, mut reader, unique_name) = connect_session_bus(handshake_deadline)?;
        let token = next_handle_token();
        let expected_path = expected_request_path(&unique_name, &token)?;

        // Race-free protocol order: AddMatch and await its reply BEFORE invoking FileChooser.
        let add_match = build_add_match_request_response(2, &expected_path);
        write_all_until(
            &mut stream,
            &add_match.encode()?,
            handshake_deadline,
            PORTAL_EXT,
        )?;
        let add_reply =
            read_reply_for_serial(&mut reader, &mut stream, 2, handshake_deadline, PORTAL_EXT)?;
        if add_reply.msg_type == DbusMessageType::Error {
            return Err(capability_denied(
                PORTAL_EXT,
                format!(
                    "AddMatch failed: {}",
                    add_reply.error_name.as_deref().unwrap_or("unknown")
                ),
            ));
        }

        let call = build_call(3, &token);
        let result = (|| {
            write_all_until(&mut stream, &call.encode()?, handshake_deadline, PORTAL_EXT)?;
            let call_reply =
                read_reply_for_serial(&mut reader, &mut stream, 3, handshake_deadline, PORTAL_EXT)?;
            if call_reply.msg_type == DbusMessageType::Error {
                return Err(capability_denied(
                    PORTAL_EXT,
                    format!(
                        "portal FileChooser error: {}",
                        call_reply.error_name.as_deref().unwrap_or("unknown")
                    ),
                ));
            }
            let wait_path = match call_reply.body.as_slice() {
                [DbusValue::ObjectPath(p)] if !p.is_empty() => p.clone(),
                _ => expected_path.clone(),
            };
            let wait_deadline = Instant::now() + Duration::from_secs(PORTAL_RESPONSE_TIMEOUT_SECS);
            wait_request_response(&mut reader, &mut stream, &wait_path, wait_deadline)
        })();

        // Always send RemoveMatch best-effort before returning.
        let remove_match = build_remove_match_request_response(4, &expected_path);
        if let Ok(bytes) = remove_match.encode() {
            let cleanup_deadline = Instant::now() + HANDSHAKE_IO_TIMEOUT;
            let _ = write_all_until(&mut stream, &bytes, cleanup_deadline, PORTAL_EXT);
        }
        result
    }

    pub(super) fn open_file_chooser(
        req: &FileDialogRequest,
    ) -> Result<Option<Vec<String>>, FormaError> {
        run_file_chooser(|serial, token| build_open_file_call(serial, req, token))
    }

    pub(super) fn save_file_chooser(
        spec: &SaveFileDialogSpec,
    ) -> Result<Option<String>, FormaError> {
        spec.validate()?;
        let res = run_file_chooser(|serial, token| build_save_file_call(serial, spec, token))?;
        Ok(res.and_then(|mut paths| paths.drain(..).next()))
    }

    pub(super) fn add_notification(spec: &NotificationSpec) -> Result<(), FormaError> {
        spec.validate()?;
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        let (mut stream, mut reader, _unique_name) = connect_session_bus(deadline)?;
        let msg = build_add_notification_call(2, spec);
        write_all_until(&mut stream, &msg.encode()?, deadline, PORTAL_EXT)?;
        let reply = read_reply_for_serial(&mut reader, &mut stream, 2, deadline, PORTAL_EXT)?;
        if reply.msg_type == DbusMessageType::Error {
            return Err(capability_denied(
                PORTAL_EXT,
                format!(
                    "portal AddNotification failed: {}",
                    reply.error_name.as_deref().unwrap_or("unknown")
                ),
            ));
        }
        Ok(())
    }

    pub(super) fn read_setting(
        namespace: &str,
        key: &str,
    ) -> Result<Option<DbusValue>, FormaError> {
        let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
        let (mut stream, mut reader, _unique_name) = connect_session_bus(deadline)?;
        let (value, _) = read_setting_on(&mut stream, &mut reader, 2, namespace, key, deadline)?;
        Ok(value)
    }

    pub(in crate::linux::portal) fn read_appearance_settings_at_until(
        addr: &str,
        deadline: Instant,
    ) -> Result<(Option<ColorScheme>, Option<ContrastMode>), FormaError> {
        let (mut stream, mut reader, _unique_name) = connect_session_bus_at(addr, deadline)?;
        let (raw_scheme, service_unknown) = read_setting_on(
            &mut stream,
            &mut reader,
            2,
            APPEARANCE_NAMESPACE,
            KEY_COLOR_SCHEME,
            deadline,
        )?;
        if service_unknown {
            return Ok((None, None));
        }
        let (raw_contrast, _) = read_setting_on(
            &mut stream,
            &mut reader,
            3,
            APPEARANCE_NAMESPACE,
            KEY_CONTRAST,
            deadline,
        )?;
        Ok((
            raw_scheme.as_ref().and_then(decode_color_scheme_setting),
            raw_contrast.as_ref().and_then(decode_contrast_setting),
        ))
    }

    #[cfg(test)]
    pub(in crate::linux::portal) fn read_appearance_settings_at(
        addr: &str,
    ) -> Result<(Option<ColorScheme>, Option<ContrastMode>), FormaError> {
        read_appearance_settings_at_until(addr, appearance_deadline())
    }

    pub(crate) fn read_appearance_settings_until(
        deadline: Instant,
    ) -> Result<(Option<ColorScheme>, Option<ContrastMode>), FormaError> {
        let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .map_err(|_| capability_denied(PORTAL_EXT, "DBUS_SESSION_BUS_ADDRESS is not set"))?;
        read_appearance_settings_at_until(&addr, deadline)
    }

    pub(in crate::linux::portal) fn read_appearance_with_reduced_motion_at_until(
        addr: &str,
        deadline: Instant,
    ) -> Result<(Option<ColorScheme>, Option<ContrastMode>, Option<bool>), FormaError> {
        let (mut stream, mut reader, _unique_name) = connect_session_bus_at(addr, deadline)?;
        let (raw_scheme, service_unknown) = read_setting_on(
            &mut stream,
            &mut reader,
            2,
            APPEARANCE_NAMESPACE,
            KEY_COLOR_SCHEME,
            deadline,
        )?;
        if service_unknown {
            return Ok((None, None, None));
        }
        let (raw_contrast, _) = read_setting_on(
            &mut stream,
            &mut reader,
            3,
            APPEARANCE_NAMESPACE,
            KEY_CONTRAST,
            deadline,
        )?;
        // Absent key / missing schema arrives as a D-Bus error and yields `None`.
        let (raw_reduced, _) = read_setting_on(
            &mut stream,
            &mut reader,
            4,
            APPEARANCE_NAMESPACE,
            KEY_REDUCED_MOTION,
            deadline,
        )?;
        Ok((
            raw_scheme.as_ref().and_then(decode_color_scheme_setting),
            raw_contrast.as_ref().and_then(decode_contrast_setting),
            raw_reduced.as_ref().and_then(decode_reduced_motion_setting),
        ))
    }

    #[cfg_attr(not(feature = "linux-wayland"), allow(dead_code))]
    pub(crate) fn read_appearance_with_reduced_motion_until(
        deadline: Instant,
    ) -> Result<(Option<ColorScheme>, Option<ContrastMode>, Option<bool>), FormaError> {
        let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .map_err(|_| capability_denied(PORTAL_EXT, "DBUS_SESSION_BUS_ADDRESS is not set"))?;
        read_appearance_with_reduced_motion_at_until(&addr, deadline)
    }

    pub(in crate::linux::portal) fn read_reduced_motion_setting_at_until(
        addr: &str,
        deadline: Instant,
    ) -> Result<Option<bool>, FormaError> {
        let (mut stream, mut reader, _unique_name) = connect_session_bus_at(addr, deadline)?;
        // Absent key / missing portal schema arrives as a D-Bus error and yields `Ok(None)`.
        let (raw, _) = read_setting_on(
            &mut stream,
            &mut reader,
            2,
            APPEARANCE_NAMESPACE,
            KEY_REDUCED_MOTION,
            deadline,
        )?;
        Ok(raw.as_ref().and_then(decode_reduced_motion_setting))
    }

    #[cfg_attr(not(feature = "linux-wayland"), allow(dead_code))]
    pub(crate) fn read_reduced_motion_setting_until(
        deadline: Instant,
    ) -> Result<Option<bool>, FormaError> {
        let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .map_err(|_| capability_denied(PORTAL_EXT, "DBUS_SESSION_BUS_ADDRESS is not set"))?;
        read_reduced_motion_setting_at_until(&addr, deadline)
    }

    /// Non-blocking single-socket listener for `org.freedesktop.portal.Settings.SettingChanged`.
    pub(crate) struct PortalAppearanceListener {
        stream: Option<UnixStream>,
        reader: FrameReader,
    }

    impl PortalAppearanceListener {
        #[cfg_attr(
            not(any(feature = "linux-wayland", feature = "linux-x11")),
            allow(dead_code)
        )]
        pub(crate) fn connect_from_env_until(deadline: Instant) -> Result<Self, FormaError> {
            if !is_session_bus_reachable() {
                return Err(capability_denied(
                    PORTAL_EXT,
                    "DBUS_SESSION_BUS_ADDRESS is not reachable",
                ));
            }
            let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").map_err(|_| {
                capability_denied(PORTAL_EXT, "DBUS_SESSION_BUS_ADDRESS is not set")
            })?;
            Self::connect_address_until(&addr, deadline)
        }

        #[cfg(test)]
        pub(crate) fn connect_address(addr: &str) -> Result<Self, FormaError> {
            Self::connect_address_until(addr, appearance_deadline())
        }

        pub(crate) fn connect_address_until(
            addr: &str,
            deadline: Instant,
        ) -> Result<Self, FormaError> {
            let (mut stream, mut reader, _unique_name) = connect_session_bus_at(addr, deadline)?;
            let add_match = build_add_match_settings_changed(2);
            write_all_until(&mut stream, &add_match.encode()?, deadline, PORTAL_EXT)?;
            let reply = read_reply_for_serial(&mut reader, &mut stream, 2, deadline, PORTAL_EXT)?;
            if reply.msg_type == DbusMessageType::Error {
                return Err(capability_denied(
                    PORTAL_EXT,
                    format!(
                        "Settings AddMatch failed: {}",
                        reply.error_name.as_deref().unwrap_or("unknown")
                    ),
                ));
            }
            stream.set_nonblocking(true).map_err(|e| {
                capability_denied(PORTAL_EXT, format!("set_nonblocking failed: {e}"))
            })?;
            Ok(Self {
                stream: Some(stream),
                reader,
            })
        }

        pub(crate) fn is_connected(&self) -> bool {
            self.stream.is_some()
        }

        pub(crate) fn poll_messages(&mut self) -> Vec<DbusMessage> {
            let Some(stream) = self.stream.as_mut() else {
                return Vec::new();
            };
            let mut msgs = Vec::new();
            for _ in 0..MAX_PORTAL_POLL_FRAMES {
                match self.reader.poll_frame(stream) {
                    Ok(None) => break,
                    Ok(Some(msg)) => msgs.push(msg),
                    Err(ReadOutcome::Disconnected | ReadOutcome::ProtocolError) => {
                        self.stream = None;
                        break;
                    }
                }
            }
            msgs
        }
    }

    #[cfg_attr(not(feature = "linux-wayland"), allow(dead_code))]
    const GS_PROBE_TIMEOUT: Duration = Duration::from_millis(200);

    /// Probes whether `org.freedesktop.portal.Desktop` exposes `GlobalShortcuts`.
    #[cfg_attr(not(feature = "linux-wayland"), allow(dead_code))]
    pub(crate) fn probe_global_shortcuts_available() -> bool {
        let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS") else {
            return false;
        };
        let deadline = Instant::now() + GS_PROBE_TIMEOUT;
        let Ok((mut stream, mut reader, _unique_name)) = connect_session_bus_at(&addr, deadline)
        else {
            return false;
        };
        let introspect = DbusMessage::method_call(
            2,
            Some(PORTAL_BUS_NAME.to_owned()),
            PORTAL_OBJECT_PATH,
            Some("org.freedesktop.DBus.Introspectable".to_owned()),
            "Introspect",
            "",
            Vec::new(),
        );
        let Ok(bytes) = introspect.encode() else {
            return false;
        };
        if write_all_until(&mut stream, &bytes, deadline, PORTAL_EXT).is_err() {
            return false;
        }
        let Ok(reply) = read_reply_for_serial(&mut reader, &mut stream, 2, deadline, PORTAL_EXT)
        else {
            return false;
        };
        matches!(
            reply.body.as_slice(),
            [DbusValue::String(xml)] if xml.contains(IFACE_GLOBAL_SHORTCUTS)
        )
    }

    /// Pollable non-blocking XDG `GlobalShortcuts` session handle (zero extra thread per hotkey).
    pub struct PortalGlobalShortcutHandle {
        stream: Option<UnixStream>,
        reader: FrameReader,
        session_handle: String,
        shortcut_id: String,
        next_serial: u32,
    }

    impl PortalGlobalShortcutHandle {
        /// Register a global shortcut via `DBUS_SESSION_BUS_ADDRESS`.
        ///
        /// # Errors
        /// Returns [`FormaError::CapabilityDenied`] if the portal or session bus is unavailable,
        /// or [`FormaError::InvalidOperation`] if `shortcut` is invalid or rejected.
        pub fn register_env(shortcut_id: String, shortcut: &str) -> Result<Self, FormaError> {
            let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").map_err(|_| {
                capability_denied(PORTAL_EXT, "DBUS_SESSION_BUS_ADDRESS is not set")
            })?;
            Self::register_address(&addr, shortcut_id, shortcut)
        }

        /// Register a global shortcut against an explicit D-Bus address.
        ///
        /// # Errors
        /// Returns [`FormaError::CapabilityDenied`] if the portal or bus fails, or
        /// [`FormaError::InvalidOperation`] if `shortcut` is invalid or denied.
        pub fn register_address(
            addr: &str,
            shortcut_id: String,
            shortcut: &str,
        ) -> Result<Self, FormaError> {
            let trigger = shortcut_to_xdg_trigger(shortcut)?;
            let handshake_deadline = Instant::now() + HANDSHAKE_TIMEOUT;
            let (mut stream, mut reader, unique_name) =
                connect_session_bus_at(addr, handshake_deadline)?;

            let create_token = next_handle_token();
            let session_token = format!("{create_token}_sess");
            let create_req_path = expected_request_path(&unique_name, &create_token)?;

            // Race-free order: AddMatch(Request::Response) BEFORE CreateSession.
            let add_create = build_add_match_request_response(2, &create_req_path);
            write_all_until(
                &mut stream,
                &add_create.encode()?,
                handshake_deadline,
                PORTAL_EXT,
            )?;
            let add_reply =
                read_reply_for_serial(&mut reader, &mut stream, 2, handshake_deadline, PORTAL_EXT)?;
            if add_reply.msg_type == DbusMessageType::Error {
                return Err(capability_denied(
                    PORTAL_EXT,
                    format!(
                        "GlobalShortcuts AddMatch failed: {}",
                        add_reply.error_name.as_deref().unwrap_or("unknown")
                    ),
                ));
            }

            let create_call = build_gs_create_session_call(3, &create_token, &session_token);
            write_all_until(
                &mut stream,
                &create_call.encode()?,
                handshake_deadline,
                PORTAL_EXT,
            )?;
            let create_reply =
                read_reply_for_serial(&mut reader, &mut stream, 3, handshake_deadline, PORTAL_EXT)?;
            if create_reply.msg_type == DbusMessageType::Error {
                return Err(capability_denied(
                    PORTAL_EXT,
                    format!(
                        "GlobalShortcuts CreateSession failed: {}",
                        create_reply.error_name.as_deref().unwrap_or("unknown")
                    ),
                ));
            }
            let session_deadline =
                Instant::now() + Duration::from_secs(PORTAL_RESPONSE_TIMEOUT_SECS);
            let Some(session_handle) = wait_gs_create_session_response(
                &mut reader,
                &mut stream,
                &create_req_path,
                session_deadline,
            )?
            else {
                return Err(capability_denied(
                    PORTAL_EXT,
                    "GlobalShortcuts CreateSession cancelled by user",
                ));
            };

            let _ = write_all_until(
                &mut stream,
                &build_remove_match_request_response(4, &create_req_path).encode()?,
                handshake_deadline,
                PORTAL_EXT,
            );

            let add_act = build_add_match_gs_activated(5, &session_handle);
            write_all_until(
                &mut stream,
                &add_act.encode()?,
                handshake_deadline,
                PORTAL_EXT,
            )?;
            let act_reply =
                read_reply_for_serial(&mut reader, &mut stream, 5, handshake_deadline, PORTAL_EXT)?;
            if act_reply.msg_type == DbusMessageType::Error {
                return Err(capability_denied(
                    PORTAL_EXT,
                    format!(
                        "GlobalShortcuts Activated AddMatch failed: {}",
                        act_reply.error_name.as_deref().unwrap_or("unknown")
                    ),
                ));
            }

            let bind_token = next_handle_token();
            let bind_req_path = expected_request_path(&unique_name, &bind_token)?;
            let add_bind = build_add_match_request_response(6, &bind_req_path);
            write_all_until(
                &mut stream,
                &add_bind.encode()?,
                handshake_deadline,
                PORTAL_EXT,
            )?;
            let add_bind_reply =
                read_reply_for_serial(&mut reader, &mut stream, 6, handshake_deadline, PORTAL_EXT)?;
            if add_bind_reply.msg_type == DbusMessageType::Error {
                return Err(capability_denied(
                    PORTAL_EXT,
                    "GlobalShortcuts BindShortcuts AddMatch failed",
                ));
            }

            let bind_call = build_gs_bind_shortcuts_call(
                7,
                &session_handle,
                &shortcut_id,
                &trigger,
                &bind_token,
            );
            write_all_until(
                &mut stream,
                &bind_call.encode()?,
                handshake_deadline,
                PORTAL_EXT,
            )?;
            let bind_reply =
                read_reply_for_serial(&mut reader, &mut stream, 7, handshake_deadline, PORTAL_EXT)?;
            if bind_reply.msg_type == DbusMessageType::Error {
                return Err(capability_denied(
                    PORTAL_EXT,
                    format!(
                        "GlobalShortcuts BindShortcuts failed: {}",
                        bind_reply.error_name.as_deref().unwrap_or("unknown")
                    ),
                ));
            }
            let bind_deadline = Instant::now() + Duration::from_secs(PORTAL_RESPONSE_TIMEOUT_SECS);
            let Some(_) =
                wait_request_response(&mut reader, &mut stream, &bind_req_path, bind_deadline)?
            else {
                return Err(capability_denied(
                    PORTAL_EXT,
                    "global shortcut bind cancelled or denied",
                ));
            };
            let _ = write_all_until(
                &mut stream,
                &build_remove_match_request_response(8, &bind_req_path).encode()?,
                handshake_deadline,
                PORTAL_EXT,
            );

            stream.set_nonblocking(true).map_err(|e| {
                capability_denied(PORTAL_EXT, format!("set_nonblocking failed: {e}"))
            })?;
            Ok(Self {
                stream: Some(stream),
                reader,
                session_handle,
                shortcut_id,
                next_serial: 9,
            })
        }

        /// Poll non-blockingly for `Activated` signals matching this shortcut binding.
        pub fn poll_activated(&mut self) -> usize {
            let Some(stream) = self.stream.as_mut() else {
                return 0;
            };
            let mut hits = 0usize;
            for _ in 0..MAX_PORTAL_POLL_FRAMES {
                match self.reader.poll_frame(stream) {
                    Ok(None) => break,
                    Ok(Some(msg)) => {
                        if let Some((sess, id)) = parse_gs_activated_signal(&msg)
                            && sess == self.session_handle
                            && id == self.shortcut_id
                        {
                            hits = hits.saturating_add(1);
                        }
                    }
                    Err(ReadOutcome::Disconnected | ReadOutcome::ProtocolError) => {
                        self.stream = None;
                        break;
                    }
                }
            }
            hits
        }
    }

    impl Drop for PortalGlobalShortcutHandle {
        fn drop(&mut self) {
            if let Some(mut stream) = self.stream.take() {
                let _ = stream.set_nonblocking(false);
                let deadline = Instant::now() + Duration::from_millis(100);
                let close_msg = build_gs_session_close_call(self.next_serial, &self.session_handle);
                if let Ok(bytes) = close_msg.encode() {
                    let _ = write_all_until(&mut stream, &bytes, deadline, PORTAL_EXT);
                }
                let rem_msg =
                    build_remove_match_gs_activated(self.next_serial + 1, &self.session_handle);
                if let Ok(bytes) = rem_msg.encode() {
                    let _ = write_all_until(&mut stream, &bytes, deadline, PORTAL_EXT);
                }
            }
        }
    }

    fn wait_gs_create_session_response(
        reader: &mut FrameReader,
        stream: &mut UnixStream,
        expected_path: &str,
        deadline: Instant,
    ) -> Result<Option<String>, FormaError> {
        loop {
            if Instant::now() >= deadline {
                return Err(FormaError::InvalidOperation {
                    reason: "timed out waiting for GlobalShortcuts CreateSession Response"
                        .to_owned(),
                });
            }
            match reader.poll_frame(stream) {
                Ok(None) => continue,
                Ok(Some(msg)) => {
                    if msg.msg_type == DbusMessageType::Signal
                        && msg.interface.as_deref() == Some(IFACE_REQUEST)
                        && msg.member.as_deref() == Some("Response")
                        && msg.path.as_deref() == Some(expected_path)
                    {
                        return parse_gs_create_session_response(&msg);
                    }
                }
                Err(ReadOutcome::Disconnected) => {
                    return Err(capability_denied(
                        PORTAL_EXT,
                        "session bus disconnected waiting for GlobalShortcuts Response",
                    ));
                }
                Err(ReadOutcome::ProtocolError) => {
                    return Err(FormaError::InvalidOperation {
                        reason: "D-Bus protocol error waiting for GlobalShortcuts Response"
                            .to_owned(),
                    });
                }
            }
        }
    }
}

#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal"
))]
pub use runtime::PortalGlobalShortcutHandle;
#[cfg(all(
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal",
    feature = "linux-wayland"
))]
pub(crate) use runtime::probe_global_shortcuts_available;

/// Convert a human shortcut string (e.g. `"Ctrl+Alt+K"`) to an XDG GlobalShortcuts trigger.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if empty, missing modifier+key, or containing an
/// unknown modifier/key token.
pub fn shortcut_to_xdg_trigger(shortcut: &str) -> Result<String, FormaError> {
    let parts: Vec<&str> = shortcut
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() < 2 {
        return Err(invalid_op(format!(
            "hotkey `{shortcut}` requires at least one modifier and one key"
        )));
    }
    let mut mods = Vec::with_capacity(parts.len() - 1);
    for m in &parts[..parts.len() - 1] {
        let norm = match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "CTRL",
            "alt" | "option" | "opt" => "ALT",
            "shift" => "SHIFT",
            "super" | "meta" | "cmd" | "command" | "win" => "LOGO",
            other => {
                return Err(invalid_op(format!(
                    "unsupported hotkey modifier `{other}` in `{shortcut}`"
                )));
            }
        };
        if !mods.contains(&norm) {
            mods.push(norm);
        }
    }
    let raw_key = parts[parts.len() - 1];
    let key = if raw_key.len() == 1 && raw_key.as_bytes()[0].is_ascii_alphanumeric() {
        raw_key.to_ascii_lowercase()
    } else {
        match raw_key.to_ascii_lowercase().as_str() {
            "f1" => "F1".to_owned(),
            "f2" => "F2".to_owned(),
            "f3" => "F3".to_owned(),
            "f4" => "F4".to_owned(),
            "f5" => "F5".to_owned(),
            "f6" => "F6".to_owned(),
            "f7" => "F7".to_owned(),
            "f8" => "F8".to_owned(),
            "f9" => "F9".to_owned(),
            "f10" => "F10".to_owned(),
            "f11" => "F11".to_owned(),
            "f12" => "F12".to_owned(),
            "space" => "space".to_owned(),
            "enter" | "return" => "Return".to_owned(),
            "escape" | "esc" => "Escape".to_owned(),
            "tab" => "Tab".to_owned(),
            other => {
                return Err(invalid_op(format!(
                    "unsupported hotkey key `{other}` in `{shortcut}`"
                )));
            }
        }
    };
    let mut out = mods.join("+");
    out.push('+');
    out.push_str(&key);
    Ok(out)
}

/// Build `org.freedesktop.portal.GlobalShortcuts.CreateSession(options)`.
#[must_use]
pub fn build_gs_create_session_call(
    serial: u32,
    handle_token: &str,
    session_token: &str,
) -> DbusMessage {
    let options = DbusValue::Array {
        elem_sig: "{sv}".to_owned(),
        items: vec![
            DbusValue::DictEntry(
                Box::new(DbusValue::String("handle_token".to_owned())),
                Box::new(DbusValue::Variant(Box::new(DbusValue::String(
                    handle_token.to_owned(),
                )))),
            ),
            DbusValue::DictEntry(
                Box::new(DbusValue::String("session_handle_token".to_owned())),
                Box::new(DbusValue::Variant(Box::new(DbusValue::String(
                    session_token.to_owned(),
                )))),
            ),
        ],
    };
    DbusMessage::method_call(
        serial,
        Some(PORTAL_BUS_NAME.to_owned()),
        PORTAL_OBJECT_PATH,
        Some(IFACE_GLOBAL_SHORTCUTS.to_owned()),
        "CreateSession",
        "a{sv}",
        vec![options],
    )
}

/// Build `org.freedesktop.portal.GlobalShortcuts.BindShortcuts`.
#[must_use]
pub fn build_gs_bind_shortcuts_call(
    serial: u32,
    session_handle: &str,
    shortcut_id: &str,
    trigger: &str,
    handle_token: &str,
) -> DbusMessage {
    let entry_props = DbusValue::Array {
        elem_sig: "{sv}".to_owned(),
        items: vec![
            DbusValue::DictEntry(
                Box::new(DbusValue::String("description".to_owned())),
                Box::new(DbusValue::Variant(Box::new(DbusValue::String(
                    trigger.to_owned(),
                )))),
            ),
            DbusValue::DictEntry(
                Box::new(DbusValue::String("preferred_trigger".to_owned())),
                Box::new(DbusValue::Variant(Box::new(DbusValue::String(
                    trigger.to_owned(),
                )))),
            ),
        ],
    };
    let shortcuts = DbusValue::Array {
        elem_sig: "(sa{sv})".to_owned(),
        items: vec![DbusValue::Struct(vec![
            DbusValue::String(shortcut_id.to_owned()),
            entry_props,
        ])],
    };
    let options = DbusValue::Array {
        elem_sig: "{sv}".to_owned(),
        items: vec![DbusValue::DictEntry(
            Box::new(DbusValue::String("handle_token".to_owned())),
            Box::new(DbusValue::Variant(Box::new(DbusValue::String(
                handle_token.to_owned(),
            )))),
        )],
    };
    DbusMessage::method_call(
        serial,
        Some(PORTAL_BUS_NAME.to_owned()),
        PORTAL_OBJECT_PATH,
        Some(IFACE_GLOBAL_SHORTCUTS.to_owned()),
        "BindShortcuts",
        "oa(sa{sv})sa{sv}",
        vec![
            DbusValue::ObjectPath(session_handle.to_owned()),
            shortcuts,
            DbusValue::String(String::new()),
            options,
        ],
    )
}

/// Build `org.freedesktop.portal.Session.Close()` for a portal session object path.
#[must_use]
pub fn build_gs_session_close_call(serial: u32, session_handle: &str) -> DbusMessage {
    DbusMessage::method_call(
        serial,
        Some(PORTAL_BUS_NAME.to_owned()),
        session_handle,
        Some(IFACE_SESSION.to_owned()),
        "Close",
        "",
        Vec::new(),
    )
}

/// Build `AddMatch` subscribing to `GlobalShortcuts::Activated` for `session_handle`.
#[must_use]
pub fn build_add_match_gs_activated(serial: u32, session_handle: &str) -> DbusMessage {
    let rule = format!(
        "type='signal',interface='{IFACE_GLOBAL_SHORTCUTS}',path='{PORTAL_OBJECT_PATH}',member='Activated',arg0path='{session_handle}'"
    );
    DbusMessage::method_call(
        serial,
        Some(DBUS_BUS_NAME.to_owned()),
        DBUS_OBJECT_PATH,
        Some(DBUS_BUS_NAME.to_owned()),
        "AddMatch",
        "s",
        vec![DbusValue::String(rule)],
    )
}

/// Build `RemoveMatch` matching [`build_add_match_gs_activated`].
#[must_use]
pub fn build_remove_match_gs_activated(serial: u32, session_handle: &str) -> DbusMessage {
    let rule = format!(
        "type='signal',interface='{IFACE_GLOBAL_SHORTCUTS}',path='{PORTAL_OBJECT_PATH}',member='Activated',arg0path='{session_handle}'"
    );
    DbusMessage::method_call(
        serial,
        Some(DBUS_BUS_NAME.to_owned()),
        DBUS_OBJECT_PATH,
        Some(DBUS_BUS_NAME.to_owned()),
        "RemoveMatch",
        "s",
        vec![DbusValue::String(rule)],
    )
}

/// Decode a `GlobalShortcuts::CreateSession` `Request::Response` signal.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if response code `>= 2` or payload is malformed.
pub fn parse_gs_create_session_response(msg: &DbusMessage) -> Result<Option<String>, FormaError> {
    if msg.msg_type != DbusMessageType::Signal {
        return Err(invalid_op("expected Signal for portal Request::Response"));
    }
    let [DbusValue::Uint32(code), DbusValue::Array { items, .. }] = msg.body.as_slice() else {
        return Err(invalid_op("malformed GlobalShortcuts Response body"));
    };
    match *code {
        0 => {
            for entry in items {
                if let DbusValue::DictEntry(k, v) = entry
                    && let DbusValue::String(key) = k.as_ref()
                    && key == "session_handle"
                {
                    let inner = match v.as_ref() {
                        DbusValue::Variant(b) => b.as_ref(),
                        other => other,
                    };
                    if let DbusValue::String(path) | DbusValue::ObjectPath(path) = inner
                        && is_valid_object_path(path)
                    {
                        return Ok(Some(path.clone()));
                    }
                }
            }
            Err(invalid_op(
                "GlobalShortcuts CreateSession response missing valid session_handle",
            ))
        }
        1 => Ok(None),
        other => Err(invalid_op(format!(
            "GlobalShortcuts CreateSession failed with response code {other}"
        ))),
    }
}

/// Parse an `org.freedesktop.portal.GlobalShortcuts.Activated` signal (`osua{sv}`).
#[must_use]
pub fn parse_gs_activated_signal(msg: &DbusMessage) -> Option<(String, String)> {
    if msg.msg_type != DbusMessageType::Signal
        || msg.interface.as_deref() != Some(IFACE_GLOBAL_SHORTCUTS)
        || msg.member.as_deref() != Some("Activated")
    {
        return None;
    }
    match msg.body.as_slice() {
        [
            DbusValue::ObjectPath(session),
            DbusValue::String(shortcut_id),
            ..,
        ] => Some((session.clone(), shortcut_id.clone())),
        _ => None,
    }
}

/// Invoke XDG Portal `FileChooser.OpenFile`.
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] when `linux-portal` is unavailable or session bus
/// cannot be reached.
pub fn open_file_chooser(req: &FileDialogRequest) -> Result<Option<Vec<String>>, FormaError> {
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        runtime::open_file_chooser(req)
    }
    #[cfg(not(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    )))]
    {
        let _ = req;
        Err(capability_denied(
            PORTAL_EXT,
            "XDG portal requires target_os=linux (non-OHOS) and feature linux-portal",
        ))
    }
}

/// Invoke XDG Portal `FileChooser.SaveFile`.
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] when `linux-portal` is unavailable or session bus
/// cannot be reached, or [`FormaError::InvalidOperation`] if `spec` is invalid.
pub fn save_file_chooser(spec: &SaveFileDialogSpec) -> Result<Option<String>, FormaError> {
    spec.validate()?;
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        runtime::save_file_chooser(spec)
    }
    #[cfg(not(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    )))]
    {
        Err(capability_denied(
            PORTAL_EXT,
            "XDG portal requires target_os=linux (non-OHOS) and feature linux-portal",
        ))
    }
}

/// Send a desktop notification through `org.freedesktop.portal.Notification.AddNotification`.
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] when `linux-portal` is unavailable or session bus
/// cannot be reached, or [`FormaError::InvalidOperation`] if `spec` is invalid.
pub fn add_notification(spec: &NotificationSpec) -> Result<(), FormaError> {
    spec.validate()?;
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        runtime::add_notification(spec)
    }
    #[cfg(not(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    )))]
    {
        Err(capability_denied(
            PORTAL_EXT,
            "XDG portal requires target_os=linux (non-OHOS) and feature linux-portal",
        ))
    }
}

/// Read a setting through `org.freedesktop.portal.Settings.Read`.
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] when `linux-portal` is unavailable or session bus
/// cannot be reached.
pub fn read_setting(
    namespace: &str,
    key: &str,
) -> Result<Option<crate::linux::dbus_wire::DbusValue>, FormaError> {
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        runtime::read_setting(namespace, key)
    }
    #[cfg(not(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    )))]
    {
        let _ = (namespace, key);
        Err(capability_denied(
            PORTAL_EXT,
            "XDG portal requires target_os=linux (non-OHOS) and feature linux-portal",
        ))
    }
}

/// Honest XDG Desktop Portal permission status query (`SPEC-V6-04-R6`).
///
/// Never fabricates [`crate::shell::PermissionStatus::Granted`]; returns
/// [`FormaError::CapabilityDenied`] when the session bus is unreachable or until an app-ID-scoped
/// `org.freedesktop.impl.portal.PermissionStore` client is configured.
///
/// # Errors
/// Always returns [`FormaError::CapabilityDenied`] with an honest diagnostic reason.
pub fn query_permission_status(
    kind: crate::shell::PermissionKind,
) -> Result<crate::shell::PermissionStatus, FormaError> {
    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        if !is_session_bus_reachable() {
            return Err(forma_runtime::capability_denied(
                "permissions",
                format!("XDG portal session bus unreachable for {kind:?} query"),
            ));
        }
        Err(forma_runtime::capability_denied(
            "permissions",
            format!("XDG portal PermissionStore query not configured for {kind:?}"),
        ))
    }
    #[cfg(not(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    )))]
    {
        Err(capability_denied(
            "permissions",
            format!(
                "XDG portal requires target_os=linux (non-OHOS) and feature linux-portal for {kind:?}"
            ),
        ))
    }
}

/// Honest XDG Desktop Portal permission request (`SPEC-V6-04-R6`).
///
/// Delegates to [`query_permission_status`] so unsupported portal prompts never fake `Granted`.
///
/// # Errors
/// Always returns [`FormaError::CapabilityDenied`] with an honest diagnostic reason.
pub fn request_permission_status(
    kind: crate::shell::PermissionKind,
) -> Result<crate::shell::PermissionStatus, FormaError> {
    query_permission_status(kind)
}

#[cfg(all(
    test,
    target_os = "linux",
    not(target_env = "ohos"),
    feature = "linux-portal"
))]
pub(crate) mod mock_bus {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
    use std::sync::mpsc::{Receiver, channel};
    use std::thread::JoinHandle;

    use super::{
        APPEARANCE_NAMESPACE, DbusMessage, DbusMessageType, DbusValue, IFACE_SETTINGS,
        KEY_COLOR_SCHEME, KEY_CONTRAST, KEY_REDUCED_MOTION, PORTAL_OBJECT_PATH,
    };
    use crate::linux::dbus_wire::transport::{FrameReader, ReadOutcome};

    static MOCK_COUNTER: AtomicU64 = AtomicU64::new(0);

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum MockBusMode {
        SettingsOk,
        SettingsNoReducedMotion,
        ServiceUnknown,
        AddMatchError,
        Blackhole,
        Listener,
        ReducedMotion(Option<u32>),
    }

    pub(crate) fn setting_changed_msg(
        serial: u32,
        namespace: &str,
        key: &str,
        val: u32,
    ) -> DbusMessage {
        DbusMessage {
            msg_type: DbusMessageType::Signal,
            flags: 0,
            serial,
            path: Some(PORTAL_OBJECT_PATH.to_owned()),
            interface: Some(IFACE_SETTINGS.to_owned()),
            member: Some("SettingChanged".to_owned()),
            error_name: None,
            reply_serial: None,
            destination: None,
            sender: Some(":1.9".to_owned()),
            signature: "ssv".to_owned(),
            body: vec![
                DbusValue::String(namespace.to_owned()),
                DbusValue::String(key.to_owned()),
                DbusValue::Variant(Box::new(DbusValue::Uint32(val))),
            ],
        }
    }

    pub(crate) struct MockPortalBus {
        pub(crate) addr: String,
        dir: PathBuf,
        accepts: Arc<AtomicUsize>,
        reads: Arc<AtomicUsize>,
        peer_rx: Receiver<UnixStream>,
        handle: Option<JoinHandle<()>>,
    }

    impl MockPortalBus {
        pub(crate) fn start(mode: MockBusMode) -> Self {
            let id = MOCK_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir =
                std::env::temp_dir().join(format!("forma-portal-mock-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let sock = dir.join("bus.sock");
            let listener = UnixListener::bind(&sock).unwrap();
            let addr = format!("unix:path={}", sock.display());
            let accepts = Arc::new(AtomicUsize::new(0));
            let reads = Arc::new(AtomicUsize::new(0));
            let (peer_tx, peer_rx) = channel();
            let accepts_bg = Arc::clone(&accepts);
            let reads_bg = Arc::clone(&reads);

            let handle = std::thread::spawn(move || {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                accepts_bg.fetch_add(1, Ordering::Relaxed);
                if mode == MockBusMode::Blackhole {
                    let _hold = stream;
                    std::thread::sleep(std::time::Duration::from_millis(600));
                    return;
                }
                let read_line_unbuffered = |s: &mut UnixStream| -> bool {
                    let mut byte = [0u8; 1];
                    loop {
                        match s.read(&mut byte) {
                            Ok(1) if byte[0] == b'\n' => return true,
                            Ok(1) => {}
                            _ => return false,
                        }
                    }
                };
                let mut stream = stream;
                // Read SASL lines strictly byte-by-byte so pipelined Hello bytes are never buffered away.
                if !read_line_unbuffered(&mut stream) {
                    return;
                }
                if stream.write_all(b"OK 0123456789abcdef\r\n").is_err() {
                    return;
                }
                if !read_line_unbuffered(&mut stream) {
                    return;
                }
                let mut frame_reader = FrameReader::new();
                loop {
                    match frame_reader.poll_frame(&mut stream) {
                        Ok(Some(msg)) => {
                            let reply = match msg.member.as_deref() {
                                Some("Hello") => DbusMessage {
                                    msg_type: DbusMessageType::MethodReturn,
                                    flags: 0,
                                    serial: 1,
                                    path: None,
                                    interface: None,
                                    member: None,
                                    error_name: None,
                                    reply_serial: Some(msg.serial),
                                    destination: None,
                                    sender: Some("org.freedesktop.DBus".to_owned()),
                                    signature: "s".to_owned(),
                                    body: vec![DbusValue::String(":1.42".to_owned())],
                                },
                                Some("AddMatch") if mode == MockBusMode::AddMatchError => {
                                    DbusMessage {
                                        msg_type: DbusMessageType::Error,
                                        flags: 0,
                                        serial: 2,
                                        path: None,
                                        interface: None,
                                        member: None,
                                        error_name: Some(
                                            "org.freedesktop.DBus.Error.AccessDenied".to_owned(),
                                        ),
                                        reply_serial: Some(msg.serial),
                                        destination: None,
                                        sender: Some("org.freedesktop.DBus".to_owned()),
                                        signature: "s".to_owned(),
                                        body: vec![DbusValue::String("denied".to_owned())],
                                    }
                                }
                                Some("AddMatch") => {
                                    let ret = DbusMessage {
                                        msg_type: DbusMessageType::MethodReturn,
                                        flags: 0,
                                        serial: 2,
                                        path: None,
                                        interface: None,
                                        member: None,
                                        error_name: None,
                                        reply_serial: Some(msg.serial),
                                        destination: None,
                                        sender: Some("org.freedesktop.DBus".to_owned()),
                                        signature: String::new(),
                                        body: Vec::new(),
                                    };
                                    let _ = stream.write_all(&ret.encode().unwrap());
                                    if mode == MockBusMode::Listener {
                                        let _ = peer_tx.send(stream);
                                        return;
                                    }
                                    continue;
                                }
                                Some("Read") => {
                                    reads_bg.fetch_add(1, Ordering::Relaxed);
                                    if mode == MockBusMode::ServiceUnknown {
                                        DbusMessage {
                                            msg_type: DbusMessageType::Error,
                                            flags: 0,
                                            serial: 3,
                                            path: None,
                                            interface: None,
                                            member: None,
                                            error_name: Some(
                                                "org.freedesktop.DBus.Error.ServiceUnknown"
                                                    .to_owned(),
                                            ),
                                            reply_serial: Some(msg.serial),
                                            destination: None,
                                            sender: Some("org.freedesktop.DBus".to_owned()),
                                            signature: "s".to_owned(),
                                            body: vec![DbusValue::String(
                                                "portal missing".to_owned(),
                                            )],
                                        }
                                    } else if let MockBusMode::ReducedMotion(maybe_val) = mode {
                                        match maybe_val {
                                            Some(val) => DbusMessage {
                                                msg_type: DbusMessageType::MethodReturn,
                                                flags: 0,
                                                serial: 3,
                                                path: None,
                                                interface: None,
                                                member: None,
                                                error_name: None,
                                                reply_serial: Some(msg.serial),
                                                destination: None,
                                                sender: Some(":1.9".to_owned()),
                                                signature: "v".to_owned(),
                                                body: vec![DbusValue::Variant(Box::new(
                                                    DbusValue::Uint32(val),
                                                ))],
                                            },
                                            None => DbusMessage {
                                                msg_type: DbusMessageType::Error,
                                                flags: 0,
                                                serial: 3,
                                                path: None,
                                                interface: None,
                                                member: None,
                                                error_name: Some(
                                                    "org.freedesktop.portal.Error.NotFound"
                                                        .to_owned(),
                                                ),
                                                reply_serial: Some(msg.serial),
                                                destination: None,
                                                sender: Some(":1.9".to_owned()),
                                                signature: "s".to_owned(),
                                                body: vec![DbusValue::String(
                                                    "key absent".to_owned(),
                                                )],
                                            },
                                        }
                                    } else if mode == MockBusMode::SettingsNoReducedMotion
                                        && matches!(
                                            msg.body.as_slice(),
                                            [DbusValue::String(ns), DbusValue::String(k)]
                                                if ns == APPEARANCE_NAMESPACE && k == KEY_REDUCED_MOTION
                                        )
                                    {
                                        DbusMessage {
                                            msg_type: DbusMessageType::Error,
                                            flags: 0,
                                            serial: 3,
                                            path: None,
                                            interface: None,
                                            member: None,
                                            error_name: Some(
                                                "org.freedesktop.portal.Error.NotFound".to_owned(),
                                            ),
                                            reply_serial: Some(msg.serial),
                                            destination: None,
                                            sender: Some(":1.9".to_owned()),
                                            signature: "s".to_owned(),
                                            body: vec![DbusValue::String("key absent".to_owned())],
                                        }
                                    } else {
                                        let val = match msg.body.as_slice() {
                                            [DbusValue::String(ns), DbusValue::String(k)]
                                                if ns == APPEARANCE_NAMESPACE
                                                    && k == KEY_COLOR_SCHEME =>
                                            {
                                                1u32
                                            }
                                            [DbusValue::String(ns), DbusValue::String(k)]
                                                if ns == APPEARANCE_NAMESPACE
                                                    && k == KEY_CONTRAST =>
                                            {
                                                1u32
                                            }
                                            [DbusValue::String(ns), DbusValue::String(k)]
                                                if ns == APPEARANCE_NAMESPACE
                                                    && k == KEY_REDUCED_MOTION =>
                                            {
                                                1u32
                                            }
                                            _ => 0u32,
                                        };
                                        DbusMessage {
                                            msg_type: DbusMessageType::MethodReturn,
                                            flags: 0,
                                            serial: 3,
                                            path: None,
                                            interface: None,
                                            member: None,
                                            error_name: None,
                                            reply_serial: Some(msg.serial),
                                            destination: None,
                                            sender: Some(":1.9".to_owned()),
                                            signature: "v".to_owned(),
                                            body: vec![DbusValue::Variant(Box::new(
                                                DbusValue::Uint32(val),
                                            ))],
                                        }
                                    }
                                }
                                _ => continue,
                            };
                            if stream.write_all(&reply.encode().unwrap()).is_err() {
                                return;
                            }
                        }
                        Ok(None) => continue,
                        Err(ReadOutcome::Disconnected | ReadOutcome::ProtocolError) => return,
                    }
                }
            });
            Self {
                addr,
                dir,
                accepts,
                reads,
                peer_rx,
                handle: Some(handle),
            }
        }

        pub(crate) fn accept_count(&self) -> usize {
            self.accepts.load(Ordering::Relaxed)
        }

        pub(crate) fn read_count(&self) -> usize {
            self.reads.load(Ordering::Relaxed)
        }

        pub(crate) fn take_peer(&self) -> UnixStream {
            self.peer_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap()
        }
    }

    impl Drop for MockPortalBus {
        fn drop(&mut self) {
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn response_signal(path: &str, code: u32, uris: Vec<&str>) -> DbusMessage {
        let mut results = Vec::new();
        if !uris.is_empty() {
            results.push(DbusValue::DictEntry(
                Box::new(DbusValue::String("uris".to_owned())),
                Box::new(DbusValue::Variant(Box::new(DbusValue::Array {
                    elem_sig: "s".to_owned(),
                    items: uris
                        .into_iter()
                        .map(|u| DbusValue::String(u.to_owned()))
                        .collect(),
                }))),
            ));
        }
        DbusMessage {
            msg_type: DbusMessageType::Signal,
            flags: 0,
            serial: 99,
            path: Some(path.to_owned()),
            interface: Some(IFACE_REQUEST.to_owned()),
            member: Some("Response".to_owned()),
            error_name: None,
            reply_serial: None,
            destination: None,
            sender: Some(":1.7".to_owned()),
            signature: "ua{sv}".to_owned(),
            body: vec![
                DbusValue::Uint32(code),
                DbusValue::Array {
                    elem_sig: "{sv}".to_owned(),
                    items: results,
                },
            ],
        }
    }

    #[test]
    fn portal_add_match_before_file_chooser_and_response_roundtrip() {
        let path = expected_request_path(":1.42", "formaui_123_1").unwrap();
        assert_eq!(
            path,
            "/org/freedesktop/portal/desktop/request/1_42/formaui_123_1"
        );
        assert!(expected_request_path(":1.42", "bad-token!").is_err());

        let add = build_add_match_request_response(2, &path);
        assert_eq!(add.member.as_deref(), Some("AddMatch"));
        let add_bytes = add.encode().unwrap();
        let add_decoded = DbusMessage::decode(&add_bytes).unwrap();
        assert_eq!(add_decoded.serial, 2);
        match add_decoded.body.as_slice() {
            [DbusValue::String(rule)] => {
                assert!(rule.contains("interface='org.freedesktop.portal.Request'"));
                assert!(rule.contains(&format!("path='{path}'")));
                assert!(rule.contains("member='Response'"));
            }
            other => panic!("unexpected AddMatch body: {other:?}"),
        }

        let open_msg = build_open_file_call(
            3,
            &FileDialogRequest {
                title: "Open".to_owned(),
                allow_multiple: true,
                extensions: vec![".png".to_owned(), "jpg".to_owned()],
            },
            "formaui_123_1",
        );
        let open_bytes = open_msg.encode().unwrap();
        let open_decoded = DbusMessage::decode(&open_bytes).unwrap();
        assert_eq!(open_decoded.member.as_deref(), Some("OpenFile"));
        assert!(open_decoded.serial > add_decoded.serial);

        let save_msg = build_save_file_call(
            3,
            &SaveFileDialogSpec {
                title: "Save".to_owned(),
                default_name: Some("report.txt".to_owned()),
                default_dir: Some("/tmp".to_owned()),
                extensions: vec!["txt".to_owned()],
                overwrite_prompt: true,
            },
            "formaui_123_1",
        );
        let save_decoded = DbusMessage::decode(&save_msg.encode().unwrap()).unwrap();
        assert_eq!(save_decoded.member.as_deref(), Some("SaveFile"));

        // Response codes 0, 1, 2
        let ok_sig = response_signal(&path, 0, vec!["file:///tmp/a%20b.txt", "file:///tmp/c.rs"]);
        let ok_decoded = DbusMessage::decode(&ok_sig.encode().unwrap()).unwrap();
        assert_eq!(
            parse_request_response_uris(&ok_decoded).unwrap(),
            Some(vec!["/tmp/a b.txt".to_owned(), "/tmp/c.rs".to_owned()])
        );

        let cancel_sig = response_signal(&path, 1, Vec::new());
        assert_eq!(parse_request_response_uris(&cancel_sig).unwrap(), None);

        let fail_sig = response_signal(&path, 2, Vec::new());
        assert!(parse_request_response_uris(&fail_sig).is_err());

        // RemoveMatch cleanup
        let remove = build_remove_match_request_response(4, &path);
        let rem_decoded = DbusMessage::decode(&remove.encode().unwrap()).unwrap();
        assert_eq!(rem_decoded.member.as_deref(), Some("RemoveMatch"));

        // Notification & Settings builders
        let notif = build_add_notification_call(
            5,
            &NotificationSpec {
                id: "n1".to_owned(),
                title: "Done".to_owned(),
                body: "Build passed".to_owned(),
                subtitle: None,
                silent: true,
            },
        );
        assert_eq!(
            DbusMessage::decode(&notif.encode().unwrap())
                .unwrap()
                .member
                .as_deref(),
            Some("AddNotification")
        );
        let setting = build_settings_read_call(6, "org.freedesktop.appearance", "color-scheme");
        assert_eq!(
            DbusMessage::decode(&setting.encode().unwrap())
                .unwrap()
                .member
                .as_deref(),
            Some("Read")
        );
    }

    #[cfg(unix)]
    #[test]
    fn is_session_bus_reachable_rejects_regular_file() {
        let dir = std::env::temp_dir().join(format!("forma-portal-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let regular = dir.join("not-a-socket");
        std::fs::write(&regular, b"x").unwrap();
        let addr = format!("unix:path={}", regular.display());
        let parsed = parse_dbus_unix_path_for(&addr, PORTAL_EXT).unwrap();
        use std::os::unix::fs::FileTypeExt;
        assert!(!std::fs::metadata(parsed).unwrap().file_type().is_socket());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn portal_appearance_decodes_color_scheme_contrast_and_deduplicates() {
        assert_eq!(decode_color_scheme_setting(&DbusValue::Uint32(0)), None);
        assert_eq!(
            decode_color_scheme_setting(&DbusValue::Variant(Box::new(DbusValue::Uint32(1)))),
            Some(forma_kernel::ColorScheme::Dark)
        );
        assert_eq!(
            decode_color_scheme_setting(&DbusValue::Variant(Box::new(DbusValue::Variant(
                Box::new(DbusValue::Uint32(2)),
            )))),
            Some(forma_kernel::ColorScheme::Light)
        );
        let deep = DbusValue::Variant(Box::new(DbusValue::Variant(Box::new(DbusValue::Variant(
            Box::new(DbusValue::Variant(Box::new(DbusValue::Variant(Box::new(
                DbusValue::Uint32(1),
            ))))),
        )))));
        assert_eq!(decode_color_scheme_setting(&deep), None);
        assert_eq!(
            decode_contrast_setting(&DbusValue::Uint32(1)),
            Some(forma_kernel::ContrastMode::High)
        );
        assert_eq!(
            decode_contrast_setting(&DbusValue::Uint32(0)),
            Some(forma_kernel::ContrastMode::Standard)
        );

        let add = build_add_match_settings_changed(7);
        let decoded = DbusMessage::decode(&add.encode().unwrap()).unwrap();
        assert_eq!(decoded.member.as_deref(), Some("AddMatch"));

        let sig = DbusMessage {
            msg_type: DbusMessageType::Signal,
            flags: 0,
            serial: 8,
            path: Some(PORTAL_OBJECT_PATH.to_owned()),
            interface: Some(IFACE_SETTINGS.to_owned()),
            member: Some("SettingChanged".to_owned()),
            error_name: None,
            reply_serial: None,
            destination: None,
            sender: Some(":1.9".to_owned()),
            signature: "ssv".to_owned(),
            body: vec![
                DbusValue::String(APPEARANCE_NAMESPACE.to_owned()),
                DbusValue::String(KEY_COLOR_SCHEME.to_owned()),
                DbusValue::Variant(Box::new(DbusValue::Uint32(1))),
            ],
        };
        let ev = parse_setting_changed_signal(&sig).unwrap();
        assert_eq!(
            ev,
            PortalAppearanceEvent::ColorScheme(forma_kernel::ColorScheme::Dark)
        );

        let mut provider = forma_runtime::ThemeProvider::new(
            forma_runtime::Platform::LinuxGnome,
            forma_kernel::ColorScheme::Light,
            forma_kernel::ContrastMode::Standard,
        );
        assert!(apply_portal_appearance_event(&mut provider, ev));
        assert_eq!(provider.recompute_count(), 2);
        assert!(!apply_portal_appearance_event(&mut provider, ev));
        assert_eq!(provider.recompute_count(), 2);

        let wrong_ns = DbusMessage {
            body: vec![
                DbusValue::String("org.gnome.desktop.interface".to_owned()),
                DbusValue::String(KEY_COLOR_SCHEME.to_owned()),
                DbusValue::Variant(Box::new(DbusValue::Uint32(1))),
            ],
            ..sig.clone()
        };
        assert_eq!(parse_setting_changed_signal(&wrong_ns), None);
        assert_eq!(parse_setting_changed_signal(&add), None);
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    #[test]
    fn portal_appearance_read_and_listener_handle_live_signals_service_unknown_and_disconnect() {
        use std::io::Write;
        use std::time::{Duration, Instant};

        use super::mock_bus::{MockBusMode, MockPortalBus, setting_changed_msg};
        use super::runtime::{read_appearance_settings_at, read_appearance_settings_at_until};

        // 1. Single-connection read_appearance_settings_at returns (Dark, High).
        let srv_ok = MockPortalBus::start(MockBusMode::SettingsOk);
        let snap = read_appearance_settings_at(&srv_ok.addr).unwrap();
        assert_eq!(
            snap,
            (
                Some(forma_kernel::ColorScheme::Dark),
                Some(forma_kernel::ContrastMode::High)
            )
        );
        assert_eq!(srv_ok.accept_count(), 1);
        assert_eq!(srv_ok.read_count(), 2);

        // 2. ServiceUnknown short-circuits contrast read and returns Ok((None, None)).
        let srv_missing = MockPortalBus::start(MockBusMode::ServiceUnknown);
        assert_eq!(
            read_appearance_settings_at(&srv_missing.addr).unwrap(),
            (None, None)
        );
        assert_eq!(srv_missing.accept_count(), 1);
        assert_eq!(srv_missing.read_count(), 1);

        // 3. Nonexistent socket returns CapabilityDenied.
        assert!(matches!(
            read_appearance_settings_at("unix:path=/nonexistent/forma-portal.sock"),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // 4. Shared deadline clamps socket I/O well below HANDSHAKE_IO_TIMEOUT (500ms).
        let srv_hang = MockPortalBus::start(MockBusMode::Blackhole);
        let start = Instant::now();
        let short_deadline = start + Duration::from_millis(120);
        assert!(matches!(
            read_appearance_settings_at_until(&srv_hang.addr, short_deadline),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert!(
            start.elapsed() < Duration::from_millis(450),
            "deadline clamp overshot: {:?}",
            start.elapsed()
        );

        // 5. AddMatch returning D-Bus Error yields Err(CapabilityDenied).
        let srv_deny = MockPortalBus::start(MockBusMode::AddMatchError);
        assert!(matches!(
            PortalAppearanceListener::connect_address(&srv_deny.addr),
            Err(FormaError::CapabilityDenied { .. })
        ));

        // 6. Live listener: idle WouldBlock, partial frame split across two writes,
        //    wrong-namespace signal ignored, corrupt frame -> ProtocolError & disconnect,
        //    and clean peer EOF disconnect.
        let srv_live = MockPortalBus::start(MockBusMode::Listener);
        let mut listener = PortalAppearanceListener::connect_address(&srv_live.addr).unwrap();
        assert!(listener.is_connected());
        let mut peer = srv_live.take_peer();
        assert!(listener.poll_messages().is_empty());

        let sig_bytes = setting_changed_msg(10, APPEARANCE_NAMESPACE, KEY_COLOR_SCHEME, 2)
            .encode()
            .unwrap();
        let mid = sig_bytes.len() / 2;
        peer.write_all(&sig_bytes[..mid]).unwrap();
        assert!(
            listener.poll_messages().is_empty(),
            "partial frame must return empty on WouldBlock"
        );
        peer.write_all(&sig_bytes[mid..]).unwrap();
        let msgs = listener.poll_messages();
        assert_eq!(msgs.len(), 1);
        assert_eq!(
            parse_setting_changed_signal(&msgs[0]),
            Some(PortalAppearanceEvent::ColorScheme(
                forma_kernel::ColorScheme::Light
            ))
        );

        let wrong_bytes =
            setting_changed_msg(11, "org.gnome.desktop.interface", KEY_COLOR_SCHEME, 1)
                .encode()
                .unwrap();
        peer.write_all(&wrong_bytes).unwrap();
        let wrong_msgs = listener.poll_messages();
        assert_eq!(wrong_msgs.len(), 1);
        assert_eq!(parse_setting_changed_signal(&wrong_msgs[0]), None);
        assert!(listener.poll_messages().is_empty());

        // EOF disconnects cleanly.
        drop(peer);
        assert!(listener.poll_messages().is_empty());
        assert!(!listener.is_connected());

        // Corrupt frame triggers ProtocolError and sets is_connected() == false.
        let srv_corrupt = MockPortalBus::start(MockBusMode::Listener);
        let mut bad_listener =
            PortalAppearanceListener::connect_address(&srv_corrupt.addr).unwrap();
        let mut bad_peer = srv_corrupt.take_peer();
        bad_peer.write_all(&[0xFF; 16]).unwrap();
        assert!(bad_listener.poll_messages().is_empty());
        assert!(!bad_listener.is_connected());
    }

    #[test]
    fn portal_global_shortcuts_trigger_conversion_and_activation_decode() {
        assert_eq!(shortcut_to_xdg_trigger("Ctrl+Alt+K").unwrap(), "CTRL+ALT+k");
        assert_eq!(
            shortcut_to_xdg_trigger("Super+Shift+F12").unwrap(),
            "LOGO+SHIFT+F12"
        );
        assert_eq!(
            shortcut_to_xdg_trigger("Cmd+Escape").unwrap(),
            "LOGO+Escape"
        );
        assert!(shortcut_to_xdg_trigger("").is_err());
        assert!(shortcut_to_xdg_trigger("K").is_err());
        assert!(shortcut_to_xdg_trigger("Ctrl+InvalidKey").is_err());

        let create_msg = build_gs_create_session_call(2, "tok_1", "sess_1");
        assert_eq!(
            create_msg.interface.as_deref(),
            Some(IFACE_GLOBAL_SHORTCUTS)
        );
        assert_eq!(create_msg.member.as_deref(), Some("CreateSession"));

        let ok_resp = DbusMessage::signal(
            3,
            "/org/freedesktop/portal/desktop/request/1_1/tok_1",
            IFACE_REQUEST,
            "Response",
            "ua{sv}",
            vec![
                DbusValue::Uint32(0),
                DbusValue::Array {
                    elem_sig: "{sv}".to_owned(),
                    items: vec![DbusValue::DictEntry(
                        Box::new(DbusValue::String("session_handle".to_owned())),
                        Box::new(DbusValue::Variant(Box::new(DbusValue::String(
                            "/org/freedesktop/portal/desktop/session/1_1/sess_1".to_owned(),
                        )))),
                    )],
                },
            ],
        );
        assert_eq!(
            parse_gs_create_session_response(&ok_resp).unwrap(),
            Some("/org/freedesktop/portal/desktop/session/1_1/sess_1".to_owned())
        );

        let cancel_resp = DbusMessage::signal(
            4,
            "/org/freedesktop/portal/desktop/request/1_1/tok_1",
            IFACE_REQUEST,
            "Response",
            "ua{sv}",
            vec![
                DbusValue::Uint32(1),
                DbusValue::Array {
                    elem_sig: "{sv}".to_owned(),
                    items: Vec::new(),
                },
            ],
        );
        assert_eq!(
            parse_gs_create_session_response(&cancel_resp).unwrap(),
            None
        );

        let err_resp = DbusMessage::signal(
            5,
            "/org/freedesktop/portal/desktop/request/1_1/tok_1",
            IFACE_REQUEST,
            "Response",
            "ua{sv}",
            vec![
                DbusValue::Uint32(2),
                DbusValue::Array {
                    elem_sig: "{sv}".to_owned(),
                    items: Vec::new(),
                },
            ],
        );
        assert!(parse_gs_create_session_response(&err_resp).is_err());

        let activated = DbusMessage::signal(
            6,
            PORTAL_OBJECT_PATH,
            IFACE_GLOBAL_SHORTCUTS,
            "Activated",
            "osua{sv}",
            vec![
                DbusValue::ObjectPath(
                    "/org/freedesktop/portal/desktop/session/1_1/sess_1".to_owned(),
                ),
                DbusValue::String("hk_1".to_owned()),
                DbusValue::Uint32(0),
                DbusValue::Array {
                    elem_sig: "{sv}".to_owned(),
                    items: Vec::new(),
                },
            ],
        );
        assert_eq!(
            parse_gs_activated_signal(&activated),
            Some((
                "/org/freedesktop/portal/desktop/session/1_1/sess_1".to_owned(),
                "hk_1".to_owned(),
            ))
        );
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    #[test]
    fn portal_global_shortcuts_bind_cancel_returns_capability_denied() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixListener;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::thread;

        use crate::linux::dbus_wire::transport::{FrameReader, ReadOutcome};

        static CTR: AtomicU64 = AtomicU64::new(0);
        let seq = CTR.fetch_add(1, Ordering::Relaxed);
        let sock_path =
            std::env::temp_dir().join(format!("forma-gs-cancel-{}-{seq}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock_path);
        let listener = UnixListener::bind(&sock_path).unwrap();
        let addr = format!("unix:path={}", sock_path.display());
        let path_clone = sock_path.clone();

        let srv = thread::spawn(move || {
            fn read_line(stream: &mut std::os::unix::net::UnixStream) -> Vec<u8> {
                let mut out = Vec::new();
                let mut b = [0u8; 1];
                while stream.read_exact(&mut b).is_ok() {
                    out.push(b[0]);
                    if b[0] == b'\n' {
                        break;
                    }
                }
                out
            }

            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_millis(500)))
                .unwrap();
            let _ = read_line(&mut stream);
            stream.write_all(b"OK 0123456789abcdef\r\n").unwrap();
            assert_eq!(read_line(&mut stream), b"BEGIN\r\n");

            let mut reader = FrameReader::new();
            let mut out_serial = 100u32;
            let mut last_req_path = String::new();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while std::time::Instant::now() < deadline {
                match reader.poll_frame(&mut stream) {
                    Ok(None) => continue,
                    Ok(Some(msg)) => {
                        let member = msg.member.as_deref().unwrap_or("");
                        match member {
                            "Hello" => {
                                let rep = DbusMessage::method_return(
                                    out_serial,
                                    msg.serial,
                                    None,
                                    "s",
                                    vec![DbusValue::String(":1.5".to_owned())],
                                );
                                out_serial += 1;
                                stream.write_all(&rep.encode().unwrap()).unwrap();
                            }
                            "AddMatch" => {
                                if let Some(DbusValue::String(rule)) = msg.body.first()
                                    && let Some(pos) = rule.find("path='")
                                {
                                    let rest = &rule[pos + 6..];
                                    if let Some(end) = rest.find('\'') {
                                        last_req_path = rest[..end].to_owned();
                                    }
                                }
                                let rep = DbusMessage::method_return(
                                    out_serial,
                                    msg.serial,
                                    None,
                                    "",
                                    Vec::new(),
                                );
                                out_serial += 1;
                                stream.write_all(&rep.encode().unwrap()).unwrap();
                            }
                            "CreateSession" => {
                                let rep = DbusMessage::method_return(
                                    out_serial,
                                    msg.serial,
                                    None,
                                    "o",
                                    vec![DbusValue::ObjectPath(last_req_path.clone())],
                                );
                                out_serial += 1;
                                stream.write_all(&rep.encode().unwrap()).unwrap();
                                let sig = DbusMessage::signal(
                                    out_serial,
                                    last_req_path.clone(),
                                    IFACE_REQUEST,
                                    "Response",
                                    "ua{sv}",
                                    vec![
                                        DbusValue::Uint32(0),
                                        DbusValue::Array {
                                            elem_sig: "{sv}".to_owned(),
                                            items: vec![DbusValue::DictEntry(
                                                Box::new(DbusValue::String(
                                                    "session_handle".to_owned(),
                                                )),
                                                Box::new(DbusValue::Variant(Box::new(
                                                    DbusValue::String(
                                                        "/org/freedesktop/portal/desktop/session/1_5/s1"
                                                            .to_owned(),
                                                    ),
                                                ))),
                                            )],
                                        },
                                    ],
                                );
                                out_serial += 1;
                                stream.write_all(&sig.encode().unwrap()).unwrap();
                            }
                            "BindShortcuts" => {
                                let rep = DbusMessage::method_return(
                                    out_serial,
                                    msg.serial,
                                    None,
                                    "o",
                                    vec![DbusValue::ObjectPath(last_req_path.clone())],
                                );
                                out_serial += 1;
                                stream.write_all(&rep.encode().unwrap()).unwrap();
                                // User cancels BindShortcuts (response code = 1).
                                let sig = DbusMessage::signal(
                                    out_serial,
                                    last_req_path.clone(),
                                    IFACE_REQUEST,
                                    "Response",
                                    "ua{sv}",
                                    vec![
                                        DbusValue::Uint32(1),
                                        DbusValue::Array {
                                            elem_sig: "{sv}".to_owned(),
                                            items: Vec::new(),
                                        },
                                    ],
                                );
                                stream.write_all(&sig.encode().unwrap()).unwrap();
                                break;
                            }
                            _ => {}
                        }
                    }
                    Err(ReadOutcome::Disconnected | ReadOutcome::ProtocolError) => break,
                }
            }
            let _ = std::fs::remove_file(&path_clone);
        });

        let err = match PortalGlobalShortcutHandle::register_address(
            &addr,
            "hk_1".to_owned(),
            "Ctrl+Alt+K",
        ) {
            Ok(_) => panic!("cancelled BindShortcuts must return CapabilityDenied"),
            Err(err) => err,
        };
        assert!(matches!(err, FormaError::CapabilityDenied { .. }));
        srv.join().unwrap();
        let _ = std::fs::remove_file(&sock_path);
    }

    #[test]
    fn portal_reduced_motion_decodes_known_values_and_absent_key() {
        assert_eq!(KEY_REDUCED_MOTION, "reduced-motion");
        assert_eq!(
            decode_reduced_motion_setting(&DbusValue::Uint32(1)),
            Some(true)
        );
        assert_eq!(
            decode_reduced_motion_setting(&DbusValue::Uint32(0)),
            Some(false)
        );
        assert_eq!(
            decode_reduced_motion_setting(&DbusValue::Variant(Box::new(DbusValue::Uint32(1)))),
            Some(true)
        );
        assert_eq!(
            decode_reduced_motion_setting(&DbusValue::Variant(Box::new(DbusValue::Uint32(0)))),
            Some(false)
        );
        assert_eq!(decode_reduced_motion_setting(&DbusValue::Uint32(2)), None);
        assert_eq!(
            decode_reduced_motion_setting(&DbusValue::String("1".to_owned())),
            None
        );
        let deep = DbusValue::Variant(Box::new(DbusValue::Variant(Box::new(DbusValue::Variant(
            Box::new(DbusValue::Variant(Box::new(DbusValue::Variant(Box::new(
                DbusValue::Uint32(1),
            ))))),
        )))));
        assert_eq!(decode_reduced_motion_setting(&deep), None);

        let sig_on = DbusMessage {
            msg_type: DbusMessageType::Signal,
            flags: 0,
            serial: 1,
            path: Some(PORTAL_OBJECT_PATH.to_owned()),
            interface: Some(IFACE_SETTINGS.to_owned()),
            member: Some("SettingChanged".to_owned()),
            error_name: None,
            reply_serial: None,
            destination: None,
            sender: Some(":1.9".to_owned()),
            signature: "ssv".to_owned(),
            body: vec![
                DbusValue::String(APPEARANCE_NAMESPACE.to_owned()),
                DbusValue::String(KEY_REDUCED_MOTION.to_owned()),
                DbusValue::Variant(Box::new(DbusValue::Uint32(1))),
            ],
        };
        assert_eq!(
            parse_setting_changed_signal(&sig_on),
            Some(PortalAppearanceEvent::ReducedMotion(true))
        );
        let sig_off = DbusMessage {
            body: vec![
                DbusValue::String(APPEARANCE_NAMESPACE.to_owned()),
                DbusValue::String(KEY_REDUCED_MOTION.to_owned()),
                DbusValue::Variant(Box::new(DbusValue::Uint32(0))),
            ],
            ..sig_on.clone()
        };
        assert_eq!(
            parse_setting_changed_signal(&sig_off),
            Some(PortalAppearanceEvent::ReducedMotion(false))
        );
        let sig_unknown = DbusMessage {
            body: vec![
                DbusValue::String(APPEARANCE_NAMESPACE.to_owned()),
                DbusValue::String(KEY_REDUCED_MOTION.to_owned()),
                DbusValue::Variant(Box::new(DbusValue::Uint32(2))),
            ],
            ..sig_on.clone()
        };
        assert_eq!(parse_setting_changed_signal(&sig_unknown), None);
        let sig_missing_val = DbusMessage {
            body: vec![
                DbusValue::String(APPEARANCE_NAMESPACE.to_owned()),
                DbusValue::String(KEY_REDUCED_MOTION.to_owned()),
            ],
            ..sig_on
        };
        assert_eq!(parse_setting_changed_signal(&sig_missing_val), None);

        let mut provider = forma_runtime::ThemeProvider::new(
            forma_runtime::Platform::LinuxGnome,
            forma_kernel::ColorScheme::Light,
            forma_kernel::ContrastMode::Standard,
        );
        assert!(!apply_portal_appearance_event(
            &mut provider,
            PortalAppearanceEvent::ReducedMotion(true),
        ));

        #[cfg(all(
            target_os = "linux",
            not(target_env = "ohos"),
            feature = "linux-portal"
        ))]
        {
            use super::mock_bus::{MockBusMode, MockPortalBus};
            use super::runtime::{
                appearance_deadline, read_appearance_with_reduced_motion_at_until,
                read_reduced_motion_setting_at_until,
            };

            let srv_on = MockPortalBus::start(MockBusMode::ReducedMotion(Some(1)));
            assert_eq!(
                read_reduced_motion_setting_at_until(&srv_on.addr, appearance_deadline()).unwrap(),
                Some(true)
            );
            let srv_off = MockPortalBus::start(MockBusMode::ReducedMotion(Some(0)));
            assert_eq!(
                read_reduced_motion_setting_at_until(&srv_off.addr, appearance_deadline()).unwrap(),
                Some(false)
            );
            let srv_missing = MockPortalBus::start(MockBusMode::ReducedMotion(None));
            assert_eq!(
                read_reduced_motion_setting_at_until(&srv_missing.addr, appearance_deadline())
                    .unwrap(),
                None
            );

            // Single-connection 3-key appearance + reduced-motion read.
            let srv_all = MockPortalBus::start(MockBusMode::SettingsOk);
            assert_eq!(
                read_appearance_with_reduced_motion_at_until(&srv_all.addr, appearance_deadline())
                    .unwrap(),
                (
                    Some(forma_kernel::ColorScheme::Dark),
                    Some(forma_kernel::ContrastMode::High),
                    Some(true),
                )
            );
            assert_eq!(srv_all.accept_count(), 1);
            assert_eq!(srv_all.read_count(), 3);

            // Absent reduced-motion key yields None while retaining scheme + contrast on one connection.
            let srv_no_rm = MockPortalBus::start(MockBusMode::SettingsNoReducedMotion);
            assert_eq!(
                read_appearance_with_reduced_motion_at_until(
                    &srv_no_rm.addr,
                    appearance_deadline()
                )
                .unwrap(),
                (
                    Some(forma_kernel::ColorScheme::Dark),
                    Some(forma_kernel::ContrastMode::High),
                    None,
                )
            );
            assert_eq!(srv_no_rm.accept_count(), 1);
            assert_eq!(srv_no_rm.read_count(), 3);

            // ServiceUnknown short-circuits after color-scheme on one connection.
            let srv_unknown = MockPortalBus::start(MockBusMode::ServiceUnknown);
            assert_eq!(
                read_appearance_with_reduced_motion_at_until(
                    &srv_unknown.addr,
                    appearance_deadline()
                )
                .unwrap(),
                (None, None, None)
            );
            assert_eq!(srv_unknown.accept_count(), 1);
            assert_eq!(srv_unknown.read_count(), 1);
        }
    }
}
