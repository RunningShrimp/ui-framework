//! macOS 壳层桥接:实现内核 [`OsShellBridge`](forma_kernel::OsShellBridge)。
//!
//! 线程模型(E-M12j §2.3):桥接是 `Send + Sync` 的意图队列;NSWindow 非 Send,
//! 意图由 [`MacShellBridge::drain_into`] 在主线程泵循环中应用到表面。
//! 当前已落地合成器背景(E-M12j)与文件选择器(E-M12k);其余契约方法为无副作用占位(逐里程碑实装)。

use std::collections::BTreeMap;
use std::sync::Mutex;

use forma_kernel::{
    AccessKitTreeUpdate, CommandTree, EnvSignalSink, FilePickerRequest, NativeBackdrop,
    OsShellBridge, PickerFuture, Rect, WindowChromeSpec,
};

use crate::surface::MacSurface;

/// macOS 桥接:跨线程收集意图,主线程消费。
#[derive(Default)]
pub struct MacShellBridge {
    /// 挂起的合成器背景意图(区域、圆角、材质)。
    backdrops: Mutex<BackdropQueue>,
    /// 挂起的文件选择器请求(与 request_id 出队顺序一一对应)。
    picker_requests: Mutex<PickerRequestQueue>,
    /// 文件选择器请求计数(request_id 生成,单调递增)。
    picker_counter: Mutex<u64>,
    /// 已完成的选择结果(按 request_id 索引,一次性取走)。
    picker_results: Mutex<PickerResultMap>,
}

/// 待处理的文件选择器请求队列。
type PickerRequestQueue = Vec<(u64, FilePickerRequest)>;

/// 文件选择结果:request_id → 路径列表(取消为空表)。
type PickerResultMap = BTreeMap<u64, Vec<String>>;

/// 待应用的合成器背景意图队列(区域、圆角、材质)。
type BackdropQueue = Vec<(Rect, f32, NativeBackdrop)>;

impl MacShellBridge {
    /// 取走全部挂起背景意图并应用到表面;随后处理文件选择请求(主线程调用)。
    pub fn drain_into(&self, surface: &mut MacSurface) {
        for (region, radius, material) in self.take_backdrops() {
            let _applied = surface.apply_backdrop(region, radius, material);
        }
        self.drain_pickers_if_main();
    }

    /// 处理挂起文件选择请求;非主线程(NSOpenPanel 前提不成立)保留请求返回 false。
    fn drain_pickers_if_main(&self) -> bool {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            return false;
        };
        for (request_id, req) in self.take_picker_requests() {
            let paths = crate::ffi::run_open_panel(mtm, &req);
            if let Ok(mut m) = self.picker_results.lock() {
                m.insert(request_id, paths);
            }
        }
        true
    }

    /// 取走一次文件选择结果(按 request_id,取后即删)。
    pub fn take_picker_result(&self, request_id: u64) -> Option<Vec<String>> {
        let mut m = self.picker_results.lock().ok()?;
        m.remove(&request_id)
    }

    fn take_backdrops(&self) -> Vec<(Rect, f32, NativeBackdrop)> {
        match self.backdrops.lock() {
            Ok(mut q) => std::mem::take(&mut q),
            Err(_) => Vec::new(),
        }
    }

    fn take_picker_requests(&self) -> Vec<(u64, FilePickerRequest)> {
        match self.picker_requests.lock() {
            Ok(mut q) => std::mem::take(&mut q),
            Err(_) => Vec::new(),
        }
    }
}

impl OsShellBridge for MacShellBridge {
    fn sync_window_chrome(&self, _spec: &WindowChromeSpec) {}

    fn attach_compositor_backdrop(
        &self,
        region: Rect,
        radius: f32,
        material: NativeBackdrop,
    ) -> bool {
        // macOS 三种意图均可表达(Acrylic/Mica 映射 + None 撤除),恒 true;
        // 队列锁不可用时静默丢弃属降级路径(桥接仅诊断用),保持契约不 panic。
        if let Ok(mut q) = self.backdrops.lock() {
            q.push((region, radius, material));
        }
        true
    }

    fn sync_global_menu_bar(&self, _commands: &CommandTree) {}

    fn open_native_file_picker(&self, req: FilePickerRequest) -> PickerFuture {
        let id = self
            .picker_counter
            .lock()
            .map(|mut c| {
                *c += 1;
                *c
            })
            .unwrap_or(0);
        if let Ok(mut q) = self.picker_requests.lock() {
            q.push((id, req));
        }
        PickerFuture { request_id: id }
    }

    fn update_ime_caret_rect(&self, _rect: Rect) {}

    fn push_accesskit_update(&self, _update: &AccessKitTreeUpdate) {}

    fn subscribe_environment_signals(&self, _sink: EnvSignalSink) {}
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn req(allow_multiple: bool) -> FilePickerRequest {
        FilePickerRequest { allow_multiple }
    }

    #[test]
    fn picker_requests_queue_in_order_with_monotonic_ids() {
        let bridge = MacShellBridge::default();
        let f1 = bridge.open_native_file_picker(req(false));
        let f2 = bridge.open_native_file_picker(req(true));
        assert_eq!(f2.request_id, f1.request_id + 1);
        let q = bridge.take_picker_requests();
        assert_eq!(q.len(), 2);
        assert_eq!(q[0].0, f1.request_id);
        assert_eq!(q[1].0, f2.request_id);
        assert!(q[1].1.allow_multiple);
    }

    #[test]
    fn picker_result_slot_is_take_once_by_request_id() {
        let bridge = MacShellBridge::default();
        if let Ok(mut m) = bridge.picker_results.lock() {
            m.insert(7, vec!["/tmp/a.txt".to_string()]);
        }
        assert_eq!(
            bridge.take_picker_result(7),
            Some(vec!["/tmp/a.txt".to_string()])
        );
        assert_eq!(bridge.take_picker_result(7), None);
        assert_eq!(bridge.take_picker_result(9), None);
    }

    #[test]
    fn drain_off_main_thread_defers_picker_requests() {
        // 测试线程不是主线程:drain 必须原样保留请求、不触 NSOpenPanel、不写结果。
        let bridge = MacShellBridge::default();
        let future = bridge.open_native_file_picker(req(false));
        assert!(!bridge.drain_pickers_if_main());
        let q = bridge.take_picker_requests();
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].0, future.request_id);
        assert_eq!(bridge.take_picker_result(future.request_id), None);
    }
}
