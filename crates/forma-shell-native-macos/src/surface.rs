//! Cocoa 表面:实现 [`Surface`](forma_shell::Surface) 与
//! [`PresentTarget`](forma_shell::PresentTarget),把 NSWindow 事件翻译为
//! [`NativeEvent`](forma_shell_native::NativeEvent),并用 NSImageView 承载 CPU 帧。
//!
//! 坐标约定:AppKit 窗口坐标原点在左下,y 轴向上;安全层沿用 UI 的左上原点,
//! 因此在翻译时翻转 y(§NativeEvent 契约)。

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use forma_kernel::{FormaError, NativeBackdrop, PixelBuffer, Rect};
use forma_layout::Size;
use forma_render::encode_png;
use forma_shell::{PresentTarget, ShellEvent, Surface, WindowId, WindowSpec};
use forma_shell_native::{NativeEvent, NativeKey};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSEventType, NSImageView, NSVisualEffectMaterial, NSVisualEffectView, NSWindow,
    NSWindowOrderingMode,
};

use crate::ffi;

/// 一个 Cocoa 窗口。
/// 一个 Cocoa 窗口的内部状态(测试与诊断可读;字段修改仍走安全方法)。
pub struct MacWindow {
    /// 原生窗口。
    pub window: Retained<NSWindow>,
    /// 内容容器(效果视图与图像视图的父视图)。
    pub container: Retained<objc2_app_kit::NSView>,
    /// CPU 帧承载视图。
    pub view: Retained<NSImageView>,
    /// 合成器背景视图(E-M12j;`None` 表示未挂接)。
    pub effect: Option<Retained<NSVisualEffectView>>,
    /// 逻辑宽。
    pub width: f32,
    /// 逻辑高。
    pub height: f32,
    /// 缩放系数。
    pub scale: f32,
    /// 是否打开。
    pub open: bool,
}

/// macOS 表面:单进程多窗口,主线程驱动。
pub struct MacSurface {
    mtm: MainThreadMarker,
    app: Retained<NSApplication>,
    windows: BTreeMap<u64, MacWindow>,
    next_id: u64,
    pending_shell: VecDeque<ShellEvent>,
    pending_native: Vec<NativeEvent>,
    active: Option<WindowId>,
}

impl MacSurface {
    /// 初始化 AppKit 应用(常规激活策略 + 完成启动)。
    ///
    /// # Errors
    /// 非主线程调用返回 [`FormaError::InvalidOperation`](FormaError::InvalidOperation)。
    pub fn new(mtm: MainThreadMarker) -> Self {
        let app = ffi::make_app(mtm);
        Self {
            mtm,
            app,
            windows: BTreeMap::new(),
            next_id: 1,
            pending_shell: VecDeque::new(),
            pending_native: Vec::new(),
            active: None,
        }
    }

    /// 取走自上次调用以来翻译出的输入事件(指针/滚轮/键盘)。
    #[must_use]
    /// 应用合成器背景意图到全部打开窗口(E-M12j)。
    ///
    /// 材质映射:Acrylic→UnderWindowBackground、Mica→Sidebar(单向降级,
    /// 详设 §2.1);`None` 撤除效果视图。恒返回 true(macOS 三种意图均可表达)。
    pub fn apply_backdrop(&mut self, region: Rect, radius: f32, material: NativeBackdrop) -> bool {
        let material = match material {
            NativeBackdrop::None => {
                for w in self.windows.values_mut() {
                    if let Some(effect) = w.effect.take() {
                        effect.removeFromSuperview();
                    }
                }
                return true;
            }
            NativeBackdrop::Acrylic => NSVisualEffectMaterial::UnderWindowBackground,
            NativeBackdrop::Mica => NSVisualEffectMaterial::Sidebar,
        };
        for w in self.windows.values_mut() {
            let effect = match &w.effect {
                Some(effect) => effect.clone(),
                None => {
                    let effect = ffi::make_effect_view(self.mtm, material);
                    w.container.addSubview_positioned_relativeTo(
                        &effect,
                        NSWindowOrderingMode::Below,
                        Some(&w.view),
                    );
                    w.effect = Some(effect.clone());
                    effect
                }
            };
            effect.setMaterial(material);
            // AppKit 左下原点;y 翻转(模块头部坐标约定)。
            effect.setFrame(appkit_rect(region, w.height));
            if radius > 0.0 {
                ffi::set_rounded(&effect, radius);
            }
        }
        true
    }

    /// 应用全局菜单树(E-M12m):委托 ffi 构造 NSMenu 并设为应用主菜单。
    ///
    /// 动作分发不在 E-M12m(见详设 §2.3):本步只真实同步结构/标签/
    /// 可用态/快捷键;命令回调上行队列属 E-M12n。
    pub fn apply_menu(&mut self, tree: &forma_kernel::CommandTree) {
        let menu = ffi::build_menu(self.mtm, tree);
        self.app.setMainMenu(Some(&menu));
    }

    /// 应用一条 AccessKit 语义更新(E-M12n §2.2):本里程碑落主线程生效序;
    /// NSAccessibility 元素映射在 E-M12o 于本挂点追加。
    pub fn apply_accesskit(&mut self, _update: &forma_kernel::AccessKitTreeUpdate) {}

    /// 窗口内部状态(测试与诊断只读入口)。
    pub fn window_state(&self, id: WindowId) -> Option<&MacWindow> {
        self.windows.get(&id.0)
    }

    /// 取走累积的 [`NativeEvent`] 输入事件(翻译自 AppKit 事件)。
    pub fn take_native(&mut self) -> Vec<NativeEvent> {
        core::mem::take(&mut self.pending_native)
    }

    /// 轮询 OS 事件队列,翻译为 ShellEvent(入待发队列)与输入事件。
    fn pump_os(&mut self) {
        // 每帧最多 200 个事件,避免事件风暴拖死帧循环。
        for _ in 0..200 {
            let Some(event) = ffi::next_event(&self.app, 0.002) else {
                break;
            };
            ffi::send_event(&self.app, &event);
            self.translate(&event);
        }
        self.detect_window_changes();
    }

    fn translate(&mut self, event: &objc2_app_kit::NSEvent) {
        let Some(id) = self.active else {
            return;
        };
        let Some(window) = self.windows.get_mut(&id.0) else {
            return;
        };
        let height = window.height;
        let (x, y_up) = ffi::event_point(event);
        let y = height - y_up;
        let native = match ffi::event_type(event) {
            NSEventType::LeftMouseDown => Some(NativeEvent::PointerPressed { id, x, y }),
            NSEventType::LeftMouseUp => Some(NativeEvent::PointerReleased { id, x, y }),
            NSEventType::LeftMouseDragged => Some(NativeEvent::PointerMoved { id, x, y }),
            NSEventType::ScrollWheel => Some(NativeEvent::Wheel {
                id,
                x,
                y,
                delta_y: ffi::event_scroll_y(event),
            }),
            NSEventType::KeyDown => {
                if let Some(key) = map_key(event) {
                    Some(NativeEvent::KeyPressed {
                        id,
                        key,
                        shift: ffi::event_shift(event),
                    })
                } else {
                    // 可打印字符(文本 M8.6):单字符键入作为壳事件进入编辑模型。
                    let chars = ffi::event_key_chars(event).unwrap_or_default();
                    if chars.chars().count() == 1 && chars != " " {
                        self.pending_shell
                            .push_back(ShellEvent::TextInput { id, text: chars });
                    }
                    None
                }
            }
            NSEventType::KeyUp => map_key(event).map(|key| NativeEvent::KeyReleased {
                id,
                key,
                shift: ffi::event_shift(event),
            }),
            _ => None,
        };
        if let Some(native) = native {
            self.pending_native.push(native);
        }
    }

    /// 检测窗口可见性/尺寸变化,生成 CloseRequested / Resized。
    fn detect_window_changes(&mut self) {
        for (raw, window) in &mut self.windows {
            if !window.open {
                continue;
            }
            let id = WindowId(*raw);
            if !ffi::window_visible(&window.window) {
                window.open = false;
                self.pending_shell
                    .push_back(ShellEvent::CloseRequested { id });
                continue;
            }
            let frame = window.window.frame();
            let content = window.window.contentRectForFrameRect(frame);
            let width = content.size.width as f32;
            let height = content.size.height as f32;
            if (width - window.width).abs() > 0.5 || (height - window.height).abs() > 0.5 {
                window.width = width;
                window.height = height;
                self.pending_shell.push_back(ShellEvent::Resized {
                    id,
                    width: width as u32,
                    height: height as u32,
                    scale_factor: window.scale,
                });
            }
        }
    }

    /// 把一帧提交到当前活动窗口(内部 `present` 的实体)。
    fn blit(&mut self, id: WindowId, frame: &PixelBuffer) -> Result<(), FormaError> {
        let window = self
            .windows
            .get_mut(&id.0)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            })?;
        let png = encode_png(frame)?;
        ffi::show_png(&window.view, &window.window, &png)
    }
}

impl Surface for MacSurface {
    fn open(&mut self, spec: &WindowSpec) -> Result<WindowId, FormaError> {
        let (window, container, view) =
            ffi::make_window(self.mtm, &spec.title, spec.width as f32, spec.height as f32)?;
        let id = self.next_id;
        self.next_id += 1;
        self.windows.insert(
            id,
            MacWindow {
                window,
                container,
                view,
                effect: None,
                width: spec.width as f32,
                height: spec.height as f32,
                scale: spec.scale_factor,
                open: true,
            },
        );
        let window_id = WindowId(id);
        self.active = Some(window_id);
        self.pending_shell
            .push_back(ShellEvent::Opened { id: window_id });
        Ok(window_id)
    }

    fn poll(&mut self) -> Vec<ShellEvent> {
        self.pump_os();
        self.pending_shell.drain(..).collect()
    }

    fn close(&mut self, id: WindowId) -> Result<(), FormaError> {
        if let Some(window) = self.windows.get_mut(&id.0) {
            if window.open {
                ffi::window_close(&window.window);
                window.open = false;
            }
            self.pending_shell
                .push_back(ShellEvent::CloseRequested { id });
        }
        Ok(())
    }

    fn set_title(&mut self, id: WindowId, title: &str) -> Result<(), FormaError> {
        let window = self
            .windows
            .get(&id.0)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            })?;
        ffi::window_set_title(&window.window, title);
        Ok(())
    }

    fn request_redraw(&mut self, id: WindowId) -> Result<(), FormaError> {
        self.pending_shell
            .push_back(ShellEvent::RedrawRequested { id });
        Ok(())
    }

    fn size(&self, id: WindowId) -> Option<Size<f32>> {
        self.windows.get(&id.0).map(|w| Size {
            width: w.width,
            height: w.height,
        })
    }

    fn scale_factor(&self, id: WindowId) -> Option<f32> {
        self.windows.get(&id.0).map(|w| w.scale)
    }

    fn is_open(&self, id: WindowId) -> bool {
        self.windows.get(&id.0).is_some_and(|w| w.open)
    }
}

impl PresentTarget for MacSurface {
    fn size(&self) -> (u16, u16) {
        self.active
            .and_then(|id| self.windows.get(&id.0))
            .map_or((0, 0), |w| (w.width as u16, w.height as u16))
    }

    fn present(&mut self, frame: &PixelBuffer) -> Result<(), FormaError> {
        let id = self.active.ok_or_else(|| FormaError::InvalidOperation {
            reason: "无活动窗口".to_owned(),
        })?;
        self.blit(id, frame)
    }

    /// NSImageView 只能整图替换,无法按子矩形贴图;空脏区(规划器判定无需上屏)直接跳过,
    /// 非空时退回整帧 blit——语义正确,平台侧无增量拷贝收益。
    fn present_damaged(
        &mut self,
        frame: &PixelBuffer,
        damage: &[forma_kernel::Rect],
    ) -> Result<(), FormaError> {
        if damage.is_empty() {
            return Ok(());
        }
        self.present(frame)
    }
}

/// NSEvent → 内核键位。
fn map_key(event: &objc2_app_kit::NSEvent) -> Option<NativeKey> {
    match ffi::event_key_chars(event).as_deref() {
        Some("\t") => return Some(NativeKey::Tab),
        Some("\r") | Some("\n") => return Some(NativeKey::Enter),
        Some(" ") => return Some(NativeKey::Space),
        Some("\u{1b}") => return Some(NativeKey::Escape),
        _ => {}
    }
    match ffi::event_key_code(event) {
        123 => Some(NativeKey::ArrowLeft),
        124 => Some(NativeKey::ArrowRight),
        125 => Some(NativeKey::ArrowDown),
        126 => Some(NativeKey::ArrowUp),
        36 => Some(NativeKey::Enter),
        48 => Some(NativeKey::Tab),
        49 => Some(NativeKey::Space),
        53 => Some(NativeKey::Escape),
        _ => None,
    }
}

/// 轮询间隔(秒):无事件时的等待上限。
pub const POLL_INTERVAL: Duration = Duration::from_millis(2);

/// 内核左上原点 `Rect` → AppKit 左下原点 `NSRect`(y 翻转,模块头部坐标约定)。
fn appkit_rect(region: Rect, window_height: f32) -> objc2_foundation::NSRect {
    objc2_foundation::NSRect {
        origin: objc2_foundation::NSPoint {
            x: region.x as f64,
            y: (window_height - region.y - region.height) as f64,
        },
        size: objc2_foundation::NSSize {
            width: region.width as f64,
            height: region.height as f64,
        },
    }
}
