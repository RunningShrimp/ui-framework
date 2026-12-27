//! Linux 原生绑定(全部 `unsafe` 集中于此;ADR-008/018 受控破例)。
//!
//! 分支:
//! - `gtk` / `gtk-ffi`:GTK4 / GDK4 / GLib(已移除 GTK3 废弃符号 `gtk_main` / `gtk_main_quit`,
//!   改用 GTK4 `GApplication`、`g_main_context_iteration`、`GdkMemoryTexture` 与 `GtkPicture`);
//! - `fbdev`:嵌入式 Linux `/dev/fb0` + `evdev` 纯 POSIX libc 绑定(零 X11/Wayland/GTK4)。
#![allow(unsafe_code)]
#![allow(dead_code)]

#[cfg(any(feature = "gtk", feature = "gtk-ffi"))]
mod gtk_ffi {
    use std::cell::{Cell, RefCell};
    use std::ffi::{CString, c_char, c_double, c_int, c_uint, c_ulong, c_void};
    use std::ptr;

    use forma_kernel::FormaError;

    use crate::OpaqueWindowHandle;
    use crate::linux::keymap::RawLinuxEvent;

    /// GTK 部件句柄(不透明)。
    pub type GtkWidget = c_void;
    /// GTK 窗口句柄(不透明)。
    pub type GtkWindow = c_void;
    /// GTK4 图片显示部件句柄(不透明)。
    pub type GtkPicture = c_void;
    /// GDK4 纹理句柄(不透明)。
    pub type GdkTexture = c_void;
    /// GDK4 可绘制对象句柄(不透明)。
    pub type GdkPaintable = c_void;
    /// GLib 字节容器句柄(不透明)。
    pub type GBytes = c_void;
    /// GLib 主上下文句柄(不透明)。
    pub type GMainContext = c_void;
    /// GApplication 句柄(不透明)。
    pub type GApplication = c_void;

    /// `GDK_MEMORY_R8G8B8A8`(RGBA8 未预乘,与 FormaUI `PixelBuffer` 一致;2 为预乘)。
    pub const GDK_MEMORY_R8G8B8A8: c_int = 5;
    /// `GDK_SHIFT_MASK`。
    const GDK_SHIFT_MASK: c_uint = 1 << 0;
    /// `GTK_EVENT_CONTROLLER_SCROLL_BOTH_AXES`。
    const GTK_EVENT_CONTROLLER_SCROLL_BOTH_AXES: c_int = 3;

    struct GtkEventState {
        events: RefCell<Vec<RawLinuxEvent>>,
        destroyed: Cell<bool>,
    }

    /// GTK4 顶层窗口与内部 `GtkPicture` 的安全封装(不向外部暴露裸指针)。
    ///
    /// 对 `widget`、`picture` 与各事件控制器均持有独立 GObject 引用,并监听 `"destroy"` 信号
    /// 防止外部关闭窗口造成 UAF;`Drop` 先销毁/断开信号,再释放控制器与 GObject 引用,最后回收
    /// 堆分配回调状态。
    #[derive(Debug)]
    pub(crate) struct GtkWindowHandles {
        widget: *mut GtkWidget,
        picture: *mut GtkWidget,
        controllers: Vec<*mut c_void>,
        state: *mut GtkEventState,
        signals: Vec<(*mut c_void, c_ulong)>,
        destroyed: bool,
    }

    fn push_event(user_data: *mut c_void, ev: RawLinuxEvent) {
        if user_data.is_null() {
            return;
        }
        // SAFETY: user_data 由 Box::into_raw(GtkEventState) 创建,在 disconnect_signals 前始终有效。
        let state = unsafe { &*(user_data.cast::<GtkEventState>()) };
        if state.destroyed.get() {
            return;
        }
        if let Ok(mut guard) = state.events.try_borrow_mut() {
            guard.push(ev);
        }
    }

    unsafe extern "C" fn on_destroy(_widget: *mut c_void, user_data: *mut c_void) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if user_data.is_null() {
                return;
            }
            // SAFETY: user_data 由 Box::into_raw(GtkEventState) 创建,在 disconnect_signals 前始终有效。
            let state = unsafe { &*(user_data.cast::<GtkEventState>()) };
            state.destroyed.set(true);
        }));
    }

    unsafe extern "C" fn on_key_pressed(
        _controller: *mut c_void,
        keyval: c_uint,
        _keycode: c_uint,
        state: c_uint,
        user_data: *mut c_void,
    ) -> c_int {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            push_event(
                user_data,
                RawLinuxEvent::KeyPressed {
                    keyval,
                    shift: (state & GDK_SHIFT_MASK) != 0,
                },
            );
            0
        }))
        .unwrap_or(0)
    }

    unsafe extern "C" fn on_click_pressed(
        _gesture: *mut c_void,
        _n_press: c_int,
        x: c_double,
        y: c_double,
        user_data: *mut c_void,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            push_event(user_data, RawLinuxEvent::PointerPressed { x, y });
        }));
    }

    unsafe extern "C" fn on_click_released(
        _gesture: *mut c_void,
        _n_press: c_int,
        x: c_double,
        y: c_double,
        user_data: *mut c_void,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            push_event(user_data, RawLinuxEvent::PointerReleased { x, y });
        }));
    }

    unsafe extern "C" fn on_motion(
        _controller: *mut c_void,
        x: c_double,
        y: c_double,
        user_data: *mut c_void,
    ) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            push_event(user_data, RawLinuxEvent::PointerMoved { x, y });
        }));
    }

    unsafe extern "C" fn on_scroll(
        _controller: *mut c_void,
        dx: c_double,
        dy: c_double,
        user_data: *mut c_void,
    ) -> c_int {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            push_event(user_data, RawLinuxEvent::Scroll { dx, dy });
            0
        }))
        .unwrap_or(0)
    }

    fn connect_signal(
        instance: *mut c_void,
        name: &str,
        handler: *const c_void,
        user_data: *mut c_void,
    ) -> Option<(*mut c_void, c_ulong)> {
        let c_name = CString::new(name).ok()?;
        // SAFETY: instance 与 handler 签名由调用方保证匹配 GTK4 信号定义;
        // 返回 handler_id 在 disconnect_signals 中统一断开。
        let id = unsafe {
            g_signal_connect_data(
                instance,
                c_name.as_ptr(),
                handler,
                user_data,
                ptr::null(),
                0,
            )
        };
        if id > 0 { Some((instance, id)) } else { None }
    }

    impl GtkWindowHandles {
        /// 打开或挂接 GTK4 窗口、挂载 `GtkPicture` 并接入键鼠/移动/滚轮控制器。
        pub(crate) fn open(
            existing: Option<OpaqueWindowHandle>,
            title: &str,
            width: u32,
            height: u32,
        ) -> Result<Self, FormaError> {
            let widget = match existing {
                Some(handle) => handle.addr() as *mut GtkWidget,
                // SAFETY: gtk_init 已调用,gtk_window_new 创建顶层 GTK4 窗口。
                None => unsafe { gtk_window_new() },
            };
            if widget.is_null() {
                return Err(FormaError::InvalidOperation {
                    reason: "gtk_window_new 返回空指针".to_owned(),
                });
            }
            let picture = unsafe { gtk_picture_new() };
            if picture.is_null() {
                if existing.is_none() {
                    // SAFETY: 本函数刚创建且尚未移交所有权的顶层窗口,避免失败路径泄漏。
                    unsafe { gtk_window_destroy(widget) };
                }
                return Err(FormaError::InvalidOperation {
                    reason: "gtk_picture_new 返回空指针".to_owned(),
                });
            }
            // SAFETY: widget 与 picture 均非空,各自持有独立 GObject 引用防止窗口关闭后 UAF。
            unsafe {
                let _ = g_object_ref(widget);
                let _ = g_object_ref(picture);
            }
            let state = Box::into_raw(Box::new(GtkEventState {
                events: RefCell::new(Vec::<RawLinuxEvent>::new()),
                destroyed: Cell::new(false),
            }));
            let user_data = state.cast::<c_void>();
            let mut controllers = Vec::new();
            let mut signals = Vec::new();

            // SAFETY: 控制器由 gtk_widget_add_controller 接管;同时额外 ref 一份存入
            // controllers,确保外部关窗后仍可在 disconnect_signals 中安全查询/断开信号。
            unsafe {
                if let Some(pair) =
                    connect_signal(widget, "destroy", on_destroy as *const c_void, user_data)
                {
                    signals.push(pair);
                }
                let key_ctrl = gtk_event_controller_key_new();
                if !key_ctrl.is_null() {
                    let _ = g_object_ref(key_ctrl);
                    controllers.push(key_ctrl);
                    if let Some(pair) = connect_signal(
                        key_ctrl,
                        "key-pressed",
                        on_key_pressed as *const c_void,
                        user_data,
                    ) {
                        signals.push(pair);
                    }
                    gtk_widget_add_controller(widget, key_ctrl);
                }
                let click = gtk_gesture_click_new();
                if !click.is_null() {
                    let _ = g_object_ref(click);
                    controllers.push(click);
                    if let Some(pair) = connect_signal(
                        click,
                        "pressed",
                        on_click_pressed as *const c_void,
                        user_data,
                    ) {
                        signals.push(pair);
                    }
                    if let Some(pair) = connect_signal(
                        click,
                        "released",
                        on_click_released as *const c_void,
                        user_data,
                    ) {
                        signals.push(pair);
                    }
                    gtk_widget_add_controller(picture, click);
                }
                let motion = gtk_event_controller_motion_new();
                if !motion.is_null() {
                    let _ = g_object_ref(motion);
                    controllers.push(motion);
                    if let Some(pair) =
                        connect_signal(motion, "motion", on_motion as *const c_void, user_data)
                    {
                        signals.push(pair);
                    }
                    gtk_widget_add_controller(picture, motion);
                }
                let scroll = gtk_event_controller_scroll_new(GTK_EVENT_CONTROLLER_SCROLL_BOTH_AXES);
                if !scroll.is_null() {
                    let _ = g_object_ref(scroll);
                    controllers.push(scroll);
                    if let Some(pair) =
                        connect_signal(scroll, "scroll", on_scroll as *const c_void, user_data)
                    {
                        signals.push(pair);
                    }
                    gtk_widget_add_controller(picture, scroll);
                }
            }

            if let Ok(c_title) = CString::new(title) {
                unsafe { gtk_window_set_title(widget, c_title.as_ptr()) };
            }
            unsafe {
                gtk_window_set_default_size(widget, width as i32, height as i32);
                gtk_window_set_child(widget, picture);
                gtk_window_present(widget);
            }
            Ok(Self {
                widget,
                picture,
                controllers,
                state,
                signals,
                destroyed: false,
            })
        }

        fn is_destroyed(&self) -> bool {
            if self.destroyed || self.state.is_null() {
                return true;
            }
            // SAFETY: self 持有 state 直至 Drop。
            unsafe { (*self.state).destroyed.get() }
        }

        /// 排空本轮 GLib 迭代采集的原始输入事件。
        pub(crate) fn drain_events(&self) -> Vec<RawLinuxEvent> {
            if self.state.is_null() {
                return Vec::new();
            }
            // SAFETY: self 持有 state 直至 Drop。
            let state = unsafe { &*self.state };
            if let Ok(mut guard) = state.events.try_borrow_mut() {
                std::mem::take(&mut *guard)
            } else {
                Vec::new()
            }
        }

        fn disconnect_signals(&mut self) {
            for (obj, handler_id) in self.signals.drain(..) {
                if !obj.is_null() && handler_id > 0 {
                    // SAFETY: widget、picture 与 controllers 均持有独立 GObject 引用,
                    // 仅在信号仍连接时断开以避免 dispose 后触发 GLib 告警。
                    unsafe {
                        if g_signal_handler_is_connected(obj, handler_id) != 0 {
                            g_signal_handler_disconnect(obj, handler_id);
                        }
                    }
                }
            }
        }

        /// 窗口是否可见。
        pub(crate) fn is_visible(&self) -> bool {
            if self.is_destroyed() || self.widget.is_null() {
                return false;
            }
            unsafe { gtk_widget_get_visible(self.widget) != 0 }
        }

        /// 查询窗口当前像素尺寸。
        pub(crate) fn size(&self) -> (i32, i32) {
            if self.is_destroyed() || self.widget.is_null() {
                return (0, 0);
            }
            unsafe {
                (
                    gtk_widget_get_width(self.widget),
                    gtk_widget_get_height(self.widget),
                )
            }
        }

        /// 更新窗口标题。
        pub(crate) fn set_title(&self, title: &str) {
            if self.is_destroyed() || self.widget.is_null() {
                return;
            }
            if let Ok(c_title) = CString::new(title) {
                unsafe { gtk_window_set_title(self.widget, c_title.as_ptr()) };
            }
        }

        /// 断开所有输入信号回调并销毁窗口。
        pub(crate) fn destroy(&mut self) {
            self.disconnect_signals();
            let already_destroyed = self.is_destroyed();
            self.destroyed = true;
            if !self.state.is_null() {
                // SAFETY: self 持有 state 直至 Drop。
                unsafe { (*self.state).destroyed.set(true) };
            }
            if !already_destroyed && !self.widget.is_null() {
                unsafe { gtk_window_destroy(self.widget) };
            }
        }

        /// 上传 RGBA8 像素缓冲到 `GtkPicture`。
        pub(crate) fn present_rgba(
            &self,
            rgba: &[u8],
            width: u32,
            height: u32,
            stride: usize,
            expected: usize,
        ) -> Result<(), FormaError> {
            if self.is_destroyed() || self.picture.is_null() {
                return Err(FormaError::InvalidOperation {
                    reason: "GTK 窗口已销毁".to_owned(),
                });
            }
            // SAFETY: g_bytes_new 拷贝像素数据; gdk_memory_texture_new 持有 texture 引用,
            // gtk_picture_set_paintable 增加自身引用后释放局部 texture 与 bytes 引用。
            unsafe {
                let bytes = g_bytes_new(rgba.as_ptr().cast(), expected);
                if bytes.is_null() {
                    return Err(FormaError::InvalidOperation {
                        reason: "g_bytes_new 失败".to_owned(),
                    });
                }
                let texture = gdk_memory_texture_new(
                    width as i32,
                    height as i32,
                    GDK_MEMORY_R8G8B8A8,
                    bytes,
                    stride,
                );
                g_bytes_unref(bytes);
                if texture.is_null() {
                    return Err(FormaError::InvalidOperation {
                        reason: "gdk_memory_texture_new 失败".to_owned(),
                    });
                }
                gtk_picture_set_paintable(self.picture, texture);
                g_object_unref(texture);
            }
            Ok(())
        }
    }

    /// 幂等初始化 GTK4。
    pub(crate) fn init_gtk() {
        // SAFETY: gtk_init 为无参幂等初始化。
        unsafe { gtk_init() };
    }

    /// 非阻塞排空默认 GLib 主上下文。
    pub(crate) fn drain_main_context() {
        // SAFETY: context 传 null 表示默认主上下文,may_block = 0 非阻塞。
        unsafe { while g_main_context_iteration(ptr::null_mut(), 0) != 0 {} }
    }

    /// 从裸 `GtkWidget*` 构造安全不透明句柄(空指针返回 `None`)。
    ///
    /// # Safety
    /// 调用方须保证非空指针指向有效的 `GtkWidget` 实例且在挂接期间存活。
    #[must_use]
    pub unsafe fn window_handle_from_raw(ptr: *mut GtkWidget) -> Option<OpaqueWindowHandle> {
        OpaqueWindowHandle::from_raw_addr(ptr as usize)
    }

    #[cfg_attr(feature = "gtk", link(name = "gtk-4"))]
    unsafe extern "C" {
        /// 初始化 GTK4(无参)。
        pub fn gtk_init();

        /// 创建顶层 `GtkWindow`。
        pub fn gtk_window_new() -> *mut GtkWidget;

        /// 设置窗口标题。
        pub fn gtk_window_set_title(window: *mut GtkWindow, title: *const c_char);

        /// 设置窗口默认尺寸。
        pub fn gtk_window_set_default_size(window: *mut GtkWindow, width: c_int, height: c_int);

        /// 设置窗口子部件。
        pub fn gtk_window_set_child(window: *mut GtkWindow, child: *mut GtkWidget);

        /// 请求显示并置顶窗口(GTK4 替代 `gtk_widget_show_all`)。
        pub fn gtk_window_present(window: *mut GtkWindow);

        /// 销毁窗口。
        pub fn gtk_window_destroy(window: *mut GtkWindow);

        /// 创建 `GtkPicture` 部件用于显示 `GdkPaintable`。
        pub fn gtk_picture_new() -> *mut GtkWidget;

        /// 设置 `GtkPicture` 显示内容(`GdkTexture` 实现 `GdkPaintable`)。
        pub fn gtk_picture_set_paintable(picture: *mut GtkPicture, paintable: *mut GdkPaintable);

        /// 查询 `GtkWidget` 当前宽度。
        pub fn gtk_widget_get_width(widget: *mut GtkWidget) -> c_int;

        /// 查询 `GtkWidget` 当前高度。
        pub fn gtk_widget_get_height(widget: *mut GtkWidget) -> c_int;

        /// 查询窗口是否仍可见。
        pub fn gtk_widget_get_visible(widget: *mut GtkWidget) -> c_int;

        /// 创建 `GdkMemoryTexture`(RGBA8 像素上传)。
        pub fn gdk_memory_texture_new(
            width: c_int,
            height: c_int,
            format: c_int,
            bytes: *mut GBytes,
            stride: usize,
        ) -> *mut GdkTexture;

        /// 创建键盘事件控制器。
        pub fn gtk_event_controller_key_new() -> *mut c_void;

        /// 创建指针点击手势控制器。
        pub fn gtk_gesture_click_new() -> *mut c_void;

        /// 创建指针移动事件控制器。
        pub fn gtk_event_controller_motion_new() -> *mut c_void;

        /// 创建滚轮事件控制器。
        pub fn gtk_event_controller_scroll_new(flags: c_int) -> *mut c_void;

        /// 向部件挂载事件控制器(GTK4 接管控制器引用)。
        pub fn gtk_widget_add_controller(widget: *mut GtkWidget, controller: *mut c_void);
    }

    #[cfg_attr(feature = "gtk", link(name = "glib-2.0"))]
    unsafe extern "C" {
        /// 拷贝像素切片创建 `GBytes`。
        pub fn g_bytes_new(data: *const c_void, size: usize) -> *mut GBytes;

        /// 释放 `GBytes` 引用。
        pub fn g_bytes_unref(bytes: *mut GBytes);

        /// 推进一次 GLib 默认主上下文迭代(非阻塞时 `may_block = 0`)。
        pub fn g_main_context_iteration(context: *mut GMainContext, may_block: c_int) -> c_int;
    }

    #[cfg_attr(feature = "gtk", link(name = "gobject-2.0"))]
    unsafe extern "C" {
        /// 增加 GObject 引用计数。
        pub fn g_object_ref(object: *mut c_void) -> *mut c_void;

        /// 释放 GObject 引用。
        pub fn g_object_unref(object: *mut c_void);

        /// 连接 GObject 信号回调。
        pub fn g_signal_connect_data(
            instance: *mut c_void,
            detailed_signal: *const c_char,
            c_handler: *const c_void,
            data: *mut c_void,
            destroy_data: *const c_void,
            connect_flags: c_int,
        ) -> c_ulong;

        /// 检查 GObject 信号处理器是否仍处于连接状态。
        pub fn g_signal_handler_is_connected(instance: *mut c_void, handler_id: c_ulong) -> c_int;

        /// 断开 GObject 信号回调。
        pub fn g_signal_handler_disconnect(instance: *mut c_void, handler_id: c_ulong);
    }

    impl Drop for GtkWindowHandles {
        fn drop(&mut self) {
            self.destroy();
            for ctrl in self.controllers.drain(..) {
                if !ctrl.is_null() {
                    // SAFETY: open 时对每个控制器调用了 g_object_ref 持有独立引用。
                    unsafe { g_object_unref(ctrl) };
                }
            }
            if !self.picture.is_null() {
                // SAFETY: open 时通过 g_object_ref 持有独立引用。
                unsafe { g_object_unref(self.picture) };
                self.picture = ptr::null_mut();
            }
            if !self.widget.is_null() {
                // SAFETY: open 时通过 g_object_ref 持有独立引用。
                unsafe { g_object_unref(self.widget) };
                self.widget = ptr::null_mut();
            }
            if !self.state.is_null() {
                // SAFETY: 所有信号回调已断开,安全回收 Box 分配的回调状态。
                unsafe { drop(Box::from_raw(self.state)) };
                self.state = ptr::null_mut();
            }
        }
    }

    #[cfg_attr(feature = "gtk", link(name = "gio-2.0"))]
    unsafe extern "C" {
        /// 创建 `GApplication`。
        pub fn g_application_new(application_id: *const c_char, flags: c_int) -> *mut GApplication;
    }
}

#[cfg(any(feature = "gtk", feature = "gtk-ffi"))]
pub use gtk_ffi::*;

#[cfg(feature = "fbdev")]
mod fbdev_ffi {
    use std::ffi::{CString, c_char, c_int, c_long, c_void};
    use std::mem::size_of;
    use std::ptr;

    use forma_kernel::FormaError;

    /// Linux `ioctl` 请求参数类型(glibc 为 `c_ulong`,musl 为 `c_int`)。
    #[cfg(target_env = "musl")]
    pub type IoctlRequest = c_int;
    /// Linux `ioctl` 请求参数类型(glibc 为 `c_ulong`,musl 为 `c_int`)。
    #[cfg(not(target_env = "musl"))]
    pub type IoctlRequest = std::ffi::c_ulong;

    /// `<linux/fb.h>`:获取可变屏幕参数。
    pub const FBIOGET_VSCREENINFO: IoctlRequest = 0x4600;
    /// `<linux/fb.h>`:获取固定屏幕参数。
    pub const FBIOGET_FSCREENINFO: IoctlRequest = 0x4602;

    /// POSIX `O_RDONLY`。
    pub const O_RDONLY: c_int = 0;
    /// POSIX `O_RDWR`。
    pub const O_RDWR: c_int = 2;
    /// Linux `O_NONBLOCK`(常规架构 x86/x86_64/arm/aarch64/riscv)。
    pub const O_NONBLOCK: c_int = 0x800;

    /// POSIX `PROT_READ`。
    pub const PROT_READ: c_int = 1;
    /// POSIX `PROT_WRITE`。
    pub const PROT_WRITE: c_int = 2;
    /// POSIX `MAP_SHARED`。
    pub const MAP_SHARED: c_int = 1;
    /// POSIX `MAP_FAILED` 哨兵地址(以 `usize` 暴露,避免公有裸指针)。
    pub const MAP_FAILED: usize = usize::MAX;

    /// Linux `EINTR`。
    const EINTR: c_int = 4;
    /// Linux `EAGAIN` / `EWOULDBLOCK`。
    const EAGAIN: c_int = 11;

    /// `<linux/fb.h>` `struct fb_bitfield`。
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct FbBitfield {
        /// 位段起始偏移(bit)。
        pub offset: u32,
        /// 位段长度(bit)。
        pub length: u32,
        /// 非 0 表示最高有效位在右侧。
        pub msb_right: u32,
    }

    /// `<linux/fb.h>` `struct fb_var_screeninfo`(ABI 大小恒 160 字节)。
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct FbVarScreeninfo {
        /// 可见水平分辨率(px)。
        pub xres: u32,
        /// 可见垂直分辨率(px)。
        pub yres: u32,
        /// 虚拟水平分辨率(px)。
        pub xres_virtual: u32,
        /// 虚拟垂直分辨率(px)。
        pub yres_virtual: u32,
        /// 可见区域相对虚拟区域的 X 偏移。
        pub xoffset: u32,
        /// 可见区域相对虚拟区域的 Y 偏移。
        pub yoffset: u32,
        /// 每像素位数。
        pub bits_per_pixel: u32,
        /// 0=彩色,1=灰度,>1=FOURCC。
        pub grayscale: u32,
        /// 红色分量位段。
        pub red: FbBitfield,
        /// 绿色分量位段。
        pub green: FbBitfield,
        /// 蓝色分量位段。
        pub blue: FbBitfield,
        /// 透明分量位段。
        pub transp: FbBitfield,
        /// 非标准像素格式标志。
        pub nonstd: u32,
        /// 激活模式(`FB_ACTIVATE_*`)。
        pub activate: u32,
        /// 物理高度(mm)。
        pub height: u32,
        /// 物理宽度(mm)。
        pub width: u32,
        /// 已废弃硬件加速标志。
        pub accel_flags: u32,
        /// 像素时钟(ps)。
        pub pixclock: u32,
        /// 行前肩。
        pub left_margin: u32,
        /// 行后肩。
        pub right_margin: u32,
        /// 帧前肩。
        pub upper_margin: u32,
        /// 帧后肩。
        pub lower_margin: u32,
        /// 行同步长度。
        pub hsync_len: u32,
        /// 帧同步长度。
        pub vsync_len: u32,
        /// 同步极性(`FB_SYNC_*`)。
        pub sync: u32,
        /// 扫描模式(`FB_VMODE_*`)。
        pub vmode: u32,
        /// 逆时针旋转角度。
        pub rotate: u32,
        /// 色彩空间。
        pub colorspace: u32,
        /// 保留字段。
        pub reserved: [u32; 4],
    }

    /// `<linux/fb.h>` `struct fb_fix_screeninfo`(64 位 LP64 下 80 字节)。
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct FbFixScreeninfo {
        /// 设备标识字符串。
        pub id: [u8; 16],
        /// 显存物理起始地址。
        pub smem_start: usize,
        /// 显存字节长度。
        pub smem_len: u32,
        /// framebuffer 类型(`FB_TYPE_*`)。
        pub fb_type: u32,
        /// 交错辅助字段。
        pub type_aux: u32,
        /// 视觉模式(`FB_VISUAL_*`)。
        pub visual: u32,
        /// 水平平移步长。
        pub xpanstep: u16,
        /// 垂直平移步长。
        pub ypanstep: u16,
        /// 垂直回卷步长。
        pub ywrapstep: u16,
        /// 单行字节跨度(stride)。
        pub line_length: u32,
        /// MMIO 物理起始地址。
        pub mmio_start: usize,
        /// MMIO 字节长度。
        pub mmio_len: u32,
        /// 芯片加速标识。
        pub accel: u32,
        /// 硬件能力标志(`FB_CAP_*`)。
        pub capabilities: u16,
        /// 保留字段。
        pub reserved: [u16; 2],
    }

    /// `<sys/time.h>` `struct timeval`(与 Linux `input_event.time` 对齐)。
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct LinuxTimeval {
        /// 秒。
        pub tv_sec: isize,
        /// 微秒。
        pub tv_usec: isize,
    }

    /// `<linux/input.h>` `struct input_event`。
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct LinuxInputEvent {
        /// 事件时间戳。
        pub time: LinuxTimeval,
        /// 事件类型(`EV_*`)。
        pub ev_type: u16,
        /// 事件代码(`KEY_*`/`ABS_*`/`REL_*`)。
        pub code: u16,
        /// 事件值。
        pub value: i32,
    }

    unsafe extern "C" {
        fn open(pathname: *const c_char, flags: c_int, ...) -> c_int;
        fn close(fd: c_int) -> c_int;
        fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
        fn ioctl(fd: c_int, request: IoctlRequest, ...) -> c_int;
        fn mmap(
            addr: *mut c_void,
            length: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: c_long,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, length: usize) -> c_int;
        fn __errno_location() -> *mut c_int;
    }

    /// `/dev/fb*` 的 RAII 安全封装(无公有裸指针,`Drop` 自动 `munmap` + `close`)。
    #[derive(Debug)]
    pub struct FbdevDevice {
        fd: c_int,
        map_ptr: *mut u8,
        map_len: usize,
        var: FbVarScreeninfo,
        fix: FbFixScreeninfo,
    }

    impl FbdevDevice {
        /// 打开并 `mmap` 指定 framebuffer 设备节点(如 `"/dev/fb0"`)。
        ///
        /// # Errors
        /// 路径含 NUL、设备打开失败、`ioctl` 查询失败或 `mmap` 失败时返回
        /// [`FormaError::InvalidOperation`]。
        pub fn open(path: &str) -> Result<Self, FormaError> {
            let c_path = CString::new(path).map_err(|_| FormaError::InvalidOperation {
                reason: "fbdev 路径含非法 NUL 字节".to_owned(),
            })?;
            // SAFETY: c_path 为有效以 NUL 结尾的 C 字符串。
            let fd = unsafe { open(c_path.as_ptr(), O_RDWR) };
            if fd < 0 {
                return Err(FormaError::InvalidOperation {
                    reason: format!("打开 fbdev 设备 {path} 失败"),
                });
            }
            let mut var = FbVarScreeninfo::default();
            let mut fix = FbFixScreeninfo::default();
            // SAFETY: fd 有效,var/fix 为匹配 Linux ABI 的 repr(C) 缓冲区。
            let var_rc = unsafe { ioctl(fd, FBIOGET_VSCREENINFO, &mut var) };
            let fix_rc = unsafe { ioctl(fd, FBIOGET_FSCREENINFO, &mut fix) };
            if var_rc < 0 || fix_rc < 0 {
                // SAFETY: fd 刚打开且尚未移交。
                unsafe {
                    let _ = close(fd);
                }
                return Err(FormaError::InvalidOperation {
                    reason: format!("读取 fbdev {path} 屏幕参数失败"),
                });
            }
            let map_len = fix.smem_len as usize;
            if map_len == 0 {
                // SAFETY: fd 有效。
                unsafe {
                    let _ = close(fd);
                }
                return Err(FormaError::InvalidOperation {
                    reason: format!("fbdev {path} 显存长度为 0"),
                });
            }
            // SAFETY: fd 有效,map_len > 0,offset 为 0,共享可读写映射。
            let mapped = unsafe {
                mmap(
                    ptr::null_mut(),
                    map_len,
                    PROT_READ | PROT_WRITE,
                    MAP_SHARED,
                    fd,
                    0,
                )
            };
            if mapped.is_null() || mapped as usize == MAP_FAILED {
                // SAFETY: fd 有效。
                unsafe {
                    let _ = close(fd);
                }
                return Err(FormaError::InvalidOperation {
                    reason: format!("mmap fbdev {path} 失败"),
                });
            }
            Ok(Self {
                fd,
                map_ptr: mapped.cast::<u8>(),
                map_len,
                var,
                fix,
            })
        }

        /// 返回可变屏幕参数快照。
        #[must_use]
        pub fn var_info(&self) -> FbVarScreeninfo {
            self.var
        }

        /// 返回固定屏幕参数快照。
        #[must_use]
        pub fn fix_info(&self) -> FbFixScreeninfo {
            self.fix
        }

        /// 借用显存映射的可变字节切片。
        #[must_use]
        pub fn as_mut_slice(&mut self) -> &mut [u8] {
            // SAFETY: map_ptr 在 open 时由 mmap 成功返回且生命周期绑定 self,
            // 仅通过 &mut self 暴露独占可变引用,Drop 前不 munmap。
            unsafe { std::slice::from_raw_parts_mut(self.map_ptr, self.map_len) }
        }
    }

    impl Drop for FbdevDevice {
        fn drop(&mut self) {
            // SAFETY: map_ptr 与 fd 均由 FbdevDevice::open 独占拥有且仅释放一次。
            unsafe {
                let _ = munmap(self.map_ptr.cast::<c_void>(), self.map_len);
                let _ = close(self.fd);
            }
        }
    }

    /// `/dev/input/event*` 的非阻塞 RAII 安全封装(`Drop` 自动 `close`)。
    #[derive(Debug)]
    pub struct EvdevDevice {
        fd: c_int,
    }

    impl EvdevDevice {
        /// 以 `O_RDONLY | O_NONBLOCK` 打开指定 evdev 节点。
        ///
        /// # Errors
        /// 路径含 NUL 或设备打开失败时返回 [`FormaError::InvalidOperation`]。
        pub fn open_nonblock(path: &str) -> Result<Self, FormaError> {
            let c_path = CString::new(path).map_err(|_| FormaError::InvalidOperation {
                reason: "evdev 路径含非法 NUL 字节".to_owned(),
            })?;
            // SAFETY: c_path 为有效以 NUL 结尾的 C 字符串。
            let fd = unsafe { open(c_path.as_ptr(), O_RDONLY | O_NONBLOCK) };
            if fd < 0 {
                return Err(FormaError::InvalidOperation {
                    reason: format!("打开 evdev 设备 {path} 失败"),
                });
            }
            Ok(Self { fd })
        }

        /// 非阻塞读取输入事件到 `out`,返回完整事件条数(`EAGAIN`/`EINTR` 返回 `Ok(0)`)。
        ///
        /// # Errors
        /// 缓冲长度溢出或底层 `read` 返回非临时错误时返回 [`FormaError::InvalidOperation`]。
        pub fn read_events(&mut self, out: &mut [LinuxInputEvent]) -> Result<usize, FormaError> {
            if out.is_empty() {
                return Ok(0);
            }
            let event_size = size_of::<LinuxInputEvent>();
            let byte_len =
                out.len()
                    .checked_mul(event_size)
                    .ok_or_else(|| FormaError::InvalidOperation {
                        reason: "evdev 读取缓冲区字节长度溢出".to_owned(),
                    })?;
            // SAFETY: out 为有效可写连续切片,byte_len 严格等于其字节大小。
            let n = unsafe { read(self.fd, out.as_mut_ptr().cast::<c_void>(), byte_len) };
            if n < 0 {
                // SAFETY: __errno_location 在 glibc/musl 上返回当前线程有效 errno 指针。
                let errno = unsafe { *__errno_location() };
                if errno == EAGAIN || errno == EINTR {
                    return Ok(0);
                }
                return Err(FormaError::InvalidOperation {
                    reason: format!("读取 evdev 失败(errno={errno})"),
                });
            }
            Ok((n as usize) / event_size)
        }
    }

    impl Drop for EvdevDevice {
        fn drop(&mut self) {
            // SAFETY: fd 由 EvdevDevice::open_nonblock 独占拥有且仅关闭一次。
            unsafe {
                let _ = close(self.fd);
            }
        }
    }
}

#[cfg(feature = "fbdev")]
pub use fbdev_ffi::*;
