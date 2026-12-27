//! 真实交互组件库(`SPEC-03-R4` / ADR-021 Tier 2):模块化拆分后的核心控件目录。
//!
//! 涵盖:`bars`、`charts`、`charts_extra`、`display`、`feedback`、`input`、`log_viewer`、`media_input`、`mobile_layout`、`mobile_nav`、`navigation`、`menus`、`overlay`、`command_palette`、`data`、`calendar`、`layout`、`text_code`、`markdown`。
//! 所有既有公有符号均在本模块统一重导出,保持 100% 向后兼容。

use forma_kernel::{Path, SceneItem};

/// 生成居中对齐的对勾矢量路径(`DataTable` 与 `Stepper` 共用,避免缺失字形豆腐块)。
pub(crate) fn checkmark_item(size: f32, rgba: [u8; 4]) -> SceneItem {
    let pt = |nx: f32, ny: f32| (nx * size, ny * size);
    let mut path = Path::new();
    let (x0, y0) = pt(0.18, 0.52);
    path.move_to(x0, y0);
    for (nx, ny) in [
        (0.42, 0.76),
        (0.84, 0.28),
        (0.74, 0.18),
        (0.42, 0.56),
        (0.28, 0.42),
    ] {
        let (x, y) = pt(nx, ny);
        path.line_to(x, y);
    }
    path.close();
    SceneItem::Path {
        path,
        rgba,
        clip: None,
    }
}

pub mod bars;
pub mod calendar;
pub mod charts;
pub mod charts_extra;
pub mod command_palette;
pub mod data;
pub mod display;
pub mod display_extra;
pub mod feedback;
pub mod forms;
pub mod input;
pub mod input_advanced;
pub mod layout;
pub mod log_viewer;
pub mod markdown;
pub mod media_input;
pub mod menus;
pub mod mobile_layout;
pub mod mobile_nav;
pub mod navigation;
pub mod overlay;
pub mod pickers;
pub mod responsive;
pub mod sheets;
pub mod text_code;

pub use bars::{DockTab, DockTabs, StatusBar, ToolBar, ToolBarItem};
pub use calendar::{CalendarEvent, CalendarView};
pub use charts::{BarChart, LineChart, LineSeries, RealtimeSparkline, Sparkline};
pub use charts_extra::{DonutChart, DonutSegment, Gauge, LevelMeter, WaveformView};
pub use command_palette::{CommandItem, CommandPalette};
pub use data::{DataTable, TreeNode, TreeView};
pub use display::{Badge, BadgeTone, Card, Chip, Divider};
pub use display_extra::{Avatar, AvatarGroup, EmptyState, Skeleton, SkeletonShape, StatusDot};
pub use feedback::{AlertBanner, ProgressBar, ToastStack};
pub use forms::{Combobox, FormField, NumberInput, OtpInput};
pub use input::{ColorPicker, SearchInput, Slider};
pub use input_advanced::{FileUploadDropzone, FilterBar, Rating, ShortcutRecorder, TagInput};
pub use layout::{Accordion, SplitPane};
pub use log_viewer::{LogEntry, LogLevel, LogViewer};
pub use markdown::{
    MarkdownBlock, MarkdownView, ParsedInline, parse_inline_markdown, parse_markdown_blocks,
};
pub use media_input::SeekBar;
pub use menus::{ContextMenu, MenuBar, MenuEntry};
pub use mobile_layout::{Carousel, FloatingActionButton, ListTile, PullToRefresh, SwipeActionRow};
pub use mobile_nav::{BottomNavItem, BottomNavigationBar, NavigationHeader};
pub use navigation::{Breadcrumb, Pagination, SegmentedControl, Stepper, Tabs};
pub use overlay::{ConfirmPopover, ModalDialog, Popover, Select, Tooltip};
pub use pickers::{DatePicker, RangeSlider};
pub use responsive::{AdaptiveShell, ContainerQueryBox, ResponsiveGrid};
pub use sheets::{BottomSheet, Drawer, DrawerSide, SheetDetent};
pub use text_code::{CodeView, InlineEditableText, SyntaxLang};

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use crate::view::{EdgeInsets, Element, Justify, Text, View};
    use forma_design::TabsState;
    use forma_kernel::{ColorRole, Role};
    use forma_layout::Size;
    use forma_runtime::FrameEngine;

    fn test_engine() -> FrameEngine {
        FrameEngine::new(Size {
            width: 800.0,
            height: 600.0,
        })
    }

    #[test]
    fn stage6a_widgets_mount_with_valid_ax_and_actions() {
        let mut engine = test_engine();
        let mut tree = TreeView::new(
            "Files",
            vec![TreeNode::new("root", "src").push(TreeNode::new("lib", "lib.rs"))],
        )
        .select_action_prefix("tree_sel")
        .toggle_action_prefix("tree_tog");
        tree.toggle_expanded("root");

        let tabs_state = TabsState::new(2);
        let root_view: View = Element::column(8.0)
            .padding_insets(EdgeInsets::symmetric(12.0, 8.0))
            .justify(Justify::SpaceAround)
            .flex_wrap(true)
            .min_width(200.0)
            .max_width(760.0)
            .max_height(580.0)
            .push(Badge::new("NEW").tone(BadgeTone::Success))
            .push(Badge::new("TIP").tone(BadgeTone::Info))
            .push(
                Chip::new("Rust")
                    .selected(true)
                    .tone(BadgeTone::Accent)
                    .action("chip:rust"),
            )
            .push(Divider::horizontal())
            .push(Divider::vertical().color([10, 20, 30, 255]))
            .push(
                Card::new("SummaryCard")
                    .padding_insets(EdgeInsets::only(8.0, 12.0, 8.0, 12.0))
                    .accent_border(true)
                    .action("card:open")
                    .push(Text::new("Card body")),
            )
            .push(
                ProgressBar::new("Upload", 0.42)
                    .width(200.0)
                    .height(10.0)
                    .show_label(true),
            )
            .push(
                AlertBanner::new(BadgeTone::Warning, "Heads up", "Check quota")
                    .dismiss_action("alert:dismiss"),
            )
            .push(
                SegmentedControl::new("ViewMode", ["List", "Grid", "Board"], 1)
                    .action_prefix("seg"),
            )
            .push(
                DataTable::new(
                    "Users",
                    ["Name", "Role"],
                    vec![
                        vec!["Ada".into(), "Admin".into()],
                        vec!["Linus".into(), "Maintainer".into()],
                    ],
                )
                .sort_col(Some((0, true)))
                .compact(true)
                .sort_action_prefix("sort")
                .row_action_prefix("row"),
            )
            .push(
                Accordion::new("Details", true)
                    .action("acc:toggle")
                    .push(Text::caption("Expanded content")),
            )
            .push(Tabs::new("NavTabs", ["Overview", "Settings"], &tabs_state).action_prefix("tab"))
            .push(tree)
            .push(Slider::new("Volume", 0.5).action_prefix("vol"))
            .into();

        let mounted = mount(&mut engine, None, &root_view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();

        let action_names: Vec<&str> = mounted.actions.iter().map(|a| a.name.as_str()).collect();
        for expected in [
            "chip:rust",
            "card:open",
            "alert:dismiss",
            "seg:0",
            "seg:1",
            "seg:2",
            "sort:0",
            "sort:1",
            "row:0",
            "row:1",
            "acc:toggle",
            "tab:0",
            "tab:1",
            "tree_tog:root",
            "tree_sel:root",
            "tree_sel:lib",
            "vol:dec",
            "vol:inc",
        ] {
            assert!(
                action_names.contains(&expected),
                "missing expected action `{expected}` in {action_names:?}"
            );
        }

        // Verify ADR-021 upgraded semantic roles landed accurately.
        let roles: Vec<Role> = mounted.semantics.iter().map(|s| s.role).collect();
        for expected_role in [
            Role::ProgressBar,
            Role::Alert,
            Role::Grid,
            Role::Tree,
            Role::TabList,
        ] {
            assert!(
                roles.contains(&expected_role),
                "missing expected semantic role {expected_role:?} in {roles:?}"
            );
        }

        // Verify extended layout properties landed on root node style.
        let style = engine.style(mounted.root).unwrap();
        assert_eq!(
            style.justify_content,
            Some(forma_layout::JustifyContent::SpaceAround)
        );
        assert_eq!(style.flex_wrap, forma_layout::FlexWrap::Wrap);
        assert_eq!(style.min_size.width, forma_layout::Dimension::length(200.0));
        assert_eq!(style.max_size.width, forma_layout::Dimension::length(760.0));
        assert_eq!(
            style.max_size.height,
            forma_layout::Dimension::length(580.0)
        );
    }

    #[test]
    fn upgraded_select_exposes_combobox_role() {
        let select = Select::new("Country", ["CN", "US"], 0).to_element();
        assert_eq!(select.role, Role::ComboBox);
    }

    #[test]
    fn accordion_hides_body_when_collapsed() {
        let collapsed = Accordion::new("Info", false)
            .push(Text::new("Secret"))
            .to_element();
        assert_eq!(collapsed.children.len(), 1);
        let expanded = Accordion::new("Info", true)
            .push(Text::new("Secret"))
            .to_element();
        assert_eq!(expanded.children.len(), 3);
    }

    #[test]
    fn slider_without_action_prefix_keeps_plain_slider_role() {
        let plain = Slider::new("Gain", 0.3).to_element();
        assert_eq!(plain.role, Role::Slider);
        assert!(plain.children.is_empty());
    }

    #[test]
    fn border_role_follows_resolved_theme_tokens() {
        let mut engine = test_engine();
        let view = View::Element(
            Element::new(Role::Generic, "ThemedBox")
                .width(120.0)
                .height(60.0)
                .radii([6.0; 4])
                .border_role(1.0, ColorRole::Border),
        );
        let mounted = mount(&mut engine, None, &view).unwrap();
        let initial_color = engine.border(mounted.root).unwrap().color;

        let mut colors = [[0u8; 4]; forma_kernel::COLOR_ROLE_COUNT];
        colors[ColorRole::Border.index()] = [220, 40, 80, 255];
        let custom = forma_kernel::ResolvedTokenSet::from_colors(colors);
        assert_ne!(initial_color, [220, 40, 80, 255]);
        engine.set_resolved_tokens(custom);

        let graph = forma_kernel::ReactiveGraph::new();
        engine.tick(&graph, mounted.root).unwrap();
        assert_eq!(
            engine.border(mounted.root).unwrap().color,
            [220, 40, 80, 255]
        );
        let scene = engine.record_scene(mounted.root).unwrap();
        let has_themed_border = scene.items.iter().any(|item| {
            matches!(
                item,
                forma_kernel::SceneItem::RoundedRect {
                    border: Some(stroke),
                    ..
                } if stroke.color == [220, 40, 80, 255]
            )
        });
        assert!(
            has_themed_border,
            "rendered border must follow ColorRole::Border"
        );
    }
}
