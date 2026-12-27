//! 诊断叠加层的像素标注原语(`capture_frame` 的 `overlay`,AX-M14)。
//!
//! 规范锚点:治理规范 §2.3 `capture_frame` 行与 L587(叠加红色 HitRect /
//! APCA 数值热区)。标注只画在工具面回读出的像素副本上:不进场景帧、
//! 不参与脏矩形与黄金图,因此不依赖渲染层,也不需要字体光栅。

use std::collections::BTreeMap;

use forma_kernel::PixelBuffer;

/// 命中盒描边色(规范 L587:红色 HitRect)。
pub const HIT_RECT_RGBA: [u8; 4] = [255, 0, 0, 255];
/// APCA 失败档描边色。
pub const APCA_FAIL_RGBA: [u8; 4] = [255, 0, 255, 255];
/// APCA「仅大字达标」档描边色(亦用于 Voronoi 间距不足警告边界)。
pub const APCA_LARGE_ONLY_RGBA: [u8; 4] = [255, 165, 0, 255];
/// APCA 达标档描边色。
pub const APCA_PASS_RGBA: [u8; 4] = [0, 150, 0, 255];
/// Voronoi 正常间距边界色(青绿)。
pub const VORONOI_OK_RGBA: [u8; 4] = [0, 180, 180, 255];
/// 焦点顺序连线色(蓝)。
pub const FOCUS_ORDER_LINE_RGBA: [u8; 4] = [0, 120, 255, 255];
/// AX 标签常规描边色(青)。
pub const AX_TAG_BORDER_RGBA: [u8; 4] = [0, 220, 255, 255];

/// Voronoi 包围盒外扩像素边距。
const VORONOI_MARGIN_PX: i32 = 12;

/// 数值标签底色(不透明白)。
const TAG_BG_RGBA: [u8; 4] = [255, 255, 255, 255];
/// 数值标签字色(黑)。
const TAG_FG_RGBA: [u8; 4] = [0, 0, 0, 255];

/// 字形宽(像素)。
const GLYPH_WIDTH: i32 = 3;
/// 字形高(像素)。
const GLYPH_HEIGHT: i32 = 5;
/// 字间距(像素)。
const GLYPH_GAP: i32 = 1;
/// 标签四边留白(像素)。
const TAG_PADDING: i32 = 1;

/// 写一个像素;落在缓冲区外的坐标直接丢弃。
fn put(buffer: &mut PixelBuffer, x: i32, y: i32, rgba: [u8; 4]) {
    if x < 0
        || y < 0
        || x >= i32::try_from(buffer.width).unwrap_or(i32::MAX)
        || y >= i32::try_from(buffer.height).unwrap_or(i32::MAX)
    {
        return;
    }
    let index = (y as usize * buffer.width as usize + x as usize) * 4;
    let Some(slot) = buffer.rgba.get_mut(index..index + 4) else {
        return;
    };
    slot.copy_from_slice(&rgba);
}

/// 画 1px 矩形描边(四条边;宽或高不为正时不画)。
pub fn stroke_rect(buffer: &mut PixelBuffer, x: i32, y: i32, w: i32, h: i32, rgba: [u8; 4]) {
    if w <= 0 || h <= 0 {
        return;
    }
    for i in 0..w {
        put(buffer, x + i, y, rgba);
        put(buffer, x + i, y + h - 1, rgba);
    }
    for j in 0..h {
        put(buffer, x, y + j, rgba);
        put(buffer, x + w - 1, y + j, rgba);
    }
}

/// 填充矩形(宽或高不为正时不画)。
pub(crate) fn fill_rect(buffer: &mut PixelBuffer, x: i32, y: i32, w: i32, h: i32, rgba: [u8; 4]) {
    for j in 0..h.max(0) {
        for i in 0..w.max(0) {
            put(buffer, x + i, y + j, rgba);
        }
    }
}

/// 3×5 点阵字形(每行 3 位,高位在左);覆盖 `0-9`、`-`、`@`、`e` 与 `A-Z`(小写回退到大写)。
fn glyph(ch: char) -> Option<[u8; 5]> {
    let key = if ch == 'e' {
        'e'
    } else {
        ch.to_ascii_uppercase()
    };
    let rows = match key {
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [7, 1, 7, 4, 7],
        '3' => [7, 1, 3, 1, 7],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 7, 1, 7],
        '6' => [7, 4, 7, 5, 7],
        '7' => [7, 1, 1, 2, 2],
        '8' => [7, 5, 7, 5, 7],
        '9' => [7, 5, 7, 1, 7],
        '-' => [0, 0, 7, 0, 0],
        '@' => [2, 5, 7, 4, 3],
        'e' => [0, 2, 7, 4, 3],
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 7, 4, 7],
        'F' => [7, 4, 7, 4, 4],
        'G' => [7, 4, 5, 5, 7],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [3, 1, 1, 5, 2],
        'K' => [5, 5, 6, 5, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [7, 5, 5, 5, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 7, 1],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        _ => return None,
    };
    Some(rows)
}

/// 数值标签的占用尺寸 `(宽, 高)`;无字形可画时高度为 0。
pub(crate) fn tag_size(text: &str) -> (i32, i32) {
    let count = text.chars().filter(|ch| glyph(*ch).is_some()).count() as i32;
    if count == 0 {
        return (0, 0);
    }
    (
        count * GLYPH_WIDTH + (count - 1) * GLYPH_GAP + 2 * TAG_PADDING,
        GLYPH_HEIGHT + 2 * TAG_PADDING,
    )
}

/// 画文本标签:白底黑字,未定义字形跳过;越界部分按缓冲区裁剪。
pub fn draw_tag(buffer: &mut PixelBuffer, x: i32, y: i32, text: &str) {
    let (width, height) = tag_size(text);
    if width == 0 {
        return;
    }
    fill_rect(buffer, x, y, width, height, TAG_BG_RGBA);
    let mut cursor = x + TAG_PADDING;
    for ch in text.chars() {
        let Some(rows) = glyph(ch) else {
            continue;
        };
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..GLYPH_WIDTH {
                if bits & (1 << (GLYPH_WIDTH - 1 - col)) != 0 {
                    put(
                        buffer,
                        cursor + col,
                        y + TAG_PADDING + row as i32,
                        TAG_FG_RGBA,
                    );
                }
            }
        }
        cursor += GLYPH_WIDTH + GLYPH_GAP;
    }
}

/// 采样可信的最小底色覆盖率:矩形内「不透明且不等于文字颜色」的像素占比低于它时,
/// 视为几乎没有底色(文字悬空,或字形占满了矩形),返回 `None` 交调用方回退。
pub(crate) const MIN_BACKGROUND_COVER: f32 = 0.25;

/// 用整数 Bresenham 算法画 1px 线段(覆盖全象限,越界像素自动裁剪)。
fn draw_line(buffer: &mut PixelBuffer, mut x0: i32, mut y0: i32, x1: i32, y1: i32, rgba: [u8; 4]) {
    let dx = i64::from(x1).saturating_sub(i64::from(x0)).abs();
    let dy = -i64::from(y1).saturating_sub(i64::from(y0)).abs();
    let sx: i32 = if x0 < x1 { 1 } else { -1 };
    let sy: i32 = if y0 < y1 { 1 } else { -1 };
    let mut err = dx.saturating_add(dy);
    loop {
        put(buffer, x0, y0, rgba);
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = err.saturating_mul(2);
        if e2 >= dy && x0 != x1 {
            err = err.saturating_add(dy);
            x0 += sx;
        }
        if e2 <= dx && y0 != y1 {
            err = err.saturating_add(dx);
            y0 += sy;
        }
    }
}

/// 两个矩形之间是否小于最小安全间距(`MIN_TARGET_GAP_PX`)。
fn gap_below_min(a: [i32; 4], b: [i32; 4], min_gap: i64) -> bool {
    let [ax, ay, aw, ah] = a;
    let [bx, by, bw, bh] = b;
    let dx = i64::from(bx)
        .saturating_sub(i64::from(ax).saturating_add(i64::from(aw)))
        .max(i64::from(ax).saturating_sub(i64::from(bx).saturating_add(i64::from(bw))))
        .max(0);
    let dy = i64::from(by)
        .saturating_sub(i64::from(ay).saturating_add(i64::from(ah)))
        .max(i64::from(ay).saturating_sub(i64::from(by).saturating_add(i64::from(bh))))
        .max(0);
    dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy)) < min_gap.saturating_mul(min_gap)
}

/// 返回距离像素 `(px, py)` 最近的中心索引(倍增坐标避免半像素截断;等距取较小索引)。
fn nearest_center(centers_2x: &[(i64, i64)], px: i32, py: i32) -> usize {
    let px2 = i64::from(px).saturating_mul(2);
    let py2 = i64::from(py).saturating_mul(2);
    let mut best_idx = 0usize;
    let mut best_dist = i64::MAX;
    for (idx, &(cx2, cy2)) in centers_2x.iter().enumerate() {
        let dx = px2.saturating_sub(cx2);
        let dy = py2.saturating_sub(cy2);
        let dist = dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy));
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx;
        }
    }
    best_idx
}

/// 绘制交互目标的 Voronoi 命中分区边界(只写回读像素副本,不改场景状态)。
///
/// 仅扫描所有有效矩形包围盒外扩 12px(并按缓冲区裁剪)的区域;
/// 相邻分区对应矩形间距 `< MIN_TARGET_GAP_PX` 时以警告橙色描边,否则用青绿色。
pub fn paint_voronoi_overlay(buffer: &mut PixelBuffer, hit_rects: &[[i32; 4]], origin: (i32, i32)) {
    let local: Vec<[i32; 4]> = hit_rects
        .iter()
        .filter(|[_, _, w, h]| *w > 0 && *h > 0)
        .map(|[x, y, w, h]| [x - origin.0, y - origin.1, *w, *h])
        .collect();
    if local.len() < 2 {
        return;
    }
    let buf_w = i32::try_from(buffer.width).unwrap_or(i32::MAX);
    let buf_h = i32::try_from(buffer.height).unwrap_or(i32::MAX);
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for &[x, y, w, h] in &local {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x.saturating_add(w));
        max_y = max_y.max(y.saturating_add(h));
    }
    let left = min_x.saturating_sub(VORONOI_MARGIN_PX).clamp(0, buf_w);
    let top = min_y.saturating_sub(VORONOI_MARGIN_PX).clamp(0, buf_h);
    let right = max_x.saturating_add(VORONOI_MARGIN_PX).clamp(0, buf_w);
    let bottom = max_y.saturating_add(VORONOI_MARGIN_PX).clamp(0, buf_h);
    if left >= right || top >= bottom {
        return;
    }
    let centers_2x: Vec<(i64, i64)> = local
        .iter()
        .map(|&[x, y, w, h]| {
            (
                i64::from(x).saturating_mul(2).saturating_add(i64::from(w)),
                i64::from(y).saturating_mul(2).saturating_add(i64::from(h)),
            )
        })
        .collect();
    let min_gap = i64::from(crate::audit::MIN_TARGET_GAP_PX as i32);
    let row_len = (right - left) as usize;
    let mut curr_row: Vec<usize> = (left..right)
        .map(|x| nearest_center(&centers_2x, x, top))
        .collect();
    let mut next_row: Vec<usize> = Vec::with_capacity(row_len);

    for y in top..bottom {
        let has_below = y + 1 < bottom;
        if has_below {
            next_row.clear();
            next_row.extend((left..right).map(|x| nearest_center(&centers_2x, x, y + 1)));
        }
        for i in 0..row_len {
            let idx = curr_row[i];
            let mut color: Option<[u8; 4]> = None;
            if i + 1 < row_len && curr_row[i + 1] != idx {
                let other = curr_row[i + 1];
                let edge = if gap_below_min(local[idx], local[other], min_gap) {
                    APCA_LARGE_ONLY_RGBA
                } else {
                    VORONOI_OK_RGBA
                };
                color = Some(edge);
            }
            if has_below && next_row[i] != idx && color != Some(APCA_LARGE_ONLY_RGBA) {
                let other = next_row[i];
                let edge = if gap_below_min(local[idx], local[other], min_gap) {
                    APCA_LARGE_ONLY_RGBA
                } else {
                    VORONOI_OK_RGBA
                };
                color = Some(edge);
            }
            if let Some(rgba) = color {
                put(buffer, left + i as i32, y, rgba);
            }
        }
        if has_below {
            std::mem::swap(&mut curr_row, &mut next_row);
        }
    }
}

/// 绘制键盘焦点遍历顺序(只写回读像素副本,不改场景状态)。
///
/// 在相邻焦点目标中心之间画 1px Bresenham 线段,并在每个目标左上角绘制 `1..N` 序号徽标。
pub fn paint_focus_order_overlay(
    buffer: &mut PixelBuffer,
    ordered_rects: &[[i32; 4]],
    origin: (i32, i32),
) {
    let local: Vec<[i32; 4]> = ordered_rects
        .iter()
        .filter(|[_, _, w, h]| *w > 0 && *h > 0)
        .map(|[x, y, w, h]| [x - origin.0, y - origin.1, *w, *h])
        .collect();
    for pair in local.windows(2) {
        let [ax, ay, aw, ah] = pair[0];
        let [bx, by, bw, bh] = pair[1];
        draw_line(
            buffer,
            ax.saturating_add(aw / 2),
            ay.saturating_add(ah / 2),
            bx.saturating_add(bw / 2),
            by.saturating_add(bh / 2),
            FOCUS_ORDER_LINE_RGBA,
        );
    }
    for (index, &[x, y, _, _]) in local.iter().enumerate() {
        draw_tag(buffer, x, y, &(index + 1).to_string());
    }
}

/// 绘制 `@eN` 语义锚点标签与边框(只写回读像素副本,不改场景状态)。
///
/// 第三元组 `missing_name` 为 `true` 时使用品红(`APCA_FAIL_RGBA`)警示描边,否则用青色。
pub fn paint_ax_tags_overlay(
    buffer: &mut PixelBuffer,
    tags: &[(String, [i32; 4], bool)],
    origin: (i32, i32),
) {
    for (label, [x, y, w, h], missing_name) in tags {
        let lx = x - origin.0;
        let ly = y - origin.1;
        let border = if *missing_name {
            APCA_FAIL_RGBA
        } else {
            AX_TAG_BORDER_RGBA
        };
        stroke_rect(buffer, lx, ly, *w, *h, border);
        // 内缩 1px 放置徽标,避免遮盖左上角描边像素。
        draw_tag(buffer, lx + 1, ly + 1, label);
    }
}

/// 采样矩形内合成后的真实像素,返回出现最多的不透明底色。
///
/// 规范锚点:治理规范 EI-02「采样背景高频底图合成后的真实像素」。只统计
/// alpha == 255 且 RGB 不等于 `text_rgb` 的像素——文字内部像素不是底色。
/// `rect` 先按缓冲区夹取;夹取后无面积,或这类像素占夹取后面积不足
/// `MIN_BACKGROUND_COVER` 时返回 `None`。并列时取 RGBA 字节序最小者。
pub(crate) fn sampled_background(
    buffer: &PixelBuffer,
    rect: [i32; 4],
    text_rgb: [u8; 3],
) -> Option<[u8; 4]> {
    let width = i32::try_from(buffer.width).unwrap_or(i32::MAX);
    let height = i32::try_from(buffer.height).unwrap_or(i32::MAX);
    let [x, y, w, h] = rect;
    let left = x.max(0);
    let top = y.max(0);
    let right = x.saturating_add(w).min(width);
    let bottom = y.saturating_add(h).min(height);
    let area = u64::try_from(right - left).ok()? * u64::try_from(bottom - top).ok()?;
    if area == 0 {
        return None;
    }
    let mut counts: BTreeMap<[u8; 4], u32> = BTreeMap::new();
    for row in top..bottom {
        for column in left..right {
            let index = (row as usize * buffer.width as usize + column as usize) * 4;
            let Some(pixel) = buffer.rgba.get(index..index + 4) else {
                continue;
            };
            let rgba = [pixel[0], pixel[1], pixel[2], pixel[3]];
            if rgba[3] != 255 || [rgba[0], rgba[1], rgba[2]] == text_rgb {
                continue;
            }
            let count = counts.entry(rgba).or_insert(0);
            *count += 1;
        }
    }
    // BTreeMap 按键升序遍历,只在计数严格更大时替换:并列时留下字节序最小的颜色。
    let mut best: Option<([u8; 4], u32)> = None;
    for (rgba, count) in &counts {
        if best.is_none_or(|(_, best_count)| *count > best_count) {
            best = Some((*rgba, *count));
        }
    }
    let (rgba, count) = best?;
    let cover = count as f32 / area as f32;
    (cover >= MIN_BACKGROUND_COVER).then_some(rgba)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn blank(width: u32, height: u32) -> PixelBuffer {
        PixelBuffer {
            width,
            height,
            rgba: vec![9; (width * height * 4) as usize],
        }
    }

    fn px(buffer: &PixelBuffer, x: i32, y: i32) -> [u8; 4] {
        let index = (y as usize * buffer.width as usize + x as usize) * 4;
        buffer.rgba[index..index + 4].try_into().unwrap()
    }

    #[test]
    fn stroke_rect_paints_edges_only() {
        let mut buffer = blank(6, 5);
        stroke_rect(&mut buffer, 1, 1, 3, 3, [1, 2, 3, 4]);
        // 四角与四条边落色。
        for (x, y) in [(1, 1), (3, 1), (1, 3), (3, 3), (2, 1), (1, 2)] {
            assert_eq!(px(&buffer, x, y), [1, 2, 3, 4], "edge ({x},{y})");
        }
        // 内部与外部像素不变。
        assert_eq!(px(&buffer, 2, 2), [9, 9, 9, 9]);
        assert_eq!(px(&buffer, 0, 0), [9, 9, 9, 9]);
        assert_eq!(px(&buffer, 4, 4), [9, 9, 9, 9]);
    }

    #[test]
    fn stroke_rect_clips_to_buffer() {
        let mut buffer = blank(4, 4);
        // 左上角溢出:右边(x=1)与下边(y=1)各 2px 落在缓冲区内,左上角不落色。
        stroke_rect(&mut buffer, -1, -1, 3, 3, [1, 1, 1, 1]);
        assert_eq!(px(&buffer, 1, 0), [1, 1, 1, 1]);
        assert_eq!(px(&buffer, 0, 1), [1, 1, 1, 1]);
        assert_eq!(px(&buffer, 1, 1), [1, 1, 1, 1]);
        assert_eq!(px(&buffer, 0, 0), [9, 9, 9, 9]);
        // 整体在缓冲区外:不 panic、不写入。
        stroke_rect(&mut buffer, 10, 10, 5, 5, [1, 1, 1, 1]);
        // 非正尺寸:不画。
        stroke_rect(&mut buffer, 0, 0, 0, 4, [7, 7, 7, 7]);
        assert_eq!(px(&buffer, 2, 2), [9, 9, 9, 9]);
    }

    #[test]
    fn fill_rect_matches_size() {
        let mut buffer = blank(5, 5);
        fill_rect(&mut buffer, 1, 1, 2, 3, [8, 0, 0, 255]);
        let painted = (0..25).filter(|i| buffer.rgba[*i * 4] == 8).count();
        assert_eq!(painted, 6);
        assert_eq!(px(&buffer, 1, 1), [8, 0, 0, 255]);
        assert_eq!(px(&buffer, 2, 3), [8, 0, 0, 255]);
        assert_eq!(px(&buffer, 3, 3), [9, 9, 9, 9]);
    }

    #[test]
    fn draw_tag_paints_digit_pattern() {
        assert_eq!(tag_size("7"), (5, 7));
        assert_eq!(tag_size("-63"), (13, 7));
        // 未定义字形的字符既不占位也不落色。
        assert_eq!(tag_size("?!"), (0, 0));
        let mut buffer = blank(8, 8);
        draw_tag(&mut buffer, 0, 0, "7?");
        // 标签底为白。
        assert_eq!(px(&buffer, 0, 0), [255, 255, 255, 255]);
        assert_eq!(px(&buffer, 4, 6), [255, 255, 255, 255]);
        // 字形「7」第一行 111,第二行 001(高位在左)。
        assert_eq!(px(&buffer, 1, 1), [0, 0, 0, 255]);
        assert_eq!(px(&buffer, 3, 1), [0, 0, 0, 255]);
        assert_eq!(px(&buffer, 1, 2), [255, 255, 255, 255]);
        assert_eq!(px(&buffer, 3, 2), [0, 0, 0, 255]);
        // 标签之外不变。
        assert_eq!(px(&buffer, 5, 0), [9, 9, 9, 9]);
        assert_eq!(px(&buffer, 0, 7), [9, 9, 9, 9]);
    }
    #[test]
    fn sampled_background_returns_dominant_opaque_color() {
        let white = [255, 255, 255, 255];
        let mut buffer = blank(4, 2);
        fill_rect(&mut buffer, 0, 0, 4, 2, white);
        put(&mut buffer, 0, 0, [0, 0, 0, 255]);
        put(&mut buffer, 3, 1, [255, 255, 255, 128]);

        assert_eq!(
            sampled_background(&buffer, [0, 0, 4, 2], [0, 0, 0]),
            Some(white)
        );
    }
    #[test]
    fn sampled_background_takes_smallest_rgba_on_tie() {
        let mut buffer = blank(2, 1);
        put(&mut buffer, 0, 0, [200, 0, 0, 255]);
        put(&mut buffer, 1, 0, [100, 0, 0, 255]);

        assert_eq!(
            sampled_background(&buffer, [0, 0, 2, 1], [0, 0, 0]),
            Some([100, 0, 0, 255])
        );
    }
    #[test]
    fn sampled_background_requires_minimum_cover() {
        let white = [255, 255, 255, 255];
        let mut buffer = blank(10, 10);
        for index in 0..20 {
            put(&mut buffer, index % 10, index / 10, white);
        }
        assert_eq!(sampled_background(&buffer, [0, 0, 10, 10], [0, 0, 0]), None);

        for index in 20..26 {
            put(&mut buffer, index % 10, index / 10, white);
        }
        assert_eq!(
            sampled_background(&buffer, [0, 0, 10, 10], [0, 0, 0]),
            Some(white)
        );
    }
    #[test]
    fn sampled_background_ignores_text_colored_pixels() {
        let text_rgb = [10, 20, 30];
        let mut buffer = blank(6, 6);
        fill_rect(
            &mut buffer,
            0,
            0,
            6,
            6,
            [text_rgb[0], text_rgb[1], text_rgb[2], 255],
        );

        assert_eq!(sampled_background(&buffer, [0, 0, 6, 6], text_rgb), None);
    }
    #[test]
    fn sampled_background_clips_rect_to_buffer() {
        let white = [255, 255, 255, 255];
        let mut buffer = blank(4, 4);
        fill_rect(&mut buffer, 0, 0, 4, 4, white);

        assert_eq!(
            sampled_background(&buffer, [-2, -2, 4, 4], [0, 0, 0]),
            Some(white)
        );
        assert_eq!(sampled_background(&buffer, [10, 10, 4, 4], [0, 0, 0]), None);
    }

    #[test]
    fn draw_tag_renders_at_e_prefix_and_uppercase_glyphs() {
        assert!(tag_size("@e12").0 > 0);
        assert!(tag_size("@e12").1 > 0);
        assert_eq!(tag_size("@e12"), tag_size("@e12"));
        assert_eq!(tag_size("az"), tag_size("AZ"));
        let mut buffer = blank(32, 16);
        draw_tag(&mut buffer, 2, 2, "@e12");
        let (w, h) = tag_size("@e12");
        let mut fg_pixels = 0usize;
        let mut bg_pixels = 0usize;
        for y in 2..(2 + h) {
            for x in 2..(2 + w) {
                let c = px(&buffer, x, y);
                if c == TAG_FG_RGBA {
                    fg_pixels += 1;
                } else if c == TAG_BG_RGBA {
                    bg_pixels += 1;
                }
            }
        }
        assert!(fg_pixels > 0, "tag should draw foreground glyph pixels");
        assert!(bg_pixels > 0, "tag should draw background pixels");
        // Lowercase letters fall back to uppercase glyphs.
        let mut lower = blank(24, 12);
        let mut upper = blank(24, 12);
        draw_tag(&mut lower, 1, 1, "abc");
        draw_tag(&mut upper, 1, 1, "ABC");
        assert_eq!(lower.rgba, upper.rgba);
    }

    #[test]
    fn voronoi_overlay_draws_boundaries_and_focus_order_draws_numbered_tags() {
        let mut buffer = blank(64, 48);
        let rects = [[10, 10, 20, 20], [34, 10, 20, 20]];
        paint_voronoi_overlay(&mut buffer, &rects, (0, 0));
        // Midpoint x=32 between centers x=20 and x=44 must show a warning boundary (gap = 4 < 8).
        let boundary_px = px(&buffer, 32, 20);
        assert_ne!(boundary_px, [9, 9, 9, 9], "expected boundary at x=32");
        assert_eq!(
            boundary_px, APCA_LARGE_ONLY_RGBA,
            "gap 4 < 8 should use warning color"
        );
        paint_focus_order_overlay(&mut buffer, &rects, (0, 0));
        // Numbered badge background at each rect top-left corner and line between centers.
        assert_eq!(px(&buffer, 10, 10), TAG_BG_RGBA);
        assert_eq!(px(&buffer, 34, 10), TAG_BG_RGBA);
        // Line connects (20, 20) to (44, 20); check a midpoint pixel on y=20.
        assert_eq!(px(&buffer, 26, 20), FOCUS_ORDER_LINE_RGBA);
    }

    #[test]
    fn ax_tags_overlay_highlights_missing_name_in_magenta() {
        let mut buffer = blank(40, 40);
        let tags = vec![("@e1".to_string(), [4, 4, 24, 24], true)];
        paint_ax_tags_overlay(&mut buffer, &tags, (0, 0));
        // Missing name must stroke border in magenta (`APCA_FAIL_RGBA`).
        assert_eq!(px(&buffer, 4, 4), APCA_FAIL_RGBA);
        assert_eq!(px(&buffer, 27, 4), APCA_FAIL_RGBA);
        assert_eq!(px(&buffer, 27, 27), APCA_FAIL_RGBA);
        // Badge sits inside top-left corner without erasing the border.
        assert_eq!(px(&buffer, 5, 5), TAG_BG_RGBA);
    }
}
