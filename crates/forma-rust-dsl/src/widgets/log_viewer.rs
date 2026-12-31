//! 虚拟化日志查看器(复用 [`VirtualList`] 持久化内核, `SPEC-V2-03-AC8`):
//! `LogLevel`、`LogEntry`、`LogViewer`。

use std::sync::Arc;

use forma_design::{RecycledSlot, VirtualAnchor, VirtualWindowState};
use forma_kernel::{ColorRole, NodeId, Role};
use forma_runtime::FrameEngine;

use crate::view::{Align, Direction, Element, Justify, Text};
use crate::widgets::data::VirtualList;
use crate::widgets::display::{Badge, BadgeTone};

/// 日志级别(`TRACE`/`INFO`/`WARN`/`ERROR`),全部映射至语义 `ColorRole`。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum LogLevel {
    /// 追踪细节(`ColorRole::TextMuted`)。
    Trace,
    /// 常规信息(`ColorRole::Info`)。
    #[default]
    Info,
    /// 警告信息(`ColorRole::Warning`)。
    Warn,
    /// 错误信息(`ColorRole::Danger`)。
    Error,
}

impl LogLevel {
    /// 短标签文本。
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
    /// 对应文本语义色角色。
    #[must_use]
    pub const fn color_role(self) -> ColorRole {
        match self {
            Self::Trace => ColorRole::TextMuted,
            Self::Info => ColorRole::Info,
            Self::Warn => ColorRole::Warning,
            Self::Error => ColorRole::Danger,
        }
    }
    /// 对应徽章色调。
    #[must_use]
    pub const fn badge_tone(self) -> BadgeTone {
        match self {
            Self::Trace => BadgeTone::Neutral,
            Self::Info => BadgeTone::Info,
            Self::Warn => BadgeTone::Warning,
            Self::Error => BadgeTone::Danger,
        }
    }
}

/// 单条结构化日志记录。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LogEntry {
    /// 时间戳文本(如 `"14:22:01.042"`)。
    pub timestamp: String,
    /// 日志级别。
    pub level: LogLevel,
    /// 来源模块名。
    pub source: String,
    /// 消息正文。
    pub message: String,
}

impl LogEntry {
    /// 新建日志条目。
    #[must_use]
    pub fn new(
        timestamp: impl Into<String>,
        level: LogLevel,
        source: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            timestamp: timestamp.into(),
            level,
            source: source.into(),
            message: message.into(),
        }
    }
}

/// 虚拟化日志查看器(持久化 `VirtualWindowState` + `BottomSticky` + spacer + `"Jump to latest"`)。
#[derive(Clone, Debug)]
pub struct LogViewer {
    /// 无障碍名。
    pub name: String,
    /// 原始日志条目。
    pub entries: Vec<LogEntry>,
    /// 最小显示级别过滤器。
    pub min_level: LogLevel,
    /// 可选关键词过滤文本。
    pub search_query: String,
    /// 视口高度(dp)。
    pub viewport_height: f32,
    /// 估算单行高度(dp)。
    pub row_height: f32,
    /// 可选每条日志的实测高度(空切片保持等高快路径)。
    pub entry_heights: Arc<[f32]>,
    /// 当前滚动偏移(dp;非贴底模式下生效)。
    pub scroll_offset: f32,
    /// 是否启用底部粘滞尾随模式。
    pub sticky_bottom: bool,
    /// `"Jump to latest"` 按钮行动名。
    pub jump_latest_action: Option<String>,
}

impl LogViewer {
    /// 新建日志查看器。
    #[must_use]
    pub fn new(name: impl Into<String>, entries: Vec<LogEntry>) -> Self {
        Self {
            name: name.into(),
            entries,
            min_level: LogLevel::Trace,
            search_query: String::new(),
            viewport_height: 180.0,
            row_height: 24.0,
            entry_heights: Arc::from([]),
            scroll_offset: 0.0,
            sticky_bottom: true,
            jump_latest_action: None,
        }
    }
    /// 设置滚动偏移(dp;`NaN`/`-Inf`/`<0` 归零,`+Inf` 在高度同步后滚到底部)。
    #[must_use]
    pub fn scroll_offset(mut self, offset: f32) -> Self {
        self.scroll_offset = VirtualList::sanitize_initial_scroll(offset);
        self
    }
    /// 设置变高日志条目的实测高度序列(空序列保持等高快路径)。
    #[must_use]
    pub fn entry_heights(mut self, heights: impl IntoIterator<Item = f32>) -> Self {
        let collected: Vec<f32> = heights.into_iter().collect();
        self.entry_heights = Arc::from(collected);
        self
    }
    /// 设置最小显示级别。
    #[must_use]
    pub fn min_level(mut self, level: LogLevel) -> Self {
        self.min_level = level;
        self
    }
    /// 设置关键词搜索过滤器。
    #[must_use]
    pub fn search(mut self, query: impl Into<String>) -> Self {
        self.search_query = query.into();
        self
    }
    /// 设置视口高度(dp)。
    #[must_use]
    pub fn viewport_height(mut self, height: f32) -> Self {
        self.viewport_height = height.max(48.0);
        self
    }
    /// 是否锁定底部自动尾随。
    #[must_use]
    pub fn sticky_bottom(mut self, sticky: bool) -> Self {
        self.sticky_bottom = sticky;
        self
    }
    /// 设置 `"Jump to latest"` 按钮行动名。
    #[must_use]
    pub fn jump_latest_action(mut self, action: impl Into<String>) -> Self {
        self.jump_latest_action = Some(action.into());
        self
    }
    /// 强制持久化窗口滚回底部并重新激活贴底粘滞。
    pub fn scroll_to_bottom(engine: &mut FrameEngine, list_node: NodeId) -> bool {
        VirtualList::scroll_to_bottom(engine, list_node)
    }
    /// 相对滚动持久化窗口偏移(dp)。
    pub fn scroll_by(engine: &mut FrameEngine, list_node: NodeId, dy: f32) -> Option<f32> {
        VirtualList::scroll_by(engine, list_node, dy)
    }
    /// 同步追加后的条目总数到持久化窗口(`BottomSticky` 时自动保持贴底)。
    pub fn sync_count(engine: &mut FrameEngine, list_node: NodeId, count: usize) -> Option<bool> {
        VirtualList::set_item_count(engine, list_node, count)
    }
    /// 更新指定日志条目实测高度并返回新的总高度(dp)。
    pub fn record_entry_height(
        engine: &mut FrameEngine,
        list_node: NodeId,
        index: usize,
        height: f32,
    ) -> Option<f32> {
        VirtualList::record_height(engine, list_node, index, height)
    }
    /// 读取持久化钳制后的粘滞表头 Y 偏移(dp)。
    pub fn sticky_header_offset(engine: &FrameEngine, list_node: NodeId) -> Option<f32> {
        VirtualList::sticky_header_y(engine, list_node)
    }
    /// 清理已释放槽位并协调日志列表回收槽位。
    pub fn reconcile_slots(
        engine: &mut FrameEngine,
        list_node: NodeId,
        alloc_node: impl FnMut(usize) -> NodeId,
    ) -> Option<Vec<RecycledSlot>> {
        VirtualList::reconcile_slots_with(engine, list_node, alloc_node)
    }
    /// 过滤后的条目列表。
    #[must_use]
    pub fn filtered_entries(&self) -> Vec<&LogEntry> {
        self.filtered_with_heights().0
    }
    fn filtered_with_heights(&self) -> (Vec<&LogEntry>, Arc<[f32]>) {
        let q = self.search_query.trim().to_ascii_lowercase();
        let has_heights = !self.entry_heights.is_empty();
        let mut out = Vec::new();
        let mut heights = if has_heights {
            Vec::with_capacity(self.entries.len())
        } else {
            Vec::new()
        };
        for (idx, e) in self.entries.iter().enumerate() {
            if e.level < self.min_level {
                continue;
            }
            if !(q.is_empty()
                || e.message.to_ascii_lowercase().contains(&q)
                || e.source.to_ascii_lowercase().contains(&q))
            {
                continue;
            }
            out.push(e);
            if has_heights {
                heights.push(
                    self.entry_heights
                        .get(idx)
                        .copied()
                        .filter(|h| h.is_finite() && *h > 0.0)
                        .unwrap_or(self.row_height),
                );
            }
        }
        let heights_arc: Arc<[f32]> = if has_heights {
            Arc::from(heights)
        } else {
            Arc::from([])
        };
        (out, heights_arc)
    }
    /// 展开为 `Role::List` 虚拟化日志容器(含 `top_spacer`/`bottom_spacer` 与 `"Jump to latest"` 按钮)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (filtered, filtered_heights) = self.filtered_with_heights();
        let anchor = if self.sticky_bottom {
            VirtualAnchor::BottomSticky
        } else {
            VirtualAnchor::Top
        };
        let mut window =
            VirtualWindowState::new(filtered.len(), self.row_height, self.viewport_height)
                .with_anchor(anchor)
                .with_overscan(1);
        VirtualList::sync_heights(&mut window, &filtered_heights);
        if !self.sticky_bottom {
            VirtualList::apply_initial_scroll(&mut window, self.scroll_offset);
        }
        let range = window.window();
        let (start, end, top_spacer, bottom_spacer) =
            VirtualList::clamp_window(filtered.len(), Some(range));

        let mut left = Element::row(6.0)
            .align(Align::Center)
            .push(Text::caption(self.name.clone()).color_role(ColorRole::Text))
            .push(
                Badge::new(format!(">= {}", self.min_level.label()))
                    .tone(self.min_level.badge_tone()),
            );
        if !self.search_query.trim().is_empty() {
            left = left.push(
                Badge::new(format!("match: \"{}\"", self.search_query.trim()))
                    .tone(BadgeTone::Accent),
            );
        }
        let jump_act = self
            .jump_latest_action
            .clone()
            .unwrap_or_else(|| String::from("log:jump_latest"));
        let jump_btn = Element::new(Role::Button, "Jump to latest")
            .padding_xy(8.0, 3.0)
            .radii([6.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Surface)
            .action(jump_act)
            .push(Text::caption("Jump to latest").color_role(ColorRole::Accent));
        let header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .padding_xy(10.0, 6.0)
            .fill_role(ColorRole::Elevated)
            .border_role(1.0, ColorRole::Border)
            .push(left)
            .push(
                Element::row(6.0)
                    .align(Align::Center)
                    .push(
                        Text::caption(format!("{}/{} rows", filtered.len(), self.entries.len()))
                            .color_role(ColorRole::TextMuted),
                    )
                    .push(
                        Badge::new(if self.sticky_bottom { "TAIL" } else { "PAUSED" }).tone(
                            if self.sticky_bottom {
                                BadgeTone::Success
                            } else {
                                BadgeTone::Neutral
                            },
                        ),
                    )
                    .push(jump_btn),
            );

        let mut list = Element::new(Role::List, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0)
            .padding(8.0)
            .max_height(self.viewport_height)
            .fill_role(ColorRole::Surface)
            .clip();
        list.local_state = Some(VirtualList::local_state_spec(
            filtered.len(),
            self.row_height,
            self.viewport_height,
            anchor,
            1,
            if self.sticky_bottom {
                f32::INFINITY
            } else {
                self.scroll_offset
            },
            filtered_heights,
            Some(self.row_height),
        ));
        list = VirtualList::push_spacer(list, "top-spacer", "TopSpacer", top_spacer, true);
        let visible = filtered.get(start..end).unwrap_or(&[]);
        if visible.is_empty() {
            list = list.push(
                Text::caption("No matching log lines")
                    .color_role(ColorRole::TextMuted)
                    .key("empty-state"),
            );
        } else {
            for (offset, entry) in visible.iter().enumerate() {
                let row_idx = start + offset;
                list = list.push(
                    Element::new(
                        Role::ListItem,
                        format!("{} {} {}", entry.level.label(), entry.source, entry.message),
                    )
                    .key(format!("log-{row_idx}"))
                    .direction(Direction::Row)
                    .align(Align::Center)
                    .with_gap(8.0)
                    .padding_xy(6.0, 2.0)
                    .push(Text::caption(entry.timestamp.clone()).color_role(ColorRole::TextMuted))
                    .push(Text::caption(entry.level.label()).color_role(entry.level.color_role()))
                    .push(Text::caption(entry.source.clone()).color_role(ColorRole::TextMuted))
                    .push(Text::caption(entry.message.clone()).color_role(ColorRole::Text)),
                );
            }
        }
        list = VirtualList::push_spacer(list, "bottom-spacer", "BottomSpacer", bottom_spacer, true);

        Element::new(Role::Generic, format!("{} Container", self.name))
            .direction(Direction::Column)
            .radii([10.0; 4])
            .border_role(1.0, ColorRole::Border)
            .clip()
            .push(header)
            .push(list)
    }
}

impl_view_from!(LogViewer);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::View;
    use crate::mount::{mount, sync_semantics, unmount};
    use forma_layout::Size;

    #[test]
    fn log_viewer_filters_and_windows_large_sets() {
        let entries: Vec<LogEntry> = (0..500)
            .map(|i| {
                let level = [
                    LogLevel::Trace,
                    LogLevel::Info,
                    LogLevel::Warn,
                    LogLevel::Error,
                ][i % 4];
                LogEntry::new(
                    format!("12:00:{:02}", i % 60),
                    level,
                    if i % 2 == 0 { "sensor" } else { "net" },
                    format!("event #{i}"),
                )
            })
            .collect();
        let viewer = LogViewer::new("Telemetry Logs", entries)
            .min_level(LogLevel::Warn)
            .search("net")
            .viewport_height(140.0)
            .sticky_bottom(true);
        assert!(
            viewer
                .filtered_entries()
                .iter()
                .all(|e| e.level >= LogLevel::Warn && e.source == "net")
        );
        let el = viewer.to_element();
        let View::Element(ref list) = el.children[1] else {
            panic!("expected list")
        };
        assert!(list.children.len() <= 14);
    }

    #[test]
    fn log_viewer_sticky_scroll_append_jump_latest_and_evict() {
        let entries: Vec<LogEntry> = (0..1000)
            .map(|i| LogEntry::new("12:00:00", LogLevel::Info, "core", format!("line #{i}")))
            .collect();
        let mut engine = FrameEngine::new(Size {
            width: 800.0,
            height: 600.0,
        });
        let mounted = mount(
            &mut engine,
            None,
            &View::from(LogViewer::new("Logs", entries).viewport_height(120.0)),
        )
        .unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let list_node = mounted
            .semantics
            .iter()
            .find(|s| s.role == Role::List)
            .unwrap()
            .node;
        assert_eq!(
            LogViewer::sync_count(&mut engine, list_node, 1050),
            Some(true)
        );
        LogViewer::scroll_by(&mut engine, list_node, -200.0);
        assert_eq!(
            LogViewer::sync_count(&mut engine, list_node, 1100),
            Some(false)
        );
        assert!(LogViewer::scroll_to_bottom(&mut engine, list_node));
        assert_eq!(
            LogViewer::sync_count(&mut engine, list_node, 1150),
            Some(true)
        );
        unmount(&mut engine, mounted).unwrap();
        assert_eq!(engine.table_counts().state_store_entries, 0);
    }

    #[test]
    fn log_viewer_variable_heights_and_scroll_boundaries() {
        use crate::widgets::VIRTUAL_WINDOW_STATE_KEY;

        let entries: Vec<LogEntry> = (0..10)
            .map(|i| LogEntry::new("12:00:00", LogLevel::Info, "core", format!("line #{i}")))
            .collect();
        let heights = vec![20.0, 60.0, 30.0, 80.0, 24.0, 50.0, 20.0, 40.0, 36.0, 40.0];
        let total: f32 = heights.iter().sum();

        for offset in [
            -100.0,
            999_999.0,
            f32::NAN,
            f32::NEG_INFINITY,
            f32::INFINITY,
        ] {
            let mut engine = FrameEngine::new(Size {
                width: 640.0,
                height: 400.0,
            });
            let viewer = LogViewer::new("VarLogs", entries.clone())
                .entry_heights(heights.clone())
                .viewport_height(100.0)
                .sticky_bottom(false)
                .scroll_offset(offset);
            let el = viewer.to_element();
            let View::Element(ref list_el) = el.children[1] else {
                panic!("expected list element");
            };
            assert!(
                list_el.children.iter().all(|c| c.key_ref().is_some()),
                "all LogViewer list children must be keyed"
            );
            let mounted = mount(&mut engine, None, &View::Element(el)).unwrap();
            sync_semantics(&mut engine, &mounted.semantics).unwrap();
            let list_node = mounted
                .semantics
                .iter()
                .find(|s| s.role == Role::List)
                .unwrap()
                .node;
            let st = engine
                .state_store()
                .get(list_node, &VIRTUAL_WINDOW_STATE_KEY)
                .unwrap();
            assert!((st.total_height() - total).abs() < 0.01);
            if offset == f32::INFINITY || offset > total {
                assert!(
                    (st.scroll_offset() - (total - 100.0)).abs() < 0.01,
                    "offset={offset} expected max scroll {}, got {}",
                    total - 100.0,
                    st.scroll_offset()
                );
            } else {
                assert_eq!(st.scroll_offset(), 0.0);
            }
            assert!(LogViewer::record_entry_height(&mut engine, list_node, 0, 44.0).is_some());
            assert!(LogViewer::sticky_header_offset(&engine, list_node).is_some());
            unmount(&mut engine, mounted).unwrap();
            assert_eq!(engine.table_counts().state_store_entries, 0);
        }

        // Empty filtered set stays keyed and safe.
        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 400.0,
        });
        let empty = LogViewer::new("EmptyLogs", entries)
            .search("does-not-match")
            .entry_heights(heights)
            .viewport_height(100.0);
        let el = empty.to_element();
        let View::Element(ref list_el) = el.children[1] else {
            panic!("expected list element");
        };
        assert!(
            list_el
                .children
                .iter()
                .any(|c| c.key_ref() == Some("empty-state"))
        );
        let mounted = mount(&mut engine, None, &View::Element(el)).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        let list_node = mounted
            .semantics
            .iter()
            .find(|s| s.role == Role::List)
            .unwrap()
            .node;
        assert_eq!(LogViewer::sync_count(&mut engine, list_node, 0), Some(true));
        assert!(
            LogViewer::reconcile_slots(&mut engine, list_node, |_| list_node)
                .unwrap()
                .is_empty()
        );
        unmount(&mut engine, mounted).unwrap();
        assert_eq!(engine.table_counts().state_store_entries, 0);
    }
}
