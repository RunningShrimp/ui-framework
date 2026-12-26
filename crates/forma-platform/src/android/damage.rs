#![allow(dead_code)] // 仅 android 目标调用;宿主侧由单元测试覆盖

//! 脏矩形 → 行区间的纯计算(宿主可测;M7.6 §2)。
//!
//! Android 的 `ANativeWindow_lock` 只能按行写入(整行 stride),
//! 因此把 `PresentTarget::present_damaged` 的矩形集合归并为 `y0..y1` 行区间,
//! 由 `surface::blit` 只提交这段行。空/退化输入返回 `None`(不必锁缓冲)。

use forma_kernel::Rect;

/// 把脏矩形集合归并为 `(y0, y1)` 行区间(半开区间,已裁剪到 `height`)。
///
/// - 空集合或全部落在视口外 → `None`;
/// - 多个矩形取并集(Android 一次 lock 只能写一段连续行,宁可多写不漏写);
/// - 结果 `y1 > y0` 才返回。
#[must_use]
pub fn rows_for_damage(damage: &[Rect], height: u32) -> Option<(u32, u32)> {
    let mut min_y = u32::MAX;
    let mut max_y = 0u32;
    for rect in damage {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            continue;
        }
        let top = rect.y.max(0.0).floor() as u32;
        let bottom = (rect.y + rect.height).max(0.0).ceil() as u32;
        let top = top.min(height);
        let bottom = bottom.min(height);
        if bottom <= top {
            continue;
        }
        min_y = min_y.min(top);
        max_y = max_y.max(bottom);
    }
    if min_y == u32::MAX || max_y <= min_y {
        None
    } else {
        Some((min_y, max_y))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use forma_kernel::Rect;

    use super::rows_for_damage;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn empty_damage_yields_no_rows() {
        assert_eq!(rows_for_damage(&[], 320), None);
    }

    #[test]
    fn single_rect_is_clamped_and_rounded_outward() {
        let rows = rows_for_damage(&[rect(10.0, 8.4, 40.0, 10.2)], 320);
        assert_eq!(rows, Some((8, 19)));
    }

    #[test]
    fn multiple_rects_union_into_one_contiguous_span() {
        let rows = rows_for_damage(
            &[rect(0.0, 4.0, 10.0, 6.0), rect(0.0, 20.0, 10.0, 5.0)],
            320,
        );
        assert_eq!(rows, Some((4, 25)));
    }

    #[test]
    fn rows_beyond_viewport_are_clamped_or_dropped() {
        let rows = rows_for_damage(&[rect(0.0, 310.0, 10.0, 40.0)], 320);
        assert_eq!(rows, Some((310, 320)));
        assert_eq!(rows_for_damage(&[rect(0.0, 340.0, 10.0, 40.0)], 320), None);
    }

    #[test]
    fn zero_size_rects_are_ignored() {
        assert_eq!(rows_for_damage(&[rect(0.0, 10.0, 0.0, 10.0)], 320), None);
    }
}
