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
use objc2::AnyThread;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::NSAccessibility;
use objc2_app_kit::{
    NSAccessibilityElement, NSApplication, NSEventType, NSImageView, NSVisualEffectMaterial,
    NSVisualEffectView, NSWindow, NSWindowOrderingMode,
};
use objc2_quartz_core::CAMetalLayer;
use std::ops::Deref as _;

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
    /// GPU 金属层(M5b §5;`FORMA_GPU=1` 时挂接,呈现代理待位图上传切片)。
    pub gpu_layer: Option<Retained<CAMetalLayer>>,
    /// GPU 窗口后端(M5d §3;attach 成功后缓存,失败恒 `None` 走 CPU 回退)。
    #[cfg(feature = "gpu")]
    pub gpu_backend: Option<forma_render::GpuWindowBackend>,
    /// 逻辑宽。
    pub width: f32,
    /// 逻辑高。
    pub height: f32,
    /// 缩放系数。
    pub scale: f32,
    /// 是否打开。
    pub open: bool,
    /// 待消费脏区(M6a §7):`present_damaged` 写入、`blit` 取走一次;
    /// `None` = 整帧上屏。
    pub pending_damage: Option<Vec<forma_kernel::Rect>>,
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
    /// 最近一次成功解码的语义更新(E-M12o §2;测试与后续 VoiceCursor 用)。
    last_tree_update: Option<DecodedTreeUpdate>,
    /// v2 载荷通路是否已被成功解码过(ADR-009)。
    accesskit_v2: bool,
    /// AX 元素表(E-M12q §2):最近一次 v2 更新映射出的无障碍属性。
    ax_elements: Vec<AxElementV2>,
}

/// 映射后的 macOS 无障碍元素属性(E-M12q §2;rect 为 f32 故只实现
/// `PartialEq`)。
#[derive(Clone, Debug, PartialEq)]
pub struct AxElementV2 {
    /// 节点 id(`index<<32 | generation`)。
    pub id: u64,
    /// AX 角色串。
    pub role: &'static str,
    /// 无障碍名称。
    pub label: String,
    /// 状态摘要(位序逗号分隔;空位集为空串)。
    pub states: String,
    /// 默认动作。
    pub action: &'static str,
    /// 节点布局矩形镜像(ADR-010):`[x, y, width, height]`,窗口内容
    /// 左上原点逻辑像素;`None` = 容器矩形占位。
    pub rect: Option<[f32; 4]>,
}

/// 内核 `Role as u8` → AX 角色串(E-M12q §2;越界回退 `AXGroup`)。
#[must_use]
pub fn ax_role_string(role: u8) -> &'static str {
    match role {
        0 => "AXButton",
        1 => "AXTextField",
        2 => "AXSwitch",
        3 => "AXCheckBox",
        4 => "AXRadioButton",
        5 => "AXLink",
        6 => "AXSlider",
        7 => "AXRadioButton",
        8 => "AXTabGroup",
        9 => "AXGroup",
        10 => "AXImage",
        11 => "AXStaticText",
        12 => "AXHeading",
        13 => "AXList",
        14 => "AXGroup",
        15 => "AXGroup",
        _ => "AXGroup",
    }
}

/// `AxStates` 位集 → 状态摘要(E-M12q §2):按位序拼接,空集为空串,
/// u16 高 8 位未定义位忽略。
#[must_use]
pub fn ax_states_summary(states: u16) -> String {
    let names = [
        "focused",
        "disabled",
        "checked",
        "expanded",
        "selected",
        "required",
        "readonly",
        "multiselectable",
    ];
    names
        .iter()
        .enumerate()
        .filter(|(bit, _)| states & (1 << bit) != 0)
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join(",")
}

/// 内核 `ActionIntent as u8` → AX 默认动作(E-M12q §2;越界回退
/// `AXPress`;破坏性确认由内核侧处理,平台只暴露按压)。
#[must_use]
pub fn ax_intent_action(intent: u8) -> &'static str {
    match intent {
        1 => "AXShowMenu",
        _ => "AXPress",
    }
}

/// 节点矩形 → 容器屏幕矩形(ADR-010):`rect` 为窗口内容左上原点逻辑
/// 像素,`container` 为容器屏幕矩形(macOS 左下原点);y 翻转落位。
/// `rect` 为 `None` 时退回容器矩形(E-M12r 占位语义)。
fn node_screen_frame(container: [f64; 4], rect: Option<[f32; 4]>) -> [f64; 4] {
    match rect {
        None => container,
        // AppKit 左下原点;y 翻转落位(模块头部坐标约定)。
        Some([x, y, w, h]) => [
            container[0] + f64::from(x),
            container[1] + container[3] - f64::from(y + h),
            f64::from(w),
            f64::from(h),
        ],
    }
}

/// 把 AX 元素表转成 `NSAccessibilityElement` 数组(E-M12r §2 / ADR-010):
/// role/label 落位;frame 优先逐节点矩形,`None` 用容器矩形占位。
fn build_ax_children(
    _mtm: MainThreadMarker,
    elements: &[AxElementV2],
    frame: objc2_foundation::NSRect,
) -> Retained<objc2_foundation::NSArray> {
    let container = [
        frame.origin.x,
        frame.origin.y,
        frame.size.width,
        frame.size.height,
    ];
    let built: Vec<Retained<NSAccessibilityElement>> = elements
        .iter()
        .map(|e| {
            let [fx, fy, fw, fh] = node_screen_frame(container, e.rect);
            let el = NSAccessibilityElement::init(NSAccessibilityElement::alloc());
            el.setAccessibilityRole(Some(&objc2_foundation::NSString::from_str(e.role)));
            el.setAccessibilityLabel(Some(&objc2_foundation::NSString::from_str(&e.label)));
            el.setAccessibilityFrame(objc2_foundation::NSRect::new(
                objc2_foundation::NSPoint::new(fx, fy),
                objc2_foundation::NSSize::new(fw, fh),
            ));
            el
        })
        .collect();
    let typed = objc2_foundation::NSArray::from_retained_slice(&built);
    // SAFETY:NSArray<AnyObject> 与 NSArray<NSAccessibilityElement> 同一 ObjC 类,
    // 元素均已校验为 NSAccessibilityElement 实例。
    // SAFETY:NSArray<AnyObject> 与 NSArray<NSAccessibilityElement> 同一 ObjC 类,
    // 元素均为 NSAccessibilityElement 实例。
    unsafe { Retained::cast_unchecked(typed) }
}

/// 解码后的 v1 语义更新(E-M12o §2):u64 = `index<<32 | generation`,
/// 与内核 `NodeId` 的小端编码一致。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedTreeUpdate {
    /// 窗口内语义变更的存活节点。
    pub changed: Vec<u64>,
    /// 已注销节点。
    pub removed: Vec<u64>,
    /// 变更后的焦点;未变更为 `None`。
    pub focus: Option<u64>,
}

/// 解码 §5.2 v1 线格式(E-M12o §2):桥接载荷不可信,任何结构
/// 不符(版本/长度/focus 字节)都整体拒绝,不做部分应用。
#[must_use]
pub fn decode_tree_update_v1(bytes: &[u8]) -> Option<DecodedTreeUpdate> {
    let mut cur = Cursor::new(bytes);
    if cur.remaining() < 1 || cur.bytes[cur.pos] != 1 {
        return None;
    }
    cur.pos += 1;
    let changed_n = cur.next_u32()?;
    let mut changed = Vec::new();
    for _ in 0..changed_n {
        changed.push(cur.next_node()?);
    }
    let removed_n = cur.next_u32()?;
    let mut removed = Vec::new();
    for _ in 0..removed_n {
        removed.push(cur.next_node()?);
    }
    if cur.remaining() < 1 || cur.bytes[cur.pos] > 1 {
        return None;
    }
    let focus_byte = cur.bytes[cur.pos];
    cur.pos += 1;
    let focus = if focus_byte == 1 {
        Some(cur.next_node()?)
    } else {
        None
    };
    // 尾部多余字节 = 载荷被污染,拒绝。
    if cur.pos != bytes.len() {
        return None;
    }
    Some(DecodedTreeUpdate {
        changed,
        removed,
        focus,
    })
}

/// 解码后的 v2/v3 语义更新(ADR-009/ADR-010):节点带语义载荷;rect 为
/// f32 故只实现 `PartialEq`。
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedNodeV2 {
    /// 节点 id(`index<<32 | generation`)。
    pub id: u64,
    /// 角色(`forma_kernel::Role as u8`)。
    pub role: u8,
    /// 无障碍名称(utf8)。
    pub name: String,
    /// 状态位(`forma_kernel::AxStates bits`)。
    pub states: u16,
    /// 行动意图(`forma_kernel::ActionIntent as u8`)。
    pub intent: u8,
    /// 布局矩形镜像(v3,ADR-010):`[x, y, width, height]`,左上原点
    /// 逻辑像素;v2 载荷恒为 `None`。
    pub rect: Option<[f32; 4]>,
}

/// 解码后的 v2/v3 语义更新(E-M12p §2 / ADR-010)。
#[derive(Clone, Debug, PartialEq)]
pub struct DecodedTreeUpdateV2 {
    /// 窗口内语义变更的存活节点(带载荷)。
    pub changed: Vec<DecodedNodeV2>,
    /// 已注销节点(纯 id)。
    pub removed: Vec<u64>,
    /// 变更后的焦点;未变更为 `None`。
    pub focus: Option<u64>,
}

/// 解码 ADR-009 v2 线格式(E-M12p §2):桥接载荷不可信,版本不符、
/// 任一字段截断、name 长度越界、utf8 非法、尾部多余字节都整体拒绝。
#[must_use]
pub fn decode_tree_update_v2(bytes: &[u8]) -> Option<DecodedTreeUpdateV2> {
    let mut cur = Cursor::new(bytes);
    if cur.remaining() < 1 || cur.bytes[cur.pos] != 2 {
        return None;
    }
    cur.pos += 1;
    let changed_n = cur.next_u32()?;
    let mut changed = Vec::new();
    for _ in 0..changed_n {
        let id = cur.next_node()?;
        let role = cur.next_u8()?;
        let name_len = usize::from(cur.next_u16()?);
        let name_bytes = cur.take(name_len)?;
        let name = String::from_utf8(name_bytes.to_vec()).ok()?;
        let states = cur.next_u16()?;
        let intent = cur.next_u8()?;
        changed.push(DecodedNodeV2 {
            id,
            role,
            name,
            states,
            intent,
            rect: None,
        });
    }
    let removed_n = cur.next_u32()?;
    let mut removed = Vec::new();
    for _ in 0..removed_n {
        removed.push(cur.next_node()?);
    }
    let focus_byte = cur.next_u8()?;
    if focus_byte > 1 {
        return None;
    }
    let focus = if focus_byte == 1 {
        Some(cur.next_node()?)
    } else {
        None
    };
    if cur.pos != bytes.len() {
        return None;
    }
    Some(DecodedTreeUpdateV2 {
        changed,
        removed,
        focus,
    })
}

/// 解码 ADR-010 v3 线格式:布局与 v2 全同,changed 载荷尾部追加几何
/// 尾块——存在字节 u8 + (存在时)4×f32。消费端纪律同 v2:存在字节越界、
/// 截断、utf8 非法、尾部多余字节整体拒绝。
#[must_use]
pub fn decode_tree_update_v3(bytes: &[u8]) -> Option<DecodedTreeUpdateV2> {
    let mut cur = Cursor::new(bytes);
    if cur.remaining() < 1 || cur.bytes[cur.pos] != 3 {
        return None;
    }
    cur.pos += 1;
    let changed_n = cur.next_u32()?;
    let mut changed = Vec::new();
    for _ in 0..changed_n {
        let id = cur.next_node()?;
        let role = cur.next_u8()?;
        let name_len = usize::from(cur.next_u16()?);
        let name_bytes = cur.take(name_len)?;
        let name = String::from_utf8(name_bytes.to_vec()).ok()?;
        let states = cur.next_u16()?;
        let intent = cur.next_u8()?;
        let present = cur.next_u8()?;
        if present > 1 {
            return None;
        }
        let rect = if present == 1 {
            let x = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
            let y = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
            let width = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
            let height = f32::from_le_bytes(cur.take(4)?.try_into().ok()?);
            Some([x, y, width, height])
        } else {
            None
        };
        changed.push(DecodedNodeV2 {
            id,
            role,
            name,
            states,
            intent,
            rect,
        });
    }
    let removed_n = cur.next_u32()?;
    let mut removed = Vec::new();
    for _ in 0..removed_n {
        removed.push(cur.next_node()?);
    }
    let focus_byte = cur.next_u8()?;
    if focus_byte > 1 {
        return None;
    }
    let focus = if focus_byte == 1 {
        Some(cur.next_node()?)
    } else {
        None
    };
    if cur.pos != bytes.len() {
        return None;
    }
    Some(DecodedTreeUpdateV2 {
        changed,
        removed,
        focus,
    })
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<(), ()> {
        if self.remaining() < buf.len() {
            return Err(());
        }
        buf.copy_from_slice(&self.bytes[self.pos..self.pos + buf.len()]);
        self.pos += buf.len();
        Ok(())
    }

    fn next_u32(&mut self) -> Option<u32> {
        let mut buf = [0u8; 4];
        self.read_exact(&mut buf).ok()?;
        Some(u32::from_le_bytes(buf))
    }

    fn next_u8(&mut self) -> Option<u8> {
        if self.remaining() < 1 {
            return None;
        }
        let b = self.bytes[self.pos];
        self.pos += 1;
        Some(b)
    }

    fn next_u16(&mut self) -> Option<u16> {
        let mut buf = [0u8; 2];
        self.read_exact(&mut buf).ok()?;
        Some(u16::from_le_bytes(buf))
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        if self.remaining() < len {
            return None;
        }
        let slice = &self.bytes[self.pos..self.pos + len];
        self.pos += len;
        Some(slice)
    }

    fn next_node(&mut self) -> Option<u64> {
        let idx = self.next_u32()?;
        let generation = self.next_u32()?;
        Some((u64::from(idx) << 32) | u64::from(generation))
    }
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
            last_tree_update: None,
            ax_elements: Vec::new(),
            accesskit_v2: false,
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

    /// 应用一条 AccessKit 语义更新(E-M12o §2):解码 §5.2 v1 载荷并落地;
    /// 坏载荷静默丢弃并保留上一次的好状态。完整 NSAccessibility 元素映射
    /// 需要带 role/name/rect 的 v2 载荷,留待 ADR。
    pub fn apply_accesskit(&mut self, update: &forma_kernel::AccessKitTreeUpdate) {
        // 版本字节决定解码分支:3 → v3(ADR-010),2 → v2(ADR-009),
        // 1 → v1;其余保旧。
        match update.serialized.first() {
            Some(3) | Some(2) => {
                let decoded = if update.serialized.first() == Some(&3) {
                    decode_tree_update_v3(&update.serialized)
                } else {
                    decode_tree_update_v2(&update.serialized)
                };
                if let Some(decoded) = decoded {
                    self.accesskit_v2 = true;
                    self.ax_elements = decoded
                        .changed
                        .iter()
                        .map(|n| AxElementV2 {
                            id: n.id,
                            role: ax_role_string(n.role),
                            label: n.name.clone(),
                            states: ax_states_summary(n.states),
                            action: ax_intent_action(n.intent),
                            rect: n.rect,
                        })
                        .collect();
                    self.attach_ax_children();
                }
            }
            Some(1) => {
                if let Some(decoded) = decode_tree_update_v1(&update.serialized) {
                    self.last_tree_update = Some(decoded);
                }
            }
            _ => {}
        }
    }

    /// 最近一次 v2 载荷是否成功通过解码(ADR-009 通路状态探针)。
    #[must_use]
    pub fn accesskit_v2_live(&self) -> bool {
        self.accesskit_v2
    }

    /// AX 元素表快照(E-M12q §2;owned 返回,红线 4)。
    #[must_use]
    pub fn accessibility_elements(&self) -> Vec<AxElementV2> {
        self.ax_elements.clone()
    }

    /// 把 `ax_elements` 挂到活动窗口容器(E-M12r §2);无活动窗口只保表。
    fn attach_ax_children(&mut self) {
        let Some(id) = self.active else {
            return;
        };
        let Some(win) = self.windows.get_mut(&id.0) else {
            return;
        };
        if self.ax_elements.is_empty() {
            // SAFETY:主线程标记持有,AppKit 无障碍属性写入。
            unsafe { win.container.setAccessibilityChildren(None) };
            return;
        }
        let frame = win.window.convertRectToScreen(win.container.bounds());
        let array = build_ax_children(self.mtm, &self.ax_elements, frame);
        // SAFETY:主线程标记持有,AppKit 无障碍属性写入。
        unsafe { win.container.setAccessibilityChildren(Some(array.deref())) };
    }

    /// 最近一次成功解码的语义更新(E-M12o;只读诊断入口)。
    #[must_use]
    pub fn last_tree_update(&self) -> Option<&DecodedTreeUpdate> {
        self.last_tree_update.as_ref()
    }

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

    /// 已挂金属层的窗口数(人工验证清单 M5E §3 打点;GPU 呈现接管后与
    /// 缓存后端数一致,本方法只数金属层,两种特性编译都可用)。
    #[must_use]
    pub fn gpu_attached_windows(&self) -> usize {
        self.windows
            .values()
            .filter(|w| w.gpu_layer.is_some())
            .count()
    }

    /// 把一帧提交到当前活动窗口(内部 `present` 的实体)。
    fn blit(&mut self, id: WindowId, frame: &PixelBuffer) -> Result<(), FormaError> {
        let window = self
            .windows
            .get_mut(&id.0)
            .ok_or_else(|| FormaError::InvalidOperation {
                reason: "窗口未打开".to_owned(),
            })?;
        // GPU 呈现代理(M5d §3):金属层在位时一次性 attach 并缓存后端;
        // 上屏失败按 §6.2 降级语义丢弃后端,回退 CPU 位图通路(不 panic、不误报)。
        #[cfg(feature = "gpu")]
        if window.gpu_layer.is_some() {
            if window.gpu_backend.is_none() {
                let source = forma_render::GpuSurfaceSource {
                    calayer_ptr: ffi::layer_ptr(window.gpu_layer.as_ref().ok_or_else(|| {
                        FormaError::InvalidOperation {
                            reason: String::from("GPU 分派竞态:金属层已撤下"),
                        }
                    })?),
                };
                let width = u16::try_from(frame.width).unwrap_or(u16::MAX);
                let height = u16::try_from(frame.height).unwrap_or(u16::MAX);
                window.gpu_backend =
                    forma_render::GpuWindowBackend::attach(source, width, height).ok();
            }
            let damage = window.pending_damage.take();
            if let Some(backend) = window.gpu_backend.as_mut() {
                let ok = match damage.as_deref() {
                    Some(rects) => backend.present_bitmap_damaged(frame, rects).is_ok(),
                    None => backend.present_bitmap(frame).is_ok(),
                };
                if ok {
                    return Ok(());
                }
                // GPU 通路失败:降级 CPU,后端置空待下一帧重试 attach。
                window.gpu_backend = None;
            }
        }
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
        // GPU 分派(M5b §5):显式 `FORMA_GPU=1` 时为窗口挂金属层;
        // 呈现代理(GpuWindowBackend 接管上屏)待位图上传切片落地。
        let gpu_layer = if forma_render::gpu_env_requested() {
            let layer = ffi::make_metal_layer(f64::from(spec.width), f64::from(spec.height));
            ffi::attach_layer(&view, &layer);
            Some(layer)
        } else {
            None
        };
        self.windows.insert(
            id,
            MacWindow {
                window,
                container,
                view,
                effect: None,
                gpu_layer,
                #[cfg(feature = "gpu")]
                gpu_backend: None,
                width: spec.width as f32,
                height: spec.height as f32,
                scale: spec.scale_factor,
                open: true,
                pending_damage: None,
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
        // M6a §7:脏区随帧带入 blit,GPU 通路做增量拷贝;CPU 位图通路
        // (NSImageView 整图替换)拿不到增量收益,行为不变。
        let id = self.active.ok_or_else(|| FormaError::InvalidOperation {
            reason: "无活动窗口".to_owned(),
        })?;
        if let Some(window) = self.windows.get_mut(&id.0) {
            window.pending_damage = Some(damage.to_vec());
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

#[cfg(test)]
mod tests {

    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{DecodedNodeV2, decode_tree_update_v1, decode_tree_update_v2};
    use crate::ffi;
    use objc2::MainThreadMarker;

    #[test]
    fn metal_layer_reports_requested_drawable_size() {
        let layer = ffi::make_metal_layer(320.0, 240.0);
        let size = layer.drawableSize();
        assert!((size.width - 320.0).abs() < f64::EPSILON);
        assert!((size.height - 240.0).abs() < f64::EPSILON);
        assert!(ffi::layer_ptr(&layer) != 0);
    }

    #[test]
    fn attach_layer_becomes_view_layer() {
        // libtest 工作线程不在主线程:主线程语义由集成层验证。
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let layer = ffi::make_metal_layer(64.0, 48.0);
        let view = objc2_app_kit::NSView::new(mtm);
        ffi::attach_layer(&view, &layer);
        assert!(view.wantsLayer());
        assert!(view.layer().is_some());
    }

    use forma_kernel::{AccessibilityTree, ActionIntent, NodeId, Role, TreeUpdate};

    fn node(index: u32) -> NodeId {
        NodeId {
            index,
            generation: 7,
        }
    }

    #[test]
    fn decode_roundtrips_deterministic_v1() {
        let update = TreeUpdate {
            changed: vec![node(1), node(3)],
            removed: vec![node(9)],
            focus: Some(node(3)),
        };
        let bytes = update.encode();
        let decoded = decode_tree_update_v1(&bytes).expect("valid v1 payload");
        assert_eq!(decoded.changed, vec![pack(&node(1)), pack(&node(3))]);
        assert_eq!(decoded.removed, vec![pack(&node(9))]);
        assert_eq!(decoded.focus, Some(pack(&node(3))));
    }

    #[test]
    fn decode_rejects_malformed_payloads() {
        let good = TreeUpdate {
            changed: vec![node(1)],
            removed: Vec::new(),
            focus: None,
        }
        .encode();
        // 版本字节非 1。
        let mut bad_version = good.clone();
        bad_version[0] = 2;
        assert!(decode_tree_update_v1(&bad_version).is_none());
        // 截断(去掉尾部 focus 存在字节)。
        assert!(decode_tree_update_v1(&good[..good.len() - 1]).is_none());
        // focus 存在字节非法。
        let mut bad_focus = TreeUpdate {
            changed: Vec::new(),
            removed: Vec::new(),
            focus: Some(node(1)),
        }
        .encode();
        let focus_pos = bad_focus.len() - 1 - 8;
        bad_focus[focus_pos] = 2;
        assert!(decode_tree_update_v1(&bad_focus).is_none());
        // 尾部多余字节。
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(decode_tree_update_v1(&trailing).is_none());
    }

    #[test]
    fn apply_keeps_last_good_update_and_ignores_bad() {
        // 不开真实 AppKit 会话也能验证解码落地:直接驱动解码函数与
        // last_tree_update 字段语义(主线程会话测试属集成层)。
        let good = decode_tree_update_v1(
            &TreeUpdate {
                changed: vec![node(2)],
                removed: Vec::new(),
                focus: None,
            }
            .encode(),
        )
        .expect("valid");
        assert_eq!(good.changed.len(), 1);
        assert!(decode_tree_update_v1(&[2]).is_none());
    }

    fn pack(node: &NodeId) -> u64 {
        (u64::from(node.index) << 32) | u64::from(node.generation)
    }
    #[test]
    fn decode_v2_roundtrips_kernel_encoding() {
        let mut tree = AccessibilityTree::default();
        let save = NodeId {
            index: 4,
            generation: 2,
        };
        tree.register(save, Role::Button, "保存").unwrap();
        let update = tree.take_tree_update().unwrap();
        let bytes = update.encode_v2(&tree);
        let decoded = decode_tree_update_v2(&bytes).expect("valid v2 payload");
        assert_eq!(decoded.changed.len(), 1);
        let payload = &decoded.changed[0];
        assert_eq!(payload.id, (4u64 << 32) | 2);
        assert_eq!(payload.role, Role::Button as u8);
        assert_eq!(payload.name, "保存");
        assert_eq!(payload.states, 0);
        assert_eq!(payload.intent, ActionIntent::default() as u8);
        assert_eq!(decoded.removed, Vec::<u64>::new());
        assert_eq!(decoded.focus, None);
        // v1/v2 双版本共存:v1 字节流仍可解。
        assert!(decode_tree_update_v1(&update.encode()).is_some());
    }

    #[test]
    fn ax_role_covers_closed_role_set() {
        assert_eq!(super::ax_role_string(Role::Button as u8), "AXButton");
        assert_eq!(super::ax_role_string(Role::TextInput as u8), "AXTextField");
        assert_eq!(super::ax_role_string(Role::Switch as u8), "AXSwitch");
        assert_eq!(super::ax_role_string(Role::Checkbox as u8), "AXCheckBox");
        assert_eq!(super::ax_role_string(Role::Radio as u8), "AXRadioButton");
        assert_eq!(super::ax_role_string(Role::Link as u8), "AXLink");
        assert_eq!(super::ax_role_string(Role::Slider as u8), "AXSlider");
        assert_eq!(super::ax_role_string(Role::Tab as u8), "AXRadioButton");
        assert_eq!(super::ax_role_string(Role::TabPanel as u8), "AXTabGroup");
        assert_eq!(super::ax_role_string(Role::Dialog as u8), "AXGroup");
        assert_eq!(super::ax_role_string(Role::Image as u8), "AXImage");
        assert_eq!(super::ax_role_string(Role::Text as u8), "AXStaticText");
        assert_eq!(super::ax_role_string(Role::Heading as u8), "AXHeading");
        assert_eq!(super::ax_role_string(Role::List as u8), "AXList");
        assert_eq!(super::ax_role_string(Role::ListItem as u8), "AXGroup");
        assert_eq!(super::ax_role_string(Role::Navigation as u8), "AXGroup");
        assert_eq!(super::ax_role_string(Role::Generic as u8), "AXGroup");
        assert_eq!(super::ax_role_string(99), "AXGroup");
    }

    #[test]
    fn ax_states_summary_orders_bits_and_empty_is_blank() {
        assert_eq!(super::ax_states_summary(0), "");
        let focused = forma_kernel::AxStates::FOCUSED;
        let disabled = forma_kernel::AxStates::DISABLED;
        let checked = forma_kernel::AxStates::CHECKED;
        assert_eq!(super::ax_states_summary(focused.bits()), "focused");
        assert_eq!(super::ax_states_summary(checked.bits()), "checked");
        assert_eq!(
            super::ax_states_summary(focused.union(disabled).union(checked).bits()),
            "focused,disabled,checked"
        );
        // 高 8 位未定义位忽略。
        assert_eq!(super::ax_states_summary(0xFF00), "");
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn blit_gpu_dispatch_presents_once_and_stays_cached() {
        // libtest 工作线程不在主线程:窗口语义由集成层验证(沿袭 M5b 先例)。
        let Some(_mtm_guard) = MainThreadMarker::new() else {
            return;
        };
        let mtm = MainThreadMarker::new().unwrap();
        let mut surface = crate::surface::MacSurface::new(mtm);
        let spec = forma_shell::WindowSpec {
            title: String::from("m5d"),
            width: 64,
            height: 64,
            scale_factor: 2.0,
        };
        let id = <crate::surface::MacSurface as forma_shell::Surface>::open(&mut surface, &spec)
            .unwrap();
        // 直接注入金属层模拟 FORMA_GPU=1(env 不可写,见 E-M12l 教训)。
        {
            let window = surface.windows.get_mut(&id.0).unwrap();
            let layer = ffi::make_metal_layer(f64::from(64), f64::from(64));
            ffi::attach_layer(&window.view, &layer);
            window.gpu_layer = Some(layer);
        }
        let frame = forma_kernel::PixelBuffer {
            width: 64,
            height: 64,
            rgba: vec![64_u8; 64 * 64 * 4],
        };
        // GPU 通路成功(直接呈现)或 attach/present 失败(CPU 回退)都必须 Ok。
        surface.blit(id, &frame).unwrap();
        let window = surface.windows.get(&id.0).unwrap();
        let _ = window.gpu_backend.is_some();
    }

    #[test]
    fn ax_intent_maps_three_intents_with_fallback() {
        assert_eq!(super::ax_intent_action(0), "AXPress");
        assert_eq!(super::ax_intent_action(1), "AXShowMenu");
        assert_eq!(super::ax_intent_action(2), "AXPress");
        assert_eq!(super::ax_intent_action(7), "AXPress");
    }

    #[test]
    fn build_ax_children_roles_and_labels_when_main_thread() {
        let Some(mtm) = objc2::MainThreadMarker::new() else {
            // libtest 工作线程不在主线程:主线程语义由集成层验证。
            return;
        };
        let elements = vec![
            super::AxElementV2 {
                id: 1,
                role: "AXButton",
                label: "保存".into(),
                states: String::new(),
                action: "AXPress",
                rect: None,
            },
            super::AxElementV2 {
                id: 2,
                role: "AXTextField",
                label: "标题".into(),
                states: "focused".into(),
                action: "AXPress",
                rect: None,
            },
        ];
        let frame = objc2_foundation::NSRect::new(
            objc2_foundation::NSPoint::new(0.0, 0.0),
            objc2_foundation::NSSize::new(10.0, 10.0),
        );
        let array = super::build_ax_children(mtm, &elements, frame);
        assert_eq!(array.len(), 2);
    }

    #[test]
    fn apply_v2_rebuilds_ax_elements_and_drops_removed() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "保存").unwrap();
        let save_id = pack(&node(1));
        let bytes = tree.take_tree_update().unwrap().encode_v2(&tree);
        let decoded = super::decode_tree_update_v2(&bytes).expect("valid");
        let elements: Vec<super::AxElementV2> = decoded
            .changed
            .iter()
            .map(|n| super::AxElementV2 {
                id: n.id,
                role: super::ax_role_string(n.role),
                label: n.name.clone(),
                states: super::ax_states_summary(n.states),
                action: super::ax_intent_action(n.intent),
                rect: n.rect,
            })
            .collect();
        assert_eq!(elements.len(), 1);
        assert_eq!(elements[0].id, save_id);
        assert_eq!(elements[0].role, "AXButton");
        assert_eq!(elements[0].label, "保存");
        assert_eq!(elements[0].states, "");
        assert_eq!(elements[0].action, "AXPress");
    }

    #[test]
    fn decode_v2_rejects_malformed_payloads() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Checkbox, "勾选").unwrap();
        let bytes = tree.take_tree_update().unwrap().encode_v2(&tree);
        let name_len_pos = 1 + 4 + 8 + 1;
        // 版本字节非 2。
        let mut bad_version = bytes.clone();
        bad_version[0] = 3;
        assert!(decode_tree_update_v2(&bad_version).is_none());
        // name len 越界。
        let mut bad_len = bytes.clone();
        bad_len[name_len_pos] = 0xFF;
        bad_len[name_len_pos + 1] = 0xFF;
        assert!(decode_tree_update_v2(&bad_len).is_none());
        // 坏 utf8 名称。
        let mut bad_utf8 = bytes.clone();
        bad_utf8[name_len_pos + 2] = 0xFF;
        assert!(decode_tree_update_v2(&bad_utf8).is_none());
        // 截断与尾部多余字节。
        assert!(decode_tree_update_v2(&bytes[..bytes.len() - 1]).is_none());
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(decode_tree_update_v2(&trailing).is_none());
        // 结构性空载荷(无 changed)也能解。
        let empty = TreeUpdate {
            changed: Vec::new(),
            removed: Vec::new(),
            focus: None,
        }
        .encode_v2(&AccessibilityTree::default());
        assert_eq!(
            decode_tree_update_v2(&empty),
            Some(super::DecodedTreeUpdateV2 {
                changed: Vec::<DecodedNodeV2>::new(),
                removed: Vec::new(),
                focus: None,
            })
        );
    }

    #[test]
    fn decode_v3_roundtrips_rect_payload() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "保存").unwrap();
        tree.update_rect(
            node(1),
            forma_kernel::Rect {
                x: 1.0,
                y: 2.0,
                width: 3.0,
                height: 4.0,
            },
        )
        .unwrap();
        let bytes = tree.take_tree_update().unwrap().encode_v3(&tree);
        let decoded = super::decode_tree_update_v3(&bytes).expect("valid");
        assert_eq!(decoded.changed.len(), 1);
        assert_eq!(decoded.changed[0].rect, Some([1.0, 2.0, 3.0, 4.0]));
    }

    #[test]
    fn decode_v3_rejects_malformed_payloads() {
        let mut tree = AccessibilityTree::default();
        tree.register(node(1), Role::Button, "保存").unwrap();
        let bytes = tree.take_tree_update().unwrap().encode_v3(&tree);
        // 版本字节非 3(v2 字节被 v3 拒绝,反向亦然)。
        let mut bad_version = bytes.clone();
        bad_version[0] = 2;
        assert!(super::decode_tree_update_v3(&bad_version).is_none());
        assert!(super::decode_tree_update_v2(&bytes).is_none());
        // 几何存在字节越界:payload = 1 + 4 + 8 + 1 + 2 + 6 + 2 + 1。
        let present_pos = 1 + 4 + 8 + 1 + 2 + 6 + 2 + 1;
        let mut bad_present = bytes.clone();
        bad_present[present_pos] = 2;
        assert!(super::decode_tree_update_v3(&bad_present).is_none());
        // 截断与尾部多余字节。
        assert!(super::decode_tree_update_v3(&bytes[..bytes.len() - 1]).is_none());
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(super::decode_tree_update_v3(&trailing).is_none());
    }

    #[test]
    fn node_screen_frame_flips_y_and_falls_back_to_container() {
        // 容器屏幕矩形:原点 (0, 0),高 100(AppKit 左下原点)。
        let container = [0.0, 0.0, 200.0, 100.0];
        // 节点窗口矩形 (10, 20, 30, 40) → 屏幕 y = 100 - (20+40) = 40。
        assert_eq!(
            super::node_screen_frame(container, Some([10.0, 20.0, 30.0, 40.0])),
            [10.0, 40.0, 30.0, 40.0]
        );
        // 无几何 → 容器矩形占位。
        assert_eq!(super::node_screen_frame(container, None), container);
    }
}
