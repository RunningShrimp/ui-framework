#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use forma_kernel::{
    FormaError, KeyModifiers, MAX_CLIPBOARD_BYTES, PixelBuffer, PointerButton, RecordedSceneFrame,
    Rect,
};
use forma_runtime::native::{NativeEvent, NativeKey};
use forma_runtime::{
    PlatformCapabilities, PresentFrame, PresentOutcome, PresentTarget, ShellEvent, Size, Surface,
    WindowSpec,
};

use super::input::{
    X11_CONTROL_MASK, X11_MOD1_MASK, X11_MOD4_MASK, X11_SHIFT_MASK, decode_x11_button,
    decode_x11_key,
};
use super::wire::{
    allocate_xid, parse_display_target, parse_xauthority_entries, select_xauth_cookie,
};
use super::{X11DisplayConfig, X11DropEvent, X11PresentMode, X11Surface};
use crate::common::clipboard_codec::parse_uri_list_paths as parse_uri_list;

const TEST_COOKIE: [u8; 16] = [
    0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x01,
];

#[derive(Clone, Debug)]
struct PutImageRecord {
    width: u16,
    height: u16,
    dst_x: i16,
    dst_y: i16,
    data: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
struct MockState {
    auth_ok: bool,
    created_windows: Vec<(u32, u16, u16)>,
    mapped_windows: Vec<u32>,
    changed_properties: Vec<(u32, String, Vec<u8>)>,
    change_property_modes: Vec<(String, u8, usize)>,
    configured_sizes: Vec<(u32, u16, u16)>,
    put_images: Vec<PutImageRecord>,
    selection_owner: Option<(u32, String)>,
    clipboard_bytes: Vec<u8>,
    selection_notify_sent: bool,
    xdnd_status_accepted: Option<bool>,
    xdnd_finished_sent: bool,
    xdnd_finished_count: usize,
    destroyed_windows: Vec<u32>,
    freed_gcs: Vec<u32>,
}

#[derive(Clone)]
struct MockConfig {
    expect_cookie: Option<Vec<u8>>,
    max_request_words: u16,
    randr_present: bool,
    randr_crtc_w: u16,
    randr_mm_w: u32,
    shm_first_event: Option<u8>,
    get_property_mode: GetPropertyMode,
    queued_events: Arc<Mutex<Vec<[u8; 32]>>>,
    keyboard_map: BTreeMap<u8, u32>,
    forward_selection_request: bool,
    drop_incr_target: Option<String>,
}

#[derive(Clone)]
enum GetPropertyMode {
    Normal,
    TwoChunks { part1: Vec<u8>, part2: Vec<u8> },
    UnalignedChunk { chunk: Vec<u8>, bytes_after: u32 },
    OversizedBytesAfter,
    Incr,
}

struct MockX11Server {
    _dir: TempDirGuard,
    socket_path: String,
    xauth_path: String,
    state: Arc<Mutex<MockState>>,
    atoms: Arc<Mutex<BTreeMap<String, u32>>>,
    queued_events: Arc<Mutex<Vec<[u8; 32]>>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn unique_temp_dir(label: &str) -> TempDirGuard {
    use std::sync::atomic::AtomicUsize;
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "forma-x11-{label}-{}-{nanos}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    TempDirGuard(dir)
}

fn encode_xauth_file(
    family: u16,
    addr: &[u8],
    display: &[u8],
    name: &[u8],
    data: &[u8],
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&family.to_be_bytes());
    for field in [addr, display, name, data] {
        out.extend_from_slice(&(field.len() as u16).to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}

fn pad4(len: usize) -> usize {
    (4 - (len % 4)) % 4
}

fn read_exact_retry(
    stream: &mut UnixStream,
    buf: &mut [u8],
    stop: &AtomicBool,
    queued: Option<&Mutex<Vec<[u8; 32]>>>,
) -> bool {
    let mut off = 0;
    while off < buf.len() {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        match stream.read(&mut buf[off..]) {
            Ok(0) => return false,
            Ok(n) => off += n,
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
                if off == 0
                    && let Some(q) = queued
                {
                    flush_queued_events(stream, q);
                }
                continue;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    true
}

fn flush_queued_events(stream: &mut UnixStream, queued: &Mutex<Vec<[u8; 32]>>) {
    let pending: Vec<[u8; 32]> = {
        let mut guard = queued.lock().unwrap();
        std::mem::take(&mut *guard)
    };
    for ev in pending {
        let _ = stream.write_all(&ev);
    }
}

fn build_setup_success(cfg: &MockConfig) -> Vec<u8> {
    let vendor = b"FormaMockX11";
    let mut body = Vec::new();
    body.extend_from_slice(&11_00_00u32.to_le_bytes()); // release
    body.extend_from_slice(&0x0040_0000u32.to_le_bytes()); // resource_id_base
    body.extend_from_slice(&0x001F_FFFFu32.to_le_bytes()); // resource_id_mask
    body.extend_from_slice(&256u32.to_le_bytes()); // motion_buffer_size
    body.extend_from_slice(&(vendor.len() as u16).to_le_bytes());
    body.extend_from_slice(&cfg.max_request_words.to_le_bytes());
    body.push(1); // num screens
    body.push(1); // num formats
    body.push(0); // LSBFirst
    body.push(0); // bitmap bit order
    body.push(32); // scanline unit
    body.push(32); // scanline pad
    body.push(8); // min keycode
    body.push(255); // max keycode
    body.extend_from_slice(&[0u8; 4]);
    body.extend_from_slice(vendor);
    body.resize(body.len() + pad4(vendor.len()), 0);
    // FORMAT: depth 24, bpp 32, scanline_pad 32
    body.extend_from_slice(&[24, 32, 32, 0, 0, 0, 0, 0]);
    // SCREEN 0
    body.extend_from_slice(&1u32.to_le_bytes()); // root window
    body.extend_from_slice(&2u32.to_le_bytes()); // default colormap
    body.extend_from_slice(&0x00FF_FFFFu32.to_le_bytes()); // white
    body.extend_from_slice(&0u32.to_le_bytes()); // black
    body.extend_from_slice(&0u32.to_le_bytes()); // input masks
    body.extend_from_slice(&1024u16.to_le_bytes()); // width px
    body.extend_from_slice(&768u16.to_le_bytes()); // height px
    body.extend_from_slice(&271u16.to_le_bytes()); // width mm (~96 dpi)
    body.extend_from_slice(&203u16.to_le_bytes()); // height mm
    body.extend_from_slice(&1u16.to_le_bytes()); // min installed maps
    body.extend_from_slice(&1u16.to_le_bytes()); // max installed maps
    body.extend_from_slice(&0x21u32.to_le_bytes()); // root visual
    body.push(0); // backing stores
    body.push(0); // save unders
    body.push(24); // root depth
    body.push(1); // allowed depths len
    // DEPTH 24 with 1 TrueColor visual
    body.push(24);
    body.push(0);
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&0u32.to_le_bytes());
    // VISUALTYPE
    body.extend_from_slice(&0x21u32.to_le_bytes()); // visual id
    body.push(4); // TrueColor
    body.push(8); // bits_per_rgb_value
    body.extend_from_slice(&256u16.to_le_bytes()); // colormap_entries
    body.extend_from_slice(&0x00FF_0000u32.to_le_bytes()); // red_mask
    body.extend_from_slice(&0x0000_FF00u32.to_le_bytes()); // green_mask
    body.extend_from_slice(&0x0000_00FFu32.to_le_bytes()); // blue_mask
    body.extend_from_slice(&0u32.to_le_bytes());

    let mut resp = Vec::with_capacity(8 + body.len());
    resp.push(1); // success
    resp.push(0);
    resp.extend_from_slice(&11u16.to_le_bytes());
    resp.extend_from_slice(&0u16.to_le_bytes());
    resp.extend_from_slice(&((body.len() / 4) as u16).to_le_bytes());
    resp.extend_from_slice(&body);
    resp
}

impl MockX11Server {
    fn start(cfg: MockConfig) -> Self {
        let dir = unique_temp_dir("mock");
        let socket_path = dir.0.join("X99").to_string_lossy().into_owned();
        let xauth_path = dir.0.join("Xauthority").to_string_lossy().into_owned();
        let auth_bytes = encode_xauth_file(65535, &[], b"99", b"MIT-MAGIC-COOKIE-1", &TEST_COOKIE);
        std::fs::write(&xauth_path, auth_bytes).unwrap();

        let listener = UnixListener::bind(&socket_path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let state = Arc::new(Mutex::new(MockState::default()));
        let atoms_shared = Arc::new(Mutex::new(BTreeMap::from([
            ("ATOM".to_owned(), 4u32),
            ("CARDINAL".to_owned(), 6u32),
            ("STRING".to_owned(), 31u32),
            ("WINDOW".to_owned(), 33u32),
        ])));
        let stop = Arc::new(AtomicBool::new(false));
        let queued_events = cfg.queued_events.clone();

        let st = state.clone();
        let atoms_map = atoms_shared.clone();
        let stop_flag = stop.clone();
        let join = std::thread::spawn(move || {
            let stream = loop {
                if stop_flag.load(Ordering::Relaxed) {
                    return;
                }
                match listener.accept() {
                    Ok((s, _)) => break s,
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => return,
                }
            };
            let mut stream = stream;
            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_millis(5)));

            // Setup request
            let mut hdr = [0u8; 12];
            if !read_exact_retry(&mut stream, &mut hdr, &stop_flag, None) {
                return;
            }
            let auth_name_len = u16::from_le_bytes([hdr[6], hdr[7]]) as usize;
            let auth_data_len = u16::from_le_bytes([hdr[8], hdr[9]]) as usize;
            let mut auth_name = vec![0u8; auth_name_len + pad4(auth_name_len)];
            let mut auth_data = vec![0u8; auth_data_len + pad4(auth_data_len)];
            if !read_exact_retry(&mut stream, &mut auth_name, &stop_flag, None)
                || !read_exact_retry(&mut stream, &mut auth_data, &stop_flag, None)
            {
                return;
            }
            if let Some(expected) = &cfg.expect_cookie {
                let name_ok = &auth_name[..auth_name_len] == b"MIT-MAGIC-COOKIE-1";
                let data_ok = &auth_data[..auth_data_len] == expected.as_slice();
                if !name_ok || !data_ok {
                    let msg = b"auth failed";
                    let mut resp = vec![0u8, msg.len() as u8, 11, 0, 0, 0];
                    let total_words = (msg.len() + pad4(msg.len())) / 4;
                    resp.extend_from_slice(&(total_words as u16).to_le_bytes());
                    resp.extend_from_slice(msg);
                    resp.resize(resp.len() + pad4(msg.len()), 0);
                    let _ = stream.write_all(&resp);
                    return;
                }
            }
            st.lock().unwrap().auth_ok = true;
            let setup = build_setup_success(&cfg);
            if stream.write_all(&setup).is_err() {
                return;
            }

            let mut atom_names: BTreeMap<u32, String> = atoms_map
                .lock()
                .unwrap()
                .iter()
                .map(|(k, v)| (*v, k.clone()))
                .collect();
            let mut next_atom = 100u32;
            let mut seq = 0u16;
            let randr_major = 140u8;
            let mut get_prop_calls = 0usize;

            loop {
                flush_queued_events(&mut stream, &cfg.queued_events);
                let mut req_hdr = [0u8; 4];
                if !read_exact_retry(
                    &mut stream,
                    &mut req_hdr,
                    &stop_flag,
                    Some(&cfg.queued_events),
                ) {
                    return;
                }
                let opcode = req_hdr[0];
                let data0 = req_hdr[1];
                let len_words = u16::from_le_bytes([req_hdr[2], req_hdr[3]]) as usize;
                if len_words == 0 {
                    return;
                }
                let mut payload = vec![0u8; (len_words - 1) * 4];
                if !read_exact_retry(&mut stream, &mut payload, &stop_flag, None) {
                    return;
                }
                seq = seq.wrapping_add(1);

                match opcode {
                    1 => {
                        // CreateWindow
                        let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        let w = u16::from_le_bytes(payload[12..14].try_into().unwrap());
                        let h = u16::from_le_bytes(payload[14..16].try_into().unwrap());
                        st.lock().unwrap().created_windows.push((wid, w, h));
                    }
                    4 => {
                        let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        st.lock().unwrap().destroyed_windows.push(wid);
                    }
                    8 => {
                        let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        st.lock().unwrap().mapped_windows.push(wid);
                    }
                    12 => {
                        // ConfigureWindow
                        let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        let mask = u16::from_le_bytes(payload[4..6].try_into().unwrap());
                        let mut off = 8;
                        let mut w = 0u16;
                        let mut h = 0u16;
                        if (mask & 0x0001) != 0 {
                            off += 4;
                        }
                        if (mask & 0x0002) != 0 {
                            off += 4;
                        }
                        if (mask & 0x0004) != 0 && off + 4 <= payload.len() {
                            w = u32::from_le_bytes(payload[off..off + 4].try_into().unwrap())
                                as u16;
                            off += 4;
                        }
                        if (mask & 0x0008) != 0 && off + 4 <= payload.len() {
                            h = u32::from_le_bytes(payload[off..off + 4].try_into().unwrap())
                                as u16;
                        }
                        st.lock().unwrap().configured_sizes.push((wid, w, h));
                    }
                    16 => {
                        // InternAtom
                        let name_len = u16::from_le_bytes([payload[0], payload[1]]) as usize;
                        let name = String::from_utf8_lossy(&payload[4..4 + name_len]).into_owned();
                        let atom = {
                            let mut guard = atoms_map.lock().unwrap();
                            *guard.entry(name.clone()).or_insert_with(|| {
                                let id = next_atom;
                                next_atom += 1;
                                atom_names.insert(id, name);
                                id
                            })
                        };
                        let mut rep = [0u8; 32];
                        rep[0] = 1;
                        rep[2..4].copy_from_slice(&seq.to_le_bytes());
                        rep[8..12].copy_from_slice(&atom.to_le_bytes());
                        let _ = stream.write_all(&rep);
                    }
                    18 => {
                        // ChangeProperty
                        let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        let prop = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                        let format = payload[12];
                        let units =
                            u32::from_le_bytes(payload[16..20].try_into().unwrap()) as usize;
                        let byte_len = units * (usize::from(format) / 8);
                        let data = payload[20..20 + byte_len].to_vec();
                        let prop_name = atom_names.get(&prop).cloned().unwrap_or_default();
                        let mut guard = st.lock().unwrap();
                        if prop_name == "FORMA_CLIPBOARD" || prop_name == "CLIP_REPLY" {
                            if data0 == 2 {
                                guard.clipboard_bytes.extend_from_slice(&data);
                            } else {
                                guard.clipboard_bytes = data.clone();
                            }
                        }
                        guard
                            .change_property_modes
                            .push((prop_name.clone(), data0, data.len()));
                        guard.changed_properties.push((wid, prop_name, data));
                    }
                    20 => {
                        // GetProperty
                        let prop = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                        let long_offset = u32::from_le_bytes(payload[12..16].try_into().unwrap());
                        let prop_name = atom_names.get(&prop).cloned().unwrap_or_default();
                        let (utf8_atom, incr_atom) = {
                            let guard = atoms_map.lock().unwrap();
                            (
                                *guard.get("UTF8_STRING").unwrap_or(&31),
                                *guard.get("INCR").unwrap_or(&200),
                            )
                        };
                        let (val_type, bytes_after, data) = if prop_name == "INCR" {
                            (incr_atom, 0u32, vec![0u8; 4])
                        } else {
                            match &cfg.get_property_mode {
                                GetPropertyMode::Normal => {
                                    let bytes = if prop_name == "FORMA_XDND" {
                                        b"file:///tmp/a%20b.txt\r\n# comment\r\n".to_vec()
                                    } else {
                                        st.lock().unwrap().clipboard_bytes.clone()
                                    };
                                    (utf8_atom, 0u32, bytes)
                                }
                                GetPropertyMode::TwoChunks { part1, part2 } => {
                                    get_prop_calls += 1;
                                    if long_offset == 0 && get_prop_calls == 1 {
                                        (utf8_atom, part2.len() as u32, part1.clone())
                                    } else {
                                        (utf8_atom, 0u32, part2.clone())
                                    }
                                }
                                GetPropertyMode::UnalignedChunk { chunk, bytes_after } => {
                                    (utf8_atom, *bytes_after, chunk.clone())
                                }
                                GetPropertyMode::OversizedBytesAfter => (
                                    utf8_atom,
                                    (MAX_CLIPBOARD_BYTES + 64) as u32,
                                    b"abc".to_vec(),
                                ),
                                GetPropertyMode::Incr => (incr_atom, 0u32, vec![0u8; 4]),
                            }
                        };
                        let padded_len = data.len() + pad4(data.len());
                        let mut rep = vec![0u8; 32 + padded_len];
                        rep[0] = 1;
                        rep[1] = if val_type == incr_atom { 32 } else { 8 };
                        rep[2..4].copy_from_slice(&seq.to_le_bytes());
                        rep[4..8].copy_from_slice(&((padded_len / 4) as u32).to_le_bytes());
                        rep[8..12].copy_from_slice(&val_type.to_le_bytes());
                        rep[12..16].copy_from_slice(&bytes_after.to_le_bytes());
                        let units = if val_type == incr_atom {
                            1u32
                        } else {
                            data.len() as u32
                        };
                        rep[16..20].copy_from_slice(&units.to_le_bytes());
                        rep[32..32 + data.len()].copy_from_slice(&data);
                        let _ = stream.write_all(&rep);
                    }
                    22 => {
                        // SetSelectionOwner
                        let owner = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        let sel = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                        let name = atom_names.get(&sel).cloned().unwrap_or_default();
                        st.lock().unwrap().selection_owner = Some((owner, name));
                    }
                    24 => {
                        // ConvertSelection
                        let req_win = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        let sel = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                        let target = u32::from_le_bytes(payload[8..12].try_into().unwrap());
                        let prop = u32::from_le_bytes(payload[12..16].try_into().unwrap());
                        let sel_name = atom_names.get(&sel).cloned().unwrap_or_default();
                        let target_name = atom_names.get(&target).cloned().unwrap_or_default();
                        if cfg.drop_incr_target.as_deref() == Some(target_name.as_str())
                            && sel_name == "XdndSelection"
                        {
                            let incr_prop = *atoms_map.lock().unwrap().get("INCR").unwrap_or(&200);
                            let mut ev = [0u8; 32];
                            ev[0] = 31;
                            ev[8..12].copy_from_slice(&req_win.to_le_bytes());
                            ev[12..16].copy_from_slice(&sel.to_le_bytes());
                            ev[16..20].copy_from_slice(&target.to_le_bytes());
                            ev[20..24].copy_from_slice(&incr_prop.to_le_bytes());
                            let _ = stream.write_all(&ev);
                        } else if cfg.forward_selection_request && sel_name == "CLIPBOARD" {
                            let mut ev = [0u8; 32];
                            ev[0] = 30; // SelectionRequest
                            ev[8..12].copy_from_slice(&req_win.to_le_bytes());
                            ev[12..16].copy_from_slice(&req_win.to_le_bytes());
                            ev[16..20].copy_from_slice(&sel.to_le_bytes());
                            ev[20..24].copy_from_slice(&target.to_le_bytes());
                            ev[24..28].copy_from_slice(&prop.to_le_bytes());
                            let _ = stream.write_all(&ev);
                        } else {
                            let mut ev = [0u8; 32];
                            ev[0] = 31; // SelectionNotify
                            ev[8..12].copy_from_slice(&req_win.to_le_bytes());
                            ev[12..16].copy_from_slice(&sel.to_le_bytes());
                            ev[16..20].copy_from_slice(&target.to_le_bytes());
                            ev[20..24].copy_from_slice(&prop.to_le_bytes());
                            let _ = stream.write_all(&ev);
                        }
                    }
                    25 => {
                        // SendEvent
                        let ev = &payload[8..40];
                        let code = ev[0] & 0x7F;
                        if code == 31 {
                            st.lock().unwrap().selection_notify_sent = true;
                            if cfg.forward_selection_request {
                                let _ = stream.write_all(ev);
                            }
                        } else if code == 33 {
                            let msg_type = u32::from_le_bytes(ev[8..12].try_into().unwrap());
                            let name = atom_names.get(&msg_type).cloned().unwrap_or_default();
                            if name == "XdndStatus" {
                                let flags = u32::from_le_bytes(ev[16..20].try_into().unwrap());
                                st.lock().unwrap().xdnd_status_accepted = Some((flags & 1) != 0);
                            } else if name == "XdndFinished" {
                                let mut guard = st.lock().unwrap();
                                guard.xdnd_finished_sent = true;
                                guard.xdnd_finished_count += 1;
                            }
                        }
                    }
                    43 => {
                        // GetInputFocus (sync barrier)
                        flush_queued_events(&mut stream, &cfg.queued_events);
                        let mut rep = [0u8; 32];
                        rep[0] = 1;
                        rep[2..4].copy_from_slice(&seq.to_le_bytes());
                        rep[8..12].copy_from_slice(&1u32.to_le_bytes());
                        let _ = stream.write_all(&rep);
                    }
                    60 => {
                        let gc = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        st.lock().unwrap().freed_gcs.push(gc);
                    }
                    72 => {
                        // PutImage
                        let width = u16::from_le_bytes(payload[8..10].try_into().unwrap());
                        let height = u16::from_le_bytes(payload[10..12].try_into().unwrap());
                        let dst_x = i16::from_le_bytes(payload[12..14].try_into().unwrap());
                        let dst_y = i16::from_le_bytes(payload[14..16].try_into().unwrap());
                        let data_len = usize::from(width) * usize::from(height) * 4;
                        let data = payload[20..20 + data_len.min(payload.len() - 20)].to_vec();
                        st.lock().unwrap().put_images.push(PutImageRecord {
                            width,
                            height,
                            dst_x,
                            dst_y,
                            data,
                        });
                    }
                    98 => {
                        // QueryExtension
                        let name_len = u16::from_le_bytes([payload[0], payload[1]]) as usize;
                        let name = String::from_utf8_lossy(&payload[4..4 + name_len]);
                        let mut rep = [0u8; 32];
                        rep[0] = 1;
                        rep[2..4].copy_from_slice(&seq.to_le_bytes());
                        if name == "RANDR" && cfg.randr_present {
                            rep[8] = 1; // present
                            rep[9] = randr_major;
                            rep[10] = 90;
                            rep[11] = 140;
                        } else if name == "MIT-SHM"
                            && let Some(first_ev) = cfg.shm_first_event
                        {
                            rep[8] = 1; // present
                            rep[9] = 130;
                            rep[10] = first_ev;
                            rep[11] = 128;
                        }
                        let _ = stream.write_all(&rep);
                    }
                    101 => {
                        // GetKeyboardMapping
                        let first = payload[0];
                        let count = usize::from(payload[1]);
                        let mut body = vec![0u8; count * 4];
                        for i in 0..count {
                            let kc = first.saturating_add(i as u8);
                            let sym = cfg.keyboard_map.get(&kc).copied().unwrap_or(0);
                            body[i * 4..i * 4 + 4].copy_from_slice(&sym.to_le_bytes());
                        }
                        let mut rep = vec![0u8; 32 + body.len()];
                        rep[0] = 1;
                        rep[1] = 1; // keysyms per keycode
                        rep[2..4].copy_from_slice(&seq.to_le_bytes());
                        rep[4..8].copy_from_slice(&(count as u32).to_le_bytes());
                        rep[32..].copy_from_slice(&body);
                        let _ = stream.write_all(&rep);
                    }
                    op if op == randr_major => {
                        match data0 {
                            0 => {
                                // QueryVersion
                                let mut rep = [0u8; 32];
                                rep[0] = 1;
                                rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                rep[8..12].copy_from_slice(&1u32.to_le_bytes());
                                rep[12..16].copy_from_slice(&5u32.to_le_bytes());
                                let _ = stream.write_all(&rep);
                            }
                            8 | 25 => {
                                // GetScreenResources / Current
                                let mut rep = vec![0u8; 40];
                                rep[0] = 1;
                                rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                rep[4..8].copy_from_slice(&2u32.to_le_bytes()); // 1 crtc + 1 output
                                rep[16..18].copy_from_slice(&1u16.to_le_bytes()); // num crtcs
                                rep[18..20].copy_from_slice(&1u16.to_le_bytes()); // num outputs
                                rep[32..36].copy_from_slice(&10u32.to_le_bytes()); // crtc id
                                rep[36..40].copy_from_slice(&20u32.to_le_bytes()); // output id
                                let _ = stream.write_all(&rep);
                            }
                            9 => {
                                // GetOutputInfo
                                let mut rep = [0u8; 36];
                                rep[0] = 1;
                                rep[1] = 0; // success
                                rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                rep[4..8].copy_from_slice(&1u32.to_le_bytes());
                                rep[12..16].copy_from_slice(&10u32.to_le_bytes()); // crtc id
                                rep[16..20].copy_from_slice(&cfg.randr_mm_w.to_le_bytes());
                                rep[20..24].copy_from_slice(&100u32.to_le_bytes());
                                rep[24] = 0; // connected
                                let _ = stream.write_all(&rep);
                            }
                            20 => {
                                // GetCrtcInfo
                                let mut rep = [0u8; 32];
                                rep[0] = 1;
                                rep[1] = 0;
                                rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                rep[16..18].copy_from_slice(&cfg.randr_crtc_w.to_le_bytes());
                                rep[18..20].copy_from_slice(&1080u16.to_le_bytes());
                                let _ = stream.write_all(&rep);
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        });

        Self {
            _dir: dir,
            socket_path,
            xauth_path,
            state,
            atoms: atoms_shared,
            queued_events,
            stop,
            join: Some(join),
        }
    }

    fn push_event_and_sync(&self, ev: [u8; 32]) {
        self.queued_events.lock().unwrap().push(ev);
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !self.queued_events.lock().unwrap().is_empty() && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    fn atom(&self, name: &str) -> u32 {
        self.atoms.lock().unwrap()[name]
    }

    fn connect(&self) -> X11Surface {
        X11Surface::connect(X11DisplayConfig {
            display: Some(self.socket_path.clone()),
            xauthority_path: Some(self.xauth_path.clone()),
            client_side_decorations: true,
        })
        .unwrap()
    }
}

impl Drop for MockX11Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn default_mock_config() -> MockConfig {
    let mut keyboard_map = BTreeMap::new();
    keyboard_map.insert(45, u32::from(b'k'));
    keyboard_map.insert(23, 0xFF09); // Tab
    MockConfig {
        expect_cookie: Some(TEST_COOKIE.to_vec()),
        max_request_words: 65535,
        randr_present: true,
        // 1920 px / 254 mm * 25.4 = 192.0 DPI -> 2.0 scale factor
        randr_crtc_w: 1920,
        randr_mm_w: 254,
        shm_first_event: None,
        get_property_mode: GetPropertyMode::Normal,
        queued_events: Arc::new(Mutex::new(Vec::new())),
        keyboard_map,
        forward_selection_request: false,
        drop_incr_target: None,
    }
}

fn make_rgba(width: u32, height: u32, r: u8, g: u8, b: u8, a: u8) -> Arc<PixelBuffer> {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for _ in 0..(width * height) {
        rgba.extend_from_slice(&[r, g, b, a]);
    }
    Arc::new(PixelBuffer {
        width,
        height,
        rgba,
    })
}

#[test]
fn x11_window_present_resize_and_clipboard_roundtrip() {
    let server = MockX11Server::start(default_mock_config());
    let mut x11 = server.connect();
    assert!(server.state.lock().unwrap().auth_ok);
    assert!((x11.display_scale_factor() - 2.0).abs() < 0.01);
    assert!(
        x11.capabilities()
            .contains(PlatformCapabilities::PRESENT_PIXELS)
    );
    assert!(
        x11.capabilities()
            .contains(PlatformCapabilities::MULTI_WINDOW)
    );
    assert!(x11.capabilities().contains(PlatformCapabilities::CLIPBOARD));

    // No open window -> clipboard write/read returns InvalidOperation.
    assert!(matches!(
        x11.set_clipboard_text(true, "x"),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert!(matches!(
        x11.request_clipboard_text(),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert!(matches!(
        x11.set_clipboard_text(false, "x"),
        Err(FormaError::CapabilityDenied { .. })
    ));

    let id = x11.open(&WindowSpec::new("Forma X11", 64, 48)).unwrap();
    assert_eq!(
        <X11Surface as Surface>::size(&x11, id),
        Some(Size {
            width: 64.0,
            height: 48.0
        })
    );
    assert_eq!(
        <X11Surface as PresentTarget>::size(&x11, id),
        Some(Size {
            width: 128.0,
            height: 96.0
        })
    );
    let wid = {
        let st = server.state.lock().unwrap();
        assert_eq!(st.created_windows[0].1, 128);
        assert_eq!(st.created_windows[0].2, 96);
        assert!(st.mapped_windows.contains(&st.created_windows[0].0));
        let props: Vec<&str> = st.changed_properties.iter().map(|p| p.1.as_str()).collect();
        for required in [
            "WM_PROTOCOLS",
            "_NET_WM_NAME",
            "_MOTIF_WM_HINTS",
            "XdndAware",
        ] {
            assert!(
                props.contains(&required),
                "missing property {required} in {props:?}"
            );
        }
        st.created_windows[0].0
    };

    // Mismatched physical dimensions rejected with CapabilityDenied.
    assert!(matches!(
        x11.present_frame(
            id,
            PresentFrame::CpuPixels {
                pixels: make_rgba(64, 48, 10, 20, 30, 255),
                damage: Vec::new(),
            },
        ),
        Err(FormaError::CapabilityDenied { .. })
    ));

    // Full frame then partial 1-rect damage frame.
    let full = x11
        .present_frame(
            id,
            PresentFrame::CpuPixels {
                pixels: make_rgba(128, 96, 10, 20, 30, 128),
                damage: Vec::new(),
            },
        )
        .unwrap();
    assert_eq!(full, PresentOutcome::PresentedFull);

    let partial = x11
        .present_frame(
            id,
            PresentFrame::CpuPixels {
                pixels: make_rgba(128, 96, 11, 22, 33, 255),
                damage: vec![Rect {
                    x: 4.0,
                    y: 5.0,
                    width: 6.0,
                    height: 3.0,
                }],
            },
        )
        .unwrap();
    assert_eq!(partial, PresentOutcome::PresentedPartial { rects: 1 });
    let _ = x11.request_clipboard_text();
    {
        let st = server.state.lock().unwrap();
        let last = st.put_images.last().unwrap();
        assert_eq!(
            (last.dst_x, last.dst_y, last.width, last.height),
            (4, 5, 6, 3)
        );
        assert_eq!(last.data.len(), 6 * 3 * 4);
        // RGBA (11, 22, 33) -> opaque BGRX (33, 22, 11, 255)
        assert_eq!(&last.data[0..4], &[33, 22, 11, 255]);
    }

    // Resize via ConfigureNotify(256, 192) -> logical 128x96 @ 2.0.
    let mut cfg_ev = [0u8; 32];
    cfg_ev[0] = 22;
    cfg_ev[4..8].copy_from_slice(&wid.to_le_bytes());
    cfg_ev[8..12].copy_from_slice(&wid.to_le_bytes());
    cfg_ev[20..22].copy_from_slice(&256u16.to_le_bytes());
    cfg_ev[22..24].copy_from_slice(&192u16.to_le_bytes());
    server.push_event_and_sync(cfg_ev);
    let events = x11.poll();
    assert!(events.contains(&ShellEvent::Resized {
        id,
        width: 128,
        height: 96,
        scale_factor: 2.0,
    }));
    assert_eq!(
        <X11Surface as Surface>::size(&x11, id),
        Some(Size {
            width: 128.0,
            height: 96.0
        })
    );
    assert_eq!(
        <X11Surface as PresentTarget>::size(&x11, id),
        Some(Size {
            width: 256.0,
            height: 192.0
        })
    );

    // Clipboard round-trip: own -> SelectionRequest -> ChangeProperty + SelectionNotify -> ConvertSelection read.
    x11.set_clipboard_text(true, "hello-x11").unwrap();
    let clip_atom = server.atom("CLIPBOARD");
    let utf8_atom = server.atom("UTF8_STRING");
    let prop_atom = server.atom("FORMA_CLIPBOARD");
    let mut sel_req = [0u8; 32];
    sel_req[0] = 30; // SelectionRequest
    sel_req[8..12].copy_from_slice(&wid.to_le_bytes());
    sel_req[12..16].copy_from_slice(&wid.to_le_bytes());
    sel_req[16..20].copy_from_slice(&clip_atom.to_le_bytes());
    sel_req[20..24].copy_from_slice(&utf8_atom.to_le_bytes());
    sel_req[24..28].copy_from_slice(&prop_atom.to_le_bytes());
    server.push_event_and_sync(sel_req);
    let _ = x11.poll();
    assert_eq!(
        server.state.lock().unwrap().selection_owner,
        Some((wid, "CLIPBOARD".to_owned()))
    );
    x11.set_decorations(id, false).unwrap();
    x11.set_wm_state(id, super::X11WmState::Maximized, true)
        .unwrap();
    let read_back = x11.request_clipboard_text().unwrap();
    assert_eq!(read_back.as_deref(), Some("hello-x11"));
    {
        let st = server.state.lock().unwrap();
        assert!(
            st.selection_notify_sent,
            "SelectionNotify must be sent for SelectionRequest"
        );
        assert_eq!(st.clipboard_bytes, b"hello-x11");
    }

    // Verify clean close frees GC and destroys window.
    x11.close(id).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    loop {
        let st = server.state.lock().unwrap();
        if st.destroyed_windows.contains(&wid) && !st.freed_gcs.is_empty() {
            break;
        }
        drop(st);
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let st = server.state.lock().unwrap();
    assert!(st.destroyed_windows.contains(&wid));
    assert!(!st.freed_gcs.is_empty());
}

#[test]
fn x11_put_image_chunks_rows_and_wide_single_rows() {
    let mut cfg = default_mock_config();
    cfg.max_request_words = 128; // 512 bytes
    cfg.randr_present = false;
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let id = x11.open(&WindowSpec::new("Chunk", 16, 16)).unwrap();

    // Wait: setup screen fallback is 1024 px / 271 mm * 25.4 ≈ 96 DPI -> 1.0x.
    let out = x11
        .present_frame(
            id,
            PresentFrame::CpuPixels {
                pixels: make_rgba(16, 16, 1, 2, 3, 255),
                damage: Vec::new(),
            },
        )
        .unwrap();
    assert_eq!(out, PresentOutcome::PresentedFull);
    // Sync barrier ensures mock processed all queued PutImage requests.
    let _ = x11.request_clipboard_text();
    {
        let st = server.state.lock().unwrap();
        assert!(
            st.put_images.len() >= 3,
            "expected >= 3 row-banded PutImage chunks, got {}",
            st.put_images.len()
        );
        let covered_rows: u32 = st.put_images.iter().map(|r| u32::from(r.height)).sum();
        assert_eq!(covered_rows, 16);
    }

    // All-clipped / NaN damage returns SkippedStatic without issuing PutImage.
    let before = server.state.lock().unwrap().put_images.len();
    let skipped = x11
        .present_frame(
            id,
            PresentFrame::CpuPixels {
                pixels: make_rgba(16, 16, 4, 5, 6, 255),
                damage: vec![
                    Rect {
                        x: f32::NAN,
                        y: 0.0,
                        width: 4.0,
                        height: 4.0,
                    },
                    Rect {
                        x: 99.0,
                        y: 99.0,
                        width: 4.0,
                        height: 4.0,
                    },
                ],
            },
        )
        .unwrap();
    assert_eq!(skipped, PresentOutcome::SkippedStatic);
    assert_eq!(server.state.lock().unwrap().put_images.len(), before);

    // Wide single row exceeding max_bytes (64 bytes max, 32 px wide = 128 bytes/row).
    let mut wide_cfg = default_mock_config();
    wide_cfg.max_request_words = 16; // 64 bytes -> header 24 + 40 bytes (10 px/tile)
    wide_cfg.randr_present = false;
    let wide_server = MockX11Server::start(wide_cfg);
    let mut wide_x11 = wide_server.connect();
    let wid2 = wide_x11.open(&WindowSpec::new("Wide", 32, 1)).unwrap();
    let wide_out = wide_x11
        .present_frame(
            wid2,
            PresentFrame::CpuPixels {
                pixels: make_rgba(32, 1, 7, 8, 9, 255),
                damage: Vec::new(),
            },
        )
        .unwrap();
    assert_eq!(wide_out, PresentOutcome::PresentedFull);
    let _ = wide_x11.request_clipboard_text();
    let tiles = wide_server.state.lock().unwrap().put_images.clone();
    assert!(
        tiles.len() >= 4,
        "expected horizontal tiling, got {}",
        tiles.len()
    );
    let total_w: u32 = tiles.iter().map(|t| u32::from(t.width)).sum();
    assert_eq!(total_w, 32);
    assert!(tiles.iter().all(|t| t.height == 1));
    assert!(tiles.windows(2).all(|w| w[1].dst_x > w[0].dst_x));
}

#[test]
fn x11_missing_vulkan_falls_back_to_cpu_put_image_without_crash() {
    let mut cfg = default_mock_config();
    cfg.randr_present = false;
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let id = x11.open(&WindowSpec::new("Fallback", 8, 8)).unwrap();
    assert!(!x11.supports_scene_direct());
    assert!(matches!(
        x11.present_frame(
            id,
            PresentFrame::SceneDirect {
                scene: Arc::new(RecordedSceneFrame {
                    frame_index: 1,
                    items: Vec::new(),
                }),
                damage: Vec::new(),
                viewport: Size {
                    width: 8.0,
                    height: 8.0
                },
                scale_factor: 1.0,
            },
        ),
        Err(FormaError::CapabilityDenied { .. })
    ));
    let out = x11
        .present_frame(
            id,
            PresentFrame::CpuPixels {
                pixels: make_rgba(8, 8, 50, 60, 70, 255),
                damage: Vec::new(),
            },
        )
        .unwrap();
    assert_eq!(out, PresentOutcome::PresentedFull);
    assert!(matches!(
        x11.present_mode(),
        X11PresentMode::PutImage | X11PresentMode::MitShm
    ));
}

#[test]
fn x11_input_wm_delete_and_xdnd_uri_list_decode() {
    // Direct unit checks on input.rs & dnd.rs decoders.
    let ctrl_meta_k = decode_x11_key(u32::from(b'k'), X11_CONTROL_MASK | X11_MOD4_MASK);
    assert_eq!(ctrl_meta_k.text.as_deref(), Some("k"));
    assert_eq!(
        ctrl_meta_k.modifiers,
        KeyModifiers::from_bits(KeyModifiers::CTRL | KeyModifiers::META)
    );
    let alt_shift_tab = decode_x11_key(0xFF09, X11_MOD1_MASK | X11_SHIFT_MASK);
    assert_eq!(alt_shift_tab.key, Some(NativeKey::Tab));
    assert_eq!(
        alt_shift_tab.modifiers,
        KeyModifiers::from_bits(KeyModifiers::ALT | KeyModifiers::SHIFT)
    );
    assert_eq!(decode_x11_button(3).button, Some(PointerButton::Secondary));
    let wheel = decode_x11_button(4);
    assert!(wheel.scroll_delta_y.is_some());
    assert!(wheel.ignore_release);

    assert_eq!(
        parse_uri_list(b"file:///tmp/a%20b.txt\r\n# comment\r\nhttps://example.com/x\n"),
        vec![
            "/tmp/a b.txt".to_owned(),
            "https://example.com/x".to_owned()
        ]
    );
    assert_eq!(
        parse_uri_list(b"file:///tmp/bad%2"),
        vec!["/tmp/bad%2".to_owned()]
    );

    // Integration over mock wire for KeyPress, MotionNotify, FocusIn, ButtonRelease(4) ignored.
    let server = MockX11Server::start(default_mock_config());
    let mut x11 = server.connect();
    let id = x11.open(&WindowSpec::new("Input", 64, 48)).unwrap();
    let wid = server.state.lock().unwrap().created_windows[0].0;

    let mut ev_key = [0u8; 32];
    ev_key[0] = 2; // KeyPress
    ev_key[1] = 45; // 'k'
    ev_key[12..16].copy_from_slice(&wid.to_le_bytes());

    let mut ev_move = [0u8; 32];
    ev_move[0] = 6; // MotionNotify
    ev_move[12..16].copy_from_slice(&wid.to_le_bytes());
    ev_move[24..26].copy_from_slice(&40i16.to_le_bytes());
    ev_move[26..28].copy_from_slice(&20i16.to_le_bytes());

    let mut ev_scroll_rel = [0u8; 32];
    ev_scroll_rel[0] = 5; // ButtonRelease
    ev_scroll_rel[1] = 4; // scroll up release must be ignored
    ev_scroll_rel[12..16].copy_from_slice(&wid.to_le_bytes());

    let mut ev_focus = [0u8; 32];
    ev_focus[0] = 9; // FocusIn
    ev_focus[4..8].copy_from_slice(&wid.to_le_bytes());

    let mut ev_close = [0u8; 32];
    ev_close[0] = 33; // ClientMessage WM_DELETE_WINDOW
    ev_close[1] = 32;
    ev_close[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_close[8..12].copy_from_slice(&server.atom("WM_PROTOCOLS").to_le_bytes());
    ev_close[12..16].copy_from_slice(&server.atom("WM_DELETE_WINDOW").to_le_bytes());

    let src_win = 0x555u32;
    let mut ev_enter = [0u8; 32];
    ev_enter[0] = 33; // XdndEnter
    ev_enter[1] = 32;
    ev_enter[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_enter[8..12].copy_from_slice(&server.atom("XdndEnter").to_le_bytes());
    ev_enter[12..16].copy_from_slice(&src_win.to_le_bytes());
    ev_enter[16..20].copy_from_slice(&(5u32 << 24).to_le_bytes());
    ev_enter[20..24].copy_from_slice(&server.atom("text/uri-list").to_le_bytes());

    let mut ev_pos = [0u8; 32];
    ev_pos[0] = 33; // XdndPosition
    ev_pos[1] = 32;
    ev_pos[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_pos[8..12].copy_from_slice(&server.atom("XdndPosition").to_le_bytes());
    ev_pos[12..16].copy_from_slice(&src_win.to_le_bytes());

    let mut ev_drop = [0u8; 32];
    ev_drop[0] = 33; // XdndDrop
    ev_drop[1] = 32;
    ev_drop[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_drop[8..12].copy_from_slice(&server.atom("XdndDrop").to_le_bytes());
    ev_drop[12..16].copy_from_slice(&src_win.to_le_bytes());

    for ev in [
        ev_key,
        ev_move,
        ev_scroll_rel,
        ev_focus,
        ev_close,
        ev_enter,
        ev_pos,
    ] {
        server.queued_events.lock().unwrap().push(ev);
    }
    server.push_event_and_sync(ev_drop);
    let shell = x11.poll();
    assert!(shell.contains(&ShellEvent::TextInput {
        id,
        text: "k".to_owned(),
    }));
    assert!(shell.contains(&ShellEvent::FocusChanged { id, focused: true }));
    assert!(shell.contains(&ShellEvent::CloseRequested { id }));
    let native = x11.drain_native_events();
    assert!(native.contains(&NativeEvent::PointerMoved {
        id,
        x: 20.0,
        y: 10.0,
    }));
    assert!(
        !native
            .iter()
            .any(|e| matches!(e, NativeEvent::PointerReleased { .. }))
    );
    // Second poll picks up the SelectionNotify emitted by mock ConvertSelection(XdndSelection).
    std::thread::sleep(Duration::from_millis(20));
    let _ = x11.poll();
    let drops: Vec<X11DropEvent> = x11.drain_drop_events();
    assert_eq!(
        drops,
        vec![X11DropEvent {
            window: id,
            paths: vec!["/tmp/a b.txt".to_owned()],
        }]
    );
    // Flush via resize_window so server processes XdndFinished before assertion.
    x11.resize_window(id, 80, 60).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let st = server.state.lock().unwrap();
    assert_eq!(st.xdnd_status_accepted, Some(true));
    assert!(st.xdnd_finished_sent);
}

#[test]
fn x11_xauthority_display_parse_and_xid_alloc_edge_cases() {
    let mut auth = encode_xauth_file(256, b"myhost", b"99", b"MIT-MAGIC-COOKIE-1", &TEST_COOKIE);
    auth.extend_from_slice(&encode_xauth_file(
        65535,
        &[],
        b"1",
        b"MIT-MAGIC-COOKIE-1",
        &[9u8; 16],
    ));
    auth.extend_from_slice(&[0x00, 0x01, 0x00]); // truncated tail must not panic
    let entries = parse_xauthority_entries(&auth);
    assert_eq!(entries.len(), 2);
    assert_eq!(
        select_xauth_cookie(&entries, "99", Some("myhost")),
        Some((b"MIT-MAGIC-COOKIE-1".to_vec(), TEST_COOKIE.to_vec()))
    );
    assert!(select_xauth_cookie(&entries, "42", Some("other")).is_none());

    assert_eq!(
        parse_display_target(":99.0").unwrap().socket_path,
        "/tmp/.X11-unix/X99"
    );
    let custom = parse_display_target("/tmp/custom/X77").unwrap();
    assert_eq!(custom.display_num, "77");
    assert_eq!(custom.socket_path, "/tmp/custom/X77");
    assert!(matches!(
        parse_display_target("127.0.0.1:0"),
        Err(FormaError::CapabilityDenied { .. })
    ));
    assert!(matches!(
        parse_display_target(""),
        Err(FormaError::CapabilityDenied { .. })
    ));

    // Shifted-mask XID allocation.
    let mut idx = 0u32;
    let first = allocate_xid(0x0040_0000, 0x0000_0300, &mut idx).unwrap();
    assert_eq!(first, 0x0040_0000);
    assert_eq!(
        allocate_xid(0x0040_0000, 0x0000_0300, &mut idx).unwrap(),
        0x0040_0100
    );
    assert_eq!(
        allocate_xid(0x0040_0000, 0x0000_0300, &mut idx).unwrap(),
        0x0040_0200
    );
    assert_eq!(
        allocate_xid(0x0040_0000, 0x0000_0300, &mut idx).unwrap(),
        0x0040_0300
    );
    assert!(matches!(
        allocate_xid(0x0040_0000, 0x0000_0300, &mut idx),
        Err(FormaError::InvalidOperation { .. })
    ));
}

#[test]
fn x11_clipboard_multi_chunk_get_property_and_incr_reject() {
    let mut two_cfg = default_mock_config();
    two_cfg.get_property_mode = GetPropertyMode::TwoChunks {
        part1: b"hello-12".to_vec(),
        part2: b"world".to_vec(),
    };
    let s1 = MockX11Server::start(two_cfg);
    let mut x1 = s1.connect();
    let _ = x1.open(&WindowSpec::new("Clip2", 16, 16)).unwrap();
    assert_eq!(
        x1.request_clipboard_text().unwrap().as_deref(),
        Some("hello-12world")
    );

    let mut ov_cfg = default_mock_config();
    ov_cfg.get_property_mode = GetPropertyMode::OversizedBytesAfter;
    let s2 = MockX11Server::start(ov_cfg);
    let mut x2 = s2.connect();
    let _ = x2.open(&WindowSpec::new("ClipOv", 16, 16)).unwrap();
    assert!(matches!(
        x2.request_clipboard_text(),
        Err(FormaError::InvalidOperation { .. })
    ));

    let mut incr_cfg = default_mock_config();
    incr_cfg.get_property_mode = GetPropertyMode::Incr;
    let s3 = MockX11Server::start(incr_cfg);
    let mut x3 = s3.connect();
    let _ = x3.open(&WindowSpec::new("ClipIncr", 16, 16)).unwrap();
    assert!(matches!(
        x3.request_clipboard_text(),
        Err(FormaError::CapabilityDenied { .. })
    ));
}

#[test]
#[ignore = "requires live Xvfb DISPLAY (run via xvfb-run -a ... -- --ignored x11_live_xvfb_smoke)"]
fn x11_live_xvfb_smoke() {
    let mut x11 = X11Surface::connect(X11DisplayConfig::default()).unwrap();
    let id = x11.open(&WindowSpec::new("Forma Xvfb", 64, 48)).unwrap();
    let phys = <X11Surface as PresentTarget>::size(&x11, id).unwrap();
    let w = phys.width.round() as u32;
    let h = phys.height.round() as u32;
    let outcome = x11
        .present_frame(
            id,
            PresentFrame::CpuPixels {
                pixels: make_rgba(w, h, 32, 128, 224, 255),
                damage: Vec::new(),
            },
        )
        .unwrap();
    assert_eq!(outcome, PresentOutcome::PresentedFull);
    assert!(matches!(
        x11.present_mode(),
        X11PresentMode::MitShm | X11PresentMode::PutImage
    ));
    x11.resize_window(id, 96, 72).unwrap();
    let _ = x11.poll();
    x11.set_clipboard_text(true, "xvfb-clip-ok").unwrap();
    let got = x11.request_clipboard_text().unwrap();
    assert_eq!(got.as_deref(), Some("xvfb-clip-ok"));
    x11.close(id).unwrap();
}

#[test]
fn x11_shm_multi_rect_completion_waits_for_all_events_and_accounts_partial_send() {
    use super::wire::send_shm_rects_counted;
    use std::time::Instant;

    let mut cfg = default_mock_config();
    cfg.shm_first_event = Some(65);
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let _ = x11.open(&WindowSpec::new("ShmCount", 16, 16)).unwrap();

    let make_shm_ev = |seg: u32| {
        let mut ev = [0u8; 32];
        ev[0] = 65; // ShmCompletion
        ev[12..16].copy_from_slice(&seg.to_le_bytes());
        ev
    };

    // Deliver only 2 of 3 completions for 0x42 plus 1 unrelated completion for 0x99.
    {
        let mut q = server.queued_events.lock().unwrap();
        q.push(make_shm_ev(0x42));
        q.push(make_shm_ev(0x99));
    }
    server.push_event_and_sync(make_shm_ev(0x42));

    let remaining =
        x11.conn_mut()
            .wait_shm_completion(0x42, 3, Instant::now() + Duration::from_millis(50));
    assert_eq!(
        remaining, 1,
        "must not clear in_flight_events while 3rd ShmCompletion is outstanding"
    );

    // Unrelated 0x99 completion must have been preserved via deferred requeue.
    let preserved = x11
        .conn_mut()
        .pop_event()
        .expect("unrelated ShmCompletion lost");
    assert_eq!(preserved[0], 65);
    assert_eq!(
        u32::from_le_bytes(preserved[12..16].try_into().unwrap()),
        0x99
    );

    // Delivering the 3rd matching completion clears remaining to 0.
    server.push_event_and_sync(make_shm_ev(0x42));
    assert_eq!(
        x11.conn_mut().wait_shm_completion(
            0x42,
            remaining,
            Instant::now() + Duration::from_secs(1)
        ),
        0
    );

    // Mid-loop partial send failure preserves exact count of rects already written.
    let rects = [(0, 0, 4, 4), (4, 0, 8, 4), (8, 0, 12, 4)];
    let mut in_flight = 0usize;
    let mut attempt = 0usize;
    let res = send_shm_rects_counted(&rects, &mut in_flight, |_| {
        attempt += 1;
        if attempt == 3 {
            Err(FormaError::InvalidOperation {
                reason: "simulated socket write error on rect 3".to_owned(),
            })
        } else {
            Ok(())
        }
    });
    assert!(matches!(res, Err(FormaError::InvalidOperation { .. })));
    assert_eq!(in_flight, 2);
}

#[test]
fn x11_clipboard_rejects_unaligned_chunk_with_bytes_after() {
    let mut cfg = default_mock_config();
    cfg.get_property_mode = GetPropertyMode::UnalignedChunk {
        chunk: b"123456".to_vec(),
        bytes_after: 5,
    };
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let _ = x11.open(&WindowSpec::new("ClipUnaligned", 16, 16)).unwrap();
    assert!(matches!(
        x11.request_clipboard_text(),
        Err(FormaError::InvalidOperation { .. })
    ));
}

#[test]
fn x11_wait_loops_filter_selection_notify_and_bound_deferred_events() {
    use super::wire::{ATOM_NONE, ATOM_STRING, MAX_PENDING_EVENTS, push_bounded_deferred};
    use std::collections::VecDeque;
    use std::time::Instant;

    // 1. Direct bound check: evicts oldest when exceeding MAX_PENDING_EVENTS.
    let mut deferred = VecDeque::new();
    for i in 0..(MAX_PENDING_EVENTS + 100) {
        let mut pkt = [0u8; 32];
        pkt[0] = 12;
        pkt[12..16].copy_from_slice(&(i as u32).to_le_bytes());
        push_bounded_deferred(&mut deferred, pkt);
    }
    assert_eq!(deferred.len(), MAX_PENDING_EVENTS);
    let first_tag = u32::from_le_bytes(deferred.front().unwrap()[12..16].try_into().unwrap());
    assert_eq!(first_tag, 100);

    // 2. SelectionNotify must match both requestor and target (mismatched prop=ATOM_NONE ignored).
    let mut cfg = default_mock_config();
    cfg.shm_first_event = Some(65);
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let _ = x11.open(&WindowSpec::new("WaitBound", 16, 16)).unwrap();
    let wid = server.state.lock().unwrap().created_windows[0].0;
    server.state.lock().unwrap().clipboard_bytes = b"matched-clip".to_vec();
    let clip_atom = server.atom("CLIPBOARD");
    let utf8_atom = server.atom("UTF8_STRING");

    let mut wrong_req = [0u8; 32];
    wrong_req[0] = 31; // SelectionNotify
    wrong_req[8..12].copy_from_slice(&(wid + 1).to_le_bytes());
    wrong_req[12..16].copy_from_slice(&clip_atom.to_le_bytes());
    wrong_req[16..20].copy_from_slice(&utf8_atom.to_le_bytes());
    wrong_req[20..24].copy_from_slice(&ATOM_NONE.to_le_bytes());

    let mut wrong_target = [0u8; 32];
    wrong_target[0] = 31; // SelectionNotify
    wrong_target[8..12].copy_from_slice(&wid.to_le_bytes());
    wrong_target[12..16].copy_from_slice(&clip_atom.to_le_bytes());
    wrong_target[16..20].copy_from_slice(&ATOM_STRING.to_le_bytes());
    wrong_target[20..24].copy_from_slice(&ATOM_NONE.to_le_bytes());

    server.queued_events.lock().unwrap().push(wrong_req);
    server.push_event_and_sync(wrong_target);
    assert_eq!(
        x11.request_clipboard_text().unwrap().as_deref(),
        Some("matched-clip")
    );
    let mut requeued_sel_notify = 0usize;
    while let Some(ev) = x11.conn_mut().pop_event() {
        if ev[0] == 31 {
            requeued_sel_notify += 1;
        }
    }
    assert_eq!(requeued_sel_notify, 2);

    // 3. Bursting > MAX_PENDING_EVENTS unrelated events during wait_shm_completion stays capped.
    let burst = MAX_PENDING_EVENTS + 50;
    {
        let mut q = server.queued_events.lock().unwrap();
        for i in 0..burst {
            let mut ev = [0u8; 32];
            ev[0] = 12; // Expose
            ev[12..16].copy_from_slice(&(i as u32).to_le_bytes());
            q.push(ev);
        }
    }
    let last_deadline = Instant::now() + Duration::from_secs(1);
    while !server.queued_events.lock().unwrap().is_empty() && Instant::now() < last_deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    let rem =
        x11.conn_mut()
            .wait_shm_completion(0x42, 1, Instant::now() + Duration::from_millis(25));
    assert_eq!(rem, 1);
    let mut count = 0usize;
    let mut oldest_seen = None;
    while let Some(ev) = x11.conn_mut().pop_event() {
        let tag = u32::from_le_bytes(ev[12..16].try_into().unwrap());
        if oldest_seen.is_none() {
            oldest_seen = Some(tag);
        }
        count += 1;
    }
    assert_eq!(count, MAX_PENDING_EVENTS);
    assert_eq!(oldest_seen, Some(50));
}

#[test]
fn x11_drain_shm_completions_drops_only_matching_segment() {
    let mut cfg = default_mock_config();
    cfg.shm_first_event = Some(65);
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let _ = x11.open(&WindowSpec::new("DrainShm", 16, 16)).unwrap();

    let make_ev = |code: u8, tag: u32| {
        let mut ev = [0u8; 32];
        ev[0] = code;
        ev[12..16].copy_from_slice(&tag.to_le_bytes());
        ev
    };

    // Push a mixed stream: unrelated events, stale matching ShmCompletions (plain and
    // SendEvent-flagged), and a ShmCompletion belonging to a different shmseg.
    let mut q = server.queued_events.lock().unwrap();
    q.push(make_ev(12, 0x101)); // Expose (keep)
    q.push(make_ev(65, 0x42)); // ShmCompletion matching 0x42 (drop)
    q.push(make_ev(65, 0x99)); // ShmCompletion for other segment (keep)
    q.push(make_ev(65 | 0x80, 0x42)); // SendEvent ShmCompletion matching 0x42 (drop)
    drop(q);
    server.push_event_and_sync(make_ev(2, 0x202)); // KeyPress (keep)

    x11.conn_mut().drain_shm_completions(0x42);

    let mut remaining = Vec::new();
    while let Some(ev) = x11.conn_mut().pop_event() {
        let tag = u32::from_le_bytes(ev[12..16].try_into().unwrap());
        remaining.push((ev[0], tag));
    }
    assert_eq!(remaining, vec![(12, 0x101), (65, 0x99), (2, 0x202)]);
}

#[test]
fn x11_horizontal_wheel_buttons_6_and_7_preserve_scroll_dx() {
    let left = decode_x11_button(6);
    let right = decode_x11_button(7);
    assert_eq!(left.scroll_delta_x, Some(-32.0));
    assert_eq!(left.scroll_delta_y, None);
    assert!(left.ignore_release);
    assert_eq!(right.scroll_delta_x, Some(32.0));
    assert_eq!(right.scroll_delta_y, None);
    assert!(right.ignore_release);
}

#[test]
fn x11_clipboard_payload_text_html_image_roundtrip() {
    use forma_kernel::{ClipboardPayload, ImageBuffer};

    // 1. Chunked ChangeProperty with 16 KiB max_request_bytes -> Replace (mode 0) + Append (mode 2).
    let mut cfg = default_mock_config();
    cfg.max_request_words = 4096; // 16 KiB max request
    cfg.forward_selection_request = true;
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let id = x11.open(&WindowSpec::new("RichClip", 64, 64)).unwrap();
    let wid = x11.window_xid(id).unwrap();
    let bmp_img = ImageBuffer::new(300, 260, vec![0x7Au8; 300 * 260 * 4]); // 312 KiB RGBA -> > 16 KiB BMP
    let payload = ClipboardPayload {
        plain_text: Some("hello X11 世界".to_owned()),
        html: Some("<b>X11</b>".to_owned()),
        image_rgba: Some(bmp_img.clone()),
        file_uris: vec!["file:///tmp/x11%20file.txt".to_owned()],
    };
    x11.set_clipboard_payload(true, &payload).unwrap();

    // Verify self-owned round-trip via TARGETS + chunked ChangeProperty + GetProperty.
    let got = x11.request_clipboard_payload().unwrap().unwrap();
    assert_eq!(got.plain_text, payload.plain_text);
    assert_eq!(got.html, payload.html);
    assert_eq!(
        got.image_rgba
            .as_ref()
            .map(|i| (i.width, i.height, i.rgba.len())),
        Some((bmp_img.width, bmp_img.height, bmp_img.rgba.len()))
    );
    assert_eq!(got.image_rgba.as_ref().unwrap().rgba, bmp_img.rgba);
    assert_eq!(got.file_uris, payload.file_uris);

    // Explicitly exercise chunked BMP transfer via ChangeProperty(mode=0 then mode=2) and empty Replace.
    let bmp_bytes = crate::common::clipboard_codec::encode_bmp_rgba32(&bmp_img).unwrap();
    let prop = x11.conn_mut().intern_atom("CLIP_REPLY").unwrap();
    let bmp_atom = x11.conn_mut().intern_atom("image/bmp").unwrap();
    server.state.lock().unwrap().change_property_modes.clear();
    x11.conn_mut()
        .change_property_chunked(
            wid,
            prop,
            bmp_atom,
            8,
            &bmp_bytes,
            forma_kernel::MAX_CLIPBOARD_IMAGE_WIRE_BYTES,
        )
        .unwrap();
    // Empty payload still emits exactly one Replace (mode 0) packet.
    x11.conn_mut()
        .change_property_chunked(wid, prop, bmp_atom, 8, &[], MAX_CLIPBOARD_BYTES)
        .unwrap();
    x11.resize_window(id, 64, 64).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    {
        let st = server.state.lock().unwrap();
        let clip_modes: Vec<(u8, usize)> = st
            .change_property_modes
            .iter()
            .filter(|(name, _, _)| name == "CLIP_REPLY")
            .map(|(_, mode, len)| (*mode, *len))
            .collect();
        assert!(
            clip_modes.len() >= 3,
            "expected Replace + Append(s) + empty Replace, got {clip_modes:?}"
        );
        assert_eq!(clip_modes[0].0, 0);
        assert_eq!(clip_modes[1].0, 2);
        assert_eq!(clip_modes.last().copied(), Some((0, 0)));
    }

    // Oversized write rejected without clobbering existing selection.
    let oversized = ClipboardPayload::from_plain_text("x".repeat(MAX_CLIPBOARD_BYTES + 1));
    assert!(matches!(
        x11.set_clipboard_payload(true, &oversized),
        Err(FormaError::InvalidOperation { .. })
    ));
    let still = x11.request_clipboard_payload().unwrap().unwrap();
    assert_eq!(still.plain_text, payload.plain_text);

    // max_request_bytes < 28 rejected cleanly.
    let orig_max = x11.conn_mut().setup.max_request_bytes;
    x11.conn_mut().setup.max_request_bytes = 24;
    assert!(matches!(
        x11.conn_mut()
            .change_property_chunked(wid, prop, bmp_atom, 8, b"abcd", 1024),
        Err(FormaError::InvalidOperation { .. })
    ));
    x11.conn_mut().setup.max_request_bytes = orig_max;
}

#[test]
fn x11_drag_drop_event_sequence_delivers_uris() {
    use forma_kernel::DragDropEvent;

    let mut cfg = default_mock_config();
    cfg.drop_incr_target = Some("image/png".to_owned());
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let id = x11.open(&WindowSpec::new("XdndRich", 200, 150)).unwrap();
    let wid = x11.window_xid(id).unwrap();
    let src_win = 0x5555u32;

    // Synthetic ICCCM ConfigureNotify (send_event bit 0x80) sets window origin to (100, 50).
    let mut ev_cfg = [0u8; 32];
    ev_cfg[0] = 22 | 0x80; // EV_CONFIGURE_NOTIFY | send_event
    ev_cfg[8..12].copy_from_slice(&wid.to_le_bytes());
    ev_cfg[16..18].copy_from_slice(&100i16.to_le_bytes());
    ev_cfg[18..20].copy_from_slice(&50i16.to_le_bytes());
    ev_cfg[20..22].copy_from_slice(&200u16.to_le_bytes());
    ev_cfg[22..24].copy_from_slice(&150u16.to_le_bytes());

    let uri_atom = server.atom("text/uri-list");
    let html_atom = server.atom("text/html");
    let png_atom = server.atom("image/png");
    let mut ev_enter = [0u8; 32];
    ev_enter[0] = 33;
    ev_enter[1] = 32;
    ev_enter[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_enter[8..12].copy_from_slice(&server.atom("XdndEnter").to_le_bytes());
    ev_enter[12..16].copy_from_slice(&src_win.to_le_bytes());
    ev_enter[20..24].copy_from_slice(&uri_atom.to_le_bytes());
    ev_enter[24..28].copy_from_slice(&html_atom.to_le_bytes());
    ev_enter[28..32].copy_from_slice(&png_atom.to_le_bytes());

    let mut ev_pos = [0u8; 32];
    ev_pos[0] = 33;
    ev_pos[1] = 32;
    ev_pos[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_pos[8..12].copy_from_slice(&server.atom("XdndPosition").to_le_bytes());
    ev_pos[12..16].copy_from_slice(&src_win.to_le_bytes());
    let packed_xy = ((130u32) << 16) | 85u32; // root (130, 85) -> local (30, 35)
    ev_pos[20..24].copy_from_slice(&packed_xy.to_le_bytes());

    let mut ev_drop = [0u8; 32];
    ev_drop[0] = 33;
    ev_drop[1] = 32;
    ev_drop[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_drop[8..12].copy_from_slice(&server.atom("XdndDrop").to_le_bytes());
    ev_drop[12..16].copy_from_slice(&src_win.to_le_bytes());

    for ev in [ev_cfg, ev_enter, ev_pos] {
        server.queued_events.lock().unwrap().push(ev);
    }
    server.push_event_and_sync(ev_drop);
    let _ = x11.poll();
    // Wait for uri-list SelectionNotify then html SelectionNotify (mock replies to both).
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(15));
        let _ = x11.poll();
    }
    let events = x11.drain_drag_drop_events(id);
    assert_eq!(
        events.len(),
        3,
        "expected Enter->Over->Drop, got {events:?}"
    );
    assert!(matches!(
        &events[0],
        DragDropEvent::Enter(mimes, _, _) if mimes.contains(&"text/uri-list".to_owned()) && mimes.contains(&"text/html".to_owned())
    ));
    assert!(matches!(
        &events[1],
        DragDropEvent::Over(x, y) if (*x - 30.0).abs() < 1e-3 && (*y - 35.0).abs() < 1e-3
    ));
    assert!(matches!(
        &events[2],
        DragDropEvent::Drop(p, x, y)
            if p.file_uris == vec!["file:///tmp/a%20b.txt".to_owned()] && (*x - 30.0).abs() < 1e-3 && (*y - 35.0).abs() < 1e-3
    ));
    x11.resize_window(id, 200, 150).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(server.state.lock().unwrap().xdnd_finished_count, 1);

    // XdndLeave after Enter emits Leave cleanly.
    let mut ev_leave = [0u8; 32];
    ev_leave[0] = 33;
    ev_leave[1] = 32;
    ev_leave[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_leave[8..12].copy_from_slice(&server.atom("XdndLeave").to_le_bytes());
    ev_leave[12..16].copy_from_slice(&src_win.to_le_bytes());
    server.queued_events.lock().unwrap().push(ev_enter);
    server.push_event_and_sync(ev_leave);
    let _ = x11.poll();
    let leave_events = x11.drain_drag_drop_events(id);
    assert_eq!(leave_events.len(), 2);
    assert!(matches!(leave_events[1], DragDropEvent::Leave));
}

#[test]
fn x11_xdnd_png_only_offer_respects_clipboard_png_feature() {
    use forma_kernel::DragDropEvent;

    let server = MockX11Server::start(default_mock_config());
    let mut x11 = server.connect();
    let id = x11.open(&WindowSpec::new("XdndPngOnly", 120, 80)).unwrap();
    let wid = x11.window_xid(id).unwrap();
    let src_win = 0x6666u32;

    let png_atom = server.atom("image/png");
    let mut ev_enter = [0u8; 32];
    ev_enter[0] = 33;
    ev_enter[1] = 32;
    ev_enter[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_enter[8..12].copy_from_slice(&server.atom("XdndEnter").to_le_bytes());
    ev_enter[12..16].copy_from_slice(&src_win.to_le_bytes());
    ev_enter[20..24].copy_from_slice(&png_atom.to_le_bytes());

    let mut ev_pos = [0u8; 32];
    ev_pos[0] = 33;
    ev_pos[1] = 32;
    ev_pos[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_pos[8..12].copy_from_slice(&server.atom("XdndPosition").to_le_bytes());
    ev_pos[12..16].copy_from_slice(&src_win.to_le_bytes());

    let mut ev_drop = [0u8; 32];
    ev_drop[0] = 33;
    ev_drop[1] = 32;
    ev_drop[4..8].copy_from_slice(&wid.to_le_bytes());
    ev_drop[8..12].copy_from_slice(&server.atom("XdndDrop").to_le_bytes());
    ev_drop[12..16].copy_from_slice(&src_win.to_le_bytes());

    server.queued_events.lock().unwrap().push(ev_enter);
    server.queued_events.lock().unwrap().push(ev_pos);
    server.push_event_and_sync(ev_drop);
    let _ = x11.poll();
    x11.resize_window(id, 120, 80).unwrap();
    std::thread::sleep(Duration::from_millis(20));

    let events = x11.drain_drag_drop_events(id);
    if cfg!(feature = "clipboard-png") {
        assert!(matches!(
            &events[0],
            DragDropEvent::Enter(mimes, _, _) if mimes == &vec!["image/png".to_owned()]
        ));
        assert_eq!(
            server.state.lock().unwrap().xdnd_status_accepted,
            Some(true)
        );
    } else {
        assert!(matches!(
            &events[0],
            DragDropEvent::Enter(mimes, _, _) if mimes.is_empty()
        ));
        assert!(matches!(events.last(), Some(DragDropEvent::Leave)));
        let st = server.state.lock().unwrap();
        assert_eq!(st.xdnd_status_accepted, Some(false));
        assert!(st.xdnd_finished_sent);
    }
}

#[test]
fn platform_capabilities_never_fake_ok() {
    use forma_kernel::{BackdropKind, Rect, WindowChromeSpec};
    use forma_runtime::Surface;

    use crate::shell::OsShell;

    let server = MockX11Server::start(default_mock_config());
    let mut s = server.connect();
    let caps = s.capabilities();
    assert!(caps.contains(forma_runtime::PlatformCapabilities::WINDOW_CHROME));
    crate::shell::assert_all_os_shell_denied(&mut s);

    // Verify _NET_WM_MOVERESIZE is denied when pointer sits over an interactive button inside drag_regions.
    let id = s.open(&WindowSpec::new("Chrome", 400, 300)).unwrap();
    s.apply_window_chrome(
        id,
        &WindowChromeSpec {
            title: "Chrome".to_owned(),
            decorations: false,
            transparent_titlebar: true,
            drag_regions: vec![Rect {
                x: 0.0,
                y: 0.0,
                width: 400.0,
                height: 40.0,
            }],
            resize_border_px: 6.0,
            backdrop: BackdropKind::None,
        },
    )
    .unwrap();
    s.set_chrome_interactive_rects(
        id,
        &[Rect {
            x: 0.0,
            y: 0.0,
            width: 80.0,
            height: 40.0,
        }],
    )
    .unwrap();
    assert!(s.begin_interactive_move(id).is_err());
}

#[test]
fn x11_surface_atspi_roundtrip_and_feature_gate() {
    use forma_kernel::{
        AccessibilityTree, AxAgentAction, AxRelation, LiveRegion, NodeId, RiskTier, Role,
    };

    let server = MockX11Server::start(default_mock_config());
    let mut s = server.connect();
    let n1 = NodeId {
        index: 7,
        generation: 2,
    };
    let n2 = NodeId {
        index: 8,
        generation: 2,
    };
    let packed1 = (u64::from(n1.index) << 32) | u64::from(n1.generation);
    let packed2 = (u64::from(n2.index) << 32) | u64::from(n2.generation);

    let mut tree = AccessibilityTree::default();
    tree.register(n1, Role::Button, "Run").unwrap();
    tree.register(n2, Role::Text, "Help").unwrap();
    tree.set_live_region(n1, Some(LiveRegion::Polite));
    tree.set_relation(n1, AxRelation::DescribedBy, Some(n2))
        .unwrap();
    tree.set_agent_actions(
        n1,
        vec![AxAgentAction {
            name: String::from("run"),
            description: String::from("Run task"),
            risk: RiskTier::ReversibleMutation,
        }],
    );
    tree.set_focus(Some(n1)).unwrap();
    let bytes = forma_runtime::encode_tree_update(&tree.take_tree_update().unwrap(), &tree);

    #[cfg(feature = "linux-atspi")]
    {
        s.apply_accesskit(&bytes).unwrap();
        assert_eq!(s.accessibility_focus(), Some(packed1));
        let els = s.accessibility_elements();
        let btn = els.iter().find(|e| e.id == packed1).unwrap();
        assert_eq!(btn.live_region, LiveRegion::Polite);
        assert_eq!(btn.relations, vec![(AxRelation::DescribedBy, packed2)]);
        assert_eq!(btn.agent_actions.len(), 1);
        let live = vec![packed1, packed2];
        assert!(s.handle_atspi_action(packed1, 0, &live));
        assert!(!s.handle_atspi_action((99u64 << 32) | 1, 0, &live));
        let drained = s.take_semantic_actions();
        assert_eq!(drained, vec![(n1, forma_runtime::AxAction::Press)]);
    }
    #[cfg(not(feature = "linux-atspi"))]
    {
        let err = s.apply_accesskit(&bytes).unwrap_err();
        assert!(matches!(
            err,
            forma_kernel::FormaError::CapabilityDenied { .. }
        ));
        assert_eq!(s.accessibility_focus(), None);
        let _ = (packed1, packed2);
    }
}

#[cfg(not(target_env = "ohos"))]
#[test]
#[ignore = "requires live Xvfb DISPLAY (run via xvfb-run -a ... -- --ignored x11_hybrid_shape_live_xvfb)"]
fn x11_hybrid_shape_live_xvfb() {
    use forma_kernel::{HybridSurfaceHost, NativeViewId, NativeViewSlot};

    use super::hybrid::X11HybridSurfaceHost;
    use super::wire::{X11Connection, parse_display_target};

    let display = std::env::var("DISPLAY").expect("DISPLAY required for Xvfb SHAPE test");
    let target = parse_display_target(&display).unwrap();
    let xauth = std::env::var("XAUTHORITY").ok();
    let mut conn = X11Connection::connect(&target, xauth.as_deref()).unwrap();
    let shape = conn
        .query_extension("SHAPE")
        .unwrap()
        .expect("Xvfb must advertise SHAPE extension");
    let parent = conn.alloc_xid().unwrap();
    conn.create_window(parent, 320, 240).unwrap();
    let child = conn.alloc_xid().unwrap();
    conn.create_window(child, 120, 80).unwrap();
    let stream_clone = conn.try_clone_stream().unwrap();

    let mut host = X11HybridSurfaceHost::new(parent, true);
    host.set_shape_major_opcode(shape.major_opcode);
    let view_id = NativeViewId {
        index: 0,
        generation: 1,
    };
    host.register_child_xid(view_id, child);
    host.attach_stream(stream_clone);

    let slot = NativeViewSlot {
        view_id,
        rect: Rect {
            x: 16.0,
            y: 16.0,
            width: 120.0,
            height: 80.0,
        },
        clip_radius: 12.0,
        clip_rect: Some(Rect {
            x: 16.0,
            y: 36.0,
            width: 120.0,
            height: 60.0,
        }),
        z_order: 1,
        occluding_rects: vec![Rect {
            x: 40.0,
            y: 44.0,
            width: 32.0,
            height: 24.0,
        }],
    };
    host.mount(&slot).unwrap();
    assert!(
        host.shape_packets_sent() >= 4,
        "expected >= 4 SHAPE packets, got {}",
        host.shape_packets_sent()
    );
    let shape_sent = u16::try_from(host.shape_packets_sent()).unwrap();
    host.unmount(view_id).unwrap();
    // Keep X11Connection as the single reader so `next_seq` stays exact:
    // Reparent(1) + Configure(1) + SHAPE(shape_sent) + Map(1) + Unmap(1) + Destroy(1).
    conn.advance_seq(5 + shape_sent);
    conn.sync_input_focus().unwrap();
    conn.destroy_window(parent).unwrap();
    conn.sync_input_focus().unwrap();
    assert!(
        conn.drain_pending_errors().is_empty(),
        "unexpected X11 errors during live SHAPE mount/unmount"
    );
}
