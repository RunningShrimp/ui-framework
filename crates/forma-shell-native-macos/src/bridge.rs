//! macOS 壳层桥接:实现内核 [`OsShellBridge`](forma_kernel::OsShellBridge)。
//!
//! 线程模型(E-M12j §2.3):桥接是 `Send + Sync` 的意图队列;NSWindow 非 Send,
//! 意图由 [`MacShellBridge::drain_into`] 在主线程泵循环中应用到表面。
//! 当前仅落地合成器背景;其余契约方法为无副作用占位(逐里程碑实装)。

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
    /// 文件选择器请求计数(占位 request_id 生成)。
    picker_counter: Mutex<u64>,
}

/// 待应用的合成器背景意图队列(区域、圆角、材质)。
type BackdropQueue = Vec<(Rect, f32, NativeBackdrop)>;

impl MacShellBridge {
    /// 取走全部挂起背景意图并应用到表面(主线程调用)。
    pub fn drain_into(&self, surface: &mut MacSurface) {
        for (region, radius, material) in self.take_backdrops() {
            let _applied = surface.apply_backdrop(region, radius, material);
        }
    }

    fn take_backdrops(&self) -> Vec<(Rect, f32, NativeBackdrop)> {
        match self.backdrops.lock() {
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

    fn open_native_file_picker(&self, _req: FilePickerRequest) -> PickerFuture {
        let id = self
            .picker_counter
            .lock()
            .map(|mut c| {
                *c += 1;
                *c
            })
            .unwrap_or(0);
        PickerFuture { request_id: id }
    }

    fn update_ime_caret_rect(&self, _rect: Rect) {}

    fn push_accesskit_update(&self, _update: &AccessKitTreeUpdate) {}

    fn subscribe_environment_signals(&self, _sink: EnvSignalSink) {}
}
