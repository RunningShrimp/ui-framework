//! GTK4 / GDK4 / GLib 绑定(全部 `unsafe` 集中于此;ADR-008/018 受控破例)。
//!
//! 仅在 `target_os = "linux"` 且启用 `gtk` / `gtk-ffi` feature 时编译。
//! 已移除 GTK3 废弃符号 `gtk_main` / `gtk_main_quit`,改用 GTK4 `GApplication`、
//! `g_main_context_iteration`、`GdkMemoryTexture` 与 `GtkPicture`。
#![allow(unsafe_code)]
#![allow(dead_code)]

use std::ffi::{CString, c_char, c_int, c_void};
use std::ptr;

use forma_kernel::FormaError;
use forma_runtime::OpaqueWindowHandle;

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

/// `GDK_MEMORY_R8G8B8A8`(RGBA8 未预乘,与 FormaUI `PixelBuffer` 一致)。
pub const GDK_MEMORY_R8G8B8A8: c_int = 2;

/// GTK4 顶层窗口与内部 `GtkPicture` 的安全封装(不向外部暴露裸指针)。
#[derive(Debug)]
pub(crate) struct GtkWindowHandles {
    widget: *mut GtkWidget,
    picture: *mut GtkWidget,
}

impl GtkWindowHandles {
    /// 打开或挂接 GTK4 窗口并挂载 `GtkPicture`。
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
            return Err(FormaError::InvalidOperation {
                reason: "gtk_picture_new 返回空指针".to_owned(),
            });
        }
        if let Ok(c_title) = CString::new(title) {
            unsafe { gtk_window_set_title(widget, c_title.as_ptr()) };
        }
        unsafe {
            gtk_window_set_default_size(widget, width as i32, height as i32);
            gtk_window_set_child(widget, picture);
            gtk_window_present(widget);
        }
        Ok(Self { widget, picture })
    }

    /// 窗口是否可见。
    pub(crate) fn is_visible(&self) -> bool {
        unsafe { gtk_widget_get_visible(self.widget) != 0 }
    }

    /// 查询窗口当前像素尺寸。
    pub(crate) fn size(&self) -> (i32, i32) {
        unsafe {
            (
                gtk_widget_get_width(self.widget),
                gtk_widget_get_height(self.widget),
            )
        }
    }

    /// 更新窗口标题。
    pub(crate) fn set_title(&self, title: &str) {
        if let Ok(c_title) = CString::new(title) {
            unsafe { gtk_window_set_title(self.widget, c_title.as_ptr()) };
        }
    }

    /// 销毁窗口。
    pub(crate) fn destroy(&self) {
        unsafe { gtk_window_destroy(self.widget) };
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
    OpaqueWindowHandle::from_addr(ptr as usize)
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
    /// 释放 GObject 引用。
    pub fn g_object_unref(object: *mut c_void);
}

#[cfg_attr(feature = "gtk", link(name = "gio-2.0"))]
unsafe extern "C" {
    /// 创建 `GApplication`。
    pub fn g_application_new(application_id: *const c_char, flags: c_int) -> *mut GApplication;
}
