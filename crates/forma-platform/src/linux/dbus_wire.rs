//! Shared pure-Rust D-Bus 1.0 binary wire codec and `SASL EXTERNAL` Unix socket transport
//! (`SPEC-V4-02-R4`, `SPEC-V4-04-R5`).
//!
//! Extracted from `atspi_dbus.rs` (`ADR-017`) so AT-SPI2 and XDG Desktop Portal share one
//! audited, zero-`unsafe`, zero-`libc` wire implementation with parameterized error extension tags.

use forma_kernel::FormaError;
use forma_runtime::capability_denied;

/// D-Bus 1.0 major protocol version byte.
pub const DBUS_PROTOCOL_VERSION: u8 = 1;
/// Hard cap on a single D-Bus message frame (16 MiB, below the 128 MiB spec max).
pub const MAX_DBUS_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
/// Hard cap on the serialized header fields array (`a(yv)`).
pub const MAX_DBUS_HEADER_BYTES: usize = 64 * 1024;
/// Hard cap on container nesting depth (`STRUCT` / `ARRAY` / `VARIANT` / `DICT_ENTRY`).
pub const MAX_DBUS_DEPTH: usize = 32;
/// D-Bus message header flag: caller does not expect a reply.
pub const DBUS_FLAG_NO_REPLY_EXPECTED: u8 = 0x01;

const DBUS_MAX_SIGNATURE_BYTES: usize = 255;
#[cfg(any(
    all(
        unix,
        not(target_env = "ohos"),
        any(
            feature = "linux-atspi",
            all(target_os = "linux", feature = "linux-portal")
        )
    ),
    test
))]
const DBUS_MAX_BUS_NAME_BYTES: usize = 255;

pub(super) fn invalid_op(reason: impl Into<String>) -> FormaError {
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

    /// Constructs a `SIGNAL` message (`destination = None`, `reply_serial = None`).
    #[must_use]
    pub fn signal(
        serial: u32,
        path: impl Into<String>,
        interface: impl Into<String>,
        member: impl Into<String>,
        signature: impl Into<String>,
        body: Vec<DbusValue>,
    ) -> Self {
        Self {
            msg_type: DbusMessageType::Signal,
            flags: 0,
            serial,
            path: Some(path.into()),
            interface: Some(interface.into()),
            member: Some(member.into()),
            error_name: None,
            reply_serial: None,
            destination: None,
            sender: None,
            signature: signature.into(),
            body,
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

pub(crate) fn is_valid_object_path(path: &str) -> bool {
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

#[cfg(any(
    all(
        unix,
        not(target_env = "ohos"),
        any(
            feature = "linux-atspi",
            all(target_os = "linux", feature = "linux-portal")
        )
    ),
    test
))]
pub(crate) fn is_valid_bus_name(name: &str) -> bool {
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

/// Validates either a well-known D-Bus bus name or a unique connection name (`:1.42`).
#[cfg(all(unix, not(target_env = "ohos"), feature = "linux-atspi"))]
pub(crate) fn is_valid_peer_bus_name(name: &str) -> bool {
    if is_valid_bus_name(name) {
        return true;
    }
    if name.len() > DBUS_MAX_BUS_NAME_BYTES {
        return false;
    }
    let Some(rest) = name.strip_prefix(':') else {
        return false;
    };
    if !rest.contains('.') {
        return false;
    }
    rest.split('.').all(|seg| {
        !seg.is_empty()
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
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
pub(crate) fn parse_dbus_unix_path_for(
    address: &str,
    ext: &'static str,
) -> Result<String, FormaError> {
    if address.is_empty() {
        return Err(capability_denied(ext, "empty D-Bus address"));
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
    Err(capability_denied(ext, last_reason))
}

pub(super) fn percent_decode_dbus(input: &str) -> Result<String, String> {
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

pub(super) const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(any(
    all(unix, not(target_env = "ohos"), feature = "linux-atspi"),
    all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ),
    test,
))]
pub(super) fn encode_hex_ascii(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0x0F)]));
    }
    out
}

#[cfg(any(
    all(
        target_os = "linux",
        not(target_env = "ohos"),
        any(feature = "linux-atspi", feature = "linux-portal")
    ),
    test,
))]
pub(super) fn parse_uid_from_proc_status(contents: &str) -> Option<String> {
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

#[cfg(any(
    all(unix, not(target_env = "ohos"), feature = "linux-atspi"),
    all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ),
    test,
))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SaslReply {
    Ok(String),
    Data(String),
    Rejected(String),
    Error(String),
    Unexpected(String),
}

#[cfg(any(
    all(unix, not(target_env = "ohos"), feature = "linux-atspi"),
    all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ),
    test,
))]
pub(super) fn parse_sasl_line(line: &str) -> SaslReply {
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

#[cfg(any(
    all(unix, not(target_env = "ohos"), feature = "linux-atspi"),
    all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ),
))]
pub(in crate::linux) mod transport {
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    use forma_kernel::FormaError;
    use forma_runtime::capability_denied;

    use super::{DbusMessage, DbusMessageType, SaslReply, encode_hex_ascii, parse_sasl_line};

    pub(in crate::linux) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
    pub(in crate::linux) const HANDSHAKE_IO_TIMEOUT: Duration = Duration::from_millis(500);
    #[cfg_attr(not(feature = "linux-atspi"), allow(dead_code))]
    pub(in crate::linux) const WORKER_READ_TIMEOUT: Duration = Duration::from_millis(50);
    #[cfg_attr(not(feature = "linux-atspi"), allow(dead_code))]
    pub(in crate::linux) const WORKER_WRITE_TIMEOUT: Duration = Duration::from_millis(500);
    const MAX_SASL_LINE_BYTES: usize = 4096;
    const MAX_SASL_ROUNDS: usize = 8;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(in crate::linux) enum ReadOutcome {
        Disconnected,
        ProtocolError,
    }

    pub(in crate::linux) struct FrameReader {
        header: [u8; 16],
        header_filled: usize,
        frame: Vec<u8>,
        frame_filled: usize,
        expected_len: usize,
    }

    impl FrameReader {
        pub(in crate::linux) fn new() -> Self {
            Self {
                header: [0u8; 16],
                header_filled: 0,
                frame: Vec::new(),
                frame_filled: 0,
                expected_len: 0,
            }
        }

        pub(in crate::linux) fn poll_frame(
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

    fn clamp_timeout(
        stream: &UnixStream,
        deadline: Instant,
        max_io: Duration,
        is_write: bool,
        ext: &'static str,
    ) -> Result<(), FormaError> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(capability_denied(ext, "D-Bus deadline expired"));
        }
        // Floor at 1us so Linux SO_{RCV,SND}TIMEO never receives {0, 0} (infinite block).
        let timeout = remaining.min(max_io).max(Duration::from_micros(1));
        if is_write {
            stream
                .set_write_timeout(Some(timeout))
                .map_err(|e| capability_denied(ext, format!("set_write_timeout failed: {e}")))
        } else {
            stream
                .set_read_timeout(Some(timeout))
                .map_err(|e| capability_denied(ext, format!("set_read_timeout failed: {e}")))
        }
    }

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    pub(in crate::linux) fn clamp_socket_timeouts(
        stream: &UnixStream,
        deadline: Instant,
        max_io: Duration,
        ext: &'static str,
    ) -> Result<(), FormaError> {
        clamp_timeout(stream, deadline, max_io, false, ext)?;
        clamp_timeout(stream, deadline, max_io, true, ext)
    }

    pub(in crate::linux) fn write_all_until(
        stream: &mut UnixStream,
        mut data: &[u8],
        deadline: Instant,
        ext: &'static str,
    ) -> Result<(), FormaError> {
        clamp_timeout(stream, deadline, HANDSHAKE_IO_TIMEOUT, true, ext)?;
        while !data.is_empty() {
            match stream.write(data) {
                Ok(0) => {
                    return Err(capability_denied(ext, "D-Bus socket closed during write"));
                }
                Ok(n) => data = &data[n..],
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if Instant::now() >= deadline {
                        return Err(capability_denied(ext, "D-Bus write timed out"));
                    }
                    clamp_timeout(stream, deadline, HANDSHAKE_IO_TIMEOUT, true, ext)?;
                }
                Err(e) => {
                    return Err(capability_denied(ext, format!("D-Bus write failed: {e}")));
                }
            }
        }
        Ok(())
    }

    fn read_sasl_line(
        stream: &mut UnixStream,
        deadline: Instant,
        ext: &'static str,
    ) -> Result<String, FormaError> {
        clamp_timeout(stream, deadline, HANDSHAKE_IO_TIMEOUT, false, ext)?;
        let mut line = Vec::with_capacity(64);
        // Read strictly one byte at a time so pipelined binary frame bytes after OK\r\n are never buffered away.
        let mut byte = [0u8; 1];
        loop {
            match stream.read(&mut byte) {
                Ok(0) => {
                    return Err(capability_denied(ext, "D-Bus EOF during SASL handshake"));
                }
                Ok(_) => {
                    let b = byte[0];
                    line.push(b);
                    if b == b'\n' {
                        return String::from_utf8(line).map_err(|_| {
                            capability_denied(ext, "non-UTF-8 line in D-Bus SASL handshake")
                        });
                    }
                    if line.len() > MAX_SASL_LINE_BYTES {
                        return Err(capability_denied(
                            ext,
                            "D-Bus SASL line exceeded 4096 bytes",
                        ));
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if Instant::now() >= deadline {
                        return Err(capability_denied(ext, "D-Bus SASL handshake timed out"));
                    }
                    clamp_timeout(stream, deadline, HANDSHAKE_IO_TIMEOUT, false, ext)?;
                }
                Err(e) => {
                    return Err(capability_denied(
                        ext,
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

    pub(in crate::linux) fn sasl_external_handshake(
        stream: &mut UnixStream,
        deadline: Instant,
        ext: &'static str,
    ) -> Result<(), FormaError> {
        write_all_until(stream, &[0u8], deadline, ext)?;
        let uid_hex = resolve_auth_uid_hex();
        let initial_cmd = match uid_hex.as_deref() {
            Some(hex) => format!("AUTH EXTERNAL {hex}\r\n"),
            None => "AUTH EXTERNAL\r\n".to_owned(),
        };
        write_all_until(stream, initial_cmd.as_bytes(), deadline, ext)?;

        for _ in 0..MAX_SASL_ROUNDS {
            let line = read_sasl_line(stream, deadline, ext)?;
            match parse_sasl_line(&line) {
                SaslReply::Data(_) => {
                    let reply = match uid_hex.as_deref() {
                        Some(hex) => format!("DATA {hex}\r\n"),
                        None => "DATA\r\n".to_owned(),
                    };
                    write_all_until(stream, reply.as_bytes(), deadline, ext)?;
                }
                SaslReply::Ok(_) => {
                    write_all_until(stream, b"BEGIN\r\n", deadline, ext)?;
                    return Ok(());
                }
                SaslReply::Rejected(detail) => {
                    return Err(capability_denied(
                        ext,
                        format!("D-Bus SASL EXTERNAL rejected: {detail}"),
                    ));
                }
                SaslReply::Error(detail) => {
                    return Err(capability_denied(
                        ext,
                        format!("D-Bus SASL error: {detail}"),
                    ));
                }
                SaslReply::Unexpected(raw) => {
                    return Err(capability_denied(
                        ext,
                        format!("unexpected D-Bus SASL response: {raw}"),
                    ));
                }
            }
        }
        Err(capability_denied(
            ext,
            "D-Bus SASL handshake exceeded max rounds",
        ))
    }

    pub(in crate::linux) fn read_reply_for_serial(
        reader: &mut FrameReader,
        stream: &mut UnixStream,
        expected_serial: u32,
        deadline: Instant,
        ext: &'static str,
    ) -> Result<DbusMessage, FormaError> {
        read_reply_for_serial_with_dispatch(reader, stream, expected_serial, deadline, ext, |_| {
            None
        })
    }

    pub(in crate::linux) fn read_reply_for_serial_with_dispatch(
        reader: &mut FrameReader,
        stream: &mut UnixStream,
        expected_serial: u32,
        deadline: Instant,
        ext: &'static str,
        mut on_call: impl FnMut(&DbusMessage) -> Option<DbusMessage>,
    ) -> Result<DbusMessage, FormaError> {
        clamp_timeout(stream, deadline, HANDSHAKE_IO_TIMEOUT, false, ext)?;
        loop {
            if Instant::now() >= deadline {
                return Err(capability_denied(
                    ext,
                    "timed out waiting for D-Bus registration reply",
                ));
            }
            match reader.poll_frame(stream) {
                Ok(None) => {
                    clamp_timeout(stream, deadline, HANDSHAKE_IO_TIMEOUT, false, ext)?;
                }
                Ok(Some(msg)) => {
                    if matches!(
                        msg.msg_type,
                        DbusMessageType::MethodReturn | DbusMessageType::Error
                    ) && msg.reply_serial == Some(expected_serial)
                    {
                        return Ok(msg);
                    }
                    if msg.msg_type == DbusMessageType::MethodCall
                        && let Some(reply_msg) = on_call(&msg)
                    {
                        let encoded = reply_msg.encode()?;
                        write_all_until(stream, &encoded, deadline, ext)?;
                        clamp_timeout(stream, deadline, HANDSHAKE_IO_TIMEOUT, false, ext)?;
                    }
                    // Skip intervening SIGNAL frames (e.g. NameAcquired) and unrelated replies.
                }
                Err(ReadOutcome::Disconnected) => {
                    return Err(capability_denied(
                        ext,
                        "D-Bus socket disconnected during registration",
                    ));
                }
                Err(ReadOutcome::ProtocolError) => {
                    return Err(capability_denied(
                        ext,
                        "D-Bus wire protocol error during registration",
                    ));
                }
            }
        }
    }

    #[cfg_attr(
        not(any(
            feature = "linux-atspi",
            all(
                target_os = "linux",
                not(target_env = "ohos"),
                feature = "linux-portal"
            )
        )),
        allow(dead_code)
    )]
    pub(in crate::linux) fn write_frame_worker(stream: &mut UnixStream, bytes: &[u8]) -> bool {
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
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn dbus_signal_roundtrip_encodes_and_decodes() {
        let msg = DbusMessage::signal(
            7,
            "/MenuBar",
            "com.canonical.dbusmenu",
            "LayoutUpdated",
            "ui",
            vec![DbusValue::Uint32(3), DbusValue::Int32(0)],
        );
        let bytes = msg.encode().unwrap();
        let decoded = DbusMessage::decode(&bytes).unwrap();
        assert_eq!(decoded.msg_type, DbusMessageType::Signal);
        assert_eq!(decoded.serial, 7);
        assert_eq!(decoded.path.as_deref(), Some("/MenuBar"));
        assert_eq!(decoded.interface.as_deref(), Some("com.canonical.dbusmenu"));
        assert_eq!(decoded.member.as_deref(), Some("LayoutUpdated"));
        assert_eq!(decoded.reply_serial, None);
        assert_eq!(decoded.destination, None);
        assert_eq!(decoded.signature, "ui");
        assert_eq!(
            decoded.body,
            vec![DbusValue::Uint32(3), DbusValue::Int32(0)]
        );
    }
}
