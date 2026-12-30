//! 跨平台富剪贴板纯安全编解码器（零 `unsafe`，零新增外部依赖；`SPEC-V4-04-R2`）。
//!
//! - `CF_HTML`（`HTML Format` v0.9）：支持容器头开销（`MAX_CLIPBOARD_HTML_WIRE_BYTES`），解码后严格 `<= 4 MiB`；
//! - `BMP` / `CF_DIBV5` / `CF_DIB`：零依赖无压缩 RGBA8 往返（支持 24/32-bit、`BI_RGB`/`BI_BITFIELDS`、正负高）；
//! - `PNG`：仅在启用 `clipboard-png` feature 时复用 `forma_render::{encode_png, decode_png}`，否则诚实返回 `CapabilityDenied`；
//! - `text/uri-list` 与 `file://` URI：跨 Unix/Windows 编解码与远程/双方案拒绝。

use forma_kernel::{
    FormaError, ImageBuffer, MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_FILE_URIS,
    MAX_CLIPBOARD_HTML_WIRE_BYTES, MAX_CLIPBOARD_IMAGE_BYTES, MAX_CLIPBOARD_IMAGE_DIM,
    MAX_CLIPBOARD_IMAGE_WIRE_BYTES, MAX_CLIPBOARD_URI_BYTES,
};

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const CF_HTML_PREFIX: &str = "<html><body>\r\n<!--StartFragment-->";
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const CF_HTML_SUFFIX: &str = "<!--EndFragment-->\r\n</body></html>";
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
const CF_HTML_HEADER_LEN: usize = 105;

const BITMAP_FILE_HEADER_LEN: usize = 14;
const BITMAPINFOHEADER_LEN: usize = 40;
const BITMAPV4HEADER_LEN: usize = 108;
const BITMAPV5HEADER_LEN: usize = 124;
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;
const LCS_SRGB: u32 = 0x7352_4742;

fn invalid(reason: impl Into<String>) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.into(),
    }
}

/// 编码 UTF-8 HTML 片段为 Windows `HTML Format` v0.9 字节流。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn encode_cf_html(html: &str) -> Result<Vec<u8>, FormaError> {
    if html.len() > MAX_CLIPBOARD_BYTES {
        return Err(invalid(format!(
            "CF_HTML fragment exceeds MAX_CLIPBOARD_BYTES ({} > {MAX_CLIPBOARD_BYTES})",
            html.len()
        )));
    }
    let start_html = CF_HTML_HEADER_LEN;
    let start_fragment = start_html + CF_HTML_PREFIX.len();
    let end_fragment = start_fragment
        .checked_add(html.len())
        .ok_or_else(|| invalid("CF_HTML offset overflow"))?;
    let end_html = end_fragment
        .checked_add(CF_HTML_SUFFIX.len())
        .ok_or_else(|| invalid("CF_HTML end overflow"))?;
    let header = format!(
        "Version:0.9\r\n\
         StartHTML:{start_html:010}\r\n\
         EndHTML:{end_html:010}\r\n\
         StartFragment:{start_fragment:010}\r\n\
         EndFragment:{end_fragment:010}\r\n"
    );
    let mut out = Vec::with_capacity(end_html);
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(CF_HTML_PREFIX.as_bytes());
    out.extend_from_slice(html.as_bytes());
    out.extend_from_slice(CF_HTML_SUFFIX.as_bytes());
    Ok(out)
}

/// 解码 Windows `HTML Format` v0.9 字节流为 UTF-8 HTML 片段。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn decode_cf_html(bytes: &[u8]) -> Result<String, FormaError> {
    if bytes.len() > MAX_CLIPBOARD_HTML_WIRE_BYTES {
        return Err(invalid(format!(
            "CF_HTML wire payload exceeds limit ({} > {MAX_CLIPBOARD_HTML_WIRE_BYTES})",
            bytes.len()
        )));
    }
    let header_slice = &bytes[..bytes.len().min(4096)];
    let header_str = std::str::from_utf8(header_slice)
        .or_else(|e| std::str::from_utf8(&header_slice[..e.valid_up_to()]))
        .map_err(|_| invalid("CF_HTML header is not valid UTF-8"))?;
    let parse_field = |key: &str| -> Option<usize> {
        for line in header_str.lines() {
            let trimmed = line.trim_end_matches('\r');
            if let Some(rest) = trimmed.strip_prefix(key) {
                return rest.trim().parse::<usize>().ok();
            }
        }
        None
    };
    let (start, end) = match (parse_field("StartFragment:"), parse_field("EndFragment:")) {
        (Some(s), Some(e)) => (s, e),
        _ => match (parse_field("StartHTML:"), parse_field("EndHTML:")) {
            (Some(s), Some(e)) => (s, e),
            _ => return Err(invalid("CF_HTML missing offset headers")),
        },
    };
    if start > end || end > bytes.len() {
        return Err(invalid("CF_HTML offsets out of bounds"));
    }
    let fragment = std::str::from_utf8(&bytes[start..end])
        .map_err(|e| invalid(format!("CF_HTML fragment is not valid UTF-8: {e}")))?;
    if fragment.len() > MAX_CLIPBOARD_BYTES {
        return Err(invalid(format!(
            "CF_HTML decoded fragment exceeds MAX_CLIPBOARD_BYTES ({} > {MAX_CLIPBOARD_BYTES})",
            fragment.len()
        )));
    }
    Ok(fragment.to_owned())
}

fn validate_rgba_image(img: &ImageBuffer) -> Result<usize, FormaError> {
    if img.width == 0
        || img.height == 0
        || img.width > MAX_CLIPBOARD_IMAGE_DIM
        || img.height > MAX_CLIPBOARD_IMAGE_DIM
    {
        return Err(invalid(format!(
            "image dimensions out of bounds: {}x{} (max {MAX_CLIPBOARD_IMAGE_DIM})",
            img.width, img.height
        )));
    }
    let expected = (img.width as usize)
        .checked_mul(img.height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| invalid("image byte size overflow"))?;
    if expected > MAX_CLIPBOARD_IMAGE_BYTES || img.rgba.len() != expected {
        return Err(invalid(format!(
            "image RGBA length mismatch or exceeds limit: got {}, expected {expected}",
            img.rgba.len()
        )));
    }
    Ok(expected)
}

/// 编码非预乘 RGBA8 图片为无头 `BITMAPV5HEADER` (`BI_BITFIELDS` BGRA) DIB。
#[cfg_attr(
    not(any(
        windows,
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn encode_dib_v5(img: &ImageBuffer) -> Result<Vec<u8>, FormaError> {
    let pixel_bytes = validate_rgba_image(img)?;
    let total = BITMAPV5HEADER_LEN
        .checked_add(pixel_bytes)
        .ok_or_else(|| invalid("DIB byte length overflow"))?;
    if total > MAX_CLIPBOARD_IMAGE_WIRE_BYTES {
        return Err(invalid("DIB wire payload exceeds limit"));
    }
    let w = i32::try_from(img.width).map_err(|_| invalid("DIB width overflow"))?;
    let h = i32::try_from(img.height).map_err(|_| invalid("DIB height overflow"))?;
    let size_image = u32::try_from(pixel_bytes).map_err(|_| invalid("DIB sizeImage overflow"))?;

    let mut out = vec![0u8; total];
    out[0..4].copy_from_slice(&(BITMAPV5HEADER_LEN as u32).to_le_bytes());
    out[4..8].copy_from_slice(&w.to_le_bytes());
    out[8..12].copy_from_slice(&h.to_le_bytes()); // bottom-up for universal compatibility
    out[12..14].copy_from_slice(&1u16.to_le_bytes()); // planes
    out[14..16].copy_from_slice(&32u16.to_le_bytes()); // bpp
    out[16..20].copy_from_slice(&BI_BITFIELDS.to_le_bytes());
    out[20..24].copy_from_slice(&size_image.to_le_bytes());
    out[40..44].copy_from_slice(&0x00FF_0000u32.to_le_bytes()); // R
    out[44..48].copy_from_slice(&0x0000_FF00u32.to_le_bytes()); // G
    out[48..52].copy_from_slice(&0x0000_00FFu32.to_le_bytes()); // B
    out[52..56].copy_from_slice(&0xFF00_0000u32.to_le_bytes()); // A
    out[56..60].copy_from_slice(&LCS_SRGB.to_le_bytes());

    let row_bytes = (img.width as usize) * 4;
    let dst_pixels = &mut out[BITMAPV5HEADER_LEN..];
    for y in 0..(img.height as usize) {
        let src_row_idx = (img.height as usize - 1 - y) * row_bytes;
        let dst_row_idx = y * row_bytes;
        let src_row = &img.rgba[src_row_idx..src_row_idx + row_bytes];
        let dst_row = &mut dst_pixels[dst_row_idx..dst_row_idx + row_bytes];
        for (src_px, dst_px) in src_row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
        {
            dst_px[0] = src_px[2]; // B
            dst_px[1] = src_px[1]; // G
            dst_px[2] = src_px[0]; // R
            dst_px[3] = src_px[3]; // A
        }
    }
    Ok(out)
}

/// 编码非预乘 RGBA8 图片为 32-bit `BMP`（14 字节文件头 + `BITMAPV5HEADER`）。
#[cfg_attr(
    not(any(
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn encode_bmp_rgba32(img: &ImageBuffer) -> Result<Vec<u8>, FormaError> {
    let dib = encode_dib_v5(img)?;
    let total = BITMAP_FILE_HEADER_LEN
        .checked_add(dib.len())
        .ok_or_else(|| invalid("BMP byte length overflow"))?;
    if total > MAX_CLIPBOARD_IMAGE_WIRE_BYTES {
        return Err(invalid("BMP wire payload exceeds limit"));
    }
    let file_size = u32::try_from(total).map_err(|_| invalid("BMP file size exceeds u32"))?;
    let pixel_offset = (BITMAP_FILE_HEADER_LEN + BITMAPV5HEADER_LEN) as u32;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&pixel_offset.to_le_bytes());
    out.extend_from_slice(&dib);
    Ok(out)
}

#[cfg_attr(
    not(any(
        windows,
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        test
    )),
    allow(dead_code)
)]
fn read_u16_le(bytes: &[u8], off: usize) -> Result<u16, FormaError> {
    let end = off
        .checked_add(2)
        .ok_or_else(|| invalid("DIB offset overflow"))?;
    let s = bytes
        .get(off..end)
        .ok_or_else(|| invalid("DIB truncated"))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

#[cfg_attr(
    not(any(
        windows,
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        test
    )),
    allow(dead_code)
)]
fn read_u32_le(bytes: &[u8], off: usize) -> Result<u32, FormaError> {
    let end = off
        .checked_add(4)
        .ok_or_else(|| invalid("DIB offset overflow"))?;
    let s = bytes
        .get(off..end)
        .ok_or_else(|| invalid("DIB truncated"))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[cfg_attr(
    not(any(
        windows,
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        test
    )),
    allow(dead_code)
)]
fn mask_shift_8bit(mask: u32) -> Option<u32> {
    if mask == 0 {
        return None;
    }
    let shift = mask.trailing_zeros();
    if mask.count_ones() != 8 || (mask >> shift) != 0xFF {
        return None;
    }
    Some(shift)
}

/// 解码无头 `CF_DIB` / `CF_DIBV5`（支持 header 40/108/124，24/32-bit，`BI_RGB`/`BI_BITFIELDS`）。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn decode_dib(bytes: &[u8]) -> Result<ImageBuffer, FormaError> {
    decode_dib_with_pixel_offset(bytes, None)
}

/// 解码带 14 字节 `BM` 文件头的 `BMP`。
#[cfg_attr(
    not(any(
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn decode_bmp_rgba32(bytes: &[u8]) -> Result<ImageBuffer, FormaError> {
    if bytes.len() > MAX_CLIPBOARD_IMAGE_WIRE_BYTES {
        return Err(invalid("BMP wire payload exceeds limit"));
    }
    if bytes.len() < BITMAP_FILE_HEADER_LEN || &bytes[0..2] != b"BM" {
        return Err(invalid("invalid BMP header"));
    }
    let pixel_offset = read_u32_le(bytes, 10)? as usize;
    if pixel_offset < BITMAP_FILE_HEADER_LEN || pixel_offset > bytes.len() {
        return Err(invalid("BMP pixel offset out of bounds"));
    }
    decode_dib_with_pixel_offset(
        &bytes[BITMAP_FILE_HEADER_LEN..],
        Some(pixel_offset - BITMAP_FILE_HEADER_LEN),
    )
}

#[cfg_attr(
    not(any(
        windows,
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        test
    )),
    allow(dead_code)
)]
fn decode_dib_with_pixel_offset(
    bytes: &[u8],
    explicit_pixel_offset: Option<usize>,
) -> Result<ImageBuffer, FormaError> {
    if bytes.len() > MAX_CLIPBOARD_IMAGE_WIRE_BYTES {
        return Err(invalid("DIB wire payload exceeds limit"));
    }
    if bytes.len() < BITMAPINFOHEADER_LEN {
        return Err(invalid("DIB header truncated"));
    }
    let header_size = read_u32_le(bytes, 0)? as usize;
    if !matches!(
        header_size,
        BITMAPINFOHEADER_LEN | BITMAPV4HEADER_LEN | BITMAPV5HEADER_LEN
    ) {
        return Err(invalid(format!(
            "unsupported DIB header size: {header_size}"
        )));
    }
    if bytes.len() < header_size {
        return Err(invalid("DIB header truncated"));
    }
    let raw_w = read_u32_le(bytes, 4)? as i32;
    let raw_h = read_u32_le(bytes, 8)? as i32;
    if raw_w <= 0 || raw_h == 0 || raw_h == i32::MIN {
        return Err(invalid("DIB dimensions invalid"));
    }
    let top_down = raw_h < 0;
    let width = raw_w as u32;
    let height = raw_h.unsigned_abs();
    if width > MAX_CLIPBOARD_IMAGE_DIM || height > MAX_CLIPBOARD_IMAGE_DIM {
        return Err(invalid("DIB dimensions exceed MAX_CLIPBOARD_IMAGE_DIM"));
    }
    let planes = read_u16_le(bytes, 12)?;
    let bpp = read_u16_le(bytes, 14)?;
    let compression = read_u32_le(bytes, 16)?;
    let clr_used = read_u32_le(bytes, 32)? as usize;
    if planes != 1 || !matches!(bpp, 24 | 32) {
        return Err(invalid(format!(
            "unsupported DIB format: planes={planes} bpp={bpp}"
        )));
    }
    if compression != BI_RGB && compression != BI_BITFIELDS {
        return Err(invalid(format!(
            "unsupported DIB compression: {compression}"
        )));
    }
    if compression == BI_BITFIELDS && bpp != 32 {
        return Err(invalid("BI_BITFIELDS only supported for 32-bit DIB"));
    }
    let pixel_count = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| invalid("DIB pixel count overflow"))?;
    let rgba_len = pixel_count
        .checked_mul(4)
        .ok_or_else(|| invalid("DIB RGBA length overflow"))?;
    if rgba_len > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(invalid(
            "DIB decoded RGBA exceeds MAX_CLIPBOARD_IMAGE_BYTES",
        ));
    }

    let (masks, extra_masks_len) = if compression == BI_BITFIELDS {
        let mask_off = if header_size == BITMAPINFOHEADER_LEN {
            BITMAPINFOHEADER_LEN
        } else {
            40
        };
        let extra = if header_size == BITMAPINFOHEADER_LEN {
            12
        } else {
            0
        };
        let r_mask = read_u32_le(bytes, mask_off)?;
        let g_mask = read_u32_le(bytes, mask_off + 4)?;
        let b_mask = read_u32_le(bytes, mask_off + 8)?;
        let a_mask = if header_size >= BITMAPV4HEADER_LEN {
            read_u32_le(bytes, mask_off + 12)?
        } else {
            0
        };
        let rs = mask_shift_8bit(r_mask).ok_or_else(|| invalid("invalid DIB red mask"))?;
        let gs = mask_shift_8bit(g_mask).ok_or_else(|| invalid("invalid DIB green mask"))?;
        let bs = mask_shift_8bit(b_mask).ok_or_else(|| invalid("invalid DIB blue mask"))?;
        let a_opt = if a_mask == 0 {
            None
        } else {
            Some((
                a_mask,
                mask_shift_8bit(a_mask).ok_or_else(|| invalid("invalid DIB alpha mask"))?,
            ))
        };
        (
            Some(((r_mask, rs), (g_mask, gs), (b_mask, bs), a_opt)),
            extra,
        )
    } else {
        (None, 0)
    };

    let palette_len = clr_used
        .checked_mul(4)
        .ok_or_else(|| invalid("DIB palette length overflow"))?;
    let default_offset = header_size
        .checked_add(extra_masks_len)
        .and_then(|v| v.checked_add(palette_len))
        .ok_or_else(|| invalid("DIB pixel offset overflow"))?;
    let pixel_offset = explicit_pixel_offset.unwrap_or(default_offset);
    if pixel_offset < header_size + extra_masks_len || pixel_offset > bytes.len() {
        return Err(invalid("DIB pixel offset out of bounds"));
    }

    let src_bpp_bytes = usize::from(bpp / 8);
    let src_stride = (width as usize)
        .checked_mul(src_bpp_bytes)
        .and_then(|v| v.checked_add(3))
        .map(|v| v & !3)
        .ok_or_else(|| invalid("DIB stride overflow"))?;
    let needed = src_stride
        .checked_mul(height as usize)
        .ok_or_else(|| invalid("DIB data size overflow"))?;
    let src = bytes
        .get(
            pixel_offset
                ..pixel_offset
                    .checked_add(needed)
                    .ok_or_else(|| invalid("DIB end overflow"))?,
        )
        .ok_or_else(|| invalid("DIB pixel data truncated"))?;

    let mut rgba = vec![0u8; rgba_len];
    let dst_stride = (width as usize) * 4;
    for y in 0..(height as usize) {
        let src_y = if top_down { y } else { height as usize - 1 - y };
        let src_row =
            &src[src_y * src_stride..src_y * src_stride + (width as usize) * src_bpp_bytes];
        let dst_row = &mut rgba[y * dst_stride..(y + 1) * dst_stride];
        if bpp == 24 {
            for (src_px, dst_px) in src_row
                .as_chunks::<3>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                dst_px[0] = src_px[2];
                dst_px[1] = src_px[1];
                dst_px[2] = src_px[0];
                dst_px[3] = 255;
            }
        } else if let Some(((rm, rs), (gm, gs), (bm, bs), a_opt)) = masks {
            for (src_px, dst_px) in src_row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                let v = u32::from_le_bytes(*src_px);
                dst_px[0] = ((v & rm) >> rs) as u8;
                dst_px[1] = ((v & gm) >> gs) as u8;
                dst_px[2] = ((v & bm) >> bs) as u8;
                dst_px[3] = match a_opt {
                    Some((am, ash)) => ((v & am) >> ash) as u8,
                    None => 255,
                };
            }
        } else {
            for (src_px, dst_px) in src_row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                dst_px[0] = src_px[2];
                dst_px[1] = src_px[1];
                dst_px[2] = src_px[0];
                dst_px[3] = 255;
            }
        }
    }
    Ok(ImageBuffer::new(width, height, rgba))
}

/// 编码 RGBA8 图片为 PNG（仅在 `clipboard-png` feature 开启时委托 `forma-render`）。
#[cfg_attr(
    not(any(
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn encode_png_rgba(img: &ImageBuffer) -> Result<Vec<u8>, FormaError> {
    let _ = validate_rgba_image(img)?;
    #[cfg(feature = "clipboard-png")]
    {
        let buf = forma_kernel::PixelBuffer {
            width: img.width,
            height: img.height,
            rgba: img.rgba.to_vec(),
        };
        forma_render::encode_png(&buf)
    }
    #[cfg(not(feature = "clipboard-png"))]
    {
        Err(forma_runtime::capability_denied(
            "clipboard.png",
            "PNG clipboard codec requires clipboard-png feature",
        ))
    }
}

/// 解码有界 PNG 为非预乘 RGBA8 `ImageBuffer`（仅在 `clipboard-png` feature 开启时委托 `forma-render`）。
#[cfg_attr(
    not(any(
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn decode_png_rgba(bytes: &[u8]) -> Result<ImageBuffer, FormaError> {
    #[cfg(feature = "clipboard-png")]
    {
        let buf = forma_render::decode_png(
            bytes,
            MAX_CLIPBOARD_IMAGE_WIRE_BYTES,
            MAX_CLIPBOARD_IMAGE_DIM,
            MAX_CLIPBOARD_IMAGE_BYTES,
        )?;
        Ok(ImageBuffer::new(buf.width, buf.height, buf.rgba))
    }
    #[cfg(not(feature = "clipboard-png"))]
    {
        let _ = bytes;
        Err(forma_runtime::capability_denied(
            "clipboard.png",
            "PNG clipboard codec requires clipboard-png feature",
        ))
    }
}

/// 解析严格 UTF-8 的 `text/uri-list` 并保留原始合法 URI。
#[cfg_attr(
    not(any(
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        target_arch = "wasm32",
        test
    )),
    allow(dead_code)
)]
pub(crate) fn parse_uri_list_uris(data: &[u8]) -> Result<Vec<String>, FormaError> {
    if data.len() > MAX_CLIPBOARD_BYTES {
        return Err(invalid(format!(
            "text/uri-list exceeds MAX_CLIPBOARD_BYTES ({} > {MAX_CLIPBOARD_BYTES})",
            data.len()
        )));
    }
    let text = std::str::from_utf8(data)
        .map_err(|e| invalid(format!("text/uri-list is not valid UTF-8: {e}")))?;
    let mut out = Vec::new();
    for raw_line in text.split('\n') {
        let line = raw_line.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if out.len() >= MAX_CLIPBOARD_FILE_URIS {
            return Err(invalid(format!(
                "text/uri-list exceeds MAX_CLIPBOARD_FILE_URIS ({MAX_CLIPBOARD_FILE_URIS})"
            )));
        }
        if line.len() > MAX_CLIPBOARD_URI_BYTES || line.chars().any(char::is_control) {
            return Err(invalid("invalid entry in text/uri-list"));
        }
        out.push(line.to_owned());
    }
    Ok(out)
}

/// 兼容 `X11DropEvent`：从 `text/uri-list` 提取并解码本地路径（忽略注释与空行）。
#[cfg_attr(not(all(unix, feature = "linux-x11")), allow(dead_code))]
pub(crate) fn parse_uri_list_paths(data: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(data);
    let mut out = Vec::new();
    for raw_line in text.split('\n') {
        if out.len() >= MAX_CLIPBOARD_FILE_URIS {
            break;
        }
        let line = raw_line.trim_end_matches('\r').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let entry = if let Some(path) = line.strip_prefix("file://") {
            let local = path
                .strip_prefix("localhost")
                .filter(|rest| rest.starts_with('/'))
                .unwrap_or(path);
            percent_decode_utf8(local).unwrap_or_else(|| local.to_owned())
        } else {
            line.to_owned()
        };
        out.push(entry);
    }
    out
}

/// 将已校验的 URI 切片编码为 CRLF 分隔的 `text/uri-list`。
#[cfg_attr(
    not(any(
        all(unix, feature = "linux-x11"),
        all(target_os = "linux", feature = "linux-wayland"),
        test
    )),
    allow(dead_code)
)]
pub(crate) fn encode_uri_list(uris: &[String]) -> Result<Vec<u8>, FormaError> {
    if uris.len() > MAX_CLIPBOARD_FILE_URIS {
        return Err(invalid("URI list exceeds MAX_CLIPBOARD_FILE_URIS"));
    }
    let mut out = Vec::new();
    for uri in uris {
        if uri.is_empty()
            || uri.len() > MAX_CLIPBOARD_URI_BYTES
            || uri.chars().any(char::is_control)
        {
            return Err(invalid("invalid URI in encode_uri_list"));
        }
        out.extend_from_slice(uri.as_bytes());
        out.extend_from_slice(b"\r\n");
        if out.len() > MAX_CLIPBOARD_BYTES {
            return Err(invalid("encoded text/uri-list exceeds MAX_CLIPBOARD_BYTES"));
        }
    }
    Ok(out)
}

/// 将本地路径编码为标准百分号转义的 `file://` URI（同时支持 Unix 与 Windows 盘符路径）。
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn path_to_file_uri(path: &str) -> String {
    let bytes = path.as_bytes();
    let is_windows_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    let mut out = String::with_capacity(path.len() + 16);
    out.push_str("file://");
    if is_windows_drive || !path.starts_with('/') {
        out.push('/');
    }
    for &b in bytes {
        let ch = if b == b'\\' && is_windows_drive {
            b'/'
        } else {
            b
        };
        if ch.is_ascii_alphanumeric()
            || matches!(ch, b'-' | b'.' | b'_' | b'~' | b'/')
            || (is_windows_drive && ch == b':')
        {
            out.push(char::from(ch));
        } else {
            push_percent_encoded(&mut out, ch);
        }
    }
    out
}

/// 将单段字符串进行 UTF-8 百分号转义（供 Web `file-name:<name>` 等场景使用）。
#[cfg_attr(not(any(target_arch = "wasm32", test)), allow(dead_code))]
pub(crate) fn percent_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            push_percent_encoded(&mut out, b);
        }
    }
    out
}

/// 将本地 `file://` 或 `file://localhost` URI 还原为本地路径；拒绝非 `file:` 方案、远端主机与控制字符。
#[cfg_attr(not(any(windows, target_os = "macos", test)), allow(dead_code))]
pub(crate) fn file_uri_to_local_path(uri: &str, windows_style: bool) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let raw_path = if let Some(after_localhost) = rest.strip_prefix("localhost/") {
        format!("/{after_localhost}")
    } else if rest.starts_with('/') {
        rest.to_owned()
    } else {
        return None;
    };
    let decoded = percent_decode_utf8(&raw_path)?;
    if decoded.is_empty() || decoded.chars().any(char::is_control) {
        return None;
    }
    if windows_style {
        let bytes = decoded.as_bytes();
        let trimmed = if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
            && (bytes.len() == 3 || bytes[3] == b'/')
        {
            &decoded[1..]
        } else {
            decoded.as_str()
        };
        Some(trimmed.replace('/', "\\"))
    } else {
        Some(decoded)
    }
}

/// 解码 UTF-8 百分号转义字符串；遇非法转义或非法 UTF-8 返回 `None`。
pub(crate) fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_nibble(bytes[i + 1])?;
            let lo = hex_nibble(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn push_percent_encoded(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    out.push(char::from(HEX[usize::from(byte >> 4)]));
    out.push(char::from(HEX[usize::from(byte & 0x0F)]));
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_uri_list_paths;

    #[test]
    fn parse_uri_list_paths_only_strips_localhost_followed_by_slash() {
        assert_eq!(
            parse_uri_list_paths(b"file://localhost/tmp/a\r\n"),
            vec!["/tmp/a"]
        );
        assert_eq!(
            parse_uri_list_paths(b"file://localhostname/tmp/a\r\n"),
            vec!["localhostname/tmp/a"]
        );
        assert_eq!(
            parse_uri_list_paths(b"file://localhost\r\n"),
            vec!["localhost"]
        );
        assert_eq!(
            parse_uri_list_paths(b"file://localhost/tmp/hello%20world\r\n"),
            vec!["/tmp/hello world"]
        );
    }
}
