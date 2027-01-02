#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, VecDeque};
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
    sent_xdnd_messages: Vec<String>,
    change_window_attrs: Vec<(u32, u32, u32)>,
    xdnd_wire_order: Vec<String>,
    query_tree_called: bool,
    selection_owner_time: u32,
    destroyed_windows: Vec<u32>,
    freed_gcs: Vec<u32>,
    randr_selected_masks: Vec<(u32, u16)>,
    xi_selected_masks: Vec<(u32, u16, u16, u32)>,
    recorded_opcodes: Vec<u8>,
    grab_key_calls: usize,
    deleted_properties: Vec<(u32, String)>,
    created_window_details: Vec<(u32, i16, i16, u16, u16, u32, bool)>,
    grab_pointer_calls: Vec<(u32, u16, u32)>,
    ungrab_pointer_calls: usize,
    client_messages: Vec<(u32, String, [u32; 5])>,
}

#[derive(Clone, Debug)]
struct MockRandrMonitor {
    output_id: u32,
    crtc_id: u32,
    mode_id: u32,
    x: i16,
    y: i16,
    width: u16,
    height: u16,
    mm_w: u32,
    dot_clock: u32,
    h_total: u16,
    v_total: u16,
    is_primary: bool,
}

#[derive(Clone, Debug)]
struct MockIncrScript {
    hint_bytes: u32,
    chunks: Vec<Vec<u8>>,
    send_terminator: bool,
    delay_first_chunk: bool,
}

#[derive(Clone)]
struct MockRandrExtra {
    primary_output: Option<u32>,
    secondary_crtc_w: u16,
    secondary_mm_w: u32,
    h_total: u16,
    v_total: u16,
    mode_flags: u32,
    dynamic_primary: Arc<Mutex<(u16, u32, u32)>>,
}

#[derive(Clone)]
struct MockXi2Config {
    version: (u16, u16),
    has_touch: bool,
    scroll_source_id: u16,
    increment_zero: bool,
}

type TranslateCoordsFn = Arc<dyn Fn(u32, i16, i16) -> u32 + Send + Sync>;

#[derive(Clone)]
struct MockConfig {
    expect_cookie: Option<Vec<u8>>,
    max_request_words: u16,
    randr_present: bool,
    randr_crtc_w: u16,
    randr_mm_w: u32,
    randr_extra: Option<MockRandrExtra>,
    randr_monitors: Option<Vec<MockRandrMonitor>>,
    xi2: Option<MockXi2Config>,
    shm_first_event: Option<u8>,
    get_property_mode: GetPropertyMode,
    queued_events: Arc<Mutex<Vec<[u8; 32]>>>,
    queued_raw_events: Arc<Mutex<Vec<Vec<u8>>>>,
    keyboard_map: BTreeMap<u8, u32>,
    forward_selection_request: bool,
    drop_incr_target: Option<String>,
    fail_grab_key_on_nth: Option<usize>,
    translate_coords: Option<TranslateCoordsFn>,
    window_props: BTreeMap<(u32, String), (u32, Vec<u8>)>,
    incr_script: Option<MockIncrScript>,
    incr_scripts: Arc<Mutex<VecDeque<MockIncrScript>>>,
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
    queued_raw_events: Arc<Mutex<Vec<Vec<u8>>>>,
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
    queued_raw: Option<&Mutex<Vec<Vec<u8>>>>,
    mut on_idle: impl FnMut(&mut UnixStream),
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
                if off == 0 {
                    if let Some(q) = queued {
                        flush_queued_events(stream, q);
                    }
                    if let Some(qr) = queued_raw {
                        flush_queued_raw_events(stream, qr);
                    }
                    on_idle(stream);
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

fn flush_queued_raw_events(stream: &mut UnixStream, queued: &Mutex<Vec<Vec<u8>>>) {
    let pending: Vec<Vec<u8>> = {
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
            ("WM_TRANSIENT_FOR".to_owned(), 68u32),
        ])));
        let stop = Arc::new(AtomicBool::new(false));
        let queued_events = cfg.queued_events.clone();
        let queued_raw_events = cfg.queued_raw_events.clone();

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
            if !read_exact_retry(&mut stream, &mut hdr, &stop_flag, None, None, |_| {}) {
                return;
            }
            let auth_name_len = u16::from_le_bytes([hdr[6], hdr[7]]) as usize;
            let auth_data_len = u16::from_le_bytes([hdr[8], hdr[9]]) as usize;
            let mut auth_name = vec![0u8; auth_name_len + pad4(auth_name_len)];
            let mut auth_data = vec![0u8; auth_data_len + pad4(auth_data_len)];
            if !read_exact_retry(&mut stream, &mut auth_name, &stop_flag, None, None, |_| {})
                || !read_exact_retry(&mut stream, &mut auth_data, &stop_flag, None, None, |_| {})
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
            let xi_major = 131u8;
            let mut get_prop_calls = 0usize;
            let mut incr_active_prop: Option<(u32, u32, String, usize, MockIncrScript)> = None;
            let mut incr_current_chunk: Option<Vec<u8>> = None;
            let mut incr_pending_chunk: Option<(u32, u32, Vec<u8>, std::time::Instant)> = None;
            let mut incr_deleted = false;

            loop {
                if let Some((_, _, _, ready_at)) = incr_pending_chunk.as_ref()
                    && std::time::Instant::now() >= *ready_at
                    && let Some((pw, pp, chunk, _)) = incr_pending_chunk.take()
                {
                    incr_current_chunk = Some(chunk);
                    incr_deleted = false;
                    let mut ev = [0u8; 32];
                    ev[0] = 28; // PropertyNotify
                    ev[4..8].copy_from_slice(&pw.to_le_bytes());
                    ev[8..12].copy_from_slice(&pp.to_le_bytes());
                    ev[16] = 0; // NewValue
                    let _ = stream.write_all(&ev);
                }
                flush_queued_events(&mut stream, &cfg.queued_events);
                flush_queued_raw_events(&mut stream, &cfg.queued_raw_events);
                let mut req_hdr = [0u8; 4];
                let mut flush_pending = |s: &mut UnixStream| {
                    if let Some((_, _, _, ready_at)) = incr_pending_chunk.as_ref()
                        && std::time::Instant::now() >= *ready_at
                        && let Some((pw, pp, chunk, _)) = incr_pending_chunk.take()
                    {
                        incr_current_chunk = Some(chunk);
                        incr_deleted = false;
                        let mut ev = [0u8; 32];
                        ev[0] = 28; // PropertyNotify
                        ev[4..8].copy_from_slice(&pw.to_le_bytes());
                        ev[8..12].copy_from_slice(&pp.to_le_bytes());
                        ev[16] = 0; // NewValue
                        let _ = s.write_all(&ev);
                    }
                };
                if !read_exact_retry(
                    &mut stream,
                    &mut req_hdr,
                    &stop_flag,
                    Some(&cfg.queued_events),
                    Some(&cfg.queued_raw_events),
                    &mut flush_pending,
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
                if !read_exact_retry(&mut stream, &mut payload, &stop_flag, None, None, |_| {}) {
                    return;
                }
                seq = seq.wrapping_add(1);

                match opcode {
                    1 => {
                        // CreateWindow
                        let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        let x = i16::from_le_bytes(payload[8..10].try_into().unwrap());
                        let y = i16::from_le_bytes(payload[10..12].try_into().unwrap());
                        let w = u16::from_le_bytes(payload[12..14].try_into().unwrap());
                        let h = u16::from_le_bytes(payload[14..16].try_into().unwrap());
                        let mask = u32::from_le_bytes(payload[24..28].try_into().unwrap());
                        // Count set bits strictly below CWOverrideRedirect (1 << 9) to read value slot.
                        let mut override_redirect = false;
                        if (mask & (1 << 9)) != 0 {
                            let idx = (mask & ((1 << 9) - 1)).count_ones() as usize;
                            let off = 28 + idx * 4;
                            if off + 4 <= payload.len() {
                                override_redirect =
                                    u32::from_le_bytes(payload[off..off + 4].try_into().unwrap())
                                        != 0;
                            }
                        }
                        let mut guard = st.lock().unwrap();
                        guard.created_windows.push((wid, w, h));
                        guard.created_window_details.push((
                            wid,
                            x,
                            y,
                            w,
                            h,
                            mask,
                            override_redirect,
                        ));
                    }
                    2 => {
                        // ChangeWindowAttributes
                        let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        let mask = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                        let val = if payload.len() >= 12 {
                            u32::from_le_bytes(payload[8..12].try_into().unwrap())
                        } else {
                            0
                        };
                        let mut guard = st.lock().unwrap();
                        guard.change_window_attrs.push((wid, mask, val));
                        if (mask & 0x0800) != 0 {
                            guard.xdnd_wire_order.push(format!("CWA:{wid}:{val:#x}"));
                        }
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
                        let prop_type = u32::from_le_bytes(payload[8..12].try_into().unwrap());
                        let format = payload[12];
                        let units =
                            u32::from_le_bytes(payload[16..20].try_into().unwrap()) as usize;
                        let byte_len = units * (usize::from(format) / 8);
                        let data = payload[20..20 + byte_len].to_vec();
                        let prop_name = atom_names.get(&prop).cloned().unwrap_or_default();
                        let type_name = atom_names.get(&prop_type).cloned().unwrap_or_default();
                        let mut guard = st.lock().unwrap();
                        if prop_name == "FORMA_CLIPBOARD" || prop_name == "CLIP_REPLY" {
                            if data0 == 2 {
                                guard.clipboard_bytes.extend_from_slice(&data);
                            } else {
                                guard.clipboard_bytes = data.clone();
                            }
                        }
                        if type_name == "INCR" {
                            guard
                                .xdnd_wire_order
                                .push(format!("INCR:{wid}:{prop_name}"));
                        }
                        guard
                            .change_property_modes
                            .push((prop_name.clone(), data0, data.len()));
                        guard.changed_properties.push((wid, prop_name, data));
                    }
                    19 => {
                        // DeleteProperty
                        let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        let prop = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                        let prop_name = atom_names.get(&prop).cloned().unwrap_or_default();
                        st.lock()
                            .unwrap()
                            .deleted_properties
                            .push((wid, prop_name.clone()));
                        if let Some((iw, ip, iname, step, script)) = incr_active_prop.as_mut()
                            && *iw == wid
                            && *ip == prop
                            && *iname == prop_name
                        {
                            // Real X11 emits PropertyDelete before the owner writes the next chunk.
                            let mut del_ev = [0u8; 32];
                            del_ev[0] = 28; // PropertyNotify
                            del_ev[4..8].copy_from_slice(&wid.to_le_bytes());
                            del_ev[8..12].copy_from_slice(&prop.to_le_bytes());
                            del_ev[16] = 1; // PropertyDelete
                            let _ = stream.write_all(&del_ev);

                            let next_data = if *step < script.chunks.len() {
                                let d = script.chunks[*step].clone();
                                *step += 1;
                                Some(d)
                            } else if *step == script.chunks.len() && script.send_terminator {
                                *step += 1;
                                Some(Vec::new())
                            } else {
                                None
                            };
                            if let Some(chunk) = next_data {
                                if *step == 1 && script.delay_first_chunk {
                                    // Defer chunk 1 asynchronously so a client that wakes on a
                                    // stale PropertyDelete + initial INCR NewValue hits ATOM_NONE.
                                    incr_current_chunk = None;
                                    incr_deleted = true;
                                    incr_pending_chunk = Some((
                                        wid,
                                        prop,
                                        chunk,
                                        std::time::Instant::now() + Duration::from_millis(25),
                                    ));
                                } else {
                                    incr_current_chunk = Some(chunk);
                                    incr_deleted = false;
                                    let mut ev = [0u8; 32];
                                    ev[0] = 28; // PropertyNotify
                                    ev[4..8].copy_from_slice(&wid.to_le_bytes());
                                    ev[8..12].copy_from_slice(&prop.to_le_bytes());
                                    ev[16] = 0; // NewValue
                                    let _ = stream.write_all(&ev);
                                }
                            } else {
                                incr_current_chunk = None;
                                incr_deleted = true;
                                incr_active_prop = None;
                            }
                        } else if matches!(cfg.get_property_mode, GetPropertyMode::Incr) {
                            let mut del_ev = [0u8; 32];
                            del_ev[0] = 28; // PropertyNotify
                            del_ev[4..8].copy_from_slice(&wid.to_le_bytes());
                            del_ev[8..12].copy_from_slice(&prop.to_le_bytes());
                            del_ev[16] = 1; // PropertyDelete
                            let _ = stream.write_all(&del_ev);
                        }
                    }
                    20 => {
                        // GetProperty
                        let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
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
                        let next_incr_script = if incr_current_chunk.is_none() && !incr_deleted {
                            cfg.incr_scripts
                                .lock()
                                .unwrap()
                                .pop_front()
                                .or_else(|| cfg.incr_script.clone())
                        } else {
                            None
                        };
                        let (val_type, bytes_after, data) = if (prop_name == "FORMA_CLIPBOARD"
                            || prop_name == "CLIP_REPLY")
                            && (incr_current_chunk.is_some()
                                || incr_deleted
                                || next_incr_script.is_some())
                        {
                            if let Some(chunk) = incr_current_chunk.as_ref() {
                                (utf8_atom, 0u32, chunk.clone())
                            } else if incr_deleted {
                                // Property was deleted and no replacement chunk exists yet.
                                (0u32, 0u32, Vec::new())
                            } else if let Some(script) = next_incr_script {
                                let hint = script.hint_bytes;
                                incr_active_prop = Some((wid, prop, prop_name.clone(), 0, script));
                                (incr_atom, 0u32, hint.to_le_bytes().to_vec())
                            } else {
                                (0u32, 0u32, Vec::new())
                            }
                        } else if let Some((ty, bytes)) =
                            cfg.window_props.get(&(wid, prop_name.clone()))
                        {
                            (*ty, 0u32, bytes.clone())
                        } else if prop_name == "INCR" {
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
                        let format = if val_type == incr_atom || val_type == 4 || val_type == 33 {
                            32
                        } else {
                            8
                        };
                        rep[1] = format;
                        rep[2..4].copy_from_slice(&seq.to_le_bytes());
                        rep[4..8].copy_from_slice(&((padded_len / 4) as u32).to_le_bytes());
                        rep[8..12].copy_from_slice(&val_type.to_le_bytes());
                        rep[12..16].copy_from_slice(&bytes_after.to_le_bytes());
                        let units = if format == 32 {
                            (data.len() / 4) as u32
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
                        let time = u32::from_le_bytes(payload[8..12].try_into().unwrap());
                        let name = atom_names.get(&sel).cloned().unwrap_or_default();
                        let mut guard = st.lock().unwrap();
                        guard.selection_owner = Some((owner, name));
                        guard.selection_owner_time = time;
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
                            // Real X11 emits PropertyNotify(NewValue) for the initial INCR write
                            // strictly BEFORE SelectionNotify arrives.
                            let has_incr = cfg.incr_script.is_some()
                                || !cfg.incr_scripts.lock().unwrap().is_empty();
                            if has_incr && sel_name == "CLIPBOARD" && prop != 0 {
                                incr_current_chunk = None;
                                incr_pending_chunk = None;
                                incr_deleted = false;
                                incr_active_prop = None;
                                let mut pn = [0u8; 32];
                                pn[0] = 28; // PropertyNotify
                                pn[4..8].copy_from_slice(&req_win.to_le_bytes());
                                pn[8..12].copy_from_slice(&prop.to_le_bytes());
                                pn[16] = 0; // NewValue
                                let _ = stream.write_all(&pn);
                            }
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
                            let mut guard = st.lock().unwrap();
                            guard.selection_notify_sent = true;
                            guard.xdnd_wire_order.push("SelectionNotify".to_owned());
                            drop(guard);
                            if cfg.forward_selection_request {
                                let _ = stream.write_all(ev);
                            }
                        } else if code == 33 {
                            let target_wid = u32::from_le_bytes(ev[4..8].try_into().unwrap());
                            let msg_type = u32::from_le_bytes(ev[8..12].try_into().unwrap());
                            let name = atom_names.get(&msg_type).cloned().unwrap_or_default();
                            let d = [
                                u32::from_le_bytes(ev[12..16].try_into().unwrap()),
                                u32::from_le_bytes(ev[16..20].try_into().unwrap()),
                                u32::from_le_bytes(ev[20..24].try_into().unwrap()),
                                u32::from_le_bytes(ev[24..28].try_into().unwrap()),
                                u32::from_le_bytes(ev[28..32].try_into().unwrap()),
                            ];
                            st.lock()
                                .unwrap()
                                .client_messages
                                .push((target_wid, name.clone(), d));
                            if name.starts_with("Xdnd") {
                                st.lock().unwrap().sent_xdnd_messages.push(name.clone());
                            }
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
                    26 => {
                        // GrabPointer
                        let grab_win = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                        let mask = u16::from_le_bytes(payload[4..6].try_into().unwrap());
                        let time = u32::from_le_bytes(payload[16..20].try_into().unwrap());
                        st.lock()
                            .unwrap()
                            .grab_pointer_calls
                            .push((grab_win, mask, time));
                        let mut rep = [0u8; 32];
                        rep[0] = 1;
                        rep[1] = 0; // GrabSuccess
                        rep[2..4].copy_from_slice(&seq.to_le_bytes());
                        let _ = stream.write_all(&rep);
                    }
                    27 => {
                        // UngrabPointer
                        st.lock().unwrap().ungrab_pointer_calls += 1;
                    }
                    33 => {
                        let nth = {
                            let mut guard = st.lock().unwrap();
                            guard.recorded_opcodes.push(33);
                            guard.grab_key_calls += 1;
                            guard.grab_key_calls
                        };
                        if cfg.fail_grab_key_on_nth == Some(nth) {
                            let mut err = [0u8; 32];
                            err[0] = 0; // Error reply
                            err[1] = 10; // BadAccess
                            err[2..4].copy_from_slice(&seq.to_le_bytes());
                            err[10] = 33; // major_opcode = GrabKey
                            let _ = stream.write_all(&err);
                        }
                    }
                    34 => {
                        st.lock().unwrap().recorded_opcodes.push(34);
                    }
                    15 => {
                        // QueryTree (only recorded to verify discover_target_window does not fall back to it).
                        st.lock().unwrap().query_tree_called = true;
                        let mut rep = [0u8; 36];
                        rep[0] = 1;
                        rep[2..4].copy_from_slice(&seq.to_le_bytes());
                        rep[4..8].copy_from_slice(&1u32.to_le_bytes());
                        rep[8..12].copy_from_slice(&1u32.to_le_bytes());
                        rep[16..18].copy_from_slice(&1u16.to_le_bytes());
                        rep[32..36].copy_from_slice(&0x9999u32.to_le_bytes());
                        let _ = stream.write_all(&rep);
                    }
                    40 => {
                        // TranslateCoordinates
                        let dst_win = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                        let src_x = i16::from_le_bytes(payload[8..10].try_into().unwrap());
                        let src_y = i16::from_le_bytes(payload[10..12].try_into().unwrap());
                        let child = cfg
                            .translate_coords
                            .as_ref()
                            .map_or(0, |f| f(dst_win, src_x, src_y));
                        let mut rep = [0u8; 32];
                        rep[0] = 1;
                        rep[1] = 1;
                        rep[2..4].copy_from_slice(&seq.to_le_bytes());
                        rep[12..16].copy_from_slice(&child.to_le_bytes());
                        rep[16..18].copy_from_slice(&src_x.to_le_bytes());
                        rep[18..20].copy_from_slice(&src_y.to_le_bytes());
                        let _ = stream.write_all(&rep);
                    }
                    43 => {
                        // GetInputFocus (sync barrier)
                        flush_queued_events(&mut stream, &cfg.queued_events);
                        flush_queued_raw_events(&mut stream, &cfg.queued_raw_events);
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
                        } else if name == "XInputExtension" && cfg.xi2.is_some() {
                            rep[8] = 1; // present
                            rep[9] = xi_major;
                            rep[10] = 66;
                            rep[11] = 129;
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
                            2 => {
                                // ChangeWindowAttributes
                                let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                                let mask = u32::from_le_bytes(payload[4..8].try_into().unwrap());
                                let val = if payload.len() >= 12 {
                                    u32::from_le_bytes(payload[8..12].try_into().unwrap())
                                } else {
                                    0
                                };
                                let mut guard = st.lock().unwrap();
                                guard.change_window_attrs.push((wid, mask, val));
                                if (mask & 0x0800) != 0 {
                                    guard.xdnd_wire_order.push(format!("CWA:{wid}:{val:#x}"));
                                }
                            }
                            4 => {
                                // SelectInput (void request)
                                let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                                let mask = u16::from_le_bytes(payload[4..6].try_into().unwrap());
                                st.lock().unwrap().randr_selected_masks.push((wid, mask));
                            }
                            8 | 25 => {
                                // GetScreenResources / Current
                                if let Some(mons) = &cfg.randr_monitors {
                                    let lists_len = mons.len() * 8;
                                    let modes_len = mons.len() * 32;
                                    let body_len = lists_len + modes_len;
                                    let mut rep = vec![0u8; 32 + body_len];
                                    rep[0] = 1;
                                    rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                    rep[4..8]
                                        .copy_from_slice(&((body_len / 4) as u32).to_le_bytes());
                                    rep[16..18].copy_from_slice(&(mons.len() as u16).to_le_bytes());
                                    rep[18..20].copy_from_slice(&(mons.len() as u16).to_le_bytes());
                                    rep[20..22].copy_from_slice(&(mons.len() as u16).to_le_bytes());
                                    let out_off = 32 + mons.len() * 4;
                                    let mode_off = out_off + mons.len() * 4;
                                    for (i, m) in mons.iter().enumerate() {
                                        rep[32 + i * 4..36 + i * 4]
                                            .copy_from_slice(&m.crtc_id.to_le_bytes());
                                        rep[out_off + i * 4..out_off + 4 + i * 4]
                                            .copy_from_slice(&m.output_id.to_le_bytes());
                                        let mo = mode_off + i * 32;
                                        rep[mo..mo + 4].copy_from_slice(&m.mode_id.to_le_bytes());
                                        rep[mo + 8..mo + 12]
                                            .copy_from_slice(&m.dot_clock.to_le_bytes());
                                        rep[mo + 16..mo + 18]
                                            .copy_from_slice(&m.h_total.to_le_bytes());
                                        rep[mo + 24..mo + 26]
                                            .copy_from_slice(&m.v_total.to_le_bytes());
                                    }
                                    let _ = stream.write_all(&rep);
                                } else if let Some(extra) = &cfg.randr_extra {
                                    let (_, _, dot_clock) = *extra.dynamic_primary.lock().unwrap();
                                    let mut rep = vec![0u8; 32 + 16 + 32];
                                    rep[0] = 1;
                                    rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                    rep[4..8]
                                        .copy_from_slice(&(((16 + 32) / 4) as u32).to_le_bytes());
                                    rep[16..18].copy_from_slice(&2u16.to_le_bytes()); // num crtcs
                                    rep[18..20].copy_from_slice(&2u16.to_le_bytes()); // num outputs
                                    rep[20..22].copy_from_slice(&1u16.to_le_bytes()); // num modes
                                    rep[32..36].copy_from_slice(&10u32.to_le_bytes()); // crtc 0
                                    rep[36..40].copy_from_slice(&11u32.to_le_bytes()); // crtc 1 (primary)
                                    rep[40..44].copy_from_slice(&20u32.to_le_bytes()); // output 0 (secondary)
                                    rep[44..48].copy_from_slice(&21u32.to_le_bytes()); // output 1 (primary)
                                    // ModeInfo (32 B) at offset 48
                                    rep[48..52].copy_from_slice(&99u32.to_le_bytes()); // mode id
                                    rep[56..60].copy_from_slice(&dot_clock.to_le_bytes());
                                    rep[64..66].copy_from_slice(&extra.h_total.to_le_bytes());
                                    rep[72..74].copy_from_slice(&extra.v_total.to_le_bytes());
                                    rep[76..80].copy_from_slice(&extra.mode_flags.to_le_bytes());
                                    let _ = stream.write_all(&rep);
                                } else {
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
                            }
                            9 => {
                                // GetOutputInfo
                                let out_id = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                                let (crtc_id, mm_w) = if let Some(mons) = &cfg.randr_monitors {
                                    mons.iter()
                                        .find(|m| m.output_id == out_id)
                                        .map_or((0, 0), |m| (m.crtc_id, m.mm_w))
                                } else if let Some(extra) = &cfg.randr_extra {
                                    if out_id == 21 {
                                        let (_, dyn_mm, _) = *extra.dynamic_primary.lock().unwrap();
                                        (11u32, dyn_mm)
                                    } else {
                                        (10u32, extra.secondary_mm_w)
                                    }
                                } else {
                                    (10u32, cfg.randr_mm_w)
                                };
                                let mut rep = [0u8; 36];
                                rep[0] = 1;
                                rep[1] = 0; // success
                                rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                rep[4..8].copy_from_slice(&1u32.to_le_bytes());
                                rep[12..16].copy_from_slice(&crtc_id.to_le_bytes());
                                rep[16..20].copy_from_slice(&mm_w.to_le_bytes());
                                rep[20..24].copy_from_slice(&100u32.to_le_bytes());
                                rep[24] = 0; // connected
                                let _ = stream.write_all(&rep);
                            }
                            20 => {
                                // GetCrtcInfo
                                let crtc_id = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                                let (cx, cy, crtc_w, crtc_h, mode_id) = if let Some(mons) =
                                    &cfg.randr_monitors
                                {
                                    mons.iter()
                                        .find(|m| m.crtc_id == crtc_id)
                                        .map_or((0, 0, 0, 0, 0), |m| {
                                            (m.x, m.y, m.width, m.height, m.mode_id)
                                        })
                                } else if let Some(extra) = &cfg.randr_extra {
                                    if crtc_id == 11 {
                                        let (dyn_w, _, _) = *extra.dynamic_primary.lock().unwrap();
                                        (0, 0, dyn_w, 1080, 99u32)
                                    } else {
                                        (0, 0, extra.secondary_crtc_w, 1080, 0u32)
                                    }
                                } else {
                                    (0, 0, cfg.randr_crtc_w, 1080, 0u32)
                                };
                                let mut rep = [0u8; 32];
                                rep[0] = 1;
                                rep[1] = 0;
                                rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                rep[12..14].copy_from_slice(&cx.to_le_bytes());
                                rep[14..16].copy_from_slice(&cy.to_le_bytes());
                                rep[16..18].copy_from_slice(&crtc_w.to_le_bytes());
                                rep[18..20].copy_from_slice(&crtc_h.to_le_bytes());
                                rep[20..24].copy_from_slice(&mode_id.to_le_bytes());
                                let _ = stream.write_all(&rep);
                            }
                            31 => {
                                // GetOutputPrimary
                                let primary = cfg
                                    .randr_monitors
                                    .as_ref()
                                    .and_then(|ms| {
                                        ms.iter().find(|m| m.is_primary).map(|m| m.output_id)
                                    })
                                    .or_else(|| {
                                        cfg.randr_extra.as_ref().and_then(|e| e.primary_output)
                                    })
                                    .unwrap_or(0);
                                let mut rep = [0u8; 32];
                                rep[0] = 1;
                                rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                rep[8..12].copy_from_slice(&primary.to_le_bytes());
                                let _ = stream.write_all(&rep);
                            }
                            _ => {}
                        }
                    }
                    op if op == xi_major => {
                        if let Some(xi) = &cfg.xi2 {
                            match data0 {
                                47 => {
                                    // XIQueryVersion
                                    let mut rep = [0u8; 32];
                                    rep[0] = 1;
                                    rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                    rep[8..10].copy_from_slice(&xi.version.0.to_le_bytes());
                                    rep[10..12].copy_from_slice(&xi.version.1.to_le_bytes());
                                    let _ = stream.write_all(&rep);
                                }
                                48 => {
                                    // XIQueryDevice
                                    let mut body = Vec::new();
                                    // XIDeviceInfo header (12 B) + name ("mock", 4 B)
                                    let num_classes: u16 = if xi.has_touch { 2 } else { 1 };
                                    body.extend_from_slice(&2u16.to_le_bytes()); // deviceid (master)
                                    body.extend_from_slice(&1u16.to_le_bytes()); // XIMasterPointer
                                    body.extend_from_slice(&0u16.to_le_bytes()); // attachment
                                    body.extend_from_slice(&num_classes.to_le_bytes());
                                    body.extend_from_slice(&4u16.to_le_bytes()); // name_len
                                    body.push(1); // enabled
                                    body.push(0); // pad
                                    body.extend_from_slice(b"mock");
                                    // XIScrollClass (type=3, len=6 words = 24 B)
                                    body.extend_from_slice(&3u16.to_le_bytes());
                                    body.extend_from_slice(&6u16.to_le_bytes());
                                    body.extend_from_slice(&xi.scroll_source_id.to_le_bytes());
                                    body.extend_from_slice(&2u16.to_le_bytes()); // valuator 2
                                    body.extend_from_slice(&1u16.to_le_bytes()); // vertical
                                    body.extend_from_slice(&0u16.to_le_bytes()); // pad
                                    body.extend_from_slice(&0u32.to_le_bytes()); // flags
                                    let inc_int: i32 = if xi.increment_zero { 0 } else { 15 };
                                    body.extend_from_slice(&inc_int.to_le_bytes());
                                    body.extend_from_slice(&0u32.to_le_bytes()); // frac
                                    if xi.has_touch {
                                        // XITouchClass (type=8, len=2 words = 8 B)
                                        body.extend_from_slice(&8u16.to_le_bytes());
                                        body.extend_from_slice(&2u16.to_le_bytes());
                                        body.extend_from_slice(&xi.scroll_source_id.to_le_bytes());
                                        body.push(1); // direct touch
                                        body.push(10); // num_touches
                                    }
                                    let mut rep = vec![0u8; 32 + body.len()];
                                    rep[0] = 1;
                                    rep[2..4].copy_from_slice(&seq.to_le_bytes());
                                    rep[4..8]
                                        .copy_from_slice(&((body.len() / 4) as u32).to_le_bytes());
                                    rep[8..10].copy_from_slice(&1u16.to_le_bytes()); // num_devices = 1
                                    rep[32..].copy_from_slice(&body);
                                    let _ = stream.write_all(&rep);
                                }
                                46 => {
                                    // XISelectEvents (void)
                                    let wid = u32::from_le_bytes(payload[0..4].try_into().unwrap());
                                    let num_masks =
                                        u16::from_le_bytes(payload[4..6].try_into().unwrap());
                                    let pad = u16::from_le_bytes(payload[6..8].try_into().unwrap());
                                    let mask_bits = if payload.len() >= 16 {
                                        u32::from_le_bytes(payload[12..16].try_into().unwrap())
                                    } else {
                                        0
                                    };
                                    st.lock()
                                        .unwrap()
                                        .xi_selected_masks
                                        .push((wid, num_masks, pad, mask_bits));
                                }
                                _ => {}
                            }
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
            queued_raw_events,
            stop,
            join: Some(join),
        }
    }

    fn send_event(&self, ev: [u8; 32]) {
        self.push_event_and_sync(ev);
    }

    fn wait_for_requests_with_opcode(&self, opcode: u8, expected: usize) -> Vec<u8> {
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        loop {
            let matches: Vec<u8> = self
                .state
                .lock()
                .unwrap()
                .recorded_opcodes
                .iter()
                .copied()
                .filter(|&op| op == opcode)
                .collect();
            if matches.len() >= expected || std::time::Instant::now() >= deadline {
                return matches;
            }
            std::thread::sleep(Duration::from_millis(5));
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

    fn push_raw_and_sync(&self, bytes: Vec<u8>) {
        self.queued_raw_events.lock().unwrap().push(bytes);
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !self.queued_raw_events.lock().unwrap().is_empty()
            && std::time::Instant::now() < deadline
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
        randr_extra: None,
        randr_monitors: None,
        xi2: None,
        shm_first_event: None,
        get_property_mode: GetPropertyMode::Normal,
        queued_events: Arc::new(Mutex::new(Vec::new())),
        queued_raw_events: Arc::new(Mutex::new(Vec::new())),
        keyboard_map,
        forward_selection_request: false,
        drop_incr_target: None,
        fail_grab_key_on_nth: None,
        translate_coords: None,
        window_props: BTreeMap::new(),
        incr_script: None,
        incr_scripts: Arc::new(Mutex::new(VecDeque::new())),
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
    let x3_id = x3.open(&WindowSpec::new("ClipIncr", 16, 16)).unwrap();
    let x3_wid = x3.window_xid(x3_id).unwrap();
    let x3_atoms = super::clipboard::ClipboardAtoms::intern(x3.conn_mut()).unwrap();
    // Low-level `read_property_bounded` (used by non-INCR callers like Xdnd) still rejects INCR.
    assert!(matches!(
        super::clipboard::read_property_bounded(
            x3.conn_mut(),
            x3_wid,
            x3_atoms.property,
            x3_atoms.incr,
            MAX_CLIPBOARD_BYTES,
        ),
        Err(FormaError::CapabilityDenied { .. })
    ));
    // Clipboard receiver enters bounded inbound INCR and times out cleanly when sender sends no chunks.
    let mut clip = super::clipboard::X11ClipboardState::new();
    assert!(matches!(
        clip.request_text_bounded(
            x3.conn_mut(),
            x3_atoms,
            x3_wid,
            MAX_CLIPBOARD_BYTES,
            Duration::from_millis(80),
        ),
        Err(FormaError::InvalidOperation { .. })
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

#[test]
fn x11_scene_direct_resolves_viewport_and_scale_factor() {
    let (pw, ph, eff) = super::surface::resolve_scene_direct_dims(
        Size {
            width: 320.0,
            height: 180.0,
        },
        1.5,
        100,
        80,
        1.0,
    )
    .unwrap();
    assert_eq!((pw, ph), (480, 270));
    assert!((eff - 1.5).abs() < f32::EPSILON);

    let (pw_fb, ph_fb, eff_fb) = super::surface::resolve_scene_direct_dims(
        Size {
            width: f32::NAN,
            height: 0.0,
        },
        0.0,
        120,
        90,
        2.0,
    )
    .unwrap();
    assert_eq!((pw_fb, ph_fb), (240, 180));
    assert!((eff_fb - 2.0).abs() < f32::EPSILON);
}

#[test]
fn x11_register_font_bytes_validates_and_replays_without_poisoning_gpu() {
    let server = MockX11Server::start(default_mock_config());
    let mut x11 = server.connect();
    assert!(matches!(
        x11.register_font_bytes(0, Arc::from(&b"abc"[..])),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert!(matches!(
        x11.register_font_bytes(1, Arc::from(&[][..])),
        Err(FormaError::InvalidOperation { .. })
    ));
    x11.register_font_bytes(7, Arc::from(&b"good-font"[..]))
        .unwrap();

    let mut fonts: BTreeMap<u64, Arc<[u8]>> = BTreeMap::new();
    fonts.insert(1, Arc::from(&b"bad"[..]));
    fonts.insert(2, Arc::from(&b"good"[..]));
    let err = super::surface::replay_registered_fonts(&mut fonts, |id, _| {
        if id == 1 {
            Err(FormaError::InvalidOperation {
                reason: "corrupt sfnt".to_owned(),
            })
        } else {
            Ok(())
        }
    });
    assert!(err.is_err());
    assert!(!fonts.contains_key(&1));
    assert!(fonts.contains_key(&2));
}

#[test]
fn x11_randr_primary_output_dynamic_dpi_and_refresh_hz() {
    use crate::VsyncDriver;

    // 1920x1080 @ 120 Hz: dot_clock = 2200 * 1125 * 120 = 297_000_000
    let dynamic_primary = Arc::new(Mutex::new((1920u16, 254u32, 297_000_000u32)));
    let mut cfg = default_mock_config();
    cfg.randr_extra = Some(MockRandrExtra {
        primary_output: Some(21),
        secondary_crtc_w: 1024,
        secondary_mm_w: 271, // ~1.0 scale on output 0
        h_total: 2200,
        v_total: 1125,
        mode_flags: 0,
        dynamic_primary: dynamic_primary.clone(),
    });
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let id = x11.open(&WindowSpec::new("RandR", 100, 80)).unwrap();

    // Primary output 21 (2.0x, 120 Hz) must win over output 0 (1.0x).
    assert!((x11.display_scale_factor() - 2.0).abs() < 0.05);
    assert!((x11.vsync_driver().target_refresh_hz() - 120.0).abs() < 1.0);
    assert!(!server.state.lock().unwrap().randr_selected_masks.is_empty());

    // Switch primary output to ~1.5x (1920 px / 338.67 mm -> 339 mm) and 144 Hz (356_400_000).
    *dynamic_primary.lock().unwrap() = (1920, 339, 356_400_000);
    let mut ev1 = [0u8; 32];
    ev1[0] = 90; // RRScreenChangeNotify
    let mut ev2 = [0u8; 32];
    ev2[0] = 91; // RRNotify
    ev2[1] = 1; // RROutputChangeNotify
    server.push_event_and_sync(ev1);
    server.push_event_and_sync(ev2);

    let events = x11.poll();
    let scale_events: Vec<f32> = events
        .iter()
        .filter_map(|e| match *e {
            ShellEvent::ScaleChanged {
                id: eid,
                scale_factor,
            } if eid == id => Some(scale_factor),
            _ => None,
        })
        .collect();
    assert_eq!(scale_events.len(), 1, "expected coalesced ScaleChanged");
    assert!((scale_events[0] - 1.5).abs() < 0.05);
    assert_eq!(
        x11.scale_factor(id).map(|s| (s - 1.5).abs() < 0.05),
        Some(true)
    );
    let expected_lw = (200.0_f32 / scale_events[0]).round() as u32;
    let expected_lh = (160.0_f32 / scale_events[0]).round() as u32;
    assert_eq!(
        <X11Surface as Surface>::size(&x11, id),
        Some(Size {
            width: expected_lw as f32,
            height: expected_lh as f32,
        })
    );
    assert!(events.contains(&ShellEvent::Resized {
        id,
        width: expected_lw,
        height: expected_lh,
        scale_factor: scale_events[0],
    }));
    assert!((x11.vsync_driver().target_refresh_hz() - 144.0).abs() < 1.0);
}

#[test]
fn x11_gpu_probe_policy_retries_transient_on_configure_and_latches_permanent() {
    let mut policy = super::surface::GpuProbePolicy::new(true);
    // 1st transient failure keeps SceneDirect enabled.
    policy.on_attach_failure(false);
    assert!(policy.can_attempt_scene_direct(true));
    assert!(!policy.fallback_cpu);

    // 2nd transient failure enters temporary CPU fallback while keeping probe available.
    policy.on_attach_failure(false);
    assert!(!policy.can_attempt_scene_direct(true));
    assert!(policy.probe_available);
    assert!(policy.retry_on_next_configure);

    // Bounded retries on ConfigureNotify (3 retries).
    for i in 0..3 {
        assert!(policy.on_configure_resize(), "retry {i} must re-arm");
        assert!(policy.can_attempt_scene_direct(true));
        policy.on_present_failure(true);
        assert!(policy.fallback_cpu);
        assert!(policy.probe_available);
    }
    assert!(!policy.on_configure_resize(), "4th retry must be denied");

    // Success resets retry budget.
    let mut policy2 = super::surface::GpuProbePolicy::new(true);
    policy2.on_attach_failure(false);
    policy2.on_attach_failure(false);
    assert!(policy2.on_configure_resize());
    policy2.on_present_success();
    assert_eq!(policy2.configure_retries_used, 0);
    assert_eq!(policy2.consecutive_failures, 0);

    // Permanent failure latches probe_available = false permanently.
    policy2.on_attach_failure(true);
    assert!(!policy2.probe_available);
    assert!(!policy2.on_configure_resize());
    assert!(!policy2.can_attempt_scene_direct(true));
}

#[test]
fn x11_xim_open_create_focus_spot_filter_and_drop_order() {
    use std::sync::atomic::AtomicUsize;

    static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static OPEN_FAIL: AtomicBool = AtomicBool::new(false);
    static CREATE_FAIL: AtomicBool = AtomicBool::new(false);
    static FILTER_CONSUME: AtomicBool = AtomicBool::new(false);
    static NEXT_HANDLE: AtomicUsize = AtomicUsize::new(1);

    let clear = || {
        LOG.lock().unwrap().clear();
        OPEN_FAIL.store(false, Ordering::SeqCst);
        CREATE_FAIL.store(false, Ordering::SeqCst);
        FILTER_CONSUME.store(false, Ordering::SeqCst);
    };

    let ffi = super::input::XimFfi {
        open_im: |disp| {
            LOG.lock().unwrap().push(format!("XOpenIM:{disp:?}"));
            if OPEN_FAIL.load(Ordering::SeqCst) {
                0
            } else {
                NEXT_HANDLE.fetch_add(1, Ordering::SeqCst) as u64
            }
        },
        close_im: |_h| {
            LOG.lock().unwrap().push("XCloseIM->XCloseDisplay".into());
        },
        create_ic: |_h, wid| {
            LOG.lock().unwrap().push(format!("XCreateIC:{wid}"));
            !CREATE_FAIL.load(Ordering::SeqCst)
        },
        destroy_ic: |_h, wid| {
            LOG.lock().unwrap().push(format!("XDestroyIC:{wid}"));
        },
        set_ic_focus: |_h, wid| {
            LOG.lock().unwrap().push(format!("XSetICFocus:{wid}"));
        },
        unset_ic_focus: |_h, wid| {
            LOG.lock().unwrap().push(format!("XUnsetICFocus:{wid}"));
        },
        set_ic_spot: |_h, wid, x, y| {
            LOG.lock()
                .unwrap()
                .push(format!("XSetICValues:{wid}:{x},{y}"));
            true
        },
        filter_event: |_h, _wid, _root, pkt| {
            LOG.lock().unwrap().push(format!("XFilterEvent:{}", pkt[0]));
            FILTER_CONSUME.load(Ordering::SeqCst)
        },
        lookup_utf8: |_h, _wid, _root, _pkt| Some((Some(u32::from(b'a')), Some("你".to_owned()))),
        drain_preedit: |_h, _wid| Vec::new(),
    };

    // Whitespace-padded display strings should be recognized as native candidates.
    assert!(super::input::should_try_native_xim(Some("  :0")));
    assert!(super::input::should_try_native_xim(Some(
        "  unix:/tmp/.X11-unix/X0"
    )));
    assert!(super::input::should_try_native_xim(None));
    assert!(!super::input::should_try_native_xim(Some(
        "/tmp/forma-mock/X99"
    )));

    // OpenIM failure falls back cleanly.
    clear();
    OPEN_FAIL.store(true, Ordering::SeqCst);
    let xim_fail = super::input::XimState::with_ffi(ffi, Some(":0"));
    assert!(!xim_fail.is_native_active());
    drop(xim_fail);
    assert_eq!(*LOG.lock().unwrap(), vec!["XOpenIM:Some(\":0\")"]);

    // CreateIC failure drops handle cleanly without leaking.
    clear();
    CREATE_FAIL.store(true, Ordering::SeqCst);
    {
        let mut xim = super::input::XimState::with_ffi(ffi, Some(":0"));
        assert!(!xim.create_ic(42));
    }
    assert_eq!(
        *LOG.lock().unwrap(),
        vec![
            "XOpenIM:Some(\":0\")",
            "XCreateIC:42",
            "XCloseIM->XCloseDisplay"
        ]
    );

    // Full lifecycle & strict drop order: XDestroyIC -> XCloseIM -> XCloseDisplay.
    clear();
    {
        let mut xim = super::input::XimState::with_ffi(ffi, Some(":0"));
        assert!(xim.is_native_active());
        assert!(xim.create_ic(42));
        xim.set_focus(42, true);
        xim.update_caret_rect(forma_runtime::ImeCursorRect {
            x: 12.0,
            y: 34.0,
            width: 2.0,
            height: 16.0,
        });
        let mut pkt = [0u8; 32];
        pkt[0] = 2; // KeyPress
        assert!(!xim.filter_key_event(42, 1, &pkt));
        assert_eq!(
            xim.lookup_utf8(42, 1, &pkt),
            Some((Some(u32::from(b'a')), Some("你".to_owned())))
        );
        FILTER_CONSUME.store(true, Ordering::SeqCst);
        pkt[0] = 3; // KeyRelease
        assert!(xim.filter_key_event(42, 1, &pkt));
        xim.set_focus(42, false);
    }
    let log = LOG.lock().unwrap().clone();
    assert_eq!(
        log,
        vec![
            "XOpenIM:Some(\":0\")",
            "XCreateIC:42",
            "XSetICFocus:42",
            "XSetICValues:42:12,50",
            "XFilterEvent:2",
            "XFilterEvent:3",
            "XUnsetICFocus:42",
            "XDestroyIC:42",
            "XCloseIM->XCloseDisplay",
        ]
    );
}

#[allow(clippy::too_many_arguments)]
fn build_xi_device_event(
    xi_major: u8,
    evtype: u16,
    sourceid: u16,
    time: u32,
    detail: u32,
    window_xid: u32,
    x_px: i32,
    y_px: i32,
    valuator_mask: u32,
    valuator_vals: &[i32],
) -> Vec<u8> {
    let val_bytes = valuator_vals.len() * 8;
    let total = 80 + 4 + val_bytes; // 80 B header + 4 B mask (val_len=1) + FP3232 values
    let extra_words = (total - 32) / 4;
    let mut pkt = vec![0u8; total];
    pkt[0] = 35; // EV_GENERIC_EVENT
    pkt[1] = xi_major;
    pkt[4..8].copy_from_slice(&(extra_words as u32).to_le_bytes());
    pkt[8..10].copy_from_slice(&evtype.to_le_bytes());
    pkt[10..12].copy_from_slice(&2u16.to_le_bytes()); // deviceid (master)
    pkt[12..16].copy_from_slice(&time.to_le_bytes());
    pkt[16..20].copy_from_slice(&detail.to_le_bytes());
    pkt[24..28].copy_from_slice(&window_xid.to_le_bytes());
    pkt[40..44].copy_from_slice(&(x_px << 16).to_le_bytes());
    pkt[44..48].copy_from_slice(&(y_px << 16).to_le_bytes());
    pkt[48..50].copy_from_slice(&0u16.to_le_bytes()); // buttons_len
    pkt[50..52].copy_from_slice(&1u16.to_le_bytes()); // valuators_len
    pkt[52..54].copy_from_slice(&sourceid.to_le_bytes()); // sourceid
    pkt[80..84].copy_from_slice(&valuator_mask.to_le_bytes());
    for (i, &int_part) in valuator_vals.iter().enumerate() {
        let off = 84 + i * 8;
        pkt[off..off + 4].copy_from_slice(&int_part.to_le_bytes());
    }
    pkt
}

#[test]
fn x11_xinput2_variable_xge_smooth_scroll_and_multitouch() {
    // 1. Version gating: XI 2.1 must NOT enable touch mask bits (1<<18|1<<19|1<<20).
    let mut cfg21 = default_mock_config();
    cfg21.xi2 = Some(MockXi2Config {
        version: (2, 1),
        has_touch: true,
        scroll_source_id: 7,
        increment_zero: false,
    });
    let server21 = MockX11Server::start(cfg21);
    let mut x11_21 = server21.connect();
    let _ = x11_21.open(&WindowSpec::new("XI2.1", 100, 100)).unwrap();
    x11_21.conn_mut().sync_input_focus().unwrap();
    {
        let st = server21.state.lock().unwrap();
        let (_, num_masks, pad, mask_bits) = st.xi_selected_masks[0];
        assert_eq!((num_masks, pad), (1, 0));
        assert_ne!(mask_bits & (1 << 6), 0, "2.1 must select XI_Motion");
        assert_eq!(
            mask_bits & ((1 << 18) | (1 << 19) | (1 << 20)),
            0,
            "2.1 must NOT select touch mask bits"
        );
    }
    drop(x11_21);

    // 2. Full XI 2.2 smooth scroll + touch + stream framing + FocusOut/close cancel.
    let mut cfg = default_mock_config();
    cfg.xi2 = Some(MockXi2Config {
        version: (2, 2),
        has_touch: true,
        scroll_source_id: 9,
        increment_zero: false,
    });
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let id = x11.open(&WindowSpec::new("XI2", 200, 150)).unwrap();
    x11.conn_mut().sync_input_focus().unwrap();
    let wid = x11.window_xid(id).unwrap();
    {
        let st = server.state.lock().unwrap();
        let (_, num_masks, pad, mask_bits) = st.xi_selected_masks[0];
        assert_eq!((num_masks, pad), (1, 0));
        assert_ne!(mask_bits & ((1 << 18) | (1 << 19) | (1 << 20)), 0);
    }

    // First XI_Motion seeds baseline (zero scroll emitted).
    server.push_raw_and_sync(build_xi_device_event(
        131,
        6,
        9,
        100,
        0,
        wid,
        20,
        40,
        1 << 2,
        &[15],
    ));
    // Second XI_Motion moves valuator by +15 (1 increment -> +32.0 dy).
    server.push_raw_and_sync(build_xi_device_event(
        131,
        6,
        9,
        101,
        0,
        wid,
        20,
        40,
        1 << 2,
        &[30],
    ));
    // Legacy core button 5 at matching timestamp 101 must be suppressed.
    let mut legacy_wheel = [0u8; 32];
    legacy_wheel[0] = 4; // ButtonPress
    legacy_wheel[1] = 5; // wheel down
    legacy_wheel[4..8].copy_from_slice(&101u32.to_le_bytes());
    legacy_wheel[12..16].copy_from_slice(&wid.to_le_bytes());
    server.push_event_and_sync(legacy_wheel);

    // XI_DeviceChanged (40 bytes) resets baseline so next motion emits no jump.
    let mut dev_changed = vec![0u8; 40];
    dev_changed[0] = 35;
    dev_changed[1] = 131;
    dev_changed[4..8].copy_from_slice(&2u32.to_le_bytes()); // (40-32)/4 = 2 words
    dev_changed[8..10].copy_from_slice(&1u16.to_le_bytes()); // XI_DeviceChanged
    server.push_raw_and_sync(dev_changed);
    server.push_raw_and_sync(build_xi_device_event(
        131,
        6,
        9,
        102,
        0,
        wid,
        20,
        40,
        1 << 2,
        &[90],
    ));

    // 2-finger TouchBegin/Update/End followed by FocusOut cancelling finger 2.
    server.push_raw_and_sync(build_xi_device_event(
        131,
        18,
        9,
        200,
        1001,
        wid,
        40,
        60,
        0,
        &[],
    ));
    server.push_raw_and_sync(build_xi_device_event(
        131,
        19,
        9,
        201,
        1001,
        wid,
        50,
        70,
        0,
        &[],
    ));
    server.push_raw_and_sync(build_xi_device_event(
        131,
        20,
        9,
        202,
        1001,
        wid,
        50,
        70,
        0,
        &[],
    ));
    server.push_raw_and_sync(build_xi_device_event(
        131,
        18,
        9,
        203,
        1002,
        wid,
        80,
        90,
        0,
        &[],
    ));
    let mut focus_out = [0u8; 32];
    focus_out[0] = 10; // FocusOut
    focus_out[4..8].copy_from_slice(&wid.to_le_bytes());
    server.push_event_and_sync(focus_out);

    // Normal ConfigureNotify after variable-length XGE packets proves zero stream desync.
    let mut cfg_ev = [0u8; 32];
    cfg_ev[0] = 22;
    cfg_ev[4..8].copy_from_slice(&wid.to_le_bytes());
    cfg_ev[8..12].copy_from_slice(&wid.to_le_bytes());
    cfg_ev[20..22].copy_from_slice(&640u16.to_le_bytes());
    cfg_ev[22..24].copy_from_slice(&480u16.to_le_bytes());
    server.push_event_and_sync(cfg_ev);

    let shell_evs = x11.poll();
    assert!(shell_evs.contains(&ShellEvent::Resized {
        id,
        width: 320,
        height: 240,
        scale_factor: 2.0,
    }));
    let native_evs = x11.drain_native_events();
    let scrolls: Vec<f32> = native_evs
        .iter()
        .filter_map(|e| match *e {
            NativeEvent::Scroll { delta, .. } => Some(delta.dy),
            _ => None,
        })
        .collect();
    assert_eq!(
        scrolls,
        vec![32.0],
        "baseline + core wheel + DeviceChanged reset"
    );
    assert!(native_evs.contains(&NativeEvent::PointerCancel {
        id,
        pointer_id: 1002,
    }));

    // Active touch cap at 32 allows existing touch Update/End while rejecting 33rd Begin.
    let mut tracker = super::input::Xi2Tracker::new(super::wire::XiDeviceCaps {
        scroll_axes: BTreeMap::new(),
        has_touch: true,
        version: (2, 2),
    });
    for pid in 1..=32u32 {
        let ev = build_xi_device_event(131, 18, 9, 300, pid, wid, 10, 10, 0, &[]);
        assert!(tracker.decode_packet(&ev, 131).is_some());
    }
    let overflow = build_xi_device_event(131, 18, 9, 301, 99, wid, 10, 10, 0, &[]);
    assert!(tracker.decode_packet(&overflow, 131).is_none());
    let upd = build_xi_device_event(131, 19, 9, 302, 1, wid, 12, 14, 0, &[]);
    assert!(tracker.decode_packet(&upd, 131).is_some());
    let end = build_xi_device_event(131, 20, 9, 303, 1, wid, 12, 14, 0, &[]);
    assert!(tracker.decode_packet(&end, 131).is_some());

    // Zero increment must be rejected in Xi2 device capabilities.
    let mut cfg_zero = default_mock_config();
    cfg_zero.xi2 = Some(MockXi2Config {
        version: (2, 2),
        has_touch: false,
        scroll_source_id: 5,
        increment_zero: true,
    });
    let server_zero = MockX11Server::start(cfg_zero);
    let mut x11_zero = server_zero.connect();
    let (_, caps_zero) = x11_zero.conn_mut().init_xinput2().unwrap();
    assert!(caps_zero.scroll_axes.is_empty());

    // Close(id) cancels active touches too.
    server.push_raw_and_sync(build_xi_device_event(
        131,
        18,
        9,
        400,
        2001,
        wid,
        10,
        10,
        0,
        &[],
    ));
    let _ = x11.poll();
    x11.close(id).unwrap();
    let after_close = x11.drain_native_events();
    assert!(after_close.contains(&NativeEvent::PointerCancel {
        id,
        pointer_id: 2001,
    }));

    // Oversized XGE latches stream_desynced and fails explicitly.
    let mut huge = [0u8; 32];
    huge[0] = 35; // EV_GENERIC_EVENT
    huge[4..8].copy_from_slice(&0x0010_0000u32.to_le_bytes()); // 4 MiB > 64 KiB cap
    server.push_event_and_sync(huge);
    assert!(matches!(
        x11.conn_mut().drain_available_nonblocking(),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert!(matches!(
        x11.conn_mut().sync_input_focus(),
        Err(FormaError::InvalidOperation { .. })
    ));
}

#[test]
fn x11_vsync_driver_fallback_and_native_ffi_contract() {
    use crate::{VsyncDriver, VsyncFallbackReason, VsyncSource};
    use std::sync::atomic::AtomicU64;

    let mut drv = super::X11VsyncDriver::from_refresh_hz(Some(120.0));
    assert_eq!(drv.source(), VsyncSource::MonotonicFallback);
    assert_eq!(
        drv.fallback_reason(),
        Some(VsyncFallbackReason::DisplayHandleUnavailable)
    );
    assert!((drv.target_refresh_hz() - 120.0).abs() < 0.5);
    let period = drv.period_ns();
    assert!((7_916_666..=8_750_000).contains(&period), "period={period}");
    drv.set_refresh_hz(144.0);
    assert!((drv.target_refresh_hz() - 144.0).abs() < 0.5);

    static FAIL_REQ: AtomicBool = AtomicBool::new(false);
    static DESTROYED: AtomicBool = AtomicBool::new(false);
    static TICK_NS: AtomicU64 = AtomicU64::new(0);
    FAIL_REQ.store(false, Ordering::SeqCst);
    DESTROYED.store(false, Ordering::SeqCst);
    TICK_NS.store(8_333_333, Ordering::SeqCst);

    let ffi = super::X11VsyncFfi {
        create: || 1,
        destroy: |_| DESTROYED.store(true, Ordering::SeqCst),
        get_period_ns: |_| Some(8_333_333),
        request_frame: |_| {
            if FAIL_REQ.load(Ordering::SeqCst) {
                -1
            } else {
                0
            }
        },
        take_frame_ns: |_| {
            let v = TICK_NS.swap(0, Ordering::SeqCst);
            (v != 0).then_some(v)
        },
        now_ns: || 100_000_000,
    };
    let mut native = super::X11VsyncDriver::with_ffi(ffi);
    assert_eq!(native.source(), VsyncSource::Native);
    assert_eq!(native.poll_tick_ns(), Some(8_333_333));
    FAIL_REQ.store(true, Ordering::SeqCst);
    native.request_next_tick();
    assert_eq!(native.source(), VsyncSource::MonotonicFallback);
    assert_eq!(
        native.fallback_reason(),
        Some(VsyncFallbackReason::NativeRequestFailed)
    );
    assert!(DESTROYED.load(Ordering::SeqCst));
}

fn set_xi_root_xy(pkt: &mut [u8], root_x_px: i32, root_y_px: i32) {
    pkt[32..36].copy_from_slice(&(root_x_px << 16).to_le_bytes());
    pkt[36..40].copy_from_slice(&(root_y_px << 16).to_le_bytes());
}

#[test]
fn x11_xi_motion_emits_pointer_moved_and_updates_root_pointer() {
    let mut cfg = default_mock_config();
    cfg.xi2 = Some(MockXi2Config {
        version: (2, 2),
        has_touch: false,
        scroll_source_id: 9,
        increment_zero: false,
    });
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let id = x11.open(&WindowSpec::new("XI2-Move", 200, 150)).unwrap();
    x11.conn_mut().sync_input_focus().unwrap();
    let wid = x11.window_xid(id).unwrap();

    // 1. Pure non-scroll XI_Motion (no core MotionNotify sent) must emit PointerMoved
    //    with logical coordinates (scale = 2.0) and update last_pointer + last_root_pointer.
    let mut move_ev = build_xi_device_event(131, 6, 9, 500, 0, wid, 120, 80, 0, &[]);
    set_xi_root_xy(&mut move_ev, 520, 380);
    server.push_raw_and_sync(move_ev);
    let _ = x11.poll();
    assert_eq!(x11.last_pointer_state(id), Some(((60.0, 40.0), (520, 380))));
    let evs1 = x11.drain_native_events();
    assert_eq!(
        evs1,
        vec![NativeEvent::PointerMoved {
            id,
            x: 60.0,
            y: 40.0,
        }]
    );

    // 2. Stationary XI_Motion seeding scroll baseline updates root coords cleanly.
    let mut scroll_seed = build_xi_device_event(131, 6, 9, 501, 0, wid, 120, 80, 1 << 2, &[15]);
    set_xi_root_xy(&mut scroll_seed, 522, 382);
    server.push_raw_and_sync(scroll_seed);
    let _ = x11.poll();
    let _ = x11.drain_native_events();
    assert_eq!(x11.last_pointer_state(id), Some(((60.0, 40.0), (522, 382))));

    // 3. Stationary smooth-scroll XI_Motion updates last_root_pointer and emits Scroll
    //    without a spurious duplicate PointerMoved.
    let mut scroll_only = build_xi_device_event(131, 6, 9, 502, 0, wid, 120, 80, 1 << 2, &[30]);
    set_xi_root_xy(&mut scroll_only, 524, 384);
    server.push_raw_and_sync(scroll_only);
    let _ = x11.poll();
    assert_eq!(x11.last_pointer_state(id), Some(((60.0, 40.0), (524, 384))));
    let evs3 = x11.drain_native_events();
    assert_eq!(evs3.len(), 1, "expected only Scroll, got {evs3:?}");
    assert!(matches!(
        evs3[0],
        NativeEvent::Scroll {
            id: eid,
            x,
            y,
            delta,
            ..
        } if eid == id
            && (x - 60.0).abs() < f32::EPSILON
            && (y - 40.0).abs() < f32::EPSILON
            && (delta.dy - 32.0).abs() < f32::EPSILON
    ));

    // 4. Moving smooth-scroll XI_Motion emits PointerMoved AND Scroll and updates both coords.
    let mut move_scroll = build_xi_device_event(131, 6, 9, 503, 0, wid, 140, 100, 1 << 2, &[45]);
    set_xi_root_xy(&mut move_scroll, 540, 400);
    server.push_raw_and_sync(move_scroll);
    let _ = x11.poll();
    assert_eq!(x11.last_pointer_state(id), Some(((70.0, 50.0), (540, 400))));
    let evs4 = x11.drain_native_events();
    assert_eq!(
        evs4.len(),
        2,
        "expected PointerMoved + Scroll, got {evs4:?}"
    );
    assert_eq!(
        evs4[0],
        NativeEvent::PointerMoved {
            id,
            x: 70.0,
            y: 50.0,
        }
    );
    assert!(matches!(
        evs4[1],
        NativeEvent::Scroll {
            id: eid,
            x,
            y,
            delta,
            ..
        } if eid == id
            && (x - 70.0).abs() < f32::EPSILON
            && (y - 50.0).abs() < f32::EPSILON
            && (delta.dy - 32.0).abs() < f32::EPSILON
    ));
}

#[test]
fn x11_appearance_listener_syncs_signals_and_falls_back_when_absent() {
    let server = MockX11Server::start(default_mock_config());
    let mut x11 = X11Surface::connect_without_portal(X11DisplayConfig {
        display: Some(server.socket_path.clone()),
        xauthority_path: Some(server.xauth_path.clone()),
        client_side_decorations: false,
    })
    .unwrap();
    assert_eq!(x11.current_appearance(), (None, None));
    assert!(x11.take_appearance_events().is_empty());

    #[cfg(all(
        target_os = "linux",
        not(target_env = "ohos"),
        feature = "linux-portal"
    ))]
    {
        use std::io::Write;

        use forma_kernel::{ColorScheme, ContrastMode};

        use crate::linux::LinuxAppearanceEvent;
        use crate::linux::portal::mock_bus::{MockBusMode, MockPortalBus, setting_changed_msg};

        let srv = MockPortalBus::start(MockBusMode::Listener);
        x11.connect_appearance_listener_with(&srv.addr).unwrap();
        let mut peer = srv.take_peer();

        peer.write_all(
            &setting_changed_msg(20, "org.freedesktop.appearance", "color-scheme", 1)
                .encode()
                .unwrap(),
        )
        .unwrap();
        peer.write_all(
            &setting_changed_msg(21, "org.freedesktop.appearance", "color-scheme", 1)
                .encode()
                .unwrap(),
        )
        .unwrap();
        peer.write_all(
            &setting_changed_msg(22, "org.freedesktop.appearance", "contrast", 1)
                .encode()
                .unwrap(),
        )
        .unwrap();
        let _ = x11.poll();
        assert_eq!(
            x11.current_appearance(),
            (Some(ColorScheme::Dark), Some(ContrastMode::High))
        );
        assert_eq!(
            x11.take_appearance_events(),
            vec![
                LinuxAppearanceEvent::ColorSchemeChanged(ColorScheme::Dark),
                LinuxAppearanceEvent::ContrastModeChanged(ContrastMode::High),
            ]
        );
        assert!(matches!(
            x11.connect_appearance_listener_with("unix:path=/nonexistent/x.sock"),
            Err(FormaError::CapabilityDenied { .. })
        ));
        assert_eq!(
            x11.current_appearance(),
            (Some(ColorScheme::Dark), Some(ContrastMode::High))
        );
        drop(peer);
        let _ = x11.poll();
    }
}

#[test]
fn x11_grab_key_handles_lock_masks_and_fires_hotkey_trigger() {
    use crate::shell::{GlobalHotkeySpec, OsShell};

    let server = MockX11Server::start(default_mock_config());
    let mut x11 = server.connect();
    let handle = x11
        .register_global_hotkey(&GlobalHotkeySpec {
            shortcut: "Ctrl+Alt+K".to_owned(),
        })
        .expect("register X11 global hotkey");
    let expected_id = handle.id();

    let grabbed = server.wait_for_requests_with_opcode(33, 4);
    assert_eq!(grabbed.len(), 4, "must grab all 4 lock-mask permutations");

    // Inject EV_KEY_PRESS on root_window with Mod2Mask (NumLock) set alongside Ctrl+Alt.
    let keycode = x11
        .keyboard_map_for_test()
        .iter()
        .find_map(|(&kc, &ks)| (ks == u32::from(b'k')).then_some(kc))
        .expect("keycode for 'k'");
    let mut pkt = [0u8; 32];
    pkt[0] = super::wire::EV_KEY_PRESS;
    pkt[1] = keycode;
    pkt[12..16].copy_from_slice(&x11.root_window_for_test().to_le_bytes());
    let state =
        super::input::X11_CONTROL_MASK | super::input::X11_MOD1_MASK | super::wire::X11_MOD2_MASK;
    pkt[28..30].copy_from_slice(&state.to_le_bytes());
    server.send_event(pkt);
    let _ = x11.poll();
    assert_eq!(x11.take_hotkey_triggers(), vec![expected_id]);

    // Non-root window key press must NOT fire the global hotkey.
    let mut non_root = pkt;
    non_root[12..16].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    server.send_event(non_root);
    let _ = x11.poll();
    assert!(x11.take_hotkey_triggers().is_empty());

    x11.unregister_global_hotkey(handle).unwrap();
    let ungrabbed = server.wait_for_requests_with_opcode(34, 4);
    assert_eq!(
        ungrabbed.len(),
        4,
        "must ungrab all 4 lock-mask permutations"
    );
}

#[test]
fn x11_grab_key_rolls_back_earlier_masks_on_bad_access() {
    use crate::shell::{GlobalHotkeySpec, OsShell};

    let mut cfg = default_mock_config();
    cfg.fail_grab_key_on_nth = Some(3);
    let server = MockX11Server::start(cfg);
    let mut x11 = server.connect();
    let err = x11
        .register_global_hotkey(&GlobalHotkeySpec {
            shortcut: "Ctrl+Alt+K".to_owned(),
        })
        .expect_err("BadAccess must surface as Err");
    assert!(matches!(err, FormaError::InvalidOperation { .. }));
    let ungrabbed = server.wait_for_requests_with_opcode(34, 2);
    assert_eq!(
        ungrabbed.len(),
        2,
        "earlier grabbed lock masks must be rolled back"
    );
}

#[test]
fn x11_xdnd_source_negotiates_enter_position_status_drop_selection_finished_and_leave() {
    use super::dnd::{XdndAtoms, XdndSourceState};
    use super::wire::{ATOM_NONE, EV_CLIENT_MESSAGE, EV_SELECTION_REQUEST, X11Connection};
    use forma_kernel::ClipboardPayload;

    let server = MockX11Server::start(default_mock_config());
    let target = parse_display_target(&server.socket_path).unwrap();
    let mut conn = X11Connection::connect(&target, Some(&server.xauth_path)).unwrap();
    let incr = conn.intern_atom("INCR").unwrap();
    let atoms = XdndAtoms::intern(&mut conn, incr).unwrap();
    let src_wid = 0x1001u32;
    let dst_wid = 0x2002u32;
    let mut src = XdndSourceState::new();
    let payload = ClipboardPayload::from_plain_text("hello-xdnd");

    // Empty payload rejected with InvalidOperation.
    assert!(matches!(
        src.begin_drag(
            &mut conn,
            atoms,
            src_wid,
            Some((dst_wid, dst_wid, 5)),
            &ClipboardPayload::default(),
            (10, 20),
            1234,
        ),
        Err(FormaError::InvalidOperation { .. })
    ));

    // CurrentTime (0) timestamp rejected with CapabilityDenied.
    assert!(matches!(
        src.begin_drag(
            &mut conn,
            atoms,
            src_wid,
            Some((dst_wid, dst_wid, 5)),
            &payload,
            (10, 20),
            0,
        ),
        Err(FormaError::CapabilityDenied { .. })
    ));

    // Accept path: begin_drag -> XdndStatus(accept=1) -> release -> XdndDrop -> SelectionRequest -> XdndFinished.
    src.begin_drag(
        &mut conn,
        atoms,
        src_wid,
        Some((dst_wid, dst_wid, 9)), // clamped to Xdnd v5
        &payload,
        (10, 20),
        1234,
    )
    .unwrap();
    assert!(src.is_active());

    let mut status = [0u8; 32];
    status[0] = EV_CLIENT_MESSAGE;
    status[1] = 32;
    status[4..8].copy_from_slice(&src_wid.to_le_bytes());
    status[8..12].copy_from_slice(&atoms.status.to_le_bytes());
    status[12..16].copy_from_slice(&dst_wid.to_le_bytes());
    status[16..20].copy_from_slice(&1u32.to_le_bytes()); // accept
    assert!(src.on_xdnd_status(atoms, &status));
    assert!(src.on_button_release(&mut conn, atoms, 1235).unwrap());

    let mut sel_req = [0u8; 32];
    sel_req[0] = EV_SELECTION_REQUEST;
    sel_req[4..8].copy_from_slice(&1235u32.to_le_bytes());
    sel_req[12..16].copy_from_slice(&dst_wid.to_le_bytes());
    sel_req[16..20].copy_from_slice(&atoms.selection.to_le_bytes());
    sel_req[20..24].copy_from_slice(&atoms.utf8_string.to_le_bytes());
    sel_req[24..28].copy_from_slice(&ATOM_NONE.to_le_bytes());
    assert!(
        src.handle_selection_request(&mut conn, atoms, &sel_req)
            .unwrap()
    );

    let mut finished = [0u8; 32];
    finished[0] = EV_CLIENT_MESSAGE;
    finished[1] = 32;
    finished[4..8].copy_from_slice(&src_wid.to_le_bytes());
    finished[8..12].copy_from_slice(&atoms.finished.to_le_bytes());
    finished[12..16].copy_from_slice(&dst_wid.to_le_bytes());
    assert!(src.on_xdnd_finished(atoms, &finished));
    assert!(!src.is_active());

    // Reject path: XdndStatus(accept=0) -> release sends XdndLeave and clears state.
    src.begin_drag(
        &mut conn,
        atoms,
        src_wid,
        Some((dst_wid, dst_wid, 5)),
        &payload,
        (10, 20),
        2000,
    )
    .unwrap();
    status[16..20].copy_from_slice(&0u32.to_le_bytes());
    assert!(src.on_xdnd_status(atoms, &status));
    assert!(src.on_button_release(&mut conn, atoms, 2001).unwrap());
    assert!(!src.is_active());

    // Verify SetSelectionOwner used non-zero timestamp and SendEvent delivered Enter, Position, Drop, SelectionNotify, Leave.
    std::thread::sleep(Duration::from_millis(30));
    let state = server.state.lock().unwrap();
    for msg in ["XdndEnter", "XdndPosition", "XdndDrop", "XdndLeave"] {
        assert!(
            state.sent_xdnd_messages.iter().any(|m| m == msg),
            "missing {msg} in {:?}",
            state.sent_xdnd_messages
        );
    }
    assert!(state.selection_notify_sent, "missing SelectionNotify");
    assert_eq!(
        state.selection_owner_time, 2000,
        "SetSelectionOwner must pass non-CurrentTime timestamp"
    );
}

#[test]
fn x11_xdnd_source_incr_sets_property_change_mask_discovers_proxy_handles_self_drag_and_clears_selection()
 {
    use super::dnd::{XdndAtoms, XdndSourceState};
    use super::wire::{
        ATOM_ATOM, ATOM_NONE, ATOM_WINDOW, EM_PROPERTY_CHANGE, EV_CLIENT_MESSAGE,
        EV_SELECTION_REQUEST, X11Connection,
    };
    use forma_kernel::ClipboardPayload;

    let root_win = 1u32;
    let src_wid = 0x1001u32;
    let target_wid = 0x3001u32;
    let proxy_wid = 0x4001u32;
    let mut cfg = default_mock_config();
    cfg.translate_coords = Some(Arc::new(move |dst_win, rx, ry| {
        if dst_win == root_win && (40..100).contains(&rx) && (40..100).contains(&ry) {
            target_wid
        } else if dst_win == root_win && (0..20).contains(&rx) && (0..20).contains(&ry) {
            src_wid
        } else {
            0
        }
    }));
    cfg.window_props.insert(
        (target_wid, "XdndProxy".to_owned()),
        (ATOM_WINDOW, proxy_wid.to_le_bytes().to_vec()),
    );
    cfg.window_props.insert(
        (proxy_wid, "XdndProxy".to_owned()),
        (ATOM_WINDOW, proxy_wid.to_le_bytes().to_vec()),
    );
    cfg.window_props.insert(
        (proxy_wid, "XdndAware".to_owned()),
        (ATOM_ATOM, 7u32.to_le_bytes().to_vec()),
    );

    let server = MockX11Server::start(cfg);
    let target = parse_display_target(&server.socket_path).unwrap();
    let mut conn = X11Connection::connect(&target, Some(&server.xauth_path)).unwrap();
    let incr = conn.intern_atom("INCR").unwrap();
    let atoms = XdndAtoms::intern(&mut conn, incr).unwrap();
    let prop_atom = conn.intern_atom("XDND_INCR_PROP").unwrap();

    // 1. Over bare root returns None without falling back to QueryTree.
    assert_eq!(
        XdndSourceState::discover_target_window(&mut conn, atoms, root_win, src_wid, 900, 900)
            .unwrap(),
        None
    );
    // 2. Over source window returns None.
    assert_eq!(
        XdndSourceState::discover_target_window(&mut conn, atoms, root_win, src_wid, 10, 10)
            .unwrap(),
        None
    );
    // 3. Over target window resolves self-verified XdndProxy and clamps version to 5.
    assert_eq!(
        XdndSourceState::discover_target_window(&mut conn, atoms, root_win, src_wid, 50, 60)
            .unwrap(),
        Some((target_wid, proxy_wid, 5))
    );

    // 4. Drag starting over source_wid (target = None) activates tracking and waits for MotionNotify.
    let big_text: String = "X".repeat(300_000);
    let big_payload = ClipboardPayload::from_plain_text(big_text.clone());
    let mut src = XdndSourceState::new();
    src.begin_drag(
        &mut conn,
        atoms,
        src_wid,
        None,
        &big_payload,
        (10, 10),
        5000,
    )
    .unwrap();
    assert!(src.is_active());
    assert!(!src.is_drop_sent());

    // MotionNotify entering target emits XdndEnter + XdndPosition.
    src.on_motion_notify(&mut conn, atoms, root_win, 50, 60, 5001)
        .unwrap();

    // Accept and drop; post-drop MotionNotify must be suppressed.
    let mut status = [0u8; 32];
    status[0] = EV_CLIENT_MESSAGE;
    status[1] = 32;
    status[4..8].copy_from_slice(&src_wid.to_le_bytes());
    status[8..12].copy_from_slice(&atoms.status.to_le_bytes());
    status[12..16].copy_from_slice(&target_wid.to_le_bytes());
    status[16..20].copy_from_slice(&1u32.to_le_bytes());
    assert!(src.on_xdnd_status(atoms, &status));
    assert!(src.on_button_release(&mut conn, atoms, 5002).unwrap());
    assert!(src.is_drop_sent());
    src.on_motion_notify(&mut conn, atoms, root_win, 900, 900, 5003)
        .unwrap();

    // 5. > 256 KiB SelectionRequest must select PropertyChangeMask BEFORE SelectionNotify and stream INCR chunks.
    let mut sel_req = [0u8; 32];
    sel_req[0] = EV_SELECTION_REQUEST;
    sel_req[4..8].copy_from_slice(&5002u32.to_le_bytes());
    sel_req[12..16].copy_from_slice(&target_wid.to_le_bytes());
    sel_req[16..20].copy_from_slice(&atoms.selection.to_le_bytes());
    sel_req[20..24].copy_from_slice(&atoms.utf8_string.to_le_bytes());
    sel_req[24..28].copy_from_slice(&prop_atom.to_le_bytes());
    assert!(
        src.handle_selection_request(&mut conn, atoms, &sel_req)
            .unwrap()
    );
    let mut prop_del = [0u8; 32];
    prop_del[0] = 28;
    prop_del[4..8].copy_from_slice(&target_wid.to_le_bytes());
    prop_del[8..12].copy_from_slice(&prop_atom.to_le_bytes());
    prop_del[16] = 1; // PropertyDelete
    for _ in 0..8 {
        src.on_property_delete(&mut conn, &prop_del).unwrap();
    }

    // 6. Foreign SelectionClear ignored; XdndSelection SelectionClear clears active drag state.
    assert!(!src.on_selection_clear(ATOM_NONE, atoms));
    assert!(src.is_active());
    assert!(src.on_selection_clear(atoms.selection, atoms));
    assert!(!src.is_active());
    assert!(!src.is_drop_sent());

    std::thread::sleep(Duration::from_millis(30));
    let state = server.state.lock().unwrap();
    assert!(
        !state.query_tree_called,
        "must never fall back to QueryTree"
    );
    assert_eq!(
        state.sent_xdnd_messages,
        vec!["XdndEnter", "XdndPosition", "XdndDrop"],
        "post-drop MotionNotify must emit zero extra Xdnd messages"
    );
    let expected_cwa = format!("CWA:{target_wid}:{EM_PROPERTY_CHANGE:#x}");
    let cwa_pos = state
        .xdnd_wire_order
        .iter()
        .position(|s| s == &expected_cwa)
        .unwrap_or_else(|| panic!("missing {expected_cwa} in {:?}", state.xdnd_wire_order));
    let incr_pos = state
        .xdnd_wire_order
        .iter()
        .position(|s| s == &format!("INCR:{target_wid}:XDND_INCR_PROP"))
        .unwrap_or_else(|| panic!("missing INCR property write in {:?}", state.xdnd_wire_order));
    let notify_pos = state
        .xdnd_wire_order
        .iter()
        .position(|s| s == "SelectionNotify")
        .unwrap_or_else(|| panic!("missing SelectionNotify in {:?}", state.xdnd_wire_order));
    assert!(
        cwa_pos < notify_pos && incr_pos < notify_pos,
        "PropertyChangeMask and INCR must precede SelectionNotify: {:?}",
        state.xdnd_wire_order
    );
    let chunks: Vec<&Vec<u8>> = state
        .changed_properties
        .iter()
        .filter(|(w, n, _)| *w == target_wid && n == "XDND_INCR_PROP")
        .map(|(_, _, d)| d)
        .collect();
    assert!(
        chunks.len() >= 3,
        "expected header + data chunks + terminator"
    );
    assert_eq!(
        chunks.last().unwrap().len(),
        0,
        "INCR must terminate with empty property write"
    );
    let mut reassembled = Vec::new();
    for chunk in &chunks[1..chunks.len() - 1] {
        reassembled.extend_from_slice(chunk);
    }
    assert_eq!(reassembled, big_text.as_bytes());
}

#[test]
fn x11_dlclose_on_init_failure() {
    use std::cell::{Cell, RefCell};

    use super::wire::DlCloseGuard;

    let run_init = |xcb_ok: bool, vk_ok: bool, syms_ok: bool| {
        let closed = RefCell::new(Vec::<&'static str>::new());
        let vk_opened = Cell::new(false);
        let out = (|| -> Option<(&'static str, &'static str)> {
            if !xcb_ok {
                return None;
            }
            let xcb_guard = DlCloseGuard::new("xcb", |h| closed.borrow_mut().push(h));
            vk_opened.set(true);
            if !vk_ok {
                return None;
            }
            let vk_guard = DlCloseGuard::new("vk", |h| closed.borrow_mut().push(h));
            if !syms_ok {
                return None;
            }
            Some((xcb_guard.into_raw()?, vk_guard.into_raw()?))
        })();
        (out, closed.into_inner(), vk_opened.get())
    };

    // xcb dlopen failure skips opening libvulkan.so.1.
    let (out, closed, vk_opened) = run_init(false, true, true);
    assert_eq!(out, None);
    assert!(closed.is_empty());
    assert!(!vk_opened);

    // vk dlopen failure closes xcb handle.
    let (out, closed, vk_opened) = run_init(true, false, true);
    assert_eq!(out, None);
    assert!(vk_opened);
    assert_eq!(closed, vec!["xcb"]);

    // load_sym failure closes both handles in LIFO order.
    let (out, closed, vk_opened) = run_init(true, true, false);
    assert_eq!(out, None);
    assert!(vk_opened);
    assert_eq!(closed, vec!["vk", "xcb"]);

    // Full success disarms both guards via into_raw().
    let (out, closed, vk_opened) = run_init(true, true, true);
    assert_eq!(out, Some(("xcb", "vk")));
    assert!(vk_opened);
    assert!(closed.is_empty());
}

#[test]
fn x11_clipboard_inbound_incr() {
    // 1. Multi-chunk assembly deletes property after initial INCR and every chunk until terminator.
    let mut cfg = default_mock_config();
    cfg.incr_script = Some(MockIncrScript {
        hint_bytes: 18,
        chunks: vec![b"hello-".to_vec(), b"incr-".to_vec(), b"world!".to_vec()],
        send_terminator: true,
        delay_first_chunk: false,
    });
    let srv = MockX11Server::start(cfg);
    let mut x11 = srv.connect();
    let _ = x11.open(&WindowSpec::new("IncrOk", 16, 16)).unwrap();
    let got = x11.request_clipboard_text().unwrap();
    assert_eq!(got.as_deref(), Some("hello-incr-world!"));
    // Flush trailing void `DeleteProperty` after zero-length terminator before inspecting mock state.
    x11.conn_mut().sync_input_focus().unwrap();
    let del_count = srv
        .state
        .lock()
        .unwrap()
        .deleted_properties
        .iter()
        .filter(|(_, name)| name == "FORMA_CLIPBOARD")
        .count();
    assert_eq!(
        del_count, 5,
        "must delete property after INCR marker + 3 chunks + zero-length terminator"
    );

    // 2. Rejects oversized streams (> max_wire_bytes) via hint AND mid-stream accumulation.
    let mut ov_cfg = default_mock_config();
    ov_cfg.incr_script = Some(MockIncrScript {
        hint_bytes: 0,
        chunks: vec![vec![b'a'; 16], vec![b'b'; 16]],
        send_terminator: true,
        delay_first_chunk: false,
    });
    let ov_srv = MockX11Server::start(ov_cfg);
    let mut ov_x11 = ov_srv.connect();
    let ov_id = ov_x11.open(&WindowSpec::new("IncrOv", 16, 16)).unwrap();
    let ov_wid = ov_x11.window_xid(ov_id).unwrap();
    let atoms = super::clipboard::ClipboardAtoms::intern(ov_x11.conn_mut()).unwrap();
    let mut clip = super::clipboard::X11ClipboardState::new();
    let res = clip.request_text_bounded(
        ov_x11.conn_mut(),
        atoms,
        ov_wid,
        24,
        Duration::from_millis(200),
    );
    assert!(
        matches!(res, Err(FormaError::InvalidOperation { .. })),
        "oversized INCR must fail with InvalidOperation, got {res:?}"
    );
    ov_x11.conn_mut().sync_input_focus().unwrap();
    let ov_dels = ov_srv
        .state
        .lock()
        .unwrap()
        .deleted_properties
        .iter()
        .filter(|(_, name)| name == "FORMA_CLIPBOARD")
        .count();
    assert!(ov_dels >= 2, "must delete property to abort oversized INCR");

    // 3. Rejects oversized initial INCR lower-bound hint immediately.
    let mut hint_cfg = default_mock_config();
    hint_cfg.incr_script = Some(MockIncrScript {
        hint_bytes: (MAX_CLIPBOARD_BYTES + 1) as u32,
        chunks: Vec::new(),
        send_terminator: false,
        delay_first_chunk: false,
    });
    let hint_srv = MockX11Server::start(hint_cfg);
    let mut hint_x11 = hint_srv.connect();
    let _ = hint_x11.open(&WindowSpec::new("IncrHint", 16, 16)).unwrap();
    assert!(matches!(
        hint_x11.request_clipboard_text(),
        Err(FormaError::InvalidOperation { .. })
    ));

    // 4. Abandoned INCR transfer (sender disappears before terminator) times out cleanly.
    let mut ab_cfg = default_mock_config();
    ab_cfg.incr_script = Some(MockIncrScript {
        hint_bytes: 12,
        chunks: vec![b"partial".to_vec()],
        send_terminator: false,
        delay_first_chunk: false,
    });
    let ab_srv = MockX11Server::start(ab_cfg);
    let mut ab_x11 = ab_srv.connect();
    let ab_id = ab_x11.open(&WindowSpec::new("IncrAb", 16, 16)).unwrap();
    let ab_wid = ab_x11.window_xid(ab_id).unwrap();
    let ab_atoms = super::clipboard::ClipboardAtoms::intern(ab_x11.conn_mut()).unwrap();
    let mut ab_clip = super::clipboard::X11ClipboardState::new();
    let start = std::time::Instant::now();
    let ab_res = ab_clip.request_text_bounded(
        ab_x11.conn_mut(),
        ab_atoms,
        ab_wid,
        1024,
        Duration::from_millis(80),
    );
    assert!(
        matches!(ab_res, Err(FormaError::InvalidOperation { .. })),
        "abandoned INCR must time out cleanly, got {ab_res:?}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "abandoned INCR timeout did not honor deadline"
    );

    // 5. Back-to-back INCR transfers on the SAME (window, property) with no intervening poll():
    //    (a) valid INCR -> trailing PropertyDelete must not poison transfer 2's awaiting_delete;
    //    (b) aborted oversized INCR -> trailing PropertyDelete/NewValue must not poison transfer 3.
    let b2b_cfg = default_mock_config();
    *b2b_cfg.incr_scripts.lock().unwrap() = VecDeque::from([
        MockIncrScript {
            hint_bytes: 5,
            chunks: vec![b"fi".to_vec(), b"rst".to_vec()],
            send_terminator: true,
            delay_first_chunk: false,
        },
        MockIncrScript {
            hint_bytes: 6,
            chunks: vec![b"sec".to_vec(), b"ond".to_vec()],
            send_terminator: true,
            delay_first_chunk: true,
        },
        MockIncrScript {
            hint_bytes: 0,
            chunks: vec![vec![b'x'; 16], vec![b'y'; 16]],
            send_terminator: true,
            delay_first_chunk: false,
        },
        MockIncrScript {
            hint_bytes: 5,
            chunks: vec![b"th".to_vec(), b"ird".to_vec()],
            send_terminator: true,
            delay_first_chunk: true,
        },
    ]);
    let b2b_srv = MockX11Server::start(b2b_cfg);
    let mut b2b_x11 = b2b_srv.connect();
    let b2b_id = b2b_x11.open(&WindowSpec::new("IncrB2b", 16, 16)).unwrap();
    let b2b_wid = b2b_x11.window_xid(b2b_id).unwrap();
    let b2b_atoms = super::clipboard::ClipboardAtoms::intern(b2b_x11.conn_mut()).unwrap();
    let mut b2b_clip = super::clipboard::X11ClipboardState::new();
    // (a) valid -> valid immediately without poll().
    assert_eq!(
        b2b_x11.request_clipboard_text().unwrap().as_deref(),
        Some("first")
    );
    assert_eq!(
        b2b_x11.request_clipboard_text().unwrap().as_deref(),
        Some("second")
    );
    // (b) aborted oversized -> valid immediately without poll().
    assert!(matches!(
        b2b_clip.request_text_bounded(
            b2b_x11.conn_mut(),
            b2b_atoms,
            b2b_wid,
            24,
            Duration::from_millis(200),
        ),
        Err(FormaError::InvalidOperation { .. })
    ));
    assert_eq!(
        b2b_clip
            .request_text_bounded(
                b2b_x11.conn_mut(),
                b2b_atoms,
                b2b_wid,
                1024,
                Duration::from_millis(200),
            )
            .unwrap()
            .as_deref(),
        Some("third")
    );
}

#[test]
fn x11_xim_preedit_callbacks() {
    use super::input::{XimFfi, XimPreeditBuffer, XimPreeditEvent, XimState};

    // Pure-Rust buffer semantics: CJK multi-byte replacement, deletion, caret clamp, done reset.
    let mut buf = XimPreeditBuffer::default();
    assert_eq!(buf.apply(XimPreeditEvent::Started), Some(String::new()));
    assert_eq!(
        buf.apply(XimPreeditEvent::Draw {
            chg_first: 0,
            chg_length: 0,
            text: Some("nihao".to_owned()),
            caret: 5,
        }),
        Some("nihao".to_owned())
    );
    assert_eq!(buf.caret(), 5);
    assert_eq!(
        buf.apply(XimPreeditEvent::Draw {
            chg_first: 0,
            chg_length: 5,
            text: Some("你好".to_owned()),
            caret: 99,
        }),
        Some("你好".to_owned())
    );
    assert_eq!(buf.caret(), 2);
    assert_eq!(
        buf.apply(XimPreeditEvent::Caret { position: 1 }),
        Some("你好".to_owned())
    );
    assert_eq!(buf.caret(), 1);
    assert_eq!(
        buf.apply(XimPreeditEvent::Draw {
            chg_first: 1,
            chg_length: 1,
            text: None,
            caret: 1,
        }),
        Some("你".to_owned())
    );
    assert_eq!(buf.apply(XimPreeditEvent::Done), None);
    assert!(buf.text().is_empty());

    // Injectable XimFfi lifecycle including setlocale(LC_CTYPE, "") gate and preedit drain.
    static LOCALE_CALLED: AtomicBool = AtomicBool::new(false);
    static QUEUED: Mutex<Vec<XimPreeditEvent>> = Mutex::new(Vec::new());
    LOCALE_CALLED.store(false, Ordering::SeqCst);
    QUEUED.lock().unwrap().clear();

    let ffi = XimFfi {
        open_im: |_disp| {
            LOCALE_CALLED.store(true, Ordering::SeqCst);
            7
        },
        close_im: |_h| {},
        create_ic: |_h, _wid| true,
        destroy_ic: |_h, _wid| {
            QUEUED.lock().unwrap().clear();
        },
        set_ic_focus: |_h, _wid| {},
        unset_ic_focus: |_h, _wid| {},
        set_ic_spot: |_h, _wid, _x, _y| true,
        filter_event: |_h, _wid, _root, _pkt| {
            QUEUED.lock().unwrap().extend([
                XimPreeditEvent::Started,
                XimPreeditEvent::Draw {
                    chg_first: 0,
                    chg_length: 0,
                    text: Some("かな".to_owned()),
                    caret: 2,
                },
            ]);
            true
        },
        lookup_utf8: |_h, _wid, _root, _pkt| None,
        drain_preedit: |_h, _wid| std::mem::take(&mut *QUEUED.lock().unwrap()),
    };

    let mut xim = XimState::with_ffi(ffi, Some(":0"));
    assert!(LOCALE_CALLED.load(Ordering::SeqCst));
    assert!(xim.create_ic(101));
    let mut pkt = [0u8; 32];
    pkt[0] = 2;
    assert!(xim.filter_key_event(101, 1, &pkt));
    let events = xim.drain_preedit_events(101);
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[1],
        (
            101,
            super::input::XimPreeditUpdate::Updated("かな".to_owned())
        )
    );

    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    {
        assert!(super::ffi::ensure_ctype_locale_for_test());
        let native = super::ffi::exercise_preedit_callbacks_for_test();
        assert_eq!(
            native,
            vec!["start", "draw:你好:2", "draw:你世界:3", "draw:你:1", "done"]
        );
    }
}

#[test]
fn x11_popup_and_resize() {
    use forma_kernel::{BackdropKind, ResizeEdge, WindowChromeSpec};

    use crate::shell::{NativePopupKind, NativePopupSpec, OsShell};

    let mut cfg = default_mock_config();
    cfg.translate_coords = Some(Arc::new(|_dst, _x, _y| 0));
    let srv = MockX11Server::start(cfg);
    let mut x11 = srv.connect();
    assert!(
        x11.capabilities()
            .contains(PlatformCapabilities::NATIVE_POPUP)
    );
    let parent = x11.open(&WindowSpec::new("Main", 400, 300)).unwrap();
    let parent_xid = x11.window_xid(parent).unwrap();

    let popup = x11
        .open_popup(
            parent,
            &NativePopupSpec {
                kind: NativePopupKind::Menu,
                anchor: Rect {
                    x: 20.0,
                    y: 30.0,
                    width: 80.0,
                    height: 24.0,
                },
                width: 120,
                height: 90,
                grab: true,
            },
        )
        .unwrap();
    assert_eq!(popup.parent, parent);
    let popup_xid = x11.window_xid(popup.window).unwrap();

    {
        let st = srv.state.lock().unwrap();
        let detail = st
            .created_window_details
            .iter()
            .find(|d| d.0 == popup_xid)
            .expect("popup CreateWindow missing");
        assert!(detail.6, "popup must set override_redirect = true");
        // Default mock scale is 2.0x; anchor (20, 30+24) -> (40, 108) physical px.
        assert_eq!((detail.1, detail.2), (40, 108));
        assert!(
            st.changed_properties
                .iter()
                .any(|(w, name, val)| *w == popup_xid
                    && name == "WM_TRANSIENT_FOR"
                    && val == &parent_xid.to_le_bytes()),
            "popup must set WM_TRANSIENT_FOR to parent"
        );
        assert!(
            st.grab_pointer_calls
                .iter()
                .any(|(w, _, _)| *w == popup_xid),
            "grab=true popup must issue GrabPointer"
        );
    }

    // Invalid popup specs rejected cleanly.
    assert!(matches!(
        x11.open_popup(
            parent,
            &NativePopupSpec {
                kind: NativePopupKind::Tooltip,
                anchor: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
                width: 0,
                height: 20,
                grab: false,
            },
        ),
        Err(FormaError::InvalidOperation { .. })
    ));

    // Closing popup releases pointer grab before destroying window.
    x11.close(popup.window).unwrap();
    x11.conn_mut().sync_input_focus().unwrap();
    assert_eq!(srv.state.lock().unwrap().ungrab_pointer_calls, 1);
    assert!(
        srv.state
            .lock()
            .unwrap()
            .destroyed_windows
            .contains(&popup_xid)
    );

    // Parent close cascade-closes active grab popup.
    let popup_a = x11
        .open_popup(
            parent,
            &NativePopupSpec {
                kind: NativePopupKind::Popover,
                anchor: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
                width: 80,
                height: 60,
                grab: true,
            },
        )
        .unwrap();
    let popup_b = x11
        .open_popup(
            parent,
            &NativePopupSpec {
                kind: NativePopupKind::Menu,
                anchor: Rect {
                    x: 12.0,
                    y: 12.0,
                    width: 10.0,
                    height: 10.0,
                },
                width: 80,
                height: 60,
                grab: true,
            },
        )
        .unwrap();
    let popup_b_xid = x11.window_xid(popup_b.window).unwrap();
    // Closing earlier popup A must NOT release popup B's newer active pointer grab.
    x11.close(popup_a.window).unwrap();
    x11.conn_mut().sync_input_focus().unwrap();
    assert_eq!(srv.state.lock().unwrap().ungrab_pointer_calls, 1);

    let popup2_xid = popup_b_xid;

    // Verify all 8 _NET_WM_MOVERESIZE resize direction constants.
    let expected = [
        (ResizeEdge::TopLeft, 0u32),
        (ResizeEdge::Top, 1),
        (ResizeEdge::TopRight, 2),
        (ResizeEdge::Right, 3),
        (ResizeEdge::BottomRight, 4),
        (ResizeEdge::Bottom, 5),
        (ResizeEdge::BottomLeft, 6),
        (ResizeEdge::Left, 7),
    ];
    for (edge, dir) in expected {
        x11.begin_interactive_resize(parent, edge).unwrap();
        x11.conn_mut().sync_input_focus().unwrap();
        let st = srv.state.lock().unwrap();
        let last = st.client_messages.last().expect("missing ClientMessage");
        assert_eq!(last.0, parent_xid);
        assert_eq!(last.1, "_NET_WM_MOVERESIZE");
        assert_eq!(last.2[2], dir, "direction mismatch for {edge:?}");
    }

    // With chrome_specs active, resize denied when pointer is inside client area.
    x11.apply_window_chrome(
        parent,
        &WindowChromeSpec {
            title: "Main".to_owned(),
            decorations: false,
            transparent_titlebar: false,
            drag_regions: Vec::new(),
            resize_border_px: 6.0,
            backdrop: BackdropKind::None,
        },
    )
    .unwrap();
    let mut motion = [0u8; 32];
    motion[0] = 6; // MotionNotify
    motion[12..16].copy_from_slice(&parent_xid.to_le_bytes());
    motion[24..26].copy_from_slice(&200i16.to_le_bytes());
    motion[26..28].copy_from_slice(&150i16.to_le_bytes());
    srv.push_event_and_sync(motion);
    let _ = x11.poll();
    assert!(matches!(
        x11.begin_interactive_resize(parent, ResizeEdge::BottomRight),
        Err(FormaError::InvalidOperation { .. })
    ));

    x11.close(parent).unwrap();
    x11.conn_mut().sync_input_focus().unwrap();
    let st = srv.state.lock().unwrap();
    assert_eq!(st.ungrab_pointer_calls, 2);
    let p2_pos = st.destroyed_windows.iter().position(|&w| w == popup2_xid);
    let pa_pos = st.destroyed_windows.iter().position(|&w| w == parent_xid);
    assert!(p2_pos < pa_pos, "popup must destroy before parent window");
}

#[test]
fn x11_randr_per_monitor_dpi() {
    use crate::VsyncDriver;

    let mut cfg = default_mock_config();
    cfg.randr_monitors = Some(vec![
        MockRandrMonitor {
            output_id: 20,
            crtc_id: 10,
            mode_id: 90,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            mm_w: 508, // ~96 DPI -> 1.0x
            dot_clock: 148_500_000,
            h_total: 2200,
            v_total: 1125, // 60 Hz
            is_primary: false,
        },
        MockRandrMonitor {
            output_id: 21,
            crtc_id: 11,
            mode_id: 91,
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
            mm_w: 254, // ~192 DPI -> 2.0x
            dot_clock: 297_000_000,
            h_total: 2200,
            v_total: 1125, // 120 Hz
            is_primary: true,
        },
    ]);
    let srv = MockX11Server::start(cfg);
    let mut x11 = srv.connect();
    let id = x11.open(&WindowSpec::new("MultiMon", 200, 150)).unwrap();
    let wid = x11.window_xid(id).unwrap();

    // Move window center into monitor 20 (x=100, y=100, w=200, h=200 -> center (200, 200)).
    let send_cfg = |x: i16, y: i16, w: u16, h: u16| {
        let mut ev = [0u8; 32];
        ev[0] = 22 | 0x80; // synthetic ConfigureNotify (root-relative)
        ev[8..12].copy_from_slice(&wid.to_le_bytes());
        ev[16..18].copy_from_slice(&x.to_le_bytes());
        ev[18..20].copy_from_slice(&y.to_le_bytes());
        ev[20..22].copy_from_slice(&w.to_le_bytes());
        ev[22..24].copy_from_slice(&h.to_le_bytes());
        srv.push_event_and_sync(ev);
    };

    send_cfg(100, 100, 200, 200);
    let evs1 = x11.poll();
    assert!(
        evs1.iter()
            .any(|e| matches!(e, ShellEvent::ScaleChanged { id: eid, scale_factor } if *eid == id && (*scale_factor - 1.0).abs() < 0.05)),
        "expected ScaleChanged(~1.0) on left monitor, got {evs1:?}"
    );
    assert!((x11.scale_factor(id).unwrap() - 1.0).abs() < 0.05);
    assert!((x11.vsync_driver().target_refresh_hz() - 60.0).abs() < 1.0);

    // Move window center right onto boundary x=1920 -> monitor 21 [1920, 3840) wins.
    send_cfg(1820, 100, 200, 200);
    let evs2 = x11.poll();
    assert!(
        evs2.iter()
            .any(|e| matches!(e, ShellEvent::ScaleChanged { id: eid, scale_factor } if *eid == id && (*scale_factor - 2.0).abs() < 0.05)),
        "expected ScaleChanged(~2.0) at boundary x=1920, got {evs2:?}"
    );
    assert!((x11.scale_factor(id).unwrap() - 2.0).abs() < 0.05);
    assert!((x11.vsync_driver().target_refresh_hz() - 120.0).abs() < 1.0);

    // Window center outside all monitors falls back to primary monitor 21 (2.0x).
    send_cfg(5000, 5000, 200, 200);
    let _ = x11.poll();
    assert!((x11.scale_factor(id).unwrap() - 2.0).abs() < 0.05);

    // Opening a new window directly on secondary monitor 20 (1.0x) resolves DPI immediately in open().
    let mut cfg_left = default_mock_config();
    cfg_left.randr_monitors = Some(vec![
        MockRandrMonitor {
            output_id: 20,
            crtc_id: 10,
            mode_id: 90,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            mm_w: 508, // ~1.0x
            dot_clock: 148_500_000,
            h_total: 2200,
            v_total: 1125,
            is_primary: false,
        },
        MockRandrMonitor {
            output_id: 21,
            crtc_id: 11,
            mode_id: 91,
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
            mm_w: 254, // ~2.0x
            dot_clock: 297_000_000,
            h_total: 2200,
            v_total: 1125,
            is_primary: true,
        },
    ]);
    let srv_left = MockX11Server::start(cfg_left);
    let mut x11_left = srv_left.connect();
    let id_left = x11_left
        .open(&WindowSpec::new("OpenLeft", 100, 100))
        .unwrap();
    assert!(
        (x11_left.scale_factor(id_left).unwrap() - 1.0).abs() < 0.05,
        "open() at origin (0,0) must pick left monitor 20 (~1.0x), got {:?}",
        x11_left.scale_factor(id_left)
    );

    // Overflow safety on extreme coordinates MUST match non-primary edge monitor rather than fallback.
    let edge_mons = [
        super::wire::RandrMonitor {
            output_id: 99,
            x: 0,
            y: 0,
            width: 100,
            height: 100,
            scale_factor: 1.0,
            refresh_hz: None,
            is_primary: true,
        },
        super::wire::RandrMonitor {
            output_id: 1,
            x: i32::MAX - 10,
            y: 0,
            width: 1000,
            height: 1000,
            scale_factor: 1.5,
            refresh_hz: None,
            is_primary: false,
        },
    ];
    assert_eq!(
        super::wire::select_randr_monitor_for_center(&edge_mons, i32::MAX, 50).map(|m| m.output_id),
        Some(1)
    );
}
