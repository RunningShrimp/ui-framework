//! 浮层与弹出选择控件:`Select`、`ModalDialog`、`Popover`、`Tooltip`、
//! `ConfirmPopover`、`DrawerSide`、`Drawer`、`SheetDetent`、`BottomSheet`。
//!
//! 统一通过 `portal_overlay` 接入 `FrameEngine::overlay_stack`(`OverlaySpec`),
//! 所有关闭与下拉图标采用 [`IconId`] 矢量绘制(零 ASCII/Unicode 伪图标)。

use std::collections::BTreeMap;
use std::sync::Arc;

use forma_design::primitives::SurfaceRole;
use forma_design::{ControlKind, ControlVisualState, IconId, PartId, TriggerIntent};
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, Role};
use forma_runtime::{Modifier, ModifierOp, OverlayKind};

use crate::view::{Align, Button, Direction, Element, Justify, Text, View};
use crate::widgets::{
    CompoundWidget, Controllable, Icon, PartOverride, PortalSpec, Slot, close_icon_button,
    merge_default_part,
};

/// 自定义列表项渲染闭包(`(index, label, selected) -> View`)。
pub type SelectItemRenderer = Arc<dyn Fn(usize, &str, bool) -> View + Send + Sync>;

/// 统一 Portal 浮层原语(挂 `SurfaceRole`、`border_role`、阴影与 [`PortalSpec`])。
pub(crate) fn portal_overlay(
    role: Role,
    name: impl Into<String>,
    portal: PortalSpec,
    surface: SurfaceRole,
    blur: f32,
) -> Element {
    Element::new(role, name)
        .border_role(1.0, ColorRole::Border)
        .shadow(BoxShadowSpec {
            color: [0, 0, 0, if portal.modal_scrim { 64 } else { 40 }],
            blur,
            spread: 0.0,
            offset: (0.0, if portal.modal_scrim { 8.0 } else { 4.0 }),
        })
        .surface(surface)
        .overlay(portal.kind, portal.dismiss_on_outside, portal.modal_scrim)
}

fn apply_agent_action(el: Element, id: Option<&str>, desc: &str) -> Element {
    match id {
        Some(name) => el.modifier(Modifier {
            ops: vec![ModifierOp::AgentAction {
                name: name.to_string(),
                description: desc.to_string(),
                risk: forma_kernel::RiskTier::ReadOnly,
            }],
        }),
        None => el,
    }
}

/// 复合下拉选择框(`Role::ComboBox`: 双态 [`Controllable`]、插槽与 `PartOverride`)。
#[derive(Clone)]
pub struct Select {
    /// 无障碍名。
    pub name: String,
    /// 可选项。
    pub options: Vec<String>,
    /// 当前选中下标(非受控默认或快照)。
    pub selected: usize,
    /// 是否展开下拉浮层。
    pub open: bool,
    selected_state: Controllable<Option<usize>>,
    open_state: Controllable<bool>,
    leading_slot: Option<Slot>,
    trailing_slot: Option<Slot>,
    empty_slot: Option<Slot>,
    header_slot: Option<Slot>,
    footer_slot: Option<Slot>,
    renderer: Option<SelectItemRenderer>,
    parts: BTreeMap<PartId, PartOverride>,
    agent_action_id: Option<String>,
    extra_modifier: Modifier,
}

impl std::fmt::Debug for Select {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Select")
            .field("name", &self.name)
            .field("options", &self.options)
            .field("selected", &self.selected)
            .field("open", &self.open)
            .field("selected_state", &self.selected_state)
            .field("open_state", &self.open_state)
            .finish()
    }
}

impl PartialEq for Select {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.options == other.options
            && self.selected == other.selected
            && self.open == other.open
    }
}

impl Select {
    /// 新建下拉框。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<String>>,
        selected: usize,
    ) -> Self {
        let options: Vec<String> = options.into_iter().map(Into::into).collect();
        let init = (!options.is_empty()).then_some(selected);
        Self {
            name: name.into(),
            options,
            selected,
            open: false,
            selected_state: Controllable::default_value(init),
            open_state: Controllable::default_value(false),
            leading_slot: None,
            trailing_slot: None,
            empty_slot: None,
            header_slot: None,
            footer_slot: None,
            renderer: None,
            parts: BTreeMap::new(),
            agent_action_id: None,
            extra_modifier: Modifier::new(),
        }
    }

    /// 设置展开态。
    #[must_use]
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self.open_state = Controllable::default_value(open);
        self
    }

    /// 绑定双态选中状态([`Controllable<Option<usize>>`])。
    #[must_use]
    pub fn selected_controllable(mut self, state: Controllable<Option<usize>>) -> Self {
        if let Some(idx) = state.resolve_with(|| Some(self.selected)) {
            self.selected = idx;
        }
        self.selected_state = state;
        self
    }

    /// 绑定双态展开状态([`Controllable<bool>`])。
    #[must_use]
    pub fn open_controllable(mut self, state: Controllable<bool>) -> Self {
        self.open = state.resolve_with(|| self.open);
        self.open_state = state;
        self
    }

    /// 设置触发器前导插槽。
    #[must_use]
    pub fn leading(mut self, slot: Slot) -> Self {
        self.leading_slot = Some(slot);
        self
    }

    /// 设置触发器尾随插槽。
    #[must_use]
    pub fn trailing(mut self, slot: Slot) -> Self {
        self.trailing_slot = Some(slot);
        self
    }

    /// 设置空选项插槽。
    #[must_use]
    pub fn empty(mut self, slot: Slot) -> Self {
        self.empty_slot = Some(slot);
        self
    }

    /// 设置弹层头部插槽。
    #[must_use]
    pub fn header(mut self, slot: Slot) -> Self {
        self.header_slot = Some(slot);
        self
    }

    /// 设置弹层底部插槽。
    #[must_use]
    pub fn footer(mut self, slot: Slot) -> Self {
        self.footer_slot = Some(slot);
        self
    }

    /// 设置自定义选项渲染器。
    #[must_use]
    pub fn item_renderer(mut self, renderer: SelectItemRenderer) -> Self {
        self.renderer = Some(renderer);
        self
    }

    /// 展开为 `Role::ComboBox` 触发容器 + 可选 `OverlayKind::Popover` 浮层列表。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let control = ControlKind::Button(TriggerIntent::Secondary);
        let state = ControlVisualState::rest();
        let sel_idx = self.selected_state.resolve_with(|| Some(self.selected));
        let is_open = self.open_state.resolve_with(|| self.open);
        let current = sel_idx
            .and_then(|i| self.options.get(i))
            .cloned()
            .unwrap_or_default();
        let states = if is_open {
            AxStates::HAS_POPUP.union(AxStates::EXPANDED)
        } else {
            AxStates::HAS_POPUP
        };

        let mut trigger_base = Element::new(Role::Button, format!("{} {}", self.name, current))
            .direction(Direction::Row)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .with_gap(6.0)
            .padding(8.0)
            .width(200.0)
            .height(34.0)
            .radii([6.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Surface)
            .action(format!("{}:toggle", self.name));
        if let Some(ref slot) = self.leading_slot {
            trigger_base = trigger_base.push(slot.clone().into_view());
        }
        trigger_base = trigger_base.push(Text::new(current).color_role(ColorRole::Text));
        if let Some(ref slot) = self.trailing_slot {
            trigger_base = trigger_base.push(slot.clone().into_view());
        }
        trigger_base = trigger_base.push(
            Icon::new(IconId::ChevronDown)
                .size(14.0)
                .color_role(ColorRole::TextMuted),
        );
        let trigger = merge_default_part(
            trigger_base,
            control,
            PartId::Trigger,
            state,
            self.parts.get(&PartId::Trigger),
        );

        let root_base = Element::new(Role::ComboBox, self.name.clone())
            .direction(Direction::Column)
            .with_gap(4.0)
            .states(states);
        let mut root = merge_default_part(
            root_base,
            control,
            PartId::Root,
            state,
            self.parts.get(&PartId::Root),
        )
        .push(trigger);
        root = apply_agent_action(root, self.agent_action_id.as_deref(), &self.name);
        root = root.modifier(self.extra_modifier.clone());

        if is_open {
            let portal = PortalSpec {
                kind: OverlayKind::Popover,
                anchor: None,
                dismiss_on_outside: true,
                modal_scrim: false,
                trap_focus: false,
            };
            let popup_base = portal_overlay(
                Role::List,
                format!("{} options", self.name),
                portal,
                SurfaceRole::Transient,
                12.0,
            )
            .direction(Direction::Column)
            .padding(4.0)
            .radii([8.0; 4]);
            let mut popup = merge_default_part(
                popup_base,
                control,
                PartId::Popup,
                state,
                self.parts.get(&PartId::Popup),
            );
            if let Some(ref hdr) = self.header_slot {
                popup = popup.push(hdr.clone().into_view());
            }
            if self.options.is_empty() {
                let empty_view = self
                    .empty_slot
                    .clone()
                    .map_or_else(|| Text::caption("No options").into(), Slot::into_view);
                popup = popup.push(empty_view);
            } else {
                for (i, opt) in self.options.iter().enumerate() {
                    let is_sel = sel_idx == Some(i);
                    let content = match &self.renderer {
                        Some(r) => r(i, opt, is_sel),
                        None => Text::new(opt.clone())
                            .color_role(if is_sel {
                                ColorRole::Accent
                            } else {
                                ColorRole::Text
                            })
                            .into(),
                    };
                    let mut item_base = Element::new(Role::ListItem, opt.clone())
                        .key(format!("opt-{i}"))
                        .padding(6.0)
                        .action(format!("{}:select:{i}", self.name))
                        .states(if is_sel {
                            AxStates::SELECTED
                        } else {
                            AxStates::default()
                        })
                        .push(content);
                    if is_sel {
                        item_base = item_base.fill_role(ColorRole::Background);
                    }
                    let part_id = if is_sel {
                        PartId::ItemActive
                    } else {
                        PartId::Item
                    };
                    popup = popup.push(merge_default_part(
                        item_base,
                        control,
                        part_id,
                        state,
                        self.parts.get(&part_id),
                    ));
                }
            }
            if let Some(ref ftr) = self.footer_slot {
                popup = popup.push(ftr.clone().into_view());
            }
            root = root.push(popup);
        }
        root
    }
}

impl CompoundWidget for Select {
    fn part(mut self, id: PartId, spec: impl Into<PartOverride>) -> Self {
        self.parts.insert(id, spec.into());
        self
    }

    fn agent_action(mut self, id: impl Into<String>) -> Self {
        self.agent_action_id = Some(id.into());
        self
    }

    fn modifier(mut self, m: Modifier) -> Self {
        self.extra_modifier = self.extra_modifier.then(m);
        self
    }
}

impl From<Select> for View {
    fn from(v: Select) -> Self {
        View::Element(v.to_element())
    }
}

/// 复合模态对话框(`OverlayKind::Modal` Portal + 遮罩 + 焦点陷阱 + `IconId::Close`)。
#[derive(Clone, Debug)]
pub struct ModalDialog {
    /// 无障碍名。
    pub name: String,
    /// 标题。
    pub title: String,
    /// 对话框内容。
    pub children: Vec<View>,
    /// 操作按钮(参与 Tab 焦点陷阱循环)。
    pub actions: Vec<Button>,
    /// 可选右上角关闭行动名。
    pub close_action: Option<String>,
    parts: BTreeMap<PartId, PartOverride>,
    agent_action_id: Option<String>,
    extra_modifier: Modifier,
}

impl ModalDialog {
    /// 新建模态对话框。
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            children: Vec::new(),
            actions: Vec::new(),
            close_action: None,
            parts: BTreeMap::new(),
            agent_action_id: None,
            extra_modifier: Modifier::new(),
        }
    }

    /// 追加内容子项。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 追加操作按钮。
    #[must_use]
    pub fn action(mut self, button: Button) -> Self {
        self.actions.push(button);
        self
    }

    /// 设置右上角关闭按钮行动名。
    #[must_use]
    pub fn close_action(mut self, action: impl Into<String>) -> Self {
        self.close_action = Some(action.into());
        self
    }

    /// 展开为「全屏 Scrim 遮罩 + 居中抬升 `Role::Dialog` 面板」。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let control = ControlKind::Button(TriggerIntent::Secondary);
        let state = ControlVisualState::rest();
        let portal = PortalSpec {
            kind: OverlayKind::Modal,
            anchor: None,
            dismiss_on_outside: false,
            modal_scrim: true,
            trap_focus: true,
        };
        let mut header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(Text::title(self.title.clone()));
        if self.close_action.is_some() {
            header = header.push(close_icon_button(
                format!("Close {}", self.title),
                self.close_action.as_deref(),
            ));
        }
        let dialog_base = portal_overlay(
            Role::Dialog,
            self.name.clone(),
            portal,
            SurfaceRole::Elevated,
            28.0,
        )
        .direction(Direction::Column)
        .with_gap(12.0)
        .padding(20.0)
        .width(360.0)
        .radii([12.0; 4])
        .states(AxStates::MODAL)
        .push(header);
        let mut dialog = merge_default_part(
            dialog_base,
            control,
            PartId::Root,
            state,
            self.parts.get(&PartId::Root),
        );
        dialog = apply_agent_action(dialog, self.agent_action_id.as_deref(), &self.name);
        dialog = dialog.modifier(self.extra_modifier.clone());
        for child in &self.children {
            dialog = dialog.push(child.clone());
        }
        if !self.actions.is_empty() {
            let mut bar = Element::row(8.0).justify(Justify::End);
            for btn in &self.actions {
                bar = bar.push(btn.clone());
            }
            dialog = dialog.push(bar);
        }
        Element::new(Role::Generic, format!("{} Scrim", self.name))
            .direction(Direction::Column)
            .align(Align::Center)
            .justify(Justify::Center)
            .surface(SurfaceRole::Scrim)
            .push(dialog)
    }
}

impl CompoundWidget for ModalDialog {
    fn part(mut self, id: PartId, spec: impl Into<PartOverride>) -> Self {
        self.parts.insert(id, spec.into());
        self
    }

    fn agent_action(mut self, id: impl Into<String>) -> Self {
        self.agent_action_id = Some(id.into());
        self
    }

    fn modifier(mut self, m: Modifier) -> Self {
        self.extra_modifier = self.extra_modifier.then(m);
        self
    }
}

impl From<ModalDialog> for View {
    fn from(v: ModalDialog) -> Self {
        View::Element(v.to_element())
    }
}

/// 锚定气泡提示(`OverlayKind::Popover` Portal)。
#[derive(Clone, Debug)]
pub struct Popover {
    /// 无障碍名。
    pub name: String,
    /// 提示文本。
    pub content: String,
}

impl Popover {
    /// 新建气泡提示。
    #[must_use]
    pub fn new(name: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            content: content.into(),
        }
    }

    /// 展开为浮层容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let portal = PortalSpec {
            kind: OverlayKind::Popover,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: false,
            trap_focus: false,
        };
        portal_overlay(
            Role::Generic,
            self.name.clone(),
            portal,
            SurfaceRole::Transient,
            10.0,
        )
        .padding(8.0)
        .radii([8.0; 4])
        .push(Text::caption(self.content.clone()).color_role(ColorRole::Text))
    }
}

impl From<Popover> for View {
    fn from(v: Popover) -> Self {
        View::Element(v.to_element())
    }
}

/// 悬停/聚焦说明气泡(`Role::Tooltip`, `OverlayKind::Tooltip` Portal)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Tooltip {
    /// 锚点标签。
    pub anchor_label: String,
    /// 提示文案。
    pub text: String,
    /// 是否显示气泡。
    pub open: bool,
}

impl Tooltip {
    /// 新建说明气泡(默认显示)。
    #[must_use]
    pub fn new(anchor_label: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            anchor_label: anchor_label.into(),
            text: text.into(),
            open: true,
        }
    }

    /// 设置可见性。
    #[must_use]
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// 展开为锚点容器 + `Role::Tooltip` 紧凑气泡。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut root = Element::column(4.0)
            .align(Align::Start)
            .push(Text::caption(self.anchor_label.clone()).color_role(ColorRole::TextMuted));
        if self.open {
            let portal = PortalSpec {
                kind: OverlayKind::Tooltip,
                anchor: None,
                dismiss_on_outside: false,
                modal_scrim: false,
                trap_focus: false,
            };
            root = root.push(
                portal_overlay(
                    Role::Tooltip,
                    self.text.clone(),
                    portal,
                    SurfaceRole::Transient,
                    8.0,
                )
                .padding_xy(8.0, 4.0)
                .radii([6.0; 4])
                .push(Text::caption(self.text.clone()).color_role(ColorRole::Text)),
            );
        }
        root
    }
}

impl From<Tooltip> for View {
    fn from(v: Tooltip) -> Self {
        View::Element(v.to_element())
    }
}

/// 就地二次确认气泡(`OverlayKind::Popover` Portal + EI-07 破坏性安全意图)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfirmPopover {
    /// 无障碍名。
    pub name: String,
    /// 确认标题。
    pub title: String,
    /// 说明文案。
    pub message: String,
    /// 取消按钮标签。
    pub cancel_label: String,
    /// 确认按钮标签。
    pub confirm_label: String,
    /// 取消行动名。
    pub cancel_action: Option<String>,
    /// 确认行动名。
    pub confirm_action: Option<String>,
    /// 是否标记 `AxStates::MODAL`。
    pub modal: bool,
    /// 是否为破坏性确认(EI-07 屏蔽默认回车误触发)。
    pub destructive: bool,
}

impl ConfirmPopover {
    /// 新建就地确认气泡。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        title: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            message: message.into(),
            cancel_label: String::from("Cancel"),
            confirm_label: String::from("Confirm"),
            cancel_action: None,
            confirm_action: None,
            modal: false,
            destructive: false,
        }
    }

    /// 设置取消/确认文案。
    #[must_use]
    pub fn labels(mut self, cancel: impl Into<String>, confirm: impl Into<String>) -> Self {
        self.cancel_label = cancel.into();
        self.confirm_label = confirm.into();
        self
    }

    /// 设置取消行动名。
    #[must_use]
    pub fn cancel_action(mut self, action: impl Into<String>) -> Self {
        self.cancel_action = Some(action.into());
        self
    }

    /// 设置确认行动名。
    #[must_use]
    pub fn confirm_action(mut self, action: impl Into<String>) -> Self {
        self.confirm_action = Some(action.into());
        self
    }

    /// 设置是否声明 `AxStates::MODAL`。
    #[must_use]
    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    /// 标记为破坏性确认(EI-07)。
    #[must_use]
    pub fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    /// 展开为确认气泡容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut cancel_btn =
            Button::new(self.cancel_label.clone()).variant(TriggerIntent::Secondary);
        if let Some(ref action) = self.cancel_action {
            cancel_btn = cancel_btn.action(action.clone());
        }
        let mut confirm_btn = Button::new(self.confirm_label.clone());
        if self.destructive {
            confirm_btn = confirm_btn.destructive();
        }
        if let Some(ref action) = self.confirm_action {
            confirm_btn = confirm_btn.action(action.clone());
        }
        let states = if self.modal {
            AxStates::HAS_POPUP.union(AxStates::MODAL)
        } else {
            AxStates::HAS_POPUP
        };
        let portal = PortalSpec {
            kind: OverlayKind::Popover,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: self.modal,
            trap_focus: self.modal,
        };
        portal_overlay(
            Role::Dialog,
            self.name.clone(),
            portal,
            SurfaceRole::Transient,
            14.0,
        )
        .direction(Direction::Column)
        .with_gap(8.0)
        .padding(12.0)
        .max_width(300.0)
        .radii([10.0; 4])
        .states(states)
        .push(Text::new(self.title.clone()).color_role(ColorRole::Text))
        .push(Text::caption(self.message.clone()).color_role(ColorRole::TextMuted))
        .push(
            Element::row(8.0)
                .justify(Justify::End)
                .push(cancel_btn)
                .push(confirm_btn),
        )
    }
}

impl From<ConfirmPopover> for View {
    fn from(v: ConfirmPopover) -> Self {
        View::Element(v.to_element())
    }
}

/// 侧滑抽屉停靠边。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum DrawerSide {
    /// 左侧滑出。
    Left,
    /// 右侧滑出。
    #[default]
    Right,
}

/// 侧滑抽屉面板(`OverlayKind::Sheet` Portal + `IconId::Close` + Scrim 遮罩)。
#[derive(Clone, Debug)]
pub struct Drawer {
    /// 无障碍名。
    pub name: String,
    /// 标题。
    pub title: String,
    /// 停靠边。
    pub side: DrawerSide,
    /// 抽屉宽度(dp)。
    pub width: f32,
    /// 可选关闭行动名。
    pub close_action: Option<String>,
    /// 主体内容。
    pub children: Vec<View>,
}

impl Drawer {
    /// 新建侧滑抽屉。
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            side: DrawerSide::Right,
            width: 300.0,
            close_action: None,
            children: Vec::new(),
        }
    }

    /// 设置停靠边。
    #[must_use]
    pub fn side(mut self, side: DrawerSide) -> Self {
        self.side = side;
        self
    }

    /// 设置宽度(dp)。
    #[must_use]
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(120.0);
        self
    }

    /// 设置关闭按钮行动名。
    #[must_use]
    pub fn close_action(mut self, action: impl Into<String>) -> Self {
        self.close_action = Some(action.into());
        self
    }

    /// 追加主体子视图。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为 Scrim 遮罩 + 侧靠 `Role::Dialog` 抽屉面板。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(Text::title(self.title.clone()).color_role(ColorRole::Text));
        if self.close_action.is_some() {
            header = header.push(close_icon_button(
                format!("Close {}", self.title),
                self.close_action.as_deref(),
            ));
        }
        let portal = PortalSpec {
            kind: OverlayKind::Sheet,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: true,
            trap_focus: true,
        };
        let mut panel = portal_overlay(
            Role::Dialog,
            self.name.clone(),
            portal,
            SurfaceRole::Elevated,
            24.0,
        )
        .direction(Direction::Column)
        .with_gap(10.0)
        .padding(16.0)
        .width(self.width)
        .states(AxStates::MODAL)
        .push(header);
        for child in &self.children {
            panel = panel.push(child.clone());
        }
        let justify = match self.side {
            DrawerSide::Left => Justify::Start,
            DrawerSide::Right => Justify::End,
        };
        Element::new(Role::Generic, format!("{} Scrim", self.name))
            .direction(Direction::Row)
            .justify(justify)
            .align(Align::Stretch)
            .surface(SurfaceRole::Scrim)
            .push(panel)
    }
}

impl From<Drawer> for View {
    fn from(v: Drawer) -> Self {
        View::Element(v.to_element())
    }
}

/// 底部抽屉吸附档位。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum SheetDetent {
    /// 预览高度。
    Peek,
    /// 半屏高度。
    #[default]
    Half,
    /// 全屏高度。
    Full,
}

/// 底部抽屉面板(`OverlayKind::Sheet` Portal + 拖拽胶囊 + `IconId::Close`)。
#[derive(Clone, Debug)]
pub struct BottomSheet {
    /// 无障碍名。
    pub name: String,
    /// 标题。
    pub title: String,
    /// 高度档位。
    pub detent: SheetDetent,
    /// 是否声明 `AxStates::MODAL`。
    pub modal: bool,
    /// 可选关闭行动名。
    pub close_action: Option<String>,
    /// 主体内容。
    pub children: Vec<View>,
}

impl BottomSheet {
    /// 新建底部抽屉。
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            detent: SheetDetent::Half,
            modal: true,
            close_action: None,
            children: Vec::new(),
        }
    }

    /// 设置高度档位。
    #[must_use]
    pub fn detent(mut self, detent: SheetDetent) -> Self {
        self.detent = detent;
        self
    }

    /// 设置是否模态。
    #[must_use]
    pub fn modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    /// 设置关闭行动名。
    #[must_use]
    pub fn close_action(mut self, action: impl Into<String>) -> Self {
        self.close_action = Some(action.into());
        self
    }

    /// 追加主体子视图。
    #[must_use]
    pub fn push(mut self, child: impl Into<View>) -> Self {
        self.children.push(child.into());
        self
    }

    /// 展开为带拖拽手柄的底部 `Role::Dialog` 面板。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let min_h = match self.detent {
            SheetDetent::Peek => 120.0,
            SheetDetent::Half => 220.0,
            SheetDetent::Full => 360.0,
        };
        let handle = Element::row(0.0).justify(Justify::Center).push(
            Element::new(Role::Generic, "Sheet Handle")
                .width(36.0)
                .height(4.0)
                .radii([2.0; 4])
                .fill_role(ColorRole::Border),
        );
        let mut header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .push(Text::title(self.title.clone()).color_role(ColorRole::Text));
        if self.close_action.is_some() {
            header = header.push(close_icon_button(
                format!("Close {}", self.title),
                self.close_action.as_deref(),
            ));
        }
        let portal = PortalSpec {
            kind: OverlayKind::Sheet,
            anchor: None,
            dismiss_on_outside: true,
            modal_scrim: self.modal,
            trap_focus: self.modal,
        };
        let mut sheet = portal_overlay(
            Role::Dialog,
            self.name.clone(),
            portal,
            SurfaceRole::Elevated,
            20.0,
        )
        .direction(Direction::Column)
        .with_gap(8.0)
        .padding(14.0)
        .height(min_h)
        .radii([16.0, 16.0, 0.0, 0.0])
        .states(if self.modal {
            AxStates::MODAL
        } else {
            AxStates::default()
        })
        .push(handle)
        .push(header);
        for child in &self.children {
            sheet = sheet.push(child.clone());
        }
        sheet
    }
}

impl From<BottomSheet> for View {
    fn from(v: BottomSheet) -> Self {
        View::Element(v.to_element())
    }
}
