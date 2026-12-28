//! Non-blocking `evdev` hot-plug supervisor preserving [`TouchAxisCalibration`] across detach/re-attach (`SPEC-V3-04-R2`).
//!
//! Zero `unsafe` code lives here; Linux device opening and reads delegate to [`crate::linux::ffi::EvdevDevice`].

use std::collections::BTreeMap;

use forma_runtime::PlatformEvent;

use crate::linux::fbdev::{EvdevDecoder, TouchAxisCalibration};

/// Minimum allowed directory rescan interval in milliseconds (`SPEC-V3-04` §3.2).
pub const MIN_RESCAN_INTERVAL_MS: u64 = 500;
/// Default directory rescan interval in milliseconds.
pub const DEFAULT_RESCAN_INTERVAL_MS: u64 = 500;
/// Maximum non-blocking read batches drained per device per frame (bounds worst-case frame time).
const MAX_BATCHES_PER_FRAME: usize = 8;
/// Stack buffer size for each non-blocking `read_events` call.
const READ_BATCH_EVENTS: usize = 32;

/// Linux POSIX `EINTR` errno.
pub const EVDEV_ERR_EINTR: i32 = 4;
/// Linux POSIX `EIO` errno (device I/O failure / disconnect).
pub const EVDEV_ERR_EIO: i32 = 5;
/// Linux POSIX `EAGAIN` / `EWOULDBLOCK` errno (no pending events).
pub const EVDEV_ERR_EAGAIN: i32 = 11;
/// Linux POSIX `ENODEV` errno (device unplugged).
pub const EVDEV_ERR_ENODEV: i32 = 19;

/// Platform-independent raw `evdev` event tuple matching `<linux/input.h>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RawEvdevEvent {
    /// Event type (`EV_SYN`, `EV_KEY`, `EV_REL`, `EV_ABS`).
    pub ev_type: u16,
    /// Event code (`KEY_*`, `ABS_*`, `REL_*`).
    pub code: u16,
    /// Event value.
    pub value: i32,
}

/// Safe abstraction over `evdev` discovery, non-blocking open, read, and close.
pub trait EvdevBackend {
    /// Enumerates candidate `evdev` device node paths (e.g., `/dev/input/event0`).
    fn list_devices(&mut self) -> Vec<String>;
    /// Opens a device path with `O_NONBLOCK`, returning an opaque handle ID or POSIX errno.
    fn open_nonblock(&mut self, path: &str) -> Result<u64, i32>;
    /// Drains pending events into `out`, returning count or POSIX errno (`ENODEV`, `EIO`, `EAGAIN`, etc.).
    fn read_events(&mut self, handle: u64, out: &mut [RawEvdevEvent]) -> Result<usize, i32>;
    /// Closes a handle returned by [`Self::open_nonblock`].
    fn close(&mut self, handle: u64);
}

#[cfg(all(target_os = "linux", feature = "fbdev"))]
struct LinuxEvdevBackend {
    scan_dir: String,
    next_handle: u64,
    devices: BTreeMap<u64, crate::linux::ffi::EvdevDevice>,
}

#[cfg(all(target_os = "linux", feature = "fbdev"))]
impl LinuxEvdevBackend {
    fn new(scan_dir: impl Into<String>) -> Self {
        Self {
            scan_dir: scan_dir.into(),
            next_handle: 1,
            devices: BTreeMap::new(),
        }
    }
}

#[cfg(all(target_os = "linux", feature = "fbdev"))]
impl EvdevBackend for LinuxEvdevBackend {
    fn list_devices(&mut self) -> Vec<String> {
        let mut paths = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.scan_dir) else {
            return paths;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if let Some(s) = name.to_str()
                && s.starts_with("event")
            {
                paths.push(entry.path().to_string_lossy().into_owned());
            }
        }
        paths.sort();
        paths
    }

    fn open_nonblock(&mut self, path: &str) -> Result<u64, i32> {
        let dev = crate::linux::ffi::EvdevDevice::open_nonblock_raw(path)?;
        let id = self.next_handle;
        self.next_handle = self.next_handle.wrapping_add(1).max(1);
        self.devices.insert(id, dev);
        Ok(id)
    }

    fn read_events(&mut self, handle: u64, out: &mut [RawEvdevEvent]) -> Result<usize, i32> {
        let Some(dev) = self.devices.get_mut(&handle) else {
            return Err(EVDEV_ERR_ENODEV);
        };
        let mut raw_buf = [crate::linux::ffi::LinuxInputEvent::default(); READ_BATCH_EVENTS];
        let limit = out.len().min(raw_buf.len());
        let count = dev.read_events_raw(&mut raw_buf[..limit])?;
        for (dst, src) in out.iter_mut().zip(raw_buf.iter()).take(count) {
            *dst = RawEvdevEvent {
                ev_type: src.ev_type,
                code: src.code,
                value: src.value,
            };
        }
        Ok(count)
    }

    fn close(&mut self, handle: u64) {
        let _ = self.devices.remove(&handle);
    }
}

struct AttachedDevice {
    handle: u64,
    decoder: EvdevDecoder,
}

/// Non-blocking `evdev` hot-plug manager that detaches bad fds on `ENODEV`/`EIO`
/// and restores each node's [`TouchAxisCalibration`] upon re-plug.
pub struct EvdevHotplugManager {
    backend: Box<dyn EvdevBackend>,
    default_calibration: TouchAxisCalibration,
    calibrations: BTreeMap<String, TouchAxisCalibration>,
    attached: BTreeMap<String, AttachedDevice>,
    rescan_interval_ms: u64,
    last_scan_ms: Option<u64>,
}

impl std::fmt::Debug for EvdevHotplugManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EvdevHotplugManager")
            .field("attached_count", &self.attached.len())
            .field("calibration_count", &self.calibrations.len())
            .field("rescan_interval_ms", &self.rescan_interval_ms)
            .field("last_scan_ms", &self.last_scan_ms)
            .finish()
    }
}

impl EvdevHotplugManager {
    /// Creates a manager backed by real Linux `/dev/input/event*` nodes (`O_NONBLOCK`).
    #[cfg(all(target_os = "linux", feature = "fbdev"))]
    #[must_use]
    pub fn new_linux(
        scan_dir: impl Into<String>,
        default_calibration: TouchAxisCalibration,
        rescan_interval_ms: u64,
    ) -> Self {
        Self::with_backend(
            Box::new(LinuxEvdevBackend::new(scan_dir)),
            default_calibration,
            rescan_interval_ms,
        )
    }

    /// Creates a manager with an injected [`EvdevBackend`] (deterministic host testing).
    ///
    /// `rescan_interval_ms` is clamped to at least [`MIN_RESCAN_INTERVAL_MS`] (`500 ms`).
    #[must_use]
    pub fn with_backend(
        backend: Box<dyn EvdevBackend>,
        default_calibration: TouchAxisCalibration,
        rescan_interval_ms: u64,
    ) -> Self {
        Self {
            backend,
            default_calibration,
            calibrations: BTreeMap::new(),
            attached: BTreeMap::new(),
            rescan_interval_ms: rescan_interval_ms.max(MIN_RESCAN_INTERVAL_MS),
            last_scan_ms: None,
        }
    }

    /// Registers or updates the calibration preserved for `path` across unplug/re-plug cycles.
    ///
    /// Updates active decoder calibration in place so in-flight touch/button state is preserved.
    pub fn set_calibration(&mut self, path: impl Into<String>, calibration: TouchAxisCalibration) {
        let key = path.into();
        if let Some(dev) = self.attached.get_mut(&key) {
            dev.decoder.set_calibration(calibration);
        }
        self.calibrations.insert(key, calibration);
    }

    /// Returns the calibration currently bound to `path` (or the default calibration).
    #[must_use]
    pub fn calibration_for(&self, path: &str) -> TouchAxisCalibration {
        self.calibrations
            .get(path)
            .copied()
            .unwrap_or(self.default_calibration)
    }

    /// Returns the count of currently attached `evdev` devices.
    #[must_use]
    pub fn attached_count(&self) -> usize {
        self.attached.len()
    }

    /// Returns sorted paths of currently attached `evdev` devices.
    #[must_use]
    pub fn attached_paths(&self) -> Vec<String> {
        self.attached.keys().cloned().collect()
    }

    /// Performs a zero-blocking poll pass at monotonic timestamp `now_ms`.
    ///
    /// - Rescans device directory at most once every `rescan_interval_ms` (`>= 500 ms`);
    /// - Immediately closes and detaches any device reporting `ENODEV`/`EIO` (or other fatal error);
    /// - Preserves per-device [`TouchAxisCalibration`] so re-attached nodes map identically.
    pub fn poll_events(&mut self, now_ms: u64) -> Vec<PlatformEvent> {
        let should_scan = self
            .last_scan_ms
            .is_none_or(|prev| now_ms.saturating_sub(prev) >= self.rescan_interval_ms);
        if should_scan {
            self.last_scan_ms = Some(now_ms);
            self.scan_and_attach();
        }

        let mut events = Vec::new();
        let mut detach = Vec::new();
        let mut buf = [RawEvdevEvent::default(); READ_BATCH_EVENTS];
        let paths: Vec<String> = self.attached.keys().cloned().collect();

        for path in paths {
            let Some(dev) = self.attached.get_mut(&path) else {
                continue;
            };
            let mut failed = false;
            for _ in 0..MAX_BATCHES_PER_FRAME {
                match self.backend.read_events(dev.handle, &mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        for raw in &buf[..n] {
                            if let Some(ev) = dev.decoder.feed(raw.ev_type, raw.code, raw.value) {
                                events.push(ev);
                            }
                        }
                        if n < buf.len() {
                            break;
                        }
                    }
                    Err(EVDEV_ERR_EAGAIN | EVDEV_ERR_EINTR) => break,
                    Err(_) => {
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                detach.push(path);
            }
        }

        for path in detach {
            if let Some(dev) = self.attached.remove(&path) {
                self.backend.close(dev.handle);
            }
        }
        events
    }

    fn scan_and_attach(&mut self) {
        let paths = self.backend.list_devices();
        for path in paths {
            if self.attached.contains_key(&path) {
                continue;
            }
            if let Ok(handle) = self.backend.open_nonblock(&path) {
                let cal = self.calibration_for(&path);
                self.attached.insert(
                    path,
                    AttachedDevice {
                        handle,
                        decoder: EvdevDecoder::new(cal),
                    },
                );
            }
        }
    }
}

impl Drop for EvdevHotplugManager {
    fn drop(&mut self) {
        let keys: Vec<String> = self.attached.keys().cloned().collect();
        for path in keys {
            if let Some(dev) = self.attached.remove(&path) {
                self.backend.close(dev.handle);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::collections::VecDeque;

    use forma_runtime::PointerKind;

    use super::*;
    use crate::linux::fbdev::{
        ABS_MT_POSITION_X, ABS_MT_POSITION_Y, BTN_TOUCH, EV_ABS, EV_KEY, EV_SYN, SYN_REPORT,
    };

    struct ScriptedBackend {
        present: Vec<String>,
        next_handle: u64,
        open_count: usize,
        closed: Vec<u64>,
        list_calls: usize,
        queues: BTreeMap<u64, VecDeque<Result<Vec<RawEvdevEvent>, i32>>>,
        next_read_plan: VecDeque<Result<Vec<RawEvdevEvent>, i32>>,
    }

    impl ScriptedBackend {
        fn new(present: Vec<String>) -> Self {
            Self {
                present,
                next_handle: 1,
                open_count: 0,
                closed: Vec::new(),
                list_calls: 0,
                queues: BTreeMap::new(),
                next_read_plan: VecDeque::new(),
            }
        }
    }

    impl EvdevBackend for ScriptedBackend {
        fn list_devices(&mut self) -> Vec<String> {
            self.list_calls += 1;
            self.present.clone()
        }
        fn open_nonblock(&mut self, _path: &str) -> Result<u64, i32> {
            let h = self.next_handle;
            self.next_handle += 1;
            self.open_count += 1;
            self.queues
                .insert(h, std::mem::take(&mut self.next_read_plan));
            Ok(h)
        }
        fn read_events(&mut self, handle: u64, out: &mut [RawEvdevEvent]) -> Result<usize, i32> {
            let Some(q) = self.queues.get_mut(&handle) else {
                return Err(EVDEV_ERR_ENODEV);
            };
            match q.pop_front() {
                None => Ok(0),
                Some(Ok(evs)) => {
                    let n = evs.len().min(out.len());
                    out[..n].copy_from_slice(&evs[..n]);
                    Ok(n)
                }
                Some(Err(errno)) => Err(errno),
            }
        }
        fn close(&mut self, handle: u64) {
            self.closed.push(handle);
            self.queues.remove(&handle);
        }
    }

    fn touch_tap(x: i32, y: i32) -> Vec<RawEvdevEvent> {
        vec![
            RawEvdevEvent {
                ev_type: EV_ABS,
                code: ABS_MT_POSITION_X,
                value: x,
            },
            RawEvdevEvent {
                ev_type: EV_ABS,
                code: ABS_MT_POSITION_Y,
                value: y,
            },
            RawEvdevEvent {
                ev_type: EV_KEY,
                code: BTN_TOUCH,
                value: 1,
            },
            RawEvdevEvent {
                ev_type: EV_SYN,
                code: SYN_REPORT,
                value: 0,
            },
        ]
    }

    #[test]
    fn evdev_hotplug_recovers_from_enodev_and_preserves_calibration() {
        use std::cell::RefCell;
        use std::rc::Rc;

        struct SharedBackend(Rc<RefCell<ScriptedBackend>>);
        impl EvdevBackend for SharedBackend {
            fn list_devices(&mut self) -> Vec<String> {
                self.0.borrow_mut().list_devices()
            }
            fn open_nonblock(&mut self, path: &str) -> Result<u64, i32> {
                self.0.borrow_mut().open_nonblock(path)
            }
            fn read_events(
                &mut self,
                handle: u64,
                out: &mut [RawEvdevEvent],
            ) -> Result<usize, i32> {
                self.0.borrow_mut().read_events(handle, out)
            }
            fn close(&mut self, handle: u64) {
                self.0.borrow_mut().close(handle);
            }
        }

        let dev_path = "/dev/input/event2";
        let shared = Rc::new(RefCell::new(ScriptedBackend::new(vec![dev_path.into()])));
        shared
            .borrow_mut()
            .next_read_plan
            .push_back(Ok(touch_tap(500, 250)));

        let default_cal = TouchAxisCalibration {
            min_x: 0,
            max_x: 100,
            min_y: 0,
            max_y: 100,
            screen_w: 100.0,
            screen_h: 100.0,
        };
        let custom_cal = TouchAxisCalibration {
            min_x: 0,
            max_x: 1000,
            min_y: 0,
            max_y: 500,
            screen_w: 800.0,
            screen_h: 480.0,
        };

        let mut mgr = EvdevHotplugManager::with_backend(
            Box::new(SharedBackend(Rc::clone(&shared))),
            default_cal,
            100, // Clamped up to MIN_RESCAN_INTERVAL_MS (500).
        );
        mgr.set_calibration(dev_path, custom_cal);

        // Initial scan attaches event2 and produces calibrated touch event.
        let evs = mgr.poll_events(0);
        assert_eq!(mgr.attached_count(), 1);
        assert_eq!(
            evs,
            vec![PlatformEvent::Pointer {
                id: 0,
                kind: PointerKind::Down,
                button: 0,
                x: 400.0,
                y: 240.0,
                scale: 1.0,
            }]
        );

        // Simulate hot-unplug returning ENODEV: fd must drop immediately without panic.
        shared
            .borrow_mut()
            .queues
            .get_mut(&1)
            .unwrap()
            .push_back(Err(EVDEV_ERR_ENODEV));
        shared.borrow_mut().present.clear();
        let evs_unplug = mgr.poll_events(100);
        assert!(evs_unplug.is_empty());
        assert_eq!(mgr.attached_count(), 0);
        assert_eq!(shared.borrow().closed, vec![1]);

        // Device reappears at t=300ms (< 500ms interval) -> must NOT rescan yet.
        shared.borrow_mut().present.push(dev_path.into());
        shared
            .borrow_mut()
            .next_read_plan
            .push_back(Ok(touch_tap(500, 250)));
        let _ = mgr.poll_events(300);
        assert_eq!(mgr.attached_count(), 0);
        assert_eq!(shared.borrow().list_calls, 1);

        // At t=500ms (>= 500ms interval) -> rescans, re-attaches, preserves exact TouchAxisCalibration.
        let evs_replug = mgr.poll_events(500);
        assert_eq!(mgr.attached_count(), 1);
        assert_eq!(shared.borrow().list_calls, 2);
        assert_eq!(
            evs_replug,
            vec![PlatformEvent::Pointer {
                id: 0,
                kind: PointerKind::Down,
                button: 0,
                x: 400.0,
                y: 240.0,
                scale: 1.0,
            }]
        );

        // Simulate EIO fatal error -> also immediately detaches dead handle.
        shared
            .borrow_mut()
            .queues
            .get_mut(&2)
            .unwrap()
            .push_back(Err(EVDEV_ERR_EIO));
        let _ = mgr.poll_events(600);
        assert_eq!(mgr.attached_count(), 0);
        assert_eq!(shared.borrow().closed, vec![1, 2]);
    }

    #[test]
    fn evdev_hotplug_set_calibration_preserves_in_flight_touch_state() {
        let dev_path = "/dev/input/event0";
        let mut backend = ScriptedBackend::new(vec![dev_path.into()]);
        // First batch: BTN_TOUCH=1 + ABS_X=500 without SYN_REPORT yet.
        backend.next_read_plan.push_back(Ok(vec![
            RawEvdevEvent {
                ev_type: EV_ABS,
                code: ABS_MT_POSITION_X,
                value: 500,
            },
            RawEvdevEvent {
                ev_type: EV_KEY,
                code: BTN_TOUCH,
                value: 1,
            },
        ]));
        let initial_cal = TouchAxisCalibration {
            min_x: 0,
            max_x: 1000,
            min_y: 0,
            max_y: 1000,
            screen_w: 200.0,
            screen_h: 200.0,
        };
        let mut mgr = EvdevHotplugManager::with_backend(Box::new(backend), initial_cal, 500);
        assert!(mgr.poll_events(0).is_empty());
        assert_eq!(mgr.attached_count(), 1);

        // Update calibration mid-gesture; subsequent Y+SYN must still emit Down with preserved pending touch.
        let updated_cal = TouchAxisCalibration {
            min_x: 0,
            max_x: 1000,
            min_y: 0,
            max_y: 1000,
            screen_w: 400.0,
            screen_h: 400.0,
        };
        mgr.set_calibration(dev_path, updated_cal);
        let dev = mgr.attached.get_mut(dev_path).unwrap();
        assert_eq!(dev.decoder.feed(EV_ABS, ABS_MT_POSITION_Y, 250), None);
        assert_eq!(
            dev.decoder.feed(EV_SYN, SYN_REPORT, 0),
            Some(PlatformEvent::Pointer {
                id: 0,
                kind: PointerKind::Down,
                button: 0,
                x: 100.0,
                y: 100.0,
                scale: 1.0,
            })
        );
    }
}
