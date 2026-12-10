//! AppKit 绑定:全部 `unsafe` 集中于此模块(ADR-008 边界)。
//!
//! 本模块只做「创建/查询/提交」三类薄封装,不含任何布局或业务逻辑;
//! 安全层(surface)只以安全函数调用这里。

use forma_kernel::{CommandItem, CommandTree, FilePickerRequest, FormaError};
use objc2::AllocAnyThread;
use objc2::MainThreadMarker;
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2::sel;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent, NSEventMask,
    NSEventModifierFlags, NSEventType, NSImage, NSImageScaling, NSImageView, NSMenu, NSMenuItem,
    NSModalResponseOK, NSOpenPanel, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowStyleMask,
};
use objc2_core_foundation::CGSize;
use objc2_foundation::{NSData, NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize, NSString};
use objc2_quartz_core::CAMetalLayer;

/// 弹一次原生打开面板并返回选中的文件路径(取消/失败返回空表)。
pub(crate) fn run_open_panel(mtm: MainThreadMarker, req: &FilePickerRequest) -> Vec<String> {
    let panel = NSOpenPanel::openPanel(mtm);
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
        .collect()
}

/// 解析 "Cmd+X" 形式快捷键:(键等价字符,Command 修饰);其他前缀暂不支持
/// 返回 None(E-M12m §2.3 仅 Cmd;Ctrl 等平台差异映射属后续里程碑)。
fn parse_shortcut(shortcut: &str) -> Option<(String, bool)> {
    let (prefix, key) = shortcut.split_once('+')?;
    if prefix != "Cmd" || key.is_empty() || key.len() > 1 {
        return None;
    }
    Some((key.to_uppercase(), true))
}

/// 递归构造菜单项;depth 超过 [`forma_kernel::MAX_MENU_DEPTH`] 截断
/// (E-M12m §2.1 守护)。selector `formaCommand:` 经响应链上抛,E-M12n 落自定义
/// target 类前是无害 no-op。
fn build_items_into(mtm: MainThreadMarker, menu: &NSMenu, items: &[CommandItem], depth: u32) {
    if depth >= forma_kernel::MAX_MENU_DEPTH {
        return;
    }
    for item in items {
        // # Safety:sel!(formaCommand:) 是编译期常量选择器,满足契约。
        let mi = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(&item.label),
                Some(sel!(formaCommand:)),
                &NSString::from_str(""),
            )
        };
        mi.setEnabled(item.enabled);
        if let Some(shortcut) = &item.shortcut
            && let Some((key, _)) = parse_shortcut(shortcut)
        {
            mi.setKeyEquivalent(&NSString::from_str(&key));
            mi.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
        }
        if !item.children.is_empty() {
            let submenu =
                NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&item.label));
            submenu.setAutoenablesItems(false);
            build_items_into(mtm, &submenu, &item.children, depth + 1);
            mi.setSubmenu(Some(&submenu));
        }
        menu.addItem(&mi);
    }
}

/// 构造应用主菜单(E-M12m §2.3):结构/标签/可用态/快捷键真实同步;
/// 动作分发(自定义 target 类)属 E-M12n。
pub(crate) fn build_menu(mtm: MainThreadMarker, tree: &CommandTree) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(&tree.root_label));
    menu.setAutoenablesItems(false);
    build_items_into(mtm, &menu, &tree.items, 0);
    menu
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
    window.setTitle(&NSString::from_str(title));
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

pub(crate) fn show_png(
    view: &NSImageView,
    window: &NSWindow,
    png: &[u8],
) -> Result<(), FormaError> {
    fit_view_to_content(view, window);
    let data = NSData::with_bytes(png);
    // SAFETY: initWithData: 返回可能为 nil(解码失败),以 Option 承接,不假设非空。
    let image = NSImage::initWithData(NSImage::alloc(), &data).ok_or_else(|| {
        FormaError::CapabilityDenied {
            extension: "shell".to_owned(),
            reason: "NSImage 解码 PNG 失败".to_owned(),
        }
    })?;
    view.setImage(Some(&image));
    window.display();
    Ok(())
}

pub(crate) fn event_type(event: &NSEvent) -> NSEventType {
    event.r#type()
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

pub(crate) fn window_visible(window: &NSWindow) -> bool {
    window.isVisible()
}

pub(crate) fn window_close(window: &NSWindow) {
    window.close();
}

pub(crate) fn window_set_title(window: &NSWindow, title: &str) {
    window.setTitle(&NSString::from_str(title));
}

/// 读取 NSWorkspace 无障碍偏好快照(E-M12l §2.1):三开关同步读取,主线程调用。
pub(crate) fn read_accessibility_snapshot(
    _mtm: objc2::MainThreadMarker,
) -> crate::bridge::SignalSnapshot {
    use objc2_app_kit::NSWorkspace;
    let workspace = NSWorkspace::sharedWorkspace();
    crate::bridge::SignalSnapshot {
        contrast: workspace.accessibilityDisplayShouldIncreaseContrast(),
        reduce_motion: workspace.accessibilityDisplayShouldReduceMotion(),
        reduce_transparency: workspace.accessibilityDisplayShouldReduceTransparency(),
    }
}
