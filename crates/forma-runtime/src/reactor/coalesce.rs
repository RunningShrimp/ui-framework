//! 高频事件合并器(`EventCoalescer`):压缩连续移动/滚轮/缩放/重绘并严保离散事件顺序。

use crate::platform::{PlatformEvent, PointerKind, WindowEvent};
use crate::surface::WindowId;

/// 合并器累计统计。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CoalesceStats {
    /// 推入的原始事件总数。
    pub events_in: u64,
    /// `drain` 输出的事件总数。
    pub events_out: u64,
    /// 被合并或去重的事件数。
    pub coalesced_count: u64,
}

/// 窗口平台事件合并队列。
///
/// 合并策略:
/// - 连续同窗口同 `id` 的 `PointerKind::Move`:仅保留最新 `(x, y, button, scale)`;
/// - 连续同窗口的 `Wheel`:累加 `(dx, dy)`;
/// - 连续同窗口的 `WindowEvent::Resized`:仅保留最新尺寸与缩放;
/// - 连续同窗口的 `WindowEvent::Redraw`:去重为单次;
/// - 其余离散事件(`PointerDown`/`Up`/`Cancel`、按键、IME、焦点、关闭等)充当顺序屏障,绝不重排。
#[derive(Debug, Default)]
pub struct EventCoalescer {
    queue: Vec<(WindowId, PlatformEvent)>,
    stats: CoalesceStats,
}

impl EventCoalescer {
    /// 创建空合并器。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 推入一条窗口平台事件,若与队尾同类别高频事件可合并则原地折叠。
    pub fn push(&mut self, window: WindowId, event: PlatformEvent) {
        self.stats.events_in = self.stats.events_in.saturating_add(1);
        if let Some((last_win, last_ev)) = self.queue.last_mut()
            && *last_win == window
            && try_coalesce(last_ev, &event)
        {
            self.stats.coalesced_count = self.stats.coalesced_count.saturating_add(1);
            return;
        }
        self.queue.push((window, event));
    }

    /// 排空全部待处理事件并更新 [`CoalesceStats::events_out`]。
    pub fn drain(&mut self) -> Vec<(WindowId, PlatformEvent)> {
        let out = std::mem::take(&mut self.queue);
        self.stats.events_out = self.stats.events_out.saturating_add(out.len() as u64);
        out
    }

    /// 返回当前累计合并统计。
    #[must_use]
    pub const fn stats(&self) -> CoalesceStats {
        self.stats
    }

    /// 当前待排空事件数。
    #[must_use]
    pub fn len(&self) -> usize {
        self.queue.len()
    }

    /// 队列是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }

    /// 清空缓冲队列与累计统计。
    pub fn clear(&mut self) {
        self.queue.clear();
        self.stats = CoalesceStats::default();
    }
}

fn try_coalesce(prev: &mut PlatformEvent, next: &PlatformEvent) -> bool {
    match (prev, next) {
        (
            PlatformEvent::Pointer {
                id: prev_id,
                kind: PointerKind::Move,
                button: prev_btn,
                x: prev_x,
                y: prev_y,
                scale: prev_scale,
            },
            PlatformEvent::Pointer {
                id: next_id,
                kind: PointerKind::Move,
                button: next_btn,
                x: next_x,
                y: next_y,
                scale: next_scale,
            },
        ) if prev_id == next_id => {
            *prev_btn = *next_btn;
            *prev_x = *next_x;
            *prev_y = *next_y;
            *prev_scale = *next_scale;
            true
        }
        (
            PlatformEvent::Wheel {
                dx: prev_dx,
                dy: prev_dy,
            },
            PlatformEvent::Wheel {
                dx: next_dx,
                dy: next_dy,
            },
        ) => {
            *prev_dx += *next_dx;
            *prev_dy += *next_dy;
            true
        }
        (
            PlatformEvent::Window(WindowEvent::Resized {
                logical: prev_logical,
                physical: prev_physical,
                scale: prev_scale,
            }),
            PlatformEvent::Window(WindowEvent::Resized {
                logical: next_logical,
                physical: next_physical,
                scale: next_scale,
            }),
        ) => {
            *prev_logical = *next_logical;
            *prev_physical = *next_physical;
            *prev_scale = *next_scale;
            true
        }
        (
            PlatformEvent::Window(WindowEvent::Redraw),
            PlatformEvent::Window(WindowEvent::Redraw),
        ) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_layout::Size;

    use super::*;

    fn move_ev(id: u64, x: f32, y: f32) -> PlatformEvent {
        PlatformEvent::Pointer {
            id,
            kind: PointerKind::Move,
            button: 0,
            x,
            y,
            scale: 1.0,
        }
    }

    #[test]
    fn coalesces_thousand_moves_between_down_and_up_preserving_order() {
        let mut coalescer = EventCoalescer::new();
        let win = WindowId(1);
        coalescer.push(
            win,
            PlatformEvent::Pointer {
                id: 7,
                kind: PointerKind::Down,
                button: 0,
                x: 1.0,
                y: 2.0,
                scale: 1.0,
            },
        );
        for i in 0..1_000 {
            coalescer.push(win, move_ev(7, i as f32, (i * 2) as f32));
        }
        coalescer.push(
            win,
            PlatformEvent::Pointer {
                id: 7,
                kind: PointerKind::Up,
                button: 0,
                x: 999.0,
                y: 1998.0,
                scale: 1.0,
            },
        );

        let drained = coalescer.drain();
        assert_eq!(drained.len(), 3);
        assert!(matches!(
            drained[0].1,
            PlatformEvent::Pointer {
                kind: PointerKind::Down,
                ..
            }
        ));
        assert!(matches!(
            drained[1].1,
            PlatformEvent::Pointer {
                kind: PointerKind::Move,
                x,
                y,
                ..
            } if x == 999.0 && y == 1998.0
        ));
        assert!(matches!(
            drained[2].1,
            PlatformEvent::Pointer {
                kind: PointerKind::Up,
                ..
            }
        ));
        let stats = coalescer.stats();
        assert_eq!(stats.events_in, 1_002);
        assert_eq!(stats.events_out, 3);
        assert_eq!(stats.coalesced_count, 999);
    }

    #[test]
    fn sums_consecutive_wheel_events() {
        let mut coalescer = EventCoalescer::new();
        let win = WindowId(1);
        coalescer.push(win, PlatformEvent::Wheel { dx: 1.5, dy: -2.0 });
        coalescer.push(win, PlatformEvent::Wheel { dx: 2.5, dy: -3.0 });
        coalescer.push(win, PlatformEvent::Wheel { dx: -1.0, dy: 0.5 });

        let drained = coalescer.drain();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].1, PlatformEvent::Wheel { dx: 3.0, dy: -4.5 });
    }

    #[test]
    fn keeps_latest_resize_and_dedupes_redraw_per_window() {
        let mut coalescer = EventCoalescer::new();
        let w1 = WindowId(1);
        let w2 = WindowId(2);
        coalescer.push(
            w1,
            PlatformEvent::Window(WindowEvent::Resized {
                logical: Size {
                    width: 400.0,
                    height: 300.0,
                },
                physical: (400, 300),
                scale: 1.0,
            }),
        );
        coalescer.push(
            w1,
            PlatformEvent::Window(WindowEvent::Resized {
                logical: Size {
                    width: 800.0,
                    height: 600.0,
                },
                physical: (1600, 1200),
                scale: 2.0,
            }),
        );
        coalescer.push(w1, PlatformEvent::Window(WindowEvent::Redraw));
        coalescer.push(w1, PlatformEvent::Window(WindowEvent::Redraw));
        coalescer.push(w2, PlatformEvent::Window(WindowEvent::Redraw));

        let drained = coalescer.drain();
        assert_eq!(drained.len(), 3);
        assert_eq!(
            drained[0].1,
            PlatformEvent::Window(WindowEvent::Resized {
                logical: Size {
                    width: 800.0,
                    height: 600.0,
                },
                physical: (1600, 1200),
                scale: 2.0,
            })
        );
        assert_eq!(drained[1].0, w1);
        assert_eq!(drained[2].0, w2);
    }

    #[test]
    fn keeps_distinct_pointer_ids_separate() {
        let mut coalescer = EventCoalescer::new();
        let win = WindowId(1);
        coalescer.push(win, move_ev(1, 0.0, 0.0));
        coalescer.push(win, move_ev(2, 5.0, 5.0));
        coalescer.push(win, move_ev(1, 10.0, 10.0));

        assert_eq!(coalescer.drain().len(), 3);
        assert_eq!(coalescer.stats().coalesced_count, 0);
    }
}
