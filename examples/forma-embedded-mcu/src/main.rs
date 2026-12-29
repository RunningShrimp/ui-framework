//! RP2350 / ESP32-S3 `no_std` OLED (`128x64` Mono1bpp) & ST7789 (`320x240` RGB565) demo (`SPEC-V3-04-R5`).
//!
//! Replaces the 1.74 MiB Noto Sans SC OTF with the baked `7,980 B` 1bpp `HMI_CJK_16` subset
//! and streams bounded horizontal strips through `Ssd1306SpiSink` and `St7789SpiSink`.
#![cfg_attr(target_os = "none", no_std, no_main)]
#![forbid(unsafe_code)]

extern crate alloc;

use forma_kernel::FormaError;
use forma_render_embedded::StripRenderStats;
#[cfg(not(target_os = "none"))]
use hmi_cjk_16::HMI_CJK_16;
use hmi_cjk_16::spi_panel::{SpiBus, Ssd1306SpiSink, render_ssd1306_scene};
#[cfg(not(target_os = "none"))]
use hmi_cjk_16::spi_panel::{St7789SpiSink, render_st7789_scene};

struct NoopSpiBus;

impl SpiBus for NoopSpiBus {
    fn cs_low(&mut self) {}
    fn cs_high(&mut self) {}
    fn dc_command(&mut self) {}
    fn dc_data(&mut self) {}
    fn write_bytes(&mut self, _data: &[u8]) -> Result<(), FormaError> {
        Ok(())
    }
}

#[cfg(not(target_os = "none"))]
#[derive(Default)]
struct HostSpiBus {
    writes: usize,
}

#[cfg(not(target_os = "none"))]
impl SpiBus for HostSpiBus {
    fn cs_low(&mut self) {}
    fn cs_high(&mut self) {}
    fn dc_command(&mut self) {}
    fn dc_data(&mut self) {}
    fn write_bytes(&mut self, _data: &[u8]) -> Result<(), FormaError> {
        self.writes = self.writes.saturating_add(1);
        Ok(())
    }
}

/// Renders one `128x64` Mono1bpp OLED frame and returns `(strip_bytes, stats)`.
pub fn render_oled_frame() -> Result<(usize, StripRenderStats), FormaError> {
    let mut sink = Ssd1306SpiSink::new(NoopSpiBus);
    render_ssd1306_scene(&mut sink)
}

#[cfg(not(target_os = "none"))]
fn main() -> Result<(), FormaError> {
    let mut ssd_sink = Ssd1306SpiSink::new(HostSpiBus::default());
    let (ssd_strip, ssd_stats) = render_ssd1306_scene(&mut ssd_sink)?;
    let ssd_spi = ssd_sink.stats();
    println!(
        "forma-embedded-mcu ssd1306 (host simulation): strip={}B font_flash={}B strips={} flushed={}B cmd={}B data={}B tx={} writes={} crc32=0x{:08x}",
        ssd_strip,
        HMI_CJK_16.flash_bytes(),
        ssd_stats.strips_rendered,
        ssd_stats.bytes_flushed,
        ssd_spi.cmd_bytes,
        ssd_spi.data_bytes,
        ssd_spi.transactions,
        ssd_sink.bus().writes,
        ssd_spi.crc32,
    );

    let mut tft_sink = St7789SpiSink::new(HostSpiBus::default());
    let (tft_strip, tft_stats) = render_st7789_scene(&mut tft_sink)?;
    let tft_spi = tft_sink.stats();
    println!(
        "forma-embedded-mcu st7789 (host simulation): strip={}B font_flash={}B strips={} flushed={}B cmd={}B data={}B tx={} writes={} crc32=0x{:08x}",
        tft_strip,
        HMI_CJK_16.flash_bytes(),
        tft_stats.strips_rendered,
        tft_stats.bytes_flushed,
        tft_spi.cmd_bytes,
        tft_spi.data_bytes,
        tft_spi.transactions,
        tft_sink.bus().writes,
        tft_spi.crc32,
    );
    Ok(())
}

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
