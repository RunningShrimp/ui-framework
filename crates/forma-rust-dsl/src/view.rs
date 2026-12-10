//! 声明式视图树 M1(§7.2 示例 B 的构建器子集)。
//!
//! 视图形状是纯数据(无回调、无借用生命周期):构建期零 IO,挂载期一次性
//! 写入 `NodeArena`;事件与动态差量由引擎 M2 承接。

use forma_design::dlp::{DefaultPack, DesignLanguagePack};
use forma_design::typography::{TextRole, text_metrics};
use forma_design::{
    SELECTION_MARKER_PX, ScrollOrientation, ScrollViewProps, selection_label_rgba,
    selection_marker_rgba,
};
use forma_kernel::{ActionIntent, AxStates, RiskTier, Role};

/// 交叉轴对齐(子项在容器交叉轴上的落位;对拍 M11)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum Align {
    /// 拉伸填满交叉轴(布局默认)。
    #[default]
    Stretch,
    /// 对齐交叉轴起点。
    Start,
    /// 在交叉轴上居中(控件内标签的落位)。
    Center,
    /// 对齐交叉轴终点。
    End,
}

/// 主轴对齐(子项沿容器主轴的分布;对拍 M11)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum Justify {
    /// 从主轴起点依次排布(布局默认)。
    #[default]
    Start,
    /// 在主轴上居中。
    Center,
    /// 靠主轴终点。
    End,
}

/// 主轴方向(容器子项排列)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Direction {
    /// 横排。
    Row,
    /// 纵排。
    Column,
}

/// 视图形状。
#[derive(Clone, Debug)]
pub enum View {
    /// 容器元素(布局 + 语义 + 可选底色)。
    Element(Element),
    /// 文本叶子。
    Text(Text),
    /// 按钮快捷件(内部展开为「容器 + 文本」并带默认强调底色)。
    Button(Button),
    /// 滚动容器快捷件(按 [`ScrollViewProps`] 契约展开为裁剪容器)。
    ScrollView(ScrollView),
    /// 文本输入框快捷件(M8:表单元数据跨端一致)。
    Input(Input),
    /// 复选快捷件(M8;展开为「行容器 + 标签文本」)。
    Checkbox(Checkbox),
    /// 单选快捷件(M8;展开为「行容器 + 标签文本」)。
    Radio(Radio),
}

impl From<Element> for View {
    fn from(element: Element) -> Self {
        Self::Element(element)
    }
}

impl From<Text> for View {
    fn from(text: Text) -> Self {
        Self::Text(text)
    }
}

impl From<Button> for View {
    fn from(button: Button) -> Self {
        Self::Button(button)
    }
}

impl From<Input> for View {
    fn from(input: Input) -> Self {
        Self::Input(input)
    }
}

impl From<Checkbox> for View {
    fn from(checkbox: Checkbox) -> Self {
        Self::Checkbox(checkbox)
    }
}

impl From<Radio> for View {
    fn from(radio: Radio) -> Self {
        Self::Radio(radio)
    }
}

impl From<ScrollView> for View {
    fn from(scroll: ScrollView) -> Self {
        Self::ScrollView(scroll)
    }
}

impl View {
    /// 列表键(M5 键控差量;`ScrollView` 恒为 `None`,混入列表即退索引语义)。
    #[must_use]
    pub fn key(&self) -> Option<&str> {
        match self {
            View::Element(element) => element.key.as_deref(),
            View::Text(text) => text.key.as_deref(),
            View::Button(button) => button.key.as_deref(),
            View::Input(input) => input.key.as_deref(),
            View::Checkbox(checkbox) => checkbox.key.as_deref(),
            View::Radio(radio) => radio.key.as_deref(),
            View::ScrollView(_) => None,
        }
    }
}

/// 容器元素:方向/间距/内边距/尺寸/底色 + 语义角色 + 可选列键。
#[derive(Clone, Debug)]
pub struct Element {
    /// 列表键(M5 键控差量;同一父级内须唯一)。
    pub key: Option<String>,
    /// 无障碍角色(P2 校验:交互角色必须有非空名)。
    pub role: Role,
    /// 无障碍名(可空;空名不登记)。
    pub name: String,
    /// 无障碍状态位掩码(选中/禁用等;M8 表单元数据)。
    pub states: AxStates,
    /// 动作意图(EI-07:`Destructive` 的默认 Enter/Space 提交被内核拦截)。
    pub intent: ActionIntent,
    /// 主轴方向。
    pub direction: Direction,
    /// 交叉轴对齐(默认 [`Align::Stretch`])。
    pub align: Align,
    /// 主轴对齐(默认 [`Justify::Start`])。
    pub justify: Justify,
    /// 子项间距(px)。
    pub gap: f32,
    /// 内边距(px,四边等值)。
    pub padding: f32,
    /// 底色(非预乘 RGBA8;`None` 不绘制)。
    pub fill: Option<[u8; 4]>,
    /// 固定宽度(px;`None` 由布局决定)。
    pub width: Option<f32>,
    /// 固定高度(px;`None` 由布局决定)。
    pub height: Option<f32>,
    /// 是否裁剪溢出内容(滚动容器与浮层用;ADR-007)。
    pub overflow_hidden: bool,
    /// 表面角色(E-M9:声明后按当前环境解析材质绑定,像素上优先于 `fill`)。
    pub surface: Option<forma_design::SurfaceRole>,
    /// 子视图。
    pub children: Vec<View>,
}

impl Element {
    /// 新容器(带语义角色与名字;默认纵排、零间距)。
    #[must_use]
    pub fn new(role: Role, name: impl Into<String>) -> Self {
        Self {
            key: None,
            role,
            name: name.into(),
            states: AxStates::default(),
            intent: ActionIntent::Primary,
            direction: Direction::Column,
            align: Align::Stretch,
            justify: Justify::Start,
            gap: 0.0,
            padding: 0.0,
            fill: None,
            width: None,
            height: None,
            overflow_hidden: false,
            surface: None,
            children: Vec::new(),
        }
    }

    /// 声明表面角色(E-M9;材质档位随 `AdaptiveEnvironment` 解析)。
    #[must_use]
    pub fn surface(mut self, role: forma_design::SurfaceRole) -> Self {
        self.surface = Some(role);
        self
    }

    /// 声明动作意图(EI-07;默认 [`ActionIntent::Primary`])。
    #[must_use]
    pub fn intent(mut self, intent: ActionIntent) -> Self {
        self.intent = intent;
        self
    }

    /// 标记为破坏性操作:内核拦截默认 Enter/Space 提交,仅显式点击可达(EI-07)。
    #[must_use]
    pub fn destructive(self) -> Self {
        self.intent(ActionIntent::Destructive)
    }

    /// 纵排容器(纯布局,无语义名)。
    #[must_use]
    pub fn column(gap: f32) -> Self {
        let mut element = Self::new(Role::Generic, "");
        element.direction = Direction::Column;
        element.gap = gap;
        element
    }

    /// 横排容器(纯布局,无语义名)。
    #[must_use]
    pub fn row(gap: f32) -> Self {
        let mut element = Self::new(Role::Generic, "");
        element.direction = Direction::Row;
        element.gap = gap;
        element
    }

    /// 设置主轴方向。
    #[must_use]
    pub fn direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    /// 设置交叉轴对齐(对拍 M11:控件内标签与 Forma-TS 同源居中)。
    #[must_use]
    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// 设置主轴对齐。
    #[must_use]
    pub fn justify(mut self, justify: Justify) -> Self {
        self.justify = justify;
        self
    }

    /// 设置列表键(M5 键控差量)。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置子项间距。
    #[must_use]
    pub fn with_gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    /// 设置内边距。
    #[must_use]
    pub fn padding(mut self, padding: f32) -> Self {
        self.padding = padding;
        self
    }

    /// 设置无障碍状态位(选中/禁用等;M8 表单元数据)。
    #[must_use]
    pub fn states(mut self, states: AxStates) -> Self {
        self.states = states;
        self
    }

    /// 设置底色。
    #[must_use]
    pub fn fill(mut self, rgba: [u8; 4]) -> Self {
        self.fill = Some(rgba);
        self
    }

    /// 设置固定宽度。
    #[must_use]
    pub fn width(mut self, px: f32) -> Self {
        self.width = Some(px);
        self
    }

    /// 设置固定高度。
    #[must_use]
    pub fn height(mut self, px: f32) -> Self {
        self.height = Some(px);
        self
    }

    /// 裁剪溢出内容(滚动容器/浮层;`Overflow::Hidden`)。
    #[must_use]
    pub fn clip(mut self) -> Self {
        self.overflow_hidden = true;
        self
    }

    /// 追加子视图。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }
}

/// 文本语义档(platform-dlp §3.3 字号阶梯;数值取默认 DLP 的排版令牌)。
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum TextKind {
    /// 标题:字号表 title 档,semibold。
    Title,
    /// 正文:字号表 body 档,regular。
    Body,
    /// 说明:字号表 caption 档,regular。
    Caption,
}

impl TextKind {
    /// 对应的排版语义角色。
    #[must_use]
    pub const fn role(self) -> TextRole {
        match self {
            TextKind::Title => TextRole::Title,
            TextKind::Body => TextRole::Body,
            TextKind::Caption => TextRole::Caption,
        }
    }

    /// 字号、字重与行高(px):取默认 DLP 的排版令牌,与 Forma-TS 同源(对拍 M11)。
    #[must_use]
    pub fn style(self) -> (f32, u16, f32) {
        text_metrics(DefaultPack.tokens().type_scale, self.role())
    }
}

/// 文本叶子。
#[derive(Clone, Debug)]
pub struct Text {
    /// 列表键(M5 键控差量;同一父级内须唯一)。
    pub key: Option<String>,
    /// 语义档。
    pub kind: TextKind,
    /// 内容。
    pub content: String,
    /// 文字色(非预乘 RGBA8;`None` 沿用默认)。
    pub color: Option<[u8; 4]>,
}

impl Text {
    /// 正文文本。
    #[must_use]
    pub fn new(content: impl Into<String>) -> Self {
        Self {
            key: None,
            kind: TextKind::Body,
            content: content.into(),
            color: None,
        }
    }

    /// 标题文本。
    #[must_use]
    pub fn title(content: impl Into<String>) -> Self {
        Self {
            kind: TextKind::Title,
            ..Self::new(content)
        }
    }

    /// 说明文本。
    #[must_use]
    pub fn caption(content: impl Into<String>) -> Self {
        Self {
            kind: TextKind::Caption,
            ..Self::new(content)
        }
    }

    /// 设置文字色。
    #[must_use]
    pub fn color(mut self, rgba: [u8; 4]) -> Self {
        self.color = Some(rgba);
        self
    }

    /// 设置列表键(M5 键控差量)。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }
}

/// 按钮的 UI-as-API 声明:同一交互同时暴露给人类点击与 AI Agent 工具调用。
///
/// 规范锚点:core-engine §7.2 `agentAction(...)`,ai-native §2.3 族 2
/// `forma/invoke_agent_action`(`Destructive` 必挂 HITL 审批盾)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentActionTool {
    /// 行动名(全局唯一,宿主映射为 MCP 工具名)。
    pub name: String,
    /// 一句可读描述(AI 选工具依据,不得为空)。
    pub description: String,
    /// 风险分级(ReadOnly/ReversibleMutation/Destructive)。
    pub risk: RiskTier,
}

impl AgentActionTool {
    /// 新建声明(名字 + 风险分级;描述随后用 [`Self::description`] 补)。
    #[must_use]
    pub fn new(name: impl Into<String>, risk: RiskTier) -> Self {
        Self {
            name: name.into(),
            description: String::new(),
            risk,
        }
    }

    /// 补描述。
    #[must_use]
    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }
}

/// 按钮快捷件(M1:标签 + 强调底色 + 白字;回调在 M2)。
#[derive(Clone, Debug)]
pub struct Button {
    /// 列表键(M5 键控差量;同一父级内须唯一)。
    pub key: Option<String>,
    /// 标签(同时作为无障碍名)。
    pub label: String,
    /// 底色。
    pub fill: [u8; 4],
    /// 文字色。
    pub label_color: [u8; 4],
    /// 行动名(宿主/`bind` 据此把闭包挂到点击上;`None` 表示无行为)。
    pub action: Option<String>,
    /// UI-as-API 声明(可同时暴露给 AI Agent;`None` 表示仅人类可点)。
    pub agent: Option<AgentActionTool>,
    /// 动作意图(EI-07;`Destructive` 拦截默认键盘提交)。
    pub intent: ActionIntent,
}

impl Button {
    /// 默认强调色按钮。
    pub const ACCENT: [u8; 4] = [59, 130, 246, 255];
    /// 强调色上的前景色。
    pub const ON_ACCENT: [u8; 4] = [255, 255, 255, 255];

    /// 新按钮(默认强调色)。
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            key: None,
            label: label.into(),
            fill: Self::ACCENT,
            label_color: Self::ON_ACCENT,
            action: None,
            agent: None,
            intent: ActionIntent::Primary,
        }
    }

    /// 设置列表键(M5 键控差量)。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 自定义底色。
    #[must_use]
    pub fn fill(mut self, rgba: [u8; 4]) -> Self {
        self.fill = rgba;
        self
    }

    /// 给按钮挂行动名(点击行为由 `mount`/`bind` 绑定)。
    #[must_use]
    pub fn action(mut self, name: impl Into<String>) -> Self {
        self.action = Some(name.into());
        self
    }

    /// 挂 UI-as-API 声明(与 [`Self::action`] 独立:前者给 Agent,后者给 `bind`)。
    #[must_use]
    pub fn agent_action(mut self, tool: AgentActionTool) -> Self {
        self.agent = Some(tool);
        self
    }

    /// 标记为破坏性操作(删除/清空等):内核拦截默认 Enter/Space 提交(EI-07)。
    #[must_use]
    pub fn destructive(mut self) -> Self {
        self.intent = ActionIntent::Destructive;
        self
    }

    /// 展开为容器元素(容器角色为 `Button`,标签文本单独成叶)。
    pub fn to_element(&self) -> Element {
        Element::new(Role::Button, self.label.clone())
            .intent(self.intent)
            .align(Align::Center)
            .justify(Justify::Center)
            .padding(10.0)
            .fill(self.fill)
            .push(Text::new(self.label.clone()).color(self.label_color))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn selection_markers_follow_the_design_rule() {
        fn marker(element: &Element) -> (Option<[u8; 4]>, Option<f32>, Option<f32>) {
            let View::Element(marker) = element.children.first().unwrap() else {
                panic!("首子项应为标记元素")
            };
            (marker.fill, marker.width, marker.height)
        }
        let tokens = DefaultPack.tokens();
        let size = Some(SELECTION_MARKER_PX);
        assert_eq!(
            marker(&Checkbox::new("a").to_element()),
            (Some(tokens.colors.surface), size, size)
        );
        assert_eq!(
            marker(&Checkbox::new("a").checked(true).to_element()).0,
            Some(tokens.colors.accent)
        );
        assert_eq!(
            marker(&Checkbox::new("a").disabled(true).to_element()).0,
            Some([200, 200, 200, 255])
        );
        assert_eq!(
            marker(&Radio::new("r").checked(true).to_element()).0,
            Some(tokens.colors.accent)
        );
    }

    #[test]
    fn selection_label_uses_design_rule() {
        let tokens = DefaultPack.tokens();
        let label = |element: &Element| match element.children.last() {
            Some(View::Text(text)) => text.color,
            _ => panic!("末子项应为标签文本"),
        };
        assert_eq!(
            label(&Checkbox::new("a").to_element()),
            Some(tokens.colors.text)
        );
        assert_eq!(
            label(&Checkbox::new("a").disabled(true).to_element()),
            Some(tokens.colors.text_muted)
        );
        assert_eq!(
            label(&Radio::new("r").disabled(true).to_element()),
            Some(tokens.colors.text_muted)
        );
    }

    #[test]
    fn column_builder_keeps_order_and_gap() {
        let element = Element::column(8.0)
            .padding(12.0)
            .push(Text::title("标题"))
            .push(Text::new("正文"));
        assert_eq!(element.direction, Direction::Column);
        assert_eq!(element.gap, 8.0);
        assert_eq!(element.padding, 12.0);
        assert_eq!(element.children.len(), 2);
    }

    #[test]
    fn button_expands_to_container_with_label_text() {
        let element = Button::new("运行").to_element();
        assert_eq!(element.role, Role::Button);
        assert_eq!(element.name, "运行");
        assert_eq!(element.fill, Some(Button::ACCENT));
        assert_eq!(element.children.len(), 1);
        let View::Text(text) = &element.children[0] else {
            panic!("按钮子项应为文本");
        };
        assert_eq!(text.content, "运行");
        assert_eq!(text.color, Some(Button::ON_ACCENT));
    }

    // 对拍 M11:三档的字号/字重/行高等于 DLP 令牌折算值(与 Forma-TS 同源)。
    #[test]
    fn text_kinds_carry_distinct_type_scale() {
        let scale = DefaultPack.tokens().type_scale;
        assert_eq!(
            TextKind::Title.style(),
            text_metrics(scale, TextRole::Title)
        );
        assert_eq!(TextKind::Body.style(), text_metrics(scale, TextRole::Body));
        assert_eq!(
            TextKind::Caption.style(),
            text_metrics(scale, TextRole::Caption)
        );
        assert_eq!(TextKind::Body.style().0, f32::from(scale.body));
        assert_eq!(TextKind::Title.style().1, 600);
    }

    /// 对拍 M11(§2.4):控件展开后的标签对齐与 Forma-TS 桥同源——
    /// 按钮主轴 + 交叉轴都居中,输入框/复选/单选只有交叉轴居中。
    #[test]
    fn controls_center_their_label_like_forma_ts() {
        let button = Button::new("保存").to_element();
        assert_eq!(button.align, Align::Center);
        assert_eq!(button.justify, Justify::Center);

        let input = Input::new("姓名", "张三").to_element();
        assert_eq!(input.align, Align::Center);
        assert_eq!(input.justify, Justify::Start);

        let checkbox = Checkbox::new("接收通知").to_element();
        assert_eq!(checkbox.align, Align::Center);
        assert_eq!(checkbox.justify, Justify::Start);

        let radio = Radio::new("标准版").to_element();
        assert_eq!(radio.align, Align::Center);
        assert_eq!(radio.justify, Justify::Start);
    }

    /// 对拍 M11(§2.4):普通容器默认不对齐(交叉轴拉伸、主轴起点),
    /// 构建器可以显式改写。
    #[test]
    fn plain_containers_default_to_stretch_and_start() {
        let plain = Element::column(8.0);
        assert_eq!(plain.align, Align::Stretch);
        assert_eq!(plain.justify, Justify::Start);
        let aligned = Element::column(8.0).align(Align::End).justify(Justify::End);
        assert_eq!(aligned.align, Align::End);
        assert_eq!(aligned.justify, Justify::End);
    }
}

/// 滚动容器快捷件:按 [`ScrollViewProps`] 契约展开为「裁剪容器 + 内容子项」。
///
/// 挂载期对直属子项清零 `flex-shrink`(内容保持自然尺寸,溢出由裁剪 +
/// 引擎滚动偏移处理,ADR-007);偏移量为宿主/引擎状态,不属于视图数据。
#[derive(Clone, Debug)]
pub struct ScrollView {
    /// 组件契约(方向/间距/步进/AX 角色与名称)。
    pub props: ScrollViewProps,
    /// 视口高度(px;内容超出时滚动)。
    pub height: f32,
    /// 内容子项。
    pub children: Vec<View>,
}

impl ScrollView {
    /// 新建滚动容器(视口高度 `height` px)。
    #[must_use]
    pub fn new(props: ScrollViewProps, height: f32) -> Self {
        Self {
            props,
            height,
            children: Vec::new(),
        }
    }

    /// 追加内容子项。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为裁剪容器元素(语义角色与名字来自契约)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let direction = match self.props.orientation {
            ScrollOrientation::Horizontal => Direction::Row,
            ScrollOrientation::Vertical => Direction::Column,
        };
        let mut element = Element::new(self.props.ax_role(), self.props.name.clone())
            .direction(direction)
            .with_gap(self.props.gap_dp)
            .padding(self.props.padding_dp)
            .height(self.height)
            .clip();
        element.children = self.children.clone();
        element
    }
}

/// 文本输入框快捷件(展开为「行容器 + 值文本」;`Role::TextInput`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Input {
    /// 列表键。
    pub key: Option<String>,
    /// 无障碍名(交互角色必填,如「邮箱」)。
    pub name: String,
    /// 当前值。
    pub value: String,
    /// 禁用态。
    pub disabled: bool,
    /// 底色(`None` 不绘制)。
    pub fill: Option<[u8; 4]>,
    /// 值文字色。
    pub text_color: [u8; 4],
}

impl Input {
    /// 默认前景色。
    pub const TEXT: [u8; 4] = [24, 24, 27, 255];

    /// 新输入框(名字 + 初始值)。
    #[must_use]
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: None,
            name: name.into(),
            value: value.into(),
            disabled: false,
            fill: None,
            text_color: Self::TEXT,
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置底色。
    #[must_use]
    pub fn fill(mut self, rgba: [u8; 4]) -> Self {
        self.fill = Some(rgba);
        self
    }

    /// 展开为容器元素(值文本作为子节点,供文本引擎塑形)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let states = if self.disabled {
            AxStates::DISABLED
        } else {
            AxStates::default()
        };
        let mut element = Element::new(Role::TextInput, self.name.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(6.0)
            .padding(8.0)
            .width(200.0)
            .height(32.0)
            .states(states)
            .push(Text::new(self.value.clone()).color(self.text_color));
        if let Some(fill) = self.fill {
            element = element.fill(fill);
        }
        element
    }
}

/// 复选快捷件(展开为「行容器 + 标签文本」;`Role::Checkbox`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkbox {
    /// 列表键。
    pub key: Option<String>,
    /// 标签(同时作为无障碍名)。
    pub label: String,
    /// 选中态。
    pub checked: bool,
    /// 禁用态。
    pub disabled: bool,
}

impl Checkbox {
    /// 新复选(标签 + 初始选中态)。
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            key: None,
            label: label.into(),
            checked: false,
            disabled: false,
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置选中态。
    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 标记色(选中 accent / 未选 surface / 禁用 muted)。
    fn marker_color(&self) -> [u8; 4] {
        let tokens = DefaultPack.tokens();
        selection_marker_rgba(&tokens, self.checked, self.disabled)
    }

    /// 展开为容器元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut states = AxStates::default();
        if self.checked {
            states = states.union(AxStates::CHECKED);
        }
        if self.disabled {
            states = states.union(AxStates::DISABLED);
        }
        // 视觉标记:16×16 方块(选中=accent,未选=surface;禁用=muted)。
        let marker = Element::new(Role::Generic, "")
            .width(SELECTION_MARKER_PX)
            .height(SELECTION_MARKER_PX)
            .fill(self.marker_color());
        Element::new(Role::Checkbox, self.label.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(8.0)
            .height(24.0)
            .states(states)
            .push(marker)
            .push(Text::new(self.label.clone()).color({
                let tokens = DefaultPack.tokens();
                selection_label_rgba(&tokens, self.disabled)
            }))
    }
}

/// 单选快捷件(展开为「行容器 + 标签文本」;`Role::Radio`)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Radio {
    /// 列表键。
    pub key: Option<String>,
    /// 标签(同时作为无障碍名)。
    pub label: String,
    /// 选中态。
    pub checked: bool,
    /// 禁用态。
    pub disabled: bool,
}

impl Radio {
    /// 新单选(标签 + 初始选中态)。
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            key: None,
            label: label.into(),
            checked: false,
            disabled: false,
        }
    }

    /// 设置列表键。
    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// 设置选中态。
    #[must_use]
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// 设置禁用态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 标记色(选中 accent / 未选 surface / 禁用 muted)。
    fn marker_color(&self) -> [u8; 4] {
        let tokens = DefaultPack.tokens();
        selection_marker_rgba(&tokens, self.checked, self.disabled)
    }

    /// 展开为容器元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut states = AxStates::default();
        if self.checked {
            states = states.union(AxStates::CHECKED);
        }
        if self.disabled {
            states = states.union(AxStates::DISABLED);
        }
        let marker = Element::new(Role::Generic, "")
            .width(SELECTION_MARKER_PX)
            .height(SELECTION_MARKER_PX)
            .fill(self.marker_color());
        Element::new(Role::Radio, self.label.clone())
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(8.0)
            .height(24.0)
            .states(states)
            .push(marker)
            .push(Text::new(self.label.clone()).color({
                let tokens = DefaultPack.tokens();
                selection_label_rgba(&tokens, self.disabled)
            }))
    }
}
