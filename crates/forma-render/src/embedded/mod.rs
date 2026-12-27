//! Zero-dependency `no_std + alloc` embedded strip/line-buffer renderer.
//!
//! Renders `forma_kernel::RecordedSceneFrame` using only a small horizontal
//! strip buffer (`width x strip_height`), targeting SPI TFT (`RGB565`),
//! monochrome OLED/e-ink (`Mono1Bpp` / `Mono1BppDither`), `Gray4`, and `RGBA8888`.
#![deny(unsafe_code)]

use alloc::vec;
use alloc::vec::Vec;

use forma_kernel::FormaError;

pub mod font;
pub mod input;
pub(crate) mod math;
pub mod pixel;
pub mod raster;
mod raster_ops;

#[cfg(test)]
mod tests;

pub use font::{
    BitmapFont, BitmapGlyph, BitmapTextStyle, BuiltinFont5x7, FONT_5X7, GLYPH_HEIGHT, GLYPH_WIDTH,
    glyph_columns, measure_bitmap_text, measure_with_font, push_bitmap_text, push_with_font,
};
pub use input::{EmbeddedAction, EmbeddedInputMapper, EmbeddedInputMode, KeypadKey, RotaryEvent};
pub use pixel::{
    PixelFormat, bytes_per_row, bytes_per_strip, decode_to_rgba, encode_row, pack_rgb565,
    rgba_to_luma, unpack_rgb565, x_align,
};
pub use raster::{DirectStripRenderer, StripRenderer};

/// Configuration for [`StripRenderer`] and [`FramebufferSink`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct StripConfig {
    /// Display width in pixels.
    pub width: u16,
    /// Display height in pixels.
    pub height: u16,
    /// Strip buffer height in rows (e.g. `8`, `16`, or `32`).
    pub strip_height: u16,
    /// Packed output pixel format.
    pub format: PixelFormat,
}

/// Statistics returned by [`StripRenderer::render_frame`].
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct StripRenderStats {
    /// Number of strips rasterized and flushed to the sink.
    pub strips_rendered: u32,
    /// Number of strips skipped due to dirty-rect culling.
    pub strips_skipped: u32,
    /// Total packed bytes flushed to the sink across all strips.
    pub bytes_flushed: usize,
    /// Total draw calls processed across all rendered strips.
    pub draw_calls: u32,
}

/// Output sink receiving packed display strips (SPI DMA, framebuffer, etc.).
pub trait DisplaySink {
    /// Flushes a packed `width x height` pixel strip at `(x, y)`.
    ///
    /// For `Mono1Bpp*`, `x` and `width` are guaranteed 8-pixel aligned;
    /// for `Gray4`, `x` and `width` are guaranteed 2-pixel aligned.
    fn flush_strip(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        pixels: &[u8],
    ) -> Result<(), FormaError>;
}

/// In-memory packed framebuffer implementing [`DisplaySink`] (useful for tests/previews).
#[derive(Clone, Debug)]
pub struct FramebufferSink {
    width: u16,
    height: u16,
    format: PixelFormat,
    data: Vec<u8>,
}

impl FramebufferSink {
    /// Allocates a zeroed framebuffer matching `width x height` in `format`.
    #[must_use]
    pub fn new(width: u16, height: u16, format: PixelFormat) -> Self {
        let len = bytes_per_row(width, format).saturating_mul(usize::from(height));
        Self {
            width,
            height,
            format,
            data: vec![0u8; len],
        }
    }

    /// Framebuffer width in pixels.
    #[must_use]
    pub const fn width(&self) -> u16 {
        self.width
    }

    /// Framebuffer height in pixels.
    #[must_use]
    pub const fn height(&self) -> u16 {
        self.height
    }

    /// Packed pixel format.
    #[must_use]
    pub const fn format(&self) -> PixelFormat {
        self.format
    }

    /// Raw packed framebuffer bytes.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Decodes the entire packed framebuffer into RGBA8 bytes.
    #[must_use]
    pub fn decode_rgba(&self) -> Vec<u8> {
        let mut out = vec![0u8; usize::from(self.width) * usize::from(self.height) * 4];
        decode_to_rgba(&self.data, self.width, self.height, self.format, &mut out);
        out
    }
}

impl DisplaySink for FramebufferSink {
    fn flush_strip(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        pixels: &[u8],
    ) -> Result<(), FormaError> {
        let dst_stride = bytes_per_row(self.width, self.format);
        let src_stride = bytes_per_row(width, self.format);
        let x_byte_off = match self.format {
            PixelFormat::Mono1Bpp | PixelFormat::Mono1BppDither => usize::from(x) / 8,
            PixelFormat::Gray4 => usize::from(x) / 2,
            PixelFormat::Rgb565Le | PixelFormat::Rgb565Be => usize::from(x) * 2,
            PixelFormat::Rgba8888 => usize::from(x) * 4,
        };
        for row in 0..usize::from(height) {
            let dst_y = usize::from(y) + row;
            if dst_y >= usize::from(self.height) {
                break;
            }
            let src_start = row * src_stride;
            let dst_start = dst_y * dst_stride + x_byte_off;
            let copy_len = src_stride
                .min(pixels.len().saturating_sub(src_start))
                .min(self.data.len().saturating_sub(dst_start));
            if copy_len > 0 {
                self.data[dst_start..dst_start + copy_len]
                    .copy_from_slice(&pixels[src_start..src_start + copy_len]);
            }
        }
        Ok(())
    }
}
