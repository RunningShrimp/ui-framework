//! GTK4 绑定(全部 `unsafe` 集中于此;ADR-008 受控破例)。
//!
//! 仅在 `gtk-ffi` feature 下编译:签名经 GTK4 文档核对(gtk_init/gtk_window_new
//! 均为无参;记录见 PHASE-5-SHELL-M7.7-E3 §3)。不引入 `gtk4`/`gtk-rs` crate:
//! 只做 extern 声明与类型检查,链接与运行由 E4/E7 的运行级阶段完成(GTK dev
//! 头文件与动态库在 CI/podman 环境不可用,`cargo check` 不链接故可过)。

#![allow(dead_code)] // capi 符号按平台表登记,部分暂无调用点

use std::ffi::{c_char, c_void};

/// GTK 部件句柄(不透明)。
pub type GtkWidget = c_void;
/// GTK 窗口句柄(不透明)。
pub type GtkWindow = c_void;

unsafe extern "C" {
    /// 初始化 GTK(无参;调用方负责 main loop)。
    pub fn gtk_init();

    /// 新建顶层窗口(无参,返回 `GtkWidget*`)。
    pub fn gtk_window_new() -> *mut GtkWidget;

    /// 设置窗口标题。
    pub fn gtk_window_set_title(window: *mut GtkWindow, title: *const c_char);

    /// 显示部件树。
    pub fn gtk_widget_show_all(widget: *mut GtkWidget);

    /// 进入 GTK 主循环(阻塞)。
    pub fn gtk_main();

    /// 退出 GTK 主循环。
    pub fn gtk_main_quit();
}
