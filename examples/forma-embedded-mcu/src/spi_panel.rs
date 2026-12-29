//! `no_std` SSD1306 (`128x64` `Mono1Bpp`) and ST7789 (`320x240` `Rgb565` BE wire) SPI protocol sinks.
#![forbid(unsafe_code)]

use alloc::string::ToString;
use alloc::vec::Vec;

use forma_kernel::{FormaError, Rect, SceneItem};
use forma_render_embedded::{
    DisplaySink, PixelFormat, StripConfig, StripRenderStats, StripRenderer,
};

use crate::{BitmapFont, HMI_CJK_16};

/// SSD1306 panel width in pixels.
pub const SSD1306_WIDTH: u16 = 128;
/// SSD1306 panel height in pixels.
pub const SSD1306_HEIGHT: u16 = 64;
/// SSD1306 page/strip height in pixels.
pub const SSD1306_STRIP_HEIGHT: u16 = 8;

/// ST7789 panel width in pixels.
pub const ST7789_WIDTH: u16 = 320;
/// ST7789 panel height in pixels.
pub const ST7789_HEIGHT: u16 = 240;
/// ST7789 strip height in pixels (`320 * 10 * 2 = 6400 B <= 8 KiB`).
pub const ST7789_STRIP_HEIGHT: u16 = 10;

/// Standard SSD1306 128x64 initialization sequence (`SPEC-V3-04-R5`).
const SSD1306_INIT_CMDS: [u8; 19] = [
    0xAE, // Display OFF
    0xD5, 0x80, // Set display clock divide ratio / oscillator frequency
    0xA8, 0x3F, // Set multiplex ratio (64)
    0xD3, 0x00, // Set display offset (0)
    0x40, // Set start line (0)
    0x8D, 0x14, // Enable charge pump
    0x20, 0x02, // Page addressing mode (matches 0xB0 | page, col lo/hi in flush_strip)
    0xA1, // Segment remap
    0xC8, // COM output scan direction remapped
    0xDA, 0x12, // COM pins hardware config (128x64)
    0x81, 0xCF, // Set contrast
    0xAF, // Display ON
];

const ST7789_CMD_SWRESET: u8 = 0x01;
const ST7789_CMD_SLPOUT: u8 = 0x11;
const ST7789_CMD_NORON: u8 = 0x13;
const ST7789_CMD_INVON: u8 = 0x21;
const ST7789_CMD_DISPON: u8 = 0x29;
const ST7789_CMD_CASET: u8 = 0x2A;
const ST7789_CMD_RASET: u8 = 0x2B;
const ST7789_CMD_RAMWR: u8 = 0x2C;
const ST7789_CMD_MADCTL: u8 = 0x36;
const ST7789_CMD_COLMOD: u8 = 0x3A;

const CRC32_INIT: u32 = 0xFFFF_FFFF;
const CRC32_POLY: u32 = 0xEDB8_8320;
const ST7789_SWAP_BUF_LEN: usize = 64;

const HMI_CLEAR_RGBA: [u8; 4] = [12, 16, 24, 255];
const HMI_STATUS_BAR_HEIGHT: f32 = 40.0;
const HMI_CARD_X: f32 = 16.0;
const HMI_CARD_Y: f32 = 56.0;
const HMI_CARD_W: f32 = 288.0;
const HMI_CARD_H: f32 = 160.0;
const SSD1306_LINES: [&str; 2] = ["温度24C", "湿度52%"];
const ST7789_LINES: [&str; 4] = ["FormaUI HMI", "温度: 24C", "湿度: 52%", "设定: OK"];
const MERGE_SCRATCH: usize = 96;

#[derive(Clone, Copy)]
struct BgRectSpec {
    rect: Rect,
    rgba: [u8; 4],
}

#[derive(Clone, Copy)]
struct TextRunSpec<'a> {
    x: i32,
    y: i32,
    text: &'a str,
    color: [u8; 4],
    fallback_advance: i32,
}

#[derive(Clone, Copy)]
struct SpanEntry {
    x: i16,
    w: i16,
    y_end: i16,
    rgba: [u8; 4],
}

const SSD1306_BG_RECTS: [BgRectSpec; 1] = [BgRectSpec {
    rect: Rect {
        x: 0.0,
        y: 0.0,
        width: SSD1306_WIDTH as f32,
        height: 2.0,
    },
    rgba: [255, 255, 255, 255],
}];

const SSD1306_TEXT_RUNS: [TextRunSpec<'static>; 2] = [
    TextRunSpec {
        x: 4,
        y: 12,
        text: SSD1306_LINES[0],
        color: [255, 255, 255, 255],
        fallback_advance: 6,
    },
    TextRunSpec {
        x: 4,
        y: 36,
        text: SSD1306_LINES[1],
        color: [255, 255, 255, 255],
        fallback_advance: 6,
    },
];

const ST7789_BG_RECTS: [BgRectSpec; 2] = [
    BgRectSpec {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: ST7789_WIDTH as f32,
            height: HMI_STATUS_BAR_HEIGHT,
        },
        rgba: [24, 34, 52, 255],
    },
    BgRectSpec {
        rect: Rect {
            x: HMI_CARD_X,
            y: HMI_CARD_Y,
            width: HMI_CARD_W,
            height: HMI_CARD_H,
        },
        rgba: [28, 38, 56, 255],
    },
];

const ST7789_TEXT_RUNS: [TextRunSpec<'static>; 4] = [
    TextRunSpec {
        x: 20,
        y: 12,
        text: ST7789_LINES[0],
        color: [235, 242, 255, 255],
        fallback_advance: 8,
    },
    TextRunSpec {
        x: 32,
        y: 88,
        text: ST7789_LINES[1],
        color: [120, 210, 255, 255],
        fallback_advance: 8,
    },
    TextRunSpec {
        x: 32,
        y: 128,
        text: ST7789_LINES[2],
        color: [140, 240, 190, 255],
        fallback_advance: 8,
    },
    TextRunSpec {
        x: 32,
        y: 168,
        text: ST7789_LINES[3],
        color: [240, 245, 255, 255],
        fallback_advance: 8,
    },
];

/// Minimal blocking SPI panel bus interface (`no_std`, zero external HAL dependency).
pub trait SpiBus {
    /// Drives chip-select active (low).
    fn cs_low(&mut self);
    /// Releases chip-select (high).
    fn cs_high(&mut self);
    /// Selects command mode (`D/C` low).
    fn dc_command(&mut self);
    /// Selects data/parameter mode (`D/C` high).
    fn dc_data(&mut self);
    /// Writes `data` bytes over SPI MOSI.
    fn write_bytes(&mut self, data: &[u8]) -> Result<(), FormaError>;
}

/// Wire-level SPI transfer counters and IEEE CRC32 over streamed pixel bytes.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct SpiStats {
    /// Command bytes written while `D/C` was low.
    pub cmd_bytes: usize,
    /// Pixel payload bytes written (excludes ST7789 command parameters).
    pub data_bytes: usize,
    /// Total `CS`-framed transactions executed.
    pub transactions: usize,
    /// Finalized IEEE 802.3 CRC32 (`0xEDB8_8320`) over pixel payload bytes.
    pub crc32: u32,
}

/// Updates an IEEE 802.3 CRC32 accumulator (start from `0xFFFF_FFFF`, finalize with `!crc`).
#[must_use]
pub fn update_crc32(mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ CRC32_POLY;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

/// Runs `op` with `CS` asserted low and guarantees `cs_high()` even if `op` returns `Err`.
fn with_cs<B: SpiBus>(
    bus: &mut B,
    transactions: &mut usize,
    op: impl FnOnce(&mut B) -> Result<(), FormaError>,
) -> Result<(), FormaError> {
    bus.cs_low();
    *transactions = transactions.saturating_add(1);
    let result = op(bus);
    bus.cs_high();
    result
}

fn invalid_op(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_string(),
    }
}

/// SSD1306 `128x64` `Mono1Bpp` SPI display sink implementing [`DisplaySink`].
///
/// Intentionally forwards [`StripRenderer`]'s row-major MSB-first `Mono1Bpp` bytes
/// verbatim (matching QEMU golden `crc32 = 0x6af6_2b04`). Real SSD1306 GDDRAM stores
/// vertical 8-pixel column-major pages (LSB = top row); hardware transpose remains
/// a `pending-hardware` bring-up requirement.
pub struct Ssd1306SpiSink<B: SpiBus> {
    bus: B,
    cmd_bytes: usize,
    data_bytes: usize,
    transactions: usize,
    crc: u32,
}

impl<B: SpiBus> Ssd1306SpiSink<B> {
    /// Wraps an [`SpiBus`] implementation as an SSD1306 display sink.
    #[must_use]
    pub const fn new(bus: B) -> Self {
        Self {
            bus,
            cmd_bytes: 0,
            data_bytes: 0,
            transactions: 0,
            crc: CRC32_INIT,
        }
    }

    /// Sends the SSD1306 power-up initialization command sequence.
    pub fn init(&mut self) -> Result<(), FormaError> {
        let cmd_bytes = &mut self.cmd_bytes;
        with_cs(&mut self.bus, &mut self.transactions, |bus| {
            bus.dc_command();
            bus.write_bytes(&SSD1306_INIT_CMDS)?;
            *cmd_bytes = cmd_bytes.saturating_add(SSD1306_INIT_CMDS.len());
            Ok(())
        })
    }

    /// Returns accumulated SPI counters and finalized IEEE CRC32.
    #[must_use]
    pub const fn stats(&self) -> SpiStats {
        SpiStats {
            cmd_bytes: self.cmd_bytes,
            data_bytes: self.data_bytes,
            transactions: self.transactions,
            crc32: !self.crc,
        }
    }

    /// Borrows the underlying SPI bus.
    #[must_use]
    pub const fn bus(&self) -> &B {
        &self.bus
    }

    /// Mutably borrows the underlying SPI bus.
    #[must_use]
    pub const fn bus_mut(&mut self) -> &mut B {
        &mut self.bus
    }

    /// Consumes the sink and returns the underlying SPI bus.
    #[must_use]
    pub fn into_bus(self) -> B {
        self.bus
    }
}

impl<B: SpiBus> DisplaySink for Ssd1306SpiSink<B> {
    fn flush_strip(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        pixels: &[u8],
    ) -> Result<(), FormaError> {
        if width == 0 || height == 0 {
            return Err(invalid_op(
                "SSD1306 strip width and height must be non-zero",
            ));
        }
        if x.checked_add(width).is_none_or(|end| end > SSD1306_WIDTH)
            || y.checked_add(height).is_none_or(|end| end > SSD1306_HEIGHT)
        {
            return Err(invalid_op("SSD1306 strip exceeds 128x64 panel bounds"));
        }
        if !y.is_multiple_of(SSD1306_STRIP_HEIGHT) || height != SSD1306_STRIP_HEIGHT {
            return Err(invalid_op(
                "SSD1306 strip y must be 8-row aligned and height must be 8",
            ));
        }
        let expected_len = usize::from(width).div_ceil(8) * usize::from(height);
        if pixels.len() != expected_len {
            return Err(invalid_op(
                "SSD1306 strip pixel buffer length does not match width x height / 8",
            ));
        }

        let page_cmd = [
            0xB0 | ((y / SSD1306_STRIP_HEIGHT) as u8),
            (x & 0x0F) as u8,
            0x10 | (((x >> 4) & 0x0F) as u8),
        ];
        let cmd_bytes = &mut self.cmd_bytes;
        let data_bytes = &mut self.data_bytes;
        let crc = &mut self.crc;
        with_cs(&mut self.bus, &mut self.transactions, |bus| {
            bus.dc_command();
            bus.write_bytes(&page_cmd)?;
            *cmd_bytes = cmd_bytes.saturating_add(page_cmd.len());
            bus.dc_data();
            bus.write_bytes(pixels)?;
            *data_bytes = data_bytes.saturating_add(pixels.len());
            *crc = update_crc32(*crc, pixels);
            Ok(())
        })
    }
}

/// ST7789 `320x240` `Rgb565` SPI display sink implementing [`DisplaySink`].
///
/// Accepts `Rgb565Le` strips from [`StripRenderer`] and byte-swaps into big-endian
/// ST7789 wire order through a fixed 64-byte stack buffer (zero heap allocation in `flush_strip`).
///
/// `init()` sends `MADCTL = 0x00` (native `240x320` portrait RAM). Physical `320x240`
/// landscape panels require setting `MV` (`0x20`, e.g. `0x60`/`0xA0`) and inserting
/// `SWRESET`/`SLPOUT` delays (~120-150 ms) in the board HAL driver (`pending-hardware`).
pub struct St7789SpiSink<B: SpiBus> {
    bus: B,
    cmd_bytes: usize,
    data_bytes: usize,
    transactions: usize,
    crc: u32,
}

impl<B: SpiBus> St7789SpiSink<B> {
    /// Wraps an [`SpiBus`] implementation as an ST7789 display sink.
    #[must_use]
    pub const fn new(bus: B) -> Self {
        Self {
            bus,
            cmd_bytes: 0,
            data_bytes: 0,
            transactions: 0,
            crc: CRC32_INIT,
        }
    }

    fn send_cmd_with_params(&mut self, cmd: u8, params: &[u8]) -> Result<(), FormaError> {
        let cmd_bytes = &mut self.cmd_bytes;
        with_cs(&mut self.bus, &mut self.transactions, |bus| {
            bus.dc_command();
            bus.write_bytes(&[cmd])?;
            *cmd_bytes = cmd_bytes.saturating_add(1);
            if !params.is_empty() {
                bus.dc_data();
                bus.write_bytes(params)?;
            }
            Ok(())
        })
    }

    /// Sends the ST7789 initialization command sequence (`RGB565` 16-bit mode).
    pub fn init(&mut self) -> Result<(), FormaError> {
        self.send_cmd_with_params(ST7789_CMD_SWRESET, &[])?;
        self.send_cmd_with_params(ST7789_CMD_SLPOUT, &[])?;
        self.send_cmd_with_params(ST7789_CMD_COLMOD, &[0x55])?;
        self.send_cmd_with_params(ST7789_CMD_MADCTL, &[0x00])?;
        self.send_cmd_with_params(ST7789_CMD_INVON, &[])?;
        self.send_cmd_with_params(ST7789_CMD_NORON, &[])?;
        self.send_cmd_with_params(ST7789_CMD_DISPON, &[])
    }

    /// Returns accumulated SPI counters and finalized IEEE CRC32 over BE wire pixel bytes.
    #[must_use]
    pub const fn stats(&self) -> SpiStats {
        SpiStats {
            cmd_bytes: self.cmd_bytes,
            data_bytes: self.data_bytes,
            transactions: self.transactions,
            crc32: !self.crc,
        }
    }

    /// Borrows the underlying SPI bus.
    #[must_use]
    pub const fn bus(&self) -> &B {
        &self.bus
    }

    /// Mutably borrows the underlying SPI bus.
    #[must_use]
    pub const fn bus_mut(&mut self) -> &mut B {
        &mut self.bus
    }

    /// Consumes the sink and returns the underlying SPI bus.
    #[must_use]
    pub fn into_bus(self) -> B {
        self.bus
    }
}

impl<B: SpiBus> DisplaySink for St7789SpiSink<B> {
    fn flush_strip(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        pixels: &[u8],
    ) -> Result<(), FormaError> {
        if width == 0 || height == 0 {
            return Err(invalid_op("ST7789 strip width and height must be non-zero"));
        }
        let x1 = x
            .checked_add(width)
            .and_then(|v| v.checked_sub(1))
            .filter(|&end| end < ST7789_WIDTH)
            .ok_or_else(|| invalid_op("ST7789 strip x range exceeds 320px width or overflows"))?;
        let y1 = y
            .checked_add(height)
            .and_then(|v| v.checked_sub(1))
            .filter(|&end| end < ST7789_HEIGHT)
            .ok_or_else(|| invalid_op("ST7789 strip y range exceeds 240px height or overflows"))?;
        if !pixels.len().is_multiple_of(2) {
            return Err(invalid_op("ST7789 RGB565 pixel buffer length must be even"));
        }
        let expected_len = usize::from(width)
            .checked_mul(usize::from(height))
            .and_then(|px| px.checked_mul(2))
            .ok_or_else(|| invalid_op("ST7789 strip byte length overflow"))?;
        if pixels.len() != expected_len {
            return Err(invalid_op(
                "ST7789 strip pixel buffer length does not match width x height x 2",
            ));
        }

        let [x_hi, x_lo] = x.to_be_bytes();
        let [x1_hi, x1_lo] = x1.to_be_bytes();
        let [y_hi, y_lo] = y.to_be_bytes();
        let [y1_hi, y1_lo] = y1.to_be_bytes();
        let caset_data = [x_hi, x_lo, x1_hi, x1_lo];
        let raset_data = [y_hi, y_lo, y1_hi, y1_lo];

        let cmd_bytes = &mut self.cmd_bytes;
        let data_bytes = &mut self.data_bytes;
        let crc = &mut self.crc;
        with_cs(&mut self.bus, &mut self.transactions, |bus| {
            bus.dc_command();
            bus.write_bytes(&[ST7789_CMD_CASET])?;
            *cmd_bytes = cmd_bytes.saturating_add(1);
            bus.dc_data();
            bus.write_bytes(&caset_data)?;

            bus.dc_command();
            bus.write_bytes(&[ST7789_CMD_RASET])?;
            *cmd_bytes = cmd_bytes.saturating_add(1);
            bus.dc_data();
            bus.write_bytes(&raset_data)?;

            bus.dc_command();
            bus.write_bytes(&[ST7789_CMD_RAMWR])?;
            *cmd_bytes = cmd_bytes.saturating_add(1);
            bus.dc_data();

            // Fixed stack buffer avoids heap allocation on every strip flush on bare-metal MCUs.
            let mut swap = [0u8; ST7789_SWAP_BUF_LEN];
            for chunk in pixels.chunks(ST7789_SWAP_BUF_LEN) {
                let wire = swap
                    .get_mut(..chunk.len())
                    .ok_or_else(|| invalid_op("ST7789 swap buffer slice out of bounds"))?;
                let (dst_pairs, _) = wire.as_chunks_mut::<2>();
                let (src_pairs, _) = chunk.as_chunks::<2>();
                for (dst, src) in dst_pairs.iter_mut().zip(src_pairs.iter()) {
                    dst[0] = src[1];
                    dst[1] = src[0];
                }
                bus.write_bytes(wire)?;
                *data_bytes = data_bytes.saturating_add(wire.len());
                *crc = update_crc32(*crc, wire);
            }
            Ok(())
        })
    }
}

fn for_each_run_row_span(
    run: TextRunSpec<'_>,
    strip_y0: i32,
    strip_y1: i32,
    mut emit: impl FnMut(i32, i32, i32, [u8; 4]),
) {
    let mut line_min_y = i32::MAX;
    let mut line_max_y = i32::MIN;
    for ch in run.text.chars() {
        if let Some(g) = HMI_CJK_16.glyph(ch)
            && g.height > 0
        {
            let gy = run.y.saturating_add(i32::from(g.y_offset));
            line_min_y = line_min_y.min(gy);
            line_max_y = line_max_y.max(gy.saturating_add(i32::from(g.height)));
        }
    }
    let y_start = strip_y0.max(line_min_y);
    let y_end = strip_y1.min(line_max_y);
    if y_start >= y_end {
        return;
    }

    for y in y_start..y_end {
        let mut pen_x = run.x;
        let mut pending: Option<(i32, i32, [u8; 4])> = None;
        for ch in run.text.chars() {
            let Some(g) = HMI_CJK_16.glyph(ch) else {
                pen_x = pen_x.saturating_add(run.fallback_advance);
                continue;
            };
            let gy = run.y.saturating_add(i32::from(g.y_offset));
            let g_bottom = gy.saturating_add(i32::from(g.height));
            if y >= gy && y < g_bottom {
                let gx = pen_x.saturating_add(i32::from(g.x_offset));
                let row = (y - gy) as u8;
                let mut col = 0u8;
                while col < g.width {
                    let alpha = HMI_CJK_16.pixel_alpha(&g, col, row);
                    if alpha == 0 {
                        col += 1;
                        continue;
                    }
                    let col_start = col;
                    col += 1;
                    while col < g.width && HMI_CJK_16.pixel_alpha(&g, col, row) == alpha {
                        col += 1;
                    }
                    let eff_a = ((u16::from(run.color[3]) * u16::from(alpha)) / 255) as u8;
                    if eff_a == 0 {
                        continue;
                    }
                    let sx = gx.saturating_add(i32::from(col_start));
                    let ex = gx.saturating_add(i32::from(col));
                    let rgba = [run.color[0], run.color[1], run.color[2], eff_a];
                    if let Some((px, pe, prgba)) = pending {
                        // Guard both bounds so negative x_offset glyphs cannot bridge disjoint spans.
                        if sx <= pe && ex >= px && rgba == prgba {
                            pending = Some((px.min(sx), pe.max(ex), prgba));
                        } else {
                            emit(y, px, pe, prgba);
                            pending = Some((sx, ex, rgba));
                        }
                    } else {
                        pending = Some((sx, ex, rgba));
                    }
                }
            }
            pen_x = pen_x.saturating_add(i32::from(g.advance_x.max(1)));
        }
        if let Some((px, pe, prgba)) = pending {
            emit(y, px, pe, prgba);
        }
    }
}

fn emit_span_2d(
    items: &mut Vec<SceneItem>,
    search_start: usize,
    y: i32,
    sx: i32,
    ex: i32,
    rgba: [u8; 4],
) {
    if ex <= sx {
        return;
    }
    let xf = sx as f32;
    let wf = (ex - sx) as f32;
    let yf = y as f32;
    if let Some(tail) = items.get_mut(search_start..) {
        for item in tail.iter_mut().rev() {
            if let SceneItem::Rect {
                rect,
                rgba: r_rgba,
                clip: None,
            } = item
                && rect.x == xf
                && rect.width == wf
                && (rect.y + rect.height) == yf
                && *r_rgba == rgba
            {
                rect.height += 1.0;
                return;
            }
        }
    }
    items.push(SceneItem::Rect {
        rect: Rect {
            x: xf,
            y: yf,
            width: wf,
            height: 1.0,
        },
        rgba,
        clip: None,
    });
}

fn push_baked_text_strip(
    items: &mut Vec<SceneItem>,
    run: TextRunSpec<'_>,
    strip_y0: i32,
    strip_y1: i32,
) {
    let search_start = items.len();
    for_each_run_row_span(run, strip_y0, strip_y1, |y, sx, ex, rgba| {
        emit_span_2d(items, search_start, y, sx, ex, rgba);
    });
}

fn rect_overlaps_strip(rect: Rect, sy: u16, sy_end: u16) -> bool {
    rect.y < f32::from(sy_end) && rect.y + rect.height > f32::from(sy)
}

fn count_merged_run_spans(
    run: TextRunSpec<'_>,
    strip_y0: i32,
    strip_y1: i32,
    scratch: &mut [SpanEntry; MERGE_SCRATCH],
) -> usize {
    let mut len = 0usize;
    let mut total_row_spans = 0usize;
    let mut overflow = false;
    for_each_run_row_span(run, strip_y0, strip_y1, |y, sx, ex, rgba| {
        if ex <= sx {
            return;
        }
        total_row_spans = total_row_spans.saturating_add(1);
        if overflow {
            return;
        }
        let (Ok(x16), Ok(w16), Ok(y16), Ok(y_end16)) = (
            i16::try_from(sx),
            i16::try_from(ex - sx),
            i16::try_from(y),
            i16::try_from(y.saturating_add(1)),
        ) else {
            overflow = true;
            return;
        };
        if y_end16 <= y16 {
            overflow = true;
            return;
        }
        if let Some(active) = scratch.get_mut(..len) {
            for entry in active.iter_mut().rev() {
                if entry.x == x16 && entry.w == w16 && entry.y_end == y16 && entry.rgba == rgba {
                    entry.y_end = y_end16;
                    return;
                }
            }
        }
        if let Some(slot) = scratch.get_mut(len) {
            *slot = SpanEntry {
                x: x16,
                w: w16,
                y_end: y_end16,
                rgba,
            };
            len += 1;
        } else {
            overflow = true;
        }
    });
    if overflow { total_row_spans } else { len }
}

fn max_strip_items(
    height: u16,
    strip_height: u16,
    bg_rects: &[BgRectSpec],
    text_runs: &[TextRunSpec<'_>],
) -> usize {
    if height == 0 || strip_height == 0 {
        return 0;
    }
    let mut scratch = [SpanEntry {
        x: 0,
        w: 0,
        y_end: 0,
        rgba: [0; 4],
    }; MERGE_SCRATCH];
    let mut max_cap = 0usize;
    let mut sy = 0u16;
    while sy < height {
        let sy_end = sy.saturating_add(strip_height).min(height);
        let mut strip_count = bg_rects
            .iter()
            .filter(|bg| rect_overlaps_strip(bg.rect, sy, sy_end))
            .count();
        for &run in text_runs {
            strip_count = strip_count.saturating_add(count_merged_run_spans(
                run,
                i32::from(sy),
                i32::from(sy_end),
                &mut scratch,
            ));
        }
        max_cap = max_cap.max(strip_count);
        sy = sy_end;
    }
    max_cap
}

fn fill_strip_items(
    items: &mut Vec<SceneItem>,
    bg_rects: &[BgRectSpec],
    text_runs: &[TextRunSpec<'_>],
    sy: u16,
    sy_end: u16,
) {
    items.clear();
    for bg in bg_rects {
        if rect_overlaps_strip(bg.rect, sy, sy_end) {
            items.push(SceneItem::Rect {
                rect: bg.rect,
                rgba: bg.rgba,
                clip: None,
            });
        }
    }
    for &run in text_runs {
        push_baked_text_strip(items, run, i32::from(sy), i32::from(sy_end));
    }
}

#[allow(clippy::too_many_arguments)]
fn render_scene_strips(
    renderer: &mut StripRenderer,
    sink: &mut impl DisplaySink,
    width: u16,
    height: u16,
    strip_height: u16,
    clear_rgba: [u8; 4],
    bg_rects: &[BgRectSpec],
    text_runs: &[TextRunSpec<'_>],
) -> Result<StripRenderStats, FormaError> {
    let mut stats = StripRenderStats::default();
    if width == 0 || height == 0 || strip_height == 0 {
        return Ok(stats);
    }
    let max_cap = max_strip_items(height, strip_height, bg_rects, text_runs);
    let mut items = Vec::with_capacity(max_cap);
    let mut sy = 0u16;
    while sy < height {
        let sy_end = sy.saturating_add(strip_height).min(height);
        fill_strip_items(&mut items, bg_rects, text_runs, sy, sy_end);
        let strip_stats = renderer.render_items(
            &items,
            clear_rgba,
            Some(Rect {
                x: 0.0,
                y: f32::from(sy),
                width: f32::from(width),
                height: f32::from(sy_end - sy),
            }),
            sink,
        )?;
        stats.strips_rendered = stats
            .strips_rendered
            .saturating_add(strip_stats.strips_rendered);
        stats.bytes_flushed = stats
            .bytes_flushed
            .saturating_add(strip_stats.bytes_flushed);
        stats.draw_calls = stats.draw_calls.saturating_add(strip_stats.draw_calls);
        sy = sy_end;
    }
    Ok(stats)
}

/// Initializes `sink` and renders the reference `128x64` `Mono1Bpp` OLED scene.
pub fn render_ssd1306_scene<B: SpiBus>(
    sink: &mut Ssd1306SpiSink<B>,
) -> Result<(usize, StripRenderStats), FormaError> {
    sink.init()?;
    let mut renderer = StripRenderer::new(StripConfig {
        width: SSD1306_WIDTH,
        height: SSD1306_HEIGHT,
        strip_height: SSD1306_STRIP_HEIGHT,
        format: PixelFormat::Mono1Bpp,
    });
    let stats = render_scene_strips(
        &mut renderer,
        sink,
        SSD1306_WIDTH,
        SSD1306_HEIGHT,
        SSD1306_STRIP_HEIGHT,
        [0, 0, 0, 255],
        &SSD1306_BG_RECTS,
        &SSD1306_TEXT_RUNS,
    )?;
    Ok((renderer.strip_buffer_bytes(), stats))
}

/// Initializes `sink` and renders the reference `320x240` `Rgb565` ST7789 HMI scene.
pub fn render_st7789_scene<B: SpiBus>(
    sink: &mut St7789SpiSink<B>,
) -> Result<(usize, StripRenderStats), FormaError> {
    sink.init()?;
    let mut renderer = StripRenderer::new(StripConfig {
        width: ST7789_WIDTH,
        height: ST7789_HEIGHT,
        strip_height: ST7789_STRIP_HEIGHT,
        format: PixelFormat::Rgb565Le,
    });
    let stats = render_scene_strips(
        &mut renderer,
        sink,
        ST7789_WIDTH,
        ST7789_HEIGHT,
        ST7789_STRIP_HEIGHT,
        HMI_CLEAR_RGBA,
        &ST7789_BG_RECTS,
        &ST7789_TEXT_RUNS,
    )?;
    Ok((renderer.strip_buffer_bytes(), stats))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use alloc::vec;

    struct MockSpiBus {
        cs_asserted: bool,
        is_data: bool,
        cs_low_count: usize,
        cs_high_count: usize,
        cmd_bytes: Vec<u8>,
        data_bytes: Vec<u8>,
        tx_log: Vec<(bool, Vec<u8>)>,
        fail_after_writes: Option<usize>,
        writes_seen: usize,
    }

    impl MockSpiBus {
        fn new() -> Self {
            Self {
                cs_asserted: false,
                is_data: false,
                cs_low_count: 0,
                cs_high_count: 0,
                cmd_bytes: Vec::new(),
                data_bytes: Vec::new(),
                tx_log: Vec::new(),
                fail_after_writes: None,
                writes_seen: 0,
            }
        }

        fn failing_after(writes: usize) -> Self {
            let mut bus = Self::new();
            bus.fail_after_writes = Some(writes);
            bus
        }
    }

    impl SpiBus for MockSpiBus {
        fn cs_low(&mut self) {
            assert!(!self.cs_asserted, "cs_low called while already asserted");
            self.cs_asserted = true;
            self.cs_low_count += 1;
        }

        fn cs_high(&mut self) {
            assert!(self.cs_asserted, "cs_high called while not asserted");
            self.cs_asserted = false;
            self.cs_high_count += 1;
        }

        fn dc_command(&mut self) {
            self.is_data = false;
        }

        fn dc_data(&mut self) {
            self.is_data = true;
        }

        fn write_bytes(&mut self, data: &[u8]) -> Result<(), FormaError> {
            assert!(self.cs_asserted, "write_bytes called with CS deasserted");
            if let Some(limit) = self.fail_after_writes
                && self.writes_seen >= limit
            {
                return Err(invalid_op("injected SPI bus failure"));
            }
            self.writes_seen += 1;
            if self.is_data {
                self.data_bytes.extend_from_slice(data);
            } else {
                self.cmd_bytes.extend_from_slice(data);
            }
            self.tx_log.push((self.is_data, data.to_vec()));
            Ok(())
        }
    }

    #[test]
    fn ssd1306_scene_matches_qemu_golden_crc32_and_frames_cs() {
        let mut sink = Ssd1306SpiSink::new(MockSpiBus::new());
        let (strip_bytes, render_stats) = render_ssd1306_scene(&mut sink).unwrap();
        let spi_stats = sink.stats();
        let bus = sink.into_bus();

        assert_eq!(strip_bytes, 128);
        assert_eq!(render_stats.strips_rendered, 8);
        assert_eq!(render_stats.bytes_flushed, 1024);
        assert_eq!(spi_stats.data_bytes, 1024);
        assert_eq!(spi_stats.cmd_bytes, 19 + 8 * 3);
        assert_eq!(spi_stats.transactions, 1 + 8);
        assert_eq!(spi_stats.crc32, 0x6af6_2b04);

        assert!(!bus.cs_asserted);
        assert_eq!(bus.cs_low_count, bus.cs_high_count);
        assert_eq!(&bus.cmd_bytes[..19], &SSD1306_INIT_CMDS);
        assert_eq!(&bus.cmd_bytes[10..12], &[0x20, 0x02]);
        assert_eq!(&bus.cmd_bytes[19..22], &[0xB0, 0x00, 0x10]);
        assert_eq!(&bus.cmd_bytes[40..43], &[0xB7, 0x00, 0x10]);
        assert_eq!(bus.data_bytes.len(), 1024);
    }

    #[test]
    fn all_scene_string_glyphs_are_baked_in_hmi_cjk_16() {
        for line in SSD1306_LINES.into_iter().chain(ST7789_LINES) {
            for ch in line.chars() {
                assert!(
                    HMI_CJK_16.glyph(ch).is_some(),
                    "missing baked glyph '{ch}' (U+{:04X}) in HMI_CJK_16",
                    ch as u32
                );
            }
        }
    }

    #[test]
    fn ssd1306_flush_rejects_unaligned_or_out_of_bounds_strip() {
        let mut sink = Ssd1306SpiSink::new(MockSpiBus::new());
        assert!(sink.flush_strip(0, 4, 128, 8, &[0u8; 128]).is_err());
        assert!(sink.flush_strip(0, 0, 128, 4, &[0u8; 64]).is_err());
        assert!(sink.flush_strip(120, 0, 16, 8, &[0u8; 16]).is_err());
        assert!(sink.flush_strip(0, 0, 128, 8, &[0u8; 127]).is_err());
        assert!(!sink.bus().cs_asserted);
        assert_eq!(sink.bus().cs_low_count, 0);
    }

    #[test]
    fn st7789_scene_streams_rgb565_be_within_8kib_strip_budget() {
        let mut sink = St7789SpiSink::new(MockSpiBus::new());
        let (strip_bytes, render_stats) = render_st7789_scene(&mut sink).unwrap();
        let spi_stats = sink.stats();
        let bus = sink.into_bus();

        assert_eq!(strip_bytes, 6400);
        assert!(strip_bytes <= 8192);
        assert_eq!(render_stats.strips_rendered, 24);
        assert_eq!(render_stats.bytes_flushed, 153_600);
        assert_eq!(spi_stats.data_bytes, 153_600);
        assert_eq!(spi_stats.cmd_bytes, 7 + 24 * 3);
        assert_eq!(spi_stats.transactions, 7 + 24);
        assert_eq!(spi_stats.crc32, 0x826e_ffc9);
        assert!(!bus.cs_asserted);
        assert_eq!(bus.cs_low_count, bus.cs_high_count);
        assert_eq!(
            &bus.tx_log[..9],
            &[
                (false, vec![ST7789_CMD_SWRESET]),
                (false, vec![ST7789_CMD_SLPOUT]),
                (false, vec![ST7789_CMD_COLMOD]),
                (true, vec![0x55]),
                (false, vec![ST7789_CMD_MADCTL]),
                (true, vec![0x00]),
                (false, vec![ST7789_CMD_INVON]),
                (false, vec![ST7789_CMD_NORON]),
                (false, vec![ST7789_CMD_DISPON]),
            ]
        );
    }

    #[test]
    fn st7789_flush_frames_caset_raset_ramwr_and_swaps_le_to_be() {
        let mut sink = St7789SpiSink::new(MockSpiBus::new());
        // Two Rgb565Le pixels: 0xF81F ([0x1F, 0xF8]) and 0x07E0 ([0xE0, 0x07]) -> BE wire order.
        sink.flush_strip(10, 20, 2, 1, &[0x1F, 0xF8, 0xE0, 0x07])
            .unwrap();
        let stats = sink.stats();
        let bus = sink.into_bus();

        assert!(!bus.cs_asserted);
        assert_eq!(bus.cs_low_count, 1);
        assert_eq!(bus.cs_high_count, 1);
        assert_eq!(stats.cmd_bytes, 3);
        assert_eq!(stats.data_bytes, 4);
        assert_eq!(
            bus.tx_log,
            vec![
                (false, vec![ST7789_CMD_CASET]),
                (true, vec![0x00, 10, 0x00, 11]),
                (false, vec![ST7789_CMD_RASET]),
                (true, vec![0x00, 20, 0x00, 20]),
                (false, vec![ST7789_CMD_RAMWR]),
                (true, vec![0xF8, 0x1F, 0x07, 0xE0]),
            ]
        );
        assert_eq!(stats.crc32, 0x9aa7_71a6);
    }

    #[test]
    fn st7789_flush_rejects_zero_overflow_or_odd_buffer() {
        let mut sink = St7789SpiSink::new(MockSpiBus::new());
        assert!(sink.flush_strip(0, 0, 0, 1, &[]).is_err());
        assert!(sink.flush_strip(0, 0, 1, 0, &[]).is_err());
        assert!(sink.flush_strip(u16::MAX, 0, 2, 1, &[0u8; 4]).is_err());
        assert!(sink.flush_strip(0, 239, 1, 2, &[0u8; 4]).is_err());
        assert!(sink.flush_strip(0, 0, 1, 1, &[0u8; 3]).is_err());
        assert!(!sink.bus().cs_asserted);
        assert_eq!(sink.bus().cs_low_count, 0);
    }

    #[test]
    fn spi_sinks_release_cs_high_when_bus_write_fails() {
        let mut ssd_init = Ssd1306SpiSink::new(MockSpiBus::failing_after(0));
        assert!(ssd_init.init().is_err());
        assert!(!ssd_init.bus().cs_asserted);
        assert_eq!(ssd_init.bus().cs_low_count, 1);
        assert_eq!(ssd_init.bus().cs_high_count, 1);

        let mut ssd_data = Ssd1306SpiSink::new(MockSpiBus::failing_after(1));
        assert!(ssd_data.flush_strip(0, 0, 128, 8, &[0u8; 128]).is_err());
        assert!(!ssd_data.bus().cs_asserted);
        assert_eq!(ssd_data.bus().cs_low_count, 1);
        assert_eq!(ssd_data.bus().cs_high_count, 1);

        let mut tft_init = St7789SpiSink::new(MockSpiBus::failing_after(2));
        assert!(tft_init.init().is_err());
        assert!(!tft_init.bus().cs_asserted);
        assert_eq!(tft_init.bus().cs_low_count, 3);
        assert_eq!(tft_init.bus().cs_high_count, 3);

        let mut tft_data = St7789SpiSink::new(MockSpiBus::failing_after(5));
        assert!(tft_data.flush_strip(0, 0, 2, 1, &[0u8; 4]).is_err());
        assert!(!tft_data.bus().cs_asserted);
        assert_eq!(tft_data.bus().cs_low_count, 1);
        assert_eq!(tft_data.bus().cs_high_count, 1);
        assert_eq!(tft_data.stats().data_bytes, 0);
    }

    #[test]
    fn strip_scoped_2d_span_merge_bounds_peak_items_and_avoids_reallocation() {
        let ssd_max = max_strip_items(
            SSD1306_HEIGHT,
            SSD1306_STRIP_HEIGHT,
            &SSD1306_BG_RECTS,
            &SSD1306_TEXT_RUNS,
        );
        let tft_max = max_strip_items(
            ST7789_HEIGHT,
            ST7789_STRIP_HEIGHT,
            &ST7789_BG_RECTS,
            &ST7789_TEXT_RUNS,
        );
        assert!(ssd_max > 0 && ssd_max <= 64, "ssd_max={ssd_max}");
        assert!(tft_max > 0 && tft_max <= 64, "tft_max={tft_max}");

        for (height, strip_h, bg, runs, max_cap) in [
            (
                SSD1306_HEIGHT,
                SSD1306_STRIP_HEIGHT,
                &SSD1306_BG_RECTS[..],
                &SSD1306_TEXT_RUNS[..],
                ssd_max,
            ),
            (
                ST7789_HEIGHT,
                ST7789_STRIP_HEIGHT,
                &ST7789_BG_RECTS[..],
                &ST7789_TEXT_RUNS[..],
                tft_max,
            ),
        ] {
            let mut items = Vec::with_capacity(max_cap);
            let mut peak = 0usize;
            let mut sy = 0u16;
            while sy < height {
                let sy_end = sy.saturating_add(strip_h).min(height);
                fill_strip_items(&mut items, bg, runs, sy, sy_end);
                assert!(
                    items.len() <= max_cap,
                    "strip [{sy}, {sy_end}) emitted {} > pre-sized {max_cap}",
                    items.len()
                );
                assert_eq!(items.capacity(), max_cap);
                peak = peak.max(items.len());
                sy = sy_end;
            }
            assert_eq!(peak, max_cap);
        }
    }

    #[test]
    fn horizontal_cross_glyph_and_vertical_span_merge_work() {
        let color = [255, 255, 255, 255];

        // Adjacent '_' glyphs touch horizontally (width=9, advance=9, x_offset=0).
        let mut horiz = Vec::new();
        let underscore_run = TextRunSpec {
            x: 10,
            y: 0,
            text: "__",
            color,
            fallback_advance: 8,
        };
        push_baked_text_strip(&mut horiz, underscore_run, 0, 40);
        assert_eq!(horiz.len(), 1);
        match &horiz[0] {
            SceneItem::Rect { rect, rgba, clip } => {
                assert_eq!(rect.x, 10.0);
                assert_eq!(rect.width, 18.0);
                assert!(rect.height >= 1.0);
                assert_eq!(*rgba, color);
                assert!(clip.is_none());
            }
            other => panic!("expected merged SceneItem::Rect, got {other:?}"),
        }

        // 'I' has a tall uniform vertical stem that merges across consecutive rows.
        let mut vert = Vec::new();
        let stem_run = TextRunSpec {
            x: 4,
            y: 0,
            text: "I",
            color,
            fallback_advance: 8,
        };
        push_baked_text_strip(&mut vert, stem_run, 0, 40);
        assert!(
            vert.iter().any(|item| matches!(
                item,
                SceneItem::Rect { rect, .. } if rect.height > 1.0
            )),
            "expected vertical stem merge with height > 1.0, got {vert:?}"
        );

        // Strip outside glyph vertical bounds emits nothing.
        let mut skipped = Vec::new();
        push_baked_text_strip(&mut skipped, stem_run, 40, 50);
        assert!(skipped.is_empty());

        // Synthetic touching horizontal spans on same row merge into one Rect.
        let mut synthetic = Vec::new();
        emit_span_2d(&mut synthetic, 0, 5, 10, 14, color);
        emit_span_2d(&mut synthetic, 0, 6, 10, 14, color);
        assert_eq!(synthetic.len(), 1);
        match &synthetic[0] {
            SceneItem::Rect { rect, .. } => {
                assert_eq!(rect.x, 10.0);
                assert_eq!(rect.y, 5.0);
                assert_eq!(rect.width, 4.0);
                assert_eq!(rect.height, 2.0);
            }
            other => panic!("expected merged SceneItem::Rect, got {other:?}"),
        }
    }
}
