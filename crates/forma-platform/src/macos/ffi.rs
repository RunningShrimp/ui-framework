//! AppKit 绑定:全部 `unsafe` 集中于此模块(ADR-008 边界)。
//!
//! 本模块只做「创建/查询/提交」三类薄封装,不含任何布局或业务逻辑;
//! 安全层(surface)只以安全函数调用这里。

#![allow(unsafe_code)]
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use forma_kernel::{
    CommandItem, CommandTree, FileDialogRequest, FilePickerRequest, FormaError, KeyModifiers,
    PixelBuffer, PointerButton,
};
use forma_runtime::{AxAction, ImeCursorRect, ImeEvent};
use objc2::AllocAnyThread;
use objc2::MainThreadMarker;
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibilityElement, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType,
    NSBitmapFormat, NSBitmapImageRep, NSDeviceRGBColorSpace, NSEvent, NSEventMask,
    NSEventModifierFlags, NSEventType, NSImage, NSImageScaling, NSImageView, NSMenu, NSMenuItem,
    NSModalResponseOK, NSOpenPanel, NSPasteboard, NSPasteboardTypeString, NSView,
    NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindow, NSWindowStyleMask,
};
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::CAMetalLayer;

use crate::ImeBridgeState;

struct MenuTable {
    next_tag: isize,
    entries: BTreeMap<isize, (u64, String)>,
}

impl MenuTable {
    const fn new() -> Self {
        Self {
            next_tag: 0,
            entries: BTreeMap::new(),
        }
    }
}

thread_local! {
    static MENU_COMMANDS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static MENU_TABLE: RefCell<MenuTable> = const { RefCell::new(MenuTable::new()) };
    static AX_ACTIONS: RefCell<Vec<(u64, AxAction)>> = const { RefCell::new(Vec::new()) };
    static IME_STATE: RefCell<ImeBridgeState> = const { RefCell::new(ImeBridgeState::new()) };
    static IME_EVENTS: RefCell<Vec<ImeEvent>> = const { RefCell::new(Vec::new()) };
}

pub(crate) struct FormaAxElementIvars {
    node_id: Cell<u64>,
}

define_class!(
    #[unsafe(super = NSAccessibilityElement)]
    #[thread_kind = MainThreadOnly]
    #[ivars = FormaAxElementIvars]
    #[name = "FormaAxElement"]
    pub(crate) struct FormaAxElement;

    impl FormaAxElement {
        #[unsafe(method(accessibilityPerformPress))]
        fn accessibility_perform_press(&self) -> bool {
            let node_id = self.ivars().node_id.get();
            AX_ACTIONS.with(|queue| {
                let Ok(mut q) = queue.try_borrow_mut() else {
                    return false;
                };
                q.push((node_id, AxAction::Press));
                true
            })
        }
    }
);

impl FormaAxElement {
    pub(crate) fn new(mtm: MainThreadMarker, node_id: u64) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(FormaAxElementIvars {
            node_id: Cell::new(node_id),
        });
        // SAFETY: NSAccessibilityElement inherits NSObject init; ivars are initialized above on main thread.
        unsafe { msg_send![super(this), init] }
    }
}

/// 排空 VoiceOver 反向动作回调队列。
pub(crate) fn take_ax_actions() -> Vec<(u64, AxAction)> {
    AX_ACTIONS.with(|queue| std::mem::take(&mut *queue.borrow_mut()))
}

/// 更新 macOS IME 候选窗光标矩形。
pub(crate) fn set_ime_cursor_rect(rect: ImeCursorRect) {
    IME_STATE.with(|s| s.borrow_mut().set_cursor_rect(rect));
}

/// 排空 macOS IME 预编辑/提交/取消事件队列。
pub(crate) fn take_ime_events() -> Vec<ImeEvent> {
    IME_EVENTS.with(|q| std::mem::take(&mut *q.borrow_mut()))
}

/// 读取系统剪贴板纯文本（`NSPasteboard::generalPasteboard`，仅限主线程）。
#[allow(dead_code)]
pub(crate) fn read_pasteboard_text(_mtm: MainThreadMarker) -> Option<String> {
    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: NSPasteboardTypeString is an immutable AppKit global string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    pasteboard
        .stringForType(string_type)
        .map(|s| s.to_string())
        .filter(|s| s.len() <= forma_kernel::MAX_CLIPBOARD_BYTES)
}

/// 写入系统剪贴板纯文本（强制 `<= 4 MiB` 校验，仅限主线程）。
#[allow(dead_code)]
pub(crate) fn write_pasteboard_text(_mtm: MainThreadMarker, text: &str) -> Result<(), FormaError> {
    crate::guard_clipboard_write(true, text)?;
    let pasteboard = NSPasteboard::generalPasteboard();
    let _ = pasteboard.clearContents();
    // SAFETY: NSPasteboardTypeString is an immutable AppKit global string constant.
    let string_type = unsafe { NSPasteboardTypeString };
    if pasteboard.setString_forType(&NSString::from_str(text), string_type) {
        Ok(())
    } else {
        Err(FormaError::InvalidOperation {
            reason: "NSPasteboard setString failed".to_owned(),
        })
    }
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "FormaMenuTarget"]
    pub(crate) struct FormaMenuTarget;

    impl FormaMenuTarget {
        #[unsafe(method(formaCommand:))]
        fn forma_command(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            if tag < 0 {
                return;
            }
            let command_id = MENU_TABLE.with(|table| {
                table
                    .try_borrow()
                    .ok()
                    .and_then(|t| t.entries.get(&tag).map(|(_, id)| id.clone()))
            });
            if let Some(id) = command_id {
                MENU_COMMANDS.with(|queue| {
                    if let Ok(mut q) = queue.try_borrow_mut() {
                        q.push(id);
                    }
                });
            }
        }
    }
);

impl FormaMenuTarget {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        unsafe { msg_send![this, init] }
    }
}

/// 排空已触发的原生菜单命令 ID。
pub(crate) fn take_menu_commands() -> Vec<String> {
    MENU_COMMANDS.with(|queue| std::mem::take(&mut *queue.borrow_mut()))
}

/// 弹一次原生打开面板并返回选中的文件路径(取消/失败返回空表)。
pub(crate) fn run_open_panel(mtm: MainThreadMarker, req: &FilePickerRequest) -> Vec<String> {
    let dialog_req = FileDialogRequest {
        title: String::from("Open"),
        allow_multiple: req.allow_multiple,
        extensions: Vec::new(),
    };
    run_open_panel_dialog(mtm, &dialog_req)
}

/// 弹一次带标题与扩展名过滤的原生 `NSOpenPanel`（取消/失败返回空表）。
pub(crate) fn run_open_panel_dialog(mtm: MainThreadMarker, req: &FileDialogRequest) -> Vec<String> {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setTitle(Some(&NSString::from_str(&req.title)));
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(req.allow_multiple);
    let response = panel.runModal();
    if response != NSModalResponseOK {
        return Vec::new();
    }
    let urls = panel.URLs();
    urls.iter()
        .filter_map(|url| url.path().map(|path| path.to_string()))
        .map(|path| {
            std::fs::canonicalize(&path)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or(path)
        })
        .filter(|path| {
            req.extensions.is_empty()
                || std::path::Path::new(path)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        req.extensions
                            .iter()
                            .map(|allowed| allowed.trim_start_matches('.'))
                            .any(|allowed| allowed.eq_ignore_ascii_case(ext))
                    })
        })
        .collect()
}

/// 解析如 `"Cmd+S"`、`"Cmd+Shift+Z"`、`"Ctrl+K"`、`"Alt+Enter"` 的快捷键字符串为
/// `(键等价字符, NSEventModifierFlags)`。
///
/// AppKit 会把大写 `keyEquivalent` 隐式视为包含 Shift，因此字母键统一规范化为小写，
/// 仅在显式出现 `Shift` 修饰词时置位 `NSEventModifierFlags::Shift`。
pub(crate) fn parse_shortcut(shortcut: &str) -> Option<(String, NSEventModifierFlags)> {
    let mut parts: Vec<&str> = shortcut.split('+').collect();
    if parts.len() < 2 {
        return None;
    }
    // 支持 `"Cmd++"` 等加号键写法（split 后末尾为 `["", ""]`）。
    let key_token = if parts.len() >= 3
        && parts[parts.len() - 1].is_empty()
        && parts[parts.len() - 2].is_empty()
    {
        parts.truncate(parts.len() - 2);
        "+"
    } else {
        parts.pop()?
    };
    if parts.is_empty() || key_token.is_empty() {
        return None;
    }
    let mut flags = NSEventModifierFlags::empty();
    for mod_token in parts {
        match mod_token.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "meta" | "super" => flags |= NSEventModifierFlags::Command,
            "shift" => flags |= NSEventModifierFlags::Shift,
            "ctrl" | "control" => flags |= NSEventModifierFlags::Control,
            "alt" | "option" | "opt" => flags |= NSEventModifierFlags::Option,
            _ => return None,
        }
    }
    if flags.is_empty() {
        return None;
    }
    let key_eq = match key_token.to_ascii_lowercase().as_str() {
        "enter" | "return" => String::from("\r"),
        "tab" => String::from("\t"),
        "esc" | "escape" => String::from("\u{1b}"),
        "space" => String::from(" "),
        "backspace" => String::from("\u{08}"),
        "delete" | "del" => String::from("\u{7f}"),
        _ if key_token.chars().count() == 1 => key_token.to_lowercase(),
        _ => return None,
    };
    Some((key_eq, flags))
}

/// 递归构造菜单项;depth 超过 [`forma_kernel::MAX_MENU_DEPTH`] 截断
/// (E-M12m §2.1 守护),并绑定真实 [`FormaMenuTarget`] 回调。
fn build_items_into(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    target: &FormaMenuTarget,
    window_id: u64,
    items: &[CommandItem],
    depth: u32,
) {
    if depth >= forma_kernel::MAX_MENU_DEPTH {
        return;
    }
    for item in items {
        // # Safety:sel!(formaCommand:) 是编译期常量选择器,与 FormaMenuTarget 匹配。
        let mi = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(&item.label),
                Some(sel!(formaCommand:)),
                &NSString::from_str(""),
            )
        };
        let tag = MENU_TABLE.with(|table| {
            let mut table = table.borrow_mut();
            let mut candidate = table.next_tag;
            while table.entries.contains_key(&candidate) {
                candidate = candidate.checked_add(1).unwrap_or(0);
            }
            table.next_tag = candidate.checked_add(1).unwrap_or(0);
            table
                .entries
                .insert(candidate, (window_id, item.id.clone()));
            candidate
        });
        mi.setTag(tag);
        // SAFETY: target 由 MacSurface 持有并在菜单存活期保持有效。
        unsafe {
            let obj: &AnyObject = target.as_ref();
            mi.setTarget(Some(obj));
        }
        mi.setEnabled(item.enabled);
        if let Some(shortcut) = &item.shortcut
            && let Some((key, mods)) = parse_shortcut(shortcut)
        {
            mi.setKeyEquivalent(&NSString::from_str(&key));
            mi.setKeyEquivalentModifierMask(mods);
        }
        if !item.children.is_empty() {
            let submenu =
                NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&item.label));
            submenu.setAutoenablesItems(false);
            build_items_into(mtm, &submenu, target, window_id, &item.children, depth + 1);
            mi.setSubmenu(Some(&submenu));
        }
        menu.addItem(&mi);
    }
}

/// 构造应用主菜单并绑定真实动作目标回调;仅替换指定窗口的旧菜单项。
pub(crate) fn build_menu(
    mtm: MainThreadMarker,
    target: &FormaMenuTarget,
    window_id: u64,
    tree: &CommandTree,
) -> Retained<NSMenu> {
    clear_menu_for_window(window_id);
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&tree.root_label));
    menu.setAutoenablesItems(false);
    build_items_into(mtm, &menu, target, window_id, &tree.items, 0);
    menu
}

/// 清理已关闭窗口在 `MENU_TABLE` 中注册的菜单命令映射。
pub(crate) fn clear_menu_for_window(window_id: u64) {
    MENU_TABLE.with(|table| {
        if let Ok(mut t) = table.try_borrow_mut() {
            t.entries.retain(|_, (owner, _)| *owner != window_id);
        }
    });
}

/// 取共享应用实例:常规激活策略 + 完成启动。
pub(crate) fn make_app(mtm: MainThreadMarker) -> Retained<NSApplication> {
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    app.activate();
    app.finishLaunching();
    app
}

/// `make_window` 的三件套返回(窗口 + 容器视图 + CPU 帧视图)。
pub(crate) type NativeWindowParts = (Retained<NSWindow>, Retained<NSView>, Retained<NSImageView>);

/// 建窗口:逻辑尺寸即内容尺寸,内容视图为 `NSImageView`(CPU 帧承载)。
pub(crate) fn make_window(
    mtm: MainThreadMarker,
    title: &str,
    width: f32,
    height: f32,
) -> Result<NativeWindowParts, FormaError> {
    if width < 1.0 || height < 1.0 {
        return Err(FormaError::InvalidOperation {
            reason: "窗口尺寸必须为正".to_owned(),
        });
    }
    let rect = NSRect {
        origin: NSPoint { x: 120.0, y: 120.0 },
        size: NSSize {
            width: width as f64,
            height: height as f64,
        },
    };
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    // SAFETY: alloc + init 配对;contentRect/style/backing 均为合法值,defer=false 立即分配后备缓冲。
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            mtm.alloc::<NSWindow>(),
            rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: `window` 由 `Retained<NSWindow>` 独占拥有;关闭 AppKit 遗留的关窗自动释放
    // 可避免 `close()` 后与 `Retained::drop` 发生双重释放 UB。
    unsafe { window.setReleasedWhenClosed(false) };
    window.setTitle(&NSString::from_str(title));
    window.setAcceptsMouseMovedEvents(true);
    // 内容容器:合成器背景(NSVisualEffectView)插在下层,图像视图在上层。
    let container = NSView::new(mtm);
    container.setFrame(NSRect {
        origin: NSPoint { x: 0.0, y: 0.0 },
        size: NSSize {
            width: width as f64,
            height: height as f64,
        },
    });
    let view = NSImageView::new(mtm);
    view.setImageScaling(NSImageScaling::ScaleNone);
    view.setFrame(NSRect {
        origin: NSPoint { x: 0.0, y: 0.0 },
        size: NSSize {
            width: width as f64,
            height: height as f64,
        },
    });
    container.addSubview(&view);
    window.setContentView(Some(&container));
    window.makeKeyAndOrderFront(None);
    Ok((window, container, view))
}

/// 建合成器背景视图:behindWindow 混合 + 常驻激活态(E-M12j §2.2)。
pub(crate) fn make_effect_view(
    mtm: MainThreadMarker,
    material: NSVisualEffectMaterial,
) -> Retained<NSVisualEffectView> {
    let view = NSVisualEffectView::new(mtm);
    view.setMaterial(material);
    view.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    view.setState(NSVisualEffectState::Active);
    view
}

/// 给视图加圆角(wantsLayer + CALayer.cornerRadius,E-M12j §2.2)。
pub(crate) fn set_rounded(view: &NSView, radius: f32) {
    view.setWantsLayer(true);
    if let Some(layer) = view.layer() {
        layer.setCornerRadius(radius as f64);
        layer.setMasksToBounds(true);
    }
}

// M5b 集成前仅测试消费(MacSurface 分派在 M5b 下一切片接线),dead_code 在此显式留痕。
#[allow(dead_code)]
/// 造 CAMetalLayer(GPU M5b §5):像素格式交 wgpu 协商,这里只定 drawable 尺寸。
pub(crate) fn make_metal_layer(width: f64, height: f64) -> Retained<CAMetalLayer> {
    let layer = CAMetalLayer::new();
    layer.setDrawableSize(CGSize::new(width, height));
    layer
}

#[allow(dead_code)]
/// 把金属层挂到视图(与 [`set_rounded`] 同型:setLayer + wantsLayer)。
pub(crate) fn attach_layer(view: &NSView, layer: &CAMetalLayer) {
    view.setLayer(Some(layer));
    view.setWantsLayer(true);
}

#[allow(dead_code)]
/// 取层内部指针地址(仅供 `GpuSurfaceSource` 一次性取用;生命周期由持有方保活)。
pub(crate) fn layer_ptr(layer: &CAMetalLayer) -> u64 {
    // SAFETY: 只读借用转裸指针取地址,不 deref。
    let ptr: *const CAMetalLayer = layer as *const CAMetalLayer;
    ptr.cast::<core::ffi::c_void>() as u64
}

/// 将 `MacWindow` 持有的 `CAMetalLayer` 安全挂接到 `GpuWindowBackend`。
#[cfg(feature = "gpu")]
pub(crate) fn attach_gpu_window(
    layer: &Retained<CAMetalLayer>,
    width: u16,
    height: u16,
) -> Result<forma_render::GpuWindowBackend, FormaError> {
    let source = forma_render::GpuSurfaceSource::from_apple_calayer(layer_ptr(layer));
    // SAFETY: `layer` 是 `MacWindow` 持有的存活 `Retained<CAMetalLayer>`;
    // `MacWindow` 将 `gpu_backend` 声明在 `gpu_layer` 之前,且 `close()` 先清空 `gpu_backend`,
    // 确保层寿命严格覆盖 `wgpu::Surface`。
    unsafe { forma_render::GpuWindowBackend::attach(source, width, height) }
}

/// 取下一个事件(最多等待 `timeout_secs` 秒;超时返回 `None`)。
pub(crate) fn next_event(app: &NSApplication, timeout_secs: f64) -> Option<Retained<NSEvent>> {
    let date = NSDate::dateWithTimeIntervalSinceNow(timeout_secs);
    // SAFETY: NSDefaultRunLoopMode 是 AppKit 提供的全局常量,只读访问;调用线程为主线程。
    let mode = unsafe { NSDefaultRunLoopMode };
    app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&date), mode, true)
}

/// 把事件交给 AppKit 自身分发(窗口按钮/菜单等系统行为)。
pub(crate) fn send_event(app: &NSApplication, event: &NSEvent) {
    app.sendEvent(event);
}

/// 把 PNG 字节解码为 `NSImage` 并挂到图像视图,随即重绘窗口。
/// 让图像视图铺满窗口内容区(窗口 resize 后保持 1:1)。
pub(crate) fn fit_view_to_content(view: &NSImageView, window: &NSWindow) {
    // contentView 在窗口正常存在时恒为 Some;缺失时保持原 frame。
    if let Some(content) = window.contentView() {
        view.setFrame(content.bounds());
    }
}

/// 按缩放系数将逻辑尺寸换算为物理像素尺寸（非有限或非正缩放系数回退为 `1.0`）。
pub(crate) fn physical_dims(width: f32, height: f32, scale: f32) -> (f32, f32) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    ((width * s).round().max(1.0), (height * s).round().max(1.0))
}

/// 把帧像素尺寸换算为 AppKit `NSImage` 的逻辑点尺寸。
///
/// 在 `scale > 1.0` 且窗口尺寸有效时，按帧尺寸与逻辑窗口尺寸 / Retina 物理尺寸的
/// 曼哈顿距离判定帧 density：仅当帧严格更接近物理像素尺寸时除以 `scale` 以保持 2×
/// 清晰度；否则按逻辑 1× 原样提交，避免窗口实时缩小时 1× 帧被误除导致 ¼ 面积闪烁。
/// 非有限或非正缩放系数回退为 `1.0`。
pub(crate) fn image_size_points(
    px_w: u32,
    px_h: u32,
    win_w: u32,
    win_h: u32,
    scale: f32,
) -> (f64, f64) {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let (phys_w, phys_h) = physical_dims(win_w as f32, win_h as f32, s);
    let logical_dist =
        (f64::from(px_w) - f64::from(win_w)).abs() + (f64::from(px_h) - f64::from(win_h)).abs();
    let physical_dist =
        (f64::from(px_w) - f64::from(phys_w)).abs() + (f64::from(px_h) - f64::from(phys_h)).abs();
    let is_hidpi_frame = s > 1.0 && win_w > 0 && win_h > 0 && physical_dist < logical_dist;
    if is_hidpi_frame {
        (
            f64::from(px_w) / f64::from(s),
            f64::from(px_h) / f64::from(s),
        )
    } else {
        (f64::from(px_w), f64::from(px_h))
    }
}

/// 直接把 RGBA8 像素缓冲提交到 `NSImageView`(通过 `NSBitmapImageRep`,无逐帧 PNG 编解码)。
pub(crate) fn show_rgba(
    view: &NSImageView,
    window: &NSWindow,
    frame: &PixelBuffer,
    win_w: u32,
    win_h: u32,
    scale_factor: f32,
) -> Result<(), FormaError> {
    let expected = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| FormaError::InvalidOperation {
            reason: "RGBA 帧尺寸溢出".to_owned(),
        })?;
    if frame.width == 0 || frame.height == 0 || frame.rgba.len() < expected {
        return Err(FormaError::InvalidOperation {
            reason: "RGBA 帧缓冲尺寸不匹配".to_owned(),
        });
    }
    fit_view_to_content(view, window);
    let width = frame.width as isize;
    let height = frame.height as isize;
    let row_bytes = (frame.width as usize * 4) as isize;
    // SAFETY: planes 传 null 由 AppKit 分配自有像素缓冲; color space 常量为全局只读静态。
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bitmapFormat_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            core::ptr::null_mut(),
            width,
            height,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            NSBitmapFormat::AlphaNonpremultiplied,
            row_bytes,
            32,
        )
    }
    .ok_or_else(|| FormaError::CapabilityDenied {
        extension: "shell.macos".to_owned(),
        reason: "NSBitmapImageRep 分配失败".to_owned(),
    })?;
    let dst = rep.bitmapData();
    if dst.is_null() {
        return Err(FormaError::CapabilityDenied {
            extension: "shell.macos".to_owned(),
            reason: "NSBitmapImageRep 位图指针为空".to_owned(),
        });
    }
    let rep_width = rep.pixelsWide();
    let rep_height = rep.pixelsHigh();
    if rep_width != width || rep_height != height {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "NSBitmapImageRep 尺寸不匹配({rep_width}x{rep_height} != {width}x{height})"
            ),
        });
    }
    let row_bytes_usize = usize::try_from(row_bytes).map_err(|_| FormaError::InvalidOperation {
        reason: format!("NSBitmapImageRep row_bytes 非法({row_bytes})"),
    })?;
    let rep_stride = rep.bytesPerRow();
    let stride = usize::try_from(rep_stride).map_err(|_| FormaError::InvalidOperation {
        reason: format!("NSBitmapImageRep bytesPerRow 非法({rep_stride})"),
    })?;
    if stride < row_bytes_usize {
        return Err(FormaError::InvalidOperation {
            reason: format!(
                "NSBitmapImageRep bytesPerRow({stride}) < row_bytes({row_bytes_usize})"
            ),
        });
    }
    let dst_total =
        stride
            .checked_mul(frame.height as usize)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "NSBitmapImageRep 位图总字节数溢出".to_owned(),
            })?;
    if dst_total > isize::MAX as usize {
        return Err(FormaError::InvalidOperation {
            reason: "NSBitmapImageRep 位图总字节数超出 isize::MAX".to_owned(),
        });
    }
    for y in 0..frame.height as usize {
        let src_off = y * row_bytes_usize;
        let dst_off = y * stride;
        // SAFETY: 已校验 rep 尺寸匹配、`stride >= row_bytes`、`dst_total <= isize::MAX`
        // 且 `frame.rgba.len() >= expected`,逐行拷贝避免 AppKit 行填充越界或错位。
        unsafe {
            core::ptr::copy_nonoverlapping(
                frame.rgba[src_off..src_off + row_bytes_usize].as_ptr(),
                dst.add(dst_off),
                row_bytes_usize,
            );
        }
    }
    let (logical_w, logical_h) =
        image_size_points(frame.width, frame.height, win_w, win_h, scale_factor);
    let image = NSImage::initWithSize(
        NSImage::alloc(),
        NSSize {
            width: logical_w,
            height: logical_h,
        },
    );
    image.addRepresentation(&rep);
    view.setImage(Some(&image));
    window.display();
    Ok(())
}

pub(crate) fn event_type(event: &NSEvent) -> NSEventType {
    event.r#type()
}

pub(crate) fn event_window(event: &NSEvent, mtm: MainThreadMarker) -> Option<Retained<NSWindow>> {
    event.window(mtm)
}

pub(crate) fn set_layer_drawable_size(layer: &CAMetalLayer, width: f64, height: f64) {
    layer.setDrawableSize(CGSize::new(width, height));
}

#[cfg(feature = "gpu")]
pub(crate) fn set_layer_contents_scale(layer: &CAMetalLayer, scale: f64) {
    layer.setContentsScale(scale);
}

/// 若 `candidate` 为有限正数则采用之，否则采用有效 `fallback`，最终兜底 `1.0`。
pub(crate) fn resolve_scale_factor(candidate: f32, fallback: f32) -> f32 {
    if candidate.is_finite() && candidate > 0.0 {
        candidate
    } else if fallback.is_finite() && fallback > 0.0 {
        fallback
    } else {
        1.0
    }
}

pub(crate) fn window_backing_scale_raw(window: &NSWindow) -> f32 {
    window.backingScaleFactor() as f32
}

pub(crate) fn window_backing_scale(window: &NSWindow) -> f32 {
    resolve_scale_factor(window_backing_scale_raw(window), 1.0)
}

/// 窗口内坐标(原点左下,单位逻辑像素)。
pub(crate) fn event_point(event: &NSEvent) -> (f32, f32) {
    let p = event.locationInWindow();
    (p.x as f32, p.y as f32)
}

pub(crate) fn event_scroll_y(event: &NSEvent) -> f32 {
    event.scrollingDeltaY() as f32
}

pub(crate) fn event_key_chars(event: &NSEvent) -> Option<String> {
    event
        .characters()
        .or_else(|| event.charactersIgnoringModifiers())
        .map(|s| s.to_string())
}

pub(crate) fn event_key_chars_unmodified(event: &NSEvent) -> Option<String> {
    event.charactersIgnoringModifiers().map(|s| s.to_string())
}

pub(crate) fn event_key_code(event: &NSEvent) -> u16 {
    event.keyCode()
}

/// `Shift` 是否按下(Shift+Tab 反向遍历焦点)。
pub(crate) fn event_shift(event: &NSEvent) -> bool {
    event
        .modifierFlags()
        .contains(objc2_app_kit::NSEventModifierFlags::Shift)
}

/// 解析 AppKit 全部 4 个标准修饰键为跨端 [`KeyModifiers`]。
pub(crate) fn event_modifiers(event: &NSEvent) -> KeyModifiers {
    let flags = event.modifierFlags();
    let mut bits = KeyModifiers::NONE;
    if flags.contains(NSEventModifierFlags::Shift) {
        bits |= KeyModifiers::SHIFT;
    }
    if flags.contains(NSEventModifierFlags::Control) {
        bits |= KeyModifiers::CTRL;
    }
    if flags.contains(NSEventModifierFlags::Option) {
        bits |= KeyModifiers::ALT;
    }
    if flags.contains(NSEventModifierFlags::Command) {
        bits |= KeyModifiers::META;
    }
    KeyModifiers::from_bits(bits)
}

/// 解析 AppKit 鼠标事件按键为跨端 [`PointerButton`]。
pub(crate) fn event_button(event: &NSEvent) -> PointerButton {
    match event.r#type() {
        NSEventType::RightMouseDown
        | NSEventType::RightMouseUp
        | NSEventType::RightMouseDragged => PointerButton::Secondary,
        NSEventType::OtherMouseDown
        | NSEventType::OtherMouseUp
        | NSEventType::OtherMouseDragged => match event.buttonNumber() {
            2 => PointerButton::Middle,
            3 => PointerButton::Back,
            4 => PointerButton::Forward,
            _ => PointerButton::Middle,
        },
        _ => PointerButton::Primary,
    }
}

pub(crate) fn window_visible(window: &NSWindow) -> bool {
    window.isVisible()
}

pub(crate) fn window_miniaturized(window: &NSWindow) -> bool {
    window.isMiniaturized()
}

pub(crate) fn app_hidden(app: &NSApplication) -> bool {
    app.isHidden()
}

/// 通过 `NSAppearance` 检测应用当前有效外观是否为深色模式（主线程调用）。
pub(crate) fn is_dark_mode(mtm: MainThreadMarker) -> bool {
    use objc2_app_kit::{NSAppearanceNameAqua, NSAppearanceNameDarkAqua};
    let app = NSApplication::sharedApplication(mtm);
    let appearance = app.effectiveAppearance();
    // SAFETY: AppKit 外观名称常量为全局不可变 NSString。
    let (aqua, dark_aqua) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    let names = objc2_foundation::NSArray::from_slice(&[aqua, dark_aqua]);
    appearance
        .bestMatchFromAppearancesWithNames(&names)
        .map_or_else(
            || appearance.name().to_string().contains("Dark"),
            |matched| matched.to_string().contains("Dark"),
        )
}

pub(crate) fn window_is_key(window: &NSWindow) -> bool {
    window.isKeyWindow()
}

/// 配置单个 `FormaAxElement` 的 VoiceOver 层级与属性（集中 `unsafe` 于 `ffi.rs`）。
///
/// `accessibilityParent` 在 AppKit 中声明为 `@property (nullable, weak)`
/// （`NSAccessibilityProtocols.h` / `objc2-app-kit` `setAccessibilityParent:`），
/// 不会与容器持有的 `accessibilityChildren` 构成强引用环。
#[allow(clippy::too_many_arguments)]
pub(crate) fn configure_ax_element(
    el: &FormaAxElement,
    parent: &NSView,
    role: &str,
    label: &str,
    frame: NSRect,
    enabled: bool,
    focused: bool,
    selected: bool,
    value: Option<&str>,
    identifier: &str,
) {
    use objc2_app_kit::NSAccessibility;

    el.setAccessibilityRole(Some(&NSString::from_str(role)));
    el.setAccessibilityLabel(Some(&NSString::from_str(label)));
    el.setAccessibilityFrame(frame);
    // SAFETY: `NSAccessibilityElement.accessibilityParent` is declared weak in AppKit;
    // pointing to the owning container `NSView` establishes hierarchy without a retain cycle.
    unsafe {
        let parent_obj: &AnyObject = parent.as_ref();
        el.setAccessibilityParent(Some(parent_obj));
    }
    el.setAccessibilityEnabled(enabled);
    el.setAccessibilityFocused(focused);
    el.setAccessibilitySelected(selected);
    if let Some(val) = value
        && !val.is_empty()
    {
        let ns_val = NSString::from_str(val);
        // SAFETY: `ns_val` is a valid immutable `NSString` accepted by `accessibilityValue`
        // (`@property (nullable, strong) id`).
        unsafe {
            let val_obj: &AnyObject = ns_val.as_ref();
            el.setAccessibilityValue(Some(val_obj));
        }
    }
    el.setAccessibilityIdentifier(Some(&NSString::from_str(identifier)));
}

/// 发布 VoiceOver 焦点变更通知（`focused` 为 `None` 时投递到容器视图）。
pub(crate) fn post_ax_focus_changed(container: &NSView, focused: Option<&NSAccessibilityElement>) {
    use objc2_app_kit::{
        NSAccessibilityFocusedUIElementChangedNotification, NSAccessibilityPostNotification,
    };
    let target: &AnyObject = focused.map_or_else(|| container.as_ref(), AsRef::as_ref);
    // SAFETY: `NSAccessibilityFocusedUIElementChangedNotification` is an immutable AppKit
    // global constant; `target` is a live `NSView` or `NSAccessibilityElement` on the main thread.
    unsafe {
        NSAccessibilityPostNotification(target, NSAccessibilityFocusedUIElementChangedNotification);
    }
}

/// 发布 VoiceOver 布局/树变更通知到容器视图。
pub(crate) fn post_ax_layout_changed(container: &NSView) {
    use objc2_app_kit::{
        NSAccessibilityLayoutChangedNotification, NSAccessibilityPostNotification,
    };
    // SAFETY: `NSAccessibilityLayoutChangedNotification` is an immutable AppKit global
    // constant; `container` is a live `NSView` on the main thread.
    unsafe {
        let target: &AnyObject = container.as_ref();
        NSAccessibilityPostNotification(target, NSAccessibilityLayoutChangedNotification);
    }
}

/// 把元素数组安全挂载到窗口容器的无障碍子节点列表(集中 unsafe 于 ffi.rs)。
pub(crate) fn set_accessibility_children(
    container: &NSView,
    elements: &[Retained<objc2_app_kit::NSAccessibilityElement>],
) {
    use objc2_app_kit::NSAccessibility;
    use std::ops::Deref as _;
    if elements.is_empty() {
        // SAFETY: 主线程标记由调用方持有,AppKit 无障碍属性清空。
        unsafe { container.setAccessibilityChildren(None) };
        return;
    }
    let typed = objc2_foundation::NSArray::from_retained_slice(elements);
    // SAFETY: NSArray<AnyObject> 与 NSArray<NSAccessibilityElement> 同一 ObjC 类,
    // 元素均已构造为 NSAccessibilityElement 实例。
    let array: Retained<objc2_foundation::NSArray> = unsafe { Retained::cast_unchecked(typed) };
    // SAFETY: 主线程标记由调用方持有,AppKit 无障碍属性写入。
    unsafe { container.setAccessibilityChildren(Some(array.deref())) };
}

pub(crate) fn window_close(window: &NSWindow) {
    window.close();
}

pub(crate) fn window_set_title(window: &NSWindow, title: &str) {
    window.setTitle(&NSString::from_str(title));
    window.setAcceptsMouseMovedEvents(true);
}

/// 读取 NSWorkspace 无障碍偏好快照(E-M12l §2.1):三开关同步读取,主线程调用。
pub(crate) fn read_accessibility_snapshot(
    _mtm: objc2::MainThreadMarker,
) -> crate::macos::bridge::SignalSnapshot {
    use objc2_app_kit::NSWorkspace;
    let workspace = NSWorkspace::sharedWorkspace();
    crate::macos::bridge::SignalSnapshot {
        contrast: workspace.accessibilityDisplayShouldIncreaseContrast(),
        reduce_motion: workspace.accessibilityDisplayShouldReduceMotion(),
        reduce_transparency: workspace.accessibilityDisplayShouldReduceTransparency(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::{
        FormaAxElement, NSEventModifierFlags, configure_ax_element, image_size_points,
        parse_shortcut, post_ax_focus_changed, post_ax_layout_changed, resolve_scale_factor,
        set_accessibility_children, take_ax_actions,
    };
    use objc2::MainThreadMarker;
    use objc2::rc::{Retained, Weak, autoreleasepool};
    use objc2_app_kit::{NSAccessibility, NSAccessibilityElement, NSView};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

    #[test]
    fn parse_shortcut_keeps_cmd_letter_lowercase_without_implicit_shift() {
        assert_eq!(
            parse_shortcut("Cmd+S"),
            Some((String::from("s"), NSEventModifierFlags::Command))
        );
        assert_eq!(
            parse_shortcut("Cmd++"),
            Some((String::from("+"), NSEventModifierFlags::Command))
        );
    }

    #[test]
    fn parse_shortcut_supports_multi_modifiers_and_named_keys() {
        assert_eq!(
            parse_shortcut("Cmd+Shift+Z"),
            Some((
                String::from("z"),
                NSEventModifierFlags::Command | NSEventModifierFlags::Shift
            ))
        );
        assert_eq!(
            parse_shortcut("Ctrl+K"),
            Some((String::from("k"), NSEventModifierFlags::Control))
        );
        assert_eq!(
            parse_shortcut("Alt+Enter"),
            Some((String::from("\r"), NSEventModifierFlags::Option))
        );
        assert_eq!(
            parse_shortcut("Command+Option+Escape"),
            Some((
                String::from("\u{1b}"),
                NSEventModifierFlags::Command | NSEventModifierFlags::Option
            ))
        );
    }

    #[test]
    fn parse_shortcut_rejects_invalid_specs() {
        assert_eq!(parse_shortcut("S"), None);
        assert_eq!(parse_shortcut("Cmd+"), None);
        assert_eq!(parse_shortcut("Hyper+S"), None);
        assert_eq!(parse_shortcut("Cmd+UnknownKey"), None);
    }

    #[test]
    fn image_size_points_distinguishes_logical_1x_from_retina_2x_and_guards_scale() {
        // Logical 1x frame on a 2x Retina window fills the full window instead of shrinking to 1/4 area.
        assert_eq!(image_size_points(800, 600, 800, 600, 2.0), (800.0, 600.0));
        // Native 2x physical frame on a 2x Retina window scales down to crisp logical points.
        assert_eq!(image_size_points(1600, 1200, 800, 600, 2.0), (800.0, 600.0));
        // Fractional HiDPI physical frame matching rounded physical_dims divides by scale.
        assert_eq!(image_size_points(1200, 900, 800, 600, 1.5), (800.0, 600.0));
        // Frame larger than logical window at scale > 1.0 divides by scale (e.g. live shrink of 2x frame).
        assert_eq!(image_size_points(1600, 1200, 790, 600, 2.0), (800.0, 600.0));
        // Logical 1x frame during a live Retina window shrink stays at logical 1x (no 1/4 shrink flicker).
        assert_eq!(image_size_points(800, 600, 790, 590, 2.0), (800.0, 600.0));
        assert_eq!(image_size_points(800, 600, 799, 599, 2.0), (800.0, 600.0));
        assert_eq!(image_size_points(800, 600, 780, 590, 1.5), (800.0, 600.0));
        // Physical 1.5x frame during a live window shrink stays HiDPI.
        assert_eq!(image_size_points(1200, 900, 780, 590, 1.5), (800.0, 600.0));
        // Physical 2x frame during a live window grow stays HiDPI.
        assert_eq!(image_size_points(1600, 1200, 820, 610, 2.0), (800.0, 600.0));
        // Degenerate fractional rounding where physical_dims equals logical dims stays 1x.
        assert_eq!(image_size_points(1, 1, 1, 1, 1.4), (1.0, 1.0));
        // 1x display and degenerate window dimensions preserve pixel dimensions.
        assert_eq!(image_size_points(800, 600, 800, 600, 1.0), (800.0, 600.0));
        assert_eq!(image_size_points(1, 1, 0, 0, 2.0), (1.0, 1.0));
        // Invalid scale factors fall back to 1.0 without dividing.
        assert_eq!(image_size_points(800, 600, 800, 600, 0.0), (800.0, 600.0));
        assert_eq!(
            image_size_points(1600, 1200, 800, 600, 0.0),
            (1600.0, 1200.0)
        );
        assert_eq!(image_size_points(800, 600, 800, 600, -2.0), (800.0, 600.0));
        assert_eq!(
            image_size_points(1600, 1200, 800, 600, f32::NAN),
            (1600.0, 1200.0)
        );
        assert_eq!(
            image_size_points(1600, 1200, 800, 600, f32::INFINITY),
            (1600.0, 1200.0)
        );
    }

    #[test]
    fn resolve_scale_factor_prefers_candidate_then_fallback_then_one() {
        assert_eq!(resolve_scale_factor(2.0, 1.5), 2.0);
        assert_eq!(resolve_scale_factor(0.0, 2.0), 2.0);
        assert_eq!(resolve_scale_factor(f32::NAN, 1.5), 1.5);
        assert_eq!(resolve_scale_factor(-1.0, 0.0), 1.0);
    }

    #[test]
    fn configure_ax_element_sets_voiceover_properties_and_breaks_parent_cycle() {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let _ = take_ax_actions();
        let (weak_container, weak_child): (Weak<NSView>, Weak<NSAccessibilityElement>) =
            autoreleasepool(|_| {
                let container = NSView::new(mtm);
                let frame = NSRect::new(NSPoint::new(10.0, 20.0), NSSize::new(80.0, 32.0));
                let el = FormaAxElement::new(mtm, 42);
                configure_ax_element(
                    &el,
                    &container,
                    "AXButton",
                    "Save",
                    frame,
                    false,
                    true,
                    true,
                    Some("ready"),
                    "forma-ax-42",
                );

                let parent = el.accessibilityParent().expect("parent set");
                assert!(core::ptr::eq(
                    Retained::as_ptr(&parent).cast::<NSView>(),
                    Retained::as_ptr(&container)
                ));
                drop(parent);
                assert!(!el.isAccessibilityEnabled());
                assert!(el.isAccessibilityFocused());
                assert!(el.isAccessibilitySelected());
                let value = el
                    .accessibilityValue()
                    .expect("value set")
                    .downcast::<NSString>()
                    .expect("NSString value");
                assert_eq!(value.to_string(), "ready");
                assert_eq!(
                    el.accessibilityIdentifier().expect("id set").to_string(),
                    "forma-ax-42"
                );

                // Empty value leaves accessibilityValue unset.
                let empty_el = FormaAxElement::new(mtm, 43);
                configure_ax_element(
                    &empty_el,
                    &container,
                    "AXButton",
                    "Empty",
                    frame,
                    true,
                    false,
                    false,
                    Some(""),
                    "forma-ax-43",
                );
                assert!(empty_el.accessibilityValue().is_none());

                // accessibilityPerformPress forwards cleanly into AX_ACTIONS.
                // SAFETY: selector matches FormaAxElement's registered method.
                let pressed: bool = unsafe { objc2::msg_send![&el, accessibilityPerformPress] };
                assert!(pressed);
                assert_eq!(
                    take_ax_actions(),
                    vec![(42, forma_runtime::AxAction::Press)]
                );

                let base: Retained<NSAccessibilityElement> = Retained::into_super(el);
                let weak_container = Weak::from_retained(&container);
                let weak_child = Weak::from_retained(&base);

                set_accessibility_children(&container, &[base]);
                post_ax_layout_changed(&container);
                let children = container
                    .accessibilityChildren()
                    .expect("children attached");
                assert_eq!(children.len(), 1);
                drop(children);
                post_ax_focus_changed(&container, weak_child.load().as_deref());
                post_ax_focus_changed(&container, None);

                set_accessibility_children(&container, &[]);
                assert!(
                    container
                        .accessibilityChildren()
                        .is_none_or(|c| c.is_empty())
                );
                (weak_container, weak_child)
            });

        assert!(
            weak_child.load().is_none(),
            "AX child must deallocate cleanly after clearing children"
        );
        assert!(
            weak_container.load().is_none(),
            "Container view must deallocate cleanly without parent retain cycle"
        );
    }
}
