//! X11 `Xdnd` v5 file-drop state machine and safe `text/uri-list` decoder.

use forma_kernel::FormaError;
use forma_runtime::WindowId;

use super::X11DropEvent;
use super::clipboard::read_property_bounded;
use super::wire::{ATOM_ATOM, ATOM_NONE, EV_CLIENT_MESSAGE, X11Connection};

const XDND_VERSION: u32 = 5;
const MAX_URI_LIST_ENTRIES: usize = 512;

/// Cached atoms for `Xdnd` v5 negotiation.
#[derive(Clone, Copy, Debug)]
pub(crate) struct XdndAtoms {
    pub(crate) aware: u32,
    pub(crate) enter: u32,
    pub(crate) position: u32,
    pub(crate) status: u32,
    pub(crate) leave: u32,
    pub(crate) drop_atom: u32,
    pub(crate) finished: u32,
    pub(crate) selection: u32,
    pub(crate) type_list: u32,
    pub(crate) uri_list: u32,
    pub(crate) property: u32,
    pub(crate) action_copy: u32,
    pub(crate) incr: u32,
}

impl XdndAtoms {
    pub(crate) fn intern(conn: &mut X11Connection, incr: u32) -> Result<Self, FormaError> {
        Ok(Self {
            aware: conn.intern_atom("XdndAware")?,
            enter: conn.intern_atom("XdndEnter")?,
            position: conn.intern_atom("XdndPosition")?,
            status: conn.intern_atom("XdndStatus")?,
            leave: conn.intern_atom("XdndLeave")?,
            drop_atom: conn.intern_atom("XdndDrop")?,
            finished: conn.intern_atom("XdndFinished")?,
            selection: conn.intern_atom("XdndSelection")?,
            type_list: conn.intern_atom("XdndTypeList")?,
            uri_list: conn.intern_atom("text/uri-list")?,
            property: conn.intern_atom("FORMA_XDND")?,
            action_copy: conn.intern_atom("XdndActionCopy")?,
            incr,
        })
    }
}

/// Per-connection `Xdnd` v5 drag state.
#[derive(Clone, Debug, Default)]
pub(crate) struct XdndState {
    source_window: Option<u32>,
    target_window: Option<u32>,
    supports_uri_list: bool,
    pending_drop: Option<(u32, u32)>, // (target_wid, source_wid)
}

impl XdndState {
    pub(crate) const fn new() -> Self {
        Self {
            source_window: None,
            target_window: None,
            supports_uri_list: false,
            pending_drop: None,
        }
    }

    pub(crate) fn advertise_aware(
        &self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        wid: u32,
    ) -> Result<(), FormaError> {
        conn.change_property(wid, atoms.aware, ATOM_ATOM, 32, &XDND_VERSION.to_le_bytes())
    }

    pub(crate) fn handle_client_message(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        pkt: &[u8; 32],
    ) {
        let target_wid = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
        let msg_type = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
        let d0 = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
        let d1 = u32::from_le_bytes([pkt[16], pkt[17], pkt[18], pkt[19]]);
        let d2 = u32::from_le_bytes([pkt[20], pkt[21], pkt[22], pkt[23]]);
        let d3 = u32::from_le_bytes([pkt[24], pkt[25], pkt[26], pkt[27]]);
        let d4 = u32::from_le_bytes([pkt[28], pkt[29], pkt[30], pkt[31]]);

        if msg_type == atoms.enter {
            self.source_window = Some(d0);
            self.target_window = Some(target_wid);
            self.supports_uri_list = if (d1 & 1) != 0 {
                conn.get_property(false, d0, atoms.type_list, ATOM_ATOM, 0, 64)
                    .ok()
                    .is_some_and(|rep| {
                        rep.value
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .any(|b| u32::from_le_bytes(*b) == atoms.uri_list)
                    })
            } else {
                [d2, d3, d4].contains(&atoms.uri_list)
            };
        } else if msg_type == atoms.position {
            let source = d0;
            let accept = self.supports_uri_list && self.source_window == Some(source);
            let mut ev = [0u8; 32];
            ev[0] = EV_CLIENT_MESSAGE;
            ev[1] = 32;
            ev[4..8].copy_from_slice(&source.to_le_bytes());
            ev[8..12].copy_from_slice(&atoms.status.to_le_bytes());
            ev[12..16].copy_from_slice(&target_wid.to_le_bytes());
            let flags = u32::from(accept);
            ev[16..20].copy_from_slice(&flags.to_le_bytes());
            if accept {
                ev[28..32].copy_from_slice(&atoms.action_copy.to_le_bytes());
            }
            let _ = conn.send_event(source, 0, &ev);
        } else if msg_type == atoms.leave {
            self.source_window = None;
            self.target_window = None;
            self.supports_uri_list = false;
            self.pending_drop = None;
        } else if msg_type == atoms.drop_atom {
            let source = d0;
            if self.supports_uri_list {
                self.pending_drop = Some((target_wid, source));
                let _ = conn.convert_selection(
                    target_wid,
                    atoms.selection,
                    atoms.uri_list,
                    atoms.property,
                    d2,
                );
            } else {
                self.send_finished(conn, atoms, source, target_wid, false);
            }
        }
    }

    pub(crate) fn handle_selection_notify(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        pkt: &[u8; 32],
        window_lookup: impl FnOnce(u32) -> Option<WindowId>,
    ) -> Option<X11DropEvent> {
        let requestor = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
        let selection = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
        let property = u32::from_le_bytes([pkt[20], pkt[21], pkt[22], pkt[23]]);
        if selection != atoms.selection {
            return None;
        }
        let (target_wid, source_wid) = self.pending_drop.take()?;
        let mut accepted = false;
        let mut paths = Vec::new();
        if property != ATOM_NONE
            && requestor == target_wid
            && let Ok(bytes) = read_property_bounded(conn, target_wid, property, atoms.incr)
        {
            paths = parse_uri_list(&bytes);
            accepted = !paths.is_empty();
        }
        self.send_finished(conn, atoms, source_wid, target_wid, accepted);
        self.source_window = None;
        self.target_window = None;
        self.supports_uri_list = false;
        if accepted {
            let id = window_lookup(target_wid)?;
            return Some(X11DropEvent { window: id, paths });
        }
        None
    }

    fn send_finished(
        &self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        source: u32,
        target_wid: u32,
        accepted: bool,
    ) {
        let mut ev = [0u8; 32];
        ev[0] = EV_CLIENT_MESSAGE;
        ev[1] = 32;
        ev[4..8].copy_from_slice(&source.to_le_bytes());
        ev[8..12].copy_from_slice(&atoms.finished.to_le_bytes());
        ev[12..16].copy_from_slice(&target_wid.to_le_bytes());
        ev[16..20].copy_from_slice(&u32::from(accepted).to_le_bytes());
        if accepted {
            ev[20..24].copy_from_slice(&atoms.action_copy.to_le_bytes());
        }
        let _ = conn.send_event(source, 0, &ev);
    }
}

/// Decodes a bounded `text/uri-list` payload, stripping comments and percent-decoding `file://` URIs.
pub(crate) fn parse_uri_list(data: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(data);
    let mut out = Vec::new();
    for raw_line in text.split('\n') {
        if out.len() >= MAX_URI_LIST_ENTRIES {
            break;
        }
        let line = raw_line.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let entry = if let Some(path) = line.strip_prefix("file://") {
            let local = path.strip_prefix("localhost").unwrap_or(path);
            percent_decode_utf8(local).unwrap_or_else(|| local.to_owned())
        } else {
            line.to_owned()
        };
        out.push(entry);
    }
    out
}

fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
