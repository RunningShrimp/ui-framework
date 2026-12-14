//! Forma-TS 宿主 M1(详设 PHASE-4-FORMA-TS-M1):JS 组件树 → 引擎树。
//!
//! 宿主函数是 JS 与内核的唯一入口:所有句柄都是代际 [`NodeId`] 的
//! JS 侧不透明编号(≤2^53),绝不暴露内部指针(ADR-001 §3)。错误统一
//! 以 `-1` 返回并写入 [`BridgeState::last_error`],由 JS 侧 `lastError()`
//! 读取——宿主不做 panic 穿越(`unsafe_code` 与 `unwrap` 双禁)。

use core::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use forma_design::dlp::{DefaultPack, DesignLanguagePack, Tokens};
use forma_design::typography::{TextRole, text_metrics};
use forma_design::{SELECTION_MARKER_PX, selection_label_rgba, selection_marker_rgba};
use forma_engine::{EngineInput, FrameEngine, TickReport};
use forma_kernel::SurfaceRole;
use forma_kernel::{
    ActionIntent, ApprovalRequestId, AxStates, ColorRole, EventPhase, EventType, FormaError,
    HitlLedger, InputSource, InsertPos, ListenerId, NodeId, PixelBuffer, ReactiveGraph, Role,
    UiEvent,
};
use forma_layout::{
    AlignItems, Dimension, Display, FlexDirection, JustifyContent, LengthPercentage, Overflow,
    Point, Rect, Size, Style,
};
use rquickjs::{Context, Ctx, Function, Object, Runtime};

/// JS 侧节点句柄上限(实现护栏:桥接表不无限增长)。
pub const MAX_JS_NODES: usize = 4096;

/// JS 句柄最大值(2^53,Number 精确整数边界)。
pub const MAX_HANDLE: f64 = 9_007_199_254_740_992.0;

/// 调色板索引 → DLP 颜色(RGBA8,非预乘)。
const PALETTE_LEN: usize = 8;

/// 内嵌 Forma-TS 反应式核心(signal/computed/effect/agentAction)。
/// M6 SSOT:唯一真源是 npm 包 `packages/forma-ts/src/forma.js`,由对拍测试锁定。
const FORMA_JS: &str = include_str!("../../../packages/forma-ts/src/forma.js");

/// 组件属性(JSON 解码;字段全部可选)。
#[derive(Debug, Default, serde::Deserialize)]
struct Props {
    /// 宽(px)。
    width: Option<f64>,
    /// 高(px)。
    height: Option<f64>,
    /// 内边距(px,四边相同)。
    padding: Option<f64>,
    /// 子项间距(px)。
    gap: Option<f64>,
    /// 方向(`row`/`column`,默认 `column`)。
    direction: Option<String>,
    /// 背景色索引(0..7)。
    background: Option<u8>,
    /// 文字色索引(0..7)。
    color: Option<u8>,
    /// 表单值(输入框初值/复选框标签,M8)。
    value: Option<String>,
    /// 选中态(M8;复选/单选)。
    checked: Option<bool>,
    /// 选中位(AX-M13;列表子项等语义节点,落为 `selected: true`)。
    selected: Option<bool>,
    /// 多选开关(AX-M19;仅 `list` 角色有效,落为 `MULTISELECTABLE` 状态位)。
    multiselectable: Option<bool>,
    /// 禁用态(M8)。
    disabled: Option<bool>,
    /// 无障碍名(M8;交互节点必填)。
    name: Option<String>,
    /// 语义角色:文本节点取 `title`/`body`/`caption`;`view` 取无障碍角色
    /// (如 `list`/`listitem`,AX-M13),与 DSL 的 `Element::new(role, name)` 同构。
    role: Option<String>,
    /// 主轴对齐(`start`/`center`/`end`/`space_between`)。
    justify: Option<String>,
    /// 交叉轴对齐(`start`/`center`/`end`/`stretch`)。
    align: Option<String>,
    /// 文本内容(仅 `updateNode` 合并更新时使用)。
    text: Option<String>,
    /// 溢出裁剪(`hidden` 时双向裁剪,滚动容器必需;ADR-007)。
    overflow: Option<String>,
    /// flex 收缩开关(`false` 时不做布局收缩,滚动内容必需;ADR-007)。
    shrink: Option<bool>,
    /// 动作意图(`primary`/`secondary`/`destructive`;EI-07 默认提交拦截)。
    intent: Option<String>,
    /// 表面角色(`canvas`/`elevated`/`chrome`/`transient`/`scrim`,仅 `view`;
    /// E-M9:宿主按当前环境解析材质后绑定,底色吃材质、描边吃高对比档)。
    surface: Option<String>,
}

/// 桥接状态:引擎 + 反应式图 + 句柄表(RefCell 供 JS 闭包共享)。
pub struct BridgeState {
    /// 帧循环总编。
    pub engine: FrameEngine,
    /// 反应式图(`tick` 的 P1 输入;M1 无 JS 信号,仅占位满足相位机)。
    pub graph: ReactiveGraph,
    /// 当前皮肤令牌(默认浅色)。
    pub tokens: Tokens,
    /// JS 句柄 → 节点。
    pub handles: BTreeMap<u64, NodeId>,
    /// 文本节点的语义角色(建节点时声明,`setText` 时折算字号)。
    pub roles: BTreeMap<NodeId, TextRole>,
    /// 组建完成的根节点(未 `finish` 前为 `None`)。
    pub root: Option<NodeId>,
    /// 最近一次宿主错误(JS `lastError()` 读取)。
    pub last_error: Option<String>,
    /// HITL 审批台账(§6.3:确认仅人类通道,核销一次性)。
    pub hitl: HitlLedger,
    /// M7:交互组件的用户动作待取队列(`Click` 派发时由监听器推入,
    /// `pollActions` 排干;Rc 共享给监听器闭包,借名不借状态)。
    pub fired: Rc<RefCell<Vec<NodeId>>>,
    /// M7:交互组件已注册的动作监听器(节点回收时同步注销,不挤占
    /// `MAX_EVENT_LISTENERS` 护栏)。
    action_listeners: BTreeMap<NodeId, ListenerId>,
    next_handle: u64,
}

impl BridgeState {
    /// 创建指定视口的桥接状态(P4 后端默认 CPU 光栅,产物可回读)。
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        let mut engine = FrameEngine::new(Size {
            width: f32::from(width),
            height: f32::from(height),
        });
        // ADR-011 M4:默认恒 CPU(产物逐字节确定性);FORMA_GPU=1 显式 opt-in GPU。
        engine.backend =
            forma_render::make_backend(width, height, forma_render::gpu_env_requested());
        // 组合根注入基线令牌集(E-M8):宿主新建的引擎还没有令牌集,
        // 默认包的令牌就是本宿主解析字面色所用的那一份。
        engine.set_resolved_tokens(forma_design::tokens_to_resolved(&DefaultPack.tokens()));
        Self {
            engine,
            graph: ReactiveGraph::new(),
            tokens: DefaultPack.tokens(),
            handles: BTreeMap::new(),
            roles: BTreeMap::new(),
            root: None,
            last_error: None,
            hitl: HitlLedger::new(),
            fired: Rc::new(RefCell::new(Vec::new())),
            action_listeners: BTreeMap::new(),
            next_handle: 0,
        }
    }

    /// 解析 JS 传入的句柄;非法时返回 `None`(调用方转 `-1` + 错误)。
    fn resolve(&self, handle: f64) -> Option<NodeId> {
        if !handle.is_finite() || handle < 0.0 || handle >= MAX_HANDLE {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let key = handle as u64;
        self.handles.get(&key).copied()
    }

    fn fail(&mut self, reason: &str) -> f64 {
        self.last_error = Some(reason.to_owned());
        -1.0
    }

    fn fail_err(&mut self, err: &FormaError) -> f64 {
        self.last_error = Some(err.to_string());
        -1.0
    }

    /// M7:`pollActions()` —— 排干桥回的用户动作,返回 JSON 数组
    /// `[{"node":<句柄>,"kind":"click","name":"<AccessibleName>"}]`。
    /// 同帧去重保序(同节点多次派发只报一次);已回收节点跳过。
    fn poll_actions(&mut self) -> String {
        let fired = self.fired.borrow_mut().drain(..).collect::<Vec<_>>();
        let mut reported = BTreeSet::new();
        let mut actions = Vec::new();
        for node in fired {
            if !reported.insert(node) {
                continue;
            }
            let Some((&handle, _)) = self.handles.iter().find(|(_, mapped)| **mapped == node)
            else {
                continue;
            };
            let name = self.engine.ax.name(node).unwrap_or_default();
            actions.push(serde_json::json!({
                "node": handle,
                "kind": "click",
                "name": name,
            }));
        }
        serde_json::to_string(&actions).unwrap_or_else(|_| "[]".to_owned())
    }

    /// 调色板索引 → 语义颜色角色(与 [`BridgeState::palette`] 同一枚举顺序)。
    ///
    /// 宿主的颜色只有调色板索引,索引即角色,不需要字面色推断(E-M8 详设 §2.4)。
    fn palette_role(idx: u8) -> ColorRole {
        match usize::from(idx) % PALETTE_LEN {
            0 => ColorRole::Background,
            1 => ColorRole::Surface,
            2 => ColorRole::Elevated,
            3 => ColorRole::Text,
            4 => ColorRole::TextMuted,
            5 => ColorRole::Accent,
            6 => ColorRole::OnAccent,
            _ => ColorRole::Danger,
        }
    }

    /// 写入调色板色并同步绑定语义角色;字面色照旧留在 `colors` 里作解绑后的回退值。
    fn set_palette_color(&mut self, node: NodeId, idx: u8) {
        let rgba = self.palette(idx);
        self.engine.colors.insert(node, rgba);
        self.engine
            .bind_color_role(node, Some(Self::palette_role(idx)));
    }

    /// 调色板索引 → RGBA8(越界取模,JS 侧无需越界检查)。
    fn palette(&self, idx: u8) -> [u8; 4] {
        let c = &self.tokens.colors;
        match usize::from(idx) % PALETTE_LEN {
            0 => c.background,
            1 => c.surface,
            2 => c.elevated,
            3 => c.text,
            4 => c.text_muted,
            5 => c.accent,
            6 => c.on_accent,
            _ => c.danger,
        }
    }

    /// `createNode(kind, propsJson)` → 句柄;`kind ∈ {view,text,button}`。
    pub fn create_node(&mut self, kind: &str, props_json: &str) -> f64 {
        if self.handles.len() >= MAX_JS_NODES {
            return self.fail("MAX_JS_NODES reached (4096)");
        }
        let props: Props = match serde_json::from_str(props_json) {
            Ok(props) => props,
            Err(err) => return self.fail(&format!("invalid props JSON: {err}")),
        };
        let intent = match props.intent.as_deref() {
            Some(raw) => match parse_intent(raw) {
                Some(intent) => Some(intent),
                None => return self.fail(&format!("unknown intent '{raw}'")),
            },
            None => None,
        };
        let node = self.engine.tree.create_node();
        let mut style = Style::default();
        match kind {
            "view" => {
                style.display = Display::Flex;
                style.flex_direction = if props.direction.as_deref() == Some("row") {
                    FlexDirection::Row
                } else {
                    FlexDirection::Column
                };
                if let Some(padding) = props.padding {
                    let p = LengthPercentage::length(padding as f32);
                    style.padding = Rect {
                        left: p,
                        right: p,
                        top: p,
                        bottom: p,
                    };
                }
                if let Some(gap) = props.gap {
                    let g = LengthPercentage::length(gap as f32);
                    style.gap = Size {
                        width: g,
                        height: g,
                    };
                }
                if let Some(width) = props.width {
                    style.size.width = Dimension::length(width as f32);
                }
                if let Some(height) = props.height {
                    style.size.height = Dimension::length(height as f32);
                }
                if let Some(align) = props.align.as_deref() {
                    style.align_items = Some(parse_align(align));
                }
                if let Some(justify) = props.justify.as_deref() {
                    style.justify_content = Some(parse_justify(justify));
                }
                if props.overflow.as_deref() == Some("hidden") {
                    style.overflow = Point {
                        x: Overflow::Hidden,
                        y: Overflow::Hidden,
                    };
                }
                if props.shrink == Some(false) {
                    style.flex_shrink = 0.0;
                }
            }
            "text" => {
                // 叶子:样式空,尺寸由文本测量桥驱动。
                if let Some(width) = props.width {
                    style.size.width = Dimension::length(width as f32);
                }
            }
            "button" => {
                style.display = Display::Flex;
                style.align_items = Some(AlignItems::Center);
                style.justify_content = Some(JustifyContent::Center);
                style.size.width = Dimension::length(props.width.unwrap_or(120.0) as f32);
                style.size.height = Dimension::length(props.height.unwrap_or(40.0) as f32);
            }
            "input" => {
                style.display = Display::Flex;
                style.align_items = Some(AlignItems::Center);
                style.gap = Size {
                    width: LengthPercentage::length(6.0),
                    height: LengthPercentage::length(6.0),
                };
                let p = LengthPercentage::length(8.0);
                style.padding = Rect {
                    left: p,
                    right: p,
                    top: p,
                    bottom: p,
                };
                style.size.width = Dimension::length(props.width.unwrap_or(200.0) as f32);
                style.size.height = Dimension::length(props.height.unwrap_or(32.0) as f32);
            }
            "checkbox" | "radio" => {
                style.display = Display::Flex;
                style.align_items = Some(AlignItems::Center);
                style.gap = Size {
                    width: LengthPercentage::length(8.0),
                    height: LengthPercentage::length(8.0),
                };
                style.size.height = Dimension::length(props.height.unwrap_or(24.0) as f32);
            }
            other => return self.fail(&format!("unknown node kind '{other}'")),
        }
        self.engine.styles.insert(node, style);
        if let Some(raw) = props.surface.as_deref() {
            let Some(role) = surface_role_from_str(raw) else {
                return self.fail(&format!("unknown surface '{raw}'"));
            };
            let env = self.engine.adaptive_environment();
            let tier = forma_design::material_tier(&env);
            let material = forma_design::resolve_material(&DefaultPack, role, tier);
            self.engine.bind_surface_role(node, Some(kernel_role(role)));
            self.engine.bind_surface_material(node, Some(material));
        }
        if let Some(bg) = props.background {
            self.set_palette_color(node, bg);
        }
        if let Some(color) = props.color {
            self.set_palette_color(node, color);
        }
        if kind == "text" {
            let role = match props.role.as_deref() {
                Some("title") => TextRole::Title,
                Some("caption") => TextRole::Caption,
                _ => TextRole::Body,
            };
            self.roles.insert(node, role);
            if let Err(err) = self.engine.ax.register(node, Role::Text, "") {
                return self.fail_err(&err);
            }
        } else if matches!(kind, "input" | "checkbox" | "radio") {
            // 表单控件(M8):角色 + 状态位 + 非空名(P2 校验);值/标签以文本子节点承载,
            // 选择控件另带视觉标记子节点——与 Forma-Rust DSL 的 Input/Checkbox/Radio
            // 展开结构同构(对拍 M11 §2.5)。
            let (role, label) = match kind {
                "input" => (
                    Role::TextInput,
                    props
                        .name
                        .clone()
                        .or_else(|| props.value.clone())
                        .unwrap_or_default(),
                ),
                "checkbox" => (Role::Checkbox, props.name.clone().unwrap_or_default()),
                _ => (Role::Radio, props.name.clone().unwrap_or_default()),
            };
            if label.is_empty() {
                return self.fail("form control requires non-empty value/name");
            }
            let mut states = AxStates::default();
            if props.checked == Some(true) {
                states = states.union(AxStates::CHECKED);
            }
            if props.disabled == Some(true) {
                states = states.union(AxStates::DISABLED);
            }
            if props.selected == Some(true) {
                states = states.union(AxStates::SELECTED);
            }
            if let Err(err) = self.engine.ax.register(node, role, &label) {
                return self.fail_err(&err);
            }
            if !states.is_empty()
                && let Err(err) = self.engine.ax.update_states(node, states)
            {
                return self.fail_err(&err);
            }
            if matches!(kind, "checkbox" | "radio") {
                // 选择控件的视觉标记:16×16 方块先于标签占位,与 Forma-Rust DSL 的
                // Checkbox/Radio 展开结构同构(标记占位决定标签的横向位置)。
                let marker = self.engine.tree.create_node();
                if let Err(err) = self
                    .engine
                    .tree
                    .insert_child(node, marker, InsertPos::Append)
                {
                    return self.fail_err(&err);
                }
                let mut marker_style = Style::default();
                marker_style.size.width = Dimension::length(SELECTION_MARKER_PX);
                marker_style.size.height = Dimension::length(SELECTION_MARKER_PX);
                self.engine.styles.insert(marker, marker_style);
                self.engine.colors.insert(
                    marker,
                    selection_marker_rgba(
                        &self.tokens,
                        props.checked == Some(true),
                        props.disabled == Some(true),
                    ),
                );
                // 标记的两个令牌色同步绑定角色;禁用标记色不是令牌色,不绑。
                let marker_role = match (props.checked == Some(true), props.disabled == Some(true))
                {
                    (true, false) => Some(ColorRole::Accent),
                    (false, false) => Some(ColorRole::Surface),
                    _ => None,
                };
                self.engine.bind_color_role(marker, marker_role);
            }
            let child = self.engine.tree.create_node();
            if let Err(err) = self
                .engine
                .tree
                .insert_child(node, child, InsertPos::Append)
            {
                return self.fail_err(&err);
            }
            // 输入框的可见文本是「值」;复选/单选的可见文本是标签。与 Forma-Rust
            // 的 Input(名=文本值)对齐,否则两侧文本节点内容不一致(对拍 M4 暴露)。
            let display = if kind == "input" {
                props.value.clone().unwrap_or_default()
            } else {
                label.clone()
            };
            let (font_size, weight, line_height) =
                text_metrics(self.tokens.type_scale, TextRole::Body);
            self.engine
                .set_leaf_text(child, display.clone(), font_size, weight, Some(line_height));
            let text_color = if matches!(kind, "checkbox" | "radio") {
                // 选择控件标签:禁用取次要文字色(与 DSL 同一规则)。
                selection_label_rgba(&self.tokens, props.disabled == Some(true))
            } else {
                self.palette(3)
            };
            self.engine.colors.insert(child, text_color);
            // 墨色角色与取色规则同一条:选择控件禁用取次要文字,其余(含输入框的值)取正文。
            let ink_role = if matches!(kind, "checkbox" | "radio") && props.disabled == Some(true) {
                ColorRole::TextMuted
            } else {
                ColorRole::Text
            };
            self.engine.bind_color_role(child, Some(ink_role));
            if let Err(err) = self.engine.ax.register(child, Role::Text, &display) {
                return self.fail_err(&err);
            }
        } else if kind == "button" {
            // 按钮的 AccessibleName 由 JS 侧 setAccessible/setText 补齐;
            // 此处注册交互角色会触发 P2 校验,故先按 Generic 占位。
            if let Err(err) = self.engine.ax.register(node, Role::Generic, "") {
                return self.fail_err(&err);
            }
        } else if let Some(role) = props.role.as_deref().and_then(parse_role) {
            // 带语义角色的 view:角色、名与选中位同一次声明。内核 `register`
            // 会重置状态位,后到的 `setAccessible` 留不住 `selected`,故不走
            // 「先建后设」;DSL 侧对应 `Element::new(role, name)`。
            let name = props.name.clone().unwrap_or_default();
            if let Err(err) = self.engine.ax.register(node, role, &name) {
                return self.fail_err(&err);
            }
            let mut states = AxStates::default();
            if props.selected == Some(true) {
                states = states.union(AxStates::SELECTED);
            }
            if props.multiselectable == Some(true) {
                if role != Role::List {
                    return self.fail("`multiselectable` requires role \"list\"");
                }
                states = states.union(AxStates::MULTISELECTABLE);
            }
            if !states.is_empty()
                && let Err(err) = self.engine.ax.update_states(node, states)
            {
                return self.fail_err(&err);
            }
        } else if let Some(name) = props.name.filter(|name| !name.is_empty()) {
            // 匿名容器不进语义树(core-engine §4.1 只强制交互节点注册,
            // §7.3 紧凑模式仅输出交互与语义锚点),与 Forma-Rust DSL
            // 「有名才注册」一致;带 name 的 view 是具名语义节点。
            if let Err(err) = self.engine.ax.register(node, Role::Generic, name) {
                return self.fail_err(&err);
            }
        }
        // EI-07:意图表只存非默认项(Primary 等价于「无条目」)。
        if let Some(intent) = intent {
            if intent == ActionIntent::Primary {
                self.engine.action_intents.remove(&node);
            } else {
                self.engine.action_intents.insert(node, intent);
            }
        }
        // M7:交互组件注册 Click 监听器——引擎把指针命中与键盘激活统一派发为
        // Click(Target 相位),回调只把目标推入 `fired`,由 `forma.pollActions()`
        // 排干回 JS;注册失败(护栏满)走统一错误通道。
        if matches!(kind, "button" | "input" | "checkbox" | "radio") {
            let fired = Rc::clone(&self.fired);
            let registered = match self.engine.bus.add_listener(
                node,
                EventType::Click,
                EventPhase::Target,
                move |_event: &mut UiEvent| {
                    fired.borrow_mut().push(node);
                },
            ) {
                Ok(listener) => listener,
                Err(err) => return self.fail_err(&err),
            };
            self.action_listeners.insert(node, registered);
        }
        self.next_handle += 1;
        #[allow(clippy::cast_precision_loss)]
        let handle = self.next_handle as f64;
        self.handles.insert(self.next_handle, node);
        handle
    }

    /// `appendChild(parent, child)` → 0 / -1。
    pub fn append_child(&mut self, parent: f64, child: f64) -> f64 {
        // M-9b:布局期([P3,P7])树变更被调度器守卫拒绝(PHASE-8 §2.3;§4.1 P3)。
        if let Err(err) = self.engine.scheduler.check_tree_mutation() {
            return self.fail_err(&err);
        }
        let (Some(parent), Some(child)) = (self.resolve(parent), self.resolve(child)) else {
            return self.fail("invalid node handle");
        };
        match self
            .engine
            .tree
            .insert_child(parent, child, InsertPos::Append)
        {
            Ok(()) => 0.0,
            Err(err) => self.fail_err(&err),
        }
    }

    /// 收集以 `node` 为根的子树节点(含自身),用于句柄与语义表清理。
    fn subtree_ids(&self, node: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![node];
        while let Some(cur) = stack.pop() {
            out.push(cur);
            if let Ok(children) = self.engine.tree.children(cur) {
                stack.extend(children);
            }
        }
        out
    }

    /// `removeNode(handle)` → 0 / -1(回收整棵子树;句柄与语义条目一并清理)。
    pub fn remove_node(&mut self, handle: f64) -> f64 {
        // M-9b:布局期([P3,P7])树变更被调度器守卫拒绝(PHASE-8 §2.3;§4.1 P3)。
        if let Err(err) = self.engine.scheduler.check_tree_mutation() {
            return self.fail_err(&err);
        }
        let Some(node) = self.resolve(handle) else {
            return self.fail("invalid node handle");
        };
        let ids = self.subtree_ids(node);
        match self.engine.tree.remove_subtree(node) {
            Ok(_) => {
                for id in ids {
                    self.engine.action_intents.remove(&id);
                    self.handles.retain(|_, mapped| *mapped != id);
                    self.roles.remove(&id);
                    if let Some(listener) = self.action_listeners.remove(&id) {
                        self.engine.bus.remove_listener(listener);
                    }
                    let _ = self.engine.ax.unregister(id);
                }
                0.0
            }
            Err(err) => self.fail_err(&err),
        }
    }

    /// `insertBefore(parent, child, index)` → 0 / -1(先摘出 child,再插到 `index`)。
    pub fn insert_before(&mut self, parent: f64, child: f64, index: f64) -> f64 {
        // M-9b:布局期([P3,P7])树变更被调度器守卫拒绝(PHASE-8 §2.3;§4.1 P3)。
        if let Err(err) = self.engine.scheduler.check_tree_mutation() {
            return self.fail_err(&err);
        }
        let (Some(parent), Some(child)) = (self.resolve(parent), self.resolve(child)) else {
            return self.fail("invalid node handle");
        };
        if !(0.0..=f64::from(u32::MAX)).contains(&index) {
            return self.fail("invalid insert index");
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let at = index as u32;
        match self
            .engine
            .tree
            .insert_child(parent, child, InsertPos::At(at))
        {
            Ok(()) => 0.0,
            Err(err) => self.fail_err(&err),
        }
    }

    /// `setText(node, text)` → 0 / -1(按建节点时的 `role` 折算字号与行高)。
    pub fn set_text(&mut self, node: f64, text: &str) -> f64 {
        let Some(node) = self.resolve(node) else {
            return self.fail("invalid node handle");
        };
        let role = self.roles.get(&node).copied().unwrap_or(TextRole::Body);
        let (font_size, weight, line_height) = text_metrics(self.tokens.type_scale, role);
        self.engine
            .set_leaf_text(node, text, font_size, weight, Some(line_height));
        if let Err(err) = self.engine.ax.register(node, Role::Text, text) {
            return self.fail_err(&err);
        }
        0.0
    }

    /// `setAccessible(node, roleName, name)` → 0 / -1。
    pub fn set_accessible(&mut self, node: f64, role_name: &str, name: &str) -> f64 {
        let Some(node) = self.resolve(node) else {
            return self.fail("invalid node handle");
        };
        let Some(role) = parse_role(role_name) else {
            return self.fail(&format!("unknown accessible role '{role_name}'"));
        };
        match self.engine.ax.register(node, role, name) {
            Ok(()) => 0.0,
            Err(err) => self.fail_err(&err),
        }
    }

    /// `updateNode(handle, propsJson)` → 0 / -1(合并更新文本/样式/颜色/角色并标脏)。
    pub fn update_node(&mut self, node: f64, props_json: &str) -> f64 {
        let Some(id) = self.resolve(node) else {
            return self.fail("invalid node handle");
        };
        let props: Props = match serde_json::from_str(props_json) {
            Ok(props) => props,
            Err(err) => return self.fail(&format!("invalid props JSON: {err}")),
        };
        if let Some(raw) = props.intent.as_deref() {
            match parse_intent(raw) {
                Some(ActionIntent::Primary) => {
                    self.engine.action_intents.remove(&id);
                }
                Some(intent) => {
                    self.engine.action_intents.insert(id, intent);
                }
                None => return self.fail(&format!("unknown intent '{raw}'")),
            }
        }
        // 选择联动(AX-M19):列表子项经引擎入口写入,单选容器内自动互斥。
        if let Some(selected) = props.selected
            && let Err(err) = self.engine.set_selection(id, selected)
        {
            return self.fail_err(&err);
        }
        if let Some(multiselectable) = props.multiselectable
            && let Err(err) = self.engine.set_multiselectable(id, multiselectable)
        {
            return self.fail_err(&err);
        }
        let mut style = self.engine.styles.get(&id).cloned().unwrap_or_default();
        if let Some(width) = props.width {
            style.size.width = Dimension::length(width as f32);
        }
        if let Some(height) = props.height {
            style.size.height = Dimension::length(height as f32);
        }
        if let Some(padding) = props.padding {
            let p = LengthPercentage::length(padding as f32);
            style.padding = Rect {
                left: p,
                right: p,
                top: p,
                bottom: p,
            };
        }
        if let Some(gap) = props.gap {
            let g = LengthPercentage::length(gap as f32);
            style.gap = Size {
                width: g,
                height: g,
            };
        }
        if let Some(direction) = props.direction.as_deref() {
            style.flex_direction = if direction == "row" {
                FlexDirection::Row
            } else {
                FlexDirection::Column
            };
        }
        if let Some(align) = props.align.as_deref() {
            style.align_items = Some(parse_align(align));
        }
        if let Some(justify) = props.justify.as_deref() {
            style.justify_content = Some(parse_justify(justify));
        }
        self.engine.styles.insert(id, style);
        // 样式表由本层直写:必须显式失效布局(R-M3),否则下一帧沿用旧几何。
        self.engine.invalidate_layout();
        if let Some(bg) = props.background {
            self.set_palette_color(id, bg);
        }
        if let Some(color) = props.color {
            self.set_palette_color(id, color);
        }
        if let Some(role) = props.role.as_deref() {
            let role = match role {
                "title" => TextRole::Title,
                "caption" => TextRole::Caption,
                _ => TextRole::Body,
            };
            self.roles.insert(id, role);
        }
        if let Some(text) = props.text.as_deref() {
            let role = self.roles.get(&id).copied().unwrap_or(TextRole::Body);
            let (font_size, weight, line_height) = text_metrics(self.tokens.type_scale, role);
            self.engine
                .set_leaf_text(id, text, font_size, weight, Some(line_height));
            if let Err(err) = self.engine.ax.register(id, Role::Text, text) {
                return self.fail_err(&err);
            }
        }
        0.0
    }

    /// `tick()` → 帧序号 / -1(P0–P7 单帧;须先 `finish(root)`)。
    pub fn tick(&mut self) -> f64 {
        let Some(root) = self.root else {
            return self.fail("finish(root) must be called before tick()");
        };
        match self.engine.tick_with_inputs(&self.graph, root, &[]) {
            #[allow(clippy::cast_precision_loss)]
            Ok(report) => report.frame as f64,
            Err(err) => self.fail_err(&err),
        }
    }

    /// `requestApproval(name)` → 审批请求 id / -1(Destructive 动作挂起)。
    pub fn request_approval(&mut self, name: &str) -> f64 {
        match self.hitl.request_approval(name) {
            #[allow(clippy::cast_precision_loss)]
            Ok(id) => id.0 as f64,
            Err(err) => self.fail_err(&err),
        }
    }

    /// `confirmApproval(id)` → 0 / -1(人工确认并一次性核销,再允许执行)。
    pub fn confirm_approval(&mut self, request: f64) -> f64 {
        if !request.is_finite() || request < 0.0 {
            return self.fail("invalid approval request id");
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let id = ApprovalRequestId(request as u64);
        match self.hitl.confirm(id, InputSource::Human) {
            Ok(proof) => match self.hitl.redeem(&proof) {
                Ok(()) => 0.0,
                Err(err) => self.fail_err(&err),
            },
            Err(err) => self.fail_err(&err),
        }
    }

    /// 待决审批数(`pendingApprovals()` 只读查询)。
    #[must_use]
    pub fn pending_approvals(&self) -> usize {
        self.hitl.pending_len()
    }

    /// `finish(root)` → 0 / -1(声明组建完成;`render()` 后开始 tick)。
    pub fn finish(&mut self, root: f64) -> f64 {
        let Some(node) = self.resolve(root) else {
            return self.fail("invalid root handle");
        };
        self.root = Some(node);
        // 声明面收口:单选列表内多于一项带选中位时只留文档序第一项(AX-M19)。
        if let Err(err) = self.engine.normalize_selections() {
            return self.fail_err(&err);
        }
        0.0
    }

    /// 渲染一帧并回读像素(P0–P7 单帧闭环;无平台窗口)。
    pub fn render(&mut self) -> Result<PixelBuffer, FormaError> {
        let root = self.root.ok_or_else(|| FormaError::InvalidOperation {
            reason: "finish(root) must be called before render()".to_owned(),
        })?;
        self.engine.tick(&self.graph, root)?;
        self.engine.backend.readback_rgba(None)
    }
}

/// 动作意图名 → 枚举(EI-07;未知值返回 `None` 由调用方报错)。
/// E-M9:`surface` 属性字面量 → 设计层表面角色(材质解析用,仅 `view` 合法)。
fn surface_role_from_str(s: &str) -> Option<forma_design::SurfaceRole> {
    use forma_design::SurfaceRole as Role;
    match s {
        "canvas" => Some(Role::Canvas),
        "elevated" => Some(Role::Elevated),
        "chrome" => Some(Role::Chrome),
        "transient" => Some(Role::Transient),
        "scrim" => Some(Role::Scrim),
        _ => None,
    }
}

// 设计层与内核层表面角色是同形异构的枚举,引擎表只收内核形态。
fn kernel_role(role: forma_design::SurfaceRole) -> SurfaceRole {
    match role {
        forma_design::SurfaceRole::Canvas => SurfaceRole::Canvas,
        forma_design::SurfaceRole::Elevated => SurfaceRole::Elevated,
        forma_design::SurfaceRole::Chrome => SurfaceRole::Chrome,
        forma_design::SurfaceRole::Transient => SurfaceRole::Transient,
        forma_design::SurfaceRole::Scrim => SurfaceRole::Scrim,
    }
}

fn parse_intent(s: &str) -> Option<ActionIntent> {
    match s {
        "primary" => Some(ActionIntent::Primary),
        "secondary" => Some(ActionIntent::Secondary),
        "destructive" => Some(ActionIntent::Destructive),
        _ => None,
    }
}

fn parse_align(s: &str) -> AlignItems {
    match s {
        "start" => AlignItems::Start,
        "center" => AlignItems::Center,
        "end" => AlignItems::End,
        _ => AlignItems::Stretch,
    }
}

fn parse_justify(s: &str) -> JustifyContent {
    match s {
        "start" => JustifyContent::Start,
        "center" => JustifyContent::Center,
        "end" => JustifyContent::End,
        "space_between" => JustifyContent::SpaceBetween,
        _ => JustifyContent::Start,
    }
}

fn parse_role(name: &str) -> Option<Role> {
    match name {
        "Button" | "button" => Some(Role::Button),
        "TextInput" | "input" => Some(Role::TextInput),
        "Switch" | "switch" => Some(Role::Switch),
        "Checkbox" | "checkbox" => Some(Role::Checkbox),
        "Radio" | "radio" => Some(Role::Radio),
        "Link" | "link" => Some(Role::Link),
        "Slider" | "slider" => Some(Role::Slider),
        "Tab" | "tab" => Some(Role::Tab),
        "TabPanel" | "tabpanel" => Some(Role::TabPanel),
        "Dialog" | "dialog" => Some(Role::Dialog),
        "Image" | "image" => Some(Role::Image),
        "Text" | "text" => Some(Role::Text),
        "Heading" | "heading" => Some(Role::Heading),
        "List" | "list" => Some(Role::List),
        "ListItem" | "listitem" => Some(Role::ListItem),
        "Navigation" | "navigation" => Some(Role::Navigation),
        "Generic" | "generic" => Some(Role::Generic),
        _ => None,
    }
}

/// Forma-TS 运行时:QuickJS 上下文 + 桥接状态。
///
/// 上下文与全局对象在首次 `eval` 时创建并**跨 eval 持久**(M3:组件脚本
/// 可以分多步执行,状态与已挂载视图保留在同一 JS 世界里)。
pub struct TsRuntime {
    state: Rc<RefCell<BridgeState>>,
    ctx: RefCell<Option<Context>>,
}

impl TsRuntime {
    /// 测试/宿主探针:句柄对应的内核节点(不触发渲染)。
    #[must_use]
    pub fn node_of_handle(&self, handle: f64) -> Option<NodeId> {
        self.state.borrow().resolve(handle)
    }

    /// 测试/宿主探针:最近一次 `finish` 的根节点(不触发渲染)。
    #[must_use]
    pub fn root_node(&self) -> Option<NodeId> {
        self.state.borrow().root
    }

    /// 测试/宿主探针:只读访问引擎(结构断言用,不推进帧循环)。
    #[must_use]
    pub fn engine(&self) -> std::cell::Ref<'_, FrameEngine> {
        std::cell::Ref::map(self.state.borrow(), |state| &state.engine)
    }

    /// 可变引擎访问(宿主测试/诊断用:订阅事件、灌输入等)。
    pub fn engine_mut(&self) -> std::cell::RefMut<'_, FrameEngine> {
        std::cell::RefMut::map(self.state.borrow_mut(), |state| &mut state.engine)
    }

    /// 带 P0 输入队列的帧推进(宿主每帧投递指针/滚轮/键盘事件)。
    pub fn tick_with_inputs(&self, inputs: &[EngineInput]) -> Result<TickReport, FormaError> {
        let mut state = self.state.borrow_mut();
        let root = state.root.ok_or_else(|| FormaError::InvalidOperation {
            reason: "finish(root) must be called before tick".to_owned(),
        })?;
        let BridgeState { engine, graph, .. } = &mut *state;
        engine.tick_with_inputs(graph, root, inputs)
    }

    /// 设置无障碍焦点(`ax.set_focus` 的宿主入口)。
    pub fn set_focus(&self, node: Option<NodeId>) -> Result<(), FormaError> {
        self.state.borrow_mut().engine.ax.set_focus(node)
    }

    /// 打开审批盾(core-engine §6.3/EI-07):保护节点屏蔽 Agent 合成输入。
    pub fn arm_approval_shield(&self, nodes: &[NodeId]) {
        self.state
            .borrow_mut()
            .engine
            .bus
            .arm_approval_shield(nodes.iter().copied());
    }

    /// 关闭审批盾。
    pub fn disarm_approval_shield(&self) {
        self.state.borrow_mut().engine.bus.disarm_approval_shield();
    }

    /// M7:排干桥回的用户动作(JS 侧 `forma.pollActions()`;窗口宿主每帧
    /// flush 与运行级取证共用同一入口)。
    #[must_use]
    pub fn poll_actions(&self) -> String {
        self.state.borrow_mut().poll_actions()
    }

    /// 新建运行时(视口宽高为逻辑 px;首次 `eval` 时惰性创建 QuickJS 上下文)。
    #[must_use]
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            state: Rc::new(RefCell::new(BridgeState::new(width, height))),
            ctx: RefCell::new(None),
        }
    }

    /// 执行 Forma-TS 组件脚本(`forma.*` 宿主 API 可用)。
    pub fn eval(&self, script: &str) -> Result<(), FormaError> {
        let mut slot = self.ctx.borrow_mut();
        if slot.is_none() {
            let rt = Runtime::new().map_err(js_err)?;
            let ctx = Context::full(&rt).map_err(js_err)?;
            ctx.with(|ctx| install(&ctx, Rc::clone(&self.state)))?;
            *slot = Some(ctx);
        }
        let ctx = slot.as_ref().ok_or_else(|| FormaError::InvalidOperation {
            reason: "Forma-TS context initialization failed".into(),
        })?;
        ctx.with(|ctx| -> Result<(), FormaError> {
            // 用户脚本包进 try/catch 并返回错误消息:QuickJS 的 eval 错误
            // Display 不含异常文本,统一走字符串结果回传。
            let wrapped = format!(
                "(function () {{ try {{\n{script}\n}} catch (e) {{ return String((e && e.message) || e); }} return \"\"; }})()"
            );
            match ctx.eval::<String, _>(wrapped) {
                Ok(message) if message.is_empty() => Ok(()),
                Ok(message) => Err(FormaError::InvalidOperation {
                    reason: format!("Forma-TS script error: {message}"),
                }),
                Err(err) => Err(FormaError::InvalidOperation {
                    reason: format!("Forma-TS script error: {err}"),
                }),
            }
        })
    }

    /// 渲染当前组件树为 RGBA8 像素。
    pub fn render(&self) -> Result<PixelBuffer, FormaError> {
        self.state.borrow_mut().render()
    }
}

fn js_err(err: rquickjs::Error) -> FormaError {
    FormaError::InvalidOperation {
        reason: format!("quickjs: {err}"),
    }
}

/// 注册 `forma` 全局对象(宿主 API 表)。
fn install(ctx: &Ctx<'_>, state: Rc<RefCell<BridgeState>>) -> Result<(), FormaError> {
    let forma = Object::new(ctx.clone()).map_err(js_err)?;
    let state_create = Rc::clone(&state);
    forma
        .set(
            "createNode",
            Function::new(ctx.clone(), move |kind: String, props: String| -> f64 {
                state_create.borrow_mut().create_node(&kind, &props)
            }),
        )
        .map_err(js_err)?;
    let state_append = Rc::clone(&state);
    forma
        .set(
            "appendChild",
            Function::new(ctx.clone(), move |parent: f64, child: f64| -> f64 {
                state_append.borrow_mut().append_child(parent, child)
            }),
        )
        .map_err(js_err)?;
    let state_remove = Rc::clone(&state);
    forma
        .set(
            "removeNode",
            Function::new(ctx.clone(), move |node: f64| -> f64 {
                state_remove.borrow_mut().remove_node(node)
            }),
        )
        .map_err(js_err)?;
    let state_insert = Rc::clone(&state);
    forma
        .set(
            "insertBefore",
            Function::new(
                ctx.clone(),
                move |parent: f64, child: f64, index: f64| -> f64 {
                    state_insert
                        .borrow_mut()
                        .insert_before(parent, child, index)
                },
            ),
        )
        .map_err(js_err)?;
    let state_text = Rc::clone(&state);
    forma
        .set(
            "setText",
            Function::new(ctx.clone(), move |node: f64, text: String| -> f64 {
                state_text.borrow_mut().set_text(node, &text)
            }),
        )
        .map_err(js_err)?;
    let state_ax = Rc::clone(&state);
    forma
        .set(
            "setAccessible",
            Function::new(
                ctx.clone(),
                move |node: f64, role: String, name: String| -> f64 {
                    state_ax.borrow_mut().set_accessible(node, &role, &name)
                },
            ),
        )
        .map_err(js_err)?;
    let state_finish = Rc::clone(&state);
    forma
        .set(
            "finish",
            Function::new(ctx.clone(), move |root: f64| -> f64 {
                state_finish.borrow_mut().finish(root)
            }),
        )
        .map_err(js_err)?;
    let state_err = Rc::clone(&state);
    forma
        .set(
            "lastError",
            Function::new(ctx.clone(), move || -> String {
                state_err.borrow().last_error.clone().unwrap_or_default()
            }),
        )
        .map_err(js_err)?;
    let state_update = Rc::clone(&state);
    forma
        .set(
            "updateNode",
            Function::new(ctx.clone(), move |node: f64, props: String| -> f64 {
                state_update.borrow_mut().update_node(node, &props)
            }),
        )
        .map_err(js_err)?;
    let state_tick = Rc::clone(&state);
    forma
        .set(
            "tick",
            Function::new(ctx.clone(), move || -> f64 {
                state_tick.borrow_mut().tick()
            }),
        )
        .map_err(js_err)?;
    let state_request = Rc::clone(&state);
    forma
        .set(
            "requestApproval",
            Function::new(ctx.clone(), move |name: String| -> f64 {
                state_request.borrow_mut().request_approval(&name)
            }),
        )
        .map_err(js_err)?;
    let state_confirm = Rc::clone(&state);
    forma
        .set(
            "confirmApproval",
            Function::new(ctx.clone(), move |request: f64| -> f64 {
                state_confirm.borrow_mut().confirm_approval(request)
            }),
        )
        .map_err(js_err)?;
    let state_pending = Rc::clone(&state);
    forma
        .set(
            "pendingApprovals",
            Function::new(ctx.clone(), move || -> f64 {
                #[allow(clippy::cast_precision_loss)]
                let count = state_pending.borrow().pending_approvals() as f64;
                count
            }),
        )
        .map_err(js_err)?;
    let state_poll = Rc::clone(&state);
    forma
        .set(
            "__pollActionsRaw",
            Function::new(ctx.clone(), move || -> String {
                state_poll.borrow_mut().poll_actions()
            }),
        )
        .map_err(js_err)?;
    ctx.globals().set("forma", forma).map_err(js_err)?;
    ctx.eval::<(), _>(
        "forma.pollActions = function () { return JSON.parse(forma.__pollActionsRaw()); };",
    )
    .map_err(js_err)?;
    // 内嵌 Forma-TS 反应式核心(显式零魔法;SSOT 见 packages/forma-ts/src/forma.js)。
    ctx.eval::<(), _>(FORMA_JS).map_err(js_err)?;
    Ok(())
}

impl core::fmt::Debug for TsRuntime {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TsRuntime").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn create_node_returns_monotonic_handles() {
        let mut state = BridgeState::new(100, 80);
        let a = state.create_node("view", "{}");
        let b = state.create_node("text", r#"{"role":"title"}"#);
        assert!((a - 1.0).abs() < f64::EPSILON);
        assert!((b - 2.0).abs() < f64::EPSILON);
        assert_eq!(state.handles.len(), 2);
    }

    #[test]
    fn embedded_runtime_matches_npm_package_ssot() {
        // M6 SSOT:`packages/forma-ts/src/forma.js` 是运行时唯一真源,include_str!
        // 内嵌副本必须与 npm 包文件逐字节一致(两份副本即漂移起点)。
        let ssot = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../packages/forma-ts/src/forma.js");
        let on_disk = std::fs::read_to_string(ssot).expect("npm 包运行时存在");
        assert_eq!(FORMA_JS, on_disk);
    }

    #[test]
    fn typescript_source_runs_after_type_strip() {
        // M6 直跑管线:与 examples/ts_demo.rs 同一链路 —— TS 类型标注剥离后
        // 即可在宿主求值("TS 即构建产物")。
        fn strip_typescript(filename: &str, source: &str) -> String {
            // M6 管线(与 examples/ts_demo.rs 同链路):oxc 解析 → typescript
            // transform 剥型 → codegen 重渲 JS。
            let allocator = oxc_allocator::Allocator::default();
            let mut parsed =
                oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::ts()).parse();
            assert!(
                parsed.errors.is_empty(),
                "inline TS parses: {:?}",
                parsed.errors.first().map(|e| e.message.to_string()),
            );
            let semantic = oxc_semantic::SemanticBuilder::new().build(&parsed.program);
            let transformed = oxc_transformer::Transformer::new(
                &allocator,
                std::path::Path::new(filename),
                &oxc_transformer::TransformOptions::default(),
            )
            .build_with_scoping(semantic.semantic.into_scoping(), &mut parsed.program);
            assert!(
                transformed.errors.is_empty(),
                "TS transform succeeds: {:?}",
                transformed.errors.first().map(|e| e.message.to_string()),
            );
            oxc_codegen::Codegen::new().build(&parsed.program).code
        }
        let ts = concat!(
            "interface Counts { total: number }\n",
            "const counts: Counts = { total: 3 };\n",
            "FormaTS.h(\"text\", { role: \"caption\", text: \"共 \" + counts.total + \" 项\" });\n",
        );
        let js = strip_typescript("inline.ts", ts);
        assert!(
            !js.contains("interface Counts"),
            "type declarations are erased"
        );
        let runtime = TsRuntime::new(120, 80);
        runtime.eval(&js).expect("stripped typescript evaluates");
    }

    #[test]
    fn anonymous_view_is_not_registered() {
        let mut state = BridgeState::new(100, 80);
        state.create_node("view", "{}");
        state.create_node("view", r#"{"name":"侧栏"}"#);
        let (anonymous, named) = (
            state.handles.get(&1).copied().unwrap(),
            state.handles.get(&2).copied().unwrap(),
        );
        assert!(!state.engine.ax.is_registered(anonymous));
        assert_eq!(state.engine.ax.role(named), Ok(Role::Generic));
        assert_eq!(state.engine.ax.name(named).unwrap(), "侧栏");
    }

    #[test]
    fn set_accessible_turns_anonymous_view_into_anchor() {
        let mut state = BridgeState::new(100, 80);
        let view = state.create_node("view", "{}");
        assert!(
            !state
                .engine
                .ax
                .is_registered(state.handles.get(&1).copied().unwrap())
        );
        assert_eq!(state.set_accessible(view, "generic", "卡片"), 0.0);
        assert_eq!(
            state
                .engine
                .ax
                .name(state.handles.get(&1).copied().unwrap())
                .unwrap(),
            "卡片"
        );
    }

    #[test]
    fn surface_prop_binds_material_and_rejects_unknown_role() {
        let mut state = BridgeState::new(100, 80);
        let card = state.create_node("view", r#"{"surface":"chrome"}"#);
        let node = state.handles.get(&1).copied().unwrap();
        assert_eq!(state.engine.surface_role(node), Some(SurfaceRole::Chrome));
        // 材质底色应为 chrome 玻璃档:填充 alpha 跟随 glass_opacity(非零)。
        let alpha = state.engine.surface_fill_alpha(node);
        let glass = state.engine.adaptive_environment().glass_opacity;
        assert!(
            (alpha - glass).abs() < 1e-4,
            "chrome alpha 应等于 glass_opacity"
        );
        let _ = card;

        let bad = state.create_node("view", r#"{"surface":"frosted"}"#);
        assert!((bad + 1.0).abs() < f64::EPSILON);
        assert!(state.last_error.is_some());
    }

    #[test]
    fn invalid_json_returns_minus_one_with_error() {
        let mut state = BridgeState::new(100, 80);
        let h = state.create_node("view", "{bad json");
        assert!((h + 1.0).abs() < f64::EPSILON);
        assert!(state.last_error.is_some());
    }

    #[test]
    fn create_node_accepts_selected_prop() {
        let mut state = BridgeState::new(160, 120);
        let item = state.create_node(
            "view",
            r#"{"name":"FormaUI Core","role":"listitem","selected":true,"width":104}"#,
        );
        assert!(item > 0.0, "{:?}", state.last_error);
        let node = state.handles.get(&1).copied().unwrap();
        assert_eq!(state.engine.ax.role(node).unwrap(), Role::ListItem);
        assert_eq!(state.engine.ax.name(node).unwrap(), "FormaUI Core");
        assert!(
            state
                .engine
                .ax
                .states(node)
                .unwrap()
                .intersects(AxStates::SELECTED),
            "selected prop 落为 SELECTED 状态位"
        );
        // 未声明 selected 的同角色节点不带选中位。
        let other = state.create_node(
            "view",
            r#"{"name":"FormaUI Harness","role":"listitem","width":104}"#,
        );
        assert!(other > 0.0, "{:?}", state.last_error);
        let other = state.handles.get(&2).copied().unwrap();
        assert!(
            !state
                .engine
                .ax
                .states(other)
                .unwrap()
                .intersects(AxStates::SELECTED)
        );
    }

    #[test]
    fn append_child_links_handles() {
        let mut state = BridgeState::new(100, 80);
        let root = state.create_node("view", "{}");
        let child = state.create_node("text", "{}");
        assert!((state.append_child(root, child) - 0.0).abs() < f64::EPSILON);
        let root_id = state.handles.get(&1).copied().unwrap();
        let child_id = state.handles.get(&2).copied().unwrap();
        assert_eq!(state.engine.tree.parent(child_id).unwrap(), Some(root_id));
    }

    #[test]
    fn set_text_applies_role_font_size() {
        let mut state = BridgeState::new(100, 80);
        let title = state.create_node("text", r#"{"role":"title"}"#);
        assert!((state.set_text(title, "Hello") - 0.0).abs() < f64::EPSILON);
        let node = state.handles.get(&1).copied().unwrap();
        let leaf = state.engine.leaf_texts.get(&node).unwrap();
        let expected = f32::from(state.tokens.type_scale.title);
        assert!((leaf.font_size - expected).abs() < f32::EPSILON);
        assert_eq!(leaf.weight, 600);
    }

    #[test]
    fn unknown_kind_is_rejected() {
        let mut state = BridgeState::new(100, 80);
        let h = state.create_node("canvas", "{}");
        assert!((h + 1.0).abs() < f64::EPSILON);
        assert!(
            state
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("unknown node kind")
        );
    }

    #[test]
    fn update_node_rewrites_text_and_role() {
        let mut state = BridgeState::new(120, 90);
        let text = state.create_node("text", "{}");
        assert!(text >= 0.0);
        let rc = state.update_node(text, r#"{"text":"新的文本","role":"caption"}"#);
        assert_eq!(rc, 0.0);
        let node = state.resolve(text).unwrap();
        assert_eq!(state.engine.ax.name(node).unwrap(), "新的文本");
        assert_eq!(state.roles.get(&node).copied(), Some(TextRole::Caption));
    }

    // 样式表直写后未失效布局会让 updateNode 的几何属性静默不生效(AX-M11 对拍 M7 暴露)。
    #[test]
    fn update_node_style_change_relayouts() {
        let mut state = BridgeState::new(120, 90);
        let root = state.create_node("view", r#"{"width":120,"height":80,"padding":10}"#);
        let child = state.create_node("button", r#"{"width":60,"height":30}"#);
        assert_eq!(state.append_child(root, child), 0.0);
        assert_eq!(state.finish(root), 0.0);
        assert!(state.tick() >= 0.0);
        let node = state.resolve(child).unwrap();
        assert_eq!(state.engine.hit_rect(node), Some([10, 10, 60, 30]));
        assert_eq!(state.update_node(root, r#"{"padding":24}"#), 0.0);
        assert!(state.tick() >= 0.0);
        assert_eq!(state.engine.hit_rect(node), Some([24, 24, 60, 30]));
    }

    #[test]
    fn tick_advances_frame_after_finish() {
        let mut state = BridgeState::new(120, 90);
        let root = state.create_node("view", r#"{"width":120,"height":90}"#);
        let text = state.create_node("text", r#"{"role":"body"}"#);
        assert!(root >= 0.0 && text >= 0.0);
        assert_eq!(state.append_child(root, text), 0.0);
        assert_eq!(state.finish(root), 0.0);
        let first = state.tick();
        let second = state.tick();
        assert!(first >= 0.0);
        assert_eq!(second, first + 1.0);
    }

    #[test]
    fn approval_roundtrip_is_single_use() {
        let mut state = BridgeState::new(64, 48);
        let request = state.request_approval("archive");
        assert_eq!(request, 0.0);
        assert_eq!(state.pending_approvals(), 1);
        assert_eq!(state.confirm_approval(request), 0.0);
        assert_eq!(state.pending_approvals(), 0);
        // 一次性核销:同 id 重放一律失败。
        assert_eq!(state.confirm_approval(request), -1.0);
        assert!(
            state
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("approval")
        );
    }

    #[test]
    fn unknown_approval_fails_closed() {
        let mut state = BridgeState::new(64, 48);
        assert_eq!(state.confirm_approval(99.0), -1.0);
    }

    #[test]
    fn render_requires_finish() {
        let mut state = BridgeState::new(100, 80);
        let err = state.render().unwrap_err();
        assert!(err.to_string().contains("finish(root)"));
    }

    #[test]
    fn selection_controls_carry_a_marker_before_the_label() {
        let mut state = BridgeState::new(100, 80);
        let first = state.create_node("checkbox", r#"{"name":"接收通知","checked":true}"#);
        assert_eq!(first, 1.0);
        let control = state.handles.get(&1).copied().unwrap();
        let children = state.engine.tree.children(control).unwrap();
        assert_eq!(children.len(), 2, "选择控件 = 标记 + 标签");
        let (marker, label) = (children[0], children[1]);
        let style = state.engine.styles.get(&marker).unwrap();
        assert_eq!(style.size.width, Dimension::length(SELECTION_MARKER_PX));
        assert_eq!(style.size.height, Dimension::length(SELECTION_MARKER_PX));
        assert_eq!(
            state.engine.colors.get(&marker),
            Some(&state.tokens.colors.accent)
        );
        assert!(
            !state.engine.ax.is_registered(marker),
            "标记是匿名装饰,不进语义树"
        );
        assert!(state.engine.leaf_texts.contains_key(&label));

        let second = state.create_node("radio", r#"{"name":"标准版","disabled":true}"#);
        let control = state.handles.get(&(second as u64)).copied().unwrap();
        let children = state.engine.tree.children(control).unwrap();
        assert_eq!(
            state.engine.colors.get(&children[0]),
            Some(&[200, 200, 200, 255])
        );
    }

    // E-M8:调色板索引写色同步绑定语义角色,换令牌集后节点随之换色。
    #[test]
    fn palette_colors_follow_resolved_tokens() {
        use forma_design::primitives::MaterialTier;

        let mut state = BridgeState::new(100, 80);
        assert!(
            state.engine.resolved_tokens().is_some(),
            "组合根在建立时注入基线令牌集"
        );
        assert_eq!(
            state.engine.focus_ring_color,
            state.tokens.colors.focus_ring
        );
        let card = state.create_node("view", r#"{"width":40,"height":40,"background":2}"#);
        let card = state.handles.get(&(card as u64)).copied().unwrap();
        assert_eq!(state.engine.color_role(card), Some(ColorRole::Elevated));
        let label = state.create_node("text", r#"{"color":6}"#);
        let label = state.handles.get(&(label as u64)).copied().unwrap();
        assert_eq!(state.engine.color_role(label), Some(ColorRole::OnAccent));

        let high = forma_design::resolve_tokens(&DefaultPack, MaterialTier::HighContrast);
        assert_ne!(high.get(ColorRole::OnAccent), state.tokens.colors.on_accent);
        state.engine.set_resolved_tokens(high);
        assert_eq!(
            state.engine.node_color(card),
            Some(high.get(ColorRole::Elevated))
        );
        assert_eq!(
            state.engine.node_color(label),
            Some(high.get(ColorRole::OnAccent))
        );
        // 字面色未被改写。
        assert_eq!(
            state.engine.colors.get(&card),
            Some(&state.tokens.colors.elevated)
        );
        assert_eq!(
            state.engine.colors.get(&label),
            Some(&state.tokens.colors.on_accent)
        );
    }

    // AX-M19:`multiselectable` 只属于列表容器。
    #[test]
    fn multiselectable_requires_list_role() {
        let mut state = BridgeState::new(100, 80);
        let item = state.create_node(
            "view",
            r#"{"name":"FormaUI Harness","role":"listitem","multiselectable":true}"#,
        );
        assert!(item < 0.0);
        assert_eq!(
            state.last_error.as_deref(),
            Some("`multiselectable` requires role \"list\"")
        );
    }

    // AX-M19:声明面收口——单选列表里两项都声明 selected 时只留文档序第一项。
    #[test]
    fn finish_keeps_first_selected_item_in_single_select_lists() {
        let mut state = BridgeState::new(200, 120);
        let list = state.create_node("view", r#"{"name":"项目列表","role":"list"}"#);
        let first = state.create_node(
            "view",
            r#"{"name":"甲","role":"listitem","selected":true,"width":80,"height":20}"#,
        );
        let second = state.create_node(
            "view",
            r#"{"name":"乙","role":"listitem","selected":true,"width":80,"height":20}"#,
        );
        for item in [first, second] {
            assert!(
                state.append_child(list, item) >= 0.0,
                "{:?}",
                state.last_error
            );
        }
        assert!(state.finish(list) >= 0.0, "{:?}", state.last_error);
        let list = state.handles.get(&(list as u64)).copied().unwrap();
        let first = state.handles.get(&(first as u64)).copied().unwrap();
        let second = state.handles.get(&(second as u64)).copied().unwrap();
        assert_eq!(state.engine.selection(list).unwrap(), vec![first]);
        assert!(
            !state
                .engine
                .ax
                .states(second)
                .unwrap()
                .intersects(AxStates::SELECTED)
        );
    }

    // AX-M19:`updateNode` 的选择写入走引擎联动——单选互斥,切到多选后可累加。
    #[test]
    fn update_node_selection_follows_list_mode() {
        let mut state = BridgeState::new(200, 120);
        let list = state.create_node("view", r#"{"name":"项目列表","role":"list"}"#);
        let first = state.create_node(
            "view",
            r#"{"name":"甲","role":"listitem","selected":true,"width":80,"height":20}"#,
        );
        let second = state.create_node(
            "view",
            r#"{"name":"乙","role":"listitem","width":80,"height":20}"#,
        );
        for item in [first, second] {
            assert!(
                state.append_child(list, item) >= 0.0,
                "{:?}",
                state.last_error
            );
        }
        assert!(state.finish(list) >= 0.0, "{:?}", state.last_error);
        let list_node = state.handles.get(&(list as u64)).copied().unwrap();
        let first_node = state.handles.get(&(first as u64)).copied().unwrap();
        let second_node = state.handles.get(&(second as u64)).copied().unwrap();

        assert!(state.update_node(second, r#"{"selected":true}"#) >= 0.0);
        assert_eq!(
            state.engine.selection(list_node).unwrap(),
            vec![second_node],
            "单选:后选的顶掉先选的"
        );

        assert!(state.update_node(list, r#"{"multiselectable":true}"#) >= 0.0);
        assert!(state.update_node(first, r#"{"selected":true}"#) >= 0.0);
        assert_eq!(
            state.engine.selection(list_node).unwrap(),
            vec![first_node, second_node],
            "多选:选择累加并按文档序回传"
        );
    }

    // M-9b:布局期([P3,P7])树变更被调度器守卫拒绝,帧外恢复。
    // (PHASE-8-FRAMELOOP-GUARDS-M1 §2.3;core-engine §4.1 P3 行)
    // 修整:调度器借用收进作用域块,不跨 state 方法调用(规避 E0499)。
    #[test]
    fn bridge_mutations_reject_during_write_guard() {
        let mut state = BridgeState::new(200, 120);
        let parent = state.create_node("view", r#"{"name":"容器"}"#);
        let child = state.create_node("view", r#"{"name":"甲"}"#);
        let later = state.create_node("view", r#"{"name":"乙"}"#);
        assert!(
            state.append_child(parent, child) >= 0.0,
            "{:?}",
            state.last_error
        );

        // 帧内推进到 P3:守卫区间开始,树变更须被拒。
        {
            let sched = &mut state.engine.scheduler;
            sched.begin_frame().unwrap();
            sched
                .advance_to(forma_kernel::FramePhase::ReactiveFlush)
                .unwrap();
            sched
                .advance_to(forma_kernel::FramePhase::TreeAdaptiveResolve)
                .unwrap();
            sched
                .advance_to(forma_kernel::FramePhase::LayoutTextCoPass)
                .unwrap();
        }
        assert_eq!(
            state.append_child(parent, later),
            -1.0,
            "布局期增删节点须被守卫拒绝"
        );
        assert!(state.last_error.is_some(), "拒绝须留可读错误");

        // 收帧解除守卫:变更恢复。
        {
            let sched = &mut state.engine.scheduler;
            sched.end_frame();
        }
        assert!(
            state.append_child(parent, later) >= 0.0,
            "{:?}",
            state.last_error
        );
    }

    fn key_input(key: forma_kernel::Key) -> EngineInput {
        EngineInput {
            event_type: EventType::KeyDown,
            source: InputSource::Human,
            at: Point { x: 0.0, y: 0.0 },
            delta: 0.0,
            key: Some(key),
            shift: false,
        }
    }

    fn bridge_with_button() -> (BridgeState, NodeId, f64) {
        let mut state = BridgeState::new(240, 160);
        let root = state.create_node(
            "view",
            r#"{"name":"root","width":240,"height":160,"padding":20,"gap":8}"#,
        );
        let button = state.create_node("button", r#"{"label":"点我","width":120,"height":40}"#);
        assert!(
            state.append_child(root, button) >= 0.0,
            "{:?}",
            state.last_error
        );
        assert!(
            state.set_accessible(button, "button", "点我") >= 0.0,
            "{:?}",
            state.last_error
        );
        assert!(state.finish(root) >= 0.0, "{:?}", state.last_error);
        let root_node = state.root.expect("root registered");
        (state, root_node, button)
    }

    #[test]
    fn enter_on_focused_button_reports_action_with_handle_and_name() {
        let (mut state, root, _button) = bridge_with_button();
        assert_eq!(state.poll_actions(), "[]", "未交互时队列为空");
        state
            .engine
            .tick_with_inputs(
                &state.graph,
                root,
                &[
                    key_input(forma_kernel::Key::Tab),
                    key_input(forma_kernel::Key::Enter),
                ],
            )
            .expect("tick");
        let actions = state.poll_actions();
        assert!(actions.contains("\"kind\":\"click\""), "{actions}");
        assert!(actions.contains("\"name\":\"点我\""), "{actions}");
        assert!(actions.contains("\"node\":2"), "{actions}");
        assert_eq!(state.poll_actions(), "[]", "排干后队列为空");
    }

    #[test]
    fn pointer_click_on_button_reports_action() {
        let (mut state, root, _button) = bridge_with_button();
        let press = |event_type| EngineInput {
            event_type,
            source: InputSource::Human,
            at: Point { x: 80.0, y: 40.0 }, // padding 20 + 按钮中心(60,20)
            delta: 0.0,
            key: None,
            shift: false,
        };
        // P0 命中查 taffy 布局缓存:先渲染一帧预热,指针事件才落得到按钮。
        state.render().expect("warmup layout");
        state
            .engine
            .tick_with_inputs(
                &state.graph,
                root,
                &[press(EventType::PointerDown), press(EventType::PointerUp)],
            )
            .expect("tick");
        let actions = state.poll_actions();
        assert!(actions.contains("\"name\":\"点我\""), "{actions}");
        assert!(actions.contains("\"node\":2"), "{actions}");
    }

    #[test]
    fn removing_button_unregisters_action_listener() {
        let (mut state, _root, button) = bridge_with_button();
        assert_eq!(state.action_listeners.len(), 1, "按钮创建时注册动作监听器");
        assert!(state.remove_node(button) >= 0.0, "{:?}", state.last_error);
        assert_eq!(
            state.action_listeners.len(),
            0,
            "节点回收时同步注销,护栏不被慢性挤占"
        );
    }

    #[test]
    fn window_flush_loop_updates_state_and_pixels() {
        let runtime = TsRuntime::new(240, 160);
        let script = [
            "const app = FormaTS.defineView({",
            "  state: () => ({ hits: 0 }),",
            "  render: (vm) => {",
            "    const hits = vm.state.hits.get();",
            "    return FormaTS.h('view', { name: 'root', width: 240, height: 160, padding: 20, gap: 8 },",
            "      FormaTS.h('button', { key: 'b', label: '增加', width: 120, height: 40 }),",
            "      FormaTS.h('text', { key: 't', role: 'body', text: 'hits=' + hits, color: 3 }));",
            "  },",
            "});",
            "if (app.mount() < 0) throw new Error(forma.lastError());",
            "globalThis.app = app;",
            "globalThis.__flush = function () {",
            "  for (const action of forma.pollActions()) {",
            "    if (action.name === '增加') app.state.hits.set(app.state.hits.get() + 1);",
            "  }",
            "};",
        ]
        .join("\n");
        runtime.eval(&script).expect("script mounts");
        let before = runtime.render().expect("render");
        runtime
            .tick_with_inputs(&[
                key_input(forma_kernel::Key::Tab),
                key_input(forma_kernel::Key::Enter),
            ])
            .expect("tick");
        runtime.eval("globalThis.__flush();").expect("flush");
        runtime
            .eval(
                "if (app.state.hits.get() !== 1) throw new Error('hits=' + app.state.hits.get());",
            )
            .expect("count incremented via pollActions flush");
        let after = runtime.render().expect("render");
        assert_ne!(before.rgba, after.rgba, "状态变更必须体现在像素");
        assert_eq!(runtime.poll_actions(), "[]", "flush 已排干动作");
    }
}
