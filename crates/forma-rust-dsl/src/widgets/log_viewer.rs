//! 虚拟化日志查看器(`ADR-021` Tier 2 / Wave 8D):`LogLevel`、`LogEntry`、`LogViewer`。

use forma_design::{VirtualAnchor, VirtualWindowState};
use forma_kernel::{ColorRole, Role};

use crate::view::{Align, Direction, Element, Justify, Text, View};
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

/// 虚拟化日志查看器(`VirtualWindowState` 窗口化 + 级别过滤 + 关键词搜索指示 + 贴底尾随徽章)。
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
    /// 当前滚动偏移(dp;非贴底模式下生效)。
    pub scroll_offset: f32,
    /// 是否启用底部粘滞尾随模式。
    pub sticky_bottom: bool,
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
            scroll_offset: 0.0,
            sticky_bottom: true,
        }
    }

    /// 设置滚动偏移(dp;当 `sticky_bottom == false` 时控制虚拟化窗口起点)。
    #[must_use]
    pub fn scroll_offset(mut self, offset: f32) -> Self {
        self.scroll_offset = offset.max(0.0);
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

    /// 过滤后的条目列表。
    #[must_use]
    pub fn filtered_entries(&self) -> Vec<&LogEntry> {
        let q = self.search_query.trim().to_ascii_lowercase();
        self.entries
            .iter()
            .filter(|e| e.level >= self.min_level)
            .filter(|e| {
                q.is_empty()
                    || e.message.to_ascii_lowercase().contains(&q)
                    || e.source.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    /// 展开为 `Role::List` 虚拟化日志容器。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let filtered = self.filtered_entries();
        let anchor = if self.sticky_bottom {
            VirtualAnchor::BottomSticky
        } else {
            VirtualAnchor::Top
        };
        let mut window =
            VirtualWindowState::new(filtered.len(), self.row_height, self.viewport_height)
                .with_anchor(anchor)
                .with_overscan(1);
        if !self.sticky_bottom && self.scroll_offset > 0.0 {
            window.set_scroll_offset(self.scroll_offset);
        }
        let range = window.window();

        let mut header = Element::row(8.0)
            .align(Align::Center)
            .justify(Justify::SpaceBetween)
            .padding_xy(10.0, 6.0)
            .fill_role(ColorRole::Elevated)
            .border_role(1.0, ColorRole::Border);
        let mut left = Element::row(6.0).align(Align::Center);
        left = left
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
        header = header.push(left).push(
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
                ),
        );

        let mut list = Element::new(Role::List, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0)
            .padding(8.0)
            .max_height(self.viewport_height)
            .fill_role(ColorRole::Surface)
            .clip();

        let visible_slice = filtered
            .get(range.start..range.end.min(filtered.len()))
            .unwrap_or(&[]);
        if visible_slice.is_empty() {
            list =
                list.push(Text::caption("No matching log lines").color_role(ColorRole::TextMuted));
        } else {
            for entry in visible_slice {
                let row = Element::new(
                    Role::ListItem,
                    format!("{} {} {}", entry.level.label(), entry.source, entry.message),
                )
                .direction(Direction::Row)
                .align(Align::Center)
                .with_gap(8.0)
                .padding_xy(6.0, 2.0)
                .push(Text::caption(entry.timestamp.clone()).color_role(ColorRole::TextMuted))
                .push(Text::caption(entry.level.label()).color_role(entry.level.color_role()))
                .push(Text::caption(entry.source.clone()).color_role(ColorRole::TextMuted))
                .push(Text::caption(entry.message.clone()).color_role(ColorRole::Text));
                list = list.push(row);
            }
        }

        Element::new(Role::Generic, format!("{} Container", self.name))
            .direction(Direction::Column)
            .radii([10.0; 4])
            .border_role(1.0, ColorRole::Border)
            .clip()
            .push(header)
            .push(list)
    }
}

impl From<LogViewer> for View {
    fn from(value: LogViewer) -> Self {
        View::Element(value.to_element())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn log_viewer_filters_by_level_and_search_and_windows_large_sets() {
        let mut entries = Vec::with_capacity(500);
        for i in 0..500 {
            let level = match i % 4 {
                0 => LogLevel::Trace,
                1 => LogLevel::Info,
                2 => LogLevel::Warn,
                _ => LogLevel::Error,
            };
            entries.push(LogEntry::new(
                format!("12:00:{:02}", i % 60),
                level,
                if i % 2 == 0 { "sensor" } else { "net" },
                format!("event #{i}"),
            ));
        }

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
            panic!("expected list element");
        };
        // Windowed: renders far fewer rows than total filtered count (125).
        assert!(list.children.len() <= 12);
    }

    #[test]
    fn log_viewer_scroll_offset_advances_visible_window_past_row_zero() {
        let entries: Vec<LogEntry> = (0..100)
            .map(|i| LogEntry::new("12:00:00", LogLevel::Info, "core", format!("line #{i}")))
            .collect();
        let top = LogViewer::new("Logs", entries.clone())
            .viewport_height(120.0)
            .sticky_bottom(false)
            .scroll_offset(0.0)
            .to_element();
        let scrolled = LogViewer::new("Logs", entries)
            .viewport_height(120.0)
            .sticky_bottom(false)
            .scroll_offset(400.0)
            .to_element();

        let View::Element(ref top_list) = top.children[1] else {
            panic!("expected top list");
        };
        let View::Element(ref scr_list) = scrolled.children[1] else {
            panic!("expected scrolled list");
        };
        let first_name = |list: &Element| match &list.children[0] {
            View::Element(row) => row.name.clone(),
            _ => String::new(),
        };
        assert!(first_name(top_list).contains("line #0"));
        assert!(!first_name(scr_list).contains("line #0"));
    }
}
