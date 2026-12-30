//! 事件、焦点与手势仲裁总线(规范 core-engine §2.2-4「事件、焦点与手势仲裁总线」)。
//!
//! 本模块落地 W3C `Capture → Target → Bubble` 三段派发(沿保留树祖先链)、
//! 传播控制(`stop_propagation` / `stop_immediate_propagation` / `prevent_default`)
//! 与 `InputSource::Agent` 合成输入的审批盾拦截(EI-07:审批盾确认按钮屏蔽
//! 一切 Agent/MCP 合成点击,拦截发生在派发之前,监听器不可观测)。
//!
//! 焦点管理器(Roving Tabindex / Focus Trap / Focus Restoration 栈,§2.2-4)
//! 与多点手势竞技场(Gesture Arena)随 M2+ 后续提交。
//!
//! `InputSource` 词汇对齐治理规范 EI-07 攻击模型(合成点击审批盾攻击 100% 拦截)。

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::rc::Rc;
use alloc::vec::Vec;

use crate::FormaError;
use crate::extension::{KeyModifiers, PointerButton};
use crate::id::NodeId;
use crate::tree::NodeArena;

/// Reused button enum (ADR-017: zero duplication with `extension::PointerButton`).
pub type MouseButton = PointerButton;

/// Pointer device class (`SPEC-V4-04-R1`; distinct from legacy `forma_runtime::PointerKind` phase).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum PointerKind {
    /// Mouse or trackpad pointer.
    #[default]
    Mouse,
    /// Touch contact point.
    Touch,
    /// Stylus or pen digitizer.
    Pen,
}

/// Lossless multimodal pointer/touch/stylus sample (`no_std`, `Copy`, flat owned).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct PointerSample {
    /// Stable pointer/finger/stylus identifier.
    pub pointer_id: u32,
    /// Hardware device class.
    pub kind: PointerKind,
    /// Triggering button, if any.
    pub button: Option<MouseButton>,
    /// Currently pressed button bitmask.
    pub buttons_mask: u16,
    /// Logical viewport X coordinate.
    pub x: f32,
    /// Logical viewport Y coordinate.
    pub y: f32,
    /// Normalized contact pressure (`0.0..=1.0`).
    pub pressure: f32,
    /// Horizontal stylus tilt in degrees (`-90.0..=90.0`).
    pub tilt_x: f32,
    /// Vertical stylus tilt in degrees (`-90.0..=90.0`).
    pub tilt_y: f32,
    /// Stylus barrel rotation in degrees (`[0.0, 360.0)`).
    pub twist: f32,
}

impl PointerSample {
    /// Sanitizes non-finite values to `0.0`, clamps `pressure` to `0.0..=1.0`, `tilt` to `-90..=90`,
    /// and wraps `twist` into `[0.0, 360.0)` using pure `core` math (`no_std`, no `f32::rem_euclid`).
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        if !self.x.is_finite() {
            self.x = 0.0;
        }
        if !self.y.is_finite() {
            self.y = 0.0;
        }
        self.pressure = if self.pressure.is_finite() {
            self.pressure.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.tilt_x = if self.tilt_x.is_finite() {
            self.tilt_x.clamp(-90.0, 90.0)
        } else {
            0.0
        };
        self.tilt_y = if self.tilt_y.is_finite() {
            self.tilt_y.clamp(-90.0, 90.0)
        } else {
            0.0
        };
        self.twist = if self.twist.is_finite() {
            let mut t = self.twist % 360.0;
            if t < 0.0 {
                t += 360.0;
            }
            if t >= 360.0 { 0.0 } else { t }
        } else {
            0.0
        };
        self
    }
}

/// Scroll/trackpad momentum phase (`SPEC-V4-04-R1`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum ScrollPhase {
    /// Gesture scroll began.
    Begin,
    /// Incremental scroll update.
    #[default]
    Update,
    /// User gesture ended.
    End,
    /// OS-driven inertia/momentum update.
    Momentum,
}

/// Two-axis scroll delta with phase (`no_std`, `Copy`).
///
/// Canonical sign convention across all platforms (matches DOM `WheelEvent`):
/// `+dx` = scroll right (viewport moves right / content shifts left);
/// `+dy` = scroll down (viewport moves down / content shifts up).
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct ScrollDelta {
    /// Horizontal delta in logical pixels (`+dx` = scroll right).
    pub dx: f32,
    /// Vertical delta in logical pixels (`+dy` = scroll down).
    pub dy: f32,
    /// Scroll gesture/momentum phase.
    pub phase: ScrollPhase,
}

/// Structured 4-modifier snapshot (`SPEC-V4-04-R1`; lossless conversion with `KeyModifiers`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub struct Modifiers {
    /// Shift modifier active.
    pub shift: bool,
    /// Control modifier active.
    pub ctrl: bool,
    /// Alt / Option modifier active.
    pub alt: bool,
    /// Meta / Command / Super modifier active.
    pub meta: bool,
}

impl Modifiers {
    /// All modifiers cleared.
    pub const NONE: Self = Self {
        shift: false,
        ctrl: false,
        alt: false,
        meta: false,
    };

    /// Losslessly packs booleans into [`KeyModifiers`].
    #[must_use]
    pub const fn to_key_modifiers(self) -> KeyModifiers {
        let mut bits = KeyModifiers::NONE;
        if self.shift {
            bits |= KeyModifiers::SHIFT;
        }
        if self.ctrl {
            bits |= KeyModifiers::CTRL;
        }
        if self.alt {
            bits |= KeyModifiers::ALT;
        }
        if self.meta {
            bits |= KeyModifiers::META;
        }
        KeyModifiers::from_bits(bits)
    }

    /// Losslessly unpacks [`KeyModifiers`] into structured booleans.
    #[must_use]
    pub const fn from_key_modifiers(m: KeyModifiers) -> Self {
        Self {
            shift: m.contains(KeyModifiers::SHIFT),
            ctrl: m.contains(KeyModifiers::CTRL),
            alt: m.contains(KeyModifiers::ALT),
            meta: m.contains(KeyModifiers::META),
        }
    }
}

impl From<KeyModifiers> for Modifiers {
    fn from(m: KeyModifiers) -> Self {
        Self::from_key_modifiers(m)
    }
}

impl From<Modifiers> for KeyModifiers {
    fn from(m: Modifiers) -> Self {
        m.to_key_modifiers()
    }
}

/// Cross-platform OS cursor icon (`ADR-017`: replaces `forma_runtime::modifier::CursorKind`).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum CursorIcon {
    /// Default arrow cursor.
    #[default]
    Default,
    /// Interactive hand/link cursor.
    Pointer,
    /// Text I-beam cursor.
    Text,
    /// Move / pan cursor.
    Move,
    /// Open-hand grabbable cursor.
    Grab,
    /// Closed-hand grabbing cursor.
    Grabbing,
    /// Operation not allowed cursor.
    NotAllowed,
    /// Horizontal resize cursor.
    ResizeHorizontal,
    /// Vertical resize cursor.
    ResizeVertical,
}

/// 监听表护栏上限(实现级护栏,防监听泄漏撑爆内存;满员拒绝新注册,
/// 返回 [`FormaError::ListenerLimitReached`],不作静默淘汰)。
pub const MAX_EVENT_LISTENERS: u32 = 4096;

/// 事件传播相位(DOM 同构三段模型;core-engine §2.2-4)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum EventPhase {
    /// 捕获段:自根向目标下行(仅严格祖先)。
    Capture,
    /// 目标段:命中节点自身。
    Target,
    /// 冒泡段:自目标父节点向根上行(仅严格祖先)。
    Bubble,
}

/// 输入来源(治理规范 EI-07:审批盾按来源仲裁,`Agent` 为不可信合成输入)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum InputSource {
    /// 人类真实硬件键鼠/触控。
    Human,
    /// AI 代理/MCP 注入的合成输入(审批盾命中即拦截)。
    Agent,
    /// 系统注入(IME、OS 偏好流等,core-engine §4.1 P0)。
    System,
}

/// 内核事件类型(DOM 同构常用集的闭式枚举,Flat Rust 原则:不做开放字符串)。
/// 前端层若需自定义事件,经扩展系统(§5.2)携带 `RiskTier` 走注册表分发。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum EventType {
    /// 单击/合成点击(审批盾攻击向量,EI-07)。
    Click,
    /// 指针按下。
    PointerDown,
    /// 指针抬起。
    PointerUp,
    /// 指针移动。
    PointerMove,
    /// 键盘按下。
    KeyDown,
    /// 键盘抬起。
    KeyUp,
    /// 文本输入(IME 提交后)。
    Input,
    /// 滚轮/滚动。
    Wheel,
}

/// 交互动作意图(platform-dlp §5.1 EI-07 / core-engine §5.2 语义原语)。
///
/// 破坏性意图节点**禁止绑定默认 Enter/Space 提交**:内核 P0 直接拦截键盘激活,
/// 只允许显式指针点击进入宿主确认/撤销流程;这对应 `ActionTrigger(intent)` 的
/// 内核级默认提交拦截。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Default)]
pub enum ActionIntent {
    /// 主操作(默认 Enter 可激活)。
    #[default]
    Primary,
    /// 次操作(默认 Enter 可激活)。
    Secondary,
    /// 破坏性操作(内核拦截默认 Enter/Space,需显式确认)。
    Destructive,
}

impl ActionIntent {
    /// 是否破坏性(内核默认提交拦截判定)。
    pub const fn is_destructive(self) -> bool {
        matches!(self, ActionIntent::Destructive)
    }
}

/// 键盘键位(P0 焦点遍历与激活的最小集合,core-engine §2.2-4)。
///
/// 平台后端把原生键值映射到本枚举;文本输入走 [`EventType::Input`],不在此列。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// Tab:焦点前进(Shift+Tab 反向)。
    Tab,
    /// Enter:激活当前焦点节点。
    Enter,
    /// Space:激活当前焦点节点。
    Space,
    /// Escape:取消/退出。
    Escape,
    /// 方向键上。
    ArrowUp,
    /// 方向键下。
    ArrowDown,
    /// 方向键左。
    ArrowLeft,
    /// 方向键右。
    ArrowRight,
    /// Home:文本编辑行首(文本 M8.2)。
    Home,
    /// End:文本编辑行尾(文本 M8.2)。
    End,
    /// Backspace:向前删除选区或前一个字素簇(ADR-021)。
    Backspace,
    /// Delete:向后删除选区或后一个字素簇(ADR-021)。
    Delete,
}

/// 监听器句柄(代际式 [`Copy`],红线 4:公共句柄一律 Copy 代际句柄)。
/// `generation` 与槽位代龄比对,过期句柄的移除为幂等 `false` 而非误删他人。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct ListenerId {
    /// 监听表槽位下标。
    pub index: u32,
    /// 槽位代龄:每轮复用 +1。
    pub generation: u32,
}

/// 传播状态(W3C 语义:`stop_propagation` 完成当前节点后终止;
/// `stop_immediate_propagation` 立即终止,连当前节点剩余监听器也跳过)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Propagation {
    Continue,
    StopAfterNode,
    StopNow,
}

/// 派发中的事件对象(监听器经 `&mut UiEvent` 控制传播与默认行为)。
pub struct UiEvent {
    event_type: EventType,
    source: InputSource,
    target: Option<NodeId>,
    phase: EventPhase,
    pointer_id: u32,
    pointer_sample: Option<PointerSample>,
    scroll_delta: Option<ScrollDelta>,
    modifiers: Modifiers,
    propagation: Propagation,
    default_prevented: bool,
}

impl UiEvent {
    /// 新事件(目标与相位由总线在派发途中写入)。
    #[must_use]
    pub fn new(event_type: EventType, source: InputSource) -> Self {
        Self {
            event_type,
            source,
            target: None,
            phase: EventPhase::Capture,
            pointer_id: 0,
            pointer_sample: None,
            scroll_delta: None,
            modifiers: Modifiers::NONE,
            propagation: Propagation::Continue,
            default_prevented: false,
        }
    }

    /// Sets the pointer identifier (`SPEC-V4-04-R1`).
    #[must_use]
    pub fn with_pointer_id(mut self, pointer_id: u32) -> Self {
        self.pointer_id = pointer_id;
        self
    }

    /// Attaches a multimodal [`PointerSample`] and syncs `pointer_id`.
    #[must_use]
    pub fn with_pointer_sample(mut self, sample: PointerSample) -> Self {
        self.pointer_id = sample.pointer_id;
        self.pointer_sample = Some(sample);
        self
    }

    /// Attaches a two-axis [`ScrollDelta`].
    #[must_use]
    pub fn with_scroll_delta(mut self, delta: ScrollDelta) -> Self {
        self.scroll_delta = Some(delta);
        self
    }

    /// Attaches the 4-modifier snapshot.
    #[must_use]
    pub fn with_modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    /// 指针标识(默认 `0`)。
    #[must_use]
    pub const fn pointer_id(&self) -> u32 {
        self.pointer_id
    }

    /// Attached multimodal pointer sample, if any.
    #[must_use]
    pub const fn pointer_sample(&self) -> Option<PointerSample> {
        self.pointer_sample
    }

    /// Attached two-axis scroll delta, if any.
    #[must_use]
    pub const fn scroll_delta(&self) -> Option<ScrollDelta> {
        self.scroll_delta
    }

    /// Attached modifier snapshot.
    #[must_use]
    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// 事件类型。
    #[must_use]
    pub const fn event_type(&self) -> EventType {
        self.event_type
    }

    /// 输入来源(监听器可据此区分人类/代理输入)。
    #[must_use]
    pub const fn source(&self) -> InputSource {
        self.source
    }

    /// 命中目标(派发途中始终为 `Some`)。
    #[must_use]
    pub const fn target(&self) -> Option<NodeId> {
        self.target
    }

    /// 当前传播相位(随派发推进变化)。
    #[must_use]
    pub const fn phase(&self) -> EventPhase {
        self.phase
    }

    /// 阻止默认行为(W3C `preventDefault`)。
    pub fn prevent_default(&mut self) {
        self.default_prevented = true;
    }

    /// 默认行为是否已被阻止。
    #[must_use]
    pub const fn default_prevented(&self) -> bool {
        self.default_prevented
    }

    /// 终止传播,但当前节点的剩余监听器仍执行(W3C `stopPropagation`)。
    pub fn stop_propagation(&mut self) {
        self.propagation = Propagation::StopAfterNode;
    }

    /// 立即终止传播,当前节点剩余监听器一并跳过(W3C `stopImmediatePropagation`)。
    pub fn stop_immediate_propagation(&mut self) {
        self.propagation = Propagation::StopNow;
    }
}

/// 监听器闭包类型(仅可观察/修改事件对象,不可触达树与总线,零重入风险)。
type ListenerFn = Rc<dyn Fn(&mut UiEvent)>;

/// 一次派发的结果报告(确定性:监听器计数与传播终止点可断言)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct DispatchReport {
    /// 实际执行的监听器个数(跨全部相位求和)。
    pub listeners_called: u32,
    /// 任一监听器调用了 [`UiEvent::prevent_default`]。
    pub default_prevented: bool,
    /// 传播被提前终止时,终止发生的 (节点, 相位);完整走完三段则为 `None`。
    pub stopped_at: Option<(NodeId, EventPhase)>,
}

/// 监听表代际槽。
struct ListenerSlot {
    node: NodeId,
    phase: EventPhase,
    event_type: EventType,
    callback: Option<ListenerFn>,
    generation: u32,
    alive: bool,
}

/// 事件、焦点与手势仲裁总线(本切片:三段派发 + 传播控制 + 审批盾)。
///
/// 监听表为代际槽表(红线 4:查询全量返回 `Copy` 值,无借用迭代器);
/// 派发按「收集匹配监听器快照 → 快照外逐个调用」两步走,监听器执行期间
/// 表结构可变但本次派发不可见(快照语义,类 DOM)。
pub struct EventBus {
    slots: Vec<ListenerSlot>,
    free: Vec<usize>,
    /// 按 `NodeId` 索引的存活监听槽位(保注册顺序,派发 O(链深 × 节点监听数))。
    node_listeners: BTreeMap<NodeId, Vec<usize>>,
    live_count: u32,
    shield_armed: bool,
    protected: BTreeSet<NodeId>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    /// 空总线(盾未武装,无保护节点)。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: Vec::new(),
            node_listeners: BTreeMap::new(),
            live_count: 0,
            shield_armed: false,
            protected: BTreeSet::new(),
        }
    }

    /// 存活监听器数(诊断用)。
    #[must_use]
    pub const fn listener_count(&self) -> u32 {
        self.live_count
    }

    /// 注册监听器,返回代际句柄;表满返回 [`FormaError::ListenerLimitReached`]。
    /// 同节点同相位同类型内按注册顺序执行(表序,确定性)。
    pub fn add_listener(
        &mut self,
        node: NodeId,
        event_type: EventType,
        phase: EventPhase,
        listener: impl Fn(&mut UiEvent) + 'static,
    ) -> Result<ListenerId, FormaError> {
        if self.live_count >= MAX_EVENT_LISTENERS {
            return Err(FormaError::ListenerLimitReached {
                limit: MAX_EVENT_LISTENERS,
            });
        }
        let callback: ListenerFn = Rc::new(listener);
        let id = if let Some(index) = self.free.pop() {
            let generation = self.slots[index].generation + 1;
            self.slots[index] = ListenerSlot {
                node,
                phase,
                event_type,
                callback: Some(callback),
                generation,
                alive: true,
            };
            self.node_listeners.entry(node).or_default().push(index);
            ListenerId {
                index: index as u32,
                generation,
            }
        } else {
            let index = self.slots.len();
            self.slots.push(ListenerSlot {
                node,
                phase,
                event_type,
                callback: Some(callback),
                generation: 1,
                alive: true,
            });
            self.node_listeners.entry(node).or_default().push(index);
            ListenerId {
                index: index as u32,
                generation: 1,
            }
        };
        self.live_count += 1;
        Ok(id)
    }

    /// 按句柄移除监听器。句柄过期(代龄不符或已移除)返回 `false`,
    /// 属幂等取消订阅而非错误;命中返回 `true`。
    pub fn remove_listener(&mut self, id: ListenerId) -> bool {
        let index = id.index as usize;
        let Some(slot) = self.slots.get_mut(index) else {
            return false;
        };
        if !slot.alive || slot.generation != id.generation {
            return false;
        }
        slot.alive = false;
        let owner_node = slot.node;
        // Drop the closure immediately instead of keeping it alive until slot reuse.
        let _ = slot.callback.take();
        if let Some(list) = self.node_listeners.get_mut(&owner_node) {
            list.retain(|&i| i != index);
            if list.is_empty() {
                self.node_listeners.remove(&owner_node);
            }
        }
        self.free.push(index);
        self.live_count -= 1;
        true
    }

    /// 移除某节点的全部监听器(节点销毁级联清理的内核侧入口),返回移除数。
    pub fn remove_node_listeners(&mut self, node: NodeId) -> u32 {
        let Some(indices) = self.node_listeners.remove(&node) else {
            return 0;
        };
        let mut removed = 0;
        for index in indices {
            if self.slots[index].alive {
                self.slots[index].alive = false;
                let _ = self.slots[index].callback.take();
                self.free.push(index);
                removed += 1;
            }
        }
        self.live_count -= removed;
        removed
    }

    /// 武装审批盾并登记保护节点(core-engine §6.3:审批盾自身的确认按钮等
    /// 受保护节点屏蔽一切 `InputSource::Agent` 合成事件)。重复武装为增量登记。
    pub fn arm_approval_shield(&mut self, protected: impl IntoIterator<Item = NodeId>) {
        self.protected.extend(protected);
        self.shield_armed = true;
    }

    /// 解除审批盾(清空保护集)。
    pub fn disarm_approval_shield(&mut self) {
        self.shield_armed = false;
        self.protected.clear();
    }

    /// 盾是否武装。
    #[must_use]
    pub const fn is_shield_armed(&self) -> bool {
        self.shield_armed
    }

    /// 某节点当前是否受审批盾保护。
    #[must_use]
    pub fn is_protected(&self, node: NodeId) -> bool {
        self.protected.contains(&node)
    }

    /// 派发一次事件:审批盾先行仲裁(EI-07 拦截在监听器之前),随后按
    /// `Capture(根→父) → Target → Bubble(父→根)` 三段沿祖先链执行
    /// 同类型同相位监听器。目标句柄失效(代龄不符/已回收)透传
    /// [`FormaError::StaleNode`]。
    pub fn dispatch(
        &mut self,
        tree: &NodeArena,
        event_type: EventType,
        source: InputSource,
        target: NodeId,
    ) -> Result<DispatchReport, FormaError> {
        self.dispatch_event(tree, UiEvent::new(event_type, source), target)
    }

    /// Dispatches a pre-built [`UiEvent`] carrying multimodal payloads across
    /// `Capture -> Target -> Bubble` after enforcing the EI-07 approval shield.
    pub fn dispatch_event(
        &mut self,
        tree: &NodeArena,
        mut event: UiEvent,
        target: NodeId,
    ) -> Result<DispatchReport, FormaError> {
        // 自目标上溯根节点建链,检查目标及全部祖先是否受审批盾保护(EI-07),
        // 再反转得 root..target(确定性拓扑序)。
        let mut chain = Vec::new();
        let mut current = target;
        loop {
            chain.push(current);
            match tree.parent(current)? {
                Some(parent) => current = parent,
                None => break,
            }
        }
        if self.shield_armed
            && event.source == InputSource::Agent
            && let Some(&blocked) = chain.iter().find(|&&node| self.protected.contains(&node))
        {
            return Err(FormaError::SyntheticInputBlocked { node: blocked });
        }
        chain.reverse();
        let strict_ancestors = chain.len() - 1;

        event.target = Some(target);
        let mut report = DispatchReport {
            listeners_called: 0,
            default_prevented: false,
            stopped_at: None,
        };
        let mut halted: Option<(NodeId, EventPhase)> = None;

        // 捕获段:严格祖先,自根向目标下行(链序 root..父 的正序)。
        for &node in chain[..strict_ancestors].iter() {
            event.phase = EventPhase::Capture;
            if self.run_node(node, &mut event, &mut report)
                || event.propagation == Propagation::StopAfterNode
            {
                halted = Some((node, EventPhase::Capture));
                break;
            }
        }

        // 目标段。
        if halted.is_none() {
            event.phase = EventPhase::Target;
            if self.run_node(target, &mut event, &mut report)
                || event.propagation == Propagation::StopAfterNode
            {
                halted = Some((target, EventPhase::Target));
            }
        }

        // 目标段之后再跑目标节点上的冒泡监听器(DOM 语义:冒泡监听器在目标上
        // 同样触发;否则"点击按钮本体"时绑定在按钮上的冒泡回调永远收不到事件)。
        if halted.is_none() {
            event.phase = EventPhase::Bubble;
            if self.run_node(target, &mut event, &mut report)
                || event.propagation == Propagation::StopAfterNode
            {
                halted = Some((target, EventPhase::Bubble));
            }
        }

        // 冒泡段:严格祖先,自目标父节点向根上行(链序 root..父 的逆序)。
        if halted.is_none() {
            for &node in chain[..strict_ancestors].iter().rev() {
                event.phase = EventPhase::Bubble;
                if self.run_node(node, &mut event, &mut report)
                    || event.propagation == Propagation::StopAfterNode
                {
                    halted = Some((node, EventPhase::Bubble));
                    break;
                }
            }
        }

        report.stopped_at = halted;
        report.default_prevented = event.default_prevented;
        Ok(report)
    }

    /// 执行单节点上与当前事件(类型+相位)匹配的全部监听器(表序)。
    /// 返回是否触发了立即终止(`StopNow`)。
    fn run_node(&mut self, node: NodeId, event: &mut UiEvent, report: &mut DispatchReport) -> bool {
        // 先按节点索引收集匹配回调快照(Rc 克隆),再快照外调用:监听器闭包与表互不借用。
        let Some(indices) = self.node_listeners.get(&node) else {
            return false;
        };
        let mut snapshot = Vec::new();
        for &index in indices {
            let slot = &self.slots[index];
            if slot.alive
                && slot.phase == event.phase
                && slot.event_type == event.event_type
                && let Some(cb) = slot.callback.as_ref()
            {
                snapshot.push(Rc::clone(cb));
            }
        }
        for callback in snapshot {
            callback(event);
            report.listeners_called += 1;
            if event.propagation == Propagation::StopNow {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::tree::InsertPos;

    /// 根 → 中 → 叶 三节点链。
    fn chain_tree() -> (NodeArena, NodeId, NodeId, NodeId) {
        let mut tree = NodeArena::new();
        let root = tree.create_node();
        let mid = tree.create_node();
        let leaf = tree.create_node();
        tree.insert_child(root, mid, InsertPos::Append).unwrap();
        tree.insert_child(mid, leaf, InsertPos::Append).unwrap();
        (tree, root, mid, leaf)
    }

    #[test]
    fn capture_target_bubble_visit_ancestor_chain_in_order() {
        let (tree, root, mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            root,
            EventType::Click,
            EventPhase::Capture,
            log_cb(&log, "root-capture"),
        )
        .unwrap();
        bus.add_listener(
            mid,
            EventType::Click,
            EventPhase::Capture,
            log_cb(&log, "mid-capture"),
        )
        .unwrap();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "leaf-target"),
        )
        .unwrap();
        bus.add_listener(
            mid,
            EventType::Click,
            EventPhase::Bubble,
            log_cb(&log, "mid-bubble"),
        )
        .unwrap();
        bus.add_listener(
            root,
            EventType::Click,
            EventPhase::Bubble,
            log_cb(&log, "root-bubble"),
        )
        .unwrap();

        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();

        assert_eq!(
            *log.borrow(),
            [
                "root-capture",
                "mid-capture",
                "leaf-target",
                "mid-bubble",
                "root-bubble"
            ]
        );
        assert_eq!(report.listeners_called, 5);
        assert_eq!(report.stopped_at, None);
        assert!(!report.default_prevented);
    }

    #[test]
    fn capture_listener_on_target_node_is_not_invoked() {
        let (tree, _root, _mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Capture,
            log_cb(&log, "leaf-capture"),
        )
        .unwrap();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "leaf-target"),
        )
        .unwrap();

        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();

        assert_eq!(*log.borrow(), ["leaf-target"]);
        assert_eq!(report.listeners_called, 1);
    }

    #[test]
    fn stop_propagation_finishes_current_node_then_halts() {
        let (tree, root, mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            root,
            EventType::Click,
            EventPhase::Capture,
            log_cb(&log, "root-capture"),
        )
        .unwrap();
        bus.add_listener(
            mid,
            EventType::Click,
            EventPhase::Capture,
            log_cb(&log, "mid-capture-a"),
        )
        .unwrap();
        bus.add_listener(mid, EventType::Click, EventPhase::Capture, stop_after_cb())
            .unwrap();
        bus.add_listener(
            mid,
            EventType::Click,
            EventPhase::Capture,
            log_cb(&log, "mid-capture-b"),
        )
        .unwrap();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "leaf-target"),
        )
        .unwrap();

        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();

        assert_eq!(
            *log.borrow(),
            ["root-capture", "mid-capture-a", "mid-capture-b"]
        );
        assert_eq!(report.stopped_at, Some((mid, EventPhase::Capture)));
        assert_ne!(mid, root);
        let _ = leaf;
    }

    #[test]
    fn stop_immediate_propagation_skips_remaining_listeners_on_node() {
        let (tree, _root, mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            mid,
            EventType::Click,
            EventPhase::Capture,
            log_cb(&log, "mid-a"),
        )
        .unwrap();
        bus.add_listener(mid, EventType::Click, EventPhase::Capture, stop_now_cb())
            .unwrap();
        bus.add_listener(
            mid,
            EventType::Click,
            EventPhase::Capture,
            log_cb(&log, "mid-b"),
        )
        .unwrap();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "leaf-target"),
        )
        .unwrap();

        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();

        assert_eq!(*log.borrow(), ["mid-a"]);
        assert_eq!(report.stopped_at, Some((mid, EventPhase::Capture)));
    }

    #[test]
    fn prevent_default_is_reported() {
        let (tree, _root, _mid, leaf) = chain_tree();
        let mut bus = EventBus::new();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            |e: &mut UiEvent| {
                e.prevent_default();
            },
        )
        .unwrap();

        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();

        assert!(report.default_prevented);
        assert_eq!(report.stopped_at, None);
    }

    #[test]
    fn same_node_listeners_run_in_registration_order() {
        let (tree, _root, _mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "first"),
        )
        .unwrap();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "second"),
        )
        .unwrap();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "third"),
        )
        .unwrap();

        bus.dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();

        assert_eq!(*log.borrow(), ["first", "second", "third"]);
    }

    #[test]
    fn other_event_types_do_not_match_listener() {
        let (tree, _root, _mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            leaf,
            EventType::KeyDown,
            EventPhase::Target,
            log_cb(&log, "keydown"),
        )
        .unwrap();

        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();

        assert_eq!(*log.borrow(), Vec::<alloc::string::String>::new());
        assert_eq!(report.listeners_called, 0);
    }

    /// DOM 语义:冒泡监听器在目标节点本身也触发(目标段之后)。
    #[test]
    fn bubble_listener_on_target_node_is_invoked() {
        let (tree, _root, _mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Bubble,
            log_cb(&log, "bubble-target"),
        )
        .unwrap();
        bus.dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();
        assert_eq!(*log.borrow(), ["bubble-target"]);
    }

    #[test]
    fn root_target_runs_target_phase_only() {
        let (tree, root, _mid, _leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            root,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "root-target"),
        )
        .unwrap();

        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, root)
            .unwrap();

        assert_eq!(*log.borrow(), ["root-target"]);
        assert_eq!(report.stopped_at, None);
    }

    #[test]
    fn removed_listener_is_skipped_and_remove_is_idempotent() {
        let (tree, _root, _mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        let id = bus
            .add_listener(
                leaf,
                EventType::Click,
                EventPhase::Target,
                log_cb(&log, "kept"),
            )
            .unwrap();
        let stale = bus
            .add_listener(
                leaf,
                EventType::Click,
                EventPhase::Target,
                log_cb(&log, "dropped"),
            )
            .unwrap();

        assert!(bus.remove_listener(stale));
        assert!(!bus.remove_listener(stale));
        assert_eq!(bus.listener_count(), 1);

        bus.dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();
        assert_eq!(*log.borrow(), ["kept"]);
        let _ = id;
    }

    #[test]
    fn stale_listener_handle_after_slot_reuse_never_hits_new_listener() {
        let (tree, _root, _mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        let first = bus
            .add_listener(
                leaf,
                EventType::Click,
                EventPhase::Target,
                log_cb(&log, "first"),
            )
            .unwrap();
        assert!(bus.remove_listener(first));
        let second = bus
            .add_listener(
                leaf,
                EventType::Click,
                EventPhase::Target,
                log_cb(&log, "second"),
            )
            .unwrap();

        // 旧句柄代龄落后于复用槽位,不得误删新监听器。
        assert!(!bus.remove_listener(first));
        assert!(bus.remove_listener(second));
        assert_eq!(bus.listener_count(), 0);
        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();
        assert_eq!(report.listeners_called, 0);
    }

    #[test]
    fn remove_node_listeners_cascades_node_only() {
        let (tree, root, _mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "leaf"),
        )
        .unwrap();
        bus.add_listener(
            root,
            EventType::Click,
            EventPhase::Capture,
            log_cb(&log, "root"),
        )
        .unwrap();

        assert_eq!(bus.remove_node_listeners(leaf), 1);
        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();

        assert_eq!(*log.borrow(), ["root"]);
        assert_eq!(report.listeners_called, 1);
    }

    #[test]
    fn event_bus_shield_blocks_bubbled_child_click() {
        let (tree, _root, protected_button, child_text) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            protected_button,
            EventType::Click,
            EventPhase::Bubble,
            log_cb(&log, "button-bubble"),
        )
        .unwrap();
        bus.add_listener(
            child_text,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "child-target"),
        )
        .unwrap();
        bus.arm_approval_shield([protected_button]);

        let err = bus
            .dispatch(&tree, EventType::Click, InputSource::Agent, child_text)
            .unwrap_err();
        assert_eq!(
            err,
            FormaError::SyntheticInputBlocked {
                node: protected_button
            }
        );
        assert!(log.borrow().is_empty(), "受保护祖先的子节点亦须拦截");
    }

    #[test]
    fn removed_listener_drops_closure_immediately() {
        let (_tree, _root, _mid, leaf) = chain_tree();
        let mut bus = EventBus::new();
        let sentinel = Rc::new(());
        let weak_single = Rc::downgrade(&sentinel);
        let id = bus
            .add_listener(leaf, EventType::Click, EventPhase::Target, {
                let captured = Rc::clone(&sentinel);
                move |_| {
                    let _ = &captured;
                }
            })
            .unwrap();
        drop(sentinel);
        assert!(weak_single.upgrade().is_some());
        assert!(bus.remove_listener(id));
        assert!(
            weak_single.upgrade().is_none(),
            "remove_listener 必须立即释放闭包"
        );

        let sentinel2 = Rc::new(());
        let weak_node = Rc::downgrade(&sentinel2);
        bus.add_listener(leaf, EventType::Click, EventPhase::Target, {
            let captured = Rc::clone(&sentinel2);
            move |_| {
                let _ = &captured;
            }
        })
        .unwrap();
        drop(sentinel2);
        assert!(weak_node.upgrade().is_some());
        assert_eq!(bus.remove_node_listeners(leaf), 1);
        assert!(
            weak_node.upgrade().is_none(),
            "remove_node_listeners 必须立即释放闭包"
        );
    }

    #[test]
    fn approval_shield_blocks_agent_synthetic_click_before_any_listener() {
        let (tree, _root, _mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "target"),
        )
        .unwrap();
        bus.arm_approval_shield([leaf]);

        let err = bus
            .dispatch(&tree, EventType::Click, InputSource::Agent, leaf)
            .unwrap_err();

        assert_eq!(err, FormaError::SyntheticInputBlocked { node: leaf });
        assert!(log.borrow().is_empty(), "EI-07: 拦截发生在监听器之前");
    }

    #[test]
    fn human_input_passes_armed_shield() {
        let (tree, _root, _mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "target"),
        )
        .unwrap();
        bus.arm_approval_shield([leaf]);

        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap();

        assert_eq!(*log.borrow(), ["target"]);
        assert_eq!(report.listeners_called, 1);
    }

    #[test]
    fn shield_only_blocks_protected_nodes() {
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let (mut tree, _root, _mid, leaf) = chain_tree();
        let mut bus = EventBus::new();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "target"),
        )
        .unwrap();
        let guard = tree.create_node();
        bus.arm_approval_shield([guard]);
        assert!(bus.is_protected(guard));
        assert!(!bus.is_protected(leaf));

        bus.dispatch(&tree, EventType::Click, InputSource::Agent, leaf)
            .unwrap();

        assert_eq!(*log.borrow(), ["target"]);
    }

    #[test]
    fn disarm_approval_shield_restores_dispatch() {
        let (tree, _root, _mid, leaf) = chain_tree();
        let log = Rc::new(core::cell::RefCell::new(Vec::new()));
        let mut bus = EventBus::new();
        bus.add_listener(
            leaf,
            EventType::Click,
            EventPhase::Target,
            log_cb(&log, "target"),
        )
        .unwrap();
        bus.arm_approval_shield([leaf]);
        bus.disarm_approval_shield();
        assert!(!bus.is_shield_armed());
        assert!(!bus.is_protected(leaf));

        let report = bus
            .dispatch(&tree, EventType::Click, InputSource::Agent, leaf)
            .unwrap();

        assert_eq!(*log.borrow(), ["target"]);
        assert_eq!(report.listeners_called, 1);
    }

    #[test]
    fn listener_limit_is_enforced_without_silent_eviction() {
        let (_tree, _root, _mid, leaf) = chain_tree();
        let mut bus = EventBus::new();
        for _ in 0..MAX_EVENT_LISTENERS {
            bus.add_listener(leaf, EventType::Click, EventPhase::Target, |_| {})
                .unwrap();
        }
        let err = bus
            .add_listener(leaf, EventType::Click, EventPhase::Target, |_| {})
            .unwrap_err();

        assert_eq!(
            err,
            FormaError::ListenerLimitReached {
                limit: MAX_EVENT_LISTENERS
            }
        );
        assert_eq!(bus.listener_count(), MAX_EVENT_LISTENERS);
    }

    #[test]
    fn stale_target_handle_propagates_stale_node() {
        let (mut tree, root, _mid, leaf) = chain_tree();
        let mut bus = EventBus::new();
        tree.remove_subtree(leaf).unwrap();
        let _ = root;

        let err = bus
            .dispatch(&tree, EventType::Click, InputSource::Human, leaf)
            .unwrap_err();

        assert_eq!(err, FormaError::StaleNode);
    }

    #[test]
    fn freed_slot_is_reused_and_keeps_new_generation() {
        let mut bus = EventBus::new();
        let node = NodeId {
            index: 0,
            generation: 0,
        };
        let first = bus
            .add_listener(node, EventType::Click, EventPhase::Target, |_| {})
            .unwrap();
        bus.remove_listener(first);
        let second = bus
            .add_listener(node, EventType::Click, EventPhase::Target, |_| {})
            .unwrap();

        assert_eq!(second.index, first.index);
        assert_eq!(second.generation, first.generation + 1);
        assert_eq!(bus.listener_count(), 1);
    }

    /// 记录调用序列的监听器工厂。
    fn log_cb(
        log: &Rc<core::cell::RefCell<Vec<alloc::string::String>>>,
        tag: &'static str,
    ) -> impl Fn(&mut UiEvent) + 'static {
        let log = Rc::clone(log);
        move |_| {
            log.borrow_mut().push(alloc::string::String::from(tag));
        }
    }

    /// 调用 `stop_propagation` 的监听器。
    fn stop_after_cb() -> impl Fn(&mut UiEvent) + 'static {
        |e: &mut UiEvent| e.stop_propagation()
    }

    /// 调用 `stop_immediate_propagation` 的监听器。
    fn stop_now_cb() -> impl Fn(&mut UiEvent) + 'static {
        |e: &mut UiEvent| e.stop_immediate_propagation()
    }

    #[test]
    fn ui_event_pointer_id_defaults_to_zero() {
        let default_ev = UiEvent::new(EventType::PointerDown, InputSource::Human);
        assert_eq!(default_ev.pointer_id(), 0);
    }

    #[test]
    fn native_event_multimodal_types_roundtrip_and_sanitize() {
        use crate::extension::{KeyModifiers, PointerButton};
        let (tree, _root, _mid, leaf) = chain_tree();
        let raw_sample = PointerSample {
            pointer_id: 2,
            kind: PointerKind::Pen,
            button: Some(MouseButton::Secondary),
            buttons_mask: 0x03,
            x: f32::NAN,
            y: 42.5,
            pressure: 1.7,
            tilt_x: -120.0,
            tilt_y: f32::INFINITY,
            twist: -10.0,
        };
        let clean = raw_sample.sanitized();
        assert_eq!(clean.pointer_id, 2);
        assert_eq!(clean.kind, PointerKind::Pen);
        assert_eq!(clean.button, Some(PointerButton::Secondary));
        assert_eq!(clean.buttons_mask, 0x03);
        assert_eq!(clean.x, 0.0);
        assert_eq!(clean.y, 42.5);
        assert_eq!(clean.pressure, 1.0);
        assert_eq!(clean.tilt_x, -90.0);
        assert_eq!(clean.tilt_y, 0.0);
        assert_eq!(clean.twist, 350.0);

        let pen_sample = PointerSample {
            pointer_id: 2,
            kind: PointerKind::Pen,
            button: Some(MouseButton::Secondary),
            buttons_mask: 0x03,
            x: 12.0,
            y: 34.0,
            pressure: 0.73,
            tilt_x: -18.0,
            tilt_y: 24.5,
            twist: 90.0,
        };
        let scroll = ScrollDelta {
            dx: -12.5,
            dy: 4.0,
            phase: ScrollPhase::Momentum,
        };
        let mods = Modifiers {
            shift: true,
            ctrl: true,
            alt: true,
            meta: true,
        };
        let km: KeyModifiers = mods.into();
        assert_eq!(km.bits(), KeyModifiers::ALL);
        assert_eq!(Modifiers::from(km), mods);

        let mut bus = EventBus::new();
        let observed = Rc::new(core::cell::RefCell::new(None));
        let observed_cb = Rc::clone(&observed);
        bus.add_listener(
            leaf,
            EventType::PointerMove,
            EventPhase::Target,
            move |ev| {
                *observed_cb.borrow_mut() = Some((
                    ev.pointer_id(),
                    ev.pointer_sample(),
                    ev.scroll_delta(),
                    ev.modifiers(),
                ));
            },
        )
        .unwrap();

        let event = UiEvent::new(EventType::PointerMove, InputSource::Human)
            .with_pointer_sample(pen_sample)
            .with_scroll_delta(scroll)
            .with_modifiers(mods);
        bus.dispatch_event(&tree, event, leaf).unwrap();
        assert_eq!(
            *observed.borrow(),
            Some((2, Some(pen_sample), Some(scroll), mods))
        );
        assert_eq!(CursorIcon::default(), CursorIcon::Default);
    }
}
