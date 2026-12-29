//! Linux 原生绑定(全部 `unsafe` 集中于此;ADR-008/018 受控破例)。
//!
//! 分支:
//! - `gtk` / `gtk-ffi`:GTK4 / GDK4 / GLib(已移除 GTK3 废弃符号 `gtk_main` / `gtk_main_quit`,
//!   改用 GTK4 `GApplication`、`g_main_context_iteration`、`GdkMemoryTexture` 与 `GtkPicture`);
//! - `fbdev`:嵌入式 Linux `/dev/fb0` + `evdev` 纯 POSIX libc 绑定(零 X11/Wayland/GTK4);
//! - `linux-wayland`:原生 Wayland Unix domain socket (`SCM_RIGHTS`) 与 `memfd_create` SHM 封装(零外依)。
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
    /// Linux `O_CLOEXEC`(常规架构 x86/x86_64/arm/aarch64/riscv)。
    pub const O_CLOEXEC: c_int = 0x80000;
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
            let fd = unsafe { open(c_path.as_ptr(), O_RDWR | O_CLOEXEC) };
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
            if map_len == 0 || map_len > isize::MAX as usize {
                // SAFETY: fd 有效。
                unsafe {
                    let _ = close(fd);
                }
                return Err(FormaError::InvalidOperation {
                    reason: format!("fbdev {path} 显存长度非法({map_len})"),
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
            // SAFETY: map_ptr 在 open 时由 mmap 成功返回且 `0 < map_len <= isize::MAX`,
            // 生命周期绑定 self,仅通过 &mut self 暴露独占可变引用,Drop 前不 munmap。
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
        /// 以 `O_RDONLY | O_NONBLOCK | O_CLOEXEC` 打开指定 evdev 节点并返回原始 POSIX errno。
        pub fn open_nonblock_raw(path: &str) -> Result<Self, i32> {
            let c_path = CString::new(path).map_err(|_| 22)?; // EINVAL
            // SAFETY: c_path 为有效以 NUL 结尾的 C 字符串。
            let fd = unsafe { open(c_path.as_ptr(), O_RDONLY | O_NONBLOCK | O_CLOEXEC) };
            if fd < 0 {
                // SAFETY: __errno_location 在 glibc/musl 上返回当前线程有效 errno 指针。
                let errno = unsafe { *__errno_location() };
                return Err(errno);
            }
            Ok(Self { fd })
        }

        /// 以 `O_RDONLY | O_NONBLOCK` 打开指定 evdev 节点。
        ///
        /// # Errors
        /// 路径含 NUL 或设备打开失败时返回 [`FormaError::InvalidOperation`]。
        pub fn open_nonblock(path: &str) -> Result<Self, FormaError> {
            Self::open_nonblock_raw(path).map_err(|errno| FormaError::InvalidOperation {
                reason: format!("打开 evdev 设备 {path} 失败(errno={errno})"),
            })
        }

        /// 非阻塞读取输入事件到 `out`,返回完整事件条数或原始 POSIX errno。
        ///
        /// `EAGAIN`/`EINTR` 归一为 `Ok(0)`;`ENODEV`/`EIO` 等设备断开错误原样返回 errno。
        pub fn read_events_raw(&mut self, out: &mut [LinuxInputEvent]) -> Result<usize, i32> {
            if out.is_empty() {
                return Ok(0);
            }
            let event_size = size_of::<LinuxInputEvent>();
            let Some(byte_len) = out.len().checked_mul(event_size) else {
                return Err(22); // EINVAL
            };
            // SAFETY: out 为有效可写连续切片,byte_len 严格等于其字节大小。
            let n = unsafe { read(self.fd, out.as_mut_ptr().cast::<c_void>(), byte_len) };
            if n < 0 {
                // SAFETY: __errno_location 在 glibc/musl 上返回当前线程有效 errno 指针。
                let errno = unsafe { *__errno_location() };
                if errno == EAGAIN || errno == EINTR {
                    return Ok(0);
                }
                return Err(errno);
            }
            Ok((n as usize) / event_size)
        }

        /// 非阻塞读取输入事件到 `out`,返回完整事件条数(`EAGAIN`/`EINTR` 返回 `Ok(0)`)。
        ///
        /// # Errors
        /// 缓冲长度溢出或底层 `read` 返回非临时错误时返回 [`FormaError::InvalidOperation`]。
        pub fn read_events(&mut self, out: &mut [LinuxInputEvent]) -> Result<usize, FormaError> {
            self.read_events_raw(out)
                .map_err(|errno| FormaError::InvalidOperation {
                    reason: format!("读取 evdev 失败(errno={errno})"),
                })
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

#[cfg(feature = "fbdev")]
mod drm_ffi {
    use std::ffi::{CString, c_char, c_int, c_long, c_short, c_ulong, c_void};
    use std::mem::size_of;
    use std::ptr;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use forma_kernel::FormaError;

    use super::fbdev_ffi::{IoctlRequest, MAP_FAILED, MAP_SHARED, O_RDWR, PROT_READ, PROT_WRITE};
    use crate::linux::fbdev::{DrmAtomicCommit, DrmDriverError, DrmMode};

    /// Linux `O_CLOEXEC` (verified across standard Linux architectures via `fcntl.h`).
    const O_CLOEXEC: c_int = 0x80000;

    /// Linux POSIX errno constants used for DRM fallback classification.
    const ENOENT: i32 = 2;
    const EINTR: i32 = 4;
    const EIO: i32 = 5;
    const EAGAIN: i32 = 11;
    const EBUSY: i32 = 16;
    const ENODEV: i32 = 19;
    const EINVAL: i32 = 22;
    const ENOSYS: i32 = 38;
    const EOPNOTSUPP: i32 = 95;

    const POLLIN: c_short = 0x0001;
    const POLLERR: c_short = 0x0008;
    const POLLHUP: c_short = 0x0010;
    const POLLNVAL: c_short = 0x0020;

    const DRM_IOCTL_BASE: u32 = b'd' as u32;
    const DRM_CLIENT_CAP_UNIVERSAL_PLANES: u64 = 2;
    const DRM_CLIENT_CAP_ATOMIC: u64 = 3;

    const DRM_MODE_CONNECTED: u32 = 1;
    const DRM_MODE_TYPE_PREFERRED: u32 = 1 << 3;
    const DRM_MODE_OBJECT_PLANE: u32 = 0xeeee_eeee;
    const DRM_MODE_PAGE_FLIP_EVENT: u32 = 0x01;
    const DRM_MODE_ATOMIC_NONBLOCK: u32 = 0x0200;
    const DRM_EVENT_FLIP_COMPLETE: u32 = 0x02;

    const DRM_FORMAT_RGB565: u32 = fourcc(b'R', b'G', b'1', b'6');
    const DRM_FORMAT_XRGB8888: u32 = fourcc(b'X', b'R', b'2', b'4');

    const fn fourcc(a: u8, b: u8, c: u8, d: u8) -> u32 {
        (a as u32) | ((b as u32) << 8) | ((c as u32) << 16) | ((d as u32) << 24)
    }

    const fn ioc(dir: u32, ty: u32, nr: u32, size: usize) -> IoctlRequest {
        ((dir << 30) | ((size as u32) << 16) | (ty << 8) | nr) as IoctlRequest
    }

    const fn iow<T>(nr: u32) -> IoctlRequest {
        ioc(1, DRM_IOCTL_BASE, nr, size_of::<T>())
    }

    const fn iowr<T>(nr: u32) -> IoctlRequest {
        ioc(3, DRM_IOCTL_BASE, nr, size_of::<T>())
    }

    const DRM_IOCTL_SET_CLIENT_CAP: IoctlRequest = iow::<DrmSetClientCap>(0x0D);
    const DRM_IOCTL_MODE_GETRESOURCES: IoctlRequest = iowr::<DrmModeCardRes>(0xA0);
    const DRM_IOCTL_MODE_GETCRTC: IoctlRequest = iowr::<DrmModeCrtc>(0xA1);
    const DRM_IOCTL_MODE_SETCRTC: IoctlRequest = iowr::<DrmModeCrtc>(0xA2);
    const DRM_IOCTL_MODE_GETENCODER: IoctlRequest = iowr::<DrmModeGetEncoder>(0xA6);
    const DRM_IOCTL_MODE_GETCONNECTOR: IoctlRequest = iowr::<DrmModeGetConnector>(0xA7);
    const DRM_IOCTL_MODE_GETPROPERTY: IoctlRequest = iowr::<DrmModeGetProperty>(0xAA);
    const DRM_IOCTL_MODE_RMFB: IoctlRequest = iowr::<u32>(0xAF);
    const DRM_IOCTL_MODE_PAGE_FLIP: IoctlRequest = iowr::<DrmModeCrtcPageFlip>(0xB0);
    const DRM_IOCTL_MODE_CREATE_DUMB: IoctlRequest = iowr::<DrmModeCreateDumb>(0xB2);
    const DRM_IOCTL_MODE_MAP_DUMB: IoctlRequest = iowr::<DrmModeMapDumb>(0xB3);
    const DRM_IOCTL_MODE_DESTROY_DUMB: IoctlRequest = iowr::<DrmModeDestroyDumb>(0xB4);
    const DRM_IOCTL_MODE_GETPLANERESOURCES: IoctlRequest = iowr::<DrmModeGetPlaneRes>(0xB5);
    const DRM_IOCTL_MODE_GETPLANE: IoctlRequest = iowr::<DrmModeGetPlane>(0xB6);
    const DRM_IOCTL_MODE_ADDFB2: IoctlRequest = iowr::<DrmModeFbCmd2>(0xB8);
    const DRM_IOCTL_MODE_OBJ_GETPROPERTIES: IoctlRequest = iowr::<DrmModeObjGetProperties>(0xB9);
    const DRM_IOCTL_MODE_ATOMIC: IoctlRequest = iowr::<DrmModeAtomic>(0xBC);

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmSetClientCap {
        capability: u64,
        value: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeModeInfo {
        clock: u32,
        hdisplay: u16,
        hsync_start: u16,
        hsync_end: u16,
        htotal: u16,
        hskew: u16,
        vdisplay: u16,
        vsync_start: u16,
        vsync_end: u16,
        vtotal: u16,
        vscan: u16,
        vrefresh: u32,
        flags: u32,
        mode_type: u32,
        name: [u8; 32],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeCardRes {
        fb_id_ptr: u64,
        crtc_id_ptr: u64,
        connector_id_ptr: u64,
        encoder_id_ptr: u64,
        count_fbs: u32,
        count_crtcs: u32,
        count_connectors: u32,
        count_encoders: u32,
        min_width: u32,
        max_width: u32,
        min_height: u32,
        max_height: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeCrtc {
        set_connectors_ptr: u64,
        count_connectors: u32,
        crtc_id: u32,
        fb_id: u32,
        x: u32,
        y: u32,
        gamma_size: u32,
        mode_valid: u32,
        mode: DrmModeModeInfo,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeGetEncoder {
        encoder_id: u32,
        encoder_type: u32,
        crtc_id: u32,
        possible_crtcs: u32,
        possible_clones: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeGetConnector {
        encoders_ptr: u64,
        modes_ptr: u64,
        props_ptr: u64,
        prop_values_ptr: u64,
        count_modes: u32,
        count_props: u32,
        count_encoders: u32,
        encoder_id: u32,
        connector_id: u32,
        connector_type: u32,
        connector_type_id: u32,
        connection: u32,
        mm_width: u32,
        mm_height: u32,
        subpixel: u32,
        pad: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeCrtcPageFlip {
        crtc_id: u32,
        fb_id: u32,
        flags: u32,
        reserved: u32,
        user_data: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeCreateDumb {
        height: u32,
        width: u32,
        bpp: u32,
        flags: u32,
        handle: u32,
        pitch: u32,
        size: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeMapDumb {
        handle: u32,
        pad: u32,
        offset: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeDestroyDumb {
        handle: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeGetPlaneRes {
        plane_id_ptr: u64,
        count_planes: u32,
        pad: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeGetPlane {
        plane_id: u32,
        crtc_id: u32,
        fb_id: u32,
        possible_crtcs: u32,
        gamma_size: u32,
        count_format_types: u32,
        format_type_ptr: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeFbCmd2 {
        fb_id: u32,
        width: u32,
        height: u32,
        pixel_format: u32,
        flags: u32,
        handles: [u32; 4],
        pitches: [u32; 4],
        offsets: [u32; 4],
        modifier: [u64; 4],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeObjGetProperties {
        props_ptr: u64,
        prop_values_ptr: u64,
        count_props: u32,
        obj_id: u32,
        obj_type: u32,
        pad: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeGetProperty {
        values_ptr: u64,
        enum_blob_ptr: u64,
        prop_id: u32,
        flags: u32,
        name: [u8; 32],
        count_values: u32,
        count_enum_blobs: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmModeAtomic {
        flags: u32,
        count_objs: u32,
        objs_ptr: u64,
        count_props_ptr: u64,
        props_ptr: u64,
        prop_values_ptr: u64,
        reserved: u64,
        user_data: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmEvent {
        ev_type: u32,
        length: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct DrmEventVblank {
        ev_type: u32,
        length: u32,
        user_data: u64,
        tv_sec: u32,
        tv_usec: u32,
        sequence: u32,
        crtc_id: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct PollFd {
        fd: c_int,
        events: c_short,
        revents: c_short,
    }

    unsafe extern "C" {
        fn open(pathname: *const c_char, flags: c_int, ...) -> c_int;
        fn close(fd: c_int) -> c_int;
        fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
        fn ioctl(fd: c_int, request: IoctlRequest, ...) -> c_int;
        fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
        #[cfg(not(target_pointer_width = "32"))]
        fn mmap(
            addr: *mut c_void,
            length: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: c_long,
        ) -> *mut c_void;
        #[cfg(target_pointer_width = "32")]
        fn mmap64(
            addr: *mut c_void,
            length: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, length: usize) -> c_int;
        fn __errno_location() -> *mut c_int;
    }

    fn last_errno() -> i32 {
        // SAFETY: __errno_location returns the calling thread's valid errno pointer on glibc/musl.
        unsafe { *__errno_location() }
    }

    fn map_atomic_errno(errno: i32) -> DrmDriverError {
        match errno {
            ENOENT | ENODEV => DrmDriverError::Unavailable,
            EOPNOTSUPP | ENOSYS | EINVAL => DrmDriverError::AtomicUnsupported,
            EBUSY | EAGAIN | EINTR => DrmDriverError::Retry,
            other => DrmDriverError::Io(other),
        }
    }

    fn map_general_errno(errno: i32) -> DrmDriverError {
        match errno {
            ENOENT | ENODEV => DrmDriverError::Unavailable,
            EBUSY | EAGAIN | EINTR => DrmDriverError::Retry,
            other => DrmDriverError::Io(other),
        }
    }

    /// Reference-counted DRM device fd so mapped dumb buffers can never outlive the card fd.
    #[derive(Debug)]
    struct DrmFd(c_int);

    impl Drop for DrmFd {
        fn drop(&mut self) {
            // SAFETY: DrmFd exclusively owns this valid fd and closes it exactly once on final Drop.
            unsafe {
                let _ = close(self.0);
            }
        }
    }

    /// Safe RAII wrapper around one mmap'd DRM dumb framebuffer (`Drop` unmaps, removes FB, destroys handle).
    pub struct DumbBuffer {
        fd: Arc<DrmFd>,
        map_ptr: *mut u8,
        map_len: usize,
        fb_id: u32,
        handle: u32,
        width: u32,
        height: u32,
        pitch: usize,
        bpp: u32,
    }

    impl std::fmt::Debug for DumbBuffer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("DumbBuffer")
                .field("fb_id", &self.fb_id)
                .field("handle", &self.handle)
                .field("width", &self.width)
                .field("height", &self.height)
                .field("pitch", &self.pitch)
                .field("bpp", &self.bpp)
                .field("size", &self.map_len)
                .finish()
        }
    }

    impl DumbBuffer {
        /// Registered DRM framebuffer ID (`ADDFB2`).
        #[must_use]
        pub fn fb_id(&self) -> u32 {
            self.fb_id
        }

        /// GEM dumb buffer handle.
        #[must_use]
        pub fn handle(&self) -> u32 {
            self.handle
        }

        /// Buffer width in pixels.
        #[must_use]
        pub fn width(&self) -> u32 {
            self.width
        }

        /// Buffer height in pixels.
        #[must_use]
        pub fn height(&self) -> u32 {
            self.height
        }

        /// Row stride in bytes.
        #[must_use]
        pub fn pitch(&self) -> usize {
            self.pitch
        }

        /// Mapped buffer byte length.
        #[must_use]
        pub fn size(&self) -> usize {
            self.map_len
        }

        /// Bits per pixel.
        #[must_use]
        pub fn bpp(&self) -> u32 {
            self.bpp
        }

        /// Exclusive mutable slice view over the mapped dumb buffer.
        #[must_use]
        pub fn as_mut_slice(&mut self) -> &mut [u8] {
            // SAFETY: map_ptr was returned by a successful mmap with `0 < map_len <= isize::MAX`,
            // remains valid until Drop, and &mut self enforces exclusive aliasing because DumbBuffer is non-Clone.
            unsafe { std::slice::from_raw_parts_mut(self.map_ptr, self.map_len) }
        }
    }

    impl Drop for DumbBuffer {
        fn drop(&mut self) {
            // SAFETY: map_ptr/map_len come from mmap, fb_id from ADDFB2, handle from CREATE_DUMB,
            // and self.fd keeps the DRM card fd open for the duration of teardown.
            unsafe {
                if !self.map_ptr.is_null() && self.map_len > 0 {
                    let _ = munmap(self.map_ptr.cast::<c_void>(), self.map_len);
                }
                if self.fb_id != 0 {
                    let mut fb_id = self.fb_id;
                    let _ = ioctl(self.fd.0, DRM_IOCTL_MODE_RMFB, &mut fb_id);
                }
                if self.handle != 0 {
                    let mut destroy = DrmModeDestroyDumb {
                        handle: self.handle,
                    };
                    let _ = ioctl(self.fd.0, DRM_IOCTL_MODE_DESTROY_DUMB, &mut destroy);
                }
            }
        }
    }

    /// Safe handle to a Linux DRM/KMS primary card node (e.g., `/dev/dri/card0`).
    #[derive(Debug)]
    pub struct DrmCardHandle {
        fd: Arc<DrmFd>,
        atomic_supported: bool,
    }

    impl DrmCardHandle {
        /// Opens a DRM/KMS primary card node and best-effort enables universal planes + atomic cap.
        ///
        /// # Errors
        /// Returns [`FormaError::InvalidOperation`] if the path contains NUL or `open` fails.
        pub fn open_primary_card(path: &str) -> Result<Self, FormaError> {
            Self::open_primary_card_raw(path).map_err(|err| FormaError::InvalidOperation {
                reason: format!("打开 DRM 设备 {path} 失败: {err:?}"),
            })
        }

        /// Raw error-classifying open helper used by [`crate::linux::fbdev::EmbeddedDisplayBackend`].
        pub(crate) fn open_primary_card_raw(path: &str) -> Result<Self, DrmDriverError> {
            let c_path = CString::new(path).map_err(|_| DrmDriverError::Io(EINVAL))?;
            // SAFETY: c_path is a valid NUL-terminated C string.
            let raw_fd = unsafe { open(c_path.as_ptr(), O_RDWR | O_CLOEXEC) };
            if raw_fd < 0 {
                return Err(map_general_errno(last_errno()));
            }
            let fd = Arc::new(DrmFd(raw_fd));
            let _ = Self::set_client_cap(fd.0, DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1);
            let atomic_supported = Self::set_client_cap(fd.0, DRM_CLIENT_CAP_ATOMIC, 1).is_ok();
            Ok(Self {
                fd,
                atomic_supported,
            })
        }

        fn set_client_cap(fd: c_int, capability: u64, value: u64) -> Result<(), i32> {
            let mut cap = DrmSetClientCap { capability, value };
            // SAFETY: fd is valid and cap matches `struct drm_set_client_cap`.
            let rc = unsafe { ioctl(fd, DRM_IOCTL_SET_CLIENT_CAP, &mut cap) };
            if rc < 0 { Err(last_errno()) } else { Ok(()) }
        }

        /// Returns whether `DRM_CLIENT_CAP_ATOMIC` succeeded during open.
        #[must_use]
        pub fn supports_atomic(&self) -> bool {
            self.atomic_supported
        }

        /// Probes connected connector, CRTC, primary plane, and `FB_ID` property for the preferred mode.
        ///
        /// # Errors
        /// Returns [`FormaError::InvalidOperation`] when no connected connector/mode/CRTC exists.
        pub fn query_preferred_mode(&self) -> Result<DrmMode, FormaError> {
            self.query_preferred_mode_raw()
                .map_err(|err| FormaError::InvalidOperation {
                    reason: format!("查询 DRM 首选显示模式失败: {err:?}"),
                })
        }

        /// Raw error-classifying preferred-mode query (`GETRESOURCES` / `GETCONNECTOR` / `GETCRTC`).
        pub(crate) fn query_preferred_mode_raw(&self) -> Result<DrmMode, DrmDriverError> {
            let mut res = DrmModeCardRes::default();
            // SAFETY: fd is valid; zero-count GETRESOURCES populates required array lengths.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETRESOURCES, &mut res) } < 0 {
                return Err(map_general_errno(last_errno()));
            }
            let mut crtcs = vec![0u32; res.count_crtcs as usize];
            let mut connectors = vec![0u32; res.count_connectors as usize];
            let mut encoders = vec![0u32; res.count_encoders as usize];
            let mut fbs = vec![0u32; res.count_fbs as usize];
            res.crtc_id_ptr = crtcs.as_mut_ptr() as u64;
            res.connector_id_ptr = connectors.as_mut_ptr() as u64;
            res.encoder_id_ptr = encoders.as_mut_ptr() as u64;
            res.fb_id_ptr = fbs.as_mut_ptr() as u64;
            // SAFETY: all four Vec buffers stay alive and match res.count_* lengths for the ioctl.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETRESOURCES, &mut res) } < 0 {
                return Err(map_general_errno(last_errno()));
            }

            for &connector_id in &connectors {
                let mut conn = DrmModeGetConnector {
                    connector_id,
                    ..DrmModeGetConnector::default()
                };
                // SAFETY: fd is valid; first pass queries connector counts.
                if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETCONNECTOR, &mut conn) } < 0 {
                    continue;
                }
                if conn.connection != DRM_MODE_CONNECTED || conn.count_modes == 0 {
                    continue;
                }
                let mut modes = vec![DrmModeModeInfo::default(); conn.count_modes as usize];
                let mut encs = vec![0u32; conn.count_encoders as usize];
                let mut props = vec![0u32; conn.count_props as usize];
                let mut prop_vals = vec![0u64; conn.count_props as usize];
                conn.modes_ptr = modes.as_mut_ptr() as u64;
                conn.encoders_ptr = encs.as_mut_ptr() as u64;
                conn.props_ptr = props.as_mut_ptr() as u64;
                conn.prop_values_ptr = prop_vals.as_mut_ptr() as u64;
                // SAFETY: all connector arrays stay alive and match conn.count_* lengths.
                if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETCONNECTOR, &mut conn) } < 0 {
                    continue;
                }
                let Some(mode) = modes
                    .iter()
                    .find(|m| (m.mode_type & DRM_MODE_TYPE_PREFERRED) != 0)
                    .or_else(|| modes.first())
                else {
                    continue;
                };
                let crtc_id = self.resolve_crtc_id(conn.encoder_id, &encs, &crtcs)?;
                // Touch GETCRTC to verify CRTC accessibility per SPEC-V3-04 §3.1.
                let mut crtc = DrmModeCrtc {
                    crtc_id,
                    ..DrmModeCrtc::default()
                };
                // SAFETY: fd is valid and crtc matches `struct drm_mode_crtc`.
                if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETCRTC, &mut crtc) } < 0 {
                    return Err(map_general_errno(last_errno()));
                }
                let (plane_id, fb_prop_id) = self.find_plane_fb_prop(crtc_id, &crtcs);
                return Ok(DrmMode {
                    width: u32::from(mode.hdisplay),
                    height: u32::from(mode.vdisplay),
                    refresh_hz: mode.vrefresh,
                    connector_id,
                    crtc_id,
                    plane_id,
                    fb_prop_id,
                });
            }
            Err(DrmDriverError::Unavailable)
        }

        fn resolve_crtc_id(
            &self,
            encoder_id: u32,
            conn_encoders: &[u32],
            crtcs: &[u32],
        ) -> Result<u32, DrmDriverError> {
            let try_encoder = |id: u32| -> Option<u32> {
                if id == 0 {
                    return None;
                }
                let mut enc = DrmModeGetEncoder {
                    encoder_id: id,
                    ..DrmModeGetEncoder::default()
                };
                // SAFETY: fd is valid and enc matches `struct drm_mode_get_encoder`.
                if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETENCODER, &mut enc) } < 0 {
                    return None;
                }
                if enc.crtc_id != 0 {
                    return Some(enc.crtc_id);
                }
                crtcs
                    .iter()
                    .enumerate()
                    .find(|(idx, _)| {
                        u32::try_from(*idx)
                            .ok()
                            .and_then(|shift| 1u32.checked_shl(shift))
                            .is_some_and(|bit| (enc.possible_crtcs & bit) != 0)
                    })
                    .map(|(_, &cid)| cid)
            };
            try_encoder(encoder_id)
                .or_else(|| conn_encoders.iter().find_map(|&eid| try_encoder(eid)))
                .or_else(|| crtcs.first().copied())
                .ok_or(DrmDriverError::Unavailable)
        }

        fn find_plane_fb_prop(&self, crtc_id: u32, crtcs: &[u32]) -> (u32, u32) {
            let Some(crtc_idx) = crtcs.iter().position(|&c| c == crtc_id) else {
                return (0, 0);
            };
            let mut pres = DrmModeGetPlaneRes::default();
            // SAFETY: fd is valid; first pass fetches plane count.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETPLANERESOURCES, &mut pres) } < 0
                || pres.count_planes == 0
            {
                return (0, 0);
            }
            let mut planes = vec![0u32; pres.count_planes as usize];
            pres.plane_id_ptr = planes.as_mut_ptr() as u64;
            // SAFETY: planes buffer remains alive for the ioctl.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETPLANERESOURCES, &mut pres) } < 0 {
                return (0, 0);
            }
            let crtc_bit = u32::try_from(crtc_idx)
                .ok()
                .and_then(|shift| 1u32.checked_shl(shift))
                .unwrap_or(0);
            for plane_id in planes {
                let mut plane = DrmModeGetPlane {
                    plane_id,
                    ..DrmModeGetPlane::default()
                };
                // SAFETY: fd is valid and plane matches `struct drm_mode_get_plane`.
                if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETPLANE, &mut plane) } < 0 {
                    continue;
                }
                if plane.crtc_id != crtc_id && (plane.possible_crtcs & crtc_bit) == 0 {
                    continue;
                }
                let fb_prop_id =
                    self.find_object_prop_id(plane_id, DRM_MODE_OBJECT_PLANE, b"FB_ID");
                if fb_prop_id != 0 {
                    return (plane_id, fb_prop_id);
                }
            }
            (0, 0)
        }

        fn find_object_prop_id(&self, obj_id: u32, obj_type: u32, target_name: &[u8]) -> u32 {
            let mut oprops = DrmModeObjGetProperties {
                obj_id,
                obj_type,
                ..DrmModeObjGetProperties::default()
            };
            // SAFETY: fd is valid; first pass queries property count.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_OBJ_GETPROPERTIES, &mut oprops) } < 0
                || oprops.count_props == 0
            {
                return 0;
            }
            let mut prop_ids = vec![0u32; oprops.count_props as usize];
            let mut prop_vals = vec![0u64; oprops.count_props as usize];
            oprops.props_ptr = prop_ids.as_mut_ptr() as u64;
            oprops.prop_values_ptr = prop_vals.as_mut_ptr() as u64;
            // SAFETY: prop_ids and prop_vals remain alive for the ioctl.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_OBJ_GETPROPERTIES, &mut oprops) } < 0 {
                return 0;
            }
            for prop_id in prop_ids {
                let mut prop = DrmModeGetProperty {
                    prop_id,
                    ..DrmModeGetProperty::default()
                };
                // SAFETY: fd is valid and prop matches `struct drm_mode_get_property`.
                if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETPROPERTY, &mut prop) } < 0 {
                    continue;
                }
                let len = prop
                    .name
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap_or(prop.name.len());
                if &prop.name[..len] == target_name {
                    return prop_id;
                }
            }
            0
        }

        /// Allocates and maps a double-buffered pair of DRM dumb framebuffers (`CREATE_DUMB` + `MAP_DUMB` + `ADDFB2`).
        ///
        /// # Errors
        /// Returns [`FormaError::InvalidOperation`] if allocation, `ADDFB2`, or `mmap` fails.
        pub fn create_dumb_pair(
            &self,
            w: u32,
            h: u32,
            bpp: u32,
        ) -> Result<[DumbBuffer; 2], FormaError> {
            self.create_dumb_pair_raw(w, h, bpp)
                .map_err(|err| FormaError::InvalidOperation {
                    reason: format!("创建 DRM 双缓冲 dumb buffer 失败: {err:?}"),
                })
        }

        pub(crate) fn create_dumb_pair_raw(
            &self,
            w: u32,
            h: u32,
            bpp: u32,
        ) -> Result<[DumbBuffer; 2], DrmDriverError> {
            let first = self.create_single_dumb(w, h, bpp)?;
            let second = self.create_single_dumb(w, h, bpp)?;
            Ok([first, second])
        }

        fn create_single_dumb(
            &self,
            width: u32,
            height: u32,
            bpp: u32,
        ) -> Result<DumbBuffer, DrmDriverError> {
            let pixel_format = match bpp {
                16 => DRM_FORMAT_RGB565,
                32 => DRM_FORMAT_XRGB8888,
                _ => return Err(DrmDriverError::Io(EINVAL)),
            };
            let mut create = DrmModeCreateDumb {
                height,
                width,
                bpp,
                ..DrmModeCreateDumb::default()
            };
            // SAFETY: fd is valid and create matches `struct drm_mode_create_dumb`.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_CREATE_DUMB, &mut create) } < 0 {
                return Err(map_general_errno(last_errno()));
            }
            let handle = create.handle;
            let pitch = create.pitch as usize;
            let map_len = usize::try_from(create.size).map_err(|_| {
                Self::destroy_dumb_handle(self.fd.0, handle);
                DrmDriverError::Io(EINVAL)
            })?;
            if map_len == 0 || map_len > isize::MAX as usize {
                Self::destroy_dumb_handle(self.fd.0, handle);
                return Err(DrmDriverError::Io(EINVAL));
            }
            let mut fb_cmd = DrmModeFbCmd2 {
                width,
                height,
                pixel_format,
                handles: [handle, 0, 0, 0],
                pitches: [create.pitch, 0, 0, 0],
                ..DrmModeFbCmd2::default()
            };
            // SAFETY: fd is valid and fb_cmd matches `struct drm_mode_fb_cmd2`.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_ADDFB2, &mut fb_cmd) } < 0 {
                let err = map_general_errno(last_errno());
                Self::destroy_dumb_handle(self.fd.0, handle);
                return Err(err);
            }
            let fb_id = fb_cmd.fb_id;
            let mut map_req = DrmModeMapDumb {
                handle,
                ..DrmModeMapDumb::default()
            };
            // SAFETY: fd is valid and map_req matches `struct drm_mode_map_dumb`.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_MAP_DUMB, &mut map_req) } < 0 {
                let err = map_general_errno(last_errno());
                Self::remove_fb(self.fd.0, fb_id);
                Self::destroy_dumb_handle(self.fd.0, handle);
                return Err(err);
            }
            #[cfg(target_pointer_width = "32")]
            let mapped = {
                let Ok(offset) = i64::try_from(map_req.offset) else {
                    Self::remove_fb(self.fd.0, fb_id);
                    Self::destroy_dumb_handle(self.fd.0, handle);
                    return Err(DrmDriverError::Io(EINVAL));
                };
                // SAFETY: fd is valid, map_len > 0, offset comes directly from DRM_IOCTL_MODE_MAP_DUMB;
                // mmap64 preserves full 64-bit DRM fake-offset on 32-bit Linux targets.
                unsafe {
                    mmap64(
                        ptr::null_mut(),
                        map_len,
                        PROT_READ | PROT_WRITE,
                        MAP_SHARED,
                        self.fd.0,
                        offset,
                    )
                }
            };
            #[cfg(not(target_pointer_width = "32"))]
            let mapped = {
                let Ok(offset) = c_long::try_from(map_req.offset) else {
                    Self::remove_fb(self.fd.0, fb_id);
                    Self::destroy_dumb_handle(self.fd.0, handle);
                    return Err(DrmDriverError::Io(EINVAL));
                };
                // SAFETY: fd is valid, map_len > 0, offset comes directly from DRM_IOCTL_MODE_MAP_DUMB.
                unsafe {
                    mmap(
                        ptr::null_mut(),
                        map_len,
                        PROT_READ | PROT_WRITE,
                        MAP_SHARED,
                        self.fd.0,
                        offset,
                    )
                }
            };
            if mapped.is_null() || mapped as usize == MAP_FAILED {
                let err = map_general_errno(last_errno());
                Self::remove_fb(self.fd.0, fb_id);
                Self::destroy_dumb_handle(self.fd.0, handle);
                return Err(err);
            }
            Ok(DumbBuffer {
                fd: Arc::clone(&self.fd),
                map_ptr: mapped.cast::<u8>(),
                map_len,
                fb_id,
                handle,
                width,
                height,
                pitch,
                bpp,
            })
        }

        fn remove_fb(fd: c_int, fb_id: u32) {
            let mut id = fb_id;
            // SAFETY: fd is valid and id was created by ADDFB2 on rollback.
            unsafe {
                let _ = ioctl(fd, DRM_IOCTL_MODE_RMFB, &mut id);
            }
        }

        fn destroy_dumb_handle(fd: c_int, handle: u32) {
            let mut req = DrmModeDestroyDumb { handle };
            // SAFETY: fd is valid and handle was created by CREATE_DUMB on rollback.
            unsafe {
                let _ = ioctl(fd, DRM_IOCTL_MODE_DESTROY_DUMB, &mut req);
            }
        }

        /// Activates `crtc_id` with `fb_id` bound to `connector_id` via `DRM_IOCTL_MODE_SETCRTC`.
        pub(crate) fn set_crtc_raw(
            &mut self,
            crtc_id: u32,
            connector_id: u32,
            fb_id: u32,
        ) -> Result<(), DrmDriverError> {
            let mut crtc = DrmModeCrtc {
                crtc_id,
                ..DrmModeCrtc::default()
            };
            // SAFETY: fd is valid and crtc matches `struct drm_mode_crtc`.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETCRTC, &mut crtc) } < 0 {
                return Err(map_general_errno(last_errno()));
            }
            let mode = if crtc.mode_valid != 0 {
                crtc.mode
            } else {
                self.query_connector_preferred_modeinfo(connector_id)?
            };
            let connectors = [connector_id];
            let mut req = DrmModeCrtc {
                set_connectors_ptr: connectors.as_ptr() as u64,
                count_connectors: 1,
                crtc_id,
                fb_id,
                x: 0,
                y: 0,
                gamma_size: 0,
                mode_valid: 1,
                mode,
            };
            // SAFETY: connectors stays alive for the ioctl and req matches `struct drm_mode_crtc`.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_SETCRTC, &mut req) } < 0 {
                return Err(map_general_errno(last_errno()));
            }
            Ok(())
        }

        fn query_connector_preferred_modeinfo(
            &self,
            connector_id: u32,
        ) -> Result<DrmModeModeInfo, DrmDriverError> {
            let mut conn = DrmModeGetConnector {
                connector_id,
                ..DrmModeGetConnector::default()
            };
            // SAFETY: fd is valid; first pass queries connector counts.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETCONNECTOR, &mut conn) } < 0 {
                return Err(map_general_errno(last_errno()));
            }
            if conn.connection != DRM_MODE_CONNECTED || conn.count_modes == 0 {
                return Err(DrmDriverError::Unavailable);
            }
            let mut modes = vec![DrmModeModeInfo::default(); conn.count_modes as usize];
            let mut encs = vec![0u32; conn.count_encoders as usize];
            let mut props = vec![0u32; conn.count_props as usize];
            let mut prop_vals = vec![0u64; conn.count_props as usize];
            conn.modes_ptr = modes.as_mut_ptr() as u64;
            conn.encoders_ptr = encs.as_mut_ptr() as u64;
            conn.props_ptr = props.as_mut_ptr() as u64;
            conn.prop_values_ptr = prop_vals.as_mut_ptr() as u64;
            // SAFETY: all arrays stay alive and match conn.count_* lengths.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_GETCONNECTOR, &mut conn) } < 0 {
                return Err(map_general_errno(last_errno()));
            }
            modes
                .iter()
                .find(|m| (m.mode_type & DRM_MODE_TYPE_PREFERRED) != 0)
                .or_else(|| modes.first())
                .copied()
                .ok_or(DrmDriverError::Unavailable)
        }

        /// Submits an atomic page flip (`DRM_IOCTL_MODE_ATOMIC`), returning `AtomicUnsupported` if rejected.
        pub(crate) fn submit_atomic_flip_raw(
            &mut self,
            commit: &DrmAtomicCommit,
        ) -> Result<(), DrmDriverError> {
            if !self.atomic_supported || commit.plane_id == 0 || commit.fb_prop_id == 0 {
                return Err(DrmDriverError::AtomicUnsupported);
            }
            let objs = [commit.plane_id];
            let count_props = [1u32];
            let props = [commit.fb_prop_id];
            let prop_values = [u64::from(commit.fb_id)];
            let flags = if commit.flags == 0 {
                DRM_MODE_PAGE_FLIP_EVENT | DRM_MODE_ATOMIC_NONBLOCK
            } else {
                commit.flags
            };
            let mut atomic = DrmModeAtomic {
                flags,
                count_objs: 1,
                objs_ptr: objs.as_ptr() as u64,
                count_props_ptr: count_props.as_ptr() as u64,
                props_ptr: props.as_ptr() as u64,
                prop_values_ptr: prop_values.as_ptr() as u64,
                reserved: 0,
                user_data: commit.user_data,
            };
            // SAFETY: all four 1-element stack arrays remain alive for the duration of the ioctl.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_ATOMIC, &mut atomic) } < 0 {
                return Err(map_atomic_errno(last_errno()));
            }
            Ok(())
        }

        /// Submits a legacy CRTC page flip (`DRM_IOCTL_MODE_PAGE_FLIP`).
        pub(crate) fn submit_legacy_page_flip_raw(
            &mut self,
            crtc_id: u32,
            fb_id: u32,
            user_data: u64,
        ) -> Result<(), DrmDriverError> {
            let mut flip = DrmModeCrtcPageFlip {
                crtc_id,
                fb_id,
                flags: DRM_MODE_PAGE_FLIP_EVENT,
                reserved: 0,
                user_data,
            };
            // SAFETY: fd is valid and flip matches `struct drm_mode_crtc_page_flip`.
            if unsafe { ioctl(self.fd.0, DRM_IOCTL_MODE_PAGE_FLIP, &mut flip) } < 0 {
                return Err(map_general_errno(last_errno()));
            }
            Ok(())
        }

        /// Submits a flip commit, automatically degrading `ATOMIC` to legacy `PAGE_FLIP` if unsupported.
        ///
        /// # Errors
        /// Returns [`FormaError::InvalidOperation`] when both atomic and legacy page flip fail.
        pub fn submit_flip(&mut self, commit: &DrmAtomicCommit) -> Result<(), FormaError> {
            match self.submit_atomic_flip_raw(commit) {
                Ok(()) => Ok(()),
                Err(DrmDriverError::AtomicUnsupported) => {
                    self.atomic_supported = false;
                    self.submit_legacy_page_flip_raw(commit.crtc_id, commit.fb_id, commit.user_data)
                        .map_err(|err| FormaError::InvalidOperation {
                            reason: format!("DRM legacy PAGE_FLIP 失败: {err:?}"),
                        })
                }
                Err(err) => Err(FormaError::InvalidOperation {
                    reason: format!("DRM ATOMIC 翻页失败: {err:?}"),
                }),
            }
        }

        /// Waits for a `DRM_EVENT_FLIP_COMPLETE` VBlank event up to `timeout_ms`.
        ///
        /// # Errors
        /// Returns [`FormaError::InvalidOperation`] on timeout, disconnect, or I/O error.
        pub fn wait_vblank(&self, timeout_ms: u32) -> Result<u64, FormaError> {
            self.wait_vblank_raw(timeout_ms)
                .map_err(|err| FormaError::InvalidOperation {
                    reason: format!("等待 DRM VBlank 事件失败: {err:?}"),
                })
        }

        pub(crate) fn wait_vblank_raw(&self, timeout_ms: u32) -> Result<u64, DrmDriverError> {
            let start = Instant::now();
            let total = Duration::from_millis(u64::from(timeout_ms));
            let mut pfd = PollFd {
                fd: self.fd.0,
                events: POLLIN,
                revents: 0,
            };
            let mut buf = [0u8; 1024];
            loop {
                let remaining = total.saturating_sub(start.elapsed());
                let timeout_i32 = c_int::try_from(remaining.as_millis()).unwrap_or(c_int::MAX);
                // Wait at least 1 ms when sub-millisecond budget remains so poll does not busy-spin.
                let timeout = if timeout_i32 == 0 && !remaining.is_zero() {
                    1
                } else {
                    timeout_i32
                };
                pfd.revents = 0;
                // SAFETY: pfd points to one valid PollFd struct for nfds=1.
                let ready = unsafe { poll(&mut pfd, 1, timeout) };
                if ready < 0 {
                    let errno = last_errno();
                    if errno == EINTR {
                        if start.elapsed() >= total {
                            return Err(DrmDriverError::Retry);
                        }
                        continue;
                    }
                    return Err(map_general_errno(errno));
                }
                if ready == 0 {
                    return Err(DrmDriverError::Retry);
                }
                if (pfd.revents & (POLLERR | POLLHUP | POLLNVAL)) != 0 {
                    return Err(DrmDriverError::Unavailable);
                }
                // SAFETY: fd is valid and buf is a writable 1024-byte stack buffer.
                let n = unsafe { read(self.fd.0, buf.as_mut_ptr().cast::<c_void>(), buf.len()) };
                if n < 0 {
                    let errno = last_errno();
                    if errno == EINTR || errno == EAGAIN {
                        if start.elapsed() >= total {
                            return Err(DrmDriverError::Retry);
                        }
                        continue;
                    }
                    return Err(map_general_errno(errno));
                }
                if n == 0 {
                    return Err(DrmDriverError::Unavailable);
                }
                let bytes = &buf[..n as usize];
                if let Some(seq) = parse_vblank_flip_sequence(bytes) {
                    return Ok(seq);
                }
                if start.elapsed() >= total {
                    return Err(DrmDriverError::Retry);
                }
            }
        }
    }

    fn parse_vblank_flip_sequence(bytes: &[u8]) -> Option<u64> {
        let mut offset = 0usize;
        while offset + size_of::<DrmEvent>() <= bytes.len() {
            // SAFETY: slice has at least size_of::<DrmEvent>() bytes; read_unaligned avoids alignment UB.
            let ev = unsafe { ptr::read_unaligned(bytes[offset..].as_ptr().cast::<DrmEvent>()) };
            let ev_len = ev.length as usize;
            if ev_len < size_of::<DrmEvent>()
                || offset
                    .checked_add(ev_len)
                    .is_none_or(|end| end > bytes.len())
            {
                break;
            }
            if ev.ev_type == DRM_EVENT_FLIP_COMPLETE && ev_len >= size_of::<DrmEventVblank>() {
                // SAFETY: ev_len >= size_of::<DrmEventVblank>() and offset + ev_len <= bytes.len().
                let vb = unsafe {
                    ptr::read_unaligned(bytes[offset..].as_ptr().cast::<DrmEventVblank>())
                };
                return Some(u64::from(vb.sequence));
            }
            offset += ev_len;
        }
        None
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn parse_vblank_skips_smaller_events_and_rejects_malformed_lengths() {
            let mut stream = Vec::new();
            // 24-byte event (e.g. drm_event_crtc_sequence) must be skipped, not abort the loop.
            let other = DrmEvent {
                ev_type: 0x03,
                length: 24,
            };
            stream.extend_from_slice(&other.ev_type.to_ne_bytes());
            stream.extend_from_slice(&other.length.to_ne_bytes());
            stream.extend_from_slice(&[0u8; 16]);
            // Followed by a 32-byte DRM_EVENT_FLIP_COMPLETE with sequence 77.
            let flip = DrmEventVblank {
                ev_type: DRM_EVENT_FLIP_COMPLETE,
                length: size_of::<DrmEventVblank>() as u32,
                user_data: 1,
                tv_sec: 2,
                tv_usec: 3,
                sequence: 77,
                crtc_id: 9,
            };
            stream.extend_from_slice(&flip.ev_type.to_ne_bytes());
            stream.extend_from_slice(&flip.length.to_ne_bytes());
            stream.extend_from_slice(&flip.user_data.to_ne_bytes());
            stream.extend_from_slice(&flip.tv_sec.to_ne_bytes());
            stream.extend_from_slice(&flip.tv_usec.to_ne_bytes());
            stream.extend_from_slice(&flip.sequence.to_ne_bytes());
            stream.extend_from_slice(&flip.crtc_id.to_ne_bytes());
            assert_eq!(parse_vblank_flip_sequence(&stream), Some(77));

            // Guard against ev.length < size_of::<DrmEvent>() (infinite loop).
            let mut bad_small = [0u8; 16];
            bad_small[0..4].copy_from_slice(&0x03u32.to_ne_bytes());
            bad_small[4..8].copy_from_slice(&4u32.to_ne_bytes());
            assert_eq!(parse_vblank_flip_sequence(&bad_small), None);

            // Guard against ev.length exceeding buffer bounds.
            let mut bad_oob = [0u8; 16];
            bad_oob[0..4].copy_from_slice(&0x03u32.to_ne_bytes());
            bad_oob[4..8].copy_from_slice(&64u32.to_ne_bytes());
            assert_eq!(parse_vblank_flip_sequence(&bad_oob), None);
        }

        #[test]
        fn drm_uapi_struct_sizes_and_ioctl_numbers_match_linux_headers() {
            assert_eq!(size_of::<DrmModeCardRes>(), 64);
            assert_eq!(size_of::<DrmModeCrtc>(), 104);
            assert_eq!(size_of::<DrmModeGetEncoder>(), 20);
            assert_eq!(size_of::<DrmModeGetConnector>(), 80);
            assert_eq!(size_of::<DrmModeCrtcPageFlip>(), 24);
            assert_eq!(size_of::<DrmModeCreateDumb>(), 32);
            assert_eq!(size_of::<DrmModeMapDumb>(), 16);
            assert_eq!(size_of::<DrmModeDestroyDumb>(), 4);
            assert_eq!(size_of::<DrmModeGetPlaneRes>(), 16);
            assert_eq!(size_of::<DrmModeGetPlane>(), 32);
            assert_eq!(size_of::<DrmModeFbCmd2>(), 104);
            assert_eq!(size_of::<DrmModeObjGetProperties>(), 32);
            assert_eq!(size_of::<DrmModeGetProperty>(), 64);
            assert_eq!(size_of::<DrmModeAtomic>(), 56);
            assert_eq!(size_of::<DrmModeModeInfo>(), 68);
            assert_eq!(size_of::<DrmEventVblank>(), 32);
            assert_eq!(size_of::<PollFd>(), 8);
            assert_eq!(DRM_IOCTL_SET_CLIENT_CAP, 0x4010_640d);
            assert_eq!(DRM_IOCTL_MODE_GETRESOURCES, 0xc040_64a0);
            assert_eq!(DRM_IOCTL_MODE_GETCRTC, 0xc068_64a1);
            assert_eq!(DRM_IOCTL_MODE_SETCRTC, 0xc068_64a2);
            assert_eq!(DRM_IOCTL_MODE_GETENCODER, 0xc014_64a6);
            assert_eq!(DRM_IOCTL_MODE_GETCONNECTOR, 0xc050_64a7);
            assert_eq!(DRM_IOCTL_MODE_GETPROPERTY, 0xc040_64aa);
            assert_eq!(DRM_IOCTL_MODE_RMFB, 0xc004_64af);
            assert_eq!(DRM_IOCTL_MODE_PAGE_FLIP, 0xc018_64b0);
            assert_eq!(DRM_IOCTL_MODE_CREATE_DUMB, 0xc020_64b2);
            assert_eq!(DRM_IOCTL_MODE_MAP_DUMB, 0xc010_64b3);
            assert_eq!(DRM_IOCTL_MODE_DESTROY_DUMB, 0xc004_64b4);
            assert_eq!(DRM_IOCTL_MODE_GETPLANERESOURCES, 0xc010_64b5);
            assert_eq!(DRM_IOCTL_MODE_GETPLANE, 0xc020_64b6);
            assert_eq!(DRM_IOCTL_MODE_ADDFB2, 0xc068_64b8);
            assert_eq!(DRM_IOCTL_MODE_OBJ_GETPROPERTIES, 0xc020_64b9);
            assert_eq!(DRM_IOCTL_MODE_ATOMIC, 0xc038_64bc);
            assert_eq!(DRM_FORMAT_XRGB8888, 0x3432_5258);
            assert_eq!(DRM_FORMAT_RGB565, 0x3631_4752);
        }
    }
}

#[cfg(feature = "fbdev")]
pub use drm_ffi::*;

#[cfg(all(target_os = "linux", feature = "linux-wayland"))]
pub(crate) mod wayland_ffi {
    use std::ffi::{c_char, c_int, c_long, c_short, c_uint, c_ulong, c_void};
    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    use std::mem::size_of;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::ptr;

    use forma_kernel::FormaError;

    /// Linux `SOL_SOCKET`.
    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    const SOL_SOCKET: c_int = 1;
    /// Linux `SCM_RIGHTS`.
    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    const SCM_RIGHTS: c_int = 1;
    /// Linux `MSG_NOSIGNAL` (prevent SIGPIPE on closed compositor socket).
    const MSG_NOSIGNAL: c_int = 0x4000;

    /// Linux `POLLIN` / error flags.
    const POLLIN: c_short = 0x0001;
    const POLLERR: c_short = 0x0008;
    const POLLHUP: c_short = 0x0010;
    const POLLNVAL: c_short = 0x0020;

    /// Linux `EINTR` / `EAGAIN`.
    const EINTR: c_int = 4;
    const EAGAIN: c_int = 11;

    /// POSIX `mmap` flags.
    const PROT_READ: c_int = 1;
    const PROT_WRITE: c_int = 2;
    const MAP_SHARED: c_int = 1;
    const MAP_FAILED: usize = usize::MAX;

    /// Linux `MFD_CLOEXEC`.
    const MFD_CLOEXEC: c_uint = 0x0001;

    /// Bounded poll timeout for compositor replies (milliseconds).
    const RECV_TIMEOUT_MS: c_int = 2000;

    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    const fn cmsg_align(len: usize) -> usize {
        let align = size_of::<usize>();
        (len + align - 1) & !(align - 1)
    }

    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    const CMSG_HDR_ALIGNED: usize = cmsg_align(size_of::<CMsgHdr>());
    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    const CMSG_FD_LEN: usize = CMSG_HDR_ALIGNED + size_of::<c_int>();
    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    const CMSG_FD_SPACE: usize = CMSG_HDR_ALIGNED + cmsg_align(size_of::<c_int>());

    /// `<sys/uio.h>` `struct iovec`.
    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    #[repr(C)]
    struct IoVec {
        iov_base: *mut c_void,
        iov_len: usize,
    }

    /// `<sys/socket.h>` `struct msghdr` (64-bit Linux glibc ABI only).
    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    #[repr(C)]
    struct MsgHdr {
        msg_name: *mut c_void,
        msg_namelen: u32,
        msg_iov: *mut IoVec,
        msg_iovlen: usize,
        msg_control: *mut c_void,
        msg_controllen: usize,
        msg_flags: c_int,
    }

    /// `<sys/socket.h>` `struct cmsghdr` (64-bit Linux glibc ABI only).
    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    #[repr(C)]
    struct CMsgHdr {
        cmsg_len: usize,
        cmsg_level: c_int,
        cmsg_type: c_int,
    }

    /// Properly aligned control-message buffer for a single `SCM_RIGHTS` file descriptor.
    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    #[repr(C, align(8))]
    struct AlignedFdCmsg([u8; CMSG_FD_SPACE]);

    #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
    impl AlignedFdCmsg {
        fn new_fd(fd: c_int) -> Self {
            let mut buf = Self([0u8; CMSG_FD_SPACE]);
            let hdr = CMsgHdr {
                cmsg_len: CMSG_FD_LEN,
                cmsg_level: SOL_SOCKET,
                cmsg_type: SCM_RIGHTS,
            };
            // SAFETY: buf.0 is align(8) and sized to CMSG_FD_SPACE >= size_of::<CMsgHdr>() + size_of::<c_int>().
            unsafe {
                ptr::write(buf.0.as_mut_ptr().cast::<CMsgHdr>(), hdr);
                ptr::copy_nonoverlapping(
                    (&raw const fd).cast::<u8>(),
                    buf.0.as_mut_ptr().add(CMSG_HDR_ALIGNED),
                    size_of::<c_int>(),
                );
            }
            buf
        }
    }

    /// `<poll.h>` `struct pollfd`.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PollFd {
        fd: c_int,
        events: c_short,
        revents: c_short,
    }

    unsafe extern "C" {
        fn send(sockfd: c_int, buf: *const c_void, len: usize, flags: c_int) -> isize;
        #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
        fn sendmsg(sockfd: c_int, msg: *const MsgHdr, flags: c_int) -> isize;
        fn recv(sockfd: c_int, buf: *mut c_void, len: usize, flags: c_int) -> isize;
        fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
        fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
        #[cfg(not(target_pointer_width = "32"))]
        fn ftruncate(fd: c_int, length: i64) -> c_int;
        #[cfg(target_pointer_width = "32")]
        fn ftruncate64(fd: c_int, length: i64) -> c_int;
        #[cfg(not(target_pointer_width = "32"))]
        fn mmap(
            addr: *mut c_void,
            length: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: c_long,
        ) -> *mut c_void;
        #[cfg(target_pointer_width = "32")]
        fn mmap64(
            addr: *mut c_void,
            length: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, length: usize) -> c_int;
        fn close(fd: c_int) -> c_int;
        fn __errno_location() -> *mut c_int;
    }

    fn last_errno() -> c_int {
        // SAFETY: __errno_location returns the calling thread's valid errno pointer on Linux glibc.
        unsafe { *__errno_location() }
    }

    /// Safe RAII wrapper over a connected Wayland Unix domain socket.
    #[derive(Debug)]
    pub(crate) struct WaylandUnixConn {
        stream: UnixStream,
    }

    impl WaylandUnixConn {
        /// Connects to the compositor Unix socket at `path`.
        pub(crate) fn connect(path: &Path) -> Result<Self, FormaError> {
            let stream = UnixStream::connect(path).map_err(|err| FormaError::InvalidOperation {
                reason: format!("connect Wayland socket '{}' failed: {err}", path.display()),
            })?;
            Ok(Self { stream })
        }

        /// Writes all bytes in `data`, attaching `fd` via `SCM_RIGHTS` on the first chunk only.
        pub(crate) fn send_bytes_with_fd(
            &self,
            data: &[u8],
            fd: Option<i32>,
        ) -> Result<(), FormaError> {
            if data.is_empty() {
                return if fd.is_some() {
                    Err(FormaError::InvalidOperation {
                        reason: "Wayland SCM_RIGHTS send requires non-empty payload".to_owned(),
                    })
                } else {
                    Ok(())
                };
            }
            let sock = self.stream.as_raw_fd();
            if let Some(attach_fd) = fd {
                #[cfg(not(all(target_env = "gnu", target_pointer_width = "64")))]
                {
                    let _ = attach_fd;
                    return Err(forma_runtime::capability_denied(
                        "shell.linux.wayland",
                        "Wayland SCM_RIGHTS sendmsg ABI is only supported on 64-bit glibc Linux",
                    ));
                }
                #[cfg(all(target_env = "gnu", target_pointer_width = "64"))]
                {
                    if attach_fd < 0 {
                        return Err(FormaError::InvalidOperation {
                            reason: format!("Wayland SCM_RIGHTS invalid fd={attach_fd}"),
                        });
                    }
                    let mut offset = 0usize;
                    let mut pending_fd = Some(attach_fd);
                    while offset < data.len() {
                        let chunk = &data[offset..];
                        let mut iov = IoVec {
                            iov_base: chunk.as_ptr().cast_mut().cast::<c_void>(),
                            iov_len: chunk.len(),
                        };
                        let mut cmsg_buf = pending_fd.map(AlignedFdCmsg::new_fd);
                        let (msg_control, msg_controllen) = match cmsg_buf.as_mut() {
                            Some(buf) => (buf.0.as_mut_ptr().cast::<c_void>(), CMSG_FD_SPACE),
                            None => (ptr::null_mut(), 0),
                        };
                        let msg = MsgHdr {
                            msg_name: ptr::null_mut(),
                            msg_namelen: 0,
                            msg_iov: &raw mut iov,
                            msg_iovlen: 1,
                            msg_control,
                            msg_controllen,
                            msg_flags: 0,
                        };
                        // SAFETY: sock is a live UnixStream fd; iov and cmsg_buf remain valid for sendmsg.
                        let n = unsafe { sendmsg(sock, &raw const msg, MSG_NOSIGNAL) };
                        if n < 0 {
                            let errno = last_errno();
                            if errno == EINTR {
                                continue;
                            }
                            return Err(FormaError::InvalidOperation {
                                reason: format!("Wayland sendmsg failed (errno={errno})"),
                            });
                        }
                        if n == 0 {
                            return Err(FormaError::InvalidOperation {
                                reason: "Wayland sendmsg wrote 0 bytes".to_owned(),
                            });
                        }
                        offset += n as usize;
                        // Attach SCM_RIGHTS only on the first chunk accepted by the kernel.
                        pending_fd = None;
                    }
                    return Ok(());
                }
            }

            let mut offset = 0usize;
            while offset < data.len() {
                let chunk = &data[offset..];
                // SAFETY: sock is a live UnixStream fd and chunk points to valid readable bytes.
                let n = unsafe {
                    send(
                        sock,
                        chunk.as_ptr().cast::<c_void>(),
                        chunk.len(),
                        MSG_NOSIGNAL,
                    )
                };
                if n < 0 {
                    let errno = last_errno();
                    if errno == EINTR {
                        continue;
                    }
                    return Err(FormaError::InvalidOperation {
                        reason: format!("Wayland send failed (errno={errno})"),
                    });
                }
                if n == 0 {
                    return Err(FormaError::InvalidOperation {
                        reason: "Wayland send wrote 0 bytes".to_owned(),
                    });
                }
                offset += n as usize;
            }
            Ok(())
        }

        /// Waits up to 2000ms for readability and reads available bytes from the socket.
        pub(crate) fn recv_bytes(&self, buf: &mut [u8]) -> Result<usize, FormaError> {
            if buf.is_empty() {
                return Ok(0);
            }
            let sock = self.stream.as_raw_fd();
            loop {
                let mut pfd = PollFd {
                    fd: sock,
                    events: POLLIN,
                    revents: 0,
                };
                // SAFETY: pfd points to a single valid PollFd for nfds = 1.
                let ready = unsafe { poll(&raw mut pfd, 1, RECV_TIMEOUT_MS) };
                if ready < 0 {
                    let errno = last_errno();
                    if errno == EINTR {
                        continue;
                    }
                    return Err(FormaError::InvalidOperation {
                        reason: format!("Wayland poll failed (errno={errno})"),
                    });
                }
                if ready == 0 {
                    return Err(FormaError::InvalidOperation {
                        reason: "Wayland recv timed out after 2000ms".to_owned(),
                    });
                }
                if (pfd.revents & (POLLERR | POLLNVAL)) != 0 {
                    return Err(FormaError::InvalidOperation {
                        reason: format!("Wayland socket poll error (revents={:#x})", pfd.revents),
                    });
                }
                if (pfd.revents & POLLHUP) != 0 && (pfd.revents & POLLIN) == 0 {
                    return Err(FormaError::InvalidOperation {
                        reason: "Wayland socket closed by peer (POLLHUP)".to_owned(),
                    });
                }
                // SAFETY: sock is a live UnixStream fd and buf is writable for buf.len() bytes.
                let n = unsafe { recv(sock, buf.as_mut_ptr().cast::<c_void>(), buf.len(), 0) };
                if n < 0 {
                    let errno = last_errno();
                    if errno == EINTR || errno == EAGAIN {
                        continue;
                    }
                    return Err(FormaError::InvalidOperation {
                        reason: format!("Wayland recv failed (errno={errno})"),
                    });
                }
                if n == 0 {
                    return Err(FormaError::InvalidOperation {
                        reason: "Wayland socket EOF".to_owned(),
                    });
                }
                return Ok(n as usize);
            }
        }
    }

    /// Safe RAII wrapper over an anonymous `memfd_create` shared-memory buffer mapped read/write.
    #[derive(Debug)]
    pub(crate) struct ShmMemfd {
        fd: c_int,
        ptr: *mut u8,
        len: usize,
    }

    impl ShmMemfd {
        /// Allocates, sizes, and maps an anonymous shared-memory buffer of `size` bytes.
        pub(crate) fn create(size: usize) -> Result<Self, FormaError> {
            if size == 0 || size > isize::MAX as usize {
                return Err(FormaError::InvalidOperation {
                    reason: format!("Wayland SHM memfd invalid size={size}"),
                });
            }
            let size_i64 = i64::try_from(size).map_err(|_| FormaError::InvalidOperation {
                reason: "Wayland SHM memfd size exceeds i64".to_owned(),
            })?;
            // SAFETY: static NUL-terminated name literal; MFD_CLOEXEC avoids fd leaks across exec.
            let fd = unsafe { memfd_create(c"forma-wl-shm".as_ptr(), MFD_CLOEXEC) };
            if fd < 0 {
                let errno = last_errno();
                return Err(FormaError::InvalidOperation {
                    reason: format!("memfd_create failed (errno={errno})"),
                });
            }
            loop {
                #[cfg(not(target_pointer_width = "32"))]
                // SAFETY: fd was just created by memfd_create and size_i64 > 0.
                let rc = unsafe { ftruncate(fd, size_i64) };
                #[cfg(target_pointer_width = "32")]
                // SAFETY: fd was just created by memfd_create and size_i64 > 0.
                let rc = unsafe { ftruncate64(fd, size_i64) };
                if rc == 0 {
                    break;
                }
                let errno = last_errno();
                if errno == EINTR {
                    continue;
                }
                // SAFETY: fd is exclusively owned here and closed on error before returning.
                unsafe {
                    let _ = close(fd);
                }
                return Err(FormaError::InvalidOperation {
                    reason: format!("memfd ftruncate failed (errno={errno})"),
                });
            }
            #[cfg(not(target_pointer_width = "32"))]
            // SAFETY: fd is valid, size > 0, offset = 0, shared read/write mapping.
            let mapped = unsafe {
                mmap(
                    ptr::null_mut(),
                    size,
                    PROT_READ | PROT_WRITE,
                    MAP_SHARED,
                    fd,
                    0,
                )
            };
            #[cfg(target_pointer_width = "32")]
            // SAFETY: fd is valid, size > 0, offset = 0, shared read/write mapping.
            let mapped = unsafe {
                mmap64(
                    ptr::null_mut(),
                    size,
                    PROT_READ | PROT_WRITE,
                    MAP_SHARED,
                    fd,
                    0,
                )
            };
            if mapped.is_null() || mapped as usize == MAP_FAILED {
                let errno = last_errno();
                // SAFETY: fd is exclusively owned here and closed on error before returning.
                unsafe {
                    let _ = close(fd);
                }
                return Err(FormaError::InvalidOperation {
                    reason: format!("memfd mmap failed (errno={errno})"),
                });
            }
            Ok(Self {
                fd,
                ptr: mapped.cast::<u8>(),
                len: size,
            })
        }

        /// Converts packed RGBA8 `[R, G, B, A]` pixels to little-endian `WL_SHM_FORMAT_ARGB8888` `[B, G, R, A]`.
        pub(crate) fn write_argb8888_from_rgba(&mut self, rgba: &[u8]) -> Result<(), FormaError> {
            if rgba.len() != self.len || !self.len.is_multiple_of(4) {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "Wayland SHM pixel length mismatch (got {}, expected {})",
                        rgba.len(),
                        self.len
                    ),
                });
            }
            if self.ptr.is_null() {
                return Err(FormaError::InvalidOperation {
                    reason: "Wayland SHM mapping is null".to_owned(),
                });
            }
            // SAFETY: self exclusively owns the valid mmap region of length self.len until Drop.
            let dst = unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) };
            let (dst_pixels, _) = dst.as_chunks_mut::<4>();
            let (src_pixels, _) = rgba.as_chunks::<4>();
            for (out_px, in_px) in dst_pixels.iter_mut().zip(src_pixels) {
                out_px[0] = in_px[2];
                out_px[1] = in_px[1];
                out_px[2] = in_px[0];
                out_px[3] = in_px[3];
            }
            Ok(())
        }

        /// Underlying memfd descriptor for `SCM_RIGHTS` transfer.
        #[must_use]
        pub(crate) fn raw_fd(&self) -> i32 {
            self.fd
        }

        /// Mapped byte length.
        #[must_use]
        pub(crate) fn byte_len(&self) -> usize {
            self.len
        }
    }

    impl Drop for ShmMemfd {
        fn drop(&mut self) {
            // SAFETY: ptr/len and fd are exclusively owned by ShmMemfd and released exactly once.
            unsafe {
                if !self.ptr.is_null() && self.len > 0 {
                    let _ = munmap(self.ptr.cast::<c_void>(), self.len);
                    self.ptr = ptr::null_mut();
                }
                if self.fd >= 0 {
                    let _ = close(self.fd);
                    self.fd = -1;
                }
            }
        }
    }
}
