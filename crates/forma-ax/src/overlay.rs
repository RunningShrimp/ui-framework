//! 诊断叠加层的像素标注原语(`capture_frame` 的 `overlay`,AX-M14)。
//!
//! 规范锚点:治理规范 §2.3 `capture_frame` 行与 L587(叠加红色 HitRect /
//! APCA 数值热区)。标注只画在工具面回读出的像素副本上:不进场景帧、
//! 不参与脏矩形与黄金图,因此不依赖渲染层,也不需要字体光栅。

use std::collections::BTreeMap;

use forma_kernel::PixelBuffer;

/// 命中盒描边色(规范 L587:红色 HitRect)。
pub(crate) const HIT_RECT_RGBA: [u8; 4] = [255, 0, 0, 255];
/// APCA 失败档描边色。
pub(crate) const APCA_FAIL_RGBA: [u8; 4] = [255, 0, 255, 255];
/// APCA「仅大字达标」档描边色。
pub(crate) const APCA_LARGE_ONLY_RGBA: [u8; 4] = [255, 165, 0, 255];
/// APCA 达标档描边色。
pub(crate) const APCA_PASS_RGBA: [u8; 4] = [0, 150, 0, 255];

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
pub(crate) fn stroke_rect(buffer: &mut PixelBuffer, x: i32, y: i32, w: i32, h: i32, rgba: [u8; 4]) {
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

/// 3×5 点阵字形(每行 3 位,高位在左);只覆盖数字与负号。
fn glyph(ch: char) -> Option<[u8; 5]> {
    let rows = match ch {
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

/// 画数值标签:白底黑字,非数字字符跳过;越界部分按缓冲区裁剪。
pub(crate) fn draw_tag(buffer: &mut PixelBuffer, x: i32, y: i32, text: &str) {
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
        // 非数字字符既不占位也不落色。
        assert_eq!(tag_size("ab"), (0, 0));
        let mut buffer = blank(8, 8);
        draw_tag(&mut buffer, 0, 0, "7x");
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
}
