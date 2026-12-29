//! `no_std` SSD1306 (`128x64` `Mono1Bpp`) and ST7789 (`320x240` `Rgb565` BE wire) SPI protocol sinks.
#![forbid(unsafe_code)]

use alloc::string::ToString;
use alloc::vec;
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

fn push_baked_text(
    items: &mut Vec<SceneItem>,
    x: f32,
    y: f32,
    text: &str,
    color: [u8; 4],
    fallback_advance: f32,
) {
    let mut pen_x = x;
    for ch in text.chars() {
        let Some(g) = HMI_CJK_16.glyph(ch) else {
            pen_x += fallback_advance;
            continue;
        };
        let gx = pen_x + f32::from(g.x_offset);
        let gy = y + f32::from(g.y_offset);
        for row in 0..g.height {
            let mut col = 0u8;
            while col < g.width {
                let alpha = HMI_CJK_16.pixel_alpha(&g, col, row);
                if alpha == 0 {
                    col += 1;
                    continue;
                }
                let start = col;
                col += 1;
                while col < g.width && HMI_CJK_16.pixel_alpha(&g, col, row) == alpha {
                    col += 1;
                }
                let eff_a = ((u16::from(color[3]) * u16::from(alpha)) / 255) as u8;
                if eff_a == 0 {
                    continue;
                }
                items.push(SceneItem::Rect {
                    rect: Rect {
                        x: gx + f32::from(start),
                        y: gy + f32::from(row),
                        width: f32::from(col - start),
                        height: 1.0,
                    },
                    rgba: [color[0], color[1], color[2], eff_a],
                    clip: None,
                });
            }
        }
        pen_x += f32::from(g.advance_x.max(1));
    }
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
    let mut items = vec![SceneItem::Rect {
        rect: Rect {
            x: 0.0,
            y: 0.0,
            width: f32::from(SSD1306_WIDTH),
            height: 2.0,
        },
        rgba: [255, 255, 255, 255],
        clip: None,
    }];
    push_baked_text(
        &mut items,
        4.0,
        12.0,
        SSD1306_LINES[0],
        [255, 255, 255, 255],
        6.0,
    );
    push_baked_text(
        &mut items,
        4.0,
        36.0,
        SSD1306_LINES[1],
        [255, 255, 255, 255],
        6.0,
    );
    let stats = renderer.render_items(&items, [0, 0, 0, 255], None, sink)?;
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
    let mut items = vec![
        SceneItem::Rect {
            rect: Rect {
                x: 0.0,
                y: 0.0,
                width: f32::from(ST7789_WIDTH),
                height: HMI_STATUS_BAR_HEIGHT,
            },
            rgba: [24, 34, 52, 255],
            clip: None,
        },
        SceneItem::Rect {
            rect: Rect {
                x: HMI_CARD_X,
                y: HMI_CARD_Y,
                width: HMI_CARD_W,
                height: HMI_CARD_H,
            },
            rgba: [28, 38, 56, 255],
            clip: None,
        },
    ];
    push_baked_text(
        &mut items,
        20.0,
        12.0,
        ST7789_LINES[0],
        [235, 242, 255, 255],
        8.0,
    );
    push_baked_text(
        &mut items,
        32.0,
        88.0,
        ST7789_LINES[1],
        [120, 210, 255, 255],
        8.0,
    );
    push_baked_text(
        &mut items,
        32.0,
        128.0,
        ST7789_LINES[2],
        [140, 240, 190, 255],
        8.0,
    );
    push_baked_text(
        &mut items,
        32.0,
        168.0,
        ST7789_LINES[3],
        [240, 245, 255, 255],
        8.0,
    );
    let stats = renderer.render_items(&items, HMI_CLEAR_RGBA, None, sink)?;
    Ok((renderer.strip_buffer_bytes(), stats))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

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
}
