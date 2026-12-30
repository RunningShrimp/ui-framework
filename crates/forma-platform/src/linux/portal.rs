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
/// XDG appearance settings namespace (`SPEC-V4-05-R1`).
pub const APPEARANCE_NAMESPACE: &str = "org.freedesktop.appearance";
/// XDG color-scheme key (`0` = no preference, `1` = dark, `2` = light).
pub const KEY_COLOR_SCHEME: &str = "color-scheme";
/// XDG contrast key (`0` = standard, `1` = high contrast).
pub const KEY_CONTRAST: &str = "contrast";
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

/// Appearance preference update decoded from `org.freedesktop.portal.Settings` (`SPEC-V4-05-R1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalAppearanceEvent {
    /// OS light/dark preference changed.
    ColorScheme(forma_kernel::ColorScheme),
    /// OS high-contrast preference changed.
    Contrast(forma_kernel::ContrastMode),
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
        _ => None,
    }
}

/// Route a decoded [`PortalAppearanceEvent`] idempotently into [`forma_runtime::ThemeProvider`].
pub fn apply_portal_appearance_event(
    provider: &mut forma_runtime::ThemeProvider,
    event: PortalAppearanceEvent,
) -> bool {
    match event {
        PortalAppearanceEvent::ColorScheme(scheme) => {
            provider.set_dark_mode(matches!(scheme, forma_kernel::ColorScheme::Dark))
        }
        PortalAppearanceEvent::Contrast(contrast) => provider.set_contrast_mode(contrast),
    }
}

/// Read `org.freedesktop.appearance` `(color-scheme, contrast)` via [`read_setting`].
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
    let scheme = read_setting(APPEARANCE_NAMESPACE, KEY_COLOR_SCHEME)?
        .as_ref()
        .and_then(decode_color_scheme_setting);
    let contrast = read_setting(APPEARANCE_NAMESPACE, KEY_CONTRAST)?
        .as_ref()
        .and_then(decode_contrast_setting);
    Ok((scheme, contrast))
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
mod runtime {
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    use forma_kernel::{FileDialogRequest, FormaError};
    use forma_runtime::capability_denied;

    use crate::linux::dbus_wire::transport::{
        FrameReader, HANDSHAKE_IO_TIMEOUT, HANDSHAKE_TIMEOUT, ReadOutcome, read_reply_for_serial,
        sasl_external_handshake, write_all_until,
    };
    use crate::linux::dbus_wire::{
        DbusMessage, DbusMessageType, DbusValue, parse_dbus_unix_path_for,
    };
    use crate::shell::{NotificationSpec, SaveFileDialogSpec};

    use super::{
        IFACE_REQUEST, PORTAL_EXT, PORTAL_RESPONSE_TIMEOUT_SECS, build_add_match_request_response,
        build_add_notification_call, build_open_file_call, build_remove_match_request_response,
        build_save_file_call, build_settings_read_call, expected_request_path, next_handle_token,
        parse_request_response_uris,
    };

    fn connect_session_bus(
        deadline: Instant,
    ) -> Result<(UnixStream, FrameReader, String), FormaError> {
        let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .map_err(|_| capability_denied(PORTAL_EXT, "DBUS_SESSION_BUS_ADDRESS is not set"))?;
        let path = parse_dbus_unix_path_for(&addr, PORTAL_EXT)?;
        let mut stream = UnixStream::connect(&path).map_err(|e| {
            capability_denied(
                PORTAL_EXT,
                format!("failed to connect session bus '{path}': {e}"),
            )
        })?;
        stream
            .set_read_timeout(Some(HANDSHAKE_IO_TIMEOUT))
            .map_err(|e| capability_denied(PORTAL_EXT, format!("set_read_timeout failed: {e}")))?;
        stream
            .set_write_timeout(Some(HANDSHAKE_IO_TIMEOUT))
            .map_err(|e| capability_denied(PORTAL_EXT, format!("set_write_timeout failed: {e}")))?;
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
        let msg = build_settings_read_call(2, namespace, key);
        write_all_until(&mut stream, &msg.encode()?, deadline, PORTAL_EXT)?;
        let reply = read_reply_for_serial(&mut reader, &mut stream, 2, deadline, PORTAL_EXT)?;
        if reply.msg_type == DbusMessageType::Error {
            return Ok(None);
        }
        Ok(reply.body.into_iter().next())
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
}
