//! 纯安全 `wayland-client` + `xdg_shell` 协议客户端与双缓冲 `wl_shm` 池实现。

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use forma_kernel::{CursorIcon, FormaError, Rect, ScrollPhase};
use forma_runtime::native::NativeEvent;
use forma_runtime::{ImeCursorRect, ImeEvent, ShellEvent, WindowId};
use wayland_client::backend::{ObjectId, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
    wl_data_source, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface, wl_touch,
};
use wayland_client::{
    Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle, WEnum, event_created_child,
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1,
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1, wp_fractional_scale_v1,
};
use wayland_protocols::wp::text_input::zv3::client::{
    zwp_text_input_manager_v3, zwp_text_input_v3,
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1, zxdg_toplevel_decoration_v1,
};
use wayland_protocols::xdg::shell::client::{
    xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base,
};

use super::state::{
    DoubleBufferTracker, MAX_CLIPBOARD_MIMES, MAX_RETIRED_SHM_POOLS, RetiredPoolQueue, ScaleUpdate,
    WaylandClipboardState, WaylandConfigureState, WaylandDecorationState, WaylandOutputTracker,
    WaylandPopupAnchor, WaylandPopupGravity, WaylandPopupSpec, WaylandPopupStack,
    WaylandResizeEdge, WaylandScaleState, WaylandSeatState, WaylandTextInputState,
    clip_damage_rect, decode_clipboard_bytes, is_fatal_wayland_io_kind, rgba_to_argb8888_into,
    select_preferred_text_mime, validate_xdg_runtime_dir,
};
use super::{WaylandDecorationMode, WaylandProtocolState};

static SHM_FILE_SEQ: AtomicU64 = AtomicU64::new(1);
const MAX_INFLIGHT_CLIPBOARD_READS: usize = 1;
const MAX_INFLIGHT_CLIPBOARD_WRITES: usize = 2;

/// RAII guard releasing an in-flight clipboard worker slot on drop.
struct InflightGuard(Arc<AtomicUsize>);

impl Drop for InflightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

fn try_acquire_slot(counter: &Arc<AtomicUsize>, max: usize) -> Option<InflightGuard> {
    // Use compare_exchange_weak instead of fetch_update (deprecated in 1.99) or try_update (post-1.96 MSRV).
    let mut current = counter.load(Ordering::Acquire);
    while current < max {
        match counter.compare_exchange_weak(
            current,
            current + 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Some(InflightGuard(Arc::clone(counter))),
            Err(next) => current = next,
        }
    }
    None
}

pub(super) fn is_fatal_wayland_error(err: &WaylandError) -> bool {
    match err {
        WaylandError::Io(io_err) => is_fatal_wayland_io_kind(io_err.kind()),
        WaylandError::Protocol(_) => true,
    }
}

pub(super) fn is_fatal_dispatch_error(err: &DispatchError) -> bool {
    match err {
        DispatchError::BadMessage { .. } => true,
        DispatchError::Backend(backend_err) => is_fatal_wayland_error(backend_err),
    }
}

pub(super) struct ShmPoolResource {
    file: File,
    pool: wl_shm_pool::WlShmPool,
}

fn destroy_retired_buffer(buf: wl_buffer::WlBuffer) {
    buf.destroy();
}

fn destroy_retired_pool(res: ShmPoolResource) {
    res.pool.destroy();
    drop(res.file);
}

/// `wl_buffer` user data identifying which window, slot, and pool generation owns it.
#[derive(Clone, Copy, Debug)]
pub(super) struct BufferSlotKey {
    window: WindowId,
    slot: usize,
    generation: u64,
}

/// Double-buffered `wl_shm_pool` backed by an unlinked tempfile inside `XDG_RUNTIME_DIR`.
pub(super) struct DoubleShmPool {
    resource: Option<ShmPoolResource>,
    width: u32,
    height: u32,
    stride: usize,
    slot_size: usize,
    buffers: [Option<wl_buffer::WlBuffer>; 2],
    tracker: DoubleBufferTracker,
    scratch: Vec<u8>,
    destroyed: bool,
}

impl DoubleShmPool {
    fn create(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<DispatchState>,
        width: u32,
        height: u32,
        stride: usize,
        generation: u64,
    ) -> Result<Self, FormaError> {
        let slot_size = usize::try_from(height)
            .ok()
            .and_then(|h| stride.checked_mul(h))
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Wayland SHM slot size overflow".to_owned(),
            })?;
        let pool_bytes = slot_size
            .checked_mul(2)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Wayland double-buffer SHM pool size overflow".to_owned(),
            })?;
        let pool_i32 = i32::try_from(pool_bytes).map_err(|_| FormaError::InvalidOperation {
            reason: format!("Wayland SHM pool size {pool_bytes} exceeds i32::MAX"),
        })?;
        if pool_i32 <= 0 {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland SHM pool size must be positive".to_owned(),
            });
        }

        let file = create_unlinked_shm_file(pool_bytes as u64)?;
        let pool = shm.create_pool(file.as_fd(), pool_i32, qh, ());
        Ok(Self {
            resource: Some(ShmPoolResource { file, pool }),
            width,
            height,
            stride,
            slot_size,
            buffers: [None, None],
            tracker: DoubleBufferTracker::new(generation),
            scratch: Vec::with_capacity(slot_size),
            destroyed: false,
        })
    }

    fn matches_geometry(&self, width: u32, height: u32, stride: usize) -> bool {
        self.width == width && self.height == height && self.stride == stride
    }

    fn has_live_busy_buffer(&self) -> bool {
        (0..2).any(|slot| self.tracker.is_in_use(slot) && self.buffers[slot].is_some())
    }

    fn write_next_buffer(
        &mut self,
        window: WindowId,
        rgba: &[u8],
        qh: &QueueHandle<DispatchState>,
    ) -> Result<Option<wl_buffer::WlBuffer>, FormaError> {
        let Some(slot) = self.tracker.acquire_free_slot() else {
            return Ok(None);
        };
        let offset_bytes =
            slot.checked_mul(self.slot_size)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: "Wayland SHM slot offset overflow".to_owned(),
                })?;
        let offset_i32 = i32::try_from(offset_bytes).map_err(|_| FormaError::InvalidOperation {
            reason: "Wayland SHM slot offset exceeds i32::MAX".to_owned(),
        })?;
        let w_i32 = i32::try_from(self.width).map_err(|_| FormaError::InvalidOperation {
            reason: "Wayland SHM width exceeds i32::MAX".to_owned(),
        })?;
        let h_i32 = i32::try_from(self.height).map_err(|_| FormaError::InvalidOperation {
            reason: "Wayland SHM height exceeds i32::MAX".to_owned(),
        })?;
        let stride_i32 = i32::try_from(self.stride).map_err(|_| FormaError::InvalidOperation {
            reason: "Wayland SHM stride exceeds i32::MAX".to_owned(),
        })?;

        let Some(resource) = self.resource.as_mut() else {
            let _ = self.tracker.release_slot(slot, self.tracker.generation());
            return Err(FormaError::InvalidOperation {
                reason: "Wayland SHM pool is no longer active".to_owned(),
            });
        };

        rgba_to_argb8888_into(&rgba[..self.slot_size], &mut self.scratch);
        if let Err(err) = resource
            .file
            .seek(SeekFrom::Start(offset_bytes as u64))
            .and_then(|_| resource.file.write_all(&self.scratch))
        {
            let _ = self.tracker.release_slot(slot, self.tracker.generation());
            return Err(FormaError::InvalidOperation {
                reason: format!("Wayland SHM tempfile write failed: {err}"),
            });
        }

        if self.buffers[slot].is_none() {
            let buf = resource.pool.create_buffer(
                offset_i32,
                w_i32,
                h_i32,
                stride_i32,
                wl_shm::Format::Argb8888,
                qh,
                BufferSlotKey {
                    window,
                    slot,
                    generation: self.tracker.generation(),
                },
            );
            self.buffers[slot] = Some(buf);
        }
        Ok(self.buffers[slot].clone())
    }

    fn retire_into(
        &mut self,
        queue: &mut RetiredPoolQueue<wl_buffer::WlBuffer, ShmPoolResource>,
    ) -> Result<(), FormaError> {
        if self.destroyed {
            return Ok(());
        }
        if !self.has_live_busy_buffer() {
            self.destroy_objects();
            return Ok(());
        }
        if !queue.can_retire() {
            return Err(FormaError::InvalidOperation {
                reason:
                    "Wayland SHM retired pool limit reached; waiting for compositor wl_buffer.release"
                        .to_owned(),
            });
        }
        let Some(resource) = self.resource.take() else {
            self.destroyed = true;
            return Ok(());
        };
        let buffers = [self.buffers[0].take(), self.buffers[1].take()];
        match queue.try_retire(
            self.tracker,
            buffers,
            resource,
            destroy_retired_buffer,
            destroy_retired_pool,
        ) {
            Ok(()) => {
                self.destroyed = true;
                Ok(())
            }
            Err((_tracker, returned_bufs, returned_res)) => {
                self.buffers = returned_bufs;
                self.resource = Some(returned_res);
                Err(FormaError::InvalidOperation {
                    reason:
                        "Wayland SHM retired pool limit reached; waiting for compositor wl_buffer.release"
                            .to_owned(),
                })
            }
        }
    }

    fn destroy_objects(&mut self) {
        if self.destroyed {
            return;
        }
        self.destroyed = true;
        for slot in &mut self.buffers {
            if let Some(buf) = slot.take() {
                buf.destroy();
            }
        }
        if let Some(res) = self.resource.take() {
            destroy_retired_pool(res);
        }
    }
}

impl Drop for DoubleShmPool {
    fn drop(&mut self) {
        self.destroy_objects();
    }
}

fn create_unlinked_shm_file(len: u64) -> Result<File, FormaError> {
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR").ok();
    let base_dir = validate_xdg_runtime_dir(runtime_dir.as_deref())?;
    let pid = std::process::id();
    for _ in 0..16 {
        let seq = SHM_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = base_dir.join(format!("forma-wl-shm-{pid}-{seq}"));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => {
                // Unlink immediately so the backing file leaves no stale entry on exit/crash.
                if let Err(err) = std::fs::remove_file(&path) {
                    drop(file);
                    return Err(FormaError::InvalidOperation {
                        reason: format!(
                            "Failed to unlink Wayland SHM tempfile '{}': {err}",
                            path.display()
                        ),
                    });
                }
                file.set_len(len)
                    .map_err(|err| FormaError::InvalidOperation {
                        reason: format!(
                            "Failed to size Wayland SHM tempfile to {len} bytes: {err}"
                        ),
                    })?;
                return Ok(file);
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "Failed to create Wayland SHM tempfile in '{}': {err}",
                        base_dir.display()
                    ),
                });
            }
        }
    }
    Err(FormaError::InvalidOperation {
        reason: "Exhausted attempts creating unique Wayland SHM tempfile".to_owned(),
    })
}

enum WireWindowRole {
    Toplevel {
        xdg_toplevel: xdg_toplevel::XdgToplevel,
        decoration: Option<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1>,
        decoration_state: WaylandDecorationState,
    },
    Popup {
        xdg_popup: xdg_popup::XdgPopup,
        #[allow(dead_code)]
        parent: WindowId,
        dismissed: bool,
    },
}

pub(super) struct WireWindow {
    wl_surface: wl_surface::WlSurface,
    xdg_surface: xdg_surface::XdgSurface,
    role: WireWindowRole,
    viewport: Option<wp_viewport::WpViewport>,
    fractional_scale: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    pub(super) scale_state: WaylandScaleState,
    applied_viewport_dst: Option<(i32, i32)>,
    pending_frame_callback: Option<wl_callback::WlCallback>,
    frame_callback_pending: bool,
    applied_buffer_scale: u32,
    pool: Option<DoubleShmPool>,
    retired_pools: RetiredPoolQueue<wl_buffer::WlBuffer, ShmPoolResource>,
    pool_gen: u64,
    configure: WaylandConfigureState,
    width: u32,
    height: u32,
    scale_factor: f32,
}

impl WireWindow {
    fn destroy(&mut self) {
        // Destroy fractional scale and viewport extensions before the wl_surface role objects.
        if let Some(fractional) = self.fractional_scale.take() {
            fractional.destroy();
        }
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
        match &mut self.role {
            WireWindowRole::Toplevel {
                xdg_toplevel,
                decoration,
                ..
            } => {
                // Per xdg-decoration spec, destroy decoration before xdg_toplevel.
                if let Some(deco) = decoration.take() {
                    deco.destroy();
                }
                xdg_toplevel.destroy();
            }
            WireWindowRole::Popup { xdg_popup, .. } => {
                xdg_popup.destroy();
            }
        }
        // Destroy surface roles before backing buffers/pools so no attached buffer is freed early.
        self.xdg_surface.destroy();
        self.wl_surface.destroy();
        self.pending_frame_callback = None;
        self.frame_callback_pending = false;
        if let Some(mut pool) = self.pool.take() {
            pool.destroy_objects();
        }
        self.retired_pools
            .destroy_all(destroy_retired_buffer, destroy_retired_pool);
    }
}

fn push_bounded_offer<T>(
    queue: &mut VecDeque<(T, Vec<String>)>,
    cap: usize,
    offer: T,
    mut on_evict: impl FnMut(T),
) {
    if cap == 0 {
        on_evict(offer);
        return;
    }
    while queue.len() >= cap {
        if let Some((evicted, _)) = queue.pop_front() {
            on_evict(evicted);
        }
    }
    queue.push_back((offer, Vec::new()));
}

fn take_and_evict_others<T>(
    queue: &mut VecDeque<(T, Vec<String>)>,
    mut matches: impl FnMut(&T) -> bool,
    mut on_evict: impl FnMut(T),
) -> Vec<String> {
    let mut selected_mimes = Vec::new();
    let mut found = false;
    for (offer, mimes) in queue.drain(..) {
        if !found && matches(&offer) {
            selected_mimes = mimes;
            found = true;
        } else {
            on_evict(offer);
        }
    }
    selected_mimes
}

/// Internal `wayland-client` event dispatch state.
pub(super) struct DispatchState {
    pub(super) seat_state: WaylandSeatState,
    pub(super) output_tracker: WaylandOutputTracker,
    pub(super) text_input_state: WaylandTextInputState,
    pub(super) clipboard_state: WaylandClipboardState,
    pub(super) dnd_state: super::state::WaylandDndState,
    pending_offers: VecDeque<(wl_data_offer::WlDataOffer, Vec<String>)>,
    current_selection_offer: Option<(wl_data_offer::WlDataOffer, Vec<String>)>,
    active_dnd_offer: Option<(wl_data_offer::WlDataOffer, Vec<String>)>,
    pending_dnd_drop: Option<(wl_data_offer::WlDataOffer, WindowId, Vec<String>, f32, f32)>,
    active_data_source: Option<wl_data_source::WlDataSource>,
    active_drag_source: Option<wl_data_source::WlDataSource>,
    inflight_clip_reads: Arc<AtomicUsize>,
    inflight_clip_writes: Arc<AtomicUsize>,
    outputs: BTreeMap<u32, wl_output::WlOutput>,
    output_object_to_name: HashMap<ObjectId, u32>,
    pub(super) decoration_mode: WaylandDecorationMode,
    pub(super) popup_stack: WaylandPopupStack,
    last_grab_serial: u32,
    last_grab: Option<super::state::WaylandGrabInfo>,
    last_pointer_window: Option<WindowId>,
    last_pointer_xy: (f32, f32),
    pub(super) surface_to_window: HashMap<ObjectId, WindowId>,
    pub(super) windows: BTreeMap<u64, WireWindow>,
    pub(super) shell_events: Vec<ShellEvent>,
    pub(super) native_events: Vec<NativeEvent>,
    pub(super) ime_events: Vec<ImeEvent>,
    pub(super) delete_surrounding_events:
        VecDeque<(WindowId, super::state::WaylandDeleteSurrounding)>,
    pub(super) preedit_cursor_updates: VecDeque<(WindowId, Option<(u32, u32)>)>,
    pub(super) frame_done_events: Vec<(WindowId, u32)>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    touch: Option<wl_touch::WlTouch>,
    cursor_shape_manager: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor_shape_device: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,
    pending_cursor: Option<CursorIcon>,
    text_input: Option<zwp_text_input_v3::ZwpTextInputV3>,
    clock_origin: Instant,
}

impl DispatchState {
    fn new() -> Self {
        Self {
            seat_state: WaylandSeatState::new(),
            output_tracker: WaylandOutputTracker::new(),
            text_input_state: WaylandTextInputState::new(),
            clipboard_state: WaylandClipboardState::new(),
            dnd_state: super::state::WaylandDndState::new(),
            pending_offers: VecDeque::new(),
            current_selection_offer: None,
            active_dnd_offer: None,
            pending_dnd_drop: None,
            active_data_source: None,
            active_drag_source: None,
            inflight_clip_reads: Arc::new(AtomicUsize::new(0)),
            inflight_clip_writes: Arc::new(AtomicUsize::new(0)),
            outputs: BTreeMap::new(),
            output_object_to_name: HashMap::new(),
            decoration_mode: WaylandDecorationMode::Unknown,
            popup_stack: WaylandPopupStack::new(),
            last_grab_serial: 0,
            last_grab: None,
            last_pointer_window: None,
            last_pointer_xy: (0.0, 0.0),
            surface_to_window: HashMap::new(),
            windows: BTreeMap::new(),
            shell_events: Vec::new(),
            native_events: Vec::new(),
            ime_events: Vec::new(),
            delete_surrounding_events: VecDeque::new(),
            preedit_cursor_updates: VecDeque::new(),
            frame_done_events: Vec::new(),
            pointer: None,
            keyboard: None,
            touch: None,
            cursor_shape_manager: None,
            cursor_shape_device: None,
            pending_cursor: None,
            text_input: None,
            clock_origin: Instant::now(),
        }
    }

    fn apply_pending_cursor(&self) {
        if let (Some(cursor), Some(device), Some(_focus), Some(serial)) = (
            self.pending_cursor,
            self.cursor_shape_device.as_ref(),
            self.seat_state.pointer_focus(),
            self.seat_state.pointer_enter_serial(),
        ) {
            device.set_shape(serial, map_wayland_cursor_shape(cursor));
        }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.clock_origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn apply_window_scale(&mut self, window_id: WindowId, new_scale: u32) {
        if let Some(win) = self.windows.get_mut(&window_id.0) {
            if win.scale_state.is_fractional_active() {
                return;
            }
            // Reconcile wl_surface.set_buffer_scale inside commit_frame against the
            // actual committed buffer dimensions to avoid invalid_size protocol errors.
            win.scale_factor = new_scale as f32;
        }
        self.shell_events.push(ShellEvent::ScaleChanged {
            id: window_id,
            scale_factor: new_scale as f32,
        });
    }

    fn register_surface(&mut self, surface: &wl_surface::WlSurface, id: WindowId) {
        self.surface_to_window.insert(surface.id(), id);
    }

    fn unregister_surface(&mut self, surface: &wl_surface::WlSurface) {
        self.surface_to_window.remove(&surface.id());
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for DispatchState {
    fn event(
        state: &mut Self,
        proxy: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => {
                if interface == "wl_output" && version >= 1 && !state.outputs.contains_key(&name) {
                    let output: wl_output::WlOutput = proxy.bind(name, version.min(4), qh, name);
                    state.output_object_to_name.insert(output.id(), name);
                    state.outputs.insert(name, output);
                    state.output_tracker.register_output(name, 1);
                }
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(output) = state.outputs.remove(&name) {
                    state.output_object_to_name.remove(&output.id());
                    if output.version() >= 3 {
                        output.release();
                    }
                    let changed = state.output_tracker.unregister_output(name);
                    for (win_id, new_scale) in changed {
                        state.apply_window_scale(win_id, new_scale);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_compositor::WlCompositor,
        _event: wl_compositor::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm::WlShm,
        _event: wl_shm::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_shm_pool::WlShmPool,
        _event: wl_shm_pool::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, BufferSlotKey> for DispatchState {
    fn event(
        state: &mut Self,
        proxy: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        data: &BufferSlotKey,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if !matches!(event, wl_buffer::Event::Release) {
            return;
        }
        let Some(win) = state.windows.get_mut(&data.window.0) else {
            return;
        };
        if let Some(pool) = win.pool.as_mut()
            && pool.tracker.release_slot(data.slot, data.generation)
        {
            return;
        }
        let proxy_id = proxy.id();
        let _ = win.retired_pools.release(
            data.slot,
            data.generation,
            |buf| buf.id() == proxy_id,
            destroy_retired_buffer,
            destroy_retired_pool,
        );
    }
}

impl Dispatch<wl_output::WlOutput, u32> for DispatchState {
    fn event(
        state: &mut Self,
        _proxy: &wl_output::WlOutput,
        event: wl_output::Event,
        &output_name: &u32,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Scale { factor } => {
                let changed = state.output_tracker.set_output_scale(output_name, factor);
                for (window_id, new_scale) in changed {
                    state.apply_window_scale(window_id, new_scale);
                }
            }
            wl_output::Event::Mode { flags, refresh, .. } => {
                let is_current = matches!(
                    flags,
                    WEnum::Value(mode) if mode.contains(wl_output::Mode::Current)
                );
                let _ = state.output_tracker.set_output_mode_refresh_mhz(
                    output_name,
                    is_current,
                    refresh,
                );
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, WindowId> for DispatchState {
    fn event(
        state: &mut Self,
        _proxy: &wl_callback::WlCallback,
        event: wl_callback::Event,
        &window_id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { callback_data } = event {
            if let Some(win) = state.windows.get_mut(&window_id.0) {
                win.frame_callback_pending = false;
                win.pending_frame_callback = None;
            }
            state.frame_done_events.push((window_id, callback_data));
        }
    }
}

impl Dispatch<wl_surface::WlSurface, WindowId> for DispatchState {
    fn event(
        state: &mut Self,
        _proxy: &wl_surface::WlSurface,
        event: wl_surface::Event,
        &window_id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_surface::Event::Enter { output } => {
                if let Some(output_name) = state.output_object_to_name.get(&output.id()).copied()
                    && let Some(new_scale) = state
                        .output_tracker
                        .on_surface_enter(window_id, output_name)
                {
                    state.apply_window_scale(window_id, new_scale);
                }
            }
            wl_surface::Event::Leave { output } => {
                if let Some(output_name) = state.output_object_to_name.get(&output.id()).copied()
                    && let Some(new_scale) = state
                        .output_tracker
                        .on_surface_leave(window_id, output_name)
                {
                    state.apply_window_scale(window_id, new_scale);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &zxdg_decoration_manager_v1::ZxdgDecorationManagerV1,
        _event: zxdg_decoration_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1, WindowId> for DispatchState {
    fn event(
        state: &mut Self,
        _proxy: &zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1,
        event: zxdg_toplevel_decoration_v1::Event,
        &window_id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let zxdg_toplevel_decoration_v1::Event::Configure { mode } = event {
            let mapped = match mode {
                WEnum::Value(zxdg_toplevel_decoration_v1::Mode::ServerSide) => {
                    WaylandDecorationMode::ServerSide
                }
                WEnum::Value(zxdg_toplevel_decoration_v1::Mode::ClientSide) => {
                    WaylandDecorationMode::ClientSide
                }
                _ => WaylandDecorationMode::Unknown,
            };
            if let Some(win) = state.windows.get_mut(&window_id.0)
                && let WireWindowRole::Toplevel {
                    decoration_state, ..
                } = &mut win.role
            {
                state.decoration_mode = decoration_state.on_configure(mapped);
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for DispatchState {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) {
                if state.pointer.is_none() {
                    let ptr = seat.get_pointer(qh, ());
                    if let Some(mgr) = state.cursor_shape_manager.as_ref() {
                        state.cursor_shape_device = Some(mgr.get_pointer(&ptr, qh, ()));
                    }
                    state.pointer = Some(ptr);
                }
            } else {
                if let Some(dev) = state.cursor_shape_device.take() {
                    dev.destroy();
                }
                if let Some(pointer) = state.pointer.take() {
                    pointer.release();
                }
                state.seat_state.clear_pointer_serial();
            }

            if caps.contains(wl_seat::Capability::Keyboard) {
                if state.keyboard.is_none() {
                    state.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            } else if let Some(keyboard) = state.keyboard.take() {
                keyboard.release();
            }

            if caps.contains(wl_seat::Capability::Touch) {
                if state.touch.is_none() {
                    state.touch = Some(seat.get_touch(qh, ()));
                }
            } else {
                if let Some(touch) = state.touch.take() {
                    touch.release();
                }
                state.seat_state.clear_touches();
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for DispatchState {
    fn event(
        state: &mut Self,
        _proxy: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                state.clipboard_state.set_last_input_serial(serial);
                if let Some(&win_id) = state.surface_to_window.get(&surface.id()) {
                    state.last_pointer_window = Some(win_id);
                    state.last_pointer_xy = (surface_x as f32, surface_y as f32);
                    state.seat_state.set_pointer_enter_serial(serial);
                    let ev = state
                        .seat_state
                        .on_pointer_enter(win_id, surface_x, surface_y);
                    state.native_events.push(ev);
                    state.apply_pending_cursor();
                }
            }
            wl_pointer::Event::Leave { surface, .. } => {
                state.clipboard_state.set_last_drag_serial(None);
                if let Some(&win_id) = state.surface_to_window.get(&surface.id()) {
                    if state.last_pointer_window == Some(win_id) {
                        state.last_pointer_window = None;
                    }
                    state.seat_state.on_pointer_leave(win_id);
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                state.last_pointer_xy = (surface_x as f32, surface_y as f32);
                if let Some(ev) = state.seat_state.on_pointer_motion(surface_x, surface_y) {
                    state.native_events.push(ev);
                }
            }
            wl_pointer::Event::Button {
                serial,
                button,
                state: WEnum::Value(btn_state),
                ..
            } => {
                state.clipboard_state.set_last_input_serial(serial);
                let pressed = matches!(btn_state, wl_pointer::ButtonState::Pressed);
                if pressed {
                    state.clipboard_state.set_last_drag_serial(Some(serial));
                    state.last_grab_serial = serial;
                    state.last_grab =
                        state
                            .last_pointer_window
                            .map(|window_id| super::state::WaylandGrabInfo {
                                serial,
                                window_id,
                                press_x: state.last_pointer_xy.0,
                                press_y: state.last_pointer_xy.1,
                            });
                } else {
                    state.clipboard_state.set_last_drag_serial(None);
                    if state.last_grab.is_some_and(|g| {
                        state.last_pointer_window.is_none()
                            || state.last_pointer_window == Some(g.window_id)
                    }) {
                        state.last_grab = None;
                    }
                }
                if let Some(ev) = state
                    .seat_state
                    .on_pointer_button_sample(button, pressed, 0)
                {
                    state.native_events.push(ev);
                }
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(axis),
                value,
                ..
            } => {
                let (dx, dy) = match axis {
                    wl_pointer::Axis::VerticalScroll => (0.0, value),
                    wl_pointer::Axis::HorizontalScroll => (value, 0.0),
                    _ => (0.0, 0.0),
                };
                if (dx != 0.0 || dy != 0.0)
                    && let Some(ev) =
                        state
                            .seat_state
                            .on_pointer_axis_2d(dx, dy, ScrollPhase::Update)
                {
                    state.native_events.push(ev);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for DispatchState {
    fn event(
        state: &mut Self,
        _proxy: &wl_touch::WlTouch,
        event: wl_touch::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_touch::Event::Down {
                serial,
                surface,
                id,
                x,
                y,
                ..
            } => {
                state.clipboard_state.set_last_input_serial(serial);
                state.clipboard_state.set_last_drag_serial(Some(serial));
                if let Some(&win_id) = state.surface_to_window.get(&surface.id()) {
                    let ev = state.seat_state.on_touch_down(win_id, id, x, y);
                    state.native_events.push(ev);
                }
            }
            wl_touch::Event::Motion { id, x, y, .. } => {
                if let Some(ev) = state.seat_state.on_touch_motion(id, x, y) {
                    state.native_events.push(ev);
                }
            }
            wl_touch::Event::Up { id, .. } => {
                state.clipboard_state.set_last_drag_serial(None);
                if let Some(ev) = state.seat_state.on_touch_up(id) {
                    state.native_events.push(ev);
                }
            }
            wl_touch::Event::Cancel => {
                state.clipboard_state.set_last_drag_serial(None);
                state
                    .native_events
                    .extend(state.seat_state.on_touch_cancel());
            }
            _ => {}
        }
    }
}

impl Dispatch<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
        _event: wp_cursor_shape_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &wp_cursor_shape_device_v1::WpCursorShapeDeviceV1,
        _event: wp_cursor_shape_device_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for DispatchState {
    fn event(
        state: &mut Self,
        _proxy: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter {
                serial, surface, ..
            } => {
                state.clipboard_state.set_last_input_serial(serial);
                if let Some(&win_id) = state.surface_to_window.get(&surface.id()) {
                    let ev = state.seat_state.on_keyboard_enter(win_id);
                    state.shell_events.push(ev);
                }
            }
            wl_keyboard::Event::Leave { surface, .. } => {
                if let Some(&win_id) = state.surface_to_window.get(&surface.id())
                    && let Some(ev) = state.seat_state.on_keyboard_leave(win_id)
                {
                    state.shell_events.push(ev);
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                ..
            } => {
                state
                    .seat_state
                    .on_keyboard_modifiers(mods_depressed, mods_latched, mods_locked);
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.seat_state.on_keyboard_repeat_info(rate, delay);
            }
            wl_keyboard::Event::Key {
                serial,
                key,
                state: WEnum::Value(key_state),
                ..
            } => {
                state.clipboard_state.set_last_input_serial(serial);
                let pressed = matches!(key_state, wl_keyboard::KeyState::Pressed);
                if pressed {
                    state.last_grab_serial = serial;
                }
                let now_ms = state.now_ms();
                let (native, shell) = state.seat_state.on_keyboard_key_at(key, pressed, now_ms);
                if let Some(ev) = native {
                    state.native_events.push(ev);
                }
                if let Some(ev) = shell {
                    state.shell_events.push(ev);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_data_device_manager::WlDataDeviceManager,
        _event: wl_data_device_manager::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_data_offer::WlDataOffer, ()> for DispatchState {
    fn event(
        state: &mut Self,
        proxy: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event
            && let Some((_, mimes)) = state
                .pending_offers
                .iter_mut()
                .find(|(offer, _)| offer.id() == proxy.id())
            && mimes.len() < MAX_CLIPBOARD_MIMES
            && !mimes.contains(&mime_type)
        {
            mimes.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for DispatchState {
    fn event(
        state: &mut Self,
        _proxy: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::DataOffer { id } => {
                // Keep pending_offers bounded and destroy evicted proxies if no Selection arrives.
                push_bounded_offer(
                    &mut state.pending_offers,
                    MAX_CLIPBOARD_MIMES,
                    id,
                    |evicted| evicted.destroy(),
                );
            }
            wl_data_device::Event::Selection { id } => {
                if let Some((prev, _)) = state.current_selection_offer.take() {
                    prev.destroy();
                }
                let _ = state.clipboard_state.set_cached_selection(None);
                if let Some(selected_offer) = id {
                    let sel_id = selected_offer.id();
                    let mimes = take_and_evict_others(
                        &mut state.pending_offers,
                        |o| o.id() == sel_id,
                        |evicted| evicted.destroy(),
                    );
                    let supported = super::state::collect_supported_mimes(&mimes);
                    if !supported.is_empty() {
                        state.current_selection_offer = Some((selected_offer, supported));
                    } else {
                        selected_offer.destroy();
                    }
                } else {
                    for (evicted, _) in state.pending_offers.drain(..) {
                        evicted.destroy();
                    }
                }
            }
            wl_data_device::Event::Enter {
                serial,
                surface,
                x,
                y,
                id,
            } => {
                if let Some((prev, _)) = state.active_dnd_offer.take() {
                    prev.destroy();
                }
                let Some(offer) = id else {
                    return;
                };
                let offer_id = offer.id();
                let mimes = take_and_evict_others(
                    &mut state.pending_offers,
                    |o| o.id() == offer_id,
                    |evicted| evicted.destroy(),
                );
                let Some(&win_id) = state.surface_to_window.get(&surface.id()) else {
                    offer.destroy();
                    return;
                };
                let supported = super::state::collect_supported_mimes(&mimes);
                let preferred = supported.first().cloned();
                offer.accept(serial, preferred);
                state
                    .dnd_state
                    .on_enter(win_id, supported.clone(), x as f32, y as f32);
                state.active_dnd_offer = Some((offer, supported));
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                state.dnd_state.on_motion(x as f32, y as f32);
            }
            wl_data_device::Event::Leave => {
                if let Some((prev, _)) = state.active_dnd_offer.take() {
                    prev.destroy();
                }
                state.dnd_state.on_leave();
            }
            wl_data_device::Event::Drop => {
                // Defer pipe reads + offer.finish() + offer.destroy() until pump_wire_events()
                // to avoid re-entrant Dispatch deadlocks.
                if let Some((offer, mimes)) = state.active_dnd_offer.take()
                    && let Some((win_id, x, y)) = state.dnd_state.on_drop_begin()
                {
                    if let Some((prev, _, _, _, _)) =
                        state.pending_dnd_drop.replace((offer, win_id, mimes, x, y))
                    {
                        prev.destroy();
                    }
                } else {
                    state.dnd_state.on_leave();
                }
            }
            _ => {}
        }
    }

    event_created_child!(DispatchState, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<wl_data_source::WlDataSource, ()> for DispatchState {
    fn event(
        state: &mut Self,
        proxy: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                let is_drag = state
                    .active_drag_source
                    .as_ref()
                    .is_some_and(|active| active.id() == proxy.id());
                let is_clip = state
                    .active_data_source
                    .as_ref()
                    .is_some_and(|active| active.id() == proxy.id());
                let encoded = if is_drag {
                    state.clipboard_state.outgoing_drag_encoded()
                } else if is_clip {
                    state.clipboard_state.outgoing_encoded()
                } else {
                    None
                };
                if let Some(bytes) = encoded.and_then(|e| e.bytes_for_mime(&mime_type))
                    && let Some(guard) =
                        try_acquire_slot(&state.inflight_clip_writes, MAX_INFLIGHT_CLIPBOARD_WRITES)
                {
                    let _ = std::thread::Builder::new()
                        .name("forma-wl-clip-wr".to_owned())
                        .spawn(move || {
                            let _guard = guard;
                            let mut file = File::from(fd);
                            let _ = file.write_all(&bytes);
                        });
                } else {
                    // Close fd immediately on MIME miss, stale source, or write-pool saturation.
                    drop(File::from(fd));
                }
            }
            wl_data_source::Event::DndDropPerformed => {
                // Keep active_drag_source alive here: Wayland delivers Send events after drop.
            }
            wl_data_source::Event::DndFinished => {
                if state
                    .active_drag_source
                    .as_ref()
                    .is_some_and(|active| active.id() == proxy.id())
                {
                    if let Some(src) = state.active_drag_source.take() {
                        src.destroy();
                    }
                    state.clipboard_state.set_outgoing_drag_encoded(None);
                }
            }
            wl_data_source::Event::Cancelled => {
                // Guard against late Cancelled from a previously replaced source.
                if state
                    .active_drag_source
                    .as_ref()
                    .is_some_and(|active| active.id() == proxy.id())
                {
                    if let Some(src) = state.active_drag_source.take() {
                        src.destroy();
                    }
                    state.clipboard_state.set_outgoing_drag_encoded(None);
                } else if state
                    .active_data_source
                    .as_ref()
                    .is_some_and(|active| active.id() == proxy.id())
                {
                    if let Some(src) = state.active_data_source.take() {
                        src.destroy();
                    }
                    let _ = state.clipboard_state.set_outgoing_text(None);
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zwp_text_input_manager_v3::ZwpTextInputManagerV3, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &zwp_text_input_manager_v3::ZwpTextInputManagerV3,
        _event: zwp_text_input_manager_v3::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_text_input_v3::ZwpTextInputV3, ()> for DispatchState {
    fn event(
        state: &mut Self,
        proxy: &zwp_text_input_v3::ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwp_text_input_v3::Event::Enter { surface } => {
                if let Some(&win_id) = state.surface_to_window.get(&surface.id()) {
                    state.text_input_state.on_enter(win_id);
                    proxy.enable();
                    if let Some((x, y, w, h)) = state.text_input_state.cursor_rect_i32() {
                        proxy.set_cursor_rectangle(x, y, w, h);
                    }
                    proxy.commit();
                }
            }
            zwp_text_input_v3::Event::Leave { surface } => {
                if let Some(&win_id) = state.surface_to_window.get(&surface.id())
                    && state.text_input_state.focused_window() == Some(win_id)
                {
                    let (shell, ime) = state.text_input_state.on_leave(win_id);
                    state.shell_events.extend(shell);
                    state.ime_events.extend(ime);
                    super::state::extend_bounded_ime(
                        &mut state.preedit_cursor_updates,
                        state.text_input_state.take_preedit_cursor_updates(),
                    );
                    proxy.disable();
                    proxy.commit();
                }
            }
            zwp_text_input_v3::Event::PreeditString {
                text,
                cursor_begin,
                cursor_end,
            } => {
                state
                    .text_input_state
                    .on_preedit(text, cursor_begin, cursor_end);
            }
            zwp_text_input_v3::Event::CommitString { text } => {
                state.text_input_state.on_commit(text);
            }
            zwp_text_input_v3::Event::DeleteSurroundingText {
                before_length,
                after_length,
            } => {
                state
                    .text_input_state
                    .on_delete_surrounding(before_length, after_length);
            }
            zwp_text_input_v3::Event::Done { serial } => {
                let (shell, ime) = state.text_input_state.on_done(serial);
                state.shell_events.extend(shell);
                state.ime_events.extend(ime);
                super::state::extend_bounded_ime(
                    &mut state.delete_surrounding_events,
                    state.text_input_state.take_delete_surrounding_events(),
                );
                super::state::extend_bounded_ime(
                    &mut state.preedit_cursor_updates,
                    state.text_input_state.take_preedit_cursor_updates(),
                );
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        wm_base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm_base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, WindowId> for DispatchState {
    fn event(
        state: &mut Self,
        xdg_surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        &window_id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            let Some(win) = state.windows.get_mut(&window_id.0) else {
                xdg_surface.ack_configure(serial);
                return;
            };
            let (ack, resized) = win.configure.on_surface_configure(serial);
            xdg_surface.ack_configure(ack);
            if let Some((w, h)) = resized
                && (w != win.width || h != win.height)
            {
                win.width = w;
                win.height = h;
                state.shell_events.push(ShellEvent::Resized {
                    id: window_id,
                    width: w,
                    height: h,
                    scale_factor: win.scale_factor,
                });
            }
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, WindowId> for DispatchState {
    fn event(
        state: &mut Self,
        _toplevel: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        &window_id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, .. } => {
                if let Some(win) = state.windows.get_mut(&window_id.0) {
                    win.configure.on_toplevel_configure(width, height);
                }
            }
            xdg_toplevel::Event::Close => {
                if let Some(win) = state.windows.get_mut(&window_id.0) {
                    win.configure.on_close();
                }
                state
                    .shell_events
                    .push(ShellEvent::CloseRequested { id: window_id });
            }
            _ => {}
        }
    }
}

impl Dispatch<xdg_positioner::XdgPositioner, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &xdg_positioner::XdgPositioner,
        _event: xdg_positioner::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<xdg_popup::XdgPopup, WindowId> for DispatchState {
    fn event(
        state: &mut Self,
        _popup: &xdg_popup::XdgPopup,
        event: xdg_popup::Event,
        &window_id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            xdg_popup::Event::Configure {
                x: _,
                y: _,
                width,
                height,
            } => {
                if let Some(win) = state.windows.get_mut(&window_id.0) {
                    win.configure.on_toplevel_configure(width, height);
                }
            }
            xdg_popup::Event::PopupDone => {
                if let Some(win) = state.windows.get_mut(&window_id.0)
                    && let WireWindowRole::Popup { dismissed, .. } = &mut win.role
                {
                    *dismissed = true;
                }
                state
                    .shell_events
                    .push(ShellEvent::CloseRequested { id: window_id });
            }
            _ => {}
        }
    }
}

impl Dispatch<wp_viewporter::WpViewporter, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &wp_viewporter::WpViewporter,
        _event: wp_viewporter::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_viewport::WpViewport, WindowId> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &wp_viewport::WpViewport,
        _event: wp_viewport::Event,
        _data: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, ()> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        _event: wp_fractional_scale_manager_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, WindowId> for DispatchState {
    fn event(
        state: &mut Self,
        _proxy: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        &window_id: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            let Some(win) = state.windows.get_mut(&window_id.0) else {
                return;
            };
            match win.scale_state.set_preferred_scale(scale) {
                ScaleUpdate::Fractional(f) => {
                    win.scale_factor = f;
                    state.shell_events.push(ShellEvent::ScaleChanged {
                        id: window_id,
                        scale_factor: f,
                    });
                }
                ScaleUpdate::ResetToIntegerFallback => {
                    if let Some(viewport) = win.viewport.as_ref() {
                        viewport.set_destination(-1, -1);
                    }
                    win.applied_viewport_dst = None;
                    let fallback = state.output_tracker.effective_scale(window_id);
                    win.scale_factor = fallback as f32;
                    state.shell_events.push(ShellEvent::ScaleChanged {
                        id: window_id,
                        scale_factor: fallback as f32,
                    });
                }
                ScaleUpdate::Unchanged => {}
            }
        }
    }
}

/// Safe `wayland-client` + `xdg_shell` connection wrapper.
pub(super) struct WaylandClient {
    conn: Connection,
    queue: EventQueue<DispatchState>,
    qh: QueueHandle<DispatchState>,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    wm_base: xdg_wm_base::XdgWmBase,
    decoration_manager: Option<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    fractional_scale_manager: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    text_input_manager: Option<zwp_text_input_manager_v3::ZwpTextInputManagerV3>,
    data_device_manager: Option<wl_data_device_manager::WlDataDeviceManager>,
    data_device: Option<wl_data_device::WlDataDevice>,
    seat: Option<wl_seat::WlSeat>,
    disconnected: bool,
    pub(super) state: DispatchState,
}

impl std::fmt::Debug for WaylandClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaylandClient")
            .field("windows", &self.state.windows.len())
            .finish_non_exhaustive()
    }
}

impl WaylandClient {
    pub(super) fn connect_and_bind(
        socket_path: &Path,
    ) -> Result<(Self, WaylandProtocolState), FormaError> {
        let stream = UnixStream::connect(socket_path).map_err(|err| {
            forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!(
                    "Failed to connect Wayland socket '{}': {err}",
                    socket_path.display()
                ),
            )
        })?;
        let conn = Connection::from_socket(stream).map_err(|err| {
            forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!("Failed to initialize wayland-client connection: {err}"),
            )
        })?;
        let mut state = DispatchState::new();
        let (globals, mut queue) = registry_queue_init::<DispatchState>(&conn).map_err(|err| {
            forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!("Failed to initialize Wayland registry: {err}"),
            )
        })?;
        let qh = queue.handle();

        let compositor: wl_compositor::WlCompositor =
            globals.bind(&qh, 1..=4, ()).map_err(|err| {
                forma_runtime::capability_denied(
                    "shell.linux.wayland",
                    format!("Wayland compositor missing required global wl_compositor: {err}"),
                )
            })?;
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(|err| {
            forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!("Wayland compositor missing required global wl_shm: {err}"),
            )
        })?;
        let wm_base: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=5, ()).map_err(|err| {
            forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!("Wayland compositor missing required global xdg_wm_base: {err}"),
            )
        })?;

        let seat: Option<wl_seat::WlSeat> = globals.bind(&qh, 1..=7, ()).ok();
        let decoration_manager: Option<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1> =
            globals.bind(&qh, 1..=2, ()).ok();
        let viewporter: Option<wp_viewporter::WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
        let fractional_scale_manager: Option<
            wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        > = globals.bind(&qh, 1..=1, ()).ok();
        let text_input_manager: Option<zwp_text_input_manager_v3::ZwpTextInputManagerV3> =
            globals.bind(&qh, 1..=1, ()).ok();
        if let (Some(seat_proxy), Some(mgr)) = (seat.as_ref(), text_input_manager.as_ref()) {
            state.text_input = Some(mgr.get_text_input(seat_proxy, &qh, ()));
        }
        let cursor_shape_manager: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1> =
            globals.bind(&qh, 1..=1, ()).ok();
        let has_cursor_shape = cursor_shape_manager.is_some();
        state.cursor_shape_manager = cursor_shape_manager;
        let data_device_manager: Option<wl_data_device_manager::WlDataDeviceManager> =
            globals.bind(&qh, 1..=3, ()).ok();
        let data_device = match (seat.as_ref(), data_device_manager.as_ref()) {
            (Some(seat_proxy), Some(mgr)) => Some(mgr.get_data_device(seat_proxy, &qh, ())),
            _ => None,
        };
        let output_globals: Vec<(u32, u32)> = globals.contents().with_list(|list| {
            list.iter()
                .filter(|g| g.interface == "wl_output" && g.version >= 1)
                .map(|g| (g.name, g.version.min(4)))
                .collect()
        });
        for (name, version) in output_globals {
            let output: wl_output::WlOutput = globals.registry().bind(name, version, &qh, name);
            state.output_object_to_name.insert(output.id(), name);
            state.output_tracker.register_output(name, 1);
            state.outputs.insert(name, output);
        }
        state.decoration_mode = if decoration_manager.is_some() {
            WaylandDecorationMode::Unknown
        } else {
            WaylandDecorationMode::ClientSide
        };

        let has_text_input = text_input_manager.is_some();
        let has_data_device = data_device_manager.is_some();

        queue.roundtrip(&mut state).map_err(|err| {
            forma_runtime::capability_denied(
                "shell.linux.wayland",
                format!("Wayland initial roundtrip failed: {err}"),
            )
        })?;

        let proto = WaylandProtocolState {
            compositor: true,
            xdg_wm_base: true,
            seat: seat.is_some(),
            text_input_v3: has_text_input,
            data_device_manager: has_data_device,
            decoration_manager: decoration_manager.is_some(),
            fractional_scale: fractional_scale_manager.is_some(),
            viewporter: viewporter.is_some(),
            cursor_shape: has_cursor_shape,
            decoration_mode: state.decoration_mode,
            logical_width: 0,
            logical_height: 0,
            scale_factor: 1,
        };
        Ok((
            Self {
                conn,
                queue,
                qh,
                compositor,
                shm,
                wm_base,
                decoration_manager,
                viewporter,
                fractional_scale_manager,
                text_input_manager,
                data_device_manager,
                data_device,
                seat,
                disconnected: false,
                state,
            },
            proto,
        ))
    }

    pub(super) fn create_toplevel(
        &mut self,
        window_id: WindowId,
        title: &str,
        width: u32,
        height: u32,
        scale_factor: f32,
        decorations: bool,
    ) -> Result<(), FormaError> {
        let wl_surface = self.compositor.create_surface(&self.qh, window_id);
        let xdg_surface = self
            .wm_base
            .get_xdg_surface(&wl_surface, &self.qh, window_id);
        let xdg_toplevel = xdg_surface.get_toplevel(&self.qh, window_id);
        xdg_toplevel.set_title(title.to_owned());

        let mut decoration_state = WaylandDecorationState::new(self.decoration_manager.is_some());
        let decoration = self.decoration_manager.as_ref().map(|mgr| {
            let deco = mgr.get_toplevel_decoration(&xdg_toplevel, &self.qh, window_id);
            if decorations {
                deco.set_mode(zxdg_toplevel_decoration_v1::Mode::ServerSide);
                decoration_state.on_request_server_side();
            } else {
                deco.set_mode(zxdg_toplevel_decoration_v1::Mode::ClientSide);
                decoration_state.on_request_client_side();
            }
            deco
        });
        if decoration.is_none() && !decorations {
            decoration_state.on_request_client_side();
        }
        self.state.decoration_mode = decoration_state.effective_mode();
        let (viewport, fractional_scale) =
            self.attach_fractional_extensions(&wl_surface, window_id);
        let scale_state = WaylandScaleState::new(
            self.fractional_scale_manager.is_some(),
            self.viewporter.is_some(),
        );
        let initial_scale = scale_factor.round().max(1.0) as u32;
        self.state
            .output_tracker
            .register_window(window_id, initial_scale);

        // Initial empty commit triggers decoration.configure, preferred_scale, and xdg_surface.configure per spec.
        wl_surface.commit();

        self.state.register_surface(&wl_surface, window_id);
        self.state.windows.insert(
            window_id.0,
            WireWindow {
                wl_surface,
                xdg_surface,
                role: WireWindowRole::Toplevel {
                    xdg_toplevel,
                    decoration,
                    decoration_state,
                },
                viewport,
                fractional_scale,
                scale_state,
                applied_viewport_dst: None,
                pending_frame_callback: None,
                frame_callback_pending: false,
                applied_buffer_scale: 1,
                pool: None,
                retired_pools: RetiredPoolQueue::new(MAX_RETIRED_SHM_POOLS),
                pool_gen: 0,
                configure: WaylandConfigureState::default(),
                width: width.max(1),
                height: height.max(1),
                scale_factor,
            },
        );

        if let Err(err) = self.queue.roundtrip(&mut self.state) {
            self.destroy_window(window_id);
            return Err(FormaError::InvalidOperation {
                reason: format!("Wayland xdg_toplevel initial roundtrip failed: {err}"),
            });
        }
        Ok(())
    }

    fn attach_fractional_extensions(
        &self,
        wl_surface: &wl_surface::WlSurface,
        window_id: WindowId,
    ) -> (
        Option<wp_viewport::WpViewport>,
        Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    ) {
        if let (Some(vp_mgr), Some(fs_mgr)) = (
            self.viewporter.as_ref(),
            self.fractional_scale_manager.as_ref(),
        ) {
            let vp = vp_mgr.get_viewport(wl_surface, &self.qh, window_id);
            let fs = fs_mgr.get_fractional_scale(wl_surface, &self.qh, window_id);
            (Some(vp), Some(fs))
        } else {
            (None, None)
        }
    }

    pub(super) fn create_popup(
        &mut self,
        window_id: WindowId,
        parent: WindowId,
        spec: &WaylandPopupSpec,
        parent_scale: f32,
    ) -> Result<(), FormaError> {
        let params = spec.validated_positioner_params()?;
        let parent_xdg_surface =
            {
                let parent_win = self.state.windows.get(&parent.0).ok_or_else(|| {
                    FormaError::InvalidOperation {
                        reason: format!("Wayland popup parent {parent:?} not found"),
                    }
                })?;
                if !parent_win.configure.is_configured() {
                    return Err(FormaError::InvalidOperation {
                        reason: format!("Wayland popup parent {parent:?} is not yet configured"),
                    });
                }
                parent_win.xdg_surface.clone()
            };

        let wl_surface = self.compositor.create_surface(&self.qh, window_id);
        let xdg_surface = self
            .wm_base
            .get_xdg_surface(&wl_surface, &self.qh, window_id);
        let positioner = self.wm_base.create_positioner(&self.qh, ());
        positioner.set_size(params.width, params.height);
        positioner.set_anchor_rect(
            params.anchor_x,
            params.anchor_y,
            params.anchor_w,
            params.anchor_h,
        );
        positioner.set_anchor(map_popup_anchor(spec.anchor));
        positioner.set_gravity(map_popup_gravity(spec.gravity));
        positioner.set_offset(spec.offset_x, spec.offset_y);
        positioner.set_constraint_adjustment(
            xdg_positioner::ConstraintAdjustment::from_bits_truncate(spec.constraint_adjustment),
        );
        let xdg_popup =
            xdg_surface.get_popup(Some(&parent_xdg_surface), &positioner, &self.qh, window_id);
        // Positioner state is copied by get_popup per xdg-shell spec.
        positioner.destroy();

        let (viewport, fractional_scale) =
            self.attach_fractional_extensions(&wl_surface, window_id);
        let scale_state = WaylandScaleState::new(
            self.fractional_scale_manager.is_some(),
            self.viewporter.is_some(),
        );
        // Explicit grab must precede the initial commit to avoid xdg_popup.invalid_grab.
        if spec.grab
            && let Some(seat) = self.seat.as_ref()
            && self.state.last_grab_serial != 0
        {
            xdg_popup.grab(seat, self.state.last_grab_serial);
        }
        wl_surface.commit();

        let initial_scale = parent_scale.round().max(1.0) as u32;
        self.state.register_surface(&wl_surface, window_id);
        self.state
            .output_tracker
            .register_window(window_id, initial_scale);
        self.state.popup_stack.push(window_id, parent);
        self.state.windows.insert(
            window_id.0,
            WireWindow {
                wl_surface,
                xdg_surface,
                role: WireWindowRole::Popup {
                    xdg_popup,
                    parent,
                    dismissed: false,
                },
                viewport,
                fractional_scale,
                scale_state,
                applied_viewport_dst: None,
                pending_frame_callback: None,
                frame_callback_pending: false,
                applied_buffer_scale: 1,
                pool: None,
                retired_pools: RetiredPoolQueue::new(MAX_RETIRED_SHM_POOLS),
                pool_gen: 0,
                configure: WaylandConfigureState::default(),
                width: spec.width.max(1),
                height: spec.height.max(1),
                scale_factor: parent_scale,
            },
        );

        if let Err(err) = self.queue.roundtrip(&mut self.state) {
            self.destroy_window(window_id);
            return Err(FormaError::InvalidOperation {
                reason: format!("Wayland xdg_popup initial roundtrip failed: {err}"),
            });
        }
        Ok(())
    }

    pub(super) fn popup_teardown_order(&self, id: WindowId) -> Vec<WindowId> {
        self.state.popup_stack.teardown_order_for(id)
    }

    pub(super) fn scale_state_for_window(&self, id: WindowId) -> WaylandScaleState {
        self.state
            .windows
            .get(&id.0)
            .map(|win| win.scale_state)
            .unwrap_or_default()
    }

    pub(super) fn set_window_decorations(
        &mut self,
        window_id: WindowId,
        decorations: bool,
    ) -> Result<(), FormaError> {
        let win = self.state.windows.get_mut(&window_id.0).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("Wayland wire window {window_id:?} not found"),
            }
        })?;
        let WireWindowRole::Toplevel {
            decoration,
            decoration_state,
            ..
        } = &mut win.role
        else {
            return Ok(());
        };
        if let Some(deco) = decoration.as_ref() {
            let mode = if decorations {
                decoration_state.on_request_server_side();
                zxdg_toplevel_decoration_v1::Mode::ServerSide
            } else {
                decoration_state.on_request_client_side();
                zxdg_toplevel_decoration_v1::Mode::ClientSide
            };
            deco.set_mode(mode);
            self.state.decoration_mode = decoration_state.effective_mode();
            self.conn.flush().map_err(|err| {
                if is_fatal_wayland_error(&err) {
                    self.disconnected = true;
                }
                FormaError::InvalidOperation {
                    reason: format!("Wayland connection flush failed: {err}"),
                }
            })?;
        } else if !decorations {
            decoration_state.on_request_client_side();
            self.state.decoration_mode = decoration_state.effective_mode();
        }
        Ok(())
    }

    pub(super) fn begin_interactive_move(
        &mut self,
        window_id: WindowId,
        chrome: Option<&(forma_kernel::WindowChromeSpec, Vec<forma_kernel::Rect>)>,
    ) -> Result<(), FormaError> {
        let Some(seat) = self.seat.as_ref() else {
            return Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "wl_seat unavailable for interactive move",
            ));
        };
        let win =
            self.state
                .windows
                .get(&window_id.0)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("Wayland wire window {window_id:?} not found"),
                })?;
        let WireWindowRole::Toplevel {
            xdg_toplevel,
            decoration_state,
            ..
        } = &win.role
        else {
            return Err(FormaError::InvalidOperation {
                reason: "Interactive move is only supported on xdg_toplevel windows".to_owned(),
            });
        };
        let is_frameless = decoration_state.effective_mode() == WaylandDecorationMode::ClientSide;
        let serial = super::state::validate_wayland_interactive_move(
            window_id,
            (win.width, win.height),
            self.state.last_grab,
            is_frameless,
            chrome,
        )?;
        xdg_toplevel._move(seat, serial);
        self.conn.flush().map_err(|err| {
            if is_fatal_wayland_error(&err) {
                self.disconnected = true;
            }
            FormaError::InvalidOperation {
                reason: format!("Wayland connection flush failed: {err}"),
            }
        })
    }

    pub(super) fn begin_interactive_resize(
        &mut self,
        window_id: WindowId,
        edge: WaylandResizeEdge,
    ) -> Result<(), FormaError> {
        if edge == WaylandResizeEdge::None {
            return Err(FormaError::InvalidOperation {
                reason: "Wayland interactive resize edge must not be None".to_owned(),
            });
        }
        let Some(seat) = self.seat.as_ref() else {
            return Err(forma_runtime::capability_denied(
                "shell.linux.wayland",
                "wl_seat unavailable for interactive resize",
            ));
        };
        if self.state.last_grab_serial == 0 {
            return Err(FormaError::InvalidOperation {
                reason: "No input press serial available for interactive resize".to_owned(),
            });
        }
        let win =
            self.state
                .windows
                .get(&window_id.0)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("Wayland wire window {window_id:?} not found"),
                })?;
        let WireWindowRole::Toplevel { xdg_toplevel, .. } = &win.role else {
            return Err(FormaError::InvalidOperation {
                reason: "Interactive resize is only supported on xdg_toplevel windows".to_owned(),
            });
        };
        xdg_toplevel.resize(seat, self.state.last_grab_serial, map_resize_edge(edge));
        self.conn.flush().map_err(|err| {
            if is_fatal_wayland_error(&err) {
                self.disconnected = true;
            }
            FormaError::InvalidOperation {
                reason: format!("Wayland connection flush failed: {err}"),
            }
        })
    }

    #[cfg(feature = "gpu")]
    pub(super) fn attach_gpu_window(
        &self,
        window_id: WindowId,
        width: u16,
        height: u16,
    ) -> Result<forma_render::GpuWindowBackend, FormaError> {
        let win =
            self.state
                .windows
                .get(&window_id.0)
                .ok_or_else(|| FormaError::InvalidOperation {
                    reason: format!("Wayland wire window {window_id:?} not found"),
                })?;
        super::ffi::attach_gpu_window(&self.conn, &win.wl_surface, width, height)
    }

    #[cfg(feature = "gpu")]
    pub(super) fn prepare_scene_direct_commit(
        &mut self,
        window_id: WindowId,
        logical_w: u32,
        logical_h: u32,
        phys_w: u32,
        phys_h: u32,
    ) -> Result<(), FormaError> {
        let compositor_version = self.compositor.version();
        let win = self.state.windows.get_mut(&window_id.0).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("Wayland wire window {window_id:?} not found"),
            }
        })?;
        let lw = logical_w.max(1);
        let lh = logical_h.max(1);
        let desired_scale = win.scale_factor.round().max(1.0) as u32;
        let commit_scale =
            win.scale_state
                .commit_buffer_scale(lw, lh, phys_w, phys_h, desired_scale);
        if compositor_version >= 3 && win.applied_buffer_scale != commit_scale {
            win.wl_surface.set_buffer_scale(commit_scale as i32);
            win.applied_buffer_scale = commit_scale;
        }
        if win.scale_state.is_fractional_active()
            && let Some(viewport) = win.viewport.as_ref()
        {
            let lw_i32 = i32::try_from(lw).map_err(|_| FormaError::InvalidOperation {
                reason: format!("Wayland logical width {lw} exceeds i32::MAX"),
            })?;
            let lh_i32 = i32::try_from(lh).map_err(|_| FormaError::InvalidOperation {
                reason: format!("Wayland logical height {lh} exceeds i32::MAX"),
            })?;
            if win.applied_viewport_dst != Some((lw_i32, lh_i32)) {
                viewport.set_destination(lw_i32, lh_i32);
                win.applied_viewport_dst = Some((lw_i32, lh_i32));
            }
        }
        self.conn.flush().map_err(|err| {
            if is_fatal_wayland_error(&err) {
                self.disconnected = true;
            }
            FormaError::InvalidOperation {
                reason: format!("Wayland connection flush failed: {err}"),
            }
        })
    }

    pub(super) fn set_title(&self, window_id: WindowId, title: &str) {
        if let Some(win) = self.state.windows.get(&window_id.0)
            && let WireWindowRole::Toplevel { xdg_toplevel, .. } = &win.role
        {
            xdg_toplevel.set_title(title.to_owned());
            let _ = self.conn.flush();
        }
    }

    pub(super) fn set_ime_cursor_rect(&mut self, rect: ImeCursorRect) {
        self.state.text_input_state.set_cursor_rect(rect);
        if self.state.text_input_state.focused_window().is_some()
            && let (Some(text_input), Some((x, y, w, h))) = (
                self.state.text_input.as_ref(),
                self.state.text_input_state.cursor_rect_i32(),
            )
        {
            text_input.set_cursor_rectangle(x, y, w, h);
            text_input.commit();
            let _ = self.conn.flush();
        }
    }

    fn receive_offer_mime(
        conn: &Connection,
        inflight_reads: &Arc<AtomicUsize>,
        offer: &wl_data_offer::WlDataOffer,
        mime: &str,
        max_wire_bytes: usize,
        deadline: Instant,
    ) -> Option<Vec<u8>> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        let guard = try_acquire_slot(inflight_reads, MAX_INFLIGHT_CLIPBOARD_READS)?;
        let (reader, writer) = std::io::pipe().ok()?;
        offer.receive(mime.to_owned(), writer.as_fd());
        drop(writer);
        let _ = conn.flush();
        let limit = max_wire_bytes.saturating_add(1) as u64;
        let (tx, rx) = mpsc::channel();
        if std::thread::Builder::new()
            .name("forma-wl-clip".to_owned())
            .spawn(move || {
                let _guard = guard;
                let mut buf = Vec::new();
                let res = reader.take(limit).read_to_end(&mut buf);
                let _ = tx.send(res.ok().map(|_| buf));
            })
            .is_ok()
        {
            rx.recv_timeout(remaining).ok().flatten()
        } else {
            None
        }
    }

    pub(super) fn complete_pending_dnd_drop(&mut self) {
        let Some((offer, win_id, mimes, x, y)) = self.state.pending_dnd_drop.take() else {
            return;
        };
        let deadline = Instant::now() + Duration::from_millis(600);
        let mut payload = forma_kernel::ClipboardPayload::default();
        for mime in mimes.iter().take(4) {
            let cap = super::state::max_wire_for_mime(mime);
            if let Some(bytes) = Self::receive_offer_mime(
                &self.conn,
                &self.state.inflight_clip_reads,
                &offer,
                mime,
                cap,
                deadline,
            ) {
                let _ = super::state::apply_mime_bytes_to_payload(&mut payload, mime, &bytes);
            }
        }
        if offer.version() >= 3 {
            offer.finish();
        }
        offer.destroy();
        let _ = self.conn.flush();
        let opt = (!payload.is_empty()).then_some(payload);
        self.state.dnd_state.finish_drop(win_id, opt, x, y);
    }

    pub(super) fn read_clipboard(&mut self) -> Option<String> {
        let _ = self.dispatch_nonblocking();
        if self.disconnected {
            return None;
        }
        // Return local text directly when we own the selection to avoid single-thread self-deadlock.
        if self.state.active_data_source.is_some() {
            return self
                .state
                .clipboard_state
                .outgoing_text()
                .map(str::to_owned);
        }
        let Some((offer, mimes)) = self.state.current_selection_offer.as_ref() else {
            let _ = self.state.clipboard_state.set_cached_selection(None);
            return None;
        };
        let Some(mime) = select_preferred_text_mime(mimes) else {
            return None;
        };
        let deadline = Instant::now() + Duration::from_millis(250);
        let decoded = Self::receive_offer_mime(
            &self.conn,
            &self.state.inflight_clip_reads,
            offer,
            mime,
            forma_kernel::MAX_CLIPBOARD_BYTES,
            deadline,
        )
        .and_then(|buf| decode_clipboard_bytes(&buf));
        let _ = self
            .state
            .clipboard_state
            .set_cached_selection(decoded.clone());
        decoded
    }

    pub(super) fn read_clipboard_payload(
        &mut self,
    ) -> Result<Option<forma_kernel::ClipboardPayload>, FormaError> {
        let _ = self.dispatch_nonblocking();
        if self.disconnected {
            return Err(forma_runtime::capability_denied(
                "clipboard",
                "Wayland connection disconnected",
            ));
        }
        if self.state.active_data_source.is_some() {
            return Ok(self
                .state
                .clipboard_state
                .outgoing_encoded()
                .map(|o| o.payload.clone()));
        }
        let Some((offer, mimes)) = self.state.current_selection_offer.as_ref() else {
            self.state.clipboard_state.set_cached_payload(None);
            return Ok(None);
        };
        let deadline = Instant::now() + Duration::from_millis(600);
        let mut payload = forma_kernel::ClipboardPayload::default();
        for mime in mimes.iter().take(4) {
            let cap = super::state::max_wire_for_mime(mime);
            if let Some(bytes) = Self::receive_offer_mime(
                &self.conn,
                &self.state.inflight_clip_reads,
                offer,
                mime,
                cap,
                deadline,
            ) {
                let _ = super::state::apply_mime_bytes_to_payload(&mut payload, mime, &bytes);
            }
        }
        let out = (!payload.is_empty()).then_some(payload);
        self.state.clipboard_state.set_cached_payload(out.clone());
        Ok(out)
    }

    pub(super) fn write_clipboard_payload(
        &mut self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::guard_clipboard_payload_write(true, payload)?;
        if self.disconnected {
            return Err(forma_runtime::capability_denied(
                "clipboard",
                "Wayland connection disconnected",
            ));
        }
        let encoded = super::state::EncodedClipboard::encode(payload)?;
        if let (Some(mgr), Some(data_device)) =
            (self.data_device_manager.as_ref(), self.data_device.as_ref())
        {
            let source = mgr.create_data_source(&self.qh, ());
            for mime in encoded.offered_mimes() {
                source.offer(mime.to_owned());
            }
            data_device.set_selection(
                Some(&source),
                self.state.clipboard_state.last_input_serial(),
            );
            if let Some(prev) = self.state.active_data_source.replace(source) {
                prev.destroy();
            }
            self.state
                .clipboard_state
                .set_outgoing_encoded(Some(encoded));
            let _ = self.conn.flush();
            Ok(())
        } else {
            Err(forma_runtime::capability_denied(
                "clipboard",
                "wl_data_device unavailable (missing manager or wl_seat)",
            ))
        }
    }

    pub(super) fn write_clipboard(&mut self, text: &str) -> Result<(), FormaError> {
        crate::guard_clipboard_write(true, text)?;
        self.write_clipboard_payload(&forma_kernel::ClipboardPayload::from_plain_text(text))
    }

    pub(super) fn start_drag(
        &mut self,
        window: WindowId,
        payload: &forma_kernel::ClipboardPayload,
    ) -> Result<(), FormaError> {
        crate::common::drag_drop::validate_outbound_drag_payload(payload)?;
        if self.disconnected {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "Wayland connection disconnected",
            ));
        }
        let Some(serial) = self.state.clipboard_state.last_drag_serial() else {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "Wayland start_drag requires an active pointer-down or touch-down serial",
            ));
        };
        let (Some(mgr), Some(data_device), Some(win)) = (
            self.data_device_manager.as_ref(),
            self.data_device.as_ref(),
            self.state.windows.get(&window.0),
        ) else {
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "wl_data_device or target window unavailable for start_drag",
            ));
        };
        let encoded = super::state::EncodedClipboard::encode(payload)?;
        let source = mgr.create_data_source(&self.qh, ());
        for mime in encoded.offered_mimes() {
            source.offer(mime.to_owned());
        }
        if source.version() >= 3 {
            source.set_actions(wayland_client::protocol::wl_data_device_manager::DndAction::Copy);
        }
        if let Some(prev) = self.state.active_drag_source.replace(source.clone()) {
            prev.destroy();
        }
        self.state
            .clipboard_state
            .set_outgoing_drag_encoded(Some(encoded));
        data_device.start_drag(Some(&source), &win.wl_surface, None, serial);
        if self.conn.flush().is_err() {
            self.disconnected = true;
            return Err(forma_runtime::capability_denied(
                "drag_drop",
                "Wayland flush failed during start_drag",
            ));
        }
        Ok(())
    }

    pub(super) const fn is_disconnected(&self) -> bool {
        self.disconnected
    }

    fn roundtrip_checked(&mut self) -> Result<(), FormaError> {
        if let Err(err) = self.queue.roundtrip(&mut self.state) {
            if is_fatal_dispatch_error(&err) {
                self.disconnected = true;
            }
            return Err(FormaError::InvalidOperation {
                reason: format!("Wayland roundtrip failed: {err}"),
            });
        }
        Ok(())
    }

    fn rotate_pool_and_write(
        &mut self,
        window_id: WindowId,
        rgba: &[u8],
        width: u32,
        height: u32,
        stride: usize,
    ) -> Result<wl_buffer::WlBuffer, FormaError> {
        let (next_gen, needs_retire_capacity) = {
            let win = self.state.windows.get(&window_id.0).ok_or_else(|| {
                FormaError::InvalidOperation {
                    reason: format!("Wayland wire window {window_id:?} not found"),
                }
            })?;
            let old_busy = win
                .pool
                .as_ref()
                .is_some_and(DoubleShmPool::has_live_busy_buffer);
            (
                win.pool_gen.saturating_add(1),
                old_busy && !win.retired_pools.can_retire(),
            )
        };
        if needs_retire_capacity {
            return Err(FormaError::InvalidOperation {
                reason:
                    "Wayland SHM retired pool limit reached; waiting for compositor wl_buffer.release"
                        .to_owned(),
            });
        }

        let mut fresh =
            DoubleShmPool::create(&self.shm, &self.qh, width, height, stride, next_gen)?;
        let buf = fresh
            .write_next_buffer(window_id, rgba, &self.qh)?
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "Wayland double-buffered SHM pool failed to acquire a free buffer"
                    .to_owned(),
            })?;

        let win = self.state.windows.get_mut(&window_id.0).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("Wayland wire window {window_id:?} not found"),
            }
        })?;
        if let Some(old_pool) = win.pool.as_mut() {
            old_pool.retire_into(&mut win.retired_pools)?;
        }
        win.pool_gen = next_gen;
        win.pool = Some(fresh);
        Ok(buf)
    }

    pub(super) fn commit_shm_frame(
        &mut self,
        window_id: WindowId,
        rgba: &[u8],
        width: u32,
        height: u32,
        stride: usize,
        damage: &[Rect],
    ) -> Result<bool, FormaError> {
        let w_i32 = i32::try_from(width).map_err(|_| FormaError::InvalidOperation {
            reason: format!("Wayland frame width {width} exceeds i32::MAX"),
        })?;
        let h_i32 = i32::try_from(height).map_err(|_| FormaError::InvalidOperation {
            reason: format!("Wayland frame height {height} exceeds i32::MAX"),
        })?;

        // Collect any pending wl_buffer.release events before acquiring a slot.
        self.dispatch_nonblocking()?;

        let compositor_version = self.compositor.version();
        let (needs_new_pool, retire_full_for_busy_old) = {
            let win = self.state.windows.get(&window_id.0).ok_or_else(|| {
                FormaError::InvalidOperation {
                    reason: format!("Wayland wire window {window_id:?} not found"),
                }
            })?;
            let needs_new = win
                .pool
                .as_ref()
                .is_none_or(|p| !p.matches_geometry(width, height, stride));
            let old_busy = win
                .pool
                .as_ref()
                .is_some_and(DoubleShmPool::has_live_busy_buffer);
            (needs_new, old_busy && !win.retired_pools.can_retire())
        };

        let buffer = if needs_new_pool {
            if retire_full_for_busy_old {
                // Give the compositor one sync roundtrip to release retired buffers first.
                self.roundtrip_checked()?;
            }
            self.rotate_pool_and_write(window_id, rgba, width, height, stride)?
        } else {
            let acquired = {
                let win = self.state.windows.get_mut(&window_id.0).ok_or_else(|| {
                    FormaError::InvalidOperation {
                        reason: format!("Wayland wire window {window_id:?} not found"),
                    }
                })?;
                match win.pool.as_mut() {
                    Some(pool) => pool.write_next_buffer(window_id, rgba, &self.qh)?,
                    None => None,
                }
            };
            if let Some(buf) = acquired {
                buf
            } else {
                // Give the compositor one sync roundtrip to emit wl_buffer.release before rotating.
                self.roundtrip_checked()?;
                let retried = {
                    let win = self.state.windows.get_mut(&window_id.0).ok_or_else(|| {
                        FormaError::InvalidOperation {
                            reason: format!("Wayland wire window {window_id:?} not found"),
                        }
                    })?;
                    match win.pool.as_mut() {
                        Some(pool) => pool.write_next_buffer(window_id, rgba, &self.qh)?,
                        None => None,
                    }
                };
                match retried {
                    Some(buf) => buf,
                    None => self.rotate_pool_and_write(window_id, rgba, width, height, stride)?,
                }
            }
        };

        let win = self.state.windows.get_mut(&window_id.0).ok_or_else(|| {
            FormaError::InvalidOperation {
                reason: format!("Wayland wire window {window_id:?} not found"),
            }
        })?;

        let logical_w = win.width.max(1);
        let logical_h = win.height.max(1);
        let desired_scale = win.scale_factor.round().max(1.0) as u32;
        let commit_scale =
            win.scale_state
                .commit_buffer_scale(logical_w, logical_h, width, height, desired_scale);
        if compositor_version >= 3 && win.applied_buffer_scale != commit_scale {
            win.wl_surface.set_buffer_scale(commit_scale as i32);
            win.applied_buffer_scale = commit_scale;
        }
        if win.scale_state.is_fractional_active()
            && let Some(viewport) = win.viewport.as_ref()
        {
            let lw_i32 = i32::try_from(logical_w).unwrap_or(i32::MAX);
            let lh_i32 = i32::try_from(logical_h).unwrap_or(i32::MAX);
            if win.applied_viewport_dst != Some((lw_i32, lh_i32)) {
                viewport.set_destination(lw_i32, lh_i32);
                win.applied_viewport_dst = Some((lw_i32, lh_i32));
            }
        }
        win.wl_surface.attach(Some(&buffer), 0, 0);
        if damage.is_empty() {
            send_damage(
                &win.wl_surface,
                compositor_version,
                commit_scale as i32,
                0,
                0,
                w_i32,
                h_i32,
            );
        } else {
            for &rect in damage {
                if let Some((x, y, w, h)) = clip_damage_rect(rect, w_i32, h_i32) {
                    send_damage(
                        &win.wl_surface,
                        compositor_version,
                        commit_scale as i32,
                        x,
                        y,
                        w,
                        h,
                    );
                }
            }
        }
        let mut armed_frame_cb = false;
        if !win.frame_callback_pending {
            let cb = win.wl_surface.frame(&self.qh, window_id);
            win.pending_frame_callback = Some(cb);
            win.frame_callback_pending = true;
            armed_frame_cb = true;
        }
        win.wl_surface.commit();
        self.conn.flush().map_err(|err| {
            if is_fatal_wayland_error(&err) {
                self.disconnected = true;
            }
            FormaError::InvalidOperation {
                reason: format!("Wayland connection flush failed: {err}"),
            }
        })?;
        Ok(armed_frame_cb)
    }

    pub(super) fn destroy_window(&mut self, window_id: WindowId) {
        self.state.popup_stack.remove(window_id);
        self.state.output_tracker.unregister_window(window_id);
        if self
            .state
            .last_grab
            .is_some_and(|g| g.window_id == window_id)
        {
            self.state.last_grab = None;
        }
        if self.state.last_pointer_window == Some(window_id) {
            self.state.last_pointer_window = None;
        }
        let (shell, ime) = self.state.text_input_state.on_leave(window_id);
        self.state.shell_events.extend(shell);
        self.state.ime_events.extend(ime);
        super::state::extend_bounded_ime(
            &mut self.state.delete_surrounding_events,
            self.state.text_input_state.take_delete_surrounding_events(),
        );
        super::state::extend_bounded_ime(
            &mut self.state.preedit_cursor_updates,
            self.state.text_input_state.take_preedit_cursor_updates(),
        );
        if let Some(ev) = self.state.seat_state.on_keyboard_leave(window_id) {
            self.state.shell_events.push(ev);
        }
        if let Some(mut win) = self.state.windows.remove(&window_id.0) {
            self.state.unregister_surface(&win.wl_surface);
            win.destroy();
            let _ = self.conn.flush();
        }
    }

    pub(super) fn set_cursor(&mut self, cursor: CursorIcon) -> Result<(), FormaError> {
        if self.state.cursor_shape_manager.is_none() {
            return Err(forma_runtime::capability_denied(
                "cursor",
                "wp_cursor_shape_manager_v1 not advertised by Wayland compositor",
            ));
        }
        self.state.pending_cursor = Some(cursor);
        self.state.apply_pending_cursor();
        let _ = self.conn.flush();
        Ok(())
    }

    pub(super) fn dispatch_nonblocking(&mut self) -> Result<(), FormaError> {
        if let Err(err) = self.queue.dispatch_pending(&mut self.state)
            && is_fatal_dispatch_error(&err)
        {
            self.disconnected = true;
            return Err(FormaError::InvalidOperation {
                reason: format!("Wayland event dispatch failed: {err}"),
            });
        }
        if let Err(err) = self.conn.flush()
            && is_fatal_wayland_error(&err)
        {
            self.disconnected = true;
            return Err(FormaError::InvalidOperation {
                reason: format!("Wayland connection flush failed: {err}"),
            });
        }
        if let Some(guard) = self.conn.prepare_read()
            && let Err(err) = guard.read()
            && is_fatal_wayland_error(&err)
        {
            self.disconnected = true;
            return Err(FormaError::InvalidOperation {
                reason: format!("Wayland socket read failed: {err}"),
            });
        }
        if let Err(err) = self.queue.dispatch_pending(&mut self.state)
            && is_fatal_dispatch_error(&err)
        {
            self.disconnected = true;
            return Err(FormaError::InvalidOperation {
                reason: format!("Wayland event dispatch failed: {err}"),
            });
        }
        let now_ms = self.state.now_ms();
        let (repeat_native, repeat_shell) = self.state.seat_state.tick_key_repeat(now_ms);
        self.state.native_events.extend(repeat_native);
        self.state.shell_events.extend(repeat_shell);
        Ok(())
    }
}

impl Drop for WaylandClient {
    fn drop(&mut self) {
        // Destroy nested popups strictly in LIFO order before toplevel windows.
        for popup_id in self.state.popup_stack.all_popups_lifo() {
            self.state.popup_stack.remove(popup_id);
            if let Some(mut win) = self.state.windows.remove(&popup_id.0) {
                win.destroy();
            }
        }
        let ids: Vec<u64> = self.state.windows.keys().copied().collect();
        for id in ids {
            if let Some(mut win) = self.state.windows.remove(&id) {
                win.destroy();
            }
        }
        // Destroy clipboard and text-input proxies before seat input objects, outputs, and globals.
        for (offer, _) in self.state.pending_offers.drain(..) {
            offer.destroy();
        }
        if let Some((offer, _)) = self.state.current_selection_offer.take() {
            offer.destroy();
        }
        if let Some((offer, _)) = self.state.active_dnd_offer.take() {
            offer.destroy();
        }
        if let Some((offer, _, _, _, _)) = self.state.pending_dnd_drop.take() {
            offer.destroy();
        }
        if let Some(source) = self.state.active_data_source.take() {
            source.destroy();
        }
        if let Some(drag_src) = self.state.active_drag_source.take() {
            drag_src.destroy();
        }
        if let Some(data_device) = self.data_device.take()
            && data_device.version() >= 2
        {
            data_device.release();
        }
        let _ = self.data_device_manager.take();
        if let Some(text_input) = self.state.text_input.take() {
            text_input.destroy();
        }
        if let Some(text_input_mgr) = self.text_input_manager.take() {
            text_input_mgr.destroy();
        }
        if let Some(dev) = self.state.cursor_shape_device.take() {
            dev.destroy();
        }
        if let Some(mgr) = self.state.cursor_shape_manager.take() {
            mgr.destroy();
        }
        if let Some(touch) = self.state.touch.take() {
            touch.release();
        }
        if let Some(pointer) = self.state.pointer.take() {
            pointer.release();
        }
        if let Some(keyboard) = self.state.keyboard.take() {
            keyboard.release();
        }
        if let Some(fs_mgr) = self.fractional_scale_manager.take() {
            fs_mgr.destroy();
        }
        if let Some(vp) = self.viewporter.take() {
            vp.destroy();
        }
        if let Some(deco_mgr) = self.decoration_manager.take() {
            deco_mgr.destroy();
        }
        for (_, output) in std::mem::take(&mut self.state.outputs) {
            if output.version() >= 3 {
                output.release();
            }
        }
        self.state.output_object_to_name.clear();
        self.wm_base.destroy();
        let _ = self.conn.flush();
    }
}

const fn map_wayland_cursor_shape(cursor: CursorIcon) -> wp_cursor_shape_device_v1::Shape {
    match cursor {
        CursorIcon::Default => wp_cursor_shape_device_v1::Shape::Default,
        CursorIcon::Pointer => wp_cursor_shape_device_v1::Shape::Pointer,
        CursorIcon::Text => wp_cursor_shape_device_v1::Shape::Text,
        CursorIcon::Move => wp_cursor_shape_device_v1::Shape::Move,
        CursorIcon::Grab => wp_cursor_shape_device_v1::Shape::Grab,
        CursorIcon::Grabbing => wp_cursor_shape_device_v1::Shape::Grabbing,
        CursorIcon::NotAllowed => wp_cursor_shape_device_v1::Shape::NotAllowed,
        CursorIcon::ResizeHorizontal => wp_cursor_shape_device_v1::Shape::EwResize,
        CursorIcon::ResizeVertical => wp_cursor_shape_device_v1::Shape::NsResize,
    }
}

const fn map_popup_anchor(anchor: WaylandPopupAnchor) -> xdg_positioner::Anchor {
    match anchor {
        WaylandPopupAnchor::None => xdg_positioner::Anchor::None,
        WaylandPopupAnchor::Top => xdg_positioner::Anchor::Top,
        WaylandPopupAnchor::Bottom => xdg_positioner::Anchor::Bottom,
        WaylandPopupAnchor::Left => xdg_positioner::Anchor::Left,
        WaylandPopupAnchor::Right => xdg_positioner::Anchor::Right,
        WaylandPopupAnchor::TopLeft => xdg_positioner::Anchor::TopLeft,
        WaylandPopupAnchor::BottomLeft => xdg_positioner::Anchor::BottomLeft,
        WaylandPopupAnchor::TopRight => xdg_positioner::Anchor::TopRight,
        WaylandPopupAnchor::BottomRight => xdg_positioner::Anchor::BottomRight,
    }
}

const fn map_popup_gravity(gravity: WaylandPopupGravity) -> xdg_positioner::Gravity {
    match gravity {
        WaylandPopupGravity::None => xdg_positioner::Gravity::None,
        WaylandPopupGravity::Top => xdg_positioner::Gravity::Top,
        WaylandPopupGravity::Bottom => xdg_positioner::Gravity::Bottom,
        WaylandPopupGravity::Left => xdg_positioner::Gravity::Left,
        WaylandPopupGravity::Right => xdg_positioner::Gravity::Right,
        WaylandPopupGravity::TopLeft => xdg_positioner::Gravity::TopLeft,
        WaylandPopupGravity::BottomLeft => xdg_positioner::Gravity::BottomLeft,
        WaylandPopupGravity::TopRight => xdg_positioner::Gravity::TopRight,
        WaylandPopupGravity::BottomRight => xdg_positioner::Gravity::BottomRight,
    }
}

const fn map_resize_edge(edge: WaylandResizeEdge) -> xdg_toplevel::ResizeEdge {
    match edge {
        WaylandResizeEdge::None => xdg_toplevel::ResizeEdge::None,
        WaylandResizeEdge::Top => xdg_toplevel::ResizeEdge::Top,
        WaylandResizeEdge::Bottom => xdg_toplevel::ResizeEdge::Bottom,
        WaylandResizeEdge::Left => xdg_toplevel::ResizeEdge::Left,
        WaylandResizeEdge::TopLeft => xdg_toplevel::ResizeEdge::TopLeft,
        WaylandResizeEdge::BottomLeft => xdg_toplevel::ResizeEdge::BottomLeft,
        WaylandResizeEdge::Right => xdg_toplevel::ResizeEdge::Right,
        WaylandResizeEdge::TopRight => xdg_toplevel::ResizeEdge::TopRight,
        WaylandResizeEdge::BottomRight => xdg_toplevel::ResizeEdge::BottomRight,
    }
}

fn send_damage(
    surface: &wl_surface::WlSurface,
    compositor_version: u32,
    scale: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    if compositor_version >= 4 {
        surface.damage_buffer(x, y, w, h);
    } else {
        let s = scale.max(1);
        let lx = x.div_euclid(s);
        let ly = y.div_euclid(s);
        let lx1 = x.saturating_add(w).saturating_add(s - 1).div_euclid(s);
        let ly1 = y.saturating_add(h).saturating_add(s - 1).div_euclid(s);
        surface.damage(lx, ly, lx1.saturating_sub(lx), ly1.saturating_sub(ly));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn try_acquire_slot_enforces_max_and_releases_on_drop() {
        let counter = Arc::new(AtomicUsize::new(0));
        let first = try_acquire_slot(&counter, 1);
        assert!(first.is_some());
        assert!(try_acquire_slot(&counter, 1).is_none());
        assert_eq!(counter.load(Ordering::Acquire), 1);

        drop(first);
        assert_eq!(counter.load(Ordering::Acquire), 0);

        let second = try_acquire_slot(&counter, 1);
        assert!(second.is_some());
        drop(second);
        assert_eq!(counter.load(Ordering::Acquire), 0);
    }

    #[test]
    fn push_bounded_offer_evicts_oldest_fifo_without_dropping_newer_offers() {
        let mut queue = VecDeque::new();
        let mut evicted = Vec::new();

        push_bounded_offer(&mut queue, 2, 1u32, |id| evicted.push(id));
        queue.back_mut().unwrap().1.push("text/plain".to_owned());
        push_bounded_offer(&mut queue, 2, 2u32, |id| evicted.push(id));
        queue
            .back_mut()
            .unwrap()
            .1
            .push("text/plain;charset=utf-8".to_owned());
        assert!(evicted.is_empty());

        push_bounded_offer(&mut queue, 2, 3u32, |id| evicted.push(id));
        assert_eq!(evicted, vec![1]);
        assert_eq!(
            queue,
            VecDeque::from([
                (2u32, vec!["text/plain;charset=utf-8".to_owned()]),
                (3u32, Vec::new()),
            ])
        );

        push_bounded_offer(&mut queue, 2, 4u32, |id| evicted.push(id));
        assert_eq!(evicted, vec![1, 2]);
        assert_eq!(
            queue,
            VecDeque::from([(3u32, Vec::new()), (4u32, Vec::new())])
        );

        let mut zero_queue = VecDeque::new();
        let mut zero_evicted = Vec::new();
        push_bounded_offer(&mut zero_queue, 0, 99u32, |id| zero_evicted.push(id));
        assert!(zero_queue.is_empty());
        assert_eq!(zero_evicted, vec![99]);
    }

    #[test]
    fn take_and_evict_others_preserves_matched_mimes_and_evicts_rest() {
        let mut queue = VecDeque::from([
            (1u32, vec!["text/html".to_owned()]),
            (
                2u32,
                vec![
                    "text/plain;charset=utf-8".to_owned(),
                    "text/plain".to_owned(),
                ],
            ),
            (3u32, vec!["image/png".to_owned()]),
        ]);
        let mut evicted = Vec::new();

        let selected = take_and_evict_others(&mut queue, |&id| id == 2, |id| evicted.push(id));
        assert_eq!(
            selected,
            vec![
                "text/plain;charset=utf-8".to_owned(),
                "text/plain".to_owned()
            ]
        );
        assert_eq!(evicted, vec![1, 3]);
        assert!(queue.is_empty());

        let mut dup_queue = VecDeque::from([
            (4u32, vec!["first".to_owned()]),
            (4u32, vec!["second".to_owned()]),
            (5u32, vec!["other".to_owned()]),
        ]);
        let mut dup_evicted = Vec::new();
        let dup_selected =
            take_and_evict_others(&mut dup_queue, |&id| id == 4, |id| dup_evicted.push(id));
        assert_eq!(dup_selected, vec!["first".to_owned()]);
        assert_eq!(dup_evicted, vec![4, 5]);
        assert!(dup_queue.is_empty());

        let mut miss_queue = VecDeque::from([(6u32, vec!["text/plain".to_owned()])]);
        let mut miss_evicted = Vec::new();
        let miss_selected =
            take_and_evict_others(&mut miss_queue, |&id| id == 99, |id| miss_evicted.push(id));
        assert!(miss_selected.is_empty());
        assert_eq!(miss_evicted, vec![6]);
        assert!(miss_queue.is_empty());
    }
}
