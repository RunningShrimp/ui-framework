//! X11 `CLIPBOARD` selection state machine (`SetSelectionOwner` / `SelectionRequest` /
//! `ConvertSelection` / chunked `ChangeProperty` / bounded `GetProperty` / `SelectionClear`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use forma_kernel::{
    ClipboardPayload, FormaError, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_HTML_WIRE_BYTES,
    MAX_CLIPBOARD_IMAGE_WIRE_BYTES,
};
use forma_runtime::capability_denied;

use crate::common::clipboard_codec::{
    decode_bmp_rgba32, decode_png_rgba, encode_bmp_rgba32, encode_png_rgba, encode_uri_list,
    parse_uri_list_uris,
};
use crate::{guard_clipboard_payload_write, guard_clipboard_write};

use super::wire::{
    ATOM_ATOM, ATOM_NONE, ATOM_STRING, EV_PROPERTY_NOTIFY, EV_SELECTION_NOTIFY,
    EV_SELECTION_REQUEST, EXT, PROPERTY_DELETE, PROPERTY_NEW_VALUE, X11Connection, invalid_op,
    push_bounded_deferred,
};

pub(crate) const CLIPBOARD_REPLY_TIMEOUT: Duration = Duration::from_secs(2);
const GET_PROPERTY_CHUNK_WORDS: u32 = 16_384; // 64 KiB per round-trip

/// Cached atoms required for X11 rich clipboard ownership and retrieval.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ClipboardAtoms {
    pub(crate) clipboard: u32,
    pub(crate) targets: u32,
    pub(crate) utf8_string: u32,
    pub(crate) text_html: u32,
    pub(crate) image_png: u32,
    pub(crate) image_bmp: u32,
    pub(crate) uri_list: u32,
    pub(crate) property: u32,
    pub(crate) incr: u32,
}

impl ClipboardAtoms {
    pub(crate) fn intern(conn: &mut X11Connection) -> Result<Self, FormaError> {
        Ok(Self {
            clipboard: conn.intern_atom("CLIPBOARD")?,
            targets: conn.intern_atom("TARGETS")?,
            utf8_string: conn.intern_atom("UTF8_STRING")?,
            text_html: conn.intern_atom("text/html")?,
            image_png: conn.intern_atom("image/png")?,
            image_bmp: conn.intern_atom("image/bmp")?,
            uri_list: conn.intern_atom("text/uri-list")?,
            property: conn.intern_atom("FORMA_CLIPBOARD")?,
            incr: conn.intern_atom("INCR")?,
        })
    }
}

/// Shared encoded selection payload reused by both `X11ClipboardState` and `XdndSourceState`.
#[derive(Clone, Debug)]
pub(super) struct EncodedX11Selection {
    pub(super) payload: ClipboardPayload,
    pub(super) png: Option<Vec<u8>>,
    pub(super) bmp: Option<Vec<u8>>,
    pub(super) uri_list: Option<Vec<u8>>,
}

impl EncodedX11Selection {
    pub(super) fn encode(payload: &ClipboardPayload) -> Result<Self, FormaError> {
        let (png, bmp) = match payload.image_rgba.as_ref() {
            Some(img) => {
                let png = match encode_png_rgba(img) {
                    Ok(bytes) => Some(bytes),
                    Err(FormaError::CapabilityDenied { .. }) => None,
                    Err(err) => return Err(err),
                };
                let bmp = Some(encode_bmp_rgba32(img)?);
                (png, bmp)
            }
            None => (None, None),
        };
        let uri_list = if payload.file_uris.is_empty() {
            None
        } else {
            Some(encode_uri_list(&payload.file_uris)?)
        };
        Ok(Self {
            payload: payload.clone(),
            png,
            bmp,
            uri_list,
        })
    }

    pub(super) fn offered_atoms(
        &self,
        utf8: u32,
        html: u32,
        png: u32,
        bmp: u32,
        uri: u32,
    ) -> Vec<u32> {
        let mut list = Vec::new();
        if self.payload.plain_text.is_some() {
            list.push(utf8);
        }
        if self.payload.html.is_some() {
            list.push(html);
        }
        if self.png.is_some() {
            list.push(png);
        }
        if self.bmp.is_some() {
            list.push(bmp);
        }
        if self.uri_list.is_some() {
            list.push(uri);
        }
        list
    }

    pub(super) fn bytes_for_atom(
        &self,
        target: u32,
        utf8: u32,
        html: u32,
        png: u32,
        bmp: u32,
        uri: u32,
    ) -> Option<(&[u8], usize)> {
        if target == utf8 || target == ATOM_STRING {
            self.payload
                .plain_text
                .as_deref()
                .map(|s| (s.as_bytes(), MAX_CLIPBOARD_BYTES))
        } else if target == html {
            self.payload
                .html
                .as_deref()
                .map(|s| (s.as_bytes(), MAX_CLIPBOARD_HTML_WIRE_BYTES))
        } else if target == png {
            self.png
                .as_deref()
                .map(|b| (b, MAX_CLIPBOARD_IMAGE_WIRE_BYTES))
        } else if target == bmp {
            self.bmp
                .as_deref()
                .map(|b| (b, MAX_CLIPBOARD_IMAGE_WIRE_BYTES))
        } else if target == uri {
            self.uri_list.as_deref().map(|b| (b, MAX_CLIPBOARD_BYTES))
        } else {
            None
        }
    }
}

/// Pure-Rust owner buffer for X11 `CLIPBOARD` selection.
#[derive(Clone, Debug, Default)]
pub(crate) struct X11ClipboardState {
    owned: Option<EncodedX11Selection>,
}

impl X11ClipboardState {
    pub(crate) const fn new() -> Self {
        Self { owned: None }
    }

    pub(crate) fn set_owner_text(
        &mut self,
        conn: &mut X11Connection,
        atoms: ClipboardAtoms,
        owner_window: u32,
        authorized: bool,
        text: &str,
    ) -> Result<(), FormaError> {
        guard_clipboard_write(authorized, text)?;
        self.set_owner_payload(
            conn,
            atoms,
            owner_window,
            authorized,
            &ClipboardPayload::from_plain_text(text),
        )
    }

    pub(crate) fn set_owner_payload(
        &mut self,
        conn: &mut X11Connection,
        atoms: ClipboardAtoms,
        owner_window: u32,
        authorized: bool,
        payload: &ClipboardPayload,
    ) -> Result<(), FormaError> {
        guard_clipboard_payload_write(authorized, payload)?;
        let encoded = EncodedX11Selection::encode(payload)?;
        conn.set_selection_owner(owner_window, atoms.clipboard, 0)?;
        self.owned = Some(encoded);
        Ok(())
    }

    pub(crate) fn on_selection_clear(&mut self, selection: u32, atoms: ClipboardAtoms) {
        if selection == atoms.clipboard {
            self.owned = None;
        }
    }

    pub(crate) fn handle_selection_request(
        &self,
        conn: &mut X11Connection,
        atoms: ClipboardAtoms,
        pkt: &[u8; 32],
    ) -> Result<(), FormaError> {
        let time = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
        let requestor = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
        let selection = u32::from_le_bytes([pkt[16], pkt[17], pkt[18], pkt[19]]);
        let target = u32::from_le_bytes([pkt[20], pkt[21], pkt[22], pkt[23]]);
        let property = u32::from_le_bytes([pkt[24], pkt[25], pkt[26], pkt[27]]);
        if selection != atoms.clipboard {
            return Ok(());
        }
        let reply_prop = if property == ATOM_NONE {
            target
        } else {
            property
        };
        let mut notify_prop = ATOM_NONE;

        if let Some(owned) = &self.owned {
            if target == atoms.targets {
                let mut list = vec![atoms.targets];
                if owned.payload.plain_text.is_some() {
                    list.push(atoms.utf8_string);
                    list.push(ATOM_STRING);
                }
                if owned.payload.html.is_some() {
                    list.push(atoms.text_html);
                }
                if owned.png.is_some() {
                    list.push(atoms.image_png);
                }
                if owned.bmp.is_some() {
                    list.push(atoms.image_bmp);
                }
                if owned.uri_list.is_some() {
                    list.push(atoms.uri_list);
                }
                let mut data = Vec::with_capacity(list.len() * 4);
                for atom in list {
                    data.extend_from_slice(&atom.to_le_bytes());
                }
                conn.change_property_chunked(
                    requestor,
                    reply_prop,
                    ATOM_ATOM,
                    32,
                    &data,
                    MAX_CLIPBOARD_BYTES,
                )?;
                notify_prop = reply_prop;
            } else if target == atoms.utf8_string || target == ATOM_STRING {
                if let Some(text) = owned.payload.plain_text.as_deref() {
                    conn.change_property_chunked(
                        requestor,
                        reply_prop,
                        target,
                        8,
                        text.as_bytes(),
                        MAX_CLIPBOARD_BYTES,
                    )?;
                    notify_prop = reply_prop;
                }
            } else if target == atoms.text_html {
                if let Some(html) = owned.payload.html.as_deref() {
                    conn.change_property_chunked(
                        requestor,
                        reply_prop,
                        target,
                        8,
                        html.as_bytes(),
                        MAX_CLIPBOARD_HTML_WIRE_BYTES,
                    )?;
                    notify_prop = reply_prop;
                }
            } else if target == atoms.image_png {
                if let Some(png) = owned.png.as_deref() {
                    conn.change_property_chunked(
                        requestor,
                        reply_prop,
                        target,
                        8,
                        png,
                        MAX_CLIPBOARD_IMAGE_WIRE_BYTES,
                    )?;
                    notify_prop = reply_prop;
                }
            } else if target == atoms.image_bmp {
                if let Some(bmp) = owned.bmp.as_deref() {
                    conn.change_property_chunked(
                        requestor,
                        reply_prop,
                        target,
                        8,
                        bmp,
                        MAX_CLIPBOARD_IMAGE_WIRE_BYTES,
                    )?;
                    notify_prop = reply_prop;
                }
            } else if target == atoms.uri_list
                && let Some(uris) = owned.uri_list.as_deref()
            {
                conn.change_property_chunked(
                    requestor,
                    reply_prop,
                    target,
                    8,
                    uris,
                    MAX_CLIPBOARD_BYTES,
                )?;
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
        Ok(())
    }

    pub(crate) fn request_text(
        &mut self,
        conn: &mut X11Connection,
        atoms: ClipboardAtoms,
        window: u32,
        timeout: Duration,
    ) -> Result<Option<String>, FormaError> {
        self.request_text_bounded(conn, atoms, window, MAX_CLIPBOARD_BYTES, timeout)
    }

    pub(crate) fn request_text_bounded(
        &mut self,
        conn: &mut X11Connection,
        atoms: ClipboardAtoms,
        window: u32,
        max_wire_bytes: usize,
        timeout: Duration,
    ) -> Result<Option<String>, FormaError> {
        let deadline = Instant::now() + timeout;
        let Some(bytes) = self.convert_and_read(
            conn,
            atoms,
            window,
            atoms.utf8_string,
            max_wire_bytes,
            deadline,
        )?
        else {
            return Ok(None);
        };
        if bytes.is_empty() {
            return Ok(None);
        }
        let text = String::from_utf8(bytes)
            .map_err(|e| invalid_op(format!("clipboard payload is not valid UTF-8: {e}")))?;
        Ok(Some(text))
    }

    pub(crate) fn request_payload(
        &mut self,
        conn: &mut X11Connection,
        atoms: ClipboardAtoms,
        window: u32,
        timeout: Duration,
    ) -> Result<Option<ClipboardPayload>, FormaError> {
        let deadline = Instant::now() + timeout;
        let Some(targets_bytes) = self.convert_and_read(
            conn,
            atoms,
            window,
            atoms.targets,
            MAX_CLIPBOARD_BYTES,
            deadline,
        )?
        else {
            return Ok(None);
        };
        if targets_bytes.is_empty() || !targets_bytes.len().is_multiple_of(4) {
            return Ok(None);
        }
        let offered: Vec<u32> = targets_bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect();

        let mut payload = ClipboardPayload::default();
        let text_target = if offered.contains(&atoms.utf8_string) {
            Some(atoms.utf8_string)
        } else if offered.contains(&ATOM_STRING) {
            Some(ATOM_STRING)
        } else {
            None
        };
        if let Some(t) = text_target
            && let Some(bytes) =
                self.convert_and_read(conn, atoms, window, t, MAX_CLIPBOARD_BYTES, deadline)?
            && !bytes.is_empty()
        {
            payload.plain_text = Some(
                String::from_utf8(bytes)
                    .map_err(|e| invalid_op(format!("clipboard text is not valid UTF-8: {e}")))?,
            );
        }
        if offered.contains(&atoms.text_html)
            && let Some(bytes) = self.convert_and_read(
                conn,
                atoms,
                window,
                atoms.text_html,
                MAX_CLIPBOARD_HTML_WIRE_BYTES,
                deadline,
            )?
            && !bytes.is_empty()
        {
            payload.html = Some(
                String::from_utf8(bytes)
                    .map_err(|e| invalid_op(format!("clipboard HTML is not valid UTF-8: {e}")))?,
            );
        }
        let image_candidates: &[u32] = if cfg!(feature = "clipboard-png") {
            &[atoms.image_png, atoms.image_bmp]
        } else {
            &[atoms.image_bmp, atoms.image_png]
        };
        for &img_target in image_candidates {
            if !offered.contains(&img_target) {
                continue;
            }
            if let Some(bytes) = self.convert_and_read(
                conn,
                atoms,
                window,
                img_target,
                MAX_CLIPBOARD_IMAGE_WIRE_BYTES,
                deadline,
            )? && !bytes.is_empty()
            {
                let decoded = if img_target == atoms.image_png {
                    match decode_png_rgba(&bytes) {
                        Ok(img) => Some(img),
                        Err(FormaError::CapabilityDenied { .. }) => None,
                        Err(err) => return Err(err),
                    }
                } else {
                    Some(decode_bmp_rgba32(&bytes)?)
                };
                if let Some(img) = decoded {
                    payload.image_rgba = Some(img);
                    break;
                }
            }
        }
        if offered.contains(&atoms.uri_list)
            && let Some(bytes) = self.convert_and_read(
                conn,
                atoms,
                window,
                atoms.uri_list,
                MAX_CLIPBOARD_BYTES,
                deadline,
            )?
            && !bytes.is_empty()
        {
            payload.file_uris = parse_uri_list_uris(&bytes)?;
        }
        if payload.is_empty() {
            return Ok(None);
        }
        payload.validate()?;
        Ok(Some(payload))
    }

    fn convert_and_read(
        &self,
        conn: &mut X11Connection,
        atoms: ClipboardAtoms,
        window: u32,
        target: u32,
        max_wire_bytes: usize,
        deadline: Instant,
    ) -> Result<Option<Vec<u8>>, FormaError> {
        // Sync and discard any trailing `PropertyNotify` left on `(window, atoms.property)` by a
        // prior transfer's `DeleteProperty` (terminator or error/timeout abort) so it cannot
        // prematurely clear `awaiting_delete` on this transfer.
        drain_stale_property_events(conn, window, atoms.property)?;
        conn.convert_selection(window, atoms.clipboard, target, atoms.property, 0)?;
        let mut deferred = VecDeque::new();
        let mut result_prop: Option<u32> = None;

        while Instant::now() < deadline {
            conn.drain_available_nonblocking()?;
            while let Some(pkt) = conn.pop_event() {
                let code = pkt[0] & 0x7F;
                if code == EV_SELECTION_NOTIFY {
                    let requestor = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
                    let sel = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
                    let ev_target = u32::from_le_bytes([pkt[16], pkt[17], pkt[18], pkt[19]]);
                    let prop = u32::from_le_bytes([pkt[20], pkt[21], pkt[22], pkt[23]]);
                    if sel == atoms.clipboard && requestor == window && ev_target == target {
                        result_prop = Some(prop);
                        break;
                    }
                } else if code == EV_SELECTION_REQUEST {
                    // Self-owned clipboard request during synchronous wait.
                    let _ = self.handle_selection_request(conn, atoms, &pkt);
                    continue;
                }
                push_bounded_deferred(&mut deferred, pkt);
            }
            if result_prop.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }

        for pkt in deferred.into_iter().rev() {
            conn.requeue_event_front(pkt);
        }

        let Some(prop) = result_prop else {
            return Ok(None);
        };
        if prop == ATOM_NONE {
            return Ok(None);
        }
        let bytes = read_property_or_incr_bounded(
            self,
            conn,
            atoms,
            window,
            prop,
            max_wire_bytes,
            deadline,
        )?;
        Ok(Some(bytes))
    }
}

/// Performs a sync barrier and discards any queued `PropertyNotify` matching `(window, property)`,
/// preserving all unrelated core events in original arrival order.
fn drain_stale_property_events(
    conn: &mut X11Connection,
    window: u32,
    property: u32,
) -> Result<(), FormaError> {
    conn.sync_input_focus()?;
    conn.drain_available_nonblocking()?;
    let mut deferred = VecDeque::new();
    while let Some(pkt) = conn.pop_event() {
        let code = pkt[0] & 0x7F;
        if code == EV_PROPERTY_NOTIFY {
            let ev_win = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
            let ev_prop = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
            if ev_win == window && ev_prop == property {
                continue;
            }
        }
        push_bounded_deferred(&mut deferred, pkt);
    }
    for pkt in deferred.into_iter().rev() {
        conn.requeue_event_front(pkt);
    }
    Ok(())
}

/// Reads an X11 selection property, completing bounded ICCCM inbound `INCR` transfers when the
/// selection owner replies with property type `INCR`. Deletes the property after every chunk
/// (and on error/timeout) so the sender never stalls with stale data.
fn read_property_or_incr_bounded(
    clipboard: &X11ClipboardState,
    conn: &mut X11Connection,
    atoms: ClipboardAtoms,
    window: u32,
    property: u32,
    max_wire_bytes: usize,
    deadline: Instant,
) -> Result<Vec<u8>, FormaError> {
    let first = conn.get_property(
        false,
        window,
        property,
        ATOM_NONE,
        0,
        GET_PROPERTY_CHUNK_WORDS,
    )?;
    if first.prop_type != atoms.incr {
        return finish_property_chunks(conn, window, property, atoms.incr, first, max_wire_bytes);
    }

    // ICCCM 2.7.2: `INCR` property value is a 32-bit lower-bound size hint when present.
    if first.value.len() >= 4 {
        let hint = u32::from_le_bytes([
            first.value[0],
            first.value[1],
            first.value[2],
            first.value[3],
        ]) as usize;
        if hint > max_wire_bytes {
            let _ = conn.delete_property(window, property);
            return Err(invalid_op(format!(
                "clipboard INCR hint exceeds limit ({hint} > {max_wire_bytes})"
            )));
        }
    }

    // Deleting the initial `INCR` marker signals the sender to write chunk 1.
    conn.delete_property(window, property)?;

    let mut assembled = Vec::new();
    let mut deferred = VecDeque::new();
    let result = (|| -> Result<Vec<u8>, FormaError> {
        loop {
            // Drain any stale `NewValue` queued before our own `DeleteProperty` completes
            // (e.g. the initial `INCR` marker notification queued prior to `SelectionNotify`).
            let got_new_value = wait_for_property_after_delete(
                clipboard,
                conn,
                atoms,
                window,
                property,
                deadline,
                &mut deferred,
            )?;
            if !got_new_value {
                let _ = conn.delete_property(window, property);
                return Err(invalid_op(
                    "clipboard INCR transfer timed out waiting for PropertyNotify",
                ));
            }
            let remaining = max_wire_bytes.saturating_sub(assembled.len());
            let head = conn.get_property(
                false,
                window,
                property,
                ATOM_NONE,
                0,
                GET_PROPERTY_CHUNK_WORDS,
            )?;
            if head.prop_type == atoms.incr {
                let _ = conn.delete_property(window, property);
                return Err(invalid_op("unexpected nested INCR clipboard property"));
            }
            if head.prop_type == ATOM_NONE {
                let _ = conn.delete_property(window, property);
                return Err(invalid_op("clipboard INCR property cleared unexpectedly"));
            }
            let chunk =
                match finish_property_chunks(conn, window, property, atoms.incr, head, remaining) {
                    Ok(c) => c,
                    Err(err) => {
                        let _ = conn.delete_property(window, property);
                        return Err(err);
                    }
                };
            let is_terminator = chunk.is_empty();
            assembled.extend_from_slice(&chunk);
            conn.delete_property(window, property)?;
            if is_terminator {
                return Ok(assembled);
            }
        }
    })();

    for pkt in deferred.into_iter().rev() {
        conn.requeue_event_front(pkt);
    }
    result
}

fn wait_for_property_after_delete(
    clipboard: &X11ClipboardState,
    conn: &mut X11Connection,
    atoms: ClipboardAtoms,
    window: u32,
    property: u32,
    deadline: Instant,
    deferred: &mut VecDeque<[u8; 32]>,
) -> Result<bool, FormaError> {
    let mut awaiting_delete = true;
    while Instant::now() < deadline {
        conn.drain_available_nonblocking()?;
        while let Some(pkt) = conn.pop_event() {
            let code = pkt[0] & 0x7F;
            if code == EV_PROPERTY_NOTIFY {
                let ev_win = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
                let ev_prop = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
                let ev_state = pkt[16];
                if ev_win == window && ev_prop == property {
                    if ev_state == PROPERTY_DELETE {
                        awaiting_delete = false;
                        continue;
                    }
                    if ev_state == PROPERTY_NEW_VALUE {
                        if awaiting_delete {
                            // Stale notification from before our `DeleteProperty` took effect.
                            continue;
                        }
                        return Ok(true);
                    }
                }
            } else if code == EV_SELECTION_REQUEST {
                let _ = clipboard.handle_selection_request(conn, atoms, &pkt);
                continue;
            }
            push_bounded_deferred(deferred, pkt);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(false)
}

fn finish_property_chunks(
    conn: &mut X11Connection,
    window: u32,
    property: u32,
    incr_atom: u32,
    first: super::wire::PropertyReply,
    max_wire_bytes: usize,
) -> Result<Vec<u8>, FormaError> {
    let mut assembled = Vec::new();
    let mut long_offset = 0u32;
    let mut rep = first;
    loop {
        if rep.prop_type == incr_atom {
            return Err(capability_denied(
                EXT,
                "INCR incremental X11 selection transfer is not supported",
            ));
        }
        let next_total = assembled
            .len()
            .checked_add(rep.value.len())
            .ok_or_else(|| invalid_op("clipboard property size overflow"))?;
        let projected = next_total
            .checked_add(rep.bytes_after as usize)
            .ok_or_else(|| invalid_op("clipboard property bytes_after overflow"))?;
        if projected > max_wire_bytes {
            return Err(invalid_op(format!(
                "clipboard property exceeds limit ({projected} > {max_wire_bytes})"
            )));
        }
        assembled.extend_from_slice(&rep.value);
        if rep.bytes_after == 0 || rep.value.is_empty() {
            break;
        }
        if !rep.value.len().is_multiple_of(4) {
            return Err(invalid_op(format!(
                "GetProperty chunk length ({}) is not a multiple of 4 while bytes_after={}",
                rep.value.len(),
                rep.bytes_after
            )));
        }
        let advance_words = u32::try_from(rep.value.len() / 4)
            .map_err(|_| invalid_op("GetProperty offset overflow"))?;
        if advance_words == 0 {
            break;
        }
        long_offset = long_offset
            .checked_add(advance_words)
            .ok_or_else(|| invalid_op("GetProperty long_offset overflow"))?;
        rep = conn.get_property(
            false,
            window,
            property,
            ATOM_NONE,
            long_offset,
            GET_PROPERTY_CHUNK_WORDS,
        )?;
    }
    Ok(assembled)
}

/// Reads an X11 window property across `bytes_after > 0` chunks up to `max_wire_bytes`,
/// rejecting `INCR` transfers cleanly with [`FormaError::CapabilityDenied`].
pub(crate) fn read_property_bounded(
    conn: &mut X11Connection,
    window: u32,
    property: u32,
    incr_atom: u32,
    max_wire_bytes: usize,
) -> Result<Vec<u8>, FormaError> {
    let first = conn.get_property(
        false,
        window,
        property,
        ATOM_NONE,
        0,
        GET_PROPERTY_CHUNK_WORDS,
    )?;
    finish_property_chunks(conn, window, property, incr_atom, first, max_wire_bytes)
}
