//! Compact `no_std` 5x7 ASCII bitmap font (95 glyphs x 5 bytes = 475 bytes ROM).

use alloc::vec::Vec;

use forma_kernel::{Rect, SceneItem};

/// Width of one unscaled glyph cell in pixels.
pub const GLYPH_WIDTH: u8 = 5;
/// Height of one unscaled glyph cell in pixels.
pub const GLYPH_HEIGHT: u8 = 7;

/// Column-major 5x7 bitmap glyphs for printable ASCII `0x20..=0x7E`.
///
/// Each byte encodes a vertical column (LSB = top row, bit 6 = bottom row).
pub const FONT_5X7: [[u8; 5]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x00, 0x00, 0x5F, 0x00, 0x00], // '!'
    [0x00, 0x07, 0x00, 0x07, 0x00], // '"'
    [0x14, 0x7F, 0x14, 0x7F, 0x14], // '#'
    [0x24, 0x2A, 0x7F, 0x2A, 0x12], // '$'
    [0x23, 0x13, 0x08, 0x64, 0x62], // '%'
    [0x36, 0x49, 0x55, 0x22, 0x50], // '&'
    [0x00, 0x05, 0x03, 0x00, 0x00], // '\''
    [0x00, 0x1C, 0x22, 0x41, 0x00], // '('
    [0x00, 0x41, 0x22, 0x1C, 0x00], // ')'
    [0x14, 0x08, 0x3E, 0x08, 0x14], // '*'
    [0x08, 0x08, 0x3E, 0x08, 0x08], // '+'
    [0x00, 0x50, 0x30, 0x00, 0x00], // ','
    [0x08, 0x08, 0x08, 0x08, 0x08], // '-'
    [0x00, 0x60, 0x60, 0x00, 0x00], // '.'
    [0x20, 0x10, 0x08, 0x04, 0x02], // '/'
    [0x3E, 0x51, 0x49, 0x45, 0x3E], // '0'
    [0x00, 0x42, 0x7F, 0x40, 0x00], // '1'
    [0x42, 0x61, 0x51, 0x49, 0x46], // '2'
    [0x21, 0x41, 0x45, 0x4B, 0x31], // '3'
    [0x18, 0x14, 0x12, 0x7F, 0x10], // '4'
    [0x27, 0x45, 0x45, 0x45, 0x39], // '5'
    [0x3C, 0x4A, 0x49, 0x49, 0x30], // '6'
    [0x01, 0x71, 0x09, 0x05, 0x03], // '7'
    [0x36, 0x49, 0x49, 0x49, 0x36], // '8'
    [0x06, 0x49, 0x49, 0x29, 0x1E], // '9'
    [0x00, 0x36, 0x36, 0x00, 0x00], // ':'
    [0x00, 0x56, 0x36, 0x00, 0x00], // ';'
    [0x08, 0x14, 0x22, 0x41, 0x00], // '<'
    [0x14, 0x14, 0x14, 0x14, 0x14], // '='
    [0x00, 0x41, 0x22, 0x14, 0x08], // '>'
    [0x02, 0x01, 0x51, 0x09, 0x06], // '?'
    [0x32, 0x49, 0x79, 0x41, 0x3E], // '@'
    [0x7E, 0x11, 0x11, 0x11, 0x7E], // 'A'
    [0x7F, 0x49, 0x49, 0x49, 0x36], // 'B'
    [0x3E, 0x41, 0x41, 0x41, 0x22], // 'C'
    [0x7F, 0x41, 0x41, 0x22, 0x1C], // 'D'
    [0x7F, 0x49, 0x49, 0x49, 0x41], // 'E'
    [0x7F, 0x09, 0x09, 0x09, 0x01], // 'F'
    [0x3E, 0x41, 0x49, 0x49, 0x7A], // 'G'
    [0x7F, 0x08, 0x08, 0x08, 0x7F], // 'H'
    [0x00, 0x41, 0x7F, 0x41, 0x00], // 'I'
    [0x20, 0x40, 0x41, 0x3F, 0x01], // 'J'
    [0x7F, 0x08, 0x14, 0x22, 0x41], // 'K'
    [0x7F, 0x40, 0x40, 0x40, 0x40], // 'L'
    [0x7F, 0x02, 0x0C, 0x02, 0x7F], // 'M'
    [0x7F, 0x04, 0x08, 0x10, 0x7F], // 'N'
    [0x3E, 0x41, 0x41, 0x41, 0x3E], // 'O'
    [0x7F, 0x09, 0x09, 0x09, 0x06], // 'P'
    [0x3E, 0x41, 0x51, 0x21, 0x5E], // 'Q'
    [0x7F, 0x09, 0x19, 0x29, 0x46], // 'R'
    [0x46, 0x49, 0x49, 0x49, 0x31], // 'S'
    [0x01, 0x01, 0x7F, 0x01, 0x01], // 'T'
    [0x3F, 0x40, 0x40, 0x40, 0x3F], // 'U'
    [0x1F, 0x20, 0x40, 0x20, 0x1F], // 'V'
    [0x3F, 0x40, 0x38, 0x40, 0x3F], // 'W'
    [0x63, 0x14, 0x08, 0x14, 0x63], // 'X'
    [0x07, 0x08, 0x70, 0x08, 0x07], // 'Y'
    [0x61, 0x51, 0x49, 0x45, 0x43], // 'Z'
    [0x00, 0x7F, 0x41, 0x41, 0x00], // '['
    [0x02, 0x04, 0x08, 0x10, 0x20], // '\\'
    [0x00, 0x41, 0x41, 0x7F, 0x00], // ']'
    [0x04, 0x02, 0x01, 0x02, 0x04], // '^'
    [0x40, 0x40, 0x40, 0x40, 0x40], // '_'
    [0x00, 0x01, 0x02, 0x04, 0x00], // '`'
    [0x20, 0x54, 0x54, 0x54, 0x78], // 'a'
    [0x7F, 0x48, 0x44, 0x44, 0x38], // 'b'
    [0x38, 0x44, 0x44, 0x44, 0x20], // 'c'
    [0x38, 0x44, 0x44, 0x48, 0x7F], // 'd'
    [0x38, 0x54, 0x54, 0x54, 0x18], // 'e'
    [0x08, 0x7E, 0x09, 0x01, 0x02], // 'f'
    [0x0C, 0x52, 0x52, 0x52, 0x3E], // 'g'
    [0x7F, 0x08, 0x04, 0x04, 0x78], // 'h'
    [0x00, 0x44, 0x7D, 0x40, 0x00], // 'i'
    [0x20, 0x40, 0x44, 0x3D, 0x00], // 'j'
    [0x7F, 0x10, 0x28, 0x44, 0x00], // 'k'
    [0x00, 0x41, 0x7F, 0x40, 0x00], // 'l'
    [0x7C, 0x04, 0x18, 0x04, 0x78], // 'm'
    [0x7C, 0x08, 0x04, 0x04, 0x78], // 'n'
    [0x38, 0x44, 0x44, 0x44, 0x38], // 'o'
    [0x7C, 0x14, 0x14, 0x14, 0x08], // 'p'
    [0x08, 0x14, 0x14, 0x18, 0x7C], // 'q'
    [0x7C, 0x08, 0x04, 0x04, 0x08], // 'r'
    [0x48, 0x54, 0x54, 0x54, 0x20], // 's'
    [0x04, 0x3F, 0x44, 0x40, 0x20], // 't'
    [0x3C, 0x40, 0x40, 0x20, 0x7C], // 'u'
    [0x1C, 0x20, 0x40, 0x20, 0x1C], // 'v'
    [0x3C, 0x40, 0x30, 0x40, 0x3C], // 'w'
    [0x44, 0x28, 0x10, 0x28, 0x44], // 'x'
    [0x0C, 0x50, 0x50, 0x50, 0x3C], // 'y'
    [0x44, 0x64, 0x54, 0x4C, 0x44], // 'z'
    [0x00, 0x08, 0x36, 0x41, 0x00], // '{'
    [0x00, 0x00, 0x7F, 0x00, 0x00], // '|'
    [0x00, 0x41, 0x36, 0x08, 0x00], // '}'
    [0x08, 0x04, 0x08, 0x10, 0x08], // '~'
];

/// Styling parameters for [`measure_bitmap_text`] and [`push_bitmap_text`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct BitmapTextStyle {
    /// Integer pixel scale factor (minimum clamped to `1`).
    pub scale: u8,
    /// Non-premultiplied RGBA8 glyph ink color.
    pub color: [u8; 4],
    /// Extra horizontal spacing between glyphs in unscaled pixels.
    pub letter_spacing: u8,
}

impl Default for BitmapTextStyle {
    fn default() -> Self {
        Self {
            scale: 1,
            color: [255, 255, 255, 255],
            letter_spacing: 1,
        }
    }
}

/// Returns the 5-column bitmap for an ASCII character (`0x20..=0x7E`), or blank.
#[must_use]
#[inline]
pub fn glyph_columns(ch: char) -> [u8; 5] {
    if (' '..='~').contains(&ch) {
        FONT_5X7[(ch as u8 - 0x20) as usize]
    } else {
        [0; 5]
    }
}

/// Measures `(width, height)` of bitmap text in device pixels (supports `\n`).
#[must_use]
pub fn measure_bitmap_text(text: &str, style: BitmapTextStyle) -> (f32, f32) {
    if text.is_empty() {
        return (0.0, 0.0);
    }
    let scale = f32::from(style.scale.max(1));
    let glyph_w = f32::from(GLYPH_WIDTH) * scale;
    let gap_w = f32::from(style.letter_spacing) * scale;
    let line_h = f32::from(GLYPH_HEIGHT) * scale;
    let line_gap = 2.0 * scale;

    let mut max_w = 0.0_f32;
    let mut lines = 0u32;
    for line in text.split('\n') {
        lines += 1;
        let count = line.chars().count();
        if count > 0 {
            let w = count as f32 * glyph_w + (count - 1) as f32 * gap_w;
            if w > max_w {
                max_w = w;
            }
        }
    }
    let total_h = lines as f32 * line_h + lines.saturating_sub(1) as f32 * line_gap;
    (max_w, total_h)
}

/// Emits coalesced horizontal `SceneItem::Rect` spans for `text` at `(x, y)`.
///
/// Coalescing adjacent "on" pixels in each glyph row minimizes scene items and
/// works identically on both [`super::StripRenderer`] and `CpuBackend`.
pub fn push_bitmap_text(
    items: &mut Vec<SceneItem>,
    x: f32,
    y: f32,
    text: &str,
    style: BitmapTextStyle,
) {
    if text.is_empty() || style.color[3] == 0 {
        return;
    }
    let scale = f32::from(style.scale.max(1));
    let advance = f32::from(GLYPH_WIDTH.saturating_add(style.letter_spacing)) * scale;
    let line_step = f32::from(GLYPH_HEIGHT + 2) * scale;

    let mut cursor_y = y;
    for line in text.split('\n') {
        let mut cursor_x = x;
        for ch in line.chars() {
            let cols = glyph_columns(ch);
            for row in 0..u8::from(GLYPH_HEIGHT > 0) * GLYPH_HEIGHT {
                let mask = 1u8 << row;
                let mut col = 0usize;
                while col < usize::from(GLYPH_WIDTH) {
                    if (cols[col] & mask) != 0 {
                        let start = col;
                        col += 1;
                        while col < usize::from(GLYPH_WIDTH) && (cols[col] & mask) != 0 {
                            col += 1;
                        }
                        let span = (col - start) as f32;
                        items.push(SceneItem::Rect {
                            rect: Rect {
                                x: cursor_x + start as f32 * scale,
                                y: cursor_y + f32::from(row) * scale,
                                width: span * scale,
                                height: scale,
                            },
                            rgba: style.color,
                            clip: None,
                        });
                    } else {
                        col += 1;
                    }
                }
            }
            cursor_x += advance;
        }
        cursor_y += line_step;
    }
}

/// Row-major baked monochrome bitmap glyph view (`MSB` = leftmost pixel per byte).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct BitmapGlyph<'a> {
    /// Glyph bitmap width in pixels (`<= 8` for 1-byte-per-row tables).
    pub width: u8,
    /// Glyph bitmap height in pixels.
    pub height: u8,
    /// Horizontal cursor advance in pixels.
    pub advance: u8,
    /// Row-major packed bitmap bytes (one byte per row, bit 7 = leftmost pixel).
    pub rows: &'a [u8],
}

/// Zero-dependency pluggable baked bitmap font table (`no_std` safe).
pub trait BitmapFont {
    /// Nominal cell width in pixels.
    fn cell_width(&self) -> u8;
    /// Nominal cell height in pixels.
    fn cell_height(&self) -> u8;
    /// Returns the baked row-major bitmap for `ch`, if present.
    fn glyph_bitmap(&self, ch: char) -> Option<BitmapGlyph<'_>>;
}

const fn transpose_glyph_5x7(cols: [u8; 5]) -> [u8; 7] {
    let mut rows = [0u8; 7];
    let mut r = 0;
    while r < 7 {
        let mut bits = 0u8;
        let mut c = 0;
        while c < 5 {
            if (cols[c] & (1u8 << r)) != 0 {
                bits |= 1u8 << (7 - c);
            }
            c += 1;
        }
        rows[r] = bits;
        r += 1;
    }
    rows
}

const fn build_font_5x7_rows() -> [[u8; 7]; 95] {
    let mut out = [[0u8; 7]; 95];
    let mut i = 0;
    while i < 95 {
        out[i] = transpose_glyph_5x7(FONT_5X7[i]);
        i += 1;
    }
    out
}

/// Row-major transposed table derived at compile time from [`FONT_5X7`].
const FONT_5X7_ROWS: [[u8; 7]; 95] = build_font_5x7_rows();

/// Built-in zero-allocation 5x7 ASCII font implementing [`BitmapFont`].
#[derive(Copy, Clone, Debug, Default)]
pub struct BuiltinFont5x7;

impl BitmapFont for BuiltinFont5x7 {
    fn cell_width(&self) -> u8 {
        GLYPH_WIDTH
    }

    fn cell_height(&self) -> u8 {
        GLYPH_HEIGHT
    }

    fn glyph_bitmap(&self, ch: char) -> Option<BitmapGlyph<'_>> {
        let code = ch as u32;
        if !(0x20..=0x7E).contains(&code) {
            return None;
        }
        let idx = (code - 0x20) as usize;
        Some(BitmapGlyph {
            width: GLYPH_WIDTH,
            height: GLYPH_HEIGHT,
            advance: GLYPH_WIDTH + 1,
            rows: &FONT_5X7_ROWS[idx],
        })
    }
}

/// Measures pixel dimensions of `text` using any [`BitmapFont`].
#[must_use]
pub fn measure_with_font(font: &impl BitmapFont, text: &str, scale: u8) -> (u16, u16) {
    if text.is_empty() {
        return (0, 0);
    }
    let scale = u16::from(scale.max(1));
    let cell_h = u16::from(font.cell_height());
    let line_step = cell_h.saturating_add(2);
    let fallback_adv = u16::from(font.cell_width().saturating_add(1));

    let mut max_w = 0u16;
    let mut lines = 0u16;
    for line in text.split('\n') {
        lines = lines.saturating_add(1);
        let mut line_w = 0u16;
        for ch in line.chars() {
            let adv = font
                .glyph_bitmap(ch)
                .map_or(fallback_adv, |g| u16::from(g.advance));
            line_w = line_w.saturating_add(adv);
        }
        max_w = max_w.max(line_w.saturating_mul(scale));
    }
    let total_h = lines
        .saturating_mul(line_step)
        .saturating_sub(2)
        .saturating_mul(scale);
    (max_w, total_h)
}

/// Emits coalesced horizontal `SceneItem::Rect` spans using any [`BitmapFont`].
pub fn push_with_font(
    items: &mut Vec<SceneItem>,
    font: &impl BitmapFont,
    x: f32,
    y: f32,
    text: &str,
    scale: u8,
    color: [u8; 4],
) {
    if text.is_empty() || color[3] == 0 {
        return;
    }
    let scale_f = f32::from(scale.max(1));
    let line_step = f32::from(font.cell_height().saturating_add(2)) * scale_f;
    let fallback_adv = f32::from(font.cell_width().saturating_add(1)) * scale_f;

    let mut cursor_y = y;
    for line in text.split('\n') {
        let mut cursor_x = x;
        for ch in line.chars() {
            if let Some(glyph) = font.glyph_bitmap(ch) {
                let width = usize::from(glyph.width.min(8));
                for (row_idx, &row_bits) in glyph.rows.iter().enumerate() {
                    if row_idx >= usize::from(glyph.height) {
                        break;
                    }
                    let mut col = 0usize;
                    while col < width {
                        if (row_bits & (1u8 << (7 - col))) != 0 {
                            let start = col;
                            col += 1;
                            while col < width && (row_bits & (1u8 << (7 - col))) != 0 {
                                col += 1;
                            }
                            items.push(SceneItem::Rect {
                                rect: Rect {
                                    x: cursor_x + start as f32 * scale_f,
                                    y: cursor_y + row_idx as f32 * scale_f,
                                    width: (col - start) as f32 * scale_f,
                                    height: scale_f,
                                },
                                rgba: color,
                                clip: None,
                            });
                        } else {
                            col += 1;
                        }
                    }
                }
                cursor_x += f32::from(glyph.advance) * scale_f;
            } else {
                cursor_x += fallback_adv;
            }
        }
        cursor_y += line_step;
    }
}
