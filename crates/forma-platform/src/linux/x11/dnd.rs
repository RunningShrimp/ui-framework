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
use super::clipboard::{EncodedX11Selection, read_property_bounded};
use super::wire::{ATOM_ATOM, ATOM_NONE, EV_CLIENT_MESSAGE, X11Connection};

const XDND_VERSION: u32 = 5;
const DROP_REPLY_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_XDND_TREE_DEPTH: usize = 16;
const MAX_XDND_SINGLE_SHOT_BYTES: usize = 256 * 1024;
const XDND_INCR_CHUNK_BYTES: usize = 64 * 1024;
const EV_SELECTION_NOTIFY: u8 = 31;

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
    pub(crate) proxy: u32,
    pub(crate) targets: u32,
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
            proxy: conn.intern_atom("XdndProxy")?,
            targets: conn.intern_atom("TARGETS")?,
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

/// Active outbound `INCR` transfer state for `XdndSelection`.
#[derive(Clone, Debug)]
struct PendingXdndIncr {
    requestor: u32,
    property: u32,
    target: u32,
    data: Vec<u8>,
    offset: usize,
}

/// Outbound X11 `Xdnd` v5 source state machine (`SPEC-V5-06-R4`).
#[derive(Clone, Debug, Default)]
pub(crate) struct XdndSourceState {
    source_window: Option<u32>,
    target_window: Option<u32>,
    proxy_window: Option<u32>,
    target_version: u32,
    encoded: Option<EncodedX11Selection>,
    offered_atoms: Vec<u32>,
    accepted: bool,
    drop_sent: bool,
    pending_incr: Option<PendingXdndIncr>,
}

impl XdndSourceState {
    pub(crate) const fn new() -> Self {
        Self {
            source_window: None,
            target_window: None,
            proxy_window: None,
            target_version: 0,
            encoded: None,
            offered_atoms: Vec::new(),
            accepted: false,
            drop_sent: false,
            pending_incr: None,
        }
    }

    pub(crate) const fn is_active(&self) -> bool {
        self.source_window.is_some()
    }

    pub(crate) const fn is_drop_sent(&self) -> bool {
        self.drop_sent
    }

    pub(crate) fn on_selection_clear(&mut self, selection: u32, atoms: XdndAtoms) -> bool {
        if selection == atoms.selection && self.source_window.is_some() {
            self.clear();
            true
        } else {
            false
        }
    }

    /// Walk `TranslateCoordinates` downward from `root_win` under `(root_x, root_y)` and
    /// resolve `(target_wid, proxy_wid, min(version, 5))`.
    pub(crate) fn discover_target_window(
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        root_win: u32,
        source_wid: u32,
        root_x: i16,
        root_y: i16,
    ) -> Result<Option<(u32, u32, u32)>, FormaError> {
        let mut cur = root_win;
        let mut cur_x = root_x;
        let mut cur_y = root_y;
        let mut candidates = Vec::new();
        for _ in 0..MAX_XDND_TREE_DEPTH {
            let (child, nx, ny) = conn.translate_coordinates(root_win, cur, root_x, root_y)?;
            cur_x = nx;
            cur_y = ny;
            if child == 0 || child == cur {
                break;
            }
            if child == source_wid {
                return Ok(None);
            }
            candidates.push(child);
            cur = child;
        }
        let _ = (cur_x, cur_y);
        for wid in candidates.into_iter().rev() {
            if let Some((proxy_wid, ver)) = Self::query_xdnd_aware(conn, atoms, wid)? {
                return Ok(Some((wid, proxy_wid, ver)));
            }
        }
        Ok(None)
    }

    fn query_xdnd_aware(
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        wid: u32,
    ) -> Result<Option<(u32, u32)>, FormaError> {
        let proxy_wid = if let Ok(reply) =
            conn.get_property(false, wid, atoms.proxy, super::wire::ATOM_WINDOW, 0, 1)
            && reply.prop_type == super::wire::ATOM_WINDOW
            && reply.value.len() >= 4
        {
            let p = u32::from_le_bytes([
                reply.value[0],
                reply.value[1],
                reply.value[2],
                reply.value[3],
            ]);
            // Verify `XdndProxy` points back to itself per Xdnd v5 spec before trusting it.
            if p != 0
                && let Ok(reply2) =
                    conn.get_property(false, p, atoms.proxy, super::wire::ATOM_WINDOW, 0, 1)
                && reply2.prop_type == super::wire::ATOM_WINDOW
                && reply2.value.len() >= 4
                && u32::from_le_bytes([
                    reply2.value[0],
                    reply2.value[1],
                    reply2.value[2],
                    reply2.value[3],
                ]) == p
            {
                p
            } else {
                wid
            }
        } else {
            wid
        };

        let Ok(reply) = conn.get_property(false, proxy_wid, atoms.aware, ATOM_ATOM, 0, 1) else {
            return Ok(None);
        };
        if reply.prop_type != ATOM_ATOM || reply.value.len() < 4 {
            return Ok(None);
        }
        let ver = u32::from_le_bytes([
            reply.value[0],
            reply.value[1],
            reply.value[2],
            reply.value[3],
        ]);
        if ver == 0 {
            return Ok(None);
        }
        Ok(Some((proxy_wid, ver.min(XDND_VERSION))))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_drag(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        source_wid: u32,
        target: Option<(u32, u32, u32)>,
        payload: &ClipboardPayload,
        root_xy: (i16, i16),
        time: u32,
    ) -> Result<(), FormaError> {
        crate::common::drag_drop::validate_outbound_drag_payload(payload)?;
        if time == 0 {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "Xdnd SetSelectionOwner requires a non-CurrentTime server timestamp",
            ));
        }
        let encoded = EncodedX11Selection::encode(payload)?;
        let offered = encoded.offered_atoms(
            atoms.utf8_string,
            atoms.text_html,
            atoms.image_png,
            atoms.image_bmp,
            atoms.uri_list,
        );
        if offered.is_empty() {
            return Err(FormaError::InvalidOperation {
                reason: "outbound Xdnd payload produced zero MIME targets".to_owned(),
            });
        }
        conn.set_selection_owner(source_wid, atoms.selection, time)?;
        if offered.len() > 3 {
            let mut type_bytes = Vec::with_capacity(offered.len() * 4);
            for &a in &offered {
                type_bytes.extend_from_slice(&a.to_le_bytes());
            }
            conn.change_property_chunked(
                source_wid,
                atoms.type_list,
                ATOM_ATOM,
                32,
                &type_bytes,
                MAX_XDND_SINGLE_SHOT_BYTES,
            )?;
        }
        self.source_window = Some(source_wid);
        self.encoded = Some(encoded);
        self.offered_atoms = offered;
        self.accepted = false;
        self.drop_sent = false;
        self.pending_incr = None;
        if let Some((target_wid, proxy_wid, target_ver)) = target {
            let ver = target_ver.clamp(1, XDND_VERSION);
            self.target_window = Some(target_wid);
            self.proxy_window = Some(proxy_wid);
            self.target_version = ver;
            self.send_enter(conn, atoms, source_wid, target_wid, proxy_wid, ver)?;
            self.send_position(
                conn, atoms, source_wid, target_wid, proxy_wid, root_xy, time,
            )?;
        } else {
            self.target_window = None;
            self.proxy_window = None;
            self.target_version = 0;
        }
        Ok(())
    }

    pub(crate) fn on_motion_notify(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        root_win: u32,
        root_x: i16,
        root_y: i16,
        time: u32,
    ) -> Result<(), FormaError> {
        if self.drop_sent {
            return Ok(());
        }
        let Some(source_wid) = self.source_window else {
            return Ok(());
        };
        let discovered =
            Self::discover_target_window(conn, atoms, root_win, source_wid, root_x, root_y)?;
        match discovered {
            Some((new_target, new_proxy, ver)) => {
                if self.target_window != Some(new_target) {
                    if let (Some(old_target), Some(old_proxy)) =
                        (self.target_window, self.proxy_window)
                    {
                        self.send_leave(conn, atoms, source_wid, old_target, old_proxy)?;
                    }
                    self.target_window = Some(new_target);
                    self.proxy_window = Some(new_proxy);
                    self.target_version = ver;
                    self.accepted = false;
                    self.send_enter(conn, atoms, source_wid, new_target, new_proxy, ver)?;
                }
                self.send_position(
                    conn,
                    atoms,
                    source_wid,
                    new_target,
                    new_proxy,
                    (root_x, root_y),
                    time,
                )?;
            }
            None => {
                if let (Some(old_target), Some(old_proxy)) =
                    (self.target_window.take(), self.proxy_window.take())
                {
                    self.send_leave(conn, atoms, source_wid, old_target, old_proxy)?;
                }
                self.accepted = false;
            }
        }
        Ok(())
    }

    pub(crate) fn on_xdnd_status(&mut self, atoms: XdndAtoms, pkt: &[u8; 32]) -> bool {
        let msg_type = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
        if msg_type != atoms.status || self.source_window.is_none() {
            return false;
        }
        let target = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
        if self.target_window == Some(target) {
            let flags = u32::from_le_bytes([pkt[16], pkt[17], pkt[18], pkt[19]]);
            self.accepted = (flags & 1) != 0;
        }
        true
    }

    pub(crate) fn on_button_release(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        time: u32,
    ) -> Result<bool, FormaError> {
        let Some(source_wid) = self.source_window else {
            return Ok(false);
        };
        let (Some(target_wid), Some(proxy_wid)) = (self.target_window, self.proxy_window) else {
            self.clear();
            return Ok(true);
        };
        if self.accepted {
            let mut ev = [0u8; 32];
            ev[0] = EV_CLIENT_MESSAGE;
            ev[1] = 32;
            ev[4..8].copy_from_slice(&target_wid.to_le_bytes());
            ev[8..12].copy_from_slice(&atoms.drop_atom.to_le_bytes());
            ev[12..16].copy_from_slice(&source_wid.to_le_bytes());
            ev[20..24].copy_from_slice(&time.to_le_bytes());
            conn.send_event(proxy_wid, 0, &ev)?;
            self.drop_sent = true;
        } else {
            self.send_leave(conn, atoms, source_wid, target_wid, proxy_wid)?;
            self.clear();
        }
        Ok(true)
    }

    pub(crate) fn on_xdnd_finished(&mut self, atoms: XdndAtoms, pkt: &[u8; 32]) -> bool {
        let msg_type = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
        if msg_type != atoms.finished || self.source_window.is_none() {
            return false;
        }
        self.clear();
        true
    }

    pub(crate) fn handle_selection_request(
        &mut self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        pkt: &[u8; 32],
    ) -> Result<bool, FormaError> {
        let selection = u32::from_le_bytes([pkt[16], pkt[17], pkt[18], pkt[19]]);
        if selection != atoms.selection {
            return Ok(false);
        }
        let time = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
        let requestor = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
        let target = u32::from_le_bytes([pkt[20], pkt[21], pkt[22], pkt[23]]);
        let property = u32::from_le_bytes([pkt[24], pkt[25], pkt[26], pkt[27]]);
        let reply_prop = if property == ATOM_NONE {
            target
        } else {
            property
        };
        let mut notify_prop = ATOM_NONE;

        if let Some(encoded) = self.encoded.as_ref() {
            if target == atoms.targets {
                let mut list = vec![atoms.targets];
                list.extend_from_slice(&self.offered_atoms);
                let mut data = Vec::with_capacity(list.len() * 4);
                for a in list {
                    data.extend_from_slice(&a.to_le_bytes());
                }
                conn.change_property_chunked(
                    requestor,
                    reply_prop,
                    ATOM_ATOM,
                    32,
                    &data,
                    MAX_XDND_SINGLE_SHOT_BYTES,
                )?;
                notify_prop = reply_prop;
            } else if let Some((bytes, max_wire)) = encoded.bytes_for_atom(
                target,
                atoms.utf8_string,
                atoms.text_html,
                atoms.image_png,
                atoms.image_bmp,
                atoms.uri_list,
            ) && bytes.len() <= max_wire
            {
                if bytes.len() <= MAX_XDND_SINGLE_SHOT_BYTES {
                    conn.change_property_chunked(
                        requestor,
                        reply_prop,
                        target,
                        8,
                        bytes,
                        MAX_XDND_SINGLE_SHOT_BYTES,
                    )?;
                } else {
                    // Initiate X11 INCR protocol for payloads above single-shot bound.
                    // Select PropertyChangeMask on requestor before SelectionNotify so the server
                    // delivers PropertyNotify(PropertyDelete) to advance subsequent chunks.
                    let event_mask = if Some(requestor) == self.source_window {
                        super::wire::WINDOW_EVENT_MASK | super::wire::EM_PROPERTY_CHANGE
                    } else {
                        super::wire::EM_PROPERTY_CHANGE
                    };
                    conn.change_window_event_mask(requestor, event_mask)?;
                    let size_bytes = (bytes.len() as u32).to_le_bytes();
                    conn.change_property(requestor, reply_prop, atoms.incr, 32, &size_bytes)?;
                    self.pending_incr = Some(PendingXdndIncr {
                        requestor,
                        property: reply_prop,
                        target,
                        data: bytes.to_vec(),
                        offset: 0,
                    });
                }
                notify_prop = reply_prop;
            }
        }

        let mut ev = [0u8; 32];
        ev[0] = EV_SELECTION_NOTIFY;
        ev[4..8].copy_from_slice(&time.to_le_bytes());
        ev[8..12].copy_from_slice(&requestor.to_le_bytes());
        ev[12..16].copy_from_slice(&selection.to_le_bytes());
        ev[16..20].copy_from_slice(&target.to_le_bytes());
        ev[20..24].copy_from_slice(&notify_prop.to_le_bytes());
        conn.send_event(requestor, 0, &ev)?;
        Ok(true)
    }

    pub(crate) fn on_property_delete(
        &mut self,
        conn: &mut X11Connection,
        pkt: &[u8; 32],
    ) -> Result<(), FormaError> {
        let state = pkt[16];
        if state != 1 {
            return Ok(());
        }
        let wid = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
        let prop = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
        let Some(ref mut incr) = self.pending_incr else {
            return Ok(());
        };
        if incr.requestor != wid || incr.property != prop {
            return Ok(());
        }
        let end = incr
            .offset
            .saturating_add(XDND_INCR_CHUNK_BYTES)
            .min(incr.data.len());
        let chunk = &incr.data[incr.offset..end];
        conn.change_property_chunked(
            incr.requestor,
            incr.property,
            incr.target,
            8,
            chunk,
            XDND_INCR_CHUNK_BYTES,
        )?;
        incr.offset = end;
        if chunk.is_empty() {
            self.pending_incr = None;
        }
        Ok(())
    }

    pub(crate) fn clear(&mut self) {
        self.source_window = None;
        self.target_window = None;
        self.proxy_window = None;
        self.target_version = 0;
        self.encoded = None;
        self.offered_atoms.clear();
        self.accepted = false;
        self.drop_sent = false;
        self.pending_incr = None;
    }

    fn send_enter(
        &self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        source_wid: u32,
        target_wid: u32,
        proxy_wid: u32,
        ver: u32,
    ) -> Result<(), FormaError> {
        let mut ev = [0u8; 32];
        ev[0] = EV_CLIENT_MESSAGE;
        ev[1] = 32;
        ev[4..8].copy_from_slice(&target_wid.to_le_bytes());
        ev[8..12].copy_from_slice(&atoms.enter.to_le_bytes());
        ev[12..16].copy_from_slice(&source_wid.to_le_bytes());
        let more_than_3 = u32::from(self.offered_atoms.len() > 3);
        let flags = (ver << 24) | more_than_3;
        ev[16..20].copy_from_slice(&flags.to_le_bytes());
        for (idx, &atom) in self.offered_atoms.iter().take(3).enumerate() {
            let off = 20 + idx * 4;
            ev[off..off + 4].copy_from_slice(&atom.to_le_bytes());
        }
        conn.send_event(proxy_wid, 0, &ev)
    }

    #[allow(clippy::too_many_arguments)]
    fn send_position(
        &self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        source_wid: u32,
        target_wid: u32,
        proxy_wid: u32,
        root_xy: (i16, i16),
        time: u32,
    ) -> Result<(), FormaError> {
        let packed = ((u32::from(root_xy.0 as u16)) << 16) | u32::from(root_xy.1 as u16);
        let mut ev = [0u8; 32];
        ev[0] = EV_CLIENT_MESSAGE;
        ev[1] = 32;
        ev[4..8].copy_from_slice(&target_wid.to_le_bytes());
        ev[8..12].copy_from_slice(&atoms.position.to_le_bytes());
        ev[12..16].copy_from_slice(&source_wid.to_le_bytes());
        ev[20..24].copy_from_slice(&packed.to_le_bytes());
        ev[24..28].copy_from_slice(&time.to_le_bytes());
        ev[28..32].copy_from_slice(&atoms.action_copy.to_le_bytes());
        conn.send_event(proxy_wid, 0, &ev)
    }

    fn send_leave(
        &self,
        conn: &mut X11Connection,
        atoms: XdndAtoms,
        source_wid: u32,
        target_wid: u32,
        proxy_wid: u32,
    ) -> Result<(), FormaError> {
        let mut ev = [0u8; 32];
        ev[0] = EV_CLIENT_MESSAGE;
        ev[1] = 32;
        ev[4..8].copy_from_slice(&target_wid.to_le_bytes());
        ev[8..12].copy_from_slice(&atoms.leave.to_le_bytes());
        ev[12..16].copy_from_slice(&source_wid.to_le_bytes());
        conn.send_event(proxy_wid, 0, &ev)
    }
}
