//! 浮层与弹出选择控件:`ModalDialog`、`Popover`、`Select`(ADR-021 升级为 `Role::ComboBox`)。

use forma_design::primitives::SurfaceRole;
use forma_kernel::{AxStates, BoxShadowSpec, ColorRole, FormaError, NodeId, Role};
use forma_runtime::{FrameEngine, OverlayKind};

use crate::mount::{Mounted, mount, sync_overlays, sync_semantics};
use crate::view::{Align, Button, Direction, Element, Justify, Text, View};

/// 下拉选择框(`Role::ComboBox`:触发按钮 + 展开浮层列表)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Select {
    /// 无障碍名。
    pub name: String,
    /// 可选项。
    pub options: Vec<String>,
    /// 当前选中下标。
    pub selected: usize,
    /// 是否展开下拉浮层。
    pub open: bool,
}

impl Select {
    /// 新建下拉框。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<String>>,
        selected: usize,
    ) -> Self {
        Self {
            name: name.into(),
            options: options.into_iter().map(Into::into).collect(),
            selected,
            open: false,
        }
    }

    /// 设置展开态。
    #[must_use]
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// 展开为 `Role::ComboBox` 触发容器 + 可选浮层菜单。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let current = self.options.get(self.selected).cloned().unwrap_or_default();
        let mut states = AxStates::HAS_POPUP;
        if self.open {
            states = states.union(AxStates::EXPANDED);
        }
        let mut root = Element::new(Role::ComboBox, self.name.clone())
            .direction(Direction::Column)
            .with_gap(4.0)
            .states(states)
            .push(
                Element::new(Role::Button, format!("{} {}", self.name, current))
                    .direction(Direction::Row)
                    .align(Align::Center)
                    .padding(8.0)
                    .width(200.0)
                    .height(34.0)
                    .radii([6.0; 4])
                    .border_role(1.0, ColorRole::Border)
                    .fill_role(ColorRole::Surface)
                    .action(format!("{}:toggle", self.name))
                    .push(Text::new(current).color_role(ColorRole::Text))
                    .push(Text::new("v").color_role(ColorRole::TextMuted)),
            );
        if self.open {
            let mut popup = Element::new(Role::List, format!("{} options", self.name))
                .direction(Direction::Column)
                .padding(4.0)
                .radii([8.0; 4])
                .border_role(1.0, ColorRole::Border)
                .shadow(BoxShadowSpec {
                    color: [0, 0, 0, 40],
                    blur: 12.0,
                    spread: 0.0,
                    offset: (0.0, 4.0),
                })
                .surface(SurfaceRole::Transient)
                .overlay(OverlayKind::Popover, true, false);
            for (i, opt) in self.options.iter().enumerate() {
                let is_sel = i == self.selected;
                let mut item = Element::new(Role::ListItem, opt.clone())
                    .key(format!("opt-{i}"))
                    .padding(6.0)
                    .action(format!("{}:select:{i}", self.name))
                    .states(if is_sel {
                        AxStates::SELECTED
                    } else {
                        AxStates::default()
                    })
                    .push(Text::new(opt.clone()).color_role(if is_sel {
                        ColorRole::Accent
                    } else {
                        ColorRole::Text
                    }));
                if is_sel {
                    item = item.fill_role(ColorRole::Background);
                }
                popup = popup.push(item);
            }
            root = root.push(popup);
        }
        root
    }
}

impl From<Select> for View {
    fn from(value: Select) -> Self {
        View::Element(value.to_element())
    }
}

/// 真实模态对话框(Overlay 层 + Scrim 遮罩 + 焦点陷阱 + Esc 恢复打开前焦点,`SPEC-03-AC8`)。
#[derive(Clone, Debug)]
pub struct ModalDialog {
    /// 无障碍名。
    pub name: String,
    /// 标题。
    pub title: String,
    /// 对话框内容。
    pub children: Vec<View>,
    /// 操作按钮(默认位于弹窗内部,参与 Tab 焦点陷阱循环)。
    pub actions: Vec<Button>,
}

impl ModalDialog {
    /// 新模态对话框。
    #[must_use]
    pub fn new(name: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            title: title.into(),
            children: Vec::new(),
            actions: Vec::new(),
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

    /// 展开为「全屏 Scrim 遮罩 + 居中抬升 Dialog 面板」。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut dialog = Element::new(Role::Dialog, self.name.clone())
            .direction(Direction::Column)
            .with_gap(12.0)
            .padding(20.0)
            .width(360.0)
            .radii([12.0; 4])
            .border_role(1.0, ColorRole::Border)
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 64],
                blur: 28.0,
                spread: 0.0,
                offset: (0.0, 12.0),
            })
            .states(AxStates::MODAL)
            .surface(SurfaceRole::Elevated)
            .overlay(OverlayKind::Modal, false, true)
            .push(Text::title(self.title.clone()));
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

    /// 挂载模态对话框并立即激活焦点陷阱(打开前焦点会在 `Esc` 或 `close_modal` 时精确恢复)。
    pub fn open_on(
        &self,
        engine: &mut FrameEngine,
        parent: Option<NodeId>,
        style: Option<&dyn forma_design::StylePackage>,
    ) -> Result<Mounted, FormaError> {
        let view = View::Element(self.to_element());
        if let Some(pkg) = style {
            let env = engine.adaptive_environment();
            let resolved = pkg.resolve_tokens(&env);
            let focus = pkg.focus_style();
            engine.set_resolved_tokens(resolved);
            engine.set_focus_ring_spec(forma_kernel::FocusRingSpec {
                kind: focus.kind,
                width: f32::from(focus.width),
                offset: f32::from(focus.offset),
                color: focus.color,
            });
        }
        let mounted = mount(engine, parent, &view)?;
        sync_semantics(engine, &mounted.semantics)?;
        sync_overlays(engine, &mounted)?;
        Ok(mounted)
    }
}

impl From<ModalDialog> for View {
    fn from(value: ModalDialog) -> Self {
        View::Element(value.to_element())
    }
}

/// 锚定气泡提示(`Popover` / `Tooltip`,Transient 表面 + 描边 + 阴影)。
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
        Element::new(Role::Generic, self.name.clone())
            .padding(8.0)
            .radii([8.0; 4])
            .border_role(1.0, ColorRole::Border)
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 36],
                blur: 10.0,
                spread: 0.0,
                offset: (0.0, 4.0),
            })
            .surface(SurfaceRole::Transient)
            .overlay(OverlayKind::Popover, true, false)
            .push(Text::caption(self.content.clone()).color_role(ColorRole::Text))
    }
}

impl From<Popover> for View {
    fn from(value: Popover) -> Self {
        View::Element(value.to_element())
    }
}

/// 悬停/聚焦说明气泡(`Role::Tooltip`,紧凑瞬态表面)。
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
            root = root.push(
                Element::new(Role::Tooltip, self.text.clone())
                    .padding_xy(8.0, 4.0)
                    .radii([6.0; 4])
                    .border_role(1.0, ColorRole::Border)
                    .shadow(BoxShadowSpec {
                        color: [0, 0, 0, 32],
                        blur: 8.0,
                        spread: 0.0,
                        offset: (0.0, 2.0),
                    })
                    .surface(SurfaceRole::Transient)
                    .overlay(OverlayKind::Tooltip, false, false)
                    .push(Text::caption(self.text.clone()).color_role(ColorRole::Text)),
            );
        }
        root
    }
}

impl From<Tooltip> for View {
    fn from(value: Tooltip) -> Self {
        View::Element(value.to_element())
    }
}

/// 就地二次确认气泡(`ConfirmPopover`: 轻量取消/确认操作,支持 EI-07 安全意图)。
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
            Button::new(self.cancel_label.clone()).variant(forma_design::TriggerIntent::Secondary);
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
        let mut states = AxStates::HAS_POPUP;
        if self.modal {
            states = states.union(AxStates::MODAL);
        }
        Element::new(Role::Dialog, self.name.clone())
            .direction(Direction::Column)
            .with_gap(8.0)
            .padding(12.0)
            .max_width(300.0)
            .radii([10.0; 4])
            .border_role(1.0, ColorRole::Border)
            .shadow(BoxShadowSpec {
                color: [0, 0, 0, 44],
                blur: 14.0,
                spread: 0.0,
                offset: (0.0, 6.0),
            })
            .states(states)
            .surface(SurfaceRole::Transient)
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
    fn from(value: ConfirmPopover) -> Self {
        View::Element(value.to_element())
    }
}

pub use super::sheets::{BottomSheet, Drawer, DrawerSide, SheetDetent};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use forma_kernel::ActionIntent;
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    #[test]
    fn tooltip_and_confirm_popover_expose_roles_modal_and_destructive_intent() {
        let view: View = Element::column(8.0)
            .push(Tooltip::new("API Key", "Keep secret"))
            .push(
                ConfirmPopover::new("Delete Confirm", "Delete item?", "Cannot undo")
                    .labels("Keep", "Delete")
                    .cancel_action("pop:cancel")
                    .confirm_action("pop:confirm")
                    .modal(true)
                    .destructive(true),
            )
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 600.0,
            height: 400.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(mounted.semantics.iter().any(|s| s.role == Role::Tooltip));
        let dlg = mounted
            .semantics
            .iter()
            .find(|s| s.role == Role::Dialog)
            .unwrap();
        assert!(dlg.states.intersects(AxStates::MODAL));
        assert!(dlg.states.intersects(AxStates::HAS_POPUP));
        let confirm = mounted
            .actions
            .iter()
            .find(|a| a.name == "pop:confirm")
            .unwrap();
        assert_eq!(
            engine.action_intent(confirm.node),
            Some(ActionIntent::Destructive)
        );
    }

    #[test]
    fn select_and_modal_dialog_register_and_dismiss_via_overlay_stack() {
        use forma_kernel::{EventType, InputSource, ReactiveGraph};
        use forma_layout::Point;
        use forma_runtime::EngineInput;

        let mut engine = FrameEngine::new(Size {
            width: 600.0,
            height: 400.0,
        });
        let graph = ReactiveGraph::new();
        let select_view: View = Select::new("Country", ["CN", "US"], 0).open(true).into();
        let mounted = mount(&mut engine, None, &select_view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        sync_overlays(&mut engine, &mounted).unwrap();
        assert_eq!(engine.overlay_count(), 1);
        assert_eq!(engine.overlays()[0].kind, OverlayKind::Popover);
        assert!(mounted.actions.iter().any(|a| a.name == "Country:toggle"));
        assert!(mounted.actions.iter().any(|a| a.name == "Country:select:1"));

        engine.tick(&graph, mounted.root).unwrap();
        engine
            .tick_with_inputs(
                &graph,
                mounted.root,
                &[EngineInput {
                    event_type: EventType::PointerDown,
                    source: InputSource::Human,
                    at: Point { x: 580.0, y: 380.0 },
                    delta: 0.0,
                    key: None,
                    shift: false,
                }],
            )
            .unwrap();
        assert_eq!(engine.overlay_count(), 0);

        let modal = ModalDialog::new("ConfirmModal", "Delete?")
            .action(Button::new("Cancel").action("cancel"));
        let _m = modal.open_on(&mut engine, None, None).unwrap();
        assert_eq!(engine.overlay_count(), 1);
        assert!(engine.active_focus_trap().is_some());
        assert!(engine.pop_overlay().is_some());
        assert_eq!(engine.overlay_count(), 0);
        assert!(engine.active_focus_trap().is_none());
    }
}
