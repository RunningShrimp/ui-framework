//! X11 `CLIPBOARD` selection state machine (`SetSelectionOwner` / `SelectionRequest` /
//! `ConvertSelection` / multi-chunk `GetProperty` / `SelectionClear`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use forma_kernel::{FormaError, MAX_CLIPBOARD_BYTES};
use forma_runtime::capability_denied;

use crate::guard_clipboard_write;

use super::wire::{
    ATOM_ATOM, ATOM_NONE, ATOM_STRING, EV_SELECTION_NOTIFY, EXT, X11Connection, invalid_op,
    push_bounded_deferred,
};

pub(crate) const CLIPBOARD_REPLY_TIMEOUT: Duration = Duration::from_secs(2);
const GET_PROPERTY_CHUNK_WORDS: u32 = 16_384; // 64 KiB per round-trip

/// Cached atoms required for X11 clipboard ownership and retrieval.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ClipboardAtoms {
    pub(crate) clipboard: u32,
    pub(crate) targets: u32,
    pub(crate) utf8_string: u32,
    pub(crate) property: u32,
    pub(crate) incr: u32,
}

impl ClipboardAtoms {
    pub(crate) fn intern(conn: &mut X11Connection) -> Result<Self, FormaError> {
        Ok(Self {
            clipboard: conn.intern_atom("CLIPBOARD")?,
            targets: conn.intern_atom("TARGETS")?,
            utf8_string: conn.intern_atom("UTF8_STRING")?,
            property: conn.intern_atom("FORMA_CLIPBOARD")?,
            incr: conn.intern_atom("INCR")?,
        })
    }
}

/// Pure-Rust owner buffer for X11 `CLIPBOARD` selection.
#[derive(Clone, Debug, Default)]
pub(crate) struct X11ClipboardState {
    owned_text: Option<String>,
}

impl X11ClipboardState {
    pub(crate) const fn new() -> Self {
        Self { owned_text: None }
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
        conn.set_selection_owner(owner_window, atoms.clipboard, 0)?;
        self.owned_text = Some(text.to_owned());
        Ok(())
    }

    pub(crate) fn on_selection_clear(&mut self, selection: u32, atoms: ClipboardAtoms) {
        if selection == atoms.clipboard {
            self.owned_text = None;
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

        if let Some(text) = &self.owned_text {
            if target == atoms.targets {
                let mut data = Vec::with_capacity(12);
                data.extend_from_slice(&atoms.targets.to_le_bytes());
                data.extend_from_slice(&atoms.utf8_string.to_le_bytes());
                data.extend_from_slice(&ATOM_STRING.to_le_bytes());
                conn.change_property(requestor, reply_prop, ATOM_ATOM, 32, &data)?;
                notify_prop = reply_prop;
            } else if target == atoms.utf8_string || target == ATOM_STRING {
                conn.change_property(requestor, reply_prop, target, 8, text.as_bytes())?;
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
        conn.convert_selection(
            window,
            atoms.clipboard,
            atoms.utf8_string,
            atoms.property,
            0,
        )?;
        let deadline = Instant::now() + timeout;
        let mut deferred = VecDeque::new();
        let mut result_prop: Option<u32> = None;

        while Instant::now() < deadline {
            conn.drain_available_nonblocking();
            while let Some(pkt) = conn.pop_event() {
                let code = pkt[0] & 0x7F;
                if code == EV_SELECTION_NOTIFY {
                    let requestor = u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
                    let sel = u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]);
                    let target = u32::from_le_bytes([pkt[16], pkt[17], pkt[18], pkt[19]]);
                    let prop = u32::from_le_bytes([pkt[20], pkt[21], pkt[22], pkt[23]]);
                    if sel == atoms.clipboard && requestor == window && target == atoms.utf8_string
                    {
                        result_prop = Some(prop);
                        break;
                    }
                } else if code == super::wire::EV_SELECTION_REQUEST {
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

        let bytes = read_property_bounded(conn, window, prop, atoms.incr)?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let text = String::from_utf8(bytes)
            .map_err(|e| invalid_op(format!("clipboard payload is not valid UTF-8: {e}")))?;
        Ok(Some(text))
    }
}

/// Reads an X11 window property across `bytes_after > 0` chunks up to [`MAX_CLIPBOARD_BYTES`],
/// rejecting `INCR` transfers cleanly with [`FormaError::CapabilityDenied`].
pub(crate) fn read_property_bounded(
    conn: &mut X11Connection,
    window: u32,
    property: u32,
    incr_atom: u32,
) -> Result<Vec<u8>, FormaError> {
    let mut assembled = Vec::new();
    let mut long_offset = 0u32;
    loop {
        let rep = conn.get_property(
            false,
            window,
            property,
            ATOM_NONE,
            long_offset,
            GET_PROPERTY_CHUNK_WORDS,
        )?;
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
        if projected > MAX_CLIPBOARD_BYTES {
            return Err(invalid_op(format!(
                "clipboard property exceeds MAX_CLIPBOARD_BYTES ({projected} > {MAX_CLIPBOARD_BYTES})"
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
    }
    Ok(assembled)
}
