//! `forma bake-font`: zero-dependency offline TTF/OTF subset baker emitting standalone `no_std`
//! [`BakedBitmapFont`] tables (`SPEC-V3-04-R3`).
//!
//! Supports TrueType (`glyf`/`loca`) and OpenType CFF v1 (`CFF `, including CID-keyed CJK fonts
//! such as `NotoSansSC-Regular.otf`) with 4x4 supersampled nonzero-winding rasterization.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use clap::Args;

use crate::{CliError, EXIT_IO, EXIT_OK};

/// CLI arguments for `forma bake-font`.
#[derive(Args, Debug, Clone)]
pub struct BakeFontArgs {
    /// Source `.ttf` or `.otf` font path.
    #[arg(long = "font", value_name = "PATH")]
    pub font: PathBuf,
    /// UTF-8 text file containing characters to bake (deduplicated and sorted).
    #[arg(long = "charset", value_name = "PATH")]
    pub charset: PathBuf,
    /// Pixel size (`12` or `16`).
    #[arg(long = "size", value_name = "PX")]
    pub size: u8,
    /// Bits per pixel (`1` for Mono1bpp OLED/e-ink, `4` for grayscale anti-aliased TFT).
    #[arg(long = "bpp", value_name = "BPP")]
    pub bpp: u8,
    /// Rust `pub static` identifier for the emitted `BakedBitmapFont`.
    #[arg(long = "name", value_name = "IDENT")]
    pub name: String,
    /// Output `.rs` file path.
    #[arg(long = "out", value_name = "FILE")]
    pub out: PathBuf,
}

/// Summary metrics reported after baking a bitmap font subset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BakeReport {
    /// Number of unique characters requested from the charset file.
    pub requested_chars: usize,
    /// Number of glyphs successfully baked into the table.
    pub baked_glyphs: usize,
    /// Characters absent from the source font or missing outline data.
    pub missing_chars: Vec<char>,
    /// Approximate Flash footprint of the `BakedGlyph` index table in bytes.
    pub glyph_table_bytes: usize,
    /// Flash footprint of the packed bitmap payload in bytes.
    pub bitmap_data_bytes: usize,
    /// Total Flash footprint (`glyph_table_bytes + bitmap_data_bytes`).
    pub total_flash_bytes: usize,
}

/// Size of one serialized `BakedGlyph` entry (align-padded on 32-bit/64-bit targets: 16 bytes).
const BAKED_GLYPH_SIZE_BYTES: usize = 16;

/// Entry point invoked by `forma bake-font`.
pub fn run_bake_font(args: &BakeFontArgs) -> Result<(String, i32), CliError> {
    validate_args(args)?;
    let font_bytes = fs::read(&args.font).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("failed to read font `{}`: {e}", args.font.display()),
        )
    })?;
    let charset_text = fs::read_to_string(&args.charset).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("failed to read charset `{}`: {e}", args.charset.display()),
        )
    })?;
    let font_label = args
        .font
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("font");
    let (source, report) = bake_font_to_rust(
        &font_bytes,
        font_label,
        &charset_text,
        args.size,
        args.bpp,
        &args.name,
    )?;
    if let Some(parent) = args.out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| {
            CliError::new(
                EXIT_IO,
                format!("failed to create `{}`: {e}", parent.display()),
            )
        })?;
    }
    fs::write(&args.out, source).map_err(|e| {
        CliError::new(
            EXIT_IO,
            format!("failed to write `{}`: {e}", args.out.display()),
        )
    })?;
    let summary = format!(
        "bake-font `{}` -> `{}`: size={}px bpp={} glyphs={}/{} missing={} flash={} B (table={} B + data={} B)\n",
        args.name,
        args.out.display(),
        args.size,
        args.bpp,
        report.baked_glyphs,
        report.requested_chars,
        report.missing_chars.len(),
        report.total_flash_bytes,
        report.glyph_table_bytes,
        report.bitmap_data_bytes,
    );
    Ok((summary, EXIT_OK))
}

fn validate_args(args: &BakeFontArgs) -> Result<(), CliError> {
    if !matches!(args.size, 12 | 16) {
        return Err(CliError::usage(format!(
            "invalid --size `{}`: expected 12 or 16",
            args.size
        )));
    }
    if !matches!(args.bpp, 1 | 4) {
        return Err(CliError::usage(format!(
            "invalid --bpp `{}`: expected 1 or 4",
            args.bpp
        )));
    }
    if !is_valid_rust_ident(&args.name) {
        return Err(CliError::usage(format!(
            "invalid --name `{}`: expected ASCII Rust identifier",
            args.name
        )));
    }
    Ok(())
}

fn is_valid_rust_ident(s: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn",
        "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
        "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe",
        "use", "where", "while", "async", "await", "dyn", "gen", "abstract", "become", "box", "do",
        "final", "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "yield",
    ];
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !KEYWORDS.contains(&s)
}

fn sanitize_doc_label(label: &str) -> String {
    label
        .chars()
        .filter(|&c| !matches!(c, '\r' | '\n') && !c.is_control())
        .collect()
}

/// Core pure function baking a font blob and UTF-8 charset into standalone `no_std` Rust source.
pub fn bake_font_to_rust(
    font_bytes: &[u8],
    font_label: &str,
    charset_text: &str,
    size_px: u8,
    bpp: u8,
    ident: &str,
) -> Result<(String, BakeReport), CliError> {
    if !matches!(size_px, 12 | 16) {
        return Err(CliError::usage(format!(
            "invalid --size `{size_px}`: expected 12 or 16"
        )));
    }
    if !matches!(bpp, 1 | 4) {
        return Err(CliError::usage(format!(
            "invalid --bpp `{bpp}`: expected 1 or 4"
        )));
    }
    if !is_valid_rust_ident(ident) {
        return Err(CliError::usage(format!(
            "invalid --name `{ident}`: expected ASCII Rust identifier"
        )));
    }

    let font = ParsedFont::parse(font_bytes)
        .map_err(|msg| CliError::new(EXIT_IO, format!("unsupported/corrupt font: {msg}")))?;

    let mut unique_chars = BTreeSet::new();
    for ch in charset_text.chars() {
        if !matches!(ch, '\r' | '\n') {
            unique_chars.insert(ch);
        }
    }

    let scale = f32::from(size_px) / f32::from(font.units_per_em.max(1));
    let ascent_px = ((f32::from(font.ascent) * scale).round()).clamp(-127.0, 127.0) as i8;
    let descent_px = ((f32::from(font.descent) * scale).round()).clamp(-127.0, 127.0) as i8;
    let line_height_px = (f32::from(ascent_px) - f32::from(descent_px))
        .round()
        .max(f32::from(size_px))
        .clamp(1.0, 255.0) as u8;

    let mut baked = Vec::new();
    let mut bitmap_data = Vec::new();
    let mut missing_chars = Vec::new();

    for ch in &unique_chars {
        let Some(gid) = font.glyph_id(*ch) else {
            missing_chars.push(*ch);
            continue;
        };
        let advance_units = font.advance_width(gid);
        let advance_x = (f32::from(advance_units) * scale).round().clamp(0.0, 255.0) as u8;
        let contours = font.glyph_contours(gid).unwrap_or_default();
        if contours.is_empty() && !ch.is_whitespace() {
            missing_chars.push(*ch);
            continue;
        }
        let glyph = rasterize_glyph(&contours, scale, f32::from(font.ascent), bpp);
        let data_offset = u32::try_from(bitmap_data.len()).map_err(|_| {
            CliError::new(EXIT_IO, "baked bitmap payload exceeds 4 GiB offset limit")
        })?;
        let data_len = u16::try_from(glyph.data.len())
            .map_err(|_| CliError::new(EXIT_IO, "single glyph bitmap exceeds 65535 bytes"))?;
        bitmap_data.extend_from_slice(&glyph.data);
        baked.push(EncodedGlyph {
            codepoint: *ch,
            width: glyph.width,
            height: glyph.height,
            x_offset: glyph.x_offset,
            y_offset: glyph.y_offset,
            advance_x,
            data_offset,
            data_len,
        });
    }

    let glyph_table_bytes = baked.len().saturating_mul(BAKED_GLYPH_SIZE_BYTES);
    let bitmap_data_bytes = bitmap_data.len();
    let total_flash_bytes = glyph_table_bytes.saturating_add(bitmap_data_bytes);

    let report = BakeReport {
        requested_chars: unique_chars.len(),
        baked_glyphs: baked.len(),
        missing_chars,
        glyph_table_bytes,
        bitmap_data_bytes,
        total_flash_bytes,
    };
    let source = emit_rust_module(
        &EmitSpec {
            font_label,
            size_px,
            bpp,
            ident,
            ascent: ascent_px,
            descent: descent_px,
            line_height: line_height_px,
        },
        &baked,
        &bitmap_data,
        &report,
    );
    Ok((source, report))
}

struct EmitSpec<'a> {
    font_label: &'a str,
    size_px: u8,
    bpp: u8,
    ident: &'a str,
    ascent: i8,
    descent: i8,
    line_height: u8,
}

#[derive(Clone, Debug)]
struct EncodedGlyph {
    codepoint: char,
    width: u8,
    height: u8,
    x_offset: i8,
    y_offset: i8,
    advance_x: u8,
    data_offset: u32,
    data_len: u16,
}

#[derive(Clone, Debug)]
struct RasterGlyph {
    width: u8,
    height: u8,
    x_offset: i8,
    y_offset: i8,
    data: Vec<u8>,
}

fn emit_rust_module(
    spec: &EmitSpec<'_>,
    glyphs: &[EncodedGlyph],
    bitmap_data: &[u8],
    report: &BakeReport,
) -> String {
    let EmitSpec {
        font_label,
        size_px,
        bpp,
        ident,
        ascent,
        descent,
        line_height,
    } = *spec;
    let safe_label = sanitize_doc_label(font_label);
    let mut out = String::new();
    let _ = writeln!(out, "//! Generated by `forma bake-font` — DO NOT EDIT.");
    let _ = writeln!(
        out,
        "//! Source font: `{safe_label}` | size={size_px}px | bpp={bpp}"
    );
    let _ = writeln!(
        out,
        "//! Glyphs: {}/{} baked ({} missing) | Flash: {} B (table {} B + bitmap {} B)",
        report.baked_glyphs,
        report.requested_chars,
        report.missing_chars.len(),
        report.total_flash_bytes,
        report.glyph_table_bytes,
        report.bitmap_data_bytes
    );
    let _ = writeln!(out, "#![no_std]");
    let _ = writeln!(out, "#![forbid(unsafe_code)]");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Read-only embedded bitmap font contract (standalone `no_std`, zero alloc)."
    );
    let _ = writeln!(out, "pub trait BitmapFont {{");
    let _ = writeln!(out, "    /// Nominal pixel size.");
    let _ = writeln!(out, "    fn size_px(&self) -> u8;");
    let _ = writeln!(out, "    /// Bits per pixel (`1` or `4`).");
    let _ = writeln!(out, "    fn bpp(&self) -> u8;");
    let _ = writeln!(out, "    /// Line height in pixels.");
    let _ = writeln!(out, "    fn line_height(&self) -> u8;");
    let _ = writeln!(
        out,
        "    /// Looks up a glyph by Unicode scalar value (`None` when absent)."
    );
    let _ = writeln!(out, "    fn glyph(&self, ch: char) -> Option<BakedGlyph>;");
    let _ = writeln!(
        out,
        "    /// Returns packed bitmap bytes for a glyph entry."
    );
    let _ = writeln!(
        out,
        "    fn glyph_data(&self, glyph: &BakedGlyph) -> &'static [u8];"
    );
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Metadata entry for one pre-baked glyph (sorted by `codepoint`)."
    );
    let _ = writeln!(out, "#[derive(Clone, Copy, Debug, PartialEq, Eq)]");
    let _ = writeln!(out, "pub struct BakedGlyph {{");
    let _ = writeln!(out, "    /// Unicode scalar value.");
    let _ = writeln!(out, "    pub codepoint: char,");
    let _ = writeln!(out, "    /// Bitmap width in pixels.");
    let _ = writeln!(out, "    pub width: u8,");
    let _ = writeln!(out, "    /// Bitmap height in pixels.");
    let _ = writeln!(out, "    pub height: u8,");
    let _ = writeln!(out, "    /// Horizontal draw offset from pen origin (px).");
    let _ = writeln!(out, "    pub x_offset: i8,");
    let _ = writeln!(
        out,
        "    /// Vertical draw offset from top of line box (px)."
    );
    let _ = writeln!(out, "    pub y_offset: i8,");
    let _ = writeln!(out, "    /// Horizontal pen advance (px).");
    let _ = writeln!(out, "    pub advance_x: u8,");
    let _ = writeln!(out, "    /// Byte offset inside `bitmap_data`.");
    let _ = writeln!(out, "    pub data_offset: u32,");
    let _ = writeln!(out, "    /// Byte length inside `bitmap_data`.");
    let _ = writeln!(out, "    pub data_len: u16,");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Static `no_std` bitmap font subset with O(log N) binary-search lookup."
    );
    let _ = writeln!(out, "#[derive(Clone, Copy, Debug)]");
    let _ = writeln!(out, "pub struct BakedBitmapFont {{");
    let _ = writeln!(out, "    /// Nominal pixel size.");
    let _ = writeln!(out, "    pub size_px: u8,");
    let _ = writeln!(out, "    /// Bits per pixel (`1` or `4`).");
    let _ = writeln!(out, "    pub bpp: u8,");
    let _ = writeln!(out, "    /// Font ascent in pixels.");
    let _ = writeln!(out, "    pub ascent: i8,");
    let _ = writeln!(out, "    /// Font descent in pixels.");
    let _ = writeln!(out, "    pub descent: i8,");
    let _ = writeln!(out, "    /// Line height in pixels.");
    let _ = writeln!(out, "    pub line_height: u8,");
    let _ = writeln!(out, "    /// Sorted glyph metadata table.");
    let _ = writeln!(out, "    pub glyphs: &'static [BakedGlyph],");
    let _ = writeln!(out, "    /// Packed row-major glyph bitmap bytes.");
    let _ = writeln!(out, "    pub bitmap_data: &'static [u8],");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl BakedBitmapFont {{");
    let _ = writeln!(
        out,
        "    /// Returns glyph coverage alpha in `0..=255` at `(x, y)`."
    );
    let _ = writeln!(out, "    #[must_use]");
    let _ = writeln!(
        out,
        "    pub fn pixel_alpha(&self, glyph: &BakedGlyph, x: u8, y: u8) -> u8 {{"
    );
    let _ = writeln!(out, "        if x >= glyph.width || y >= glyph.height {{");
    let _ = writeln!(out, "            return 0;");
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "        let data = self.glyph_data(glyph);");
    let _ = writeln!(out, "        if self.bpp == 1 {{");
    let _ = writeln!(
        out,
        "            let row_bytes = (glyph.width as usize).div_ceil(8);"
    );
    let _ = writeln!(
        out,
        "            let byte_idx = y as usize * row_bytes + (x as usize / 8);"
    );
    let _ = writeln!(out, "            let bit = 7 - (x % 8);");
    let _ = writeln!(out, "            match data.get(byte_idx) {{");
    let _ = writeln!(
        out,
        "                Some(&b) if ((b >> bit) & 1) != 0 => 255,"
    );
    let _ = writeln!(out, "                _ => 0,");
    let _ = writeln!(out, "            }}");
    let _ = writeln!(out, "        }} else {{");
    let _ = writeln!(
        out,
        "            let row_bytes = (glyph.width as usize).div_ceil(2);"
    );
    let _ = writeln!(
        out,
        "            let byte_idx = y as usize * row_bytes + (x as usize / 2);"
    );
    let _ = writeln!(out, "            match data.get(byte_idx) {{");
    let _ = writeln!(out, "                Some(&b) => {{");
    let _ = writeln!(
        out,
        "                    let nib = if x % 2 == 0 {{ b >> 4 }} else {{ b & 0x0F }};"
    );
    let _ = writeln!(out, "                    nib.saturating_mul(17)");
    let _ = writeln!(out, "                }}");
    let _ = writeln!(out, "                None => 0,");
    let _ = writeln!(out, "            }}");
    let _ = writeln!(out, "        }}");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "    /// Approximate Flash footprint in bytes (`glyphs + bitmap_data`)."
    );
    let _ = writeln!(out, "    #[must_use]");
    let _ = writeln!(out, "    pub const fn flash_bytes(&self) -> usize {{");
    let _ = writeln!(
        out,
        "        core::mem::size_of_val(self.glyphs) + self.bitmap_data.len()"
    );
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(out, "impl BitmapFont for BakedBitmapFont {{");
    let _ = writeln!(out, "    fn size_px(&self) -> u8 {{ self.size_px }}");
    let _ = writeln!(out, "    fn bpp(&self) -> u8 {{ self.bpp }}");
    let _ = writeln!(
        out,
        "    fn line_height(&self) -> u8 {{ self.line_height }}"
    );
    let _ = writeln!(
        out,
        "    fn glyph(&self, ch: char) -> Option<BakedGlyph> {{"
    );
    let _ = writeln!(
        out,
        "        let idx = self.glyphs.binary_search_by_key(&ch, |g| g.codepoint).ok()?;"
    );
    let _ = writeln!(out, "        self.glyphs.get(idx).copied()");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(
        out,
        "    fn glyph_data(&self, glyph: &BakedGlyph) -> &'static [u8] {{"
    );
    let _ = writeln!(out, "        let start = glyph.data_offset as usize;");
    let _ = writeln!(
        out,
        "        let end = start.saturating_add(glyph.data_len as usize);"
    );
    let _ = writeln!(
        out,
        "        self.bitmap_data.get(start..end).unwrap_or(&[])"
    );
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "const {ident}_GLYPHS: [BakedGlyph; {}] = [",
        glyphs.len()
    );
    for g in glyphs {
        let _ = writeln!(
            out,
            "    BakedGlyph {{ codepoint: '\\u{{{:X}}}', width: {}, height: {}, x_offset: {}, y_offset: {}, advance_x: {}, data_offset: {}, data_len: {} }},",
            g.codepoint as u32,
            g.width,
            g.height,
            g.x_offset,
            g.y_offset,
            g.advance_x,
            g.data_offset,
            g.data_len,
        );
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(out, "const {ident}_DATA: [u8; {}] = [", bitmap_data.len());
    for chunk in bitmap_data.chunks(16) {
        out.push_str("    ");
        for b in chunk {
            let _ = write!(out, "0x{b:02X}, ");
        }
        out.push('\n');
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(out, "/// Baked static bitmap font `{ident}`.");
    let _ = writeln!(
        out,
        "pub static {ident}: BakedBitmapFont = BakedBitmapFont {{"
    );
    let _ = writeln!(out, "    size_px: {size_px},");
    let _ = writeln!(out, "    bpp: {bpp},");
    let _ = writeln!(out, "    ascent: {ascent},");
    let _ = writeln!(out, "    descent: {descent},");
    let _ = writeln!(out, "    line_height: {line_height},");
    let _ = writeln!(out, "    glyphs: &{ident}_GLYPHS,");
    let _ = writeln!(out, "    bitmap_data: &{ident}_DATA,");
    let _ = writeln!(out, "}};");
    out
}

/// 4x4 supersampled nonzero-winding scanline rasterizer.
fn rasterize_glyph(contours: &[Vec<(f32, f32)>], scale: f32, ascent: f32, bpp: u8) -> RasterGlyph {
    if contours.is_empty() {
        return RasterGlyph {
            width: 0,
            height: 0,
            x_offset: 0,
            y_offset: 0,
            data: Vec::new(),
        };
    }
    let mut scaled: Vec<Vec<(f32, f32)>> = Vec::with_capacity(contours.len());
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for c in contours {
        if c.len() < 3 {
            continue;
        }
        let pts: Vec<(f32, f32)> = c
            .iter()
            .map(|&(x, y)| {
                let sx = x * scale;
                let sy = (ascent - y) * scale;
                if sx < min_x {
                    min_x = sx;
                }
                if sx > max_x {
                    max_x = sx;
                }
                if sy < min_y {
                    min_y = sy;
                }
                if sy > max_y {
                    max_y = sy;
                }
                (sx, sy)
            })
            .collect();
        scaled.push(pts);
    }
    if scaled.is_empty()
        || !min_x.is_finite()
        || !min_y.is_finite()
        || !max_x.is_finite()
        || !max_y.is_finite()
    {
        return RasterGlyph {
            width: 0,
            height: 0,
            x_offset: 0,
            y_offset: 0,
            data: Vec::new(),
        };
    }
    let x0 = (min_x.floor() as i64).clamp(-32_768, 32_767);
    let y0 = (min_y.floor() as i64).clamp(-32_768, 32_767);
    let x1 = (max_x.ceil() as i64).clamp(-32_768, 32_767);
    let y1 = (max_y.ceil() as i64).clamp(-32_768, 32_767);
    let w = x1.saturating_sub(x0).clamp(1, 255) as u8;
    let h = y1.saturating_sub(y0).clamp(1, 255) as u8;
    let x_offset = x0.clamp(-127, 127) as i8;
    let y_offset = y0.clamp(-127, 127) as i8;
    let x0 = x0 as i32;
    let y0 = y0 as i32;

    let mut edges: Vec<(f32, f32, f32, f32)> = Vec::new();
    for c in &scaled {
        let n = c.len();
        for i in 0..n {
            let p0 = c[i];
            let p1 = c[(i + 1) % n];
            if (p0.1 - p1.1).abs() > 1e-6 {
                edges.push((p0.0, p0.1, p1.0, p1.1));
            }
        }
    }

    let sub_offs = [0.125_f32, 0.375, 0.625, 0.875];
    let row_bytes = if bpp == 1 {
        (w as usize).div_ceil(8)
    } else {
        (w as usize).div_ceil(2)
    };
    let mut data = vec![0u8; row_bytes * h as usize];
    let mut hits: Vec<(f32, i32)> = Vec::with_capacity(32);

    for py in 0..h {
        let row_start = py as usize * row_bytes;
        let mut cov = vec![0u8; w as usize];
        for &sy_off in &sub_offs {
            let scan_y = (y0 + i32::from(py)) as f32 + sy_off;
            hits.clear();
            for &(ex0, ey0, ex1, ey1) in &edges {
                let (min_ey, max_ey, dir) = if ey0 < ey1 {
                    (ey0, ey1, 1i32)
                } else {
                    (ey1, ey0, -1i32)
                };
                if scan_y >= min_ey && scan_y < max_ey {
                    let t = (scan_y - ey0) / (ey1 - ey0);
                    hits.push((ex0 + t * (ex1 - ex0), dir));
                }
            }
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            for px in 0..w {
                let base_x = (x0 + i32::from(px)) as f32;
                let mut winding = 0i32;
                let mut hidx = 0usize;
                for &sx_off in &sub_offs {
                    let sx = base_x + sx_off;
                    while hidx < hits.len() && hits[hidx].0 <= sx {
                        winding += hits[hidx].1;
                        hidx += 1;
                    }
                    if winding != 0 {
                        cov[px as usize] = cov[px as usize].saturating_add(1);
                    }
                }
            }
        }
        if bpp == 1 {
            for px in 0..w {
                if cov[px as usize] >= 8 {
                    let byte_idx = row_start + (px as usize / 8);
                    data[byte_idx] |= 1u8 << (7 - (px % 8));
                }
            }
        } else {
            for px in 0..w {
                let level = ((u16::from(cov[px as usize]) * 15 + 8) / 16).min(15) as u8;
                let byte_idx = row_start + (px as usize / 2);
                if px % 2 == 0 {
                    data[byte_idx] |= level << 4;
                } else {
                    data[byte_idx] |= level;
                }
            }
        }
    }

    RasterGlyph {
        width: w,
        height: h,
        x_offset,
        y_offset,
        data,
    }
}

// ---------------------------------------------------------------------------
// Zero-dependency SFNT / cmap / TrueType glyf / OpenType CFF v1 parser
// ---------------------------------------------------------------------------

enum OutlineSource<'a> {
    TrueType {
        glyf: &'a [u8],
        loca: &'a [u8],
        long_loca: bool,
    },
    Cff(CffFont<'a>),
}

struct ParsedFont<'a> {
    units_per_em: u16,
    ascent: i16,
    descent: i16,
    num_glyphs: u16,
    num_hmetrics: u16,
    hmtx: &'a [u8],
    cmap_subtable: &'a [u8],
    cmap_format: u16,
    outlines: OutlineSource<'a>,
}

impl<'a> ParsedFont<'a> {
    fn parse(data: &'a [u8]) -> Result<Self, &'static str> {
        let sfnt = rd_u32(data, 0).ok_or("font too short")?;
        let num_tables = rd_u16(data, 4).ok_or("missing table count")?;
        let table = |want: &[u8; 4]| -> Option<&'a [u8]> {
            for i in 0..usize::from(num_tables) {
                let rec = 12 + i * 16;
                if data.get(rec..rec + 4) == Some(want.as_slice()) {
                    let off = rd_u32(data, rec + 8)? as usize;
                    let len = rd_u32(data, rec + 12)? as usize;
                    return data.get(off..off.checked_add(len)?);
                }
            }
            None
        };

        let head = table(b"head").ok_or("missing head table")?;
        let hhea = table(b"hhea").ok_or("missing hhea table")?;
        let maxp = table(b"maxp").ok_or("missing maxp table")?;
        let hmtx = table(b"hmtx").ok_or("missing hmtx table")?;
        let cmap = table(b"cmap").ok_or("missing cmap table")?;

        let units_per_em = rd_u16(head, 18).ok_or("head unitsPerEm")?;
        let long_loca = rd_i16(head, 50).ok_or("head indexToLocFormat")? != 0;
        let ascent = rd_i16(hhea, 4).ok_or("hhea ascender")?;
        let descent = rd_i16(hhea, 6).ok_or("hhea descender")?;
        let num_hmetrics = rd_u16(hhea, 34).ok_or("hhea numberOfHMetrics")?;
        let num_glyphs = rd_u16(maxp, 4).ok_or("maxp numGlyphs")?;
        let (cmap_subtable, cmap_format) = select_cmap_subtable(cmap).ok_or("no cmap fmt 4/12")?;

        let outlines = if sfnt == 0x4F54_544F {
            let cff_bytes = table(b"CFF ").ok_or("missing CFF table")?;
            OutlineSource::Cff(CffFont::parse(cff_bytes)?)
        } else {
            let glyf = table(b"glyf").ok_or("missing glyf table")?;
            let loca = table(b"loca").ok_or("missing loca table")?;
            OutlineSource::TrueType {
                glyf,
                loca,
                long_loca,
            }
        };

        Ok(Self {
            units_per_em,
            ascent,
            descent,
            num_glyphs,
            num_hmetrics,
            hmtx,
            cmap_subtable,
            cmap_format,
            outlines,
        })
    }

    fn glyph_id(&self, ch: char) -> Option<u16> {
        let cp = ch as u32;
        let gid = match self.cmap_format {
            4 => cmap_lookup_fmt4(self.cmap_subtable, cp)?,
            12 => cmap_lookup_fmt12(self.cmap_subtable, cp)?,
            _ => return None,
        };
        if gid == 0 || gid >= self.num_glyphs {
            None
        } else {
            Some(gid)
        }
    }

    fn advance_width(&self, gid: u16) -> u16 {
        let idx = if self.num_hmetrics == 0 {
            return 0;
        } else {
            gid.min(self.num_hmetrics - 1) as usize
        };
        rd_u16(self.hmtx, idx * 4).unwrap_or(0)
    }

    fn glyph_contours(&self, gid: u16) -> Option<Vec<Vec<(f32, f32)>>> {
        match &self.outlines {
            OutlineSource::TrueType {
                glyf,
                loca,
                long_loca,
            } => {
                let mut fuel = MAX_TTF_COMPONENTS;
                ttf_glyph_contours(glyf, loca, *long_loca, gid, 0, &mut fuel)
            }
            OutlineSource::Cff(cff) => cff.glyph_contours(gid),
        }
    }
}

fn select_cmap_subtable(cmap: &[u8]) -> Option<(&[u8], u16)> {
    let n = rd_u16(cmap, 2)?;
    let mut best_fmt4: Option<&[u8]> = None;
    for i in 0..usize::from(n) {
        let rec = 4 + i * 8;
        let pid = rd_u16(cmap, rec)?;
        let eid = rd_u16(cmap, rec + 2)?;
        let off = rd_u32(cmap, rec + 4)? as usize;
        let sub = cmap.get(off..)?;
        let fmt = rd_u16(sub, 0)?;
        let unicode = pid == 0 || (pid == 3 && (eid == 1 || eid == 10));
        if !unicode {
            continue;
        }
        if fmt == 12 {
            return Some((sub, 12));
        }
        if fmt == 4 && best_fmt4.is_none() {
            best_fmt4 = Some(sub);
        }
    }
    best_fmt4.map(|s| (s, 4))
}

fn cmap_lookup_fmt4(sub: &[u8], cp: u32) -> Option<u16> {
    if cp > 0xFFFF {
        return None;
    }
    let code = cp as u16;
    let seg_count = (rd_u16(sub, 6)? / 2) as usize;
    let end_base = 14;
    let start_base = end_base + seg_count * 2 + 2;
    let delta_base = start_base + seg_count * 2;
    let range_base = delta_base + seg_count * 2;
    for i in 0..seg_count {
        let end = rd_u16(sub, end_base + i * 2)?;
        if code > end {
            continue;
        }
        let start = rd_u16(sub, start_base + i * 2)?;
        if code < start {
            return None;
        }
        let delta = rd_i16(sub, delta_base + i * 2)?;
        let ro_off = range_base + i * 2;
        let ro = rd_u16(sub, ro_off)?;
        if ro == 0 {
            return Some((code as i32 + i32::from(delta)) as u16);
        }
        let glyph_off = ro_off + usize::from(ro) + usize::from(code - start) * 2;
        let raw = rd_u16(sub, glyph_off)?;
        if raw == 0 {
            return None;
        }
        return Some((raw as i32 + i32::from(delta)) as u16);
    }
    None
}

fn cmap_lookup_fmt12(sub: &[u8], cp: u32) -> Option<u16> {
    let n_groups = rd_u32(sub, 12)? as usize;
    for i in 0..n_groups {
        let off = 16 + i * 12;
        let start = rd_u32(sub, off)?;
        let end = rd_u32(sub, off + 4)?;
        if cp < start {
            return None;
        }
        if cp <= end {
            let start_gid = rd_u32(sub, off + 8)?;
            let delta = cp.checked_sub(start)?;
            return u16::try_from(start_gid.checked_add(delta)?).ok();
        }
    }
    None
}

fn ttf_glyph_slice<'a>(glyf: &'a [u8], loca: &[u8], long_loca: bool, gid: u16) -> Option<&'a [u8]> {
    let idx = usize::from(gid);
    let (start, end) = if long_loca {
        (
            rd_u32(loca, idx * 4)? as usize,
            rd_u32(loca, (idx + 1) * 4)? as usize,
        )
    } else {
        (
            usize::from(rd_u16(loca, idx * 2)?) * 2,
            usize::from(rd_u16(loca, (idx + 1) * 2)?) * 2,
        )
    };
    if end <= start {
        return None;
    }
    glyf.get(start..end)
}

const MAX_TTF_COMPONENTS: u32 = 64;
const MAX_TYPE2_STEPS: u32 = 8_192;

fn ttf_glyph_contours(
    glyf: &[u8],
    loca: &[u8],
    long_loca: bool,
    gid: u16,
    depth: u8,
    fuel: &mut u32,
) -> Option<Vec<Vec<(f32, f32)>>> {
    if depth > 8 || *fuel == 0 {
        return None;
    }
    *fuel -= 1;
    let data = ttf_glyph_slice(glyf, loca, long_loca, gid)?;
    let num_contours = rd_i16(data, 0)?;
    if num_contours == 0 {
        return Some(Vec::new());
    }
    if num_contours > 0 {
        ttf_simple_glyph(data, num_contours as usize)
    } else {
        ttf_compound_glyph(data, glyf, loca, long_loca, depth + 1, fuel)
    }
}

fn ttf_simple_glyph(data: &[u8], num_contours: usize) -> Option<Vec<Vec<(f32, f32)>>> {
    let mut end_pts = Vec::with_capacity(num_contours);
    for i in 0..num_contours {
        end_pts.push(rd_u16(data, 10 + i * 2)? as usize);
    }
    let n_pts = end_pts.last().copied()? + 1;
    let ins_off = 10 + num_contours * 2;
    let ins_len = rd_u16(data, ins_off)? as usize;
    let mut pos = ins_off + 2 + ins_len;

    let mut flags = Vec::with_capacity(n_pts);
    while flags.len() < n_pts {
        let f = *data.get(pos)?;
        pos += 1;
        flags.push(f);
        if (f & 0x08) != 0 {
            let rep = *data.get(pos)? as usize;
            pos += 1;
            for _ in 0..rep {
                if flags.len() < n_pts {
                    flags.push(f);
                }
            }
        }
    }

    let mut xs = Vec::with_capacity(n_pts);
    let mut x = 0i32;
    for &f in &flags {
        let short = (f & 0x02) != 0;
        let same_or_pos = (f & 0x10) != 0;
        let dx = if short {
            let v = i32::from(*data.get(pos)?);
            pos += 1;
            if same_or_pos { v } else { -v }
        } else if same_or_pos {
            0
        } else {
            let v = i32::from(rd_i16(data, pos)?);
            pos += 2;
            v
        };
        x += dx;
        xs.push(x as f32);
    }

    let mut ys = Vec::with_capacity(n_pts);
    let mut y = 0i32;
    for &f in &flags {
        let short = (f & 0x04) != 0;
        let same_or_pos = (f & 0x20) != 0;
        let dy = if short {
            let v = i32::from(*data.get(pos)?);
            pos += 1;
            if same_or_pos { v } else { -v }
        } else if same_or_pos {
            0
        } else {
            let v = i32::from(rd_i16(data, pos)?);
            pos += 2;
            v
        };
        y += dy;
        ys.push(y as f32);
    }

    let mut contours = Vec::with_capacity(num_contours);
    let mut start = 0usize;
    for end in end_pts {
        if end < start || end >= n_pts {
            return None;
        }
        let raw: Vec<(f32, f32, bool)> = (start..=end)
            .map(|i| (xs[i], ys[i], (flags[i] & 0x01) != 0))
            .collect();
        contours.push(expand_ttf_contour(&raw));
        start = end + 1;
    }
    Some(contours)
}

fn expand_ttf_contour(raw: &[(f32, f32, bool)]) -> Vec<(f32, f32)> {
    let n = raw.len();
    if n == 0 {
        return Vec::new();
    }
    let first = if raw[0].2 {
        (raw[0].0, raw[0].1)
    } else if raw[n - 1].2 {
        (raw[n - 1].0, raw[n - 1].1)
    } else {
        (
            (raw[0].0 + raw[n - 1].0) * 0.5,
            (raw[0].1 + raw[n - 1].1) * 0.5,
        )
    };
    let mut out = Vec::with_capacity(n * 2);
    out.push(first);
    let mut cur = first;
    let mut i = usize::from(raw[0].2);
    while i < n {
        let p = raw[i];
        if p.2 {
            cur = (p.0, p.1);
            out.push(cur);
            i += 1;
        } else {
            let next = raw[(i + 1) % n];
            let end = if next.2 {
                i += 2;
                (next.0, next.1)
            } else {
                i += 1;
                ((p.0 + next.0) * 0.5, (p.1 + next.1) * 0.5)
            };
            flatten_quad(&mut out, cur, (p.0, p.1), end);
            cur = end;
        }
    }
    if i == n && !raw[0].2 && !raw[n - 1].2 {
        let last = raw[n - 1];
        flatten_quad(&mut out, cur, (last.0, last.1), first);
    }
    out
}

fn ttf_compound_glyph(
    data: &[u8],
    glyf: &[u8],
    loca: &[u8],
    long_loca: bool,
    depth: u8,
    fuel: &mut u32,
) -> Option<Vec<Vec<(f32, f32)>>> {
    let mut pos = 10usize;
    let mut all = Vec::new();
    loop {
        let flags = rd_u16(data, pos)?;
        let comp_gid = rd_u16(data, pos + 2)?;
        pos += 4;
        let (arg1, arg2) = if (flags & 0x0001) != 0 {
            let a = f32::from(rd_i16(data, pos)?);
            let b = f32::from(rd_i16(data, pos + 2)?);
            pos += 4;
            (a, b)
        } else {
            let a = f32::from(*data.get(pos)? as i8);
            let b = f32::from(*data.get(pos + 1)? as i8);
            pos += 2;
            (a, b)
        };
        let (tx, ty) = if (flags & 0x0002) != 0 {
            (arg1, arg2)
        } else {
            (0.0, 0.0)
        };
        let (mut m00, mut m01, mut m10, mut m11) = (1.0_f32, 0.0_f32, 0.0_f32, 1.0_f32);
        if (flags & 0x0008) != 0 {
            let s = f32::from(rd_i16(data, pos)?) / 16384.0;
            pos += 2;
            m00 = s;
            m11 = s;
        } else if (flags & 0x0040) != 0 {
            m00 = f32::from(rd_i16(data, pos)?) / 16384.0;
            m11 = f32::from(rd_i16(data, pos + 2)?) / 16384.0;
            pos += 4;
        } else if (flags & 0x0080) != 0 {
            m00 = f32::from(rd_i16(data, pos)?) / 16384.0;
            m10 = f32::from(rd_i16(data, pos + 2)?) / 16384.0;
            m01 = f32::from(rd_i16(data, pos + 4)?) / 16384.0;
            m11 = f32::from(rd_i16(data, pos + 6)?) / 16384.0;
            pos += 8;
        }
        if let Some(sub) = ttf_glyph_contours(glyf, loca, long_loca, comp_gid, depth, fuel) {
            for contour in sub {
                all.push(
                    contour
                        .into_iter()
                        .map(|(x, y)| (m00 * x + m01 * y + tx, m10 * x + m11 * y + ty))
                        .collect(),
                );
            }
        }
        if (flags & 0x0020) == 0 {
            break;
        }
    }
    Some(all)
}

// --- OpenType CFF v1 (including CID-keyed CJK fonts) ---

struct CffIndex<'a> {
    data: &'a [u8],
    count: usize,
    off_size: usize,
    offsets_start: usize,
    data_start: usize,
    end: usize,
}

impl<'a> CffIndex<'a> {
    fn parse(data: &'a [u8], start: usize) -> Option<Self> {
        let count = rd_u16(data, start)? as usize;
        if count == 0 {
            return Some(Self {
                data,
                count: 0,
                off_size: 0,
                offsets_start: start + 2,
                data_start: start + 2,
                end: start + 2,
            });
        }
        let off_size = *data.get(start.checked_add(2)?)? as usize;
        if !(1..=4).contains(&off_size) {
            return None;
        }
        let offsets_start = start.checked_add(3)?;
        let table_bytes = count.checked_add(1)?.checked_mul(off_size)?;
        let data_start = offsets_start.checked_add(table_bytes)?;
        let last_off_pos = offsets_start.checked_add(count.checked_mul(off_size)?)?;
        let last_off = read_cff_off(data, last_off_pos, off_size)?;
        let end = data_start.checked_add(last_off.checked_sub(1)?)?;
        if end > data.len() {
            return None;
        }
        Some(Self {
            data,
            count,
            off_size,
            offsets_start,
            data_start,
            end,
        })
    }

    fn get(&self, idx: usize) -> Option<&'a [u8]> {
        if idx >= self.count {
            return None;
        }
        let a = read_cff_off(
            self.data,
            self.offsets_start + idx * self.off_size,
            self.off_size,
        )?;
        let b = read_cff_off(
            self.data,
            self.offsets_start + (idx + 1) * self.off_size,
            self.off_size,
        )?;
        let s = self.data_start.checked_add(a.checked_sub(1)?)?;
        let e = self.data_start.checked_add(b.checked_sub(1)?)?;
        self.data.get(s..e)
    }
}

fn read_cff_off(data: &[u8], pos: usize, off_size: usize) -> Option<usize> {
    let mut val = 0usize;
    for i in 0..off_size {
        val = (val << 8) | usize::from(*data.get(pos + i)?);
    }
    Some(val)
}

enum CffFdSelect<'a> {
    Fmt0(&'a [u8]),
    Fmt3 {
        n_ranges: usize,
        ranges: &'a [u8],
        sentinel: u16,
    },
    Single,
}

impl<'a> CffFdSelect<'a> {
    fn parse(cff: &'a [u8], off: usize) -> Option<Self> {
        let fmt = *cff.get(off)?;
        match fmt {
            0 => Some(Self::Fmt0(cff.get(off.checked_add(1)?..)?)),
            3 => {
                let n_ranges = rd_u16(cff, off.checked_add(1)?)? as usize;
                let ranges_start = off.checked_add(3)?;
                let ranges_len = n_ranges.checked_mul(3)?;
                let ranges_end = ranges_start.checked_add(ranges_len)?;
                let ranges = cff.get(ranges_start..ranges_end)?;
                let sentinel = rd_u16(cff, ranges_end)?;
                Some(Self::Fmt3 {
                    n_ranges,
                    ranges,
                    sentinel,
                })
            }
            _ => None,
        }
    }

    fn fd_index(&self, gid: u16) -> usize {
        match self {
            Self::Single => 0,
            Self::Fmt0(bytes) => bytes.get(usize::from(gid)).map_or(0, |&b| usize::from(b)),
            Self::Fmt3 {
                n_ranges,
                ranges,
                sentinel,
            } => {
                if gid >= *sentinel {
                    return 0;
                }
                for i in 0..*n_ranges {
                    let first = rd_u16(ranges, i * 3).unwrap_or(u16::MAX);
                    let next = if i + 1 < *n_ranges {
                        rd_u16(ranges, (i + 1) * 3).unwrap_or(*sentinel)
                    } else {
                        *sentinel
                    };
                    if gid >= first && gid < next {
                        return usize::from(ranges.get(i * 3 + 2).copied().unwrap_or(0));
                    }
                }
                0
            }
        }
    }
}

struct CffFont<'a> {
    charstrings: CffIndex<'a>,
    global_subrs: CffIndex<'a>,
    local_subrs: Vec<Option<CffIndex<'a>>>,
    fd_select: CffFdSelect<'a>,
}

impl<'a> CffFont<'a> {
    fn parse(cff: &'a [u8]) -> Result<Self, &'static str> {
        let major = *cff.first().ok_or("empty CFF")?;
        if major != 1 {
            return Err("only CFF v1 is supported");
        }
        let hdr_size = *cff.get(2).ok_or("CFF hdrSize")? as usize;
        let name_idx = CffIndex::parse(cff, hdr_size).ok_or("CFF Name INDEX")?;
        let top_dict_idx = CffIndex::parse(cff, name_idx.end).ok_or("CFF TopDICT INDEX")?;
        let str_idx = CffIndex::parse(cff, top_dict_idx.end).ok_or("CFF String INDEX")?;
        let global_subrs = CffIndex::parse(cff, str_idx.end).ok_or("CFF GlobalSubr INDEX")?;

        let top_dict = top_dict_idx.get(0).ok_or("CFF missing TopDICT[0]")?;
        let mut charstrings_off = 0usize;
        let mut private_span: Option<(usize, usize)> = None;
        let mut fd_array_off: Option<usize> = None;
        let mut fd_select_off: Option<usize> = None;

        for (op, vals) in parse_cff_dict(top_dict) {
            match op {
                17 => charstrings_off = vals.first().copied().unwrap_or(0.0) as usize,
                18 if vals.len() >= 2 => {
                    private_span = Some((vals[1] as usize, vals[0] as usize));
                }
                0x0C24 => fd_array_off = vals.first().map(|&v| v as usize),
                0x0C25 => fd_select_off = vals.first().map(|&v| v as usize),
                _ => {}
            }
        }
        if charstrings_off == 0 {
            return Err("CFF missing CharStrings offset");
        }
        let charstrings = CffIndex::parse(cff, charstrings_off).ok_or("CFF CharStrings INDEX")?;

        let (local_subrs, fd_select) =
            if let (Some(fa_off), Some(fs_off)) = (fd_array_off, fd_select_off) {
                let fd_array = CffIndex::parse(cff, fa_off).ok_or("CFF FDArray INDEX")?;
                let fd_select = CffFdSelect::parse(cff, fs_off).ok_or("CFF FDSelect")?;
                let mut locals = Vec::with_capacity(fd_array.count);
                for i in 0..fd_array.count {
                    let fd_dict = fd_array.get(i).unwrap_or(&[]);
                    locals.push(extract_private_subrs(cff, fd_dict));
                }
                (locals, fd_select)
            } else {
                let lsub = private_span.and_then(|(off, len)| parse_local_subrs(cff, off, len));
                (vec![lsub], CffFdSelect::Single)
            };

        Ok(Self {
            charstrings,
            global_subrs,
            local_subrs,
            fd_select,
        })
    }

    fn glyph_contours(&self, gid: u16) -> Option<Vec<Vec<(f32, f32)>>> {
        let cs = self.charstrings.get(usize::from(gid))?;
        let fd_idx = self.fd_select.fd_index(gid);
        let local = self.local_subrs.get(fd_idx).and_then(Option::as_ref);
        let mut vm = Type2Vm {
            stack: Vec::with_capacity(64),
            contours: Vec::new(),
            current: Vec::new(),
            x: 0.0,
            y: 0.0,
            n_stems: 0,
            have_width: false,
            fuel: MAX_TYPE2_STEPS,
            global_subrs: &self.global_subrs,
            local_subrs: local,
        };
        let _ = vm.exec(cs, 0);
        vm.finish_contour();
        Some(vm.contours)
    }
}

fn extract_private_subrs<'a>(cff: &'a [u8], fd_dict: &[u8]) -> Option<CffIndex<'a>> {
    for (op, vals) in parse_cff_dict(fd_dict) {
        if op == 18 && vals.len() >= 2 {
            return parse_local_subrs(cff, vals[1] as usize, vals[0] as usize);
        }
    }
    None
}

fn parse_local_subrs<'a>(cff: &'a [u8], priv_off: usize, priv_len: usize) -> Option<CffIndex<'a>> {
    let priv_bytes = cff.get(priv_off..priv_off.checked_add(priv_len)?)?;
    for (op, vals) in parse_cff_dict(priv_bytes) {
        if op == 19 {
            let subr_rel = vals.first().copied()? as usize;
            return CffIndex::parse(cff, priv_off.checked_add(subr_rel)?);
        }
    }
    None
}

fn parse_cff_dict(dict: &[u8]) -> Vec<(u16, Vec<f64>)> {
    let mut entries = Vec::new();
    let mut operands = Vec::new();
    let mut i = 0usize;
    while i < dict.len() {
        let b0 = dict[i];
        if b0 <= 21 {
            i += 1;
            let op = if b0 == 12 {
                let Some(&b1) = dict.get(i) else { break };
                i += 1;
                0x0C00 | u16::from(b1)
            } else {
                u16::from(b0)
            };
            entries.push((op, std::mem::take(&mut operands)));
        } else if b0 == 28 {
            if let Some(v) = rd_i16(dict, i + 1) {
                operands.push(f64::from(v));
            }
            i += 3;
        } else if b0 == 29 {
            if let Some(v) = rd_u32(dict, i + 1) {
                operands.push(f64::from(v as i32));
            }
            i += 5;
        } else if b0 == 30 {
            i += 1;
            let (val, next_i) = parse_cff_real(dict, i);
            operands.push(val);
            i = next_i;
        } else if (32..=246).contains(&b0) {
            operands.push(f64::from(i32::from(b0) - 139));
            i += 1;
        } else if (247..=250).contains(&b0) {
            if let Some(&b1) = dict.get(i + 1) {
                operands.push(f64::from((i32::from(b0) - 247) * 256 + i32::from(b1) + 108));
            }
            i += 2;
        } else if (251..=254).contains(&b0) {
            if let Some(&b1) = dict.get(i + 1) {
                operands.push(f64::from(
                    -((i32::from(b0) - 251) * 256) - i32::from(b1) - 108,
                ));
            }
            i += 2;
        } else {
            i += 1;
        }
    }
    entries
}

fn parse_cff_real(dict: &[u8], mut i: usize) -> (f64, usize) {
    let mut s = String::new();
    while i < dict.len() {
        let byte = dict[i];
        i += 1;
        for nib in [byte >> 4, byte & 0x0F] {
            match nib {
                0..=9 => s.push((b'0' + nib) as char),
                0xA => s.push('.'),
                0xB => s.push('E'),
                0xC => s.push_str("E-"),
                0xE => s.push('-'),
                0xF => return (s.parse::<f64>().unwrap_or(0.0), i),
                _ => {}
            }
        }
    }
    (s.parse::<f64>().unwrap_or(0.0), i)
}

fn subr_bias(count: usize) -> i32 {
    if count < 1240 {
        107
    } else if count < 33_900 {
        1131
    } else {
        32_768
    }
}

struct Type2Vm<'a> {
    stack: Vec<f32>,
    contours: Vec<Vec<(f32, f32)>>,
    current: Vec<(f32, f32)>,
    x: f32,
    y: f32,
    n_stems: usize,
    have_width: bool,
    fuel: u32,
    global_subrs: &'a CffIndex<'a>,
    local_subrs: Option<&'a CffIndex<'a>>,
}

impl<'a> Type2Vm<'a> {
    fn finish_contour(&mut self) {
        if self.current.len() >= 3 {
            self.contours.push(std::mem::take(&mut self.current));
        } else {
            self.current.clear();
        }
    }

    fn strip_optional_width(&mut self, expected_even: bool) {
        if !self.have_width {
            let odd = self.stack.len() % 2 == 1;
            if odd == expected_even && !self.stack.is_empty() {
                self.stack.remove(0);
            }
            self.have_width = true;
        }
    }

    fn move_rel(&mut self, dx: f32, dy: f32) {
        self.finish_contour();
        self.x += dx;
        self.y += dy;
        self.current.push((self.x, self.y));
    }

    fn line_rel(&mut self, dx: f32, dy: f32) {
        self.x += dx;
        self.y += dy;
        self.current.push((self.x, self.y));
    }

    fn curve_rel(&mut self, dx1: f32, dy1: f32, dx2: f32, dy2: f32, dx3: f32, dy3: f32) {
        let p0 = (self.x, self.y);
        let c1 = (p0.0 + dx1, p0.1 + dy1);
        let c2 = (c1.0 + dx2, c1.1 + dy2);
        let p3 = (c2.0 + dx3, c2.1 + dy3);
        flatten_cubic(&mut self.current, p0, c1, c2, p3);
        self.x = p3.0;
        self.y = p3.1;
    }

    fn exec(&mut self, cs: &[u8], depth: u8) -> bool {
        if depth > 10 {
            return true;
        }
        let mut i = 0usize;
        while i < cs.len() {
            if self.fuel == 0 {
                return true;
            }
            self.fuel -= 1;
            let b0 = cs[i];
            i += 1;
            match b0 {
                1 | 3 | 18 | 23 => {
                    self.strip_optional_width(true);
                    self.n_stems += self.stack.len() / 2;
                    self.stack.clear();
                }
                19 | 20 => {
                    self.strip_optional_width(true);
                    self.n_stems += self.stack.len() / 2;
                    self.stack.clear();
                    i = i.saturating_add(self.n_stems.div_ceil(8));
                }
                4 => {
                    self.strip_optional_width(false);
                    if let Some(&dy) = self.stack.first() {
                        self.move_rel(0.0, dy);
                    }
                    self.stack.clear();
                }
                22 => {
                    self.strip_optional_width(false);
                    if let Some(&dx) = self.stack.first() {
                        self.move_rel(dx, 0.0);
                    }
                    self.stack.clear();
                }
                21 => {
                    self.strip_optional_width(true);
                    if self.stack.len() >= 2 {
                        let (dx, dy) = (self.stack[0], self.stack[1]);
                        self.move_rel(dx, dy);
                    }
                    self.stack.clear();
                }
                5 => {
                    let mut idx = 0usize;
                    while idx + 1 < self.stack.len() {
                        self.line_rel(self.stack[idx], self.stack[idx + 1]);
                        idx += 2;
                    }
                    self.stack.clear();
                }
                6 => {
                    let mut horiz = true;
                    for idx in 0..self.stack.len() {
                        let v = self.stack[idx];
                        if horiz {
                            self.line_rel(v, 0.0);
                        } else {
                            self.line_rel(0.0, v);
                        }
                        horiz = !horiz;
                    }
                    self.stack.clear();
                }
                7 => {
                    let mut horiz = false;
                    for idx in 0..self.stack.len() {
                        let v = self.stack[idx];
                        if horiz {
                            self.line_rel(v, 0.0);
                        } else {
                            self.line_rel(0.0, v);
                        }
                        horiz = !horiz;
                    }
                    self.stack.clear();
                }
                8 => {
                    let mut idx = 0usize;
                    while idx + 5 < self.stack.len() {
                        self.curve_rel(
                            self.stack[idx],
                            self.stack[idx + 1],
                            self.stack[idx + 2],
                            self.stack[idx + 3],
                            self.stack[idx + 4],
                            self.stack[idx + 5],
                        );
                        idx += 6;
                    }
                    self.stack.clear();
                }
                24 => {
                    let mut idx = 0usize;
                    while idx + 7 < self.stack.len() {
                        self.curve_rel(
                            self.stack[idx],
                            self.stack[idx + 1],
                            self.stack[idx + 2],
                            self.stack[idx + 3],
                            self.stack[idx + 4],
                            self.stack[idx + 5],
                        );
                        idx += 6;
                    }
                    if idx + 1 < self.stack.len() {
                        self.line_rel(self.stack[idx], self.stack[idx + 1]);
                    }
                    self.stack.clear();
                }
                25 => {
                    let mut idx = 0usize;
                    while idx + 7 < self.stack.len() {
                        self.line_rel(self.stack[idx], self.stack[idx + 1]);
                        idx += 2;
                    }
                    if idx + 5 < self.stack.len() {
                        self.curve_rel(
                            self.stack[idx],
                            self.stack[idx + 1],
                            self.stack[idx + 2],
                            self.stack[idx + 3],
                            self.stack[idx + 4],
                            self.stack[idx + 5],
                        );
                    }
                    self.stack.clear();
                }
                26 => {
                    let mut idx = 0usize;
                    let mut dx1 = if self.stack.len() % 4 == 1 {
                        let v = self.stack[0];
                        idx = 1;
                        v
                    } else {
                        0.0
                    };
                    while idx + 3 < self.stack.len() {
                        self.curve_rel(
                            dx1,
                            self.stack[idx],
                            self.stack[idx + 1],
                            self.stack[idx + 2],
                            0.0,
                            self.stack[idx + 3],
                        );
                        dx1 = 0.0;
                        idx += 4;
                    }
                    self.stack.clear();
                }
                27 => {
                    let mut idx = 0usize;
                    let mut dy1 = if self.stack.len() % 4 == 1 {
                        let v = self.stack[0];
                        idx = 1;
                        v
                    } else {
                        0.0
                    };
                    while idx + 3 < self.stack.len() {
                        self.curve_rel(
                            self.stack[idx],
                            dy1,
                            self.stack[idx + 1],
                            self.stack[idx + 2],
                            self.stack[idx + 3],
                            0.0,
                        );
                        dy1 = 0.0;
                        idx += 4;
                    }
                    self.stack.clear();
                }
                30 | 31 => {
                    let mut horiz = b0 == 31;
                    let mut idx = 0usize;
                    while idx + 3 < self.stack.len() {
                        let last = idx + 5 == self.stack.len();
                        let extra = if last { self.stack[idx + 4] } else { 0.0 };
                        if horiz {
                            self.curve_rel(
                                self.stack[idx],
                                0.0,
                                self.stack[idx + 1],
                                self.stack[idx + 2],
                                extra,
                                self.stack[idx + 3],
                            );
                        } else {
                            self.curve_rel(
                                0.0,
                                self.stack[idx],
                                self.stack[idx + 1],
                                self.stack[idx + 2],
                                self.stack[idx + 3],
                                extra,
                            );
                        }
                        horiz = !horiz;
                        idx += if last { 5 } else { 4 };
                    }
                    self.stack.clear();
                }
                10 => {
                    if let (Some(subr_num), Some(ls)) = (self.stack.pop(), self.local_subrs)
                        && subr_num.is_finite()
                        && let Some(idx) = (subr_num as i64)
                            .checked_add(i64::from(subr_bias(ls.count)))
                            .and_then(|v| usize::try_from(v).ok())
                        && let Some(sub) = ls.get(idx)
                        && self.exec(sub, depth + 1)
                    {
                        return true;
                    }
                }
                29 => {
                    if let Some(subr_num) = self.stack.pop()
                        && subr_num.is_finite()
                        && let Some(idx) = (subr_num as i64)
                            .checked_add(i64::from(subr_bias(self.global_subrs.count)))
                            .and_then(|v| usize::try_from(v).ok())
                        && let Some(sub) = self.global_subrs.get(idx)
                        && self.exec(sub, depth + 1)
                    {
                        return true;
                    }
                }
                11 => return false,
                14 => return true,
                12 => {
                    let Some(&op2) = cs.get(i) else { break };
                    i += 1;
                    match op2 {
                        12 => {
                            if let (Some(b), Some(a)) = (self.stack.pop(), self.stack.pop()) {
                                self.stack.push(if b.abs() > 1e-6 { a / b } else { 0.0 });
                            }
                        }
                        34 if self.stack.len() >= 7 => {
                            let s = self.stack.clone();
                            self.curve_rel(s[0], 0.0, s[1], s[2], s[3], 0.0);
                            self.curve_rel(s[4], 0.0, s[5], -s[2], s[6], 0.0);
                            self.stack.clear();
                        }
                        35 if self.stack.len() >= 12 => {
                            let s = self.stack.clone();
                            self.curve_rel(s[0], s[1], s[2], s[3], s[4], s[5]);
                            self.curve_rel(s[6], s[7], s[8], s[9], s[10], s[11]);
                            self.stack.clear();
                        }
                        36 if self.stack.len() >= 9 => {
                            let s = self.stack.clone();
                            let dy_end = -(s[2] + s[4] + s[7]);
                            self.curve_rel(s[0], 0.0, s[1], s[2], s[3], s[4]);
                            self.curve_rel(s[5], 0.0, s[6], s[7], s[8], dy_end);
                            self.stack.clear();
                        }
                        37 if self.stack.len() >= 11 => {
                            let s = self.stack.clone();
                            let dx_sum = s[0] + s[2] + s[4] + s[6] + s[8];
                            let dy_sum = s[1] + s[3] + s[5] + s[7] + s[9];
                            let (dx6, dy6) = if dx_sum.abs() > dy_sum.abs() {
                                (s[10], -dy_sum)
                            } else {
                                (-dx_sum, s[10])
                            };
                            self.curve_rel(s[0], s[1], s[2], s[3], s[4], s[5]);
                            self.curve_rel(s[6], s[7], s[8], s[9], dx6, dy6);
                            self.stack.clear();
                        }
                        _ => self.stack.clear(),
                    }
                }
                28 => {
                    if let Some(v) = rd_i16(cs, i) {
                        self.push_num(f32::from(v));
                    }
                    i += 2;
                }
                32..=246 => self.push_num((i32::from(b0) - 139) as f32),
                247..=250 => {
                    if let Some(&b1) = cs.get(i) {
                        self.push_num(((i32::from(b0) - 247) * 256 + i32::from(b1) + 108) as f32);
                    }
                    i += 1;
                }
                251..=254 => {
                    if let Some(&b1) = cs.get(i) {
                        self.push_num(
                            (-((i32::from(b0) - 251) * 256) - i32::from(b1) - 108) as f32,
                        );
                    }
                    i += 1;
                }
                255 => {
                    if let Some(raw) = rd_u32(cs, i) {
                        self.push_num((raw as i32) as f32 / 65536.0);
                    }
                    i += 4;
                }
                _ => {}
            }
        }
        false
    }

    fn push_num(&mut self, v: f32) {
        if self.stack.len() < 64 {
            self.stack.push(v);
        }
    }
}

fn flatten_quad(out: &mut Vec<(f32, f32)>, p0: (f32, f32), c1: (f32, f32), p2: (f32, f32)) {
    const STEPS: usize = 8;
    for s in 1..=STEPS {
        let t = s as f32 / STEPS as f32;
        let mt = 1.0 - t;
        out.push((
            mt * mt * p0.0 + 2.0 * mt * t * c1.0 + t * t * p2.0,
            mt * mt * p0.1 + 2.0 * mt * t * c1.1 + t * t * p2.1,
        ));
    }
}

fn flatten_cubic(
    out: &mut Vec<(f32, f32)>,
    p0: (f32, f32),
    c1: (f32, f32),
    c2: (f32, f32),
    p3: (f32, f32),
) {
    const STEPS: usize = 10;
    for s in 1..=STEPS {
        let t = s as f32 / STEPS as f32;
        let mt = 1.0 - t;
        out.push((
            mt * mt * mt * p0.0
                + 3.0 * mt * mt * t * c1.0
                + 3.0 * mt * t * t * c2.0
                + t * t * t * p3.0,
            mt * mt * mt * p0.1
                + 3.0 * mt * mt * t * c1.1
                + 3.0 * mt * t * t * c2.1
                + t * t * t * p3.1,
        ));
    }
}

fn rd_u16(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off.checked_add(2)?)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

fn rd_i16(b: &[u8], off: usize) -> Option<i16> {
    rd_u16(b, off).map(|v| v as i16)
}

fn rd_u32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// Helper to read a file and return whether it compiles with `rustc --crate-type lib --edition 2024`.
#[cfg(test)]
fn repo_font(rel: &str) -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::process::Command;

    const ASCII_PLUS_100_CJK: &str = " !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~的一是不了人我在有他这为之大来以个中上们到说国和地也子时道出而要于就下得可你年生自会那后能对着事其里所去行过家十用发天如然作方成者多日都三小军二无同么经法当起与好看学进种将还分此心前面又定见只主没公从";

    #[test]
    fn bake_font_generates_sorted_no_std_cjk_latin_table() {
        // Test CFF OTF (NotoSansSC-Regular.otf) with ASCII + 100 common CJK chars at 16px 1bpp.
        let otf_path = repo_font("crates/forma-text/assets/NotoSansSC-Regular.otf");
        let otf_bytes = fs::read(&otf_path).unwrap();
        let (src_1bpp, rep_1bpp) = bake_font_to_rust(
            &otf_bytes,
            "NotoSansSC-Regular.otf",
            ASCII_PLUS_100_CJK,
            16,
            1,
            "HMI_CJK_16",
        )
        .unwrap();

        assert!(src_1bpp.contains("#![no_std]"));
        assert!(src_1bpp.contains("impl BitmapFont for BakedBitmapFont"));
        assert!(src_1bpp.contains("binary_search_by_key"));
        assert!(src_1bpp.contains("pub static HMI_CJK_16: BakedBitmapFont"));
        assert_eq!(
            rep_1bpp.baked_glyphs, rep_1bpp.requested_chars,
            "missing: {:?}",
            rep_1bpp.missing_chars
        );
        assert!(
            rep_1bpp.bitmap_data_bytes > 1_000,
            "unexpectedly small bitmap payload: {}",
            rep_1bpp.bitmap_data_bytes
        );
        assert!(
            rep_1bpp.total_flash_bytes < 16_384,
            "unexpectedly huge subset: {}",
            rep_1bpp.total_flash_bytes
        );

        // Verify generated codepoints are strictly sorted and unique.
        let mut prev = 0u32;
        for line in src_1bpp.lines() {
            if let Some(rest) = line.trim().strip_prefix("BakedGlyph { codepoint: '\\u{") {
                let hex = rest.split('}').next().unwrap();
                let cp = u32::from_str_radix(hex, 16).unwrap();
                assert!(
                    cp > prev,
                    "codepoints must be strictly sorted & unique: {cp:X} <= {prev:X}"
                );
                prev = cp;
            }
        }

        // Verify the emitted file compiles cleanly standalone as #![no_std] and returns None for missing chars.
        let tmp_dir =
            std::env::temp_dir().join(format!("forma-bake-font-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&tmp_dir);
        let rs_path = tmp_dir.join("hmi_cjk_16.rs");
        fs::write(&rs_path, &src_1bpp).unwrap();
        let rlib_path = tmp_dir.join("libhmi_cjk_16.rlib");
        let status = Command::new("rustc")
            .args([
                "--crate-type",
                "lib",
                "--edition",
                "2024",
                "--crate-name",
                "hmi_cjk_16",
            ])
            .arg(&rs_path)
            .arg("-o")
            .arg(&rlib_path)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "generated no_std font failed rustc compile"
        );

        // Compile and run a tiny probe ensuring unmapped codepoint returns None and '中' has lit pixels.
        let probe_path = tmp_dir.join("probe.rs");
        let probe_bin = tmp_dir.join("probe");
        fs::write(
            &probe_path,
            r#"
use hmi_cjk_16::{BitmapFont, HMI_CJK_16};
fn main() {
    assert!(HMI_CJK_16.glyph('\u{1F600}').is_none());
    let g = HMI_CJK_16.glyph('中').expect("missing CJK glyph 中");
    assert!(g.width > 0 && g.height > 0);
    let mut lit = 0usize;
    for y in 0..g.height {
        for x in 0..g.width {
            if HMI_CJK_16.pixel_alpha(&g, x, y) > 0 { lit += 1; }
        }
    }
    assert!(lit > 10, "expected lit pixels in 中, got {lit}");
}
"#,
        )
        .unwrap();
        let status2 = Command::new("rustc")
            .args(["--edition", "2024", "--extern"])
            .arg(format!("hmi_cjk_16={}", rlib_path.display()))
            .arg(&probe_path)
            .arg("-o")
            .arg(&probe_bin)
            .status()
            .unwrap();
        assert!(status2.success(), "probe compile failed");
        let run = Command::new(&probe_bin).status().unwrap();
        assert!(run.success(), "probe execution failed");
        let _ = fs::remove_dir_all(&tmp_dir);

        // Also smoke-test TTF (NotoSans-Regular.ttf) at 12px 4bpp.
        let ttf_path = repo_font("crates/forma-text/assets/NotoSans-Regular.ttf");
        let ttf_bytes = fs::read(&ttf_path).unwrap();
        let (src_4bpp, rep_4bpp) = bake_font_to_rust(
            &ttf_bytes,
            "NotoSans-Regular.ttf",
            "ABC0123中",
            12,
            4,
            "LATIN_12",
        )
        .unwrap();
        assert!(src_4bpp.contains("pub static LATIN_12: BakedBitmapFont"));
        assert_eq!(rep_4bpp.baked_glyphs, 7);
        assert_eq!(rep_4bpp.missing_chars, vec!['中']);
    }

    #[test]
    fn bake_font_cli_rejects_invalid_size_bpp_and_ident() {
        let err_sz = validate_args(&BakeFontArgs {
            font: PathBuf::from("a.ttf"),
            charset: PathBuf::from("c.txt"),
            size: 14,
            bpp: 1,
            name: "OK".into(),
            out: PathBuf::from("o.rs"),
        })
        .unwrap_err();
        assert_eq!(err_sz.code, crate::EXIT_USAGE);

        let err_bpp = validate_args(&BakeFontArgs {
            font: PathBuf::from("a.ttf"),
            charset: PathBuf::from("c.txt"),
            size: 16,
            bpp: 8,
            name: "OK".into(),
            out: PathBuf::from("o.rs"),
        })
        .unwrap_err();
        assert_eq!(err_bpp.code, crate::EXIT_USAGE);

        let err_name = validate_args(&BakeFontArgs {
            font: PathBuf::from("a.ttf"),
            charset: PathBuf::from("c.txt"),
            size: 12,
            bpp: 4,
            name: "9BAD".into(),
            out: PathBuf::from("o.rs"),
        })
        .unwrap_err();
        assert_eq!(err_name.code, crate::EXIT_USAGE);

        for kw in ["fn", "Self", "match", "async", "pub", "struct"] {
            assert!(
                !is_valid_rust_ident(kw),
                "keyword `{kw}` must be rejected as --name"
            );
        }
        assert_eq!(
            sanitize_doc_label("Noto\r\nSans\tRegular"),
            "NotoSansRegular"
        );
    }

    #[test]
    fn bake_font_rejects_malformed_and_truncated_fonts_without_panic() {
        for sample in [
            vec![],
            vec![0x00, 0x01, 0x00],
            b"OTTO\x00\x01\x00\x00\x00\x00\x00\x00".to_vec(),
            // Truncated SFNT claiming 500 tables
            vec![0x00, 0x01, 0x00, 0x00, 0x01, 0xF4, 0, 0, 0, 0, 0, 0],
        ] {
            let err = bake_font_to_rust(&sample, "bad.otf", "AB", 16, 1, "BAD_FONT").unwrap_err();
            assert_eq!(err.code, crate::EXIT_IO);
        }

        // Corrupt CFF INDEX with count=u16::MAX and off_size=4 must return None cleanly.
        let mut bad_idx = vec![0xFF, 0xFF, 0x04];
        bad_idx.extend_from_slice(&[0x00; 16]);
        assert!(CffIndex::parse(&bad_idx, 0).is_none());

        // Corrupt CFF FDSelect format 3 with huge range count must return None cleanly.
        let bad_fd = vec![3, 0xFF, 0xFF, 0x00, 0x00, 0x00];
        assert!(CffFdSelect::parse(&bad_fd, 0).is_none());

        // Truncated cmap format 12 with overflowing start_gid + (cp - start).
        let mut bad_cmap12 = vec![0u8; 28];
        bad_cmap12[0..2].copy_from_slice(&12u16.to_be_bytes());
        bad_cmap12[12..16].copy_from_slice(&1u32.to_be_bytes());
        bad_cmap12[16..20].copy_from_slice(&0x0001_0000u32.to_be_bytes());
        bad_cmap12[20..24].copy_from_slice(&0x0001_0010u32.to_be_bytes());
        bad_cmap12[24..28].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(cmap_lookup_fmt12(&bad_cmap12, 0x0001_0005).is_none());

        // Exhausted TTF compound-glyph fuel stops recursion immediately.
        let mut fuel = 0u32;
        assert!(ttf_glyph_contours(&[], &[], true, 0, 0, &mut fuel).is_none());

        // Truncated real NotoSansSC-Regular.otf prefixes never panic.
        let otf_bytes =
            fs::read(repo_font("crates/forma-text/assets/NotoSansSC-Regular.otf")).unwrap();
        for len in [12usize, 64, 1024, otf_bytes.len() / 4] {
            let _ = bake_font_to_rust(&otf_bytes[..len], "trunc.otf", "A中", 16, 1, "TRUNC_FONT");
        }
    }
}
