//! FormaUI `no_std` `StripRenderer` showcase across 4 authentic embedded device displays.
#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use forma_kernel::SceneItem;
use forma_render::embedded::{
    FramebufferSink, PixelFormat, StripConfig, StripRenderStats, StripRenderer,
};

mod gfx;
mod scenes;

use gfx::{Rgba, upscale_nearest, write_rgba_png};
use scenes::{
    HMI_TELEMETRY_RECT, HmiTelemetry, build_eink_400x300, build_hmi_800x480, build_oled_128x64,
    build_thermostat_320x240,
};

const DEFAULT_OUT_DIR: &str = "/tmp/forma-embedded-gallery";
const STRIP_HEIGHT: u16 = 8;

struct DisplaySpec {
    id: &'static str,
    filename: &'static str,
    width: u16,
    height: u16,
    format: PixelFormat,
    upscale: u16,
    builder: fn() -> (Rgba, Vec<SceneItem>),
}

struct RenderReport {
    spec: DisplaySpec,
    strip_bytes: usize,
    full_fb_bytes: usize,
    stats: StripRenderStats,
    elapsed_us: u128,
    out_path: PathBuf,
    png_w: u32,
    png_h: u32,
    item_count: usize,
}

fn build_specs() -> [DisplaySpec; 4] {
    [
        DisplaySpec {
            id: "Thermostat",
            filename: "01-thermostat-320x240-rgb565.png",
            width: 320,
            height: 240,
            format: PixelFormat::Rgb565Be,
            upscale: 1,
            builder: build_thermostat_320x240,
        },
        DisplaySpec {
            id: "OLED Node",
            filename: "02-oled-128x64-mono1bpp.png",
            width: 128,
            height: 64,
            format: PixelFormat::Mono1Bpp,
            upscale: 4,
            builder: build_oled_128x64,
        },
        DisplaySpec {
            id: "E-Ink Shelf",
            filename: "03-eink-400x300-gray4.png",
            width: 400,
            height: 300,
            format: PixelFormat::Gray4,
            upscale: 1,
            builder: build_eink_400x300,
        },
        DisplaySpec {
            id: "SCADA HMI",
            filename: "04-hmi-800x480-rgb565.png",
            width: 800,
            height: 480,
            format: PixelFormat::Rgb565Le,
            upscale: 1,
            builder: || build_hmi_800x480(HmiTelemetry::INITIAL),
        },
    ]
}

fn render_display(
    spec: DisplaySpec,
    out_dir: &Path,
) -> Result<(RenderReport, StripRenderer, FramebufferSink), String> {
    let config = StripConfig {
        width: spec.width,
        height: spec.height,
        strip_height: STRIP_HEIGHT,
        format: spec.format,
    };
    let mut renderer = StripRenderer::new(config);
    let mut sink = FramebufferSink::new(spec.width, spec.height, spec.format);
    let (clear_rgba, items) = (spec.builder)();
    let item_count = items.len();

    let t0 = Instant::now();
    let stats = renderer
        .render_items(&items, clear_rgba, None, &mut sink)
        .map_err(|e| format!("render {}: {e}", spec.filename))?;
    let elapsed_us = t0.elapsed().as_micros();

    let decoded = sink.decode_rgba();
    let (png_w, png_h, png_rgba) = if spec.upscale > 1 {
        let up = upscale_nearest(&decoded, spec.width, spec.height, spec.upscale);
        (
            u32::from(spec.width) * u32::from(spec.upscale),
            u32::from(spec.height) * u32::from(spec.upscale),
            up,
        )
    } else {
        (u32::from(spec.width), u32::from(spec.height), decoded)
    };

    let out_path = out_dir.join(spec.filename);
    write_rgba_png(&out_path, png_w, png_h, &png_rgba)?;

    let report = RenderReport {
        strip_bytes: renderer.strip_buffer_bytes(),
        full_fb_bytes: sink.data().len(),
        stats,
        elapsed_us,
        out_path,
        png_w,
        png_h,
        item_count,
        spec,
    };
    Ok((report, renderer, sink))
}

fn parse_out_dir() -> Result<PathBuf, String> {
    let mut args = std::env::args().skip(1);
    let mut out_dir: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        if arg == "--out-dir" {
            let val = args
                .next()
                .ok_or_else(|| String::from("--out-dir requires a path argument"))?;
            out_dir = Some(PathBuf::from(val));
        } else {
            return Err(format!("unknown argument: {arg}"));
        }
    }
    Ok(out_dir.unwrap_or_else(|| PathBuf::from(DEFAULT_OUT_DIR)))
}

fn format_name(fmt: PixelFormat) -> &'static str {
    match fmt {
        PixelFormat::Rgb565Le => "Rgb565Le",
        PixelFormat::Rgb565Be => "Rgb565Be",
        PixelFormat::Mono1Bpp => "Mono1Bpp",
        PixelFormat::Mono1BppDither => "Mono1BppD",
        PixelFormat::Gray4 => "Gray4",
        PixelFormat::Rgba8888 => "Rgba8888",
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = parse_out_dir()?;
    fs::create_dir_all(&out_dir)?;

    let specs = build_specs();
    let mut reports = Vec::with_capacity(specs.len());
    let mut hmi_pair: Option<(StripRenderer, FramebufferSink)> = None;

    for spec in specs {
        let is_hmi = spec.id == "SCADA HMI";
        let (report, renderer, sink) = render_display(spec, &out_dir)?;
        if is_hmi {
            hmi_pair = Some((renderer, sink));
        }
        reports.push(report);
    }

    println!("FormaUI Embedded StripRenderer Gallery (strip_height={STRIP_HEIGHT})");
    println!(
        "{:<12} {:<9} {:<9} {:>8} {:>9} {:>7} {:>8} {:>8} {:>9}  Output",
        "Display", "Native", "Format", "Strip B", "FullFB B", "RAM %", "Strips", "Items", "Time us"
    );
    println!("{}", "-".repeat(126));
    for r in &reports {
        let native = format!("{}x{}", r.spec.width, r.spec.height);
        let ram_pct = (r.strip_bytes as f64 / r.full_fb_bytes as f64) * 100.0;
        let out_info = if r.spec.upscale > 1 {
            format!(
                "{} ({}x{} {}x NN)",
                r.out_path.display(),
                r.png_w,
                r.png_h,
                r.spec.upscale
            )
        } else {
            format!("{}", r.out_path.display())
        };
        println!(
            "{:<12} {:<9} {:<9} {:>8} {:>9} {:>6.2}% {:>8} {:>8} {:>9}  {}",
            r.spec.id,
            native,
            format_name(r.spec.format),
            r.strip_bytes,
            r.full_fb_bytes,
            ram_pct,
            r.stats.strips_rendered,
            r.item_count,
            r.elapsed_us,
            out_info
        );
    }

    // Dirty-rect partial update proof on Scene 4 (targeting ONLY the right telemetry card)
    if let Some((mut renderer, mut sink)) = hmi_pair {
        let (clear_rgba, updated_items) = build_hmi_800x480(HmiTelemetry::UPDATED);
        let t0 = Instant::now();
        let partial = renderer.render_items(
            &updated_items,
            clear_rgba,
            Some(HMI_TELEMETRY_RECT),
            &mut sink,
        )?;
        let partial_us = t0.elapsed().as_micros();
        let full_bytes = sink.data().len();
        let savings_pct = (1.0 - (partial.bytes_flushed as f64 / full_bytes as f64)) * 100.0;

        println!();
        println!("Dirty-Rect Partial Update Proof (SCADA HMI 800x480 telemetry card):");
        println!(
            "  rect=({:.0},{:.0},{:.0}x{:.0}) strips_rendered={} strips_skipped={} bytes_flushed={} / {} ({:.1}% bandwidth saved) time={} us",
            HMI_TELEMETRY_RECT.x,
            HMI_TELEMETRY_RECT.y,
            HMI_TELEMETRY_RECT.width,
            HMI_TELEMETRY_RECT.height,
            partial.strips_rendered,
            partial.strips_skipped,
            partial.bytes_flushed,
            full_bytes,
            savings_pct,
            partial_us
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_four_displays_match_exact_strip_ram_and_render_cleanly()
    -> Result<(), forma_kernel::FormaError> {
        let expected_strip = [5_120usize, 128, 1_600, 12_800];
        for (spec, &expected_bytes) in build_specs().iter().zip(expected_strip.iter()) {
            let mut renderer = StripRenderer::new(StripConfig {
                width: spec.width,
                height: spec.height,
                strip_height: STRIP_HEIGHT,
                format: spec.format,
            });
            assert_eq!(
                renderer.strip_buffer_bytes(),
                expected_bytes,
                "strip bytes mismatch for {}",
                spec.id
            );

            let mut sink = FramebufferSink::new(spec.width, spec.height, spec.format);
            let (clear_rgba, items) = (spec.builder)();
            let stats = renderer.render_items(&items, clear_rgba, None, &mut sink)?;
            assert_eq!(stats.bytes_flushed, sink.data().len());
            assert_eq!(stats.strips_skipped, 0);
            assert!(stats.strips_rendered > 0);
        }
        Ok(())
    }

    #[test]
    fn hmi_dirty_rect_saves_over_seventy_percent_bandwidth() -> Result<(), forma_kernel::FormaError>
    {
        let mut renderer = StripRenderer::new(StripConfig {
            width: 800,
            height: 480,
            strip_height: STRIP_HEIGHT,
            format: PixelFormat::Rgb565Le,
        });
        let mut sink = FramebufferSink::new(800, 480, PixelFormat::Rgb565Le);
        let (clear_rgba, initial_items) = build_hmi_800x480(HmiTelemetry::INITIAL);
        let full = renderer.render_items(&initial_items, clear_rgba, None, &mut sink)?;
        let before = sink.data().to_vec();

        let (clear_u, updated_items) = build_hmi_800x480(HmiTelemetry::UPDATED);
        let partial =
            renderer.render_items(&updated_items, clear_u, Some(HMI_TELEMETRY_RECT), &mut sink)?;

        let savings = 1.0 - (partial.bytes_flushed as f64 / full.bytes_flushed as f64);
        assert!(
            savings > 0.70,
            "expected >70% dirty-rect bandwidth savings, got {:.2}%",
            savings * 100.0
        );
        assert!(partial.strips_skipped > 0);
        assert_ne!(before.as_slice(), sink.data());
        Ok(())
    }
}
