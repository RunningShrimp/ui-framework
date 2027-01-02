//! 字体面元数据提取(`SPEC-03-R2.2`),避免每帧重复扫描 raw TTF 表。

use ttf_parser::{Face, Tag};

/// 缓存的字体面元数据(`SPEC-03-R2.2`),避免每帧重复扫描 raw TTF 表。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FontFaceMeta {
    /// 字体设计单位/em。
    pub units_per_em: u16,
    /// 字体自身是否声明为斜体。
    pub is_italic: bool,
    /// 字体 OS/2 字重数值(100..=900)。
    pub weight: u16,
    /// 是否包含 `fvar` 可变字体表。
    pub is_variable: bool,
    /// 是否存在 `wght` 可变轴。
    pub has_wght_axis: bool,
    /// 是否存在 `ital` 可变轴。
    pub has_ital_axis: bool,
    /// 是否存在 `slnt` 可变轴。
    pub has_slnt_axis: bool,
    /// 是否包含彩色字形表(`COLR`/`sbix`/`CBDT`)。
    pub is_color_font: bool,
    /// 字体自身是否声明等宽(`post.isFixedPitch`)。
    pub monospaced: bool,
}

impl FontFaceMeta {
    /// 从已解析的 `ttf_parser::Face` 提取可缓存元数据。
    pub fn from_face(face: &Face<'_>) -> Self {
        let mut has_wght_axis = false;
        let mut has_ital_axis = false;
        let mut has_slnt_axis = false;
        if face.is_variable() {
            for axis in face.variation_axes() {
                if axis.tag == Tag::from_bytes(b"wght") {
                    has_wght_axis = true;
                } else if axis.tag == Tag::from_bytes(b"ital") {
                    has_ital_axis = true;
                } else if axis.tag == Tag::from_bytes(b"slnt") {
                    has_slnt_axis = true;
                }
            }
        }
        let tables = face.tables();
        let is_color_font = tables.colr.is_some() || tables.sbix.is_some() || tables.cbdt.is_some();
        Self {
            units_per_em: face.units_per_em(),
            is_italic: face.is_italic(),
            weight: face.weight().to_number(),
            is_variable: face.is_variable(),
            has_wght_axis,
            has_ital_axis,
            has_slnt_axis,
            is_color_font,
            monospaced: face.is_monospaced(),
        }
    }

    /// Extract cached face metadata directly from validated SFNT/TTC bytes without pulling
    /// `ttf-parser` into size-constrained `wasm32` builds (`ADR-026`, `SPEC-V6-02-R4`).
    pub(crate) fn from_sfnt_bytes(data: &[u8], index: u32) -> Option<Self> {
        let dir_off = validate_sfnt_face(data, index)?;
        let head = sfnt_table_slice(data, dir_off, *b"head")?;
        if head.len() < 54 {
            return None;
        }
        let units_per_em = read_be_u16(head, 18)?;
        let mac_style = read_be_u16(head, 44)?;
        let (is_italic, weight) = match sfnt_table_slice(data, dir_off, *b"OS/2") {
            Some(os2) if os2.len() >= 64 => {
                let raw_w = read_be_u16(os2, 4).unwrap_or(400);
                let w = if raw_w == 0 { 400 } else { raw_w };
                let fs_sel = read_be_u16(os2, 62).unwrap_or(0);
                ((fs_sel & 1) != 0 || (mac_style & 2) != 0, w)
            }
            Some(os2) if os2.len() >= 6 => {
                let raw_w = read_be_u16(os2, 4).unwrap_or(400);
                let w = if raw_w == 0 { 400 } else { raw_w };
                ((mac_style & 2) != 0, w)
            }
            _ => (
                (mac_style & 2) != 0,
                if (mac_style & 1) != 0 { 700 } else { 400 },
            ),
        };
        let mut is_variable = false;
        let mut has_wght_axis = false;
        let mut has_ital_axis = false;
        let mut has_slnt_axis = false;
        if let Some(fvar) = sfnt_table_slice(data, dir_off, *b"fvar")
            && fvar.len() >= 16
            && read_be_u16(fvar, 0) == Some(1)
            && read_be_u16(fvar, 2) == Some(0)
        {
            let axes_off = usize::from(read_be_u16(fvar, 4).unwrap_or(0));
            let axis_count = usize::from(read_be_u16(fvar, 8).unwrap_or(0));
            let axis_size = usize::from(read_be_u16(fvar, 10).unwrap_or(0));
            if axis_count > 0
                && axis_size >= 20
                && axis_count
                    .checked_mul(axis_size)
                    .and_then(|n| axes_off.checked_add(n))
                    .is_some_and(|end| end <= fvar.len())
            {
                is_variable = true;
                for i in 0..axis_count {
                    let off = axes_off + i * axis_size;
                    if let Some(tag) = fvar.get(off..off + 4) {
                        if tag == b"wght" {
                            has_wght_axis = true;
                        } else if tag == b"ital" {
                            has_ital_axis = true;
                        } else if tag == b"slnt" {
                            has_slnt_axis = true;
                        }
                    }
                }
            }
        }
        let is_color_font = sfnt_has_table(data, dir_off, *b"COLR")
            || sfnt_has_table(data, dir_off, *b"sbix")
            || sfnt_has_table(data, dir_off, *b"CBDT");
        let monospaced = sfnt_table_slice(data, dir_off, *b"post")
            .and_then(|post| read_be_u32(post, 12))
            .is_some_and(|fixed| fixed != 0);
        Some(Self {
            units_per_em,
            is_italic,
            weight,
            is_variable,
            has_wght_axis,
            has_ital_axis,
            has_slnt_axis,
            is_color_font,
            monospaced,
        })
    }
}

#[inline]
fn read_be_u16(data: &[u8], off: usize) -> Option<u16> {
    let s = data.get(off..off.checked_add(2)?)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

#[inline]
fn read_be_u32(data: &[u8], off: usize) -> Option<u32> {
    let s = data.get(off..off.checked_add(4)?)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// Return the number of valid faces declared in a `ttcf` TrueType Collection header.
pub(crate) fn sfnt_collection_len(data: &[u8]) -> Option<u32> {
    if data.get(..4)? != b"ttcf" || data.len() < 12 {
        return None;
    }
    let count = read_be_u32(data, 8)?;
    if count == 0 {
        return None;
    }
    let table_bytes = (count as usize).checked_mul(4)?;
    if 12usize.checked_add(table_bytes)? > data.len() {
        return None;
    }
    Some(count)
}

fn sfnt_face_dir_offset(data: &[u8], index: u32) -> Option<usize> {
    let magic = data.get(..4)?;
    if magic == b"ttcf" {
        let count = sfnt_collection_len(data)?;
        if index >= count {
            return None;
        }
        let off = read_be_u32(data, 12 + (index as usize) * 4)? as usize;
        (off.checked_add(12)? <= data.len()).then_some(off)
    } else if index == 0
        && matches!(
            magic,
            [0x00, 0x01, 0x00, 0x00] | b"OTTO" | b"true" | b"typ1"
        )
    {
        (data.len() >= 12).then_some(0)
    } else {
        None
    }
}

fn sfnt_table_slice(data: &[u8], dir_off: usize, target: [u8; 4]) -> Option<&[u8]> {
    let num_tables = usize::from(read_be_u16(data, dir_off.checked_add(4)?)?);
    let rec_base = dir_off.checked_add(12)?;
    let mut i = 0usize;
    while i < num_tables {
        let rec = rec_base.checked_add(i.checked_mul(16)?)?;
        let tag = data.get(rec..rec.checked_add(4)?)?;
        if tag == target {
            let off = read_be_u32(data, rec.checked_add(8)?)? as usize;
            let len = read_be_u32(data, rec.checked_add(12)?)? as usize;
            return data.get(off..off.checked_add(len)?);
        }
        i += 1;
    }
    None
}

fn sfnt_has_table(data: &[u8], dir_off: usize, target: [u8; 4]) -> bool {
    sfnt_table_slice(data, dir_off, target).is_some()
}

/// Validate SFNT/TTC directory structure, table bounds, `head` magic/`unitsPerEm`, and `maxp`.
/// Returns the validated directory byte offset on success.
pub(crate) fn validate_sfnt_face(data: &[u8], index: u32) -> Option<usize> {
    let dir_off = sfnt_face_dir_offset(data, index)?;
    let magic = data.get(dir_off..dir_off.checked_add(4)?)?;
    if !matches!(
        magic,
        [0x00, 0x01, 0x00, 0x00] | b"OTTO" | b"true" | b"typ1"
    ) {
        return None;
    }
    let num_tables = usize::from(read_be_u16(data, dir_off.checked_add(4)?)?);
    let rec_base = dir_off.checked_add(12)?;
    let rec_end = rec_base.checked_add(num_tables.checked_mul(16)?)?;
    if rec_end > data.len() {
        return None;
    }
    let mut i = 0usize;
    while i < num_tables {
        let rec = rec_base + i * 16;
        let off = read_be_u32(data, rec + 8)? as usize;
        let len = read_be_u32(data, rec + 12)? as usize;
        if off.checked_add(len)? > data.len() {
            return None;
        }
        i += 1;
    }
    let head = sfnt_table_slice(data, dir_off, *b"head")?;
    if head.len() < 54 || read_be_u32(head, 12)? != 0x5F0F_3CF5 {
        return None;
    }
    let upem = read_be_u16(head, 18)?;
    if !(16..=16384).contains(&upem) {
        return None;
    }
    let maxp = sfnt_table_slice(data, dir_off, *b"maxp")?;
    if maxp.len() < 6 {
        return None;
    }
    Some(dir_off)
}

fn cmap_format12_has(sub: &[u8], cp: u32) -> bool {
    let Some(num_groups) = read_be_u32(sub, 12) else {
        return false;
    };
    let groups_bytes = (num_groups as usize).saturating_mul(12);
    if 16usize.saturating_add(groups_bytes) > sub.len() {
        return false;
    }
    let mut lo = 0usize;
    let mut hi = num_groups as usize;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let off = 16 + mid * 12;
        let (Some(start), Some(end), Some(gid)) = (
            read_be_u32(sub, off),
            read_be_u32(sub, off + 4),
            read_be_u32(sub, off + 8),
        ) else {
            return false;
        };
        if cp < start {
            hi = mid;
        } else if cp > end {
            lo = mid + 1;
        } else {
            return gid.wrapping_add(cp - start) != 0;
        }
    }
    false
}

fn cmap_format4_has(sub: &[u8], cp: u16) -> bool {
    let Some(seg_count_x2) = read_be_u16(sub, 6) else {
        return false;
    };
    let seg_count = usize::from(seg_count_x2 / 2);
    if seg_count == 0 {
        return false;
    }
    let end_off = 14usize;
    let start_off = end_off + seg_count * 2 + 2;
    let delta_off = start_off + seg_count * 2;
    let range_off = delta_off + seg_count * 2;
    if range_off + seg_count * 2 > sub.len() {
        return false;
    }
    let mut lo = 0usize;
    let mut hi = seg_count;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let Some(end_c) = read_be_u16(sub, end_off + mid * 2) else {
            return false;
        };
        if cp > end_c {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo >= seg_count {
        return false;
    }
    let Some(start_c) = read_be_u16(sub, start_off + lo * 2) else {
        return false;
    };
    if cp < start_c {
        return false;
    }
    let Some(id_delta) = read_be_u16(sub, delta_off + lo * 2) else {
        return false;
    };
    let ro_pos = range_off + lo * 2;
    let Some(id_range_offset) = read_be_u16(sub, ro_pos) else {
        return false;
    };
    let gid = if id_range_offset == 0 {
        cp.wrapping_add(id_delta)
    } else {
        let idx = ro_pos
            .checked_add(usize::from(id_range_offset))
            .and_then(|base| base.checked_add(usize::from(cp - start_c) * 2));
        let Some(raw_gid) = idx.and_then(|p| read_be_u16(sub, p)) else {
            return false;
        };
        if raw_gid == 0 {
            0
        } else {
            raw_gid.wrapping_add(id_delta)
        }
    };
    gid != 0
}

/// Check whether `ch` maps to a non-`.notdef` glyph in the font face's `cmap` table.
pub(crate) fn sfnt_has_codepoint(data: &[u8], index: u32, ch: char) -> bool {
    let Some(dir_off) = sfnt_face_dir_offset(data, index) else {
        return false;
    };
    let Some(cmap) = sfnt_table_slice(data, dir_off, *b"cmap") else {
        return false;
    };
    let Some(num_tables) = read_be_u16(cmap, 2) else {
        return false;
    };
    let cp = ch as u32;
    let mut best_off: Option<usize> = None;
    let mut best_rank = 0u8;
    for i in 0..usize::from(num_tables) {
        let rec = 4 + i * 8;
        let (Some(plat), Some(enc), Some(sub_off)) = (
            read_be_u16(cmap, rec),
            read_be_u16(cmap, rec + 2),
            read_be_u32(cmap, rec + 4),
        ) else {
            break;
        };
        let off = sub_off as usize;
        let Some(fmt) = read_be_u16(cmap, off) else {
            continue;
        };
        let rank = match (plat, enc, fmt) {
            (3, 10, 12) | (0, 4, 12) | (0, 6, 12) => 5,
            (0, _, 12) => 4,
            (3, 1, 4) | (0, 3, 4) | (0, _, 4) => 3,
            (3, 0, 4) => 2,
            (1, 0, 0) | (1, 0, 6) => 1,
            _ => 0,
        };
        if rank > best_rank {
            best_rank = rank;
            best_off = Some(off);
        }
    }
    let Some(sub) = best_off.and_then(|off| cmap.get(off..)) else {
        return false;
    };
    match read_be_u16(sub, 0) {
        Some(12) => cmap_format12_has(sub, cp),
        Some(4) => u16::try_from(cp).is_ok_and(|c| cmap_format4_has(sub, c)),
        Some(6) => {
            if let (Ok(c), Some(first), Some(count)) =
                (u16::try_from(cp), read_be_u16(sub, 6), read_be_u16(sub, 8))
                && c >= first
                && c < first.saturating_add(count)
            {
                read_be_u16(sub, 10 + usize::from(c - first) * 2).is_some_and(|g| g != 0)
            } else {
                false
            }
        }
        Some(0) => cp < 256 && sub.get(6 + cp as usize).copied().unwrap_or(0) != 0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::font_pack::SCRIPT_PROBES;

    fn build_minimal_sfnt(units_per_em: u16, head_magic: u32) -> Vec<u8> {
        let mut head = [0u8; 54];
        head[12..16].copy_from_slice(&head_magic.to_be_bytes());
        head[18..20].copy_from_slice(&units_per_em.to_be_bytes());
        let maxp = [0x00u8, 0x01, 0x00, 0x00, 0x00, 0x02];
        // Offset table (12) + 2 table records (32) = 44; head at 44 (len 54 -> 98), pad to 100, maxp at 100 (len 6).
        let mut out = Vec::new();
        out.extend_from_slice(&[0x00, 0x01, 0x00, 0x00]); // SFNT 1.0
        out.extend_from_slice(&2u16.to_be_bytes()); // numTables
        out.extend_from_slice(&[0u8; 6]); // searchRange/entrySelector/rangeShift
        out.extend_from_slice(b"head");
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&44u32.to_be_bytes());
        out.extend_from_slice(&(head.len() as u32).to_be_bytes());
        out.extend_from_slice(b"maxp");
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&100u32.to_be_bytes());
        out.extend_from_slice(&(maxp.len() as u32).to_be_bytes());
        out.extend_from_slice(&head);
        out.extend_from_slice(&[0u8; 2]);
        out.extend_from_slice(&maxp);
        out
    }

    fn build_minimal_ttc(faces: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"ttcf");
        out.extend_from_slice(&1u16.to_be_bytes()); // majorVersion
        out.extend_from_slice(&0u16.to_be_bytes()); // minorVersion
        out.extend_from_slice(&(faces.len() as u32).to_be_bytes());
        let mut cursor = 12 + faces.len() * 4;
        let mut offsets = Vec::new();
        for f in faces {
            offsets.push(cursor);
            cursor += f.len();
        }
        for off in &offsets {
            out.extend_from_slice(&(*off as u32).to_be_bytes());
        }
        for (face, &base) in faces.iter().zip(&offsets) {
            let mut patched = face.clone();
            let num_tables = u16::from_be_bytes([patched[4], patched[5]]) as usize;
            for t in 0..num_tables {
                let rec = 12 + t * 16;
                let rel = u32::from_be_bytes([
                    patched[rec + 8],
                    patched[rec + 9],
                    patched[rec + 10],
                    patched[rec + 11],
                ]);
                patched[rec + 8..rec + 12].copy_from_slice(&(rel + base as u32).to_be_bytes());
            }
            out.extend_from_slice(&patched);
        }
        out
    }

    #[test]
    fn sfnt_slice_meta_and_cmap_match_ttf_parser_and_reject_corrupt_inputs() {
        let latin = include_bytes!("../assets/NotoSans-Regular.ttf");
        let ttf_meta = FontFaceMeta::from_face(&Face::parse(latin, 0).unwrap());
        assert_eq!(FontFaceMeta::from_sfnt_bytes(latin, 0), Some(ttf_meta));
        let face = Face::parse(latin, 0).unwrap();
        for ch in [
            'A',
            'z',
            '0',
            ' ',
            '中',
            'あ',
            'ア',
            '한',
            'م',
            'ש',
            'अ',
            'ก',
            '\u{1F600}',
        ] {
            assert_eq!(
                sfnt_has_codepoint(latin, 0, ch),
                face.glyph_index(ch).is_some(),
                "Latin cmap mismatch for U+{:04X}",
                ch as u32
            );
        }
        for (_, probes) in SCRIPT_PROBES {
            for &ch in probes {
                assert_eq!(
                    sfnt_has_codepoint(latin, 0, ch),
                    face.glyph_index(ch).is_some(),
                    "Latin probe mismatch for U+{:04X}",
                    ch as u32
                );
            }
        }

        #[cfg(feature = "embedded-cjk-font")]
        {
            let cjk = include_bytes!("../assets/NotoSansSC-Regular.otf");
            let cjk_face = Face::parse(cjk, 0).unwrap();
            assert_eq!(
                FontFaceMeta::from_sfnt_bytes(cjk, 0),
                Some(FontFaceMeta::from_face(&cjk_face))
            );
            for ch in ['A', '中', '布', '你', '好', 'あ', '\u{1F600}'] {
                assert_eq!(
                    sfnt_has_codepoint(cjk, 0, ch),
                    cjk_face.glyph_index(ch).is_some(),
                    "CJK cmap mismatch for U+{:04X}",
                    ch as u32
                );
            }
        }

        // Valid 2-face TTC.
        let f0 = build_minimal_sfnt(1000, 0x5F0F_3CF5);
        let f1 = build_minimal_sfnt(2048, 0x5F0F_3CF5);
        let ttc = build_minimal_ttc(&[f0, f1]);
        assert_eq!(sfnt_collection_len(&ttc), Some(2));
        assert!(validate_sfnt_face(&ttc, 0).is_some());
        assert!(validate_sfnt_face(&ttc, 1).is_some());
        assert_eq!(validate_sfnt_face(&ttc, 2), None);
        assert_eq!(
            FontFaceMeta::from_sfnt_bytes(&ttc, 1).unwrap().units_per_em,
            2048
        );

        // Corrupt inputs rejected.
        assert_eq!(sfnt_collection_len(&build_minimal_ttc(&[])), None);
        assert_eq!(
            validate_sfnt_face(&build_minimal_sfnt(1000, 0xDEAD_BEEF), 0),
            None
        );
        assert_eq!(
            validate_sfnt_face(&build_minimal_sfnt(8, 0x5F0F_3CF5), 0),
            None
        );
        assert_eq!(
            validate_sfnt_face(&build_minimal_sfnt(20000, 0x5F0F_3CF5), 0),
            None
        );
        let mut trunc = build_minimal_sfnt(1000, 0x5F0F_3CF5);
        trunc[12 + 12..12 + 16].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(validate_sfnt_face(&trunc, 0), None);
    }
}
