//! X11 `Xdnd` v5 drag-and-drop state machine reusing shared `clipboard_codec` helpers.

use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

use forma_kernel::{
    ClipboardPayload, DragDropEvent, FormaError, MAX_CLIPBOARD_BYTES,
    MAX_CLIPBOARD_HTML_WIRE_BYTES, MAX_CLIPBOARD_IMAGE_WIRE_BYTES,
};
use forma_runtime::WindowId;

use crate::common::clipboard_codec::{
    decode_bmp_rgba32, decode_png_rgba, parse_uri_list_paths, parse_uri_list_uris,
};

use super::X11DropEvent;
use super::clipboard::read_property_bounded;
use super::wire::{ATOM_ATOM, ATOM_NONE, EV_CLIENT_MESSAGE, X11Connection};

const XDND_VERSION: u32 = 5;
const DROP_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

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
    pub(crate) utf8_string: u32,
    pub(crate) text_html: u32,
    pub(crate) image_png: u32,
    pub(crate) image_bmp: u32,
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
            utf8_string: conn.intern_atom("UTF8_STRING")?,
            text_html: conn.intern_atom("text/html")?,
            image_png: conn.intern_atom("image/png")?,
            image_bmp: conn.intern_atom("image/bmp")?,
            property: conn.intern_atom("FORMA_XDND")?,
            action_copy: conn.intern_atom("XdndActionCopy")?,
            incr,
        })
    }

    fn atom_to_mime(self, atom: u32) -> Option<&'static str> {
        if atom == self.uri_list {
            Some("text/uri-list")
        } else if atom == self.utf8_string {
            Some("text/plain;charset=utf-8")
        } else if atom == self.text_html {
            Some("text/html")
        } else if cfg!(feature = "clipboard-png") && atom == self.image_png {
            Some("image/png")
        } else if atom == self.image_bmp {
            Some("image/bmp")
        } else {
            None
        }
    }

    fn max_wire_for_target(self, target: u32) -> usize {
        if target == self.text_html {
            MAX_CLIPBOARD_HTML_WIRE_BYTES
        } else if target == self.image_png || target == self.image_bmp {
            MAX_CLIPBOARD_IMAGE_WIRE_BYTES
        } else {
            MAX_CLIPBOARD_BYTES
        }
    }
}

/// Per-connection `Xdnd` v5 drag state.
#[derive(Clone, Debug, Default)]
pub(crate) struct XdndState {
    source_window: Option<u32>,
    target_window: Option<u32>,
    offered_targets: Vec<u32>,
    pending_drop: Option<(u32, u32)>, // (target_wid, source_wid)
    pending_targets: VecDeque<u32>,
    pending_payload: ClipboardPayload,
    pending_legacy_paths: Vec<String>,
    pending_deadline: Option<Instant>,
    pending_time: u32,
    last_pos: (f32, f32),
    window_origins: BTreeMap<u32, (i16, i16)>,
    finished_sent: bool,
}

impl XdndState {
    pub(crate) const fn new() -> Self {
        Self {
            source_window: None,
            target_window: None,
            offered_targets: Vec::new(),
            pending_drop: None,
            pending_targets: VecDeque::new(),
            pending_payload: ClipboardPayload {
                plain_text: None,
                html: None,
                image_rgba: None,
                file_uris: Vec::new(),
            },
            pending_legacy_paths: Vec::new(),
            pending_deadline: None,
            pending_time: 0,
            last_pos: (0.0, 0.0),
            window_origins: BTreeMap::new(),
            finished_sent: false,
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

    /// Updates cached window root origin strictly from ICCCM synthetic `ConfigureNotify`
    /// (`send_event` bit `pkt[0] & 0x80 != 0`). Non-synthetic child-relative offsets are ignored.
    pub(crate) fn on_configure_notify(&mut self, pkt: &[u8; 32]) {
        if (pkt[0] & 0x80) == 0 {
            return;
        }
        let wid = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
        let x = i16::from_le_bytes([pkt[16], pkt[17]]);
        let y = i16::from_le_bytes([pkt[18], pkt[19]]);
        self.window_origins.insert(wid, (x, y));
    }

    pub(crate) fn remove_window(&mut self, wid: u32) {
        self.window_origins.remove(&wid);
    }

    pub(crate) fn handle_client_message(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        pkt: &[u8; 32],
    ) -> Option<(u32, DragDropEvent)> {
        let target_wid = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
        let msg_type = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
        let d0 = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
        let d1 = u32::from_le_bytes([pkt[16], pkt[17], pkt[18], pkt[19]]);
        let d2 = u32::from_le_bytes([pkt[20], pkt[21], pkt[22], pkt[23]]);
        let d3 = u32::from_le_bytes([pkt[24], pkt[25], pkt[26], pkt[27]]);
        let d4 = u32::from_le_bytes([pkt[28], pkt[29], pkt[30], pkt[31]]);

        if msg_type == atoms.enter {
            self.clear_session();
            self.source_window = Some(d0);
            self.target_window = Some(target_wid);
            self.offered_targets = if (d1 & 1) != 0 {
                conn.get_property(false, d0, atoms.type_list, ATOM_ATOM, 0, 64)
                    .ok()
                    .map(|rep| {
                        rep.value
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|b| u32::from_le_bytes(*b))
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                [d2, d3, d4].into_iter().filter(|&a| a != 0).collect()
            };
            let mimes: Vec<String> = self
                .offered_targets
                .iter()
                .filter_map(|&a| atoms.atom_to_mime(a).map(str::to_owned))
                .collect();
            return Some((target_wid, DragDropEvent::Enter(mimes, 0.0, 0.0)));
        } else if msg_type == atoms.position {
            let source = d0;
            let accept = self.has_supported_target(atoms) && self.source_window == Some(source);
            let root_x = (d2 >> 16) as i16;
            let root_y = (d2 & 0xFFFF) as i16;
            let (ox, oy) = self
                .window_origins
                .get(&target_wid)
                .copied()
                .unwrap_or((0, 0));
            let lx = f32::from(root_x.saturating_sub(ox));
            let ly = f32::from(root_y.saturating_sub(oy));
            self.last_pos = (lx, ly);

            let mut ev = [0u8; 32];
            ev[0] = EV_CLIENT_MESSAGE;
            ev[1] = 32;
            ev[4..8].copy_from_slice(&source.to_le_bytes());
            ev[8..12].copy_from_slice(&atoms.status.to_le_bytes());
            ev[12..16].copy_from_slice(&target_wid.to_le_bytes());
            ev[16..20].copy_from_slice(&u32::from(accept).to_le_bytes());
            if accept {
                ev[28..32].copy_from_slice(&atoms.action_copy.to_le_bytes());
            }
            let _ = conn.send_event(source, 0, &ev);
            return Some((target_wid, DragDropEvent::Over(lx, ly)));
        } else if msg_type == atoms.leave {
            let leave_wid = self.target_window.unwrap_or(target_wid);
            self.clear_session();
            return Some((leave_wid, DragDropEvent::Leave));
        } else if msg_type == atoms.drop_atom {
            let source = d0;
            self.pending_time = d2;
            self.pending_targets.clear();
            self.pending_payload = ClipboardPayload::default();
            self.pending_legacy_paths.clear();
            self.finished_sent = false;
            // Always request `text/uri-list` first so existing X11DropEvent ordering stays exact.
            let ordered: &[u32] = if cfg!(feature = "clipboard-png") {
                &[
                    atoms.uri_list,
                    atoms.utf8_string,
                    atoms.text_html,
                    atoms.image_png,
                    atoms.image_bmp,
                ]
            } else {
                &[
                    atoms.uri_list,
                    atoms.utf8_string,
                    atoms.text_html,
                    atoms.image_bmp,
                ]
            };
            for &cand in ordered {
                if self.offered_targets.contains(&cand) && !self.pending_targets.contains(&cand) {
                    self.pending_targets.push_back(cand);
                }
            }
            if let Some(first_target) = self.pending_targets.pop_front() {
                self.pending_drop = Some((target_wid, source));
                self.pending_deadline = Some(Instant::now() + DROP_REPLY_TIMEOUT);
                let _ = conn.convert_selection(
                    target_wid,
                    atoms.selection,
                    first_target,
                    atoms.property,
                    d2,
                );
            } else {
                self.send_finished_once(conn, atoms, source, target_wid, false);
                self.clear_session();
                return Some((target_wid, DragDropEvent::Leave));
            }
        }
        None
    }

    pub(crate) fn handle_selection_notify(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        pkt: &[u8; 32],
        window_lookup: impl FnOnce(u32) -> Option<WindowId>,
    ) -> (Option<X11DropEvent>, Option<(u32, DragDropEvent)>) {
        let requestor = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
        let selection = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
        let target = u32::from_le_bytes([pkt[16], pkt[17], pkt[18], pkt[19]]);
        let property = u32::from_le_bytes([pkt[20], pkt[21], pkt[22], pkt[23]]);
        if selection != atoms.selection {
            return (None, None);
        }
        let Some((target_wid, source_wid)) = self.pending_drop else {
            return (None, None);
        };
        if requestor != target_wid {
            return (None, None);
        }
        if property != ATOM_NONE {
            let max_wire = atoms.max_wire_for_target(target);
            // Skip failing optional targets (including ATOM_NONE / INCR) instead of aborting drop.
            if let Ok(bytes) =
                read_property_bounded(conn, target_wid, property, atoms.incr, max_wire)
                && !bytes.is_empty()
            {
                if target == atoms.uri_list {
                    if let Ok(uris) = parse_uri_list_uris(&bytes) {
                        self.pending_payload.file_uris = uris;
                    }
                    self.pending_legacy_paths = parse_uri_list_paths(&bytes);
                } else if target == atoms.utf8_string {
                    if let Ok(text) = String::from_utf8(bytes)
                        && text.len() <= MAX_CLIPBOARD_BYTES
                    {
                        self.pending_payload.plain_text = Some(text);
                    }
                } else if target == atoms.text_html {
                    if let Ok(html) = String::from_utf8(bytes)
                        && html.len() <= MAX_CLIPBOARD_BYTES
                    {
                        self.pending_payload.html = Some(html);
                    }
                } else if target == atoms.image_png {
                    if let Ok(img) = decode_png_rgba(&bytes) {
                        self.pending_payload.image_rgba = Some(img);
                    }
                } else if target == atoms.image_bmp
                    && self.pending_payload.image_rgba.is_none()
                    && let Ok(img) = decode_bmp_rgba32(&bytes)
                {
                    self.pending_payload.image_rgba = Some(img);
                }
            }
        }
        if let Some(next_target) = self.pending_targets.pop_front() {
            let _ = conn.convert_selection(
                target_wid,
                atoms.selection,
                next_target,
                atoms.property,
                self.pending_time,
            );
            return (None, None);
        }
        self.finalize_drop(conn, atoms, target_wid, source_wid, window_lookup)
    }

    pub(crate) fn poll_timeout(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        window_lookup: impl FnOnce(u32) -> Option<WindowId>,
    ) -> (Option<X11DropEvent>, Option<(u32, DragDropEvent)>) {
        let Some(deadline) = self.pending_deadline else {
            return (None, None);
        };
        if Instant::now() < deadline {
            return (None, None);
        }
        let Some((target_wid, source_wid)) = self.pending_drop else {
            self.pending_deadline = None;
            return (None, None);
        };
        self.finalize_drop(conn, atoms, target_wid, source_wid, window_lookup)
    }

    fn finalize_drop(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        target_wid: u32,
        source_wid: u32,
        window_lookup: impl FnOnce(u32) -> Option<WindowId>,
    ) -> (Option<X11DropEvent>, Option<(u32, DragDropEvent)>) {
        let payload = core::mem::take(&mut self.pending_payload);
        let paths = core::mem::take(&mut self.pending_legacy_paths);
        let (x, y) = self.last_pos;
        let accepted = !payload.is_empty() && payload.validate().is_ok();
        self.send_finished_once(conn, atoms, source_wid, target_wid, accepted);
        self.clear_session();
        let unified = if accepted {
            Some((target_wid, DragDropEvent::Drop(payload, x, y)))
        } else {
            Some((target_wid, DragDropEvent::Leave))
        };
        let legacy = if !paths.is_empty() {
            window_lookup(target_wid).map(|window| X11DropEvent { window, paths })
        } else {
            None
        };
        (legacy, unified)
    }

    fn has_supported_target(&self, atoms: XdndAtoms) -> bool {
        self.offered_targets
            .iter()
            .any(|&a| atoms.atom_to_mime(a).is_some())
    }

    fn clear_session(&mut self) {
        self.source_window = None;
        self.target_window = None;
        self.offered_targets.clear();
        self.pending_drop = None;
        self.pending_targets.clear();
        self.pending_payload = ClipboardPayload::default();
        self.pending_legacy_paths.clear();
        self.pending_deadline = None;
    }

    fn send_finished_once(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        source: u32,
        target_wid: u32,
        accepted: bool,
    ) {
        if self.finished_sent {
            return;
        }
        self.finished_sent = true;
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
