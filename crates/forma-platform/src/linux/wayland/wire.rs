//! 纯安全 `wayland-client` + `xdg_shell` 协议客户端与双缓冲 `wl_shm` 池实现。

use std::collections::{BTreeMap, HashMap};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Seek, SeekFrom, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use forma_kernel::{FormaError, Rect};
use forma_runtime::native::NativeEvent;
use forma_runtime::{ShellEvent, WindowId};
use wayland_client::backend::WaylandError;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface,
};
use wayland_client::{Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::xdg::shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base};

use super::WaylandProtocolState;
use super::state::{
    DoubleBufferTracker, MAX_RETIRED_SHM_POOLS, RetiredPoolQueue, WaylandConfigureState,
    WaylandSeatState, clip_damage_rect, is_fatal_wayland_io_kind, rgba_to_argb8888_into,
    validate_xdg_runtime_dir,
};

static SHM_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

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

pub(super) struct WireWindow {
    wl_surface: wl_surface::WlSurface,
    xdg_surface: xdg_surface::XdgSurface,
    xdg_toplevel: xdg_toplevel::XdgToplevel,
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
        // Destroy surface roles before backing buffers/pools so no attached buffer is freed early.
        self.xdg_toplevel.destroy();
        self.xdg_surface.destroy();
        self.wl_surface.destroy();
        if let Some(mut pool) = self.pool.take() {
            pool.destroy_objects();
        }
        self.retired_pools
            .destroy_all(destroy_retired_buffer, destroy_retired_pool);
    }
}

/// Internal `wayland-client` event dispatch state.
pub(super) struct DispatchState {
    pub(super) seat_state: WaylandSeatState,
    pub(super) surface_to_window: HashMap<wayland_client::backend::ObjectId, WindowId>,
    pub(super) windows: BTreeMap<u64, WireWindow>,
    pub(super) shell_events: Vec<ShellEvent>,
    pub(super) native_events: Vec<NativeEvent>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
}

impl DispatchState {
    fn new() -> Self {
        Self {
            seat_state: WaylandSeatState::new(),
            surface_to_window: HashMap::new(),
            windows: BTreeMap::new(),
            shell_events: Vec::new(),
            native_events: Vec::new(),
            pointer: None,
            keyboard: None,
        }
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
        _state: &mut Self,
        _proxy: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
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

impl Dispatch<wl_surface::WlSurface, WindowId> for DispatchState {
    fn event(
        _state: &mut Self,
        _proxy: &wl_surface::WlSurface,
        _event: wl_surface::Event,
        _data: &WindowId,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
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
                    state.pointer = Some(seat.get_pointer(qh, ()));
                }
            } else if let Some(pointer) = state.pointer.take() {
                pointer.release();
            }

            if caps.contains(wl_seat::Capability::Keyboard) {
                if state.keyboard.is_none() {
                    state.keyboard = Some(seat.get_keyboard(qh, ()));
                }
            } else if let Some(keyboard) = state.keyboard.take() {
                keyboard.release();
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
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                if let Some(&win_id) = state.surface_to_window.get(&surface.id()) {
                    let ev = state
                        .seat_state
                        .on_pointer_enter(win_id, surface_x, surface_y);
                    state.native_events.push(ev);
                }
            }
            wl_pointer::Event::Leave { surface, .. } => {
                if let Some(&win_id) = state.surface_to_window.get(&surface.id()) {
                    state.seat_state.on_pointer_leave(win_id);
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                if let Some(ev) = state.seat_state.on_pointer_motion(surface_x, surface_y) {
                    state.native_events.push(ev);
                }
            }
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(btn_state),
                ..
            } => {
                let pressed = matches!(btn_state, wl_pointer::ButtonState::Pressed);
                if let Some(ev) = state.seat_state.on_pointer_button(button, pressed) {
                    state.native_events.push(ev);
                }
            }
            wl_pointer::Event::Axis {
                axis: WEnum::Value(axis),
                value,
                ..
            } => {
                let is_vertical = matches!(axis, wl_pointer::Axis::VerticalScroll);
                if let Some(ev) = state.seat_state.on_pointer_axis(is_vertical, value) {
                    state.native_events.push(ev);
                }
            }
            _ => {}
        }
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
            wl_keyboard::Event::Enter { surface, .. } => {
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
                key,
                state: WEnum::Value(key_state),
                ..
            } => {
                let pressed = matches!(key_state, wl_keyboard::KeyState::Pressed);
                let (native, shell) = state.seat_state.on_keyboard_key(key, pressed);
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

/// Safe `wayland-client` + `xdg_shell` connection wrapper.
pub(super) struct WaylandClient {
    conn: Connection,
    queue: EventQueue<DispatchState>,
    qh: QueueHandle<DispatchState>,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    wm_base: xdg_wm_base::XdgWmBase,
    _seat: Option<wl_seat::WlSeat>,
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
        let has_text_input = globals.contents().with_list(|list| {
            list.iter()
                .any(|g| g.interface == "zwp_text_input_manager_v3")
        });
        let has_data_device = globals
            .contents()
            .with_list(|list| list.iter().any(|g| g.interface == "wl_data_device_manager"));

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
                _seat: seat,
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
    ) -> Result<(), FormaError> {
        let wl_surface = self.compositor.create_surface(&self.qh, window_id);
        let xdg_surface = self
            .wm_base
            .get_xdg_surface(&wl_surface, &self.qh, window_id);
        let xdg_toplevel = xdg_surface.get_toplevel(&self.qh, window_id);
        xdg_toplevel.set_title(title.to_owned());
        // Initial empty commit triggers xdg_surface.configure per xdg-shell specification.
        wl_surface.commit();

        self.state.register_surface(&wl_surface, window_id);
        self.state.windows.insert(
            window_id.0,
            WireWindow {
                wl_surface,
                xdg_surface,
                xdg_toplevel,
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

    pub(super) fn set_title(&self, window_id: WindowId, title: &str) {
        if let Some(win) = self.state.windows.get(&window_id.0) {
            win.xdg_toplevel.set_title(title.to_owned());
            let _ = self.conn.flush();
        }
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
    ) -> Result<(), FormaError> {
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

        win.wl_surface.attach(Some(&buffer), 0, 0);
        if damage.is_empty() {
            send_damage(&win.wl_surface, compositor_version, 0, 0, w_i32, h_i32);
        } else {
            for &rect in damage {
                if let Some((x, y, w, h)) = clip_damage_rect(rect, w_i32, h_i32) {
                    send_damage(&win.wl_surface, compositor_version, x, y, w, h);
                }
            }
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
        Ok(())
    }

    pub(super) fn destroy_window(&mut self, window_id: WindowId) {
        if let Some(mut win) = self.state.windows.remove(&window_id.0) {
            self.state.unregister_surface(&win.wl_surface);
            win.destroy();
            let _ = self.conn.flush();
        }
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
        Ok(())
    }
}

impl Drop for WaylandClient {
    fn drop(&mut self) {
        let ids: Vec<u64> = self.state.windows.keys().copied().collect();
        for id in ids {
            if let Some(mut win) = self.state.windows.remove(&id) {
                win.destroy();
            }
        }
        if let Some(pointer) = self.state.pointer.take() {
            pointer.release();
        }
        if let Some(keyboard) = self.state.keyboard.take() {
            keyboard.release();
        }
        self.wm_base.destroy();
        let _ = self.conn.flush();
    }
}

fn send_damage(
    surface: &wl_surface::WlSurface,
    compositor_version: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    if compositor_version >= 4 {
        surface.damage_buffer(x, y, w, h);
    } else {
        surface.damage(x, y, w, h);
    }
}
