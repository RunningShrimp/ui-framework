//! Target pixel format definitions, packing, Bayer 4x4 dithering, and decoding.

/// Target packed pixel format for embedded display panels.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum PixelFormat {
    /// 16-bit RGB565 in little-endian byte order (common SPI TFT panels).
    Rgb565Le,
    /// 16-bit RGB565 in big-endian byte order (ST7789 / ILI9341 SPI wire format).
    Rgb565Be,
    /// 1-bit monochrome (MSB-first, threshold 128; e.g. SSD1306 / e-ink).
    Mono1Bpp,
    /// 1-bit monochrome with Bayer 4x4 ordered dithering (MSB-first).
    Mono1BppDither,
    /// 4-bit grayscale (2 pixels per byte, high nibble = even x).
    Gray4,
    /// 32-bit packed non-premultiplied RGBA8888.
    Rgba8888,
}

/// 4x4 Bayer ordered dithering thresholds scaled into `0..=255`.
const BAYER_4X4: [u8; 16] = [
    8, 136, 40, 168, 200, 72, 232, 104, 56, 184, 24, 152, 248, 120, 216, 88,
];

/// Returns the horizontal pixel alignment required for partial dirty-rect flushes.
#[must_use]
pub const fn x_align(format: PixelFormat) -> u16 {
    match format {
        PixelFormat::Mono1Bpp | PixelFormat::Mono1BppDither => 8,
        PixelFormat::Gray4 => 2,
        PixelFormat::Rgb565Le | PixelFormat::Rgb565Be | PixelFormat::Rgba8888 => 1,
    }
}

/// Exact packed byte stride of a single row of `width` pixels in `format`.
#[must_use]
pub const fn bytes_per_row(width: u16, format: PixelFormat) -> usize {
    let w = width as usize;
    match format {
        PixelFormat::Mono1Bpp | PixelFormat::Mono1BppDither => w.div_ceil(8),
        PixelFormat::Gray4 => w.div_ceil(2),
        PixelFormat::Rgb565Le | PixelFormat::Rgb565Be => w * 2,
        PixelFormat::Rgba8888 => w * 4,
    }
}

/// Exact packed byte size of a strip of dimensions `width x strip_height`.
#[must_use]
pub const fn bytes_per_strip(width: u16, strip_height: u16, format: PixelFormat) -> usize {
    bytes_per_row(width, format) * (strip_height as usize)
}

/// Packs 8-bit RGB channels into 16-bit RGB565 (`RRRRRGGG GGGBBBBB`).
#[must_use]
#[inline]
pub const fn pack_rgb565(r: u8, g: u8, b: u8) -> u16 {
    (((r as u16) & 0xF8) << 8) | (((g as u16) & 0xFC) << 3) | ((b as u16) >> 3)
}

/// Unpacks a 16-bit RGB565 pixel back to 8-bit RGB with bit replication.
#[must_use]
#[inline]
pub const fn unpack_rgb565(val: u16) -> [u8; 3] {
    let r5 = ((val >> 11) & 0x1F) as u8;
    let g6 = ((val >> 5) & 0x3F) as u8;
    let b5 = (val & 0x1F) as u8;
    [
        (r5 << 3) | (r5 >> 2),
        (g6 << 2) | (g6 >> 4),
        (b5 << 3) | (b5 >> 2),
    ]
}

/// Rec.601 integer luminance approximation (`0..=255`).
#[must_use]
#[inline]
pub const fn rgba_to_luma(r: u8, g: u8, b: u8) -> u8 {
    (((r as u32) * 77 + (g as u32) * 150 + (b as u32) * 29 + 128) >> 8) as u8
}

/// Encodes pixels `x0..(x0 + width)` from a full-width RGBA8 row into `out`.
///
/// Returns the number of packed bytes written to `out`.
pub fn encode_row(
    rgba: &[u8],
    x0: u16,
    width: u16,
    y: u16,
    format: PixelFormat,
    out: &mut [u8],
) -> usize {
    let row_bytes = bytes_per_row(width, format);
    let max_out = out.len().min(row_bytes);
    let start_px = usize::from(x0);
    let count = usize::from(width);
    let available_px = rgba.len() / 4;
    let end_px = start_px.saturating_add(count).min(available_px);
    if start_px >= end_px || max_out == 0 {
        for b in &mut out[..max_out] {
            *b = 0;
        }
        return max_out;
    }
    let slice = &rgba[start_px * 4..end_px * 4];
    let dst = &mut out[..max_out];

    match format {
        PixelFormat::Rgba8888 => {
            let copy_len = slice.len().min(dst.len());
            dst[..copy_len].copy_from_slice(&slice[..copy_len]);
        }
        PixelFormat::Rgb565Le => {
            for (i, px) in slice.as_chunks::<4>().0.iter().enumerate() {
                let off = i * 2;
                if off + 1 >= dst.len() {
                    break;
                }
                let bytes = pack_rgb565(px[0], px[1], px[2]).to_le_bytes();
                dst[off] = bytes[0];
                dst[off + 1] = bytes[1];
            }
        }
        PixelFormat::Rgb565Be => {
            for (i, px) in slice.as_chunks::<4>().0.iter().enumerate() {
                let off = i * 2;
                if off + 1 >= dst.len() {
                    break;
                }
                let bytes = pack_rgb565(px[0], px[1], px[2]).to_be_bytes();
                dst[off] = bytes[0];
                dst[off + 1] = bytes[1];
            }
        }
        PixelFormat::Mono1Bpp => {
            for b in dst.iter_mut() {
                *b = 0;
            }
            for (i, px) in slice.as_chunks::<4>().0.iter().enumerate() {
                if rgba_to_luma(px[0], px[1], px[2]) >= 128 {
                    let byte_idx = i >> 3;
                    if byte_idx < dst.len() {
                        dst[byte_idx] |= 0x80 >> (i & 7);
                    }
                }
            }
        }
        PixelFormat::Mono1BppDither => {
            for b in dst.iter_mut() {
                *b = 0;
            }
            let by = (usize::from(y) & 3) * 4;
            for (i, px) in slice.as_chunks::<4>().0.iter().enumerate() {
                let threshold = BAYER_4X4[by + ((start_px + i) & 3)];
                if rgba_to_luma(px[0], px[1], px[2]) >= threshold {
                    let byte_idx = i >> 3;
                    if byte_idx < dst.len() {
                        dst[byte_idx] |= 0x80 >> (i & 7);
                    }
                }
            }
        }
        PixelFormat::Gray4 => {
            for b in dst.iter_mut() {
                *b = 0;
            }
            for (i, px) in slice.as_chunks::<4>().0.iter().enumerate() {
                let g4 = rgba_to_luma(px[0], px[1], px[2]) >> 4;
                let byte_idx = i >> 1;
                if byte_idx >= dst.len() {
                    break;
                }
                if (i & 1) == 0 {
                    dst[byte_idx] |= g4 << 4;
                } else {
                    dst[byte_idx] |= g4;
                }
            }
        }
    }
    max_out
}

/// Decodes a packed framebuffer in `format` into non-premultiplied RGBA8 bytes.
pub fn decode_to_rgba(src: &[u8], width: u16, height: u16, format: PixelFormat, out: &mut [u8]) {
    let w = usize::from(width);
    let h = usize::from(height);
    let stride = bytes_per_row(width, format);

    for y in 0..h {
        let row_src_off = y * stride;
        let Some(row_src) = src.get(row_src_off..row_src_off + stride) else {
            break;
        };
        let row_dst_off = y * w * 4;
        let Some(row_dst) = out.get_mut(row_dst_off..row_dst_off + w * 4) else {
            break;
        };
        match format {
            PixelFormat::Rgba8888 => {
                row_dst.copy_from_slice(row_src);
            }
            PixelFormat::Rgb565Le => {
                for x in 0..w {
                    let off = x * 2;
                    let val = u16::from_le_bytes([row_src[off], row_src[off + 1]]);
                    let [r, g, b] = unpack_rgb565(val);
                    let di = x * 4;
                    row_dst[di..di + 4].copy_from_slice(&[r, g, b, 255]);
                }
            }
            PixelFormat::Rgb565Be => {
                for x in 0..w {
                    let off = x * 2;
                    let val = u16::from_be_bytes([row_src[off], row_src[off + 1]]);
                    let [r, g, b] = unpack_rgb565(val);
                    let di = x * 4;
                    row_dst[di..di + 4].copy_from_slice(&[r, g, b, 255]);
                }
            }
            PixelFormat::Mono1Bpp | PixelFormat::Mono1BppDither => {
                for x in 0..w {
                    let on = (row_src[x >> 3] & (0x80 >> (x & 7))) != 0;
                    let v = if on { 255 } else { 0 };
                    let di = x * 4;
                    row_dst[di..di + 4].copy_from_slice(&[v, v, v, 255]);
                }
            }
            PixelFormat::Gray4 => {
                for x in 0..w {
                    let byte = row_src[x >> 1];
                    let nibble = if (x & 1) == 0 { byte >> 4 } else { byte & 0x0F };
                    let v = (nibble << 4) | nibble;
                    let di = x * 4;
                    row_dst[di..di + 4].copy_from_slice(&[v, v, v, 255]);
                }
            }
        }
    }
}
