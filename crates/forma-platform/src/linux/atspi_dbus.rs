//! Pure-Rust Linux AT-SPI2 D-Bus 1.0 binary wire protocol bridge (`SPEC-V4-02-R4`).
//!
//! Implements the minimal D-Bus 1.0 binary framing codec, `SASL EXTERNAL` handshake over
//! `std::os::unix::net::UnixStream`, `org.freedesktop.DBus` registration (`Hello` +
//! optional `RequestName`), introspection/properties, and
//! `org.a11y.atspi.{Accessible,Action,Component}` dispatch with zero external dependencies,
//! zero `unsafe`, and zero `libc`.

use std::collections::VecDeque;

use forma_kernel::{AxStates, FormaError, NodeId, Role};
use forma_runtime::{AxAction, capability_denied};

use crate::common::accesskit_decode::{decode_tree_update, merge_ax_update};
use crate::linux::keymap::map_atspi_action;
use crate::resolve_a11y_reverse_action;

/// D-Bus 1.0 major protocol version byte.
pub const DBUS_PROTOCOL_VERSION: u8 = 1;
/// Hard cap on a single D-Bus message frame (16 MiB, below the 128 MiB spec max).
pub const MAX_DBUS_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Hard cap on the serialized header fields array (`a(yv)`).
pub const MAX_DBUS_HEADER_BYTES: usize = 64 * 1024;
/// Hard cap on container nesting depth (`STRUCT` / `ARRAY` / `VARIANT` / `DICT_ENTRY`).
pub const MAX_DBUS_DEPTH: usize = 32;
/// Bounded FIFO capacity for queued AT-SPI2 reverse semantic actions (drop-oldest).
pub const MAX_ATSPI_ACTION_QUEUE: usize = 256;

/// D-Bus message header flag: caller does not expect a reply.
pub const DBUS_FLAG_NO_REPLY_EXPECTED: u8 = 0x01;
/// `org.freedesktop.DBus.RequestName` flag: do not queue if already owned.
pub const DBUS_NAME_FLAG_DO_NOT_QUEUE: u32 = 0x04;
/// `RequestName` reply: caller became primary owner.
pub const DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER: u32 = 1;
/// `RequestName` reply: caller already owns the name.
pub const DBUS_REQUEST_NAME_REPLY_ALREADY_OWNER: u32 = 4;

/// Standard AT-SPI2 root application object path.
pub const ATSPI_ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
/// Prefix for child accessible node object paths (`/org/a11y/atspi/accessible/{raw_u64}`).
pub const ATSPI_NODE_PREFIX: &str = "/org/a11y/atspi/accessible/";
/// Standard AT-SPI2 null object path used for root `Parent` and out-of-range children.
pub const ATSPI_NULL_PATH: &str = "/org/a11y/atspi/null";

/// Default well-known bus name requested by [`AtSpiBridgeConfig::new`].
pub const DEFAULT_ATSPI_BUS_NAME: &str = "org.formaui.AtSpiBridge";
/// Default accessible application name reported on [`ATSPI_ROOT_PATH`].
pub const DEFAULT_ATSPI_APP_NAME: &str = "FormaUI";

const EXT: &str = "a11y.atspi_dbus";
const DBUS_MAX_SIGNATURE_BYTES: usize = 255;
#[cfg(all(unix, feature = "linux-atspi"))]
const DBUS_MAX_BUS_NAME_BYTES: usize = 255;

const IFACE_PEER: &str = "org.freedesktop.DBus.Peer";
const IFACE_INTROSPECTABLE: &str = "org.freedesktop.DBus.Introspectable";
const IFACE_PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const IFACE_ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const IFACE_ACTION: &str = "org.a11y.atspi.Action";
const IFACE_COMPONENT: &str = "org.a11y.atspi.Component";

const ERR_UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
const ERR_UNKNOWN_INTERFACE: &str = "org.freedesktop.DBus.Error.UnknownInterface";
const ERR_UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
const ERR_INVALID_ARGS: &str = "org.freedesktop.DBus.Error.InvalidArgs";
const ERR_UNKNOWN_PROPERTY: &str = "org.freedesktop.DBus.Error.UnknownProperty";
const ERR_PROPERTY_READ_ONLY: &str = "org.freedesktop.DBus.Error.PropertyReadOnly";

const ATSPI_ROLE_APPLICATION: u32 = 75;
const ATSPI_LAYER_WIDGET: u32 = 3;

const ATSPI_STATE_BUSY: u32 = 3;
const ATSPI_STATE_CHECKED: u32 = 4;
const ATSPI_STATE_EDITABLE: u32 = 7;
const ATSPI_STATE_ENABLED: u32 = 8;
const ATSPI_STATE_EXPANDED: u32 = 10;
const ATSPI_STATE_FOCUSABLE: u32 = 11;
const ATSPI_STATE_FOCUSED: u32 = 12;
const ATSPI_STATE_MODAL: u32 = 16;
const ATSPI_STATE_MULTISELECTABLE: u32 = 18;
const ATSPI_STATE_PRESSED: u32 = 20;
const ATSPI_STATE_SELECTED: u32 = 23;
const ATSPI_STATE_SENSITIVE: u32 = 24;
const ATSPI_STATE_SHOWING: u32 = 25;
const ATSPI_STATE_VISIBLE: u32 = 30;
const ATSPI_STATE_INDETERMINATE: u32 = 32;
const ATSPI_STATE_REQUIRED: u32 = 33;
const ATSPI_STATE_INVALID_ENTRY: u32 = 36;

fn invalid_op(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

/// D-Bus wire byte order flag (`'l'` = little-endian, `'B'` = big-endian).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbusEndian {
    /// Little-endian (`b'l'`).
    Little,
    /// Big-endian (`b'B'`).
    Big,
}

impl DbusEndian {
    fn from_byte(byte: u8) -> Result<Self, FormaError> {
        match byte {
            b'l' => Ok(Self::Little),
            b'B' => Ok(Self::Big),
            _ => Err(invalid_op(format!("invalid D-Bus endian byte: {byte:#x}"))),
        }
    }

    fn read_u16(self, bytes: [u8; 2]) -> u16 {
        match self {
            Self::Little => u16::from_le_bytes(bytes),
            Self::Big => u16::from_be_bytes(bytes),
        }
    }

    fn read_i16(self, bytes: [u8; 2]) -> i16 {
        match self {
            Self::Little => i16::from_le_bytes(bytes),
            Self::Big => i16::from_be_bytes(bytes),
        }
    }

    fn read_u32(self, bytes: [u8; 4]) -> u32 {
        match self {
            Self::Little => u32::from_le_bytes(bytes),
            Self::Big => u32::from_be_bytes(bytes),
        }
    }

    fn read_i32(self, bytes: [u8; 4]) -> i32 {
        match self {
            Self::Little => i32::from_le_bytes(bytes),
            Self::Big => i32::from_be_bytes(bytes),
        }
    }

    fn read_u64(self, bytes: [u8; 8]) -> u64 {
        match self {
            Self::Little => u64::from_le_bytes(bytes),
            Self::Big => u64::from_be_bytes(bytes),
        }
    }

    fn read_i64(self, bytes: [u8; 8]) -> i64 {
        match self {
            Self::Little => i64::from_le_bytes(bytes),
            Self::Big => i64::from_be_bytes(bytes),
        }
    }

    fn read_f64(self, bytes: [u8; 8]) -> f64 {
        f64::from_bits(self.read_u64(bytes))
    }
}

/// D-Bus 1.0 message type byte (header offset 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbusMessageType {
    /// Method call (`1`).
    MethodCall = 1,
    /// Method return (`2`).
    MethodReturn = 2,
    /// Error reply (`3`).
    Error = 3,
    /// Signal broadcast (`4`).
    Signal = 4,
}

impl DbusMessageType {
    fn from_byte(byte: u8) -> Result<Self, FormaError> {
        match byte {
            1 => Ok(Self::MethodCall),
            2 => Ok(Self::MethodReturn),
            3 => Ok(Self::Error),
            4 => Ok(Self::Signal),
            _ => Err(invalid_op(format!("invalid D-Bus message type: {byte}"))),
        }
    }
}

/// Owned D-Bus 1.0 typed value covering the subset used by D-Bus and AT-SPI2.
#[derive(Clone, Debug, PartialEq)]
pub enum DbusValue {
    /// Byte (`y`).
    Byte(u8),
    /// Boolean (`b`).
    Bool(bool),
    /// Signed 16-bit integer (`n`).
    Int16(i16),
    /// Unsigned 16-bit integer (`q`).
    Uint16(u16),
    /// Signed 32-bit integer (`i`).
    Int32(i32),
    /// Unsigned 32-bit integer (`u`).
    Uint32(u32),
    /// Signed 64-bit integer (`x`).
    Int64(i64),
    /// Unsigned 64-bit integer (`t`).
    Uint64(u64),
    /// IEEE-754 double (`d`).
    Double(f64),
    /// UTF-8 string (`s`).
    String(String),
    /// Validated object path (`o`).
    ObjectPath(String),
    /// Validated type signature (`g`).
    Signature(String),
    /// Self-describing variant (`v`).
    Variant(Box<DbusValue>),
    /// Heterogeneous struct (`(...)`).
    Struct(Vec<DbusValue>),
    /// Dictionary entry (`{kv}`).
    DictEntry(Box<DbusValue>, Box<DbusValue>),
    /// Homogeneous typed array (`a<T>`).
    Array {
        /// Element type signature without the leading `'a'`.
        elem_sig: String,
        /// Array items.
        items: Vec<DbusValue>,
    },
}

/// Owned D-Bus 1.0 message frame.
#[derive(Clone, Debug, PartialEq)]
pub struct DbusMessage {
    /// Message kind.
    pub msg_type: DbusMessageType,
    /// Header flags byte.
    pub flags: u8,
    /// Non-zero message serial number.
    pub serial: u32,
    /// Object path header field (code `1`).
    pub path: Option<String>,
    /// Interface header field (code `2`).
    pub interface: Option<String>,
    /// Member header field (code `3`).
    pub member: Option<String>,
    /// Error name header field (code `4`).
    pub error_name: Option<String>,
    /// Reply serial header field (code `5`).
    pub reply_serial: Option<u32>,
    /// Destination bus name header field (code `6`).
    pub destination: Option<String>,
    /// Sender unique bus name header field (code `7`).
    pub sender: Option<String>,
    /// Body type signature header field (code `8`).
    pub signature: String,
    /// Decoded or outgoing message body values.
    pub body: Vec<DbusValue>,
}

impl DbusMessage {
    /// Constructs a `METHOD_CALL` message.
    #[must_use]
    pub fn method_call(
        serial: u32,
        destination: Option<String>,
        path: impl Into<String>,
        interface: Option<String>,
        member: impl Into<String>,
        signature: impl Into<String>,
        body: Vec<DbusValue>,
    ) -> Self {
        Self {
            msg_type: DbusMessageType::MethodCall,
            flags: 0,
            serial,
            path: Some(path.into()),
            interface,
            member: Some(member.into()),
            error_name: None,
            reply_serial: None,
            destination,
            sender: None,
            signature: signature.into(),
            body,
        }
    }

    /// Constructs a `METHOD_RETURN` message.
    #[must_use]
    pub fn method_return(
        serial: u32,
        reply_serial: u32,
        destination: Option<String>,
        signature: impl Into<String>,
        body: Vec<DbusValue>,
    ) -> Self {
        Self {
            msg_type: DbusMessageType::MethodReturn,
            flags: 0,
            serial,
            path: None,
            interface: None,
            member: None,
            error_name: None,
            reply_serial: Some(reply_serial),
            destination,
            sender: None,
            signature: signature.into(),
            body,
        }
    }

    /// Constructs an `ERROR` reply with signature `"s"`.
    #[must_use]
    pub fn error(
        serial: u32,
        reply_serial: u32,
        destination: Option<String>,
        error_name: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            msg_type: DbusMessageType::Error,
            flags: 0,
            serial,
            path: None,
            interface: None,
            member: None,
            error_name: Some(error_name.into()),
            reply_serial: Some(reply_serial),
            destination,
            sender: None,
            signature: "s".to_owned(),
            body: vec![DbusValue::String(message.into())],
        }
    }

    /// Computes total wire byte length from the 16-byte fixed header prefix.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on invalid endianness, bad type/version,
    /// zero serial, oversized header/message, or integer overflow.
    pub fn frame_total_len(header_prefix: &[u8; 16]) -> Result<usize, FormaError> {
        let endian = DbusEndian::from_byte(header_prefix[0])?;
        let _msg_type = DbusMessageType::from_byte(header_prefix[1])?;
        if header_prefix[3] != DBUS_PROTOCOL_VERSION {
            return Err(invalid_op(format!(
                "unsupported D-Bus protocol version: {}",
                header_prefix[3]
            )));
        }
        let body_len = endian.read_u32([
            header_prefix[4],
            header_prefix[5],
            header_prefix[6],
            header_prefix[7],
        ]) as usize;
        let serial = endian.read_u32([
            header_prefix[8],
            header_prefix[9],
            header_prefix[10],
            header_prefix[11],
        ]);
        if serial == 0 {
            return Err(invalid_op("D-Bus message serial must be non-zero"));
        }
        let fields_len = endian.read_u32([
            header_prefix[12],
            header_prefix[13],
            header_prefix[14],
            header_prefix[15],
        ]) as usize;
        if fields_len > MAX_DBUS_HEADER_BYTES {
            return Err(invalid_op(format!(
                "D-Bus header fields length {fields_len} exceeds cap {MAX_DBUS_HEADER_BYTES}"
            )));
        }
        let header_end = 16usize
            .checked_add(fields_len)
            .ok_or_else(|| invalid_op("D-Bus header size overflow"))?;
        let body_start = align_up(header_end, 8)?;
        let total = body_start
            .checked_add(body_len)
            .ok_or_else(|| invalid_op("D-Bus message size overflow"))?;
        if total > MAX_DBUS_MESSAGE_BYTES {
            return Err(invalid_op(format!(
                "D-Bus message length {total} exceeds cap {MAX_DBUS_MESSAGE_BYTES}"
            )));
        }
        Ok(total)
    }

    /// Serializes this message as a little-endian D-Bus 1.0 binary frame.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on zero serial, invalid object path/signature,
    /// body-signature mismatch, nesting overflow, or frame size overflow.
    pub fn encode(&self) -> Result<Vec<u8>, FormaError> {
        if self.serial == 0 {
            return Err(invalid_op("D-Bus message serial must be non-zero"));
        }
        if self.reply_serial == Some(0) {
            return Err(invalid_op("D-Bus reply_serial must be non-zero"));
        }
        if self.signature.is_empty() && !self.body.is_empty() {
            return Err(invalid_op(
                "D-Bus message has non-empty body with empty signature",
            ));
        }
        let body_types = parse_sig_list(&self.signature, 0)?;
        if body_types.len() != self.body.len() {
            return Err(invalid_op(format!(
                "D-Bus signature '{}' expects {} values, got {}",
                self.signature,
                body_types.len(),
                self.body.len()
            )));
        }

        let mut buf = Vec::with_capacity(64);
        buf.push(b'l');
        buf.push(self.msg_type as u8);
        buf.push(self.flags);
        buf.push(DBUS_PROTOCOL_VERSION);
        buf.extend_from_slice(&0u32.to_le_bytes()); // body_len placeholder
        buf.extend_from_slice(&self.serial.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes()); // fields_len placeholder

        if let Some(path) = self.path.as_deref() {
            if !is_valid_object_path(path) {
                return Err(invalid_op(format!("invalid D-Bus object path: {path:?}")));
            }
            encode_header_field(&mut buf, 1, b'o', |b| encode_object_path(b, path))?;
        }
        if let Some(iface) = self.interface.as_deref() {
            encode_header_field(&mut buf, 2, b's', |b| encode_string(b, iface))?;
        }
        if let Some(member) = self.member.as_deref() {
            encode_header_field(&mut buf, 3, b's', |b| encode_string(b, member))?;
        }
        if let Some(err_name) = self.error_name.as_deref() {
            encode_header_field(&mut buf, 4, b's', |b| encode_string(b, err_name))?;
        }
        if let Some(reply_serial) = self.reply_serial {
            encode_header_field(&mut buf, 5, b'u', |b| {
                pad_to(&mut *b, 4)?;
                b.extend_from_slice(&reply_serial.to_le_bytes());
                Ok(())
            })?;
        }
        if let Some(dest) = self.destination.as_deref() {
            encode_header_field(&mut buf, 6, b's', |b| encode_string(b, dest))?;
        }
        if let Some(sender) = self.sender.as_deref() {
            encode_header_field(&mut buf, 7, b's', |b| encode_string(b, sender))?;
        }
        if !self.signature.is_empty() {
            encode_header_field(&mut buf, 8, b'g', |b| encode_signature(b, &self.signature))?;
        }

        let fields_len = buf
            .len()
            .checked_sub(16)
            .ok_or_else(|| invalid_op("D-Bus header underflow"))?;
        if fields_len > MAX_DBUS_HEADER_BYTES {
            return Err(invalid_op(format!(
                "D-Bus header fields length {fields_len} exceeds cap {MAX_DBUS_HEADER_BYTES}"
            )));
        }
        let fields_len_u32 =
            u32::try_from(fields_len).map_err(|_| invalid_op("D-Bus header length overflow"))?;
        buf[12..16].copy_from_slice(&fields_len_u32.to_le_bytes());

        // Header end MUST align to 8 bytes even when body is empty.
        pad_to(&mut buf, 8)?;
        let body_start = buf.len();

        for (val, sig_ty) in self.body.iter().zip(body_types.iter()) {
            encode_value(&mut buf, val, sig_ty, 0)?;
        }

        if buf.len() > MAX_DBUS_MESSAGE_BYTES {
            return Err(invalid_op(format!(
                "D-Bus message length {} exceeds cap {MAX_DBUS_MESSAGE_BYTES}",
                buf.len()
            )));
        }
        let body_len = buf
            .len()
            .checked_sub(body_start)
            .ok_or_else(|| invalid_op("D-Bus body underflow"))?;
        let body_len_u32 =
            u32::try_from(body_len).map_err(|_| invalid_op("D-Bus body length overflow"))?;
        buf[4..8].copy_from_slice(&body_len_u32.to_le_bytes());
        Ok(buf)
    }

    /// Parses a complete D-Bus 1.0 binary frame (little-endian or big-endian).
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] on any framing, alignment, UTF-8, NUL,
    /// object path, boolean, signature, nesting, truncation, or trailing-byte violation.
    pub fn decode(frame: &[u8]) -> Result<Self, FormaError> {
        let header_slice: &[u8; 16] = frame
            .get(..16)
            .and_then(|s| s.try_into().ok())
            .ok_or_else(|| invalid_op("D-Bus frame shorter than 16-byte header"))?;
        let total = Self::frame_total_len(header_slice)?;
        if frame.len() != total {
            return Err(invalid_op(format!(
                "D-Bus frame length mismatch: got {}, expected {total}",
                frame.len()
            )));
        }
        let endian = DbusEndian::from_byte(header_slice[0])?;
        let msg_type = DbusMessageType::from_byte(header_slice[1])?;
        let flags = header_slice[2];
        let body_len = endian.read_u32([
            header_slice[4],
            header_slice[5],
            header_slice[6],
            header_slice[7],
        ]) as usize;
        let serial = endian.read_u32([
            header_slice[8],
            header_slice[9],
            header_slice[10],
            header_slice[11],
        ]);
        let fields_len = endian.read_u32([
            header_slice[12],
            header_slice[13],
            header_slice[14],
            header_slice[15],
        ]) as usize;
        let header_end = 16usize
            .checked_add(fields_len)
            .ok_or_else(|| invalid_op("D-Bus header size overflow"))?;
        let body_start = align_up(header_end, 8)?;

        let mut cur = WireCursor {
            bytes: frame,
            pos: 16,
            endian,
        };
        let mut path = None;
        let mut interface = None;
        let mut member = None;
        let mut error_name = None;
        let mut reply_serial = None;
        let mut destination = None;
        let mut sender = None;
        let mut signature = String::new();
        let mut seen_mask: u16 = 0;

        while cur.pos < header_end {
            cur.align_zero(8, header_end)?;
            let code = cur.read_u8(header_end)?;
            if code == 0 {
                return Err(invalid_op("invalid D-Bus header field code 0"));
            }
            let val = cur.read_variant(header_end, 0)?;
            if code <= 9 {
                let bit = 1u16 << code;
                if (seen_mask & bit) != 0 {
                    return Err(invalid_op(format!(
                        "duplicate D-Bus header field code {code}"
                    )));
                }
                seen_mask |= bit;
            }
            match code {
                1 => match val {
                    DbusValue::ObjectPath(s) => path = Some(s),
                    _ => return Err(invalid_op("D-Bus PATH header field must be 'o'")),
                },
                2 => match val {
                    DbusValue::String(s) => interface = Some(s),
                    _ => return Err(invalid_op("D-Bus INTERFACE header field must be 's'")),
                },
                3 => match val {
                    DbusValue::String(s) => member = Some(s),
                    _ => return Err(invalid_op("D-Bus MEMBER header field must be 's'")),
                },
                4 => match val {
                    DbusValue::String(s) => error_name = Some(s),
                    _ => return Err(invalid_op("D-Bus ERROR_NAME header field must be 's'")),
                },
                5 => match val {
                    DbusValue::Uint32(n) => {
                        if n == 0 {
                            return Err(invalid_op("D-Bus REPLY_SERIAL header field must be > 0"));
                        }
                        reply_serial = Some(n);
                    }
                    _ => return Err(invalid_op("D-Bus REPLY_SERIAL header field must be 'u'")),
                },
                6 => match val {
                    DbusValue::String(s) => destination = Some(s),
                    _ => return Err(invalid_op("D-Bus DESTINATION header field must be 's'")),
                },
                7 => match val {
                    DbusValue::String(s) => sender = Some(s),
                    _ => return Err(invalid_op("D-Bus SENDER header field must be 's'")),
                },
                8 => match val {
                    DbusValue::Signature(s) => signature = s,
                    _ => return Err(invalid_op("D-Bus SIGNATURE header field must be 'g'")),
                },
                9 => match val {
                    DbusValue::Uint32(_) => {}
                    _ => return Err(invalid_op("D-Bus UNIX_FDS header field must be 'u'")),
                },
                _ => {
                    // Unknown header field codes > 9 are safely ignored after decoding.
                }
            }
        }

        let header_pad = frame
            .get(header_end..body_start)
            .ok_or_else(|| invalid_op("D-Bus header padding truncated"))?;
        if header_pad.iter().any(|&b| b != 0) {
            return Err(invalid_op("non-zero byte in D-Bus header padding"));
        }

        cur.pos = body_start;
        let body = if signature.is_empty() {
            if body_len != 0 {
                return Err(invalid_op(
                    "D-Bus message has non-zero body with empty signature",
                ));
            }
            Vec::new()
        } else {
            let body_types = parse_sig_list(&signature, 0)?;
            let mut values = Vec::with_capacity(body_types.len());
            for sig_ty in &body_types {
                values.push(cur.read_value(sig_ty, total, 0)?);
            }
            if cur.pos != total {
                return Err(invalid_op("trailing bytes in D-Bus message body"));
            }
            values
        };

        Ok(Self {
            msg_type,
            flags,
            serial,
            path,
            interface,
            member,
            error_name,
            reply_serial,
            destination,
            sender,
            signature,
            body,
        })
    }
}

fn align_up(offset: usize, align: usize) -> Result<usize, FormaError> {
    let rem = offset % align;
    if rem == 0 {
        Ok(offset)
    } else {
        offset
            .checked_add(align - rem)
            .ok_or_else(|| invalid_op("D-Bus alignment overflow"))
    }
}

fn pad_to(buf: &mut Vec<u8>, align: usize) -> Result<(), FormaError> {
    let target = align_up(buf.len(), align)?;
    buf.resize(target, 0);
    Ok(())
}

fn is_valid_object_path(path: &str) -> bool {
    if path == "/" {
        return true;
    }
    let bytes = path.as_bytes();
    if bytes.first() != Some(&b'/') || bytes.last() == Some(&b'/') {
        return false;
    }
    let mut prev_slash = false;
    for &b in bytes {
        if b == b'/' {
            if prev_slash {
                return false;
            }
            prev_slash = true;
        } else if b.is_ascii_alphanumeric() || b == b'_' {
            prev_slash = false;
        } else {
            return false;
        }
    }
    true
}

#[cfg(all(unix, feature = "linux-atspi"))]
fn is_valid_bus_name(name: &str) -> bool {
    if name.is_empty() || name.len() > DBUS_MAX_BUS_NAME_BYTES || !name.contains('.') {
        return false;
    }
    for seg in name.split('.') {
        let mut bytes = seg.bytes();
        let Some(first) = bytes.next() else {
            return false;
        };
        if !(first.is_ascii_alphabetic() || first == b'_') {
            return false;
        }
        if !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return false;
        }
    }
    true
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SigType {
    Byte,
    Bool,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Int64,
    Uint64,
    Double,
    String,
    ObjectPath,
    Signature,
    Variant,
    Struct(Vec<SigType>),
    DictEntry(Box<SigType>, Box<SigType>),
    Array(Box<SigType>),
}

impl SigType {
    const fn is_basic(&self) -> bool {
        matches!(
            self,
            Self::Byte
                | Self::Bool
                | Self::Int16
                | Self::Uint16
                | Self::Int32
                | Self::Uint32
                | Self::Int64
                | Self::Uint64
                | Self::Double
                | Self::String
                | Self::ObjectPath
                | Self::Signature
        )
    }

    const fn alignment(&self) -> usize {
        match self {
            Self::Byte | Self::Signature | Self::Variant => 1,
            Self::Int16 | Self::Uint16 => 2,
            Self::Bool
            | Self::Int32
            | Self::Uint32
            | Self::String
            | Self::ObjectPath
            | Self::Array(_) => 4,
            Self::Int64 | Self::Uint64 | Self::Double | Self::Struct(_) | Self::DictEntry(_, _) => {
                8
            }
        }
    }
}

struct SigParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> SigParser<'a> {
    fn new(sig: &'a str) -> Result<Self, FormaError> {
        if sig.len() > DBUS_MAX_SIGNATURE_BYTES {
            return Err(invalid_op("D-Bus signature exceeds 255 bytes"));
        }
        if sig.as_bytes().contains(&0) {
            return Err(invalid_op("D-Bus signature contains NUL byte"));
        }
        Ok(Self {
            bytes: sig.as_bytes(),
            pos: 0,
        })
    }

    fn parse_one(&mut self, depth: usize, allow_dict_entry: bool) -> Result<SigType, FormaError> {
        let Some(&code) = self.bytes.get(self.pos) else {
            return Err(invalid_op("unexpected end of D-Bus signature"));
        };
        self.pos += 1;
        match code {
            b'y' => Ok(SigType::Byte),
            b'b' => Ok(SigType::Bool),
            b'n' => Ok(SigType::Int16),
            b'q' => Ok(SigType::Uint16),
            b'i' => Ok(SigType::Int32),
            b'u' => Ok(SigType::Uint32),
            b'x' => Ok(SigType::Int64),
            b't' => Ok(SigType::Uint64),
            b'd' => Ok(SigType::Double),
            b's' => Ok(SigType::String),
            b'o' => Ok(SigType::ObjectPath),
            b'g' => Ok(SigType::Signature),
            b'h' => Err(invalid_op("D-Bus UNIX_FD ('h') not supported")),
            b'v' => {
                let next_depth = depth
                    .checked_add(1)
                    .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
                if next_depth > MAX_DBUS_DEPTH {
                    return Err(invalid_op("D-Bus container nesting exceeds limit"));
                }
                Ok(SigType::Variant)
            }
            b'a' => {
                let next_depth = depth
                    .checked_add(1)
                    .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
                if next_depth > MAX_DBUS_DEPTH {
                    return Err(invalid_op("D-Bus container nesting exceeds limit"));
                }
                let elem = self.parse_one(next_depth, true)?;
                Ok(SigType::Array(Box::new(elem)))
            }
            b'(' => {
                let next_depth = depth
                    .checked_add(1)
                    .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
                if next_depth > MAX_DBUS_DEPTH {
                    return Err(invalid_op("D-Bus container nesting exceeds limit"));
                }
                let mut fields = Vec::new();
                while self.bytes.get(self.pos) != Some(&b')') {
                    if self.pos >= self.bytes.len() {
                        return Err(invalid_op("unclosed '(' in D-Bus signature"));
                    }
                    fields.push(self.parse_one(next_depth, false)?);
                }
                self.pos += 1; // consume ')'
                if fields.is_empty() {
                    return Err(invalid_op("empty struct '()' in D-Bus signature"));
                }
                Ok(SigType::Struct(fields))
            }
            b'{' => {
                if !allow_dict_entry {
                    return Err(invalid_op(
                        "D-Bus dict entry '{kv}' is only valid directly inside an array",
                    ));
                }
                let next_depth = depth
                    .checked_add(1)
                    .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
                if next_depth > MAX_DBUS_DEPTH {
                    return Err(invalid_op("D-Bus container nesting exceeds limit"));
                }
                let key = self.parse_one(next_depth, false)?;
                if !key.is_basic() {
                    return Err(invalid_op("D-Bus dict entry key must be a basic type"));
                }
                let val = self.parse_one(next_depth, false)?;
                if self.bytes.get(self.pos) != Some(&b'}') {
                    return Err(invalid_op("expected '}' closing D-Bus dict entry"));
                }
                self.pos += 1;
                Ok(SigType::DictEntry(Box::new(key), Box::new(val)))
            }
            other => Err(invalid_op(format!(
                "invalid D-Bus signature type code: {}",
                char::from(other)
            ))),
        }
    }
}

fn parse_sig_list(sig: &str, depth: usize) -> Result<Vec<SigType>, FormaError> {
    let mut parser = SigParser::new(sig)?;
    let mut out = Vec::new();
    while parser.pos < parser.bytes.len() {
        out.push(parser.parse_one(depth, false)?);
    }
    Ok(out)
}

fn parse_sig_single(
    sig: &str,
    depth: usize,
    allow_dict_entry: bool,
) -> Result<SigType, FormaError> {
    let mut parser = SigParser::new(sig)?;
    let ty = parser.parse_one(depth, allow_dict_entry)?;
    if parser.pos != parser.bytes.len() {
        return Err(invalid_op(format!(
            "D-Bus signature '{sig}' must contain exactly one complete type"
        )));
    }
    Ok(ty)
}

fn value_signature(val: &DbusValue, depth: usize) -> Result<String, FormaError> {
    if depth > MAX_DBUS_DEPTH {
        return Err(invalid_op("D-Bus container nesting exceeds limit"));
    }
    let sig = match val {
        DbusValue::Byte(_) => "y".to_owned(),
        DbusValue::Bool(_) => "b".to_owned(),
        DbusValue::Int16(_) => "n".to_owned(),
        DbusValue::Uint16(_) => "q".to_owned(),
        DbusValue::Int32(_) => "i".to_owned(),
        DbusValue::Uint32(_) => "u".to_owned(),
        DbusValue::Int64(_) => "x".to_owned(),
        DbusValue::Uint64(_) => "t".to_owned(),
        DbusValue::Double(_) => "d".to_owned(),
        DbusValue::String(_) => "s".to_owned(),
        DbusValue::ObjectPath(_) => "o".to_owned(),
        DbusValue::Signature(_) => "g".to_owned(),
        DbusValue::Variant(_) => "v".to_owned(),
        DbusValue::Struct(items) => {
            if items.is_empty() {
                return Err(invalid_op("empty D-Bus struct value"));
            }
            let next_depth = depth
                .checked_add(1)
                .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
            let mut s = String::from("(");
            for item in items {
                s.push_str(&value_signature(item, next_depth)?);
            }
            s.push(')');
            s
        }
        DbusValue::DictEntry(k, v) => {
            let next_depth = depth
                .checked_add(1)
                .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
            format!(
                "{{{}{}}}",
                value_signature(k, next_depth)?,
                value_signature(v, next_depth)?
            )
        }
        DbusValue::Array { elem_sig, .. } => {
            let _ = parse_sig_single(elem_sig, depth.saturating_add(1), true)?;
            format!("a{elem_sig}")
        }
    };
    if sig.len() > DBUS_MAX_SIGNATURE_BYTES {
        return Err(invalid_op("D-Bus value signature exceeds 255 bytes"));
    }
    Ok(sig)
}

fn encode_header_field(
    buf: &mut Vec<u8>,
    code: u8,
    sig_code: u8,
    write_val: impl FnOnce(&mut Vec<u8>) -> Result<(), FormaError>,
) -> Result<(), FormaError> {
    pad_to(buf, 8)?;
    buf.push(code);
    buf.push(1);
    buf.push(sig_code);
    buf.push(0);
    write_val(buf)
}

fn encode_string(buf: &mut Vec<u8>, s: &str) -> Result<(), FormaError> {
    if s.as_bytes().contains(&0) {
        return Err(invalid_op("D-Bus string contains NUL byte"));
    }
    pad_to(buf, 4)?;
    let len = u32::try_from(s.len()).map_err(|_| invalid_op("D-Bus string length overflow"))?;
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
    Ok(())
}

fn encode_object_path(buf: &mut Vec<u8>, path: &str) -> Result<(), FormaError> {
    if !is_valid_object_path(path) {
        return Err(invalid_op(format!("invalid D-Bus object path: {path:?}")));
    }
    encode_string(buf, path)
}

fn encode_signature(buf: &mut Vec<u8>, sig: &str) -> Result<(), FormaError> {
    let _ = parse_sig_list(sig, 0)?;
    let len =
        u8::try_from(sig.len()).map_err(|_| invalid_op("D-Bus signature exceeds 255 bytes"))?;
    buf.push(len);
    buf.extend_from_slice(sig.as_bytes());
    buf.push(0);
    Ok(())
}

fn encode_value(
    buf: &mut Vec<u8>,
    val: &DbusValue,
    sig_ty: &SigType,
    depth: usize,
) -> Result<(), FormaError> {
    if depth > MAX_DBUS_DEPTH {
        return Err(invalid_op("D-Bus container nesting exceeds limit"));
    }
    match (val, sig_ty) {
        (DbusValue::Byte(v), SigType::Byte) => buf.push(*v),
        (DbusValue::Bool(v), SigType::Bool) => {
            pad_to(buf, 4)?;
            buf.extend_from_slice(&u32::from(*v).to_le_bytes());
        }
        (DbusValue::Int16(v), SigType::Int16) => {
            pad_to(buf, 2)?;
            buf.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::Uint16(v), SigType::Uint16) => {
            pad_to(buf, 2)?;
            buf.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::Int32(v), SigType::Int32) => {
            pad_to(buf, 4)?;
            buf.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::Uint32(v), SigType::Uint32) => {
            pad_to(buf, 4)?;
            buf.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::Int64(v), SigType::Int64) => {
            pad_to(buf, 8)?;
            buf.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::Uint64(v), SigType::Uint64) => {
            pad_to(buf, 8)?;
            buf.extend_from_slice(&v.to_le_bytes());
        }
        (DbusValue::Double(v), SigType::Double) => {
            pad_to(buf, 8)?;
            buf.extend_from_slice(&v.to_bits().to_le_bytes());
        }
        (DbusValue::String(s), SigType::String) => encode_string(buf, s)?,
        (DbusValue::ObjectPath(p), SigType::ObjectPath) => encode_object_path(buf, p)?,
        (DbusValue::Signature(s), SigType::Signature) => encode_signature(buf, s)?,
        (DbusValue::Variant(inner), SigType::Variant) => {
            let next_depth = depth
                .checked_add(1)
                .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
            if next_depth > MAX_DBUS_DEPTH {
                return Err(invalid_op("D-Bus container nesting exceeds limit"));
            }
            let inner_sig = value_signature(inner, next_depth)?;
            let inner_ty = parse_sig_single(&inner_sig, next_depth, false)?;
            encode_signature(buf, &inner_sig)?;
            encode_value(buf, inner, &inner_ty, next_depth)?;
        }
        (DbusValue::Struct(items), SigType::Struct(types)) => {
            let next_depth = depth
                .checked_add(1)
                .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
            if next_depth > MAX_DBUS_DEPTH {
                return Err(invalid_op("D-Bus container nesting exceeds limit"));
            }
            if items.len() != types.len() {
                return Err(invalid_op("D-Bus struct field count mismatch"));
            }
            pad_to(buf, 8)?;
            for (item, ty) in items.iter().zip(types.iter()) {
                encode_value(buf, item, ty, next_depth)?;
            }
        }
        (DbusValue::DictEntry(k, v), SigType::DictEntry(kt, vt)) => {
            let next_depth = depth
                .checked_add(1)
                .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
            if next_depth > MAX_DBUS_DEPTH {
                return Err(invalid_op("D-Bus container nesting exceeds limit"));
            }
            pad_to(buf, 8)?;
            encode_value(buf, k, kt, next_depth)?;
            encode_value(buf, v, vt, next_depth)?;
        }
        (DbusValue::Array { elem_sig, items }, SigType::Array(expected_elem)) => {
            let next_depth = depth
                .checked_add(1)
                .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
            if next_depth > MAX_DBUS_DEPTH {
                return Err(invalid_op("D-Bus container nesting exceeds limit"));
            }
            let parsed_elem = parse_sig_single(elem_sig, next_depth, true)?;
            if &parsed_elem != expected_elem.as_ref() {
                return Err(invalid_op("D-Bus array element signature mismatch"));
            }
            pad_to(buf, 4)?;
            let len_pos = buf.len();
            buf.extend_from_slice(&0u32.to_le_bytes());
            // Element alignment padding is emitted AFTER the length prefix even when empty.
            pad_to(buf, expected_elem.alignment())?;
            let elems_start = buf.len();
            for item in items {
                encode_value(buf, item, expected_elem, next_depth)?;
            }
            let byte_len = buf
                .len()
                .checked_sub(elems_start)
                .ok_or_else(|| invalid_op("D-Bus array length underflow"))?;
            let byte_len_u32 =
                u32::try_from(byte_len).map_err(|_| invalid_op("D-Bus array length overflow"))?;
            buf[len_pos..len_pos + 4].copy_from_slice(&byte_len_u32.to_le_bytes());
        }
        _ => return Err(invalid_op("D-Bus value does not match signature")),
    }
    Ok(())
}

struct WireCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
    endian: DbusEndian,
}

impl<'a> WireCursor<'a> {
    fn take(&mut self, len: usize, limit: usize) -> Result<&'a [u8], FormaError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| invalid_op("D-Bus cursor overflow"))?;
        if end > limit || end > self.bytes.len() {
            return Err(invalid_op("unexpected end of D-Bus frame"));
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn align_zero(&mut self, align: usize, limit: usize) -> Result<(), FormaError> {
        let target = align_up(self.pos, align)?;
        let pad_len = target
            .checked_sub(self.pos)
            .ok_or_else(|| invalid_op("D-Bus alignment underflow"))?;
        if pad_len > 0 {
            let pad = self.take(pad_len, limit)?;
            if pad.iter().any(|&b| b != 0) {
                return Err(invalid_op("non-zero byte in D-Bus alignment padding"));
            }
        }
        Ok(())
    }

    fn read_u8(&mut self, limit: usize) -> Result<u8, FormaError> {
        Ok(self.take(1, limit)?[0])
    }

    fn read_array_bytes<const N: usize>(&mut self, limit: usize) -> Result<[u8; N], FormaError> {
        self.take(N, limit)?
            .try_into()
            .map_err(|_| invalid_op("D-Bus fixed-width read failed"))
    }

    fn read_string(&mut self, limit: usize) -> Result<String, FormaError> {
        self.align_zero(4, limit)?;
        let bytes4 = self.read_array_bytes::<4>(limit)?;
        let len = self.endian.read_u32(bytes4) as usize;
        let content = self.take(len, limit)?;
        let nul = self.read_u8(limit)?;
        if nul != 0 {
            return Err(invalid_op("D-Bus string missing NUL terminator"));
        }
        if content.contains(&0) {
            return Err(invalid_op("D-Bus string contains embedded NUL"));
        }
        std::str::from_utf8(content)
            .map(str::to_owned)
            .map_err(|_| invalid_op("invalid UTF-8 in D-Bus string"))
    }

    fn read_object_path(&mut self, limit: usize) -> Result<String, FormaError> {
        let path = self.read_string(limit)?;
        if !is_valid_object_path(&path) {
            return Err(invalid_op(format!("invalid D-Bus object path: {path:?}")));
        }
        Ok(path)
    }

    fn read_signature(&mut self, limit: usize) -> Result<String, FormaError> {
        let len = usize::from(self.read_u8(limit)?);
        let content = self.take(len, limit)?;
        let nul = self.read_u8(limit)?;
        if nul != 0 {
            return Err(invalid_op("D-Bus signature missing NUL terminator"));
        }
        if content.contains(&0) {
            return Err(invalid_op("D-Bus signature contains embedded NUL"));
        }
        let sig = std::str::from_utf8(content)
            .map(str::to_owned)
            .map_err(|_| invalid_op("invalid UTF-8 in D-Bus signature"))?;
        let _ = parse_sig_list(&sig, 0)?;
        Ok(sig)
    }

    fn read_variant(&mut self, limit: usize, depth: usize) -> Result<DbusValue, FormaError> {
        let next_depth = depth
            .checked_add(1)
            .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
        if next_depth > MAX_DBUS_DEPTH {
            return Err(invalid_op("D-Bus container nesting exceeds limit"));
        }
        let sig = self.read_signature(limit)?;
        let ty = parse_sig_single(&sig, next_depth, false)?;
        self.read_value(&ty, limit, next_depth)
    }

    fn read_value(
        &mut self,
        ty: &SigType,
        limit: usize,
        depth: usize,
    ) -> Result<DbusValue, FormaError> {
        if depth > MAX_DBUS_DEPTH {
            return Err(invalid_op("D-Bus container nesting exceeds limit"));
        }
        match ty {
            SigType::Byte => Ok(DbusValue::Byte(self.read_u8(limit)?)),
            SigType::Bool => {
                self.align_zero(4, limit)?;
                let raw = self.endian.read_u32(self.read_array_bytes::<4>(limit)?);
                match raw {
                    0 => Ok(DbusValue::Bool(false)),
                    1 => Ok(DbusValue::Bool(true)),
                    _ => Err(invalid_op(format!("invalid D-Bus boolean value: {raw}"))),
                }
            }
            SigType::Int16 => {
                self.align_zero(2, limit)?;
                Ok(DbusValue::Int16(
                    self.endian.read_i16(self.read_array_bytes::<2>(limit)?),
                ))
            }
            SigType::Uint16 => {
                self.align_zero(2, limit)?;
                Ok(DbusValue::Uint16(
                    self.endian.read_u16(self.read_array_bytes::<2>(limit)?),
                ))
            }
            SigType::Int32 => {
                self.align_zero(4, limit)?;
                Ok(DbusValue::Int32(
                    self.endian.read_i32(self.read_array_bytes::<4>(limit)?),
                ))
            }
            SigType::Uint32 => {
                self.align_zero(4, limit)?;
                Ok(DbusValue::Uint32(
                    self.endian.read_u32(self.read_array_bytes::<4>(limit)?),
                ))
            }
            SigType::Int64 => {
                self.align_zero(8, limit)?;
                Ok(DbusValue::Int64(
                    self.endian.read_i64(self.read_array_bytes::<8>(limit)?),
                ))
            }
            SigType::Uint64 => {
                self.align_zero(8, limit)?;
                Ok(DbusValue::Uint64(
                    self.endian.read_u64(self.read_array_bytes::<8>(limit)?),
                ))
            }
            SigType::Double => {
                self.align_zero(8, limit)?;
                Ok(DbusValue::Double(
                    self.endian.read_f64(self.read_array_bytes::<8>(limit)?),
                ))
            }
            SigType::String => Ok(DbusValue::String(self.read_string(limit)?)),
            SigType::ObjectPath => Ok(DbusValue::ObjectPath(self.read_object_path(limit)?)),
            SigType::Signature => Ok(DbusValue::Signature(self.read_signature(limit)?)),
            SigType::Variant => Ok(DbusValue::Variant(Box::new(
                self.read_variant(limit, depth)?,
            ))),
            SigType::Struct(fields) => {
                let next_depth = depth
                    .checked_add(1)
                    .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
                if next_depth > MAX_DBUS_DEPTH {
                    return Err(invalid_op("D-Bus container nesting exceeds limit"));
                }
                self.align_zero(8, limit)?;
                let mut items = Vec::with_capacity(fields.len());
                for field_ty in fields {
                    items.push(self.read_value(field_ty, limit, next_depth)?);
                }
                Ok(DbusValue::Struct(items))
            }
            SigType::DictEntry(kt, vt) => {
                let next_depth = depth
                    .checked_add(1)
                    .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
                if next_depth > MAX_DBUS_DEPTH {
                    return Err(invalid_op("D-Bus container nesting exceeds limit"));
                }
                self.align_zero(8, limit)?;
                let k = self.read_value(kt, limit, next_depth)?;
                let v = self.read_value(vt, limit, next_depth)?;
                Ok(DbusValue::DictEntry(Box::new(k), Box::new(v)))
            }
            SigType::Array(elem_ty) => {
                let next_depth = depth
                    .checked_add(1)
                    .ok_or_else(|| invalid_op("D-Bus nesting depth overflow"))?;
                if next_depth > MAX_DBUS_DEPTH {
                    return Err(invalid_op("D-Bus container nesting exceeds limit"));
                }
                self.align_zero(4, limit)?;
                let byte_len = self.endian.read_u32(self.read_array_bytes::<4>(limit)?) as usize;
                if byte_len > MAX_DBUS_MESSAGE_BYTES {
                    return Err(invalid_op("D-Bus array byte length exceeds message cap"));
                }
                self.align_zero(elem_ty.alignment(), limit)?;
                let elems_start = self.pos;
                let elems_end = elems_start
                    .checked_add(byte_len)
                    .ok_or_else(|| invalid_op("D-Bus array bounds overflow"))?;
                if elems_end > limit {
                    return Err(invalid_op("D-Bus array exceeds enclosing frame boundary"));
                }
                let mut items = Vec::new();
                while self.pos < elems_end {
                    items.push(self.read_value(elem_ty, elems_end, next_depth)?);
                }
                if self.pos != elems_end {
                    return Err(invalid_op(
                        "D-Bus array element overran declared byte length",
                    ));
                }
                Ok(DbusValue::Array {
                    elem_sig: sig_type_to_string(elem_ty),
                    items,
                })
            }
        }
    }
}

fn sig_type_to_string(ty: &SigType) -> String {
    match ty {
        SigType::Byte => "y".to_owned(),
        SigType::Bool => "b".to_owned(),
        SigType::Int16 => "n".to_owned(),
        SigType::Uint16 => "q".to_owned(),
        SigType::Int32 => "i".to_owned(),
        SigType::Uint32 => "u".to_owned(),
        SigType::Int64 => "x".to_owned(),
        SigType::Uint64 => "t".to_owned(),
        SigType::Double => "d".to_owned(),
        SigType::String => "s".to_owned(),
        SigType::ObjectPath => "o".to_owned(),
        SigType::Signature => "g".to_owned(),
        SigType::Variant => "v".to_owned(),
        SigType::Struct(fields) => {
            let mut s = String::from("(");
            for f in fields {
                s.push_str(&sig_type_to_string(f));
            }
            s.push(')');
            s
        }
        SigType::DictEntry(k, v) => {
            format!("{{{}{}}}", sig_type_to_string(k), sig_type_to_string(v))
        }
        SigType::Array(elem) => format!("a{}", sig_type_to_string(elem)),
    }
}

/// Parses the first supported `unix:path=...` entry from a D-Bus address string.
///
/// # Errors
/// Returns [`FormaError::CapabilityDenied`] if no supported `unix:path=` transport exists,
/// or on malformed percent escapes, embedded NUL, or empty path.
pub fn parse_dbus_unix_path(address: &str) -> Result<String, FormaError> {
    if address.is_empty() {
        return Err(capability_denied(EXT, "empty D-Bus address"));
    }
    let mut last_reason = "no supported unix:path D-Bus transport found".to_owned();
    for candidate in address.split(';') {
        if candidate.is_empty() {
            continue;
        }
        let Some(opts) = candidate.strip_prefix("unix:") else {
            last_reason = format!("unsupported D-Bus transport in '{candidate}'");
            continue;
        };
        let mut found_path = None;
        let mut unsupported_opt = false;
        let mut escape_err = None;
        for opt in opts.split(',') {
            if opt.is_empty() {
                continue;
            }
            let Some((key, val)) = opt.split_once('=') else {
                continue;
            };
            match key {
                "abstract" | "tmpdir" => {
                    unsupported_opt = true;
                    last_reason = "unix:abstract/tmpdir unsupported without unsafe".to_owned();
                }
                "path" => match percent_decode_dbus(val) {
                    Ok(decoded) if !decoded.is_empty() => found_path = Some(decoded),
                    Ok(_) => {
                        escape_err = Some("empty unix:path value in D-Bus address".to_owned());
                    }
                    Err(err) => {
                        escape_err = Some(err);
                    }
                },
                _ => {}
            }
        }
        if unsupported_opt {
            continue;
        }
        if let Some(reason) = escape_err {
            last_reason = reason;
            continue;
        }
        if let Some(path) = found_path {
            return Ok(path);
        }
    }
    Err(capability_denied(EXT, last_reason))
}

fn percent_decode_dbus(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            let hi = bytes
                .get(i + 1)
                .copied()
                .and_then(hex_nibble)
                .ok_or_else(|| "malformed percent-escape in D-Bus address".to_owned())?;
            let lo = bytes
                .get(i + 2)
                .copied()
                .and_then(hex_nibble)
                .ok_or_else(|| "malformed percent-escape in D-Bus address".to_owned())?;
            let decoded = (hi << 4) | lo;
            if decoded == 0 {
                return Err("NUL byte in D-Bus unix:path".to_owned());
            }
            out.push(decoded);
            i += 3;
        } else if b == 0 {
            return Err("NUL byte in D-Bus unix:path".to_owned());
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "invalid UTF-8 in D-Bus unix:path".to_owned())
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

const fn role_from_byte(role_byte: u8) -> Option<Role> {
    if role_byte == Role::Button as u8 {
        Some(Role::Button)
    } else if role_byte == Role::TextInput as u8 {
        Some(Role::TextInput)
    } else if role_byte == Role::Switch as u8 {
        Some(Role::Switch)
    } else if role_byte == Role::Checkbox as u8 {
        Some(Role::Checkbox)
    } else if role_byte == Role::Radio as u8 {
        Some(Role::Radio)
    } else if role_byte == Role::Link as u8 {
        Some(Role::Link)
    } else if role_byte == Role::Slider as u8 {
        Some(Role::Slider)
    } else if role_byte == Role::Tab as u8 {
        Some(Role::Tab)
    } else if role_byte == Role::TabPanel as u8 {
        Some(Role::TabPanel)
    } else if role_byte == Role::Dialog as u8 {
        Some(Role::Dialog)
    } else if role_byte == Role::Image as u8 {
        Some(Role::Image)
    } else if role_byte == Role::Text as u8 {
        Some(Role::Text)
    } else if role_byte == Role::Heading as u8 {
        Some(Role::Heading)
    } else if role_byte == Role::List as u8 {
        Some(Role::List)
    } else if role_byte == Role::ListItem as u8 {
        Some(Role::ListItem)
    } else if role_byte == Role::Navigation as u8 {
        Some(Role::Navigation)
    } else if role_byte == Role::Generic as u8 {
        Some(Role::Generic)
    } else if role_byte == Role::ProgressBar as u8 {
        Some(Role::ProgressBar)
    } else if role_byte == Role::Alert as u8 {
        Some(Role::Alert)
    } else if role_byte == Role::Menu as u8 {
        Some(Role::Menu)
    } else if role_byte == Role::MenuItem as u8 {
        Some(Role::MenuItem)
    } else if role_byte == Role::Tree as u8 {
        Some(Role::Tree)
    } else if role_byte == Role::Grid as u8 {
        Some(Role::Grid)
    } else if role_byte == Role::ComboBox as u8 {
        Some(Role::ComboBox)
    } else if role_byte == Role::Tooltip as u8 {
        Some(Role::Tooltip)
    } else if role_byte == Role::TabList as u8 {
        Some(Role::TabList)
    } else if role_byte == Role::Status as u8 {
        Some(Role::Status)
    } else {
        None
    }
}

const fn is_interactive_role_byte(role_byte: u8) -> bool {
    matches!(
        role_from_byte(role_byte),
        Some(
            Role::Button
                | Role::TextInput
                | Role::Switch
                | Role::Checkbox
                | Role::Radio
                | Role::Link
                | Role::Slider
                | Role::Tab
                | Role::MenuItem
                | Role::ComboBox
        )
    )
}

/// Maps `forma_kernel::Role as u8` to AT-SPI2 `AtspiRole` numeric constant (`u32`).
#[must_use]
pub const fn map_role_to_atspi(role_byte: u8) -> u32 {
    match role_from_byte(role_byte) {
        Some(Role::Button) => 43,      // ATSPI_ROLE_PUSH_BUTTON
        Some(Role::TextInput) => 79,   // ATSPI_ROLE_ENTRY
        Some(Role::Switch) => 62,      // ATSPI_ROLE_TOGGLE_BUTTON
        Some(Role::Checkbox) => 7,     // ATSPI_ROLE_CHECK_BOX
        Some(Role::Radio) => 44,       // ATSPI_ROLE_RADIO_BUTTON
        Some(Role::Link) => 88,        // ATSPI_ROLE_LINK
        Some(Role::Slider) => 51,      // ATSPI_ROLE_SLIDER
        Some(Role::Tab) => 37,         // ATSPI_ROLE_PAGE_TAB
        Some(Role::TabPanel) => 39,    // ATSPI_ROLE_PANEL
        Some(Role::Dialog) => 16,      // ATSPI_ROLE_DIALOG
        Some(Role::Image) => 27,       // ATSPI_ROLE_IMAGE
        Some(Role::Text) => 61,        // ATSPI_ROLE_TEXT
        Some(Role::Heading) => 83,     // ATSPI_ROLE_HEADING
        Some(Role::List) => 31,        // ATSPI_ROLE_LIST
        Some(Role::ListItem) => 32,    // ATSPI_ROLE_LIST_ITEM
        Some(Role::Navigation) => 110, // ATSPI_ROLE_LANDMARK
        Some(Role::Generic) | None => 39,
        Some(Role::ProgressBar) => 42, // ATSPI_ROLE_PROGRESS_BAR
        Some(Role::Alert) => 2,        // ATSPI_ROLE_ALERT
        Some(Role::Menu) => 33,        // ATSPI_ROLE_MENU
        Some(Role::MenuItem) => 35,    // ATSPI_ROLE_MENU_ITEM
        Some(Role::Tree) => 65,        // ATSPI_ROLE_TREE
        Some(Role::Grid) => 55,        // ATSPI_ROLE_TABLE
        Some(Role::ComboBox) => 11,    // ATSPI_ROLE_COMBO_BOX
        Some(Role::Tooltip) => 64,     // ATSPI_ROLE_TOOL_TIP
        Some(Role::TabList) => 38,     // ATSPI_ROLE_PAGE_TAB_LIST
        Some(Role::Status) => 54,      // ATSPI_ROLE_STATUS_BAR
    }
}

/// Maps `forma_kernel::Role as u8` to AT-SPI2 role name string (owned).
#[must_use]
pub fn atspi_role_name(role_byte: u8) -> String {
    let name = match role_from_byte(role_byte) {
        Some(Role::Button) => "push button",
        Some(Role::TextInput) => "entry",
        Some(Role::Switch) => "toggle button",
        Some(Role::Checkbox) => "check box",
        Some(Role::Radio) => "radio button",
        Some(Role::Link) => "link",
        Some(Role::Slider) => "slider",
        Some(Role::Tab) => "page tab",
        Some(Role::TabPanel) | Some(Role::Generic) | None => "panel",
        Some(Role::Dialog) => "dialog",
        Some(Role::Image) => "image",
        Some(Role::Text) => "text",
        Some(Role::Heading) => "heading",
        Some(Role::List) => "list",
        Some(Role::ListItem) => "list item",
        Some(Role::Navigation) => "landmark",
        Some(Role::ProgressBar) => "progress bar",
        Some(Role::Alert) => "alert",
        Some(Role::Menu) => "menu",
        Some(Role::MenuItem) => "menu item",
        Some(Role::Tree) => "tree",
        Some(Role::Grid) => "table",
        Some(Role::ComboBox) => "combo box",
        Some(Role::Tooltip) => "tool tip",
        Some(Role::TabList) => "page tab list",
        Some(Role::Status) => "status bar",
    };
    name.to_owned()
}

const fn set_state_bit(bits: &mut [u32; 2], bit: u32) {
    if bit < 32 {
        bits[0] |= 1u32 << bit;
    } else if bit < 64 {
        bits[1] |= 1u32 << (bit - 32);
    }
}

/// Maps `(role_byte, AxStates::bits())` to AT-SPI2 64-bit state bitset `[low, high]`.
#[must_use]
pub const fn map_states_to_atspi(role_byte: u8, states: u16) -> [u32; 2] {
    let mut bits = [0u32; 2];
    set_state_bit(&mut bits, ATSPI_STATE_SHOWING);
    set_state_bit(&mut bits, ATSPI_STATE_VISIBLE);
    if (states & AxStates::DISABLED.bits()) == 0 {
        set_state_bit(&mut bits, ATSPI_STATE_ENABLED);
        set_state_bit(&mut bits, ATSPI_STATE_SENSITIVE);
    }
    if is_interactive_role_byte(role_byte) {
        set_state_bit(&mut bits, ATSPI_STATE_FOCUSABLE);
    }
    if (states & AxStates::FOCUSED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_FOCUSED);
    }
    if (states & AxStates::CHECKED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_CHECKED);
    }
    if (states & AxStates::EXPANDED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_EXPANDED);
    }
    if (states & AxStates::SELECTED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_SELECTED);
    }
    if (states & AxStates::REQUIRED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_REQUIRED);
    }
    if role_byte == Role::TextInput as u8 && (states & AxStates::READONLY.bits()) == 0 {
        set_state_bit(&mut bits, ATSPI_STATE_EDITABLE);
    }
    if (states & AxStates::MULTISELECTABLE.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_MULTISELECTABLE);
    }
    if (states & AxStates::INVALID.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_INVALID_ENTRY);
    }
    if (states & AxStates::BUSY.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_BUSY);
    }
    if (states & AxStates::PRESSED.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_PRESSED);
    }
    if (states & AxStates::INDETERMINATE.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_INDETERMINATE);
    }
    if (states & AxStates::MODAL.bits()) != 0 {
        set_state_bit(&mut bits, ATSPI_STATE_MODAL);
    }
    bits
}

/// Formats `/org/a11y/atspi/accessible/{raw_node_id}`.
#[must_use]
pub fn node_object_path(raw_node_id: u64) -> String {
    format!("{ATSPI_NODE_PREFIX}{raw_node_id}")
}

/// Strictly parses `/org/a11y/atspi/accessible/{raw_node_id}`.
///
/// Rejects `"root"`, empty suffix, non-ASCII digits, and leading zeros (except `"0"`).
#[must_use]
pub fn parse_node_object_path(path: &str) -> Option<u64> {
    let rest = path.strip_prefix(ATSPI_NODE_PREFIX)?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if rest.len() > 1 && rest.starts_with('0') {
        return None;
    }
    rest.parse::<u64>().ok()
}

/// Connection configuration for [`AtSpiDbusBridge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtSpiBridgeConfig {
    /// Application name exposed on `org.a11y.atspi.Accessible::Name` at [`ATSPI_ROOT_PATH`].
    pub app_name: String,
    /// Optional well-known bus name requested via `org.freedesktop.DBus::RequestName`.
    /// `None` registers only the bus-assigned unique name (e.g. `:1.42`).
    pub bus_name: Option<String>,
}

impl Default for AtSpiBridgeConfig {
    fn default() -> Self {
        Self::new()
    }
}

impl AtSpiBridgeConfig {
    /// Creates a default configuration using [`DEFAULT_ATSPI_APP_NAME`] and [`DEFAULT_ATSPI_BUS_NAME`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            app_name: DEFAULT_ATSPI_APP_NAME.to_owned(),
            bus_name: Some(DEFAULT_ATSPI_BUS_NAME.to_owned()),
        }
    }

    /// Overrides the accessible application name reported on the root object.
    #[must_use]
    pub fn with_app_name(mut self, name: impl Into<String>) -> Self {
        self.app_name = name.into();
        self
    }

    /// Overrides the optional well-known bus name requested on registration.
    #[must_use]
    pub fn with_bus_name(mut self, name: Option<String>) -> Self {
        self.bus_name = name;
        self
    }
}

/// Owned snapshot of one AT-SPI2 accessible node decoded from AccessKit v3.
#[derive(Clone, Debug, PartialEq)]
pub struct AtSpiAxElement {
    /// Packed `NodeId` (`(index << 32) | generation`).
    pub id: u64,
    /// Role byte (`forma_kernel::Role as u8`).
    pub role: u8,
    /// Accessible name.
    pub name: String,
    /// State bitmask (`forma_kernel::AxStates::bits`).
    pub states: u16,
    /// Action intent byte (`forma_kernel::ActionIntent as u8`).
    pub intent: u8,
    /// Optional layout rectangle `[x, y, width, height]` in logical pixels.
    pub rect: Option<[f32; 4]>,
}

enum DispatchTarget {
    Root,
    Node { idx: usize },
}

/// Pure-Rust AT-SPI2 semantic tree state, reverse-action queue, and D-Bus method dispatcher.
#[derive(Clone, Debug)]
pub struct AtSpiTreeState {
    app_name: String,
    unique_name: String,
    elements: Vec<AtSpiAxElement>,
    focus: Option<u64>,
    pending_actions: VecDeque<(NodeId, AxAction)>,
    next_serial: u32,
}

impl Default for AtSpiTreeState {
    fn default() -> Self {
        Self::new(DEFAULT_ATSPI_APP_NAME)
    }
}

impl AtSpiTreeState {
    /// Creates an empty AT-SPI2 tree state with the given application name.
    #[must_use]
    pub fn new(app_name: impl Into<String>) -> Self {
        Self {
            app_name: app_name.into(),
            unique_name: String::new(),
            elements: Vec::new(),
            focus: None,
            pending_actions: VecDeque::new(),
            next_serial: 1,
        }
    }

    /// Decodes and incrementally merges an AccessKit v3 update into this state.
    ///
    /// Malformed payloads leave existing state unchanged.
    ///
    /// # Errors
    /// Returns [`FormaError::InvalidOperation`] if `bytes` is not a valid AccessKit v3 update.
    pub fn apply_accesskit(&mut self, bytes: &[u8]) -> Result<(), FormaError> {
        let Some(decoded) = decode_tree_update(bytes) else {
            return Err(invalid_op("invalid AccessKit v3 tree update payload"));
        };
        merge_ax_update(
            &mut self.elements,
            &mut self.focus,
            &decoded,
            |n| AtSpiAxElement {
                id: n.id,
                role: n.role,
                name: n.name.clone(),
                states: n.states,
                intent: n.intent,
                rect: n.rect,
            },
            |el| el.id,
        );
        Ok(())
    }

    /// Returns owned snapshots of all live accessible elements.
    #[must_use]
    pub fn elements(&self) -> Vec<AtSpiAxElement> {
        self.elements.clone()
    }

    /// Returns the currently focused packed node ID, if any.
    #[must_use]
    pub const fn focus(&self) -> Option<u64> {
        self.focus
    }

    /// Drains validated reverse semantic actions (`DoAction` / `GrabFocus`).
    pub fn take_semantic_actions(&mut self) -> Vec<(NodeId, AxAction)> {
        self.pending_actions.drain(..).collect()
    }

    /// Dispatches one incoming D-Bus message; returns `None` for non-calls or `NO_REPLY_EXPECTED`.
    pub fn dispatch(&mut self, msg: &DbusMessage) -> Option<DbusMessage> {
        if msg.msg_type != DbusMessageType::MethodCall {
            return None;
        }
        let suppress = (msg.flags & DBUS_FLAG_NO_REPLY_EXPECTED) != 0;
        let path = msg.path.as_deref().unwrap_or("");
        let target = if path == ATSPI_ROOT_PATH {
            DispatchTarget::Root
        } else if let Some(raw_id) = parse_node_object_path(path) {
            if let Some(idx) = self.elements.iter().position(|el| el.id == raw_id) {
                DispatchTarget::Node { idx }
            } else {
                return self.make_error(
                    suppress,
                    msg,
                    ERR_UNKNOWN_OBJECT,
                    format!("object path not found: {path}"),
                );
            }
        } else {
            return self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_OBJECT,
                format!("object path not found: {path}"),
            );
        };

        let iface = msg.interface.as_deref().unwrap_or("");
        let member = msg.member.as_deref().unwrap_or("");
        match iface {
            IFACE_PEER => self.dispatch_peer(suppress, msg, member),
            IFACE_INTROSPECTABLE => self.dispatch_introspectable(suppress, msg, &target, member),
            IFACE_PROPERTIES => self.dispatch_properties(suppress, msg, &target, member),
            IFACE_ACCESSIBLE => self.dispatch_accessible(suppress, msg, &target, member),
            IFACE_ACTION => self.dispatch_action(suppress, msg, &target, member),
            IFACE_COMPONENT => self.dispatch_component(suppress, msg, &target, member),
            _ => self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_INTERFACE,
                format!("unknown interface: {iface}"),
            ),
        }
    }

    fn alloc_serial(&mut self) -> u32 {
        let current = self.next_serial;
        let next = current.wrapping_add(1);
        self.next_serial = if next == 0 { 1 } else { next };
        current
    }

    fn make_reply(
        &mut self,
        suppress: bool,
        req: &DbusMessage,
        sig: &str,
        body: Vec<DbusValue>,
    ) -> Option<DbusMessage> {
        if suppress {
            return None;
        }
        let serial = self.alloc_serial();
        Some(DbusMessage::method_return(
            serial,
            req.serial,
            req.sender.clone(),
            sig,
            body,
        ))
    }

    fn make_error(
        &mut self,
        suppress: bool,
        req: &DbusMessage,
        error_name: &str,
        message: impl Into<String>,
    ) -> Option<DbusMessage> {
        if suppress {
            return None;
        }
        let serial = self.alloc_serial();
        Some(DbusMessage::error(
            serial,
            req.serial,
            req.sender.clone(),
            error_name,
            message,
        ))
    }

    fn enqueue_action(&mut self, item: (NodeId, AxAction)) {
        if self.pending_actions.len() >= MAX_ATSPI_ACTION_QUEUE {
            self.pending_actions.pop_front();
        }
        self.pending_actions.push_back(item);
    }

    fn is_node_interactive(&self, idx: usize) -> bool {
        self.elements
            .get(idx)
            .and_then(|el| role_from_byte(el.role))
            .is_some_and(Role::is_interactive)
    }

    fn dispatch_peer(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        member: &str,
    ) -> Option<DbusMessage> {
        if member == "Ping" {
            if !msg.body.is_empty() {
                return self.make_error(suppress, msg, ERR_INVALID_ARGS, "Ping takes no arguments");
            }
            self.make_reply(suppress, msg, "", Vec::new())
        } else {
            self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_PEER}.{member}"),
            )
        }
    }

    fn dispatch_introspectable(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        target: &DispatchTarget,
        member: &str,
    ) -> Option<DbusMessage> {
        if member != "Introspect" {
            return self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_INTROSPECTABLE}.{member}"),
            );
        }
        if !msg.body.is_empty() {
            return self.make_error(
                suppress,
                msg,
                ERR_INVALID_ARGS,
                "Introspect takes no arguments",
            );
        }
        let xml = match target {
            DispatchTarget::Root => {
                let mut out = String::from(
                    "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" \
\"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n<node>\n",
                );
                for iface in [
                    IFACE_PEER,
                    IFACE_INTROSPECTABLE,
                    IFACE_PROPERTIES,
                    IFACE_ACCESSIBLE,
                ] {
                    out.push_str("  <interface name=\"");
                    out.push_str(iface);
                    out.push_str("\"/>\n");
                }
                for el in &self.elements {
                    // Node names are strictly decimal u64 values (no XML escaping needed).
                    out.push_str("  <node name=\"");
                    out.push_str(&el.id.to_string());
                    out.push_str("\"/>\n");
                }
                out.push_str("</node>\n");
                out
            }
            DispatchTarget::Node { idx } => {
                let interactive = self.is_node_interactive(*idx);
                let mut out = String::from(
                    "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\" \
\"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n<node>\n",
                );
                for iface in [
                    IFACE_PEER,
                    IFACE_INTROSPECTABLE,
                    IFACE_PROPERTIES,
                    IFACE_ACCESSIBLE,
                    IFACE_COMPONENT,
                ] {
                    out.push_str("  <interface name=\"");
                    out.push_str(iface);
                    out.push_str("\"/>\n");
                }
                if interactive {
                    out.push_str("  <interface name=\"");
                    out.push_str(IFACE_ACTION);
                    out.push_str("\"/>\n");
                }
                out.push_str("</node>\n");
                out
            }
        };
        self.make_reply(suppress, msg, "s", vec![DbusValue::String(xml)])
    }

    fn accessible_property(&self, target: &DispatchTarget, prop: &str) -> Option<DbusValue> {
        match (target, prop) {
            (DispatchTarget::Root, "Name") => Some(DbusValue::String(self.app_name.clone())),
            (DispatchTarget::Node { idx }, "Name") => self
                .elements
                .get(*idx)
                .map(|e| DbusValue::String(e.name.clone())),
            (_, "Description") | (_, "Locale") => Some(DbusValue::String(String::new())),
            (DispatchTarget::Root, "Parent") => Some(DbusValue::Struct(vec![
                DbusValue::String(String::new()),
                DbusValue::ObjectPath(ATSPI_NULL_PATH.to_owned()),
            ])),
            (DispatchTarget::Node { .. }, "Parent") => Some(DbusValue::Struct(vec![
                DbusValue::String(self.unique_name.clone()),
                DbusValue::ObjectPath(ATSPI_ROOT_PATH.to_owned()),
            ])),
            (DispatchTarget::Root, "ChildCount") => Some(DbusValue::Int32(
                i32::try_from(self.elements.len()).unwrap_or(i32::MAX),
            )),
            (DispatchTarget::Node { .. }, "ChildCount") => Some(DbusValue::Int32(0)),
            (DispatchTarget::Root, "AccessibleId") => Some(DbusValue::String("root".to_owned())),
            (DispatchTarget::Node { idx }, "AccessibleId") => self
                .elements
                .get(*idx)
                .map(|e| DbusValue::String(e.id.to_string())),
            _ => None,
        }
    }

    fn dispatch_properties(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        target: &DispatchTarget,
        member: &str,
    ) -> Option<DbusMessage> {
        match member {
            "Get" => {
                let [DbusValue::String(iface), DbusValue::String(prop)] = msg.body.as_slice()
                else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Properties.Get expects (ss)",
                    );
                };
                match (iface.as_str(), target) {
                    (IFACE_ACCESSIBLE, _) => {
                        if let Some(val) = self.accessible_property(target, prop) {
                            self.make_reply(
                                suppress,
                                msg,
                                "v",
                                vec![DbusValue::Variant(Box::new(val))],
                            )
                        } else {
                            self.make_error(
                                suppress,
                                msg,
                                ERR_UNKNOWN_PROPERTY,
                                format!("unknown property {iface}.{prop}"),
                            )
                        }
                    }
                    (IFACE_ACTION, DispatchTarget::Node { idx }) => {
                        if prop == "NActions" {
                            let count = if self.is_node_interactive(*idx) { 2 } else { 0 };
                            self.make_reply(
                                suppress,
                                msg,
                                "v",
                                vec![DbusValue::Variant(Box::new(DbusValue::Int32(count)))],
                            )
                        } else {
                            self.make_error(
                                suppress,
                                msg,
                                ERR_UNKNOWN_PROPERTY,
                                format!("unknown property {iface}.{prop}"),
                            )
                        }
                    }
                    (IFACE_ACTION, DispatchTarget::Root)
                    | (IFACE_COMPONENT, DispatchTarget::Root) => self.make_error(
                        suppress,
                        msg,
                        ERR_UNKNOWN_INTERFACE,
                        format!("interface {iface} not exposed on root"),
                    ),
                    (IFACE_COMPONENT, DispatchTarget::Node { .. }) => self.make_error(
                        suppress,
                        msg,
                        ERR_UNKNOWN_PROPERTY,
                        format!("unknown property {iface}.{prop}"),
                    ),
                    _ => self.make_error(
                        suppress,
                        msg,
                        ERR_UNKNOWN_INTERFACE,
                        format!("unknown interface: {iface}"),
                    ),
                }
            }
            "GetAll" => {
                let [DbusValue::String(iface)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Properties.GetAll expects (s)",
                    );
                };
                match (iface.as_str(), target) {
                    (IFACE_ACCESSIBLE, _) => {
                        let mut items = Vec::with_capacity(6);
                        for prop in [
                            "Name",
                            "Description",
                            "Parent",
                            "ChildCount",
                            "Locale",
                            "AccessibleId",
                        ] {
                            if let Some(val) = self.accessible_property(target, prop) {
                                items.push(DbusValue::DictEntry(
                                    Box::new(DbusValue::String(prop.to_owned())),
                                    Box::new(DbusValue::Variant(Box::new(val))),
                                ));
                            }
                        }
                        self.make_reply(
                            suppress,
                            msg,
                            "a{sv}",
                            vec![DbusValue::Array {
                                elem_sig: "{sv}".to_owned(),
                                items,
                            }],
                        )
                    }
                    (IFACE_ACTION, DispatchTarget::Node { idx }) => {
                        let count = if self.is_node_interactive(*idx) { 2 } else { 0 };
                        let items = vec![DbusValue::DictEntry(
                            Box::new(DbusValue::String("NActions".to_owned())),
                            Box::new(DbusValue::Variant(Box::new(DbusValue::Int32(count)))),
                        )];
                        self.make_reply(
                            suppress,
                            msg,
                            "a{sv}",
                            vec![DbusValue::Array {
                                elem_sig: "{sv}".to_owned(),
                                items,
                            }],
                        )
                    }
                    (IFACE_ACTION, DispatchTarget::Root)
                    | (IFACE_COMPONENT, DispatchTarget::Root) => self.make_error(
                        suppress,
                        msg,
                        ERR_UNKNOWN_INTERFACE,
                        format!("interface {iface} not exposed on root"),
                    ),
                    (IFACE_COMPONENT, DispatchTarget::Node { .. }) => self.make_reply(
                        suppress,
                        msg,
                        "a{sv}",
                        vec![DbusValue::Array {
                            elem_sig: "{sv}".to_owned(),
                            items: Vec::new(),
                        }],
                    ),
                    _ => self.make_error(
                        suppress,
                        msg,
                        ERR_UNKNOWN_INTERFACE,
                        format!("unknown interface: {iface}"),
                    ),
                }
            }
            "Set" => {
                if !matches!(
                    msg.body.as_slice(),
                    [
                        DbusValue::String(_),
                        DbusValue::String(_),
                        DbusValue::Variant(_),
                    ]
                ) {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Properties.Set expects (ssv)",
                    );
                }
                self.make_error(
                    suppress,
                    msg,
                    ERR_PROPERTY_READ_ONLY,
                    "AT-SPI2 properties are read-only",
                )
            }
            _ => self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_PROPERTIES}.{member}"),
            ),
        }
    }

    fn dispatch_accessible(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        target: &DispatchTarget,
        member: &str,
    ) -> Option<DbusMessage> {
        match member {
            "GetChildAtIndex" => {
                let [DbusValue::Int32(index)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetChildAtIndex expects (i)",
                    );
                };
                let child = match target {
                    DispatchTarget::Root if *index >= 0 => usize::try_from(*index)
                        .ok()
                        .and_then(|i| self.elements.get(i))
                        .map(|el| (self.unique_name.clone(), node_object_path(el.id))),
                    _ => None,
                };
                let (bus, path) =
                    child.unwrap_or_else(|| (String::new(), ATSPI_NULL_PATH.to_owned()));
                self.make_reply(
                    suppress,
                    msg,
                    "(so)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::String(bus),
                        DbusValue::ObjectPath(path),
                    ])],
                )
            }
            "GetChildren" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetChildren takes no arguments",
                    );
                }
                let items = match target {
                    DispatchTarget::Root => self
                        .elements
                        .iter()
                        .map(|el| {
                            DbusValue::Struct(vec![
                                DbusValue::String(self.unique_name.clone()),
                                DbusValue::ObjectPath(node_object_path(el.id)),
                            ])
                        })
                        .collect(),
                    DispatchTarget::Node { .. } => Vec::new(),
                };
                self.make_reply(
                    suppress,
                    msg,
                    "a(so)",
                    vec![DbusValue::Array {
                        elem_sig: "(so)".to_owned(),
                        items,
                    }],
                )
            }
            "GetIndexInParent" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetIndexInParent takes no arguments",
                    );
                }
                let idx = match target {
                    DispatchTarget::Root => -1,
                    DispatchTarget::Node { idx } => i32::try_from(*idx).unwrap_or(i32::MAX),
                };
                self.make_reply(suppress, msg, "i", vec![DbusValue::Int32(idx)])
            }
            "GetRole" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetRole takes no arguments",
                    );
                }
                let role = match target {
                    DispatchTarget::Root => ATSPI_ROLE_APPLICATION,
                    DispatchTarget::Node { idx } => self
                        .elements
                        .get(*idx)
                        .map_or(39, |e| map_role_to_atspi(e.role)),
                };
                self.make_reply(suppress, msg, "u", vec![DbusValue::Uint32(role)])
            }
            "GetRoleName" | "GetLocalizedRoleName" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        format!("{member} takes no arguments"),
                    );
                }
                let name = match target {
                    DispatchTarget::Root => "application".to_owned(),
                    DispatchTarget::Node { idx } => self
                        .elements
                        .get(*idx)
                        .map_or_else(|| "panel".to_owned(), |e| atspi_role_name(e.role)),
                };
                self.make_reply(suppress, msg, "s", vec![DbusValue::String(name)])
            }
            "GetState" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetState takes no arguments",
                    );
                }
                let [low, high] = match target {
                    DispatchTarget::Root => {
                        let mut bits = [0u32; 2];
                        set_state_bit(&mut bits, ATSPI_STATE_SHOWING);
                        set_state_bit(&mut bits, ATSPI_STATE_VISIBLE);
                        set_state_bit(&mut bits, ATSPI_STATE_ENABLED);
                        set_state_bit(&mut bits, ATSPI_STATE_SENSITIVE);
                        bits
                    }
                    DispatchTarget::Node { idx } => self
                        .elements
                        .get(*idx)
                        .map_or([0, 0], |e| map_states_to_atspi(e.role, e.states)),
                };
                self.make_reply(
                    suppress,
                    msg,
                    "au",
                    vec![DbusValue::Array {
                        elem_sig: "u".to_owned(),
                        items: vec![DbusValue::Uint32(low), DbusValue::Uint32(high)],
                    }],
                )
            }
            "GetInterfaces" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetInterfaces takes no arguments",
                    );
                }
                let mut ifaces = vec![DbusValue::String(IFACE_ACCESSIBLE.to_owned())];
                if let DispatchTarget::Node { idx } = target {
                    ifaces.push(DbusValue::String(IFACE_COMPONENT.to_owned()));
                    if self.is_node_interactive(*idx) {
                        ifaces.push(DbusValue::String(IFACE_ACTION.to_owned()));
                    }
                }
                self.make_reply(
                    suppress,
                    msg,
                    "as",
                    vec![DbusValue::Array {
                        elem_sig: "s".to_owned(),
                        items: ifaces,
                    }],
                )
            }
            "GetAttributes" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "GetAttributes takes no arguments",
                    );
                }
                self.make_reply(
                    suppress,
                    msg,
                    "a{ss}",
                    vec![DbusValue::Array {
                        elem_sig: "{ss}".to_owned(),
                        items: Vec::new(),
                    }],
                )
            }
            _ => self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_ACCESSIBLE}.{member}"),
            ),
        }
    }

    fn dispatch_action(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        target: &DispatchTarget,
        member: &str,
    ) -> Option<DbusMessage> {
        let DispatchTarget::Node { idx } = *target else {
            return self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_INTERFACE,
                "interface org.a11y.atspi.Action not exposed on root",
            );
        };
        let interactive = self.is_node_interactive(idx);
        match member {
            "GetName" => {
                let [DbusValue::Int32(action_idx)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Action.GetName expects (i)",
                    );
                };
                let name = match (interactive, *action_idx) {
                    (true, 0) => "press",
                    (true, 1) => "focus",
                    _ => "",
                };
                self.make_reply(suppress, msg, "s", vec![DbusValue::String(name.to_owned())])
            }
            "GetDescription" => {
                let [DbusValue::Int32(action_idx)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Action.GetDescription expects (i)",
                    );
                };
                let desc = match (interactive, *action_idx) {
                    (true, 0) => "Activate control",
                    (true, 1) => "Move keyboard focus",
                    _ => "",
                };
                self.make_reply(suppress, msg, "s", vec![DbusValue::String(desc.to_owned())])
            }
            "GetKeyBinding" => {
                let [DbusValue::Int32(_)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Action.GetKeyBinding expects (i)",
                    );
                };
                self.make_reply(suppress, msg, "s", vec![DbusValue::String(String::new())])
            }
            "GetActions" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Action.GetActions takes no arguments",
                    );
                }
                let items = if interactive {
                    vec![
                        DbusValue::Struct(vec![
                            DbusValue::String("press".to_owned()),
                            DbusValue::String("Activate control".to_owned()),
                            DbusValue::String(String::new()),
                        ]),
                        DbusValue::Struct(vec![
                            DbusValue::String("focus".to_owned()),
                            DbusValue::String("Move keyboard focus".to_owned()),
                            DbusValue::String(String::new()),
                        ]),
                    ]
                } else {
                    Vec::new()
                };
                self.make_reply(
                    suppress,
                    msg,
                    "a(sss)",
                    vec![DbusValue::Array {
                        elem_sig: "(sss)".to_owned(),
                        items,
                    }],
                )
            }
            "DoAction" => {
                let [DbusValue::Int32(action_idx)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Action.DoAction expects (i)",
                    );
                };
                let ok =
                    self.try_enqueue_node_action(idx, interactive, map_atspi_action(*action_idx));
                self.make_reply(suppress, msg, "b", vec![DbusValue::Bool(ok)])
            }
            _ => self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_ACTION}.{member}"),
            ),
        }
    }

    fn dispatch_component(
        &mut self,
        suppress: bool,
        msg: &DbusMessage,
        target: &DispatchTarget,
        member: &str,
    ) -> Option<DbusMessage> {
        let DispatchTarget::Node { idx } = *target else {
            return self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_INTERFACE,
                "interface org.a11y.atspi.Component not exposed on root",
            );
        };
        let rect = self.elements.get(idx).and_then(|e| e.rect);
        let [rx, ry, rw, rh] = rect_to_i32_tuple(rect);
        match member {
            "GetExtents" => {
                let [DbusValue::Uint32(_)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GetExtents expects (u)",
                    );
                };
                self.make_reply(
                    suppress,
                    msg,
                    "(iiii)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::Int32(rx),
                        DbusValue::Int32(ry),
                        DbusValue::Int32(rw),
                        DbusValue::Int32(rh),
                    ])],
                )
            }
            "GetPosition" => {
                let [DbusValue::Uint32(_)] = msg.body.as_slice() else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GetPosition expects (u)",
                    );
                };
                self.make_reply(
                    suppress,
                    msg,
                    "(ii)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::Int32(rx),
                        DbusValue::Int32(ry),
                    ])],
                )
            }
            "GetSize" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GetSize takes no arguments",
                    );
                }
                self.make_reply(
                    suppress,
                    msg,
                    "(ii)",
                    vec![DbusValue::Struct(vec![
                        DbusValue::Int32(rw),
                        DbusValue::Int32(rh),
                    ])],
                )
            }
            "Contains" => {
                let [
                    DbusValue::Int32(x),
                    DbusValue::Int32(y),
                    DbusValue::Uint32(_),
                ] = msg.body.as_slice()
                else {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.Contains expects (iiu)",
                    );
                };
                let inside = rect.is_some()
                    && rw > 0
                    && rh > 0
                    && *x >= rx
                    && *x < rx.saturating_add(rw)
                    && *y >= ry
                    && *y < ry.saturating_add(rh);
                self.make_reply(suppress, msg, "b", vec![DbusValue::Bool(inside)])
            }
            "GetLayer" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GetLayer takes no arguments",
                    );
                }
                self.make_reply(
                    suppress,
                    msg,
                    "u",
                    vec![DbusValue::Uint32(ATSPI_LAYER_WIDGET)],
                )
            }
            "GetAlpha" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GetAlpha takes no arguments",
                    );
                }
                self.make_reply(suppress, msg, "d", vec![DbusValue::Double(1.0)])
            }
            "GrabFocus" => {
                if !msg.body.is_empty() {
                    return self.make_error(
                        suppress,
                        msg,
                        ERR_INVALID_ARGS,
                        "Component.GrabFocus takes no arguments",
                    );
                }
                let interactive = self.is_node_interactive(idx);
                let ok = self.try_enqueue_node_action(idx, interactive, Some(AxAction::Focus));
                self.make_reply(suppress, msg, "b", vec![DbusValue::Bool(ok)])
            }
            _ => self.make_error(
                suppress,
                msg,
                ERR_UNKNOWN_METHOD,
                format!("unknown method {IFACE_COMPONENT}.{member}"),
            ),
        }
    }

    fn try_enqueue_node_action(
        &mut self,
        idx: usize,
        interactive: bool,
        action: Option<AxAction>,
    ) -> bool {
        if !interactive {
            return false;
        }
        let Some(action) = action else {
            return false;
        };
        let Some(el) = self.elements.get(idx) else {
            return false;
        };
        if (el.states & AxStates::DISABLED.bits()) != 0 {
            return false;
        }
        let live_nodes: Vec<u64> = self.elements.iter().map(|e| e.id).collect();
        let Some(resolved) = resolve_a11y_reverse_action(el.id, &live_nodes, action) else {
            return false;
        };
        self.enqueue_action(resolved);
        true
    }
}

fn rect_to_i32_tuple(rect: Option<[f32; 4]>) -> [i32; 4] {
    let Some([x, y, w, h]) = rect else {
        return [0, 0, 0, 0];
    };
    [
        f32_to_clamped_i32(x),
        f32_to_clamped_i32(y),
        f32_to_clamped_i32(w),
        f32_to_clamped_i32(h),
    ]
}

fn f32_to_clamped_i32(value: f32) -> i32 {
    let v = f64::from(value);
    if !v.is_finite() {
        return 0;
    }
    v.round().clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

#[cfg(any(all(unix, feature = "linux-atspi"), test))]
fn encode_hex_ascii(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0x0F)]));
    }
    out
}

#[cfg(any(all(target_os = "linux", feature = "linux-atspi"), test))]
fn parse_uid_from_proc_status(contents: &str) -> Option<String> {
    for line in contents.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let euid = rest.split_ascii_whitespace().nth(1)?;
            if !euid.is_empty() && euid.bytes().all(|b| b.is_ascii_digit()) {
                return Some(encode_hex_ascii(euid));
            }
            return None;
        }
    }
    None
}

#[cfg(any(all(unix, feature = "linux-atspi"), test))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum SaslReply {
    Ok(String),
    Data(String),
    Rejected(String),
    Error(String),
    Unexpected(String),
}

#[cfg(any(all(unix, feature = "linux-atspi"), test))]
fn parse_sasl_line(line: &str) -> SaslReply {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    if trimmed == "OK" {
        SaslReply::Ok(String::new())
    } else if let Some(rest) = trimmed.strip_prefix("OK ") {
        SaslReply::Ok(rest.to_owned())
    } else if trimmed == "DATA" {
        SaslReply::Data(String::new())
    } else if let Some(rest) = trimmed.strip_prefix("DATA ") {
        SaslReply::Data(rest.to_owned())
    } else if trimmed == "REJECTED" {
        SaslReply::Rejected(String::new())
    } else if let Some(rest) = trimmed.strip_prefix("REJECTED ") {
        SaslReply::Rejected(rest.to_owned())
    } else if trimmed == "ERROR" {
        SaslReply::Error(String::new())
    } else if let Some(rest) = trimmed.strip_prefix("ERROR ") {
        SaslReply::Error(rest.to_owned())
    } else {
        SaslReply::Unexpected(trimmed.to_owned())
    }
}

#[cfg(all(unix, feature = "linux-atspi"))]
mod transport {
    use std::io::{ErrorKind, Read, Write};
    use std::net::Shutdown;
    use std::os::unix::net::UnixStream;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, PoisonError};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use forma_kernel::{FormaError, NodeId};
    use forma_runtime::{AxAction, capability_denied};

    use super::{
        AtSpiBridgeConfig, AtSpiTreeState, DBUS_NAME_FLAG_DO_NOT_QUEUE,
        DBUS_REQUEST_NAME_REPLY_ALREADY_OWNER, DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER, DbusMessage,
        DbusMessageType, DbusValue, EXT, SaslReply, encode_hex_ascii, invalid_op,
        is_valid_bus_name, parse_dbus_unix_path, parse_sasl_line,
    };

    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
    const HANDSHAKE_IO_TIMEOUT: Duration = Duration::from_millis(500);
    const WORKER_READ_TIMEOUT: Duration = Duration::from_millis(50);
    const WORKER_WRITE_TIMEOUT: Duration = Duration::from_millis(500);
    const MAX_SASL_LINE_BYTES: usize = 4096;
    const MAX_SASL_ROUNDS: usize = 8;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum ReadOutcome {
        Disconnected,
        ProtocolError,
    }

    pub(super) struct FrameReader {
        header: [u8; 16],
        header_filled: usize,
        frame: Vec<u8>,
        frame_filled: usize,
        expected_len: usize,
    }

    impl FrameReader {
        pub(super) fn new() -> Self {
            Self {
                header: [0u8; 16],
                header_filled: 0,
                frame: Vec::new(),
                frame_filled: 0,
                expected_len: 0,
            }
        }

        pub(super) fn poll_frame(
            &mut self,
            stream: &mut UnixStream,
        ) -> Result<Option<DbusMessage>, ReadOutcome> {
            loop {
                if self.header_filled < 16 {
                    match stream.read(&mut self.header[self.header_filled..]) {
                        Ok(0) => return Err(ReadOutcome::Disconnected),
                        Ok(n) => {
                            self.header_filled += n;
                            if self.header_filled == 16 {
                                let Ok(total) = DbusMessage::frame_total_len(&self.header) else {
                                    return Err(ReadOutcome::ProtocolError);
                                };
                                self.expected_len = total;
                                self.frame = vec![0u8; total];
                                self.frame[..16].copy_from_slice(&self.header);
                                self.frame_filled = 16;
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e)
                            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                        {
                            return Ok(None);
                        }
                        Err(_) => return Err(ReadOutcome::Disconnected),
                    }
                } else if self.frame_filled < self.expected_len {
                    match stream.read(&mut self.frame[self.frame_filled..self.expected_len]) {
                        Ok(0) => return Err(ReadOutcome::Disconnected),
                        Ok(n) => self.frame_filled += n,
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(e)
                            if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                        {
                            return Ok(None);
                        }
                        Err(_) => return Err(ReadOutcome::Disconnected),
                    }
                } else {
                    let completed = std::mem::take(&mut self.frame);
                    self.header_filled = 0;
                    self.frame_filled = 0;
                    self.expected_len = 0;
                    return DbusMessage::decode(&completed)
                        .map(Some)
                        .map_err(|_| ReadOutcome::ProtocolError);
                }
            }
        }
    }

    pub(super) fn write_all_until(
        stream: &mut UnixStream,
        mut data: &[u8],
        deadline: Instant,
    ) -> Result<(), FormaError> {
        while !data.is_empty() {
            match stream.write(data) {
                Ok(0) => {
                    return Err(capability_denied(EXT, "D-Bus socket closed during write"));
                }
                Ok(n) => data = &data[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if Instant::now() >= deadline {
                        return Err(capability_denied(EXT, "D-Bus write timed out"));
                    }
                }
                Err(e) => {
                    return Err(capability_denied(EXT, format!("D-Bus write failed: {e}")));
                }
            }
        }
        Ok(())
    }

    fn read_sasl_line(stream: &mut UnixStream, deadline: Instant) -> Result<String, FormaError> {
        let mut line = Vec::with_capacity(64);
        // Read strictly one byte at a time so pipelined binary frame bytes after OK\r\n are never buffered away.
        let mut byte = [0u8; 1];
        loop {
            match stream.read(&mut byte) {
                Ok(0) => {
                    return Err(capability_denied(EXT, "D-Bus EOF during SASL handshake"));
                }
                Ok(_) => {
                    let b = byte[0];
                    line.push(b);
                    if b == b'\n' {
                        return String::from_utf8(line).map_err(|_| {
                            capability_denied(EXT, "non-UTF-8 line in D-Bus SASL handshake")
                        });
                    }
                    if line.len() > MAX_SASL_LINE_BYTES {
                        return Err(capability_denied(
                            EXT,
                            "D-Bus SASL line exceeded 4096 bytes",
                        ));
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if Instant::now() >= deadline {
                        return Err(capability_denied(EXT, "D-Bus SASL handshake timed out"));
                    }
                }
                Err(e) => {
                    return Err(capability_denied(
                        EXT,
                        format!("D-Bus SASL read failed: {e}"),
                    ));
                }
            }
        }
    }

    fn resolve_auth_uid_hex() -> Option<String> {
        #[cfg(target_os = "linux")]
        if let Ok(status) = std::fs::read_to_string("/proc/self/status")
            && let Some(hex) = super::parse_uid_from_proc_status(&status)
        {
            return Some(hex);
        }
        std::env::var("UID")
            .ok()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .map(|s| encode_hex_ascii(&s))
    }

    fn sasl_external_handshake(
        stream: &mut UnixStream,
        deadline: Instant,
    ) -> Result<(), FormaError> {
        write_all_until(stream, &[0u8], deadline)?;
        let uid_hex = resolve_auth_uid_hex();
        let initial_cmd = match uid_hex.as_deref() {
            Some(hex) => format!("AUTH EXTERNAL {hex}\r\n"),
            None => "AUTH EXTERNAL\r\n".to_owned(),
        };
        write_all_until(stream, initial_cmd.as_bytes(), deadline)?;

        for _ in 0..MAX_SASL_ROUNDS {
            let line = read_sasl_line(stream, deadline)?;
            match parse_sasl_line(&line) {
                SaslReply::Data(_) => {
                    let reply = match uid_hex.as_deref() {
                        Some(hex) => format!("DATA {hex}\r\n"),
                        None => "DATA\r\n".to_owned(),
                    };
                    write_all_until(stream, reply.as_bytes(), deadline)?;
                }
                SaslReply::Ok(_) => {
                    write_all_until(stream, b"BEGIN\r\n", deadline)?;
                    return Ok(());
                }
                SaslReply::Rejected(detail) => {
                    return Err(capability_denied(
                        EXT,
                        format!("D-Bus SASL EXTERNAL rejected: {detail}"),
                    ));
                }
                SaslReply::Error(detail) => {
                    return Err(capability_denied(
                        EXT,
                        format!("D-Bus SASL error: {detail}"),
                    ));
                }
                SaslReply::Unexpected(raw) => {
                    return Err(capability_denied(
                        EXT,
                        format!("unexpected D-Bus SASL response: {raw}"),
                    ));
                }
            }
        }
        Err(capability_denied(
            EXT,
            "D-Bus SASL handshake exceeded max rounds",
        ))
    }

    fn read_reply_for_serial(
        reader: &mut FrameReader,
        stream: &mut UnixStream,
        expected_serial: u32,
        deadline: Instant,
    ) -> Result<DbusMessage, FormaError> {
        loop {
            if Instant::now() >= deadline {
                return Err(capability_denied(
                    EXT,
                    "timed out waiting for D-Bus registration reply",
                ));
            }
            match reader.poll_frame(stream) {
                Ok(None) => continue,
                Ok(Some(msg)) => {
                    if matches!(
                        msg.msg_type,
                        DbusMessageType::MethodReturn | DbusMessageType::Error
                    ) && msg.reply_serial == Some(expected_serial)
                    {
                        return Ok(msg);
                    }
                    // Skip intervening SIGNAL frames (e.g. NameAcquired) and unrelated replies.
                }
                Err(ReadOutcome::Disconnected) => {
                    return Err(capability_denied(
                        EXT,
                        "D-Bus socket disconnected during registration",
                    ));
                }
                Err(ReadOutcome::ProtocolError) => {
                    return Err(capability_denied(
                        EXT,
                        "D-Bus wire protocol error during registration",
                    ));
                }
            }
        }
    }

    fn write_frame_worker(stream: &mut UnixStream, bytes: &[u8]) -> bool {
        let mut remaining = bytes;
        let deadline = Instant::now() + WORKER_WRITE_TIMEOUT;
        while !remaining.is_empty() {
            match stream.write(remaining) {
                Ok(0) => return false,
                Ok(n) => remaining = &remaining[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if Instant::now() >= deadline {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
        true
    }

    struct AtSpiInner {
        state: Mutex<AtSpiTreeState>,
        connected: AtomicBool,
        shutdown: AtomicBool,
        unique_name: String,
        bus_name: Option<String>,
    }

    /// Live AT-SPI2 D-Bus bridge backed by a pure-Rust D-Bus 1.0 `UnixStream` worker thread.
    pub struct AtSpiDbusBridge {
        inner: Arc<AtSpiInner>,
        stream_shutdown: Option<UnixStream>,
        worker: Option<JoinHandle<()>>,
    }

    impl std::fmt::Debug for AtSpiDbusBridge {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("AtSpiDbusBridge")
                .field("connected", &self.is_connected())
                .field("unique_name", &self.inner.unique_name)
                .field("bus_name", &self.inner.bus_name)
                .finish_non_exhaustive()
        }
    }

    impl Drop for AtSpiDbusBridge {
        fn drop(&mut self) {
            self.inner.shutdown.store(true, Ordering::Release);
            self.inner.connected.store(false, Ordering::Release);
            if let Some(stream) = self.stream_shutdown.take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    impl AtSpiDbusBridge {
        /// Connects using `AT_SPI_BUS_ADDRESS` (preferred) or `DBUS_SESSION_BUS_ADDRESS`.
        ///
        /// # Errors
        /// Returns [`FormaError::CapabilityDenied`] if neither env var is set, transport is
        /// unsupported, socket is unreachable, or handshake fails; [`FormaError::InvalidOperation`]
        /// if `config.bus_name` is invalid or thread spawn fails.
        pub fn connect_from_env(config: AtSpiBridgeConfig) -> Result<Self, FormaError> {
            let addr = std::env::var("AT_SPI_BUS_ADDRESS")
                .ok()
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    std::env::var("DBUS_SESSION_BUS_ADDRESS")
                        .ok()
                        .filter(|s| !s.is_empty())
                })
                .ok_or_else(|| {
                    capability_denied(
                        EXT,
                        "neither AT_SPI_BUS_ADDRESS nor DBUS_SESSION_BUS_ADDRESS is set",
                    )
                })?;
            Self::connect_address(&addr, config)
        }

        /// Connects to an explicit D-Bus address (e.g. `unix:path=/tmp/dbus-xxx,guid=...`).
        ///
        /// # Errors
        /// Returns [`FormaError::CapabilityDenied`] on invalid/unsupported address, connection
        /// failure, SASL rejection, or `RequestName` refusal; [`FormaError::InvalidOperation`]
        /// if `config.bus_name` is invalid or spawning the reader thread fails.
        pub fn connect_address(
            address: &str,
            config: AtSpiBridgeConfig,
        ) -> Result<Self, FormaError> {
            if let Some(name) = config.bus_name.as_deref()
                && !is_valid_bus_name(name)
            {
                return Err(invalid_op(format!("invalid D-Bus bus name: {name:?}")));
            }
            let path = parse_dbus_unix_path(address)?;
            let mut stream = UnixStream::connect(&path).map_err(|e| {
                capability_denied(EXT, format!("failed to connect D-Bus socket '{path}': {e}"))
            })?;
            stream
                .set_read_timeout(Some(HANDSHAKE_IO_TIMEOUT))
                .map_err(|e| capability_denied(EXT, format!("failed to set read timeout: {e}")))?;
            stream
                .set_write_timeout(Some(HANDSHAKE_IO_TIMEOUT))
                .map_err(|e| capability_denied(EXT, format!("failed to set write timeout: {e}")))?;

            let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
            sasl_external_handshake(&mut stream, deadline)?;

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
            let hello_bytes = hello.encode()?;
            write_all_until(&mut stream, &hello_bytes, deadline)?;
            let hello_reply = read_reply_for_serial(&mut reader, &mut stream, 1, deadline)?;
            if hello_reply.msg_type == DbusMessageType::Error {
                return Err(capability_denied(
                    EXT,
                    format!(
                        "D-Bus Hello returned error: {:?}",
                        hello_reply.error_name.as_deref().unwrap_or("unknown")
                    ),
                ));
            }
            let unique_name = match hello_reply.body.as_slice() {
                [DbusValue::String(name)] if !name.is_empty() => name.clone(),
                _ => {
                    return Err(capability_denied(
                        EXT,
                        "D-Bus Hello reply missing unique bus name",
                    ));
                }
            };

            let acquired_bus_name = if let Some(name) = config.bus_name.clone() {
                let req = DbusMessage::method_call(
                    2,
                    Some("org.freedesktop.DBus".to_owned()),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus".to_owned()),
                    "RequestName",
                    "su",
                    vec![
                        DbusValue::String(name.clone()),
                        DbusValue::Uint32(DBUS_NAME_FLAG_DO_NOT_QUEUE),
                    ],
                );
                let req_bytes = req.encode()?;
                write_all_until(&mut stream, &req_bytes, deadline)?;
                let req_reply = read_reply_for_serial(&mut reader, &mut stream, 2, deadline)?;
                if req_reply.msg_type == DbusMessageType::Error {
                    return Err(capability_denied(
                        EXT,
                        format!(
                            "D-Bus RequestName returned error: {:?}",
                            req_reply.error_name.as_deref().unwrap_or("unknown")
                        ),
                    ));
                }
                match req_reply.body.as_slice() {
                    [
                        DbusValue::Uint32(
                            DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER
                            | DBUS_REQUEST_NAME_REPLY_ALREADY_OWNER,
                        ),
                    ] => Some(name),
                    other => {
                        return Err(capability_denied(
                            EXT,
                            format!("D-Bus RequestName '{name}' refused: {other:?}"),
                        ));
                    }
                }
            } else {
                None
            };

            stream
                .set_read_timeout(Some(WORKER_READ_TIMEOUT))
                .map_err(|e| capability_denied(EXT, format!("failed to set read timeout: {e}")))?;
            stream
                .set_write_timeout(Some(WORKER_WRITE_TIMEOUT))
                .map_err(|e| capability_denied(EXT, format!("failed to set write timeout: {e}")))?;
            let stream_shutdown = stream.try_clone().map_err(|e| {
                capability_denied(EXT, format!("failed to clone D-Bus socket: {e}"))
            })?;

            let mut tree = AtSpiTreeState::new(config.app_name);
            tree.unique_name = unique_name.clone();
            tree.next_serial = if acquired_bus_name.is_some() { 3 } else { 2 };

            let inner = Arc::new(AtSpiInner {
                state: Mutex::new(tree),
                connected: AtomicBool::new(true),
                shutdown: AtomicBool::new(false),
                unique_name,
                bus_name: acquired_bus_name,
            });
            let worker_inner = Arc::clone(&inner);
            let worker = thread::Builder::new()
                .name("forma-atspi-dbus".to_owned())
                .spawn(move || {
                    while !worker_inner.shutdown.load(Ordering::Acquire) {
                        match reader.poll_frame(&mut stream) {
                            Ok(None) => continue,
                            Ok(Some(msg)) => {
                                let reply = {
                                    let mut guard = worker_inner
                                        .state
                                        .lock()
                                        .unwrap_or_else(PoisonError::into_inner);
                                    guard.dispatch(&msg)
                                };
                                // Lock is released BEFORE performing socket writes.
                                if let Some(reply_msg) = reply {
                                    let Ok(encoded) = reply_msg.encode() else {
                                        continue;
                                    };
                                    if !write_frame_worker(&mut stream, &encoded) {
                                        break;
                                    }
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    worker_inner.connected.store(false, Ordering::Release);
                })
                .map_err(|e| invalid_op(format!("failed to spawn AT-SPI2 worker thread: {e}")))?;

            Ok(Self {
                inner,
                stream_shutdown: Some(stream_shutdown),
                worker: Some(worker),
            })
        }

        /// Returns `true` while the D-Bus socket and worker loop are alive.
        #[must_use]
        pub fn is_connected(&self) -> bool {
            self.inner.connected.load(Ordering::Acquire)
        }

        /// Returns the bus-assigned unique name (e.g. `":1.42"`), if connected.
        #[must_use]
        pub fn unique_name(&self) -> Option<String> {
            self.is_connected().then(|| self.inner.unique_name.clone())
        }

        /// Returns the acquired well-known bus name, if requested and acquired.
        #[must_use]
        pub fn bus_name(&self) -> Option<String> {
            self.is_connected()
                .then(|| self.inner.bus_name.clone())
                .flatten()
        }

        /// Decodes and incrementally merges an AccessKit v3 update into the exported tree.
        ///
        /// # Errors
        /// Returns [`FormaError::InvalidOperation`] on malformed payloads.
        pub fn apply_accesskit(&self, bytes: &[u8]) -> Result<(), FormaError> {
            let mut guard = self
                .inner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.apply_accesskit(bytes)
        }

        /// Seeds `elements` and `focus` from a pre-connect [`AtSpiTreeState`] snapshot,
        /// preserving the live bridge's `unique_name`, `next_serial`, `app_name`, and
        /// `pending_actions`.
        pub(crate) fn seed_elements_from(&self, tree: &AtSpiTreeState) {
            let mut guard = self
                .inner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.elements = tree.elements.clone();
            guard.focus = tree.focus;
        }

        /// Drains validated reverse semantic actions (`DoAction` / `GrabFocus`).
        #[must_use]
        pub fn take_semantic_actions(&self) -> Vec<(NodeId, AxAction)> {
            let mut guard = self
                .inner
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            guard.take_semantic_actions()
        }
    }
}

#[cfg(all(unix, feature = "linux-atspi"))]
pub use transport::AtSpiDbusBridge;

#[cfg(not(all(unix, feature = "linux-atspi")))]
mod stub {
    use forma_kernel::{FormaError, NodeId};
    use forma_runtime::{AxAction, capability_denied};

    use super::{AtSpiBridgeConfig, AtSpiTreeState, EXT};

    const REASON: &str = "AT-SPI2 D-Bus bridge requires unix target and feature linux-atspi";

    /// Stub AT-SPI2 D-Bus bridge on non-Unix targets or when feature `linux-atspi` is disabled.
    #[derive(Debug)]
    pub struct AtSpiDbusBridge;

    impl AtSpiDbusBridge {
        /// Stub connect returning [`FormaError::CapabilityDenied`].
        ///
        /// # Errors
        /// Always returns [`FormaError::CapabilityDenied`].
        pub fn connect_from_env(_config: AtSpiBridgeConfig) -> Result<Self, FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        /// Stub connect returning [`FormaError::CapabilityDenied`].
        ///
        /// # Errors
        /// Always returns [`FormaError::CapabilityDenied`].
        pub fn connect_address(
            _address: &str,
            _config: AtSpiBridgeConfig,
        ) -> Result<Self, FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        /// Always returns `false` on the stub bridge.
        #[must_use]
        pub fn is_connected(&self) -> bool {
            false
        }

        /// Always returns `None` on the stub bridge.
        #[must_use]
        pub fn unique_name(&self) -> Option<String> {
            None
        }

        /// Always returns `None` on the stub bridge.
        #[must_use]
        pub fn bus_name(&self) -> Option<String> {
            None
        }

        /// Stub AccessKit update returning [`FormaError::CapabilityDenied`].
        ///
        /// # Errors
        /// Always returns [`FormaError::CapabilityDenied`].
        pub fn apply_accesskit(&self, _bytes: &[u8]) -> Result<(), FormaError> {
            Err(capability_denied(EXT, REASON))
        }

        /// No-op on the stub bridge.
        #[cfg_attr(not(feature = "linux-atspi"), allow(dead_code))]
        pub(crate) fn seed_elements_from(&self, _tree: &AtSpiTreeState) {}

        /// Always returns an empty action vector on the stub bridge.
        #[must_use]
        pub fn take_semantic_actions(&self) -> Vec<(NodeId, AxAction)> {
            Vec::new()
        }
    }
}

#[cfg(not(all(unix, feature = "linux-atspi")))]
pub use stub::AtSpiDbusBridge;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::{AccessibilityTree, AxStates, NodeId, Rect, Role};

    use super::*;

    fn pack_id(node: NodeId) -> u64 {
        (u64::from(node.index) << 32) | u64::from(node.generation)
    }

    #[cfg(all(unix, feature = "linux-atspi"))]
    fn button_v3_update(node: NodeId, name: &str, states: AxStates, rect: Rect) -> Vec<u8> {
        let mut tree = AccessibilityTree::default();
        tree.register(node, Role::Button, name).unwrap();
        tree.update_states(node, states).unwrap();
        tree.update_rect(node, rect).unwrap();
        if states.intersects(AxStates::FOCUSED) {
            tree.set_focus(Some(node)).unwrap();
        }
        let update = tree.take_tree_update().unwrap();
        forma_runtime::encode_tree_update(&update, &tree)
    }

    #[test]
    fn dbus_wire_roundtrips_endian_alignment_and_empty_arrays() {
        let msg = DbusMessage::method_call(
            7,
            Some("org.formaui.Test".to_owned()),
            ATSPI_ROOT_PATH,
            Some("org.example.Echo".to_owned()),
            "PingAll",
            "ybnqiuxtdsogva(so)a{sv}",
            vec![
                DbusValue::Byte(0xAB),
                DbusValue::Bool(true),
                DbusValue::Int16(-1234),
                DbusValue::Uint16(54321),
                DbusValue::Int32(-99999),
                DbusValue::Uint32(42),
                DbusValue::Int64(-123_456_789_012),
                DbusValue::Uint64(987_654_321_098),
                DbusValue::Double(1.25),
                DbusValue::String("提交".to_owned()),
                DbusValue::ObjectPath("/org/a11y/atspi/accessible/1".to_owned()),
                DbusValue::Signature("a(so)".to_owned()),
                DbusValue::Variant(Box::new(DbusValue::String("nested".to_owned()))),
                DbusValue::Array {
                    elem_sig: "(so)".to_owned(),
                    items: Vec::new(),
                },
                DbusValue::Array {
                    elem_sig: "{sv}".to_owned(),
                    items: vec![DbusValue::DictEntry(
                        Box::new(DbusValue::String("k".to_owned())),
                        Box::new(DbusValue::Variant(Box::new(DbusValue::Uint32(7)))),
                    )],
                },
            ],
        );
        let wire = msg.encode().expect("encode valid message");
        let decoded = DbusMessage::decode(&wire).expect("decode valid message");
        assert_eq!(decoded, msg);

        // Verify empty a(so) body alignment produces exact 4-byte post-length pad.
        let empty_arr = DbusMessage::method_return(
            1,
            1,
            None,
            "a(so)",
            vec![DbusValue::Array {
                elem_sig: "(so)".to_owned(),
                items: Vec::new(),
            }],
        );
        let arr_wire = empty_arr.encode().expect("encode empty a(so)");
        let body_len = u32::from_le_bytes(arr_wire[4..8].try_into().unwrap());
        assert_eq!(body_len, 8);
        let fields_len = u32::from_le_bytes(arr_wire[12..16].try_into().unwrap()) as usize;
        let body_start = (16 + fields_len).div_ceil(8) * 8;
        assert_eq!(&arr_wire[body_start..], &[0u8; 8]);
        assert_eq!(DbusMessage::decode(&arr_wire).unwrap(), empty_arr);

        // Big-endian ('B') minimal method return decode parity.
        let mut be = vec![
            b'B', 2, 0, 1, // endian, MethodReturn, flags, version
            0, 0, 0, 4, // body_len = 4
            0, 0, 0, 9, // serial = 9
            0, 0, 0, 15, // fields_len = 15 (reply_serial(8) + signature(7))
        ];
        // Field 5: REPLY_SERIAL = u(3)
        be.extend_from_slice(&[5, 1, b'u', 0, 0, 0, 0, 3]);
        // Field 8: SIGNATURE = g("i") -> variant sig "g\0", then value len=1, "i", "\0"
        be.extend_from_slice(&[8, 1, b'g', 0, 1, b'i', 0]);
        // Header end pad to 8 bytes (16 + 15 = 31 -> 32)
        be.push(0);
        // Body: i32(-42) in BE
        be.extend_from_slice(&(-42i32).to_be_bytes());
        let be_msg = DbusMessage::decode(&be).expect("decode BE frame");
        assert_eq!(be_msg.serial, 9);
        assert_eq!(be_msg.reply_serial, Some(3));
        assert_eq!(be_msg.body, vec![DbusValue::Int32(-42)]);
    }

    #[test]
    fn dbus_wire_rejects_malformed_headers_paths_bools_and_oversized_frames() {
        let mut bad_serial = [0u8; 16];
        bad_serial[0] = b'l';
        bad_serial[1] = 1;
        bad_serial[3] = 1;
        assert!(DbusMessage::frame_total_len(&bad_serial).is_err());

        let mut bad_version = bad_serial;
        bad_version[3] = 2;
        bad_version[8] = 1;
        assert!(DbusMessage::frame_total_len(&bad_version).is_err());

        for bad_type in [0u8, 5u8] {
            let mut hdr = bad_serial;
            hdr[1] = bad_type;
            hdr[8] = 1;
            assert!(DbusMessage::frame_total_len(&hdr).is_err());
        }

        let mut oversized_hdr = bad_serial;
        oversized_hdr[8] = 1;
        oversized_hdr[12..16].copy_from_slice(&(MAX_DBUS_HEADER_BYTES as u32 + 1).to_le_bytes());
        assert!(DbusMessage::frame_total_len(&oversized_hdr).is_err());

        let mut oversized_body = bad_serial;
        oversized_body[8] = 1;
        oversized_body[4..8].copy_from_slice(&(MAX_DBUS_MESSAGE_BYTES as u32).to_le_bytes());
        assert!(DbusMessage::frame_total_len(&oversized_body).is_err());

        let invalid_path =
            DbusMessage::method_call(1, None, "/bad//path", None, "Ping", "", Vec::new());
        assert!(invalid_path.encode().is_err());

        let sig_mismatch = DbusMessage::method_call(1, None, "/", None, "Ping", "i", Vec::new());
        assert!(sig_mismatch.encode().is_err());

        let unix_fd_msg =
            DbusMessage::method_call(1, None, "/", None, "Fd", "h", vec![DbusValue::Uint32(0)]);
        assert!(unix_fd_msg.encode().is_err());

        let deep_sig = format!(
            "{}{}",
            "(".repeat(MAX_DBUS_DEPTH + 1),
            ")".repeat(MAX_DBUS_DEPTH + 1)
        );
        let mut deep_val = DbusValue::Byte(0);
        for _ in 0..=MAX_DBUS_DEPTH {
            deep_val = DbusValue::Struct(vec![deep_val]);
        }
        let deep_msg =
            DbusMessage::method_call(1, None, "/", None, "Deep", deep_sig, vec![deep_val]);
        assert!(deep_msg.encode().is_err());

        let valid_bool = DbusMessage::method_return(1, 1, None, "b", vec![DbusValue::Bool(true)]);
        let mut bad_bool_wire = valid_bool.encode().unwrap();
        let len = bad_bool_wire.len();
        bad_bool_wire[len - 4..len].copy_from_slice(&2u32.to_le_bytes());
        assert!(DbusMessage::decode(&bad_bool_wire).is_err());

        let mut trailing = valid_bool.encode().unwrap();
        trailing.push(0);
        assert!(DbusMessage::decode(&trailing).is_err());

        let valid_str =
            DbusMessage::method_return(1, 1, None, "s", vec![DbusValue::String("ok".to_owned())]);
        let mut bad_utf8 = valid_str.encode().unwrap();
        let slen = bad_utf8.len();
        bad_utf8[slen - 3] = 0xFF;
        assert!(DbusMessage::decode(&bad_utf8).is_err());
    }

    #[test]
    fn dbus_address_parser_accepts_unix_path_and_rejects_unsupported_transports() {
        assert_eq!(
            parse_dbus_unix_path("unix:path=/tmp/dbus-abc,guid=1234").unwrap(),
            "/tmp/dbus-abc"
        );
        assert_eq!(
            parse_dbus_unix_path("unix:path=/tmp/dir%20one/bus.sock").unwrap(),
            "/tmp/dir one/bus.sock"
        );
        assert_eq!(
            parse_dbus_unix_path("tcp:host=127.0.0.1,port=1234;unix:path=/tmp/fallback.sock")
                .unwrap(),
            "/tmp/fallback.sock"
        );
        for bad in [
            "",
            "tcp:host=127.0.0.1,port=1234",
            "unix:abstract=/tmp/dbus-abs",
            "unix:path=",
            "unix:path=/tmp/bad%00.sock",
            "unix:path=/tmp/bad%2",
        ] {
            assert!(
                parse_dbus_unix_path(bad).is_err(),
                "expected reject for {bad:?}"
            );
        }
    }

    #[test]
    fn atspi_sasl_parser_handles_ok_data_rejected_and_uid_hex() {
        assert_eq!(encode_hex_ascii("1000"), "31303030");
        let status = "Name:\tforma\nUid:\t1000\t1001\t1000\t1000\nGid:\t1000\n";
        assert_eq!(
            parse_uid_from_proc_status(status),
            Some("31303031".to_owned())
        );
        assert_eq!(
            parse_sasl_line("OK 0123abcd\r\n"),
            SaslReply::Ok("0123abcd".to_owned())
        );
        assert_eq!(parse_sasl_line("DATA\r\n"), SaslReply::Data(String::new()));
        assert_eq!(
            parse_sasl_line("REJECTED EXTERNAL\r\n"),
            SaslReply::Rejected("EXTERNAL".to_owned())
        );
        assert_eq!(
            parse_sasl_line("ERROR bad\r\n"),
            SaslReply::Error("bad".to_owned())
        );
        assert!(matches!(
            parse_sasl_line("OKAY nope\r\n"),
            SaslReply::Unexpected(_)
        ));
    }

    #[test]
    fn atspi_role_interactivity_helper_matches_kernel_role() {
        let all = [
            Role::Button,
            Role::TextInput,
            Role::Switch,
            Role::Checkbox,
            Role::Radio,
            Role::Link,
            Role::Slider,
            Role::Tab,
            Role::TabPanel,
            Role::Dialog,
            Role::Image,
            Role::Text,
            Role::Heading,
            Role::List,
            Role::ListItem,
            Role::Navigation,
            Role::Generic,
            Role::ProgressBar,
            Role::Alert,
            Role::Menu,
            Role::MenuItem,
            Role::Tree,
            Role::Grid,
            Role::ComboBox,
            Role::Tooltip,
            Role::TabList,
            Role::Status,
        ];
        for role in all {
            assert_eq!(is_interactive_role_byte(role as u8), role.is_interactive());
        }
    }

    #[test]
    fn atspi_dispatch_maps_roles_states_actions_and_stale_nodes() {
        assert_eq!(map_role_to_atspi(Role::Status as u8), 54);
        assert_eq!(map_role_to_atspi(Role::Grid as u8), 55);
        assert_eq!(map_role_to_atspi(Role::Heading as u8), 83);
        assert_eq!(map_role_to_atspi(Role::Link as u8), 88);
        assert_eq!(map_role_to_atspi(Role::Navigation as u8), 110);
        assert_eq!(map_role_to_atspi(Role::Button as u8), 43);

        let st = map_states_to_atspi(
            Role::Button as u8,
            AxStates::MULTISELECTABLE.union(AxStates::PRESSED).bits(),
        );
        assert_ne!(st[0] & (1 << 18), 0, "MULTISELECTABLE bit 18");
        assert_ne!(st[0] & (1 << 20), 0, "PRESSED bit 20");
        assert_ne!(st[0] & (1 << 8), 0, "ENABLED bit 8");
        assert_ne!(st[0] & (1 << 11), 0, "FOCUSABLE bit 11");

        let btn = NodeId {
            index: 3,
            generation: 2,
        };
        let disabled_btn = NodeId {
            index: 4,
            generation: 1,
        };
        let mut tree = AccessibilityTree::default();
        tree.register(btn, Role::Button, "保存").unwrap();
        tree.update_rect(
            btn,
            Rect {
                x: 10.2,
                y: 20.6,
                width: 100.0,
                height: 40.0,
            },
        )
        .unwrap();
        tree.register(disabled_btn, Role::Button, "禁用").unwrap();
        tree.update_states(disabled_btn, AxStates::DISABLED)
            .unwrap();
        let update = tree.take_tree_update().unwrap();
        let v3 = forma_runtime::encode_tree_update(&update, &tree);

        let mut state = AtSpiTreeState::new("FormaTest");
        state.apply_accesskit(&v3).unwrap();

        let introspect = DbusMessage::method_call(
            1,
            None,
            ATSPI_ROOT_PATH,
            Some(IFACE_INTROSPECTABLE.to_owned()),
            "Introspect",
            "",
            Vec::new(),
        );
        let xml_reply = state.dispatch(&introspect).unwrap();
        assert_eq!(xml_reply.msg_type, DbusMessageType::MethodReturn);
        let xml = match &xml_reply.body[0] {
            DbusValue::String(s) => s.as_str(),
            other => panic!("unexpected xml body: {other:?}"),
        };
        assert!(xml.contains(IFACE_PEER));
        assert!(xml.contains(&format!("<node name=\"{}\"/>", pack_id(btn))));

        let prop_get = DbusMessage::method_call(
            2,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_PROPERTIES.to_owned()),
            "Get",
            "ss",
            vec![
                DbusValue::String(IFACE_ACCESSIBLE.to_owned()),
                DbusValue::String("Name".to_owned()),
            ],
        );
        assert_eq!(
            state.dispatch(&prop_get).unwrap().body,
            vec![DbusValue::Variant(Box::new(DbusValue::String(
                "保存".to_owned()
            )))]
        );

        let prop_get_all = DbusMessage::method_call(
            3,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_PROPERTIES.to_owned()),
            "GetAll",
            "s",
            vec![DbusValue::String(IFACE_ACCESSIBLE.to_owned())],
        );
        assert_eq!(
            state.dispatch(&prop_get_all).unwrap().msg_type,
            DbusMessageType::MethodReturn
        );

        let prop_set = DbusMessage::method_call(
            4,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_PROPERTIES.to_owned()),
            "Set",
            "ssv",
            vec![
                DbusValue::String(IFACE_ACCESSIBLE.to_owned()),
                DbusValue::String("Name".to_owned()),
                DbusValue::Variant(Box::new(DbusValue::String("x".to_owned()))),
            ],
        );
        assert_eq!(
            state.dispatch(&prop_set).unwrap().error_name.as_deref(),
            Some(ERR_PROPERTY_READ_ONLY)
        );

        let action_names = DbusMessage::method_call(
            40,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_ACTION.to_owned()),
            "GetName",
            "i",
            vec![DbusValue::Int32(0)],
        );
        assert_eq!(
            state.dispatch(&action_names).unwrap().body,
            vec![DbusValue::String("press".to_owned())]
        );

        let get_actions = DbusMessage::method_call(
            41,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_ACTION.to_owned()),
            "GetActions",
            "",
            Vec::new(),
        );
        assert_eq!(
            state.dispatch(&get_actions).unwrap().msg_type,
            DbusMessageType::MethodReturn
        );

        let extents = DbusMessage::method_call(
            42,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_COMPONENT.to_owned()),
            "GetExtents",
            "u",
            vec![DbusValue::Uint32(0)],
        );
        assert_eq!(
            state.dispatch(&extents).unwrap().body,
            vec![DbusValue::Struct(vec![
                DbusValue::Int32(10),
                DbusValue::Int32(21),
                DbusValue::Int32(100),
                DbusValue::Int32(40),
            ])]
        );

        let contains = DbusMessage::method_call(
            43,
            None,
            node_object_path(pack_id(btn)),
            Some(IFACE_COMPONENT.to_owned()),
            "Contains",
            "iiu",
            vec![
                DbusValue::Int32(50),
                DbusValue::Int32(30),
                DbusValue::Uint32(0),
            ],
        );
        assert_eq!(
            state.dispatch(&contains).unwrap().body,
            vec![DbusValue::Bool(true)]
        );

        let disabled_act = DbusMessage::method_call(
            5,
            None,
            node_object_path(pack_id(disabled_btn)),
            Some(IFACE_ACTION.to_owned()),
            "DoAction",
            "i",
            vec![DbusValue::Int32(0)],
        );
        assert_eq!(
            state.dispatch(&disabled_act).unwrap().body,
            vec![DbusValue::Bool(false)]
        );
        let disabled_focus = DbusMessage::method_call(
            6,
            None,
            node_object_path(pack_id(disabled_btn)),
            Some(IFACE_COMPONENT.to_owned()),
            "GrabFocus",
            "",
            Vec::new(),
        );
        assert_eq!(
            state.dispatch(&disabled_focus).unwrap().body,
            vec![DbusValue::Bool(false)]
        );
        assert!(state.take_semantic_actions().is_empty());

        let mut no_reply = DbusMessage::method_call(
            7,
            None,
            ATSPI_ROOT_PATH,
            Some(IFACE_PEER.to_owned()),
            "Ping",
            "",
            Vec::new(),
        );
        no_reply.flags = DBUS_FLAG_NO_REPLY_EXPECTED;
        assert!(state.dispatch(&no_reply).is_none());

        let stale = DbusMessage::method_call(
            8,
            None,
            node_object_path(999_999),
            Some(IFACE_ACCESSIBLE.to_owned()),
            "GetRole",
            "",
            Vec::new(),
        );
        assert_eq!(
            state.dispatch(&stale).unwrap().error_name.as_deref(),
            Some(ERR_UNKNOWN_OBJECT)
        );

        // FIFO bounded at MAX_ATSPI_ACTION_QUEUE (256), drop-oldest.
        for s in 1..=(MAX_ATSPI_ACTION_QUEUE as u32 + 10) {
            let act = DbusMessage::method_call(
                100 + s,
                None,
                node_object_path(pack_id(btn)),
                Some(IFACE_ACTION.to_owned()),
                "DoAction",
                "i",
                vec![DbusValue::Int32(0)],
            );
            assert_eq!(
                state.dispatch(&act).unwrap().body,
                vec![DbusValue::Bool(true)]
            );
        }
        assert_eq!(state.take_semantic_actions().len(), MAX_ATSPI_ACTION_QUEUE);
    }

    #[cfg(all(unix, feature = "linux-atspi"))]
    mod live_tests {
        use std::collections::HashMap;
        use std::io::{ErrorKind, Read, Write};
        use std::os::unix::net::{UnixListener, UnixStream};
        use std::path::PathBuf;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        use std::thread::{self, JoinHandle};
        use std::time::{Duration, Instant};

        use super::super::transport::{FrameReader, write_all_until};
        use super::*;

        static SOCK_SEQ: AtomicU64 = AtomicU64::new(1);

        struct TempSockGuard(PathBuf);

        impl Drop for TempSockGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        enum ClientPhase {
            NeedNul,
            SaslAuth,
            SaslData,
            SaslBegin,
            Active {
                unique_name: String,
                reader: FrameReader,
            },
        }

        struct RouterClient {
            stream: UnixStream,
            phase: ClientPhase,
            line_buf: Vec<u8>,
        }

        struct TestDbusRouter {
            _guard: TempSockGuard,
            address: String,
            shutdown: Arc<AtomicBool>,
            worker: Option<JoinHandle<()>>,
        }

        impl Drop for TestDbusRouter {
            fn drop(&mut self) {
                self.shutdown.store(true, Ordering::Release);
                if let Some(worker) = self.worker.take() {
                    let _ = worker.join();
                }
            }
        }

        fn emit_name_acquired(stream: &mut UnixStream, serial: u32, dest: &str, name: &str) {
            let sig = DbusMessage {
                msg_type: DbusMessageType::Signal,
                flags: 0,
                serial,
                path: Some("/org/freedesktop/DBus".to_owned()),
                interface: Some("org.freedesktop.DBus".to_owned()),
                member: Some("NameAcquired".to_owned()),
                error_name: None,
                reply_serial: None,
                destination: Some(dest.to_owned()),
                sender: Some("org.freedesktop.DBus".to_owned()),
                signature: "s".to_owned(),
                body: vec![DbusValue::String(name.to_owned())],
            };
            if let Ok(bytes) = sig.encode() {
                let _ = stream.write_all(&bytes);
            }
        }

        impl TestDbusRouter {
            fn start() -> Self {
                let seq = SOCK_SEQ.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir()
                    .join(format!("forma-atspi-{}-{seq}.sock", std::process::id()));
                let _ = std::fs::remove_file(&path);
                let listener = UnixListener::bind(&path).expect("bind test dbus socket");
                listener.set_nonblocking(true).unwrap();
                let address = format!("unix:path={}", path.display());
                let shutdown = Arc::new(AtomicBool::new(false));
                let worker_shutdown = Arc::clone(&shutdown);

                let worker = thread::spawn(move || {
                    let mut clients: Vec<RouterClient> = Vec::new();
                    let mut owned_names: HashMap<String, String> = HashMap::new();
                    let mut next_client_id: u32 = 1;
                    let mut next_bus_serial: u32 = 1;
                    let mut alloc_serial = || {
                        let s = next_bus_serial;
                        next_bus_serial = next_bus_serial.wrapping_add(1).max(1);
                        s
                    };

                    while !worker_shutdown.load(Ordering::Acquire) {
                        while let Ok((stream, _)) = listener.accept() {
                            let _ = stream.set_nonblocking(true);
                            clients.push(RouterClient {
                                stream,
                                phase: ClientPhase::NeedNul,
                                line_buf: Vec::new(),
                            });
                        }

                        let mut dead = Vec::new();
                        let mut outbound: Vec<(String, Vec<u8>)> = Vec::new();

                        for (idx, client) in clients.iter_mut().enumerate() {
                            loop {
                                match &mut client.phase {
                                    ClientPhase::NeedNul => {
                                        let mut b = [0u8; 1];
                                        match client.stream.read(&mut b) {
                                            Ok(0) => {
                                                dead.push(idx);
                                                break;
                                            }
                                            Ok(_) if b[0] == 0 => {
                                                client.phase = ClientPhase::SaslAuth;
                                            }
                                            Ok(_) => {
                                                dead.push(idx);
                                                break;
                                            }
                                            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                                            Err(_) => {
                                                dead.push(idx);
                                                break;
                                            }
                                        }
                                    }
                                    ClientPhase::SaslAuth
                                    | ClientPhase::SaslData
                                    | ClientPhase::SaslBegin => {
                                        let mut b = [0u8; 1];
                                        match client.stream.read(&mut b) {
                                            Ok(0) => {
                                                dead.push(idx);
                                                break;
                                            }
                                            Ok(_) => {
                                                client.line_buf.push(b[0]);
                                                if b[0] != b'\n' {
                                                    continue;
                                                }
                                                let line =
                                                    String::from_utf8_lossy(&client.line_buf)
                                                        .trim_end_matches(['\r', '\n'])
                                                        .to_owned();
                                                client.line_buf.clear();
                                                match client.phase {
                                                    ClientPhase::SaslAuth => {
                                                        if line.starts_with("AUTH EXTERNAL ") {
                                                            let _ = client.stream.write_all(
                                                                b"OK 0123456789abcdef0123456789abcdef\r\n",
                                                            );
                                                            client.phase = ClientPhase::SaslBegin;
                                                        } else if line == "AUTH EXTERNAL" {
                                                            let _ = client
                                                                .stream
                                                                .write_all(b"DATA\r\n");
                                                            client.phase = ClientPhase::SaslData;
                                                        } else {
                                                            let _ = client.stream.write_all(
                                                                b"REJECTED EXTERNAL\r\n",
                                                            );
                                                        }
                                                    }
                                                    ClientPhase::SaslData => {
                                                        if line.starts_with("DATA") {
                                                            let _ = client.stream.write_all(
                                                                b"OK 0123456789abcdef0123456789abcdef\r\n",
                                                            );
                                                            client.phase = ClientPhase::SaslBegin;
                                                        } else {
                                                            let _ = client.stream.write_all(
                                                                b"REJECTED EXTERNAL\r\n",
                                                            );
                                                        }
                                                    }
                                                    ClientPhase::SaslBegin if line == "BEGIN" => {
                                                        let unique = format!(":1.{next_client_id}");
                                                        next_client_id += 1;
                                                        client.phase = ClientPhase::Active {
                                                            unique_name: unique,
                                                            reader: FrameReader::new(),
                                                        };
                                                    }
                                                    _ => {}
                                                }
                                            }
                                            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                                            Err(_) => {
                                                dead.push(idx);
                                                break;
                                            }
                                        }
                                    }
                                    ClientPhase::Active {
                                        unique_name,
                                        reader,
                                    } => match reader.poll_frame(&mut client.stream) {
                                        Ok(None) => break,
                                        Ok(Some(mut msg)) => {
                                            if msg.destination.as_deref()
                                                == Some("org.freedesktop.DBus")
                                            {
                                                match msg.member.as_deref() {
                                                    Some("Hello") => {
                                                        emit_name_acquired(
                                                            &mut client.stream,
                                                            alloc_serial(),
                                                            unique_name,
                                                            unique_name,
                                                        );
                                                        let mut reply = DbusMessage::method_return(
                                                            alloc_serial(),
                                                            msg.serial,
                                                            Some(unique_name.clone()),
                                                            "s",
                                                            vec![DbusValue::String(
                                                                unique_name.clone(),
                                                            )],
                                                        );
                                                        reply.sender =
                                                            Some("org.freedesktop.DBus".to_owned());
                                                        let _ = client
                                                            .stream
                                                            .write_all(&reply.encode().unwrap());
                                                    }
                                                    Some("RequestName") => {
                                                        if let [
                                                            DbusValue::String(req_name),
                                                            DbusValue::Uint32(_flags),
                                                        ] = msg.body.as_slice()
                                                        {
                                                            let code = match owned_names
                                                                .get(req_name)
                                                            {
                                                                Some(owner)
                                                                    if owner == unique_name =>
                                                                {
                                                                    DBUS_REQUEST_NAME_REPLY_ALREADY_OWNER
                                                                }
                                                                Some(_) => 3, // EXISTS
                                                                None => {
                                                                    owned_names.insert(
                                                                        req_name.clone(),
                                                                        unique_name.clone(),
                                                                    );
                                                                    emit_name_acquired(
                                                                        &mut client.stream,
                                                                        alloc_serial(),
                                                                        unique_name,
                                                                        req_name,
                                                                    );
                                                                    DBUS_REQUEST_NAME_REPLY_PRIMARY_OWNER
                                                                }
                                                            };
                                                            let mut reply =
                                                                DbusMessage::method_return(
                                                                    alloc_serial(),
                                                                    msg.serial,
                                                                    Some(unique_name.clone()),
                                                                    "u",
                                                                    vec![DbusValue::Uint32(code)],
                                                                );
                                                            reply.sender = Some(
                                                                "org.freedesktop.DBus".to_owned(),
                                                            );
                                                            let _ = client.stream.write_all(
                                                                &reply.encode().unwrap(),
                                                            );
                                                        }
                                                    }
                                                    _ => {}
                                                }
                                            } else if let Some(dest) = msg.destination.clone() {
                                                let target =
                                                    owned_names.get(&dest).cloned().unwrap_or(dest);
                                                msg.sender = Some(unique_name.clone());
                                                let encoded = msg.encode().unwrap();
                                                outbound.push((target, encoded));
                                            }
                                        }
                                        Err(_) => {
                                            dead.push(idx);
                                            break;
                                        }
                                    },
                                }
                            }
                        }

                        for (dest, bytes) in outbound {
                            let mut delivered = false;
                            for client in &mut clients {
                                if let ClientPhase::Active { unique_name, .. } = &client.phase
                                    && *unique_name == dest
                                {
                                    let _ = client.stream.write_all(&bytes);
                                    delivered = true;
                                    break;
                                }
                            }
                            let _ = delivered;
                        }

                        for idx in dead.into_iter().rev() {
                            let removed = clients.remove(idx);
                            if let ClientPhase::Active { unique_name, .. } = removed.phase {
                                owned_names.retain(|_, owner| owner != &unique_name);
                            }
                        }

                        thread::sleep(Duration::from_millis(2));
                    }
                });

                Self {
                    _guard: TempSockGuard(path),
                    address,
                    shutdown,
                    worker: Some(worker),
                }
            }
        }

        struct TestRawClient {
            stream: UnixStream,
            reader: FrameReader,
            next_serial: u32,
        }

        impl TestRawClient {
            fn connect(address: &str) -> (Self, String) {
                let path = parse_dbus_unix_path(address).unwrap();
                let mut stream = UnixStream::connect(path).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_millis(100)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_millis(500)))
                    .unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                write_all_until(&mut stream, &[0u8], deadline).unwrap();
                write_all_until(&mut stream, b"AUTH EXTERNAL\r\n", deadline).unwrap();
                let mut buf = [0u8; 1];
                let mut line = Vec::new();
                loop {
                    stream.read_exact(&mut buf).unwrap();
                    line.push(buf[0]);
                    if buf[0] == b'\n' {
                        break;
                    }
                }
                assert!(String::from_utf8_lossy(&line).starts_with("DATA"));
                write_all_until(&mut stream, b"DATA 31303030\r\n", deadline).unwrap();
                line.clear();
                loop {
                    stream.read_exact(&mut buf).unwrap();
                    line.push(buf[0]);
                    if buf[0] == b'\n' {
                        break;
                    }
                }
                assert!(String::from_utf8_lossy(&line).starts_with("OK "));
                write_all_until(&mut stream, b"BEGIN\r\n", deadline).unwrap();

                let mut client = Self {
                    stream,
                    reader: FrameReader::new(),
                    next_serial: 1,
                };
                let reply = client.call(
                    "org.freedesktop.DBus",
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "Hello",
                    "",
                    Vec::new(),
                );
                let unique = match reply.body.as_slice() {
                    [DbusValue::String(s)] => s.clone(),
                    other => panic!("unexpected Hello reply: {other:?}"),
                };
                (client, unique)
            }

            fn call(
                &mut self,
                dest: &str,
                path: &str,
                iface: &str,
                member: &str,
                sig: &str,
                body: Vec<DbusValue>,
            ) -> DbusMessage {
                let serial = self.next_serial;
                self.next_serial += 1;
                let msg = DbusMessage::method_call(
                    serial,
                    Some(dest.to_owned()),
                    path,
                    Some(iface.to_owned()),
                    member,
                    sig,
                    body,
                );
                let bytes = msg.encode().unwrap();
                let deadline = Instant::now() + Duration::from_secs(3);
                write_all_until(&mut self.stream, &bytes, deadline).unwrap();
                loop {
                    assert!(Instant::now() < deadline, "timed out waiting for {member}");
                    if let Some(reply) = self.reader.poll_frame(&mut self.stream).unwrap()
                        && matches!(
                            reply.msg_type,
                            DbusMessageType::MethodReturn | DbusMessageType::Error
                        )
                        && reply.reply_serial == Some(serial)
                    {
                        return reply;
                    }
                }
            }
        }

        #[test]
        fn atspi_dbus_exposes_accessible_and_invokes_action() {
            let router = TestDbusRouter::start();
            let btn = NodeId {
                index: 1,
                generation: 1,
            };
            let v3 = button_v3_update(
                btn,
                "提交",
                AxStates::FOCUSED,
                Rect {
                    x: 10.0,
                    y: 20.0,
                    width: 120.0,
                    height: 40.0,
                },
            );
            let bus_name = "org.formaui.TestAtSpi";
            let bridge = AtSpiDbusBridge::connect_address(
                &router.address,
                AtSpiBridgeConfig::new().with_bus_name(Some(bus_name.to_owned())),
            )
            .expect("live bridge connect must succeed");
            bridge.apply_accesskit(&v3).unwrap();
            assert!(bridge.is_connected());
            assert_eq!(bridge.unique_name().as_deref(), Some(":1.1"));
            assert_eq!(bridge.bus_name().as_deref(), Some(bus_name));

            let (mut client, unique) = TestRawClient::connect(&router.address);
            assert_eq!(unique, ":1.2");

            let intro = client.call(
                bus_name,
                ATSPI_ROOT_PATH,
                IFACE_INTROSPECTABLE,
                "Introspect",
                "",
                Vec::new(),
            );
            let xml = match &intro.body[0] {
                DbusValue::String(s) => s,
                other => panic!("unexpected introspect: {other:?}"),
            };
            assert!(xml.contains(&pack_id(btn).to_string()));

            let children = client.call(
                bus_name,
                ATSPI_ROOT_PATH,
                IFACE_ACCESSIBLE,
                "GetChildren",
                "",
                Vec::new(),
            );
            let btn_path = match &children.body[0] {
                DbusValue::Array { items, .. } => match &items[0] {
                    DbusValue::Struct(fields) => match &fields[1] {
                        DbusValue::ObjectPath(p) => p.clone(),
                        other => panic!("unexpected path: {other:?}"),
                    },
                    other => panic!("unexpected struct: {other:?}"),
                },
                other => panic!("unexpected children: {other:?}"),
            };
            assert_eq!(btn_path, node_object_path(pack_id(btn)));

            let role = client.call(
                bus_name,
                &btn_path,
                IFACE_ACCESSIBLE,
                "GetRole",
                "",
                Vec::new(),
            );
            assert_eq!(role.body, vec![DbusValue::Uint32(43)]);

            let name = client.call(
                bus_name,
                &btn_path,
                IFACE_PROPERTIES,
                "Get",
                "ss",
                vec![
                    DbusValue::String(IFACE_ACCESSIBLE.to_owned()),
                    DbusValue::String("Name".to_owned()),
                ],
            );
            assert_eq!(
                name.body,
                vec![DbusValue::Variant(Box::new(DbusValue::String(
                    "提交".to_owned()
                )))]
            );

            let states = client.call(
                bus_name,
                &btn_path,
                IFACE_ACCESSIBLE,
                "GetState",
                "",
                Vec::new(),
            );
            let low = match &states.body[0] {
                DbusValue::Array { items, .. } => match items[0] {
                    DbusValue::Uint32(v) => v,
                    _ => panic!("unexpected state word"),
                },
                other => panic!("unexpected states: {other:?}"),
            };
            for bit in [
                ATSPI_STATE_ENABLED,
                ATSPI_STATE_FOCUSABLE,
                ATSPI_STATE_FOCUSED,
                ATSPI_STATE_SENSITIVE,
                ATSPI_STATE_SHOWING,
                ATSPI_STATE_VISIBLE,
            ] {
                assert_ne!(low & (1 << bit), 0, "expected state bit {bit}");
            }

            let extents = client.call(
                bus_name,
                &btn_path,
                IFACE_COMPONENT,
                "GetExtents",
                "u",
                vec![DbusValue::Uint32(0)],
            );
            assert_eq!(
                extents.body,
                vec![DbusValue::Struct(vec![
                    DbusValue::Int32(10),
                    DbusValue::Int32(20),
                    DbusValue::Int32(120),
                    DbusValue::Int32(40),
                ])]
            );

            let mut pressed = false;
            let do_ok = client.call(
                bus_name,
                &btn_path,
                IFACE_ACTION,
                "DoAction",
                "i",
                vec![DbusValue::Int32(0)],
            );
            assert_eq!(do_ok.body, vec![DbusValue::Bool(true)]);
            let actions = bridge.take_semantic_actions();
            assert_eq!(actions, vec![(btn, AxAction::Press)]);
            if actions == vec![(btn, AxAction::Press)] {
                pressed = true;
            }
            assert!(pressed);

            let do_bad = client.call(
                bus_name,
                &btn_path,
                IFACE_ACTION,
                "DoAction",
                "i",
                vec![DbusValue::Int32(99)],
            );
            assert_eq!(do_bad.body, vec![DbusValue::Bool(false)]);
            assert!(bridge.take_semantic_actions().is_empty());

            let stale = client.call(
                bus_name,
                &node_object_path(999_999),
                IFACE_ACCESSIBLE,
                "GetRole",
                "",
                Vec::new(),
            );
            assert_eq!(stale.msg_type, DbusMessageType::Error);
            assert_eq!(stale.error_name.as_deref(), Some(ERR_UNKNOWN_OBJECT));

            for bad_name in ["", "nodot", "org..bad", "org.1digit", "org.-dash"] {
                assert!(matches!(
                    AtSpiDbusBridge::connect_address(
                        &router.address,
                        AtSpiBridgeConfig::new().with_bus_name(Some(bad_name.to_owned())),
                    ),
                    Err(FormaError::InvalidOperation { .. })
                ));
            }
        }

        #[test]
        fn atspi_bridge_drop_unblocks_blocked_reader_promptly() {
            let router = TestDbusRouter::start();
            let bridge = AtSpiDbusBridge::connect_address(
                &router.address,
                AtSpiBridgeConfig::new().with_bus_name(Some("org.formaui.TestDrop".to_owned())),
            )
            .expect("connect drop bridge");
            assert!(bridge.is_connected());
            let start = Instant::now();
            drop(bridge);
            assert!(
                start.elapsed() < Duration::from_millis(500),
                "Drop took too long: {:?}",
                start.elapsed()
            );

            // Remote EOF disconnects cleanly.
            let router2 = TestDbusRouter::start();
            let bridge2 = AtSpiDbusBridge::connect_address(
                &router2.address,
                AtSpiBridgeConfig::new().with_bus_name(Some("org.formaui.TestEof".to_owned())),
            )
            .expect("connect eof bridge");
            assert!(bridge2.is_connected());
            drop(router2);
            let deadline = Instant::now() + Duration::from_secs(2);
            while bridge2.is_connected() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            assert!(!bridge2.is_connected());
        }

        #[test]
        fn wayland_surface_atspi_wiring_applies_tree_and_drains_actions() {
            let router = TestDbusRouter::start();
            let btn = NodeId {
                index: 5,
                generation: 3,
            };
            let v3 = button_v3_update(
                btn,
                "确认",
                AxStates::FOCUSED,
                Rect {
                    x: 4.0,
                    y: 8.0,
                    width: 80.0,
                    height: 32.0,
                },
            );
            let mut surface = crate::linux::WaylandWindowSurface::new();
            // Pre-connect apply_accesskit must be preserved once the bridge connects.
            surface.apply_accesskit(&v3).unwrap();
            surface.connect_atspi_with(&router.address).unwrap();
            assert!(surface.is_atspi_connected());

            let (mut client, _) = TestRawClient::connect(&router.address);
            let reply = client.call(
                DEFAULT_ATSPI_BUS_NAME,
                &node_object_path(pack_id(btn)),
                IFACE_ACTION,
                "DoAction",
                "i",
                vec![DbusValue::Int32(0)],
            );
            assert_eq!(reply.body, vec![DbusValue::Bool(true)]);
            assert_eq!(
                surface.take_semantic_actions(),
                vec![(btn, AxAction::Press)]
            );
        }
    }
}
