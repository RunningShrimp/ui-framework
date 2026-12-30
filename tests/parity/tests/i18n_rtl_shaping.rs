//! Wave 39 Task 4 (`SPEC-V4-04-R4`): I18nCatalog CLDR plurals, RTL layout mirroring,
//! deterministic complex-script & COLR v0 ZWJ color-emoji shaping, and 8-platform locale queries.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::sync::Arc;

use forma_design::environment::{EnvironmentInput, resolve};
use forma_design::i18n::{I18nCatalog, PluralCategory, TextDirection, plural_category_for};
use forma_design::platform::Platform;
use forma_kernel::{InsertPos, NodeArena, RecordedSceneFrame, Rect, RenderBackend, SceneItem};
use forma_layout::{
    AlignItems, Dimension, Display, FlexDirection, LayoutCacheTable, LayoutDirection, Size, Style,
    StyleTable, run_layout_with_direction, run_layout_with_text_dpr_dir,
};
use forma_platform::{is_valid_bcp47, query_system_locale};
use forma_render::CpuBackend;
use forma_text::{FontFamily, TextDirection as ShapeDirection, TextEngine, TextSpanSpec, TextSpec};

// ── Minimal deterministic in-memory OpenType / COLR v0 / CPAL v0 SFNT builders ──

fn push_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn push_i16(out: &mut Vec<u8>, v: i16) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}

fn pad4(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn rect_glyf(x0: i16, y0: i16, x1: i16, y1: i16) -> Vec<u8> {
    let mut g = Vec::new();
    push_i16(&mut g, 1); // numberOfContours
    push_i16(&mut g, x0);
    push_i16(&mut g, y0);
    push_i16(&mut g, x1);
    push_i16(&mut g, y1);
    push_u16(&mut g, 3); // endPtsOfContours[0]
    push_u16(&mut g, 0); // instructionLength
    g.extend_from_slice(&[1, 1, 1, 1]); // on-curve flags (i16 deltas)
    push_i16(&mut g, x0);
    push_i16(&mut g, x1 - x0);
    push_i16(&mut g, 0);
    push_i16(&mut g, x0 - x1);
    push_i16(&mut g, y0);
    push_i16(&mut g, 0);
    push_i16(&mut g, y1 - y0);
    push_i16(&mut g, 0);
    pad4(&mut g);
    g
}

fn build_name_table(family: &str, full_name: &str, ps_name: &str) -> Vec<u8> {
    let records: [(u16, &str); 5] = [
        (1, family),
        (2, "Regular"),
        (4, full_name),
        (6, ps_name),
        (16, family),
    ];
    let mut strings = Vec::new();
    let mut meta = Vec::new();
    for (name_id, text) in records {
        let offset = strings.len() as u16;
        for unit in text.encode_utf16() {
            push_u16(&mut strings, unit);
        }
        let len = strings.len() as u16 - offset;
        meta.push((name_id, len, offset));
    }
    let storage_offset = (6 + meta.len() * 12) as u16;
    let mut name = Vec::new();
    push_u16(&mut name, 0); // format
    push_u16(&mut name, meta.len() as u16);
    push_u16(&mut name, storage_offset);
    for (name_id, len, offset) in meta {
        push_u16(&mut name, 3); // platformID: Windows
        push_u16(&mut name, 1); // encodingID: Unicode BMP
        push_u16(&mut name, 0x0409); // languageID: en-US
        push_u16(&mut name, name_id);
        push_u16(&mut name, len);
        push_u16(&mut name, offset);
    }
    name.extend_from_slice(&strings);
    name
}

fn build_os2_table(unicode_ranges: [u32; 4]) -> Vec<u8> {
    let mut os2 = vec![0u8; 96];
    os2[0..2].copy_from_slice(&3u16.to_be_bytes()); // version 3
    os2[4..6].copy_from_slice(&400u16.to_be_bytes()); // usWeightClass
    os2[6..8].copy_from_slice(&5u16.to_be_bytes()); // usWidthClass
    for (i, bits) in unicode_ranges.into_iter().enumerate() {
        let start = 42 + i * 4;
        os2[start..start + 4].copy_from_slice(&bits.to_be_bytes());
    }
    os2[62..64].copy_from_slice(&0x0040u16.to_be_bytes()); // fsSelection = REGULAR
    os2[64..66].copy_from_slice(&0x0020u16.to_be_bytes()); // usFirstCharIndex
    os2[66..68].copy_from_slice(&0xFFFFu16.to_be_bytes()); // usLastCharIndex
    os2[68..70].copy_from_slice(&800i16.to_be_bytes()); // sTypoAscender
    os2[70..72].copy_from_slice(&(-200i16).to_be_bytes()); // sTypoDescender
    os2[74..76].copy_from_slice(&800u16.to_be_bytes()); // usWinAscent
    os2[76..78].copy_from_slice(&200u16.to_be_bytes()); // usWinDescent
    os2
}

fn build_cmap_format12(mappings: &[(u32, u32)]) -> Vec<u8> {
    let mut sorted = mappings.to_vec();
    sorted.sort_by_key(|&(cp, _)| cp);
    let mut sub = Vec::new();
    push_u16(&mut sub, 12); // format
    push_u16(&mut sub, 0); // reserved
    let sub_len = 16 + sorted.len() * 12;
    push_u32(&mut sub, sub_len as u32);
    push_u32(&mut sub, 0); // language
    push_u32(&mut sub, sorted.len() as u32);
    for (cp, gid) in sorted {
        push_u32(&mut sub, cp);
        push_u32(&mut sub, cp);
        push_u32(&mut sub, gid);
    }

    let mut cmap = Vec::new();
    push_u16(&mut cmap, 0); // version
    push_u16(&mut cmap, 2); // numTables
    let sub_offset = 4 + 2 * 8;
    // Platform 0 (Unicode) encoding 4 (full repertoire)
    push_u16(&mut cmap, 0);
    push_u16(&mut cmap, 4);
    push_u32(&mut cmap, sub_offset as u32);
    // Platform 3 (Windows) encoding 10 (Unicode full repertoire)
    push_u16(&mut cmap, 3);
    push_u16(&mut cmap, 10);
    push_u32(&mut cmap, sub_offset as u32);
    cmap.extend_from_slice(&sub);
    cmap
}

fn assemble_sfnt(mut tables: Vec<(&[u8; 4], Vec<u8>)>) -> Vec<u8> {
    tables.sort_by_key(|(tag, _)| **tag);
    let num_tables = tables.len() as u16;
    let mut entry_selector = 0u16;
    let mut max_pow2 = 1u16;
    while max_pow2 * 2 <= num_tables {
        max_pow2 *= 2;
        entry_selector += 1;
    }
    let search_range = max_pow2 * 16;
    let range_shift = num_tables * 16 - search_range;

    let mut font = Vec::new();
    push_u32(&mut font, 0x0001_0000);
    push_u16(&mut font, num_tables);
    push_u16(&mut font, search_range);
    push_u16(&mut font, entry_selector);
    push_u16(&mut font, range_shift);

    let mut offset = 12 + tables.len() * 16;
    for (tag, data) in &tables {
        font.extend_from_slice(*tag);
        push_u32(&mut font, 0); // checkSum
        push_u32(&mut font, offset as u32);
        push_u32(&mut font, data.len() as u32);
        offset += (data.len() + 3) & !3;
    }
    for (_, data) in tables {
        font.extend_from_slice(&data);
        pad4(&mut font);
    }
    font
}

fn build_forma_test_scripts_font() -> (Vec<u8>, BTreeMap<char, u32>) {
    let chars: Vec<char> = [
        ' ', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'م', 'ر', 'ح', 'ب', 'ا', 'س', 'ل',
        'ש', 'ל', 'ו', 'ם', '中', '文', '日', '本', '한',
    ]
    .into_iter()
    .collect();
    let mut char_to_gid = BTreeMap::new();
    let mut mappings = Vec::new();
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    let mut hmtx = Vec::new();

    // gid 0: .notdef (empty)
    loca.push(0u32);
    push_u16(&mut hmtx, 500);
    push_i16(&mut hmtx, 0);

    let mut next_gid: u16 = 1;
    for ch in chars {
        if char_to_gid.contains_key(&ch) {
            continue;
        }
        let gid = next_gid;
        next_gid += 1;
        char_to_gid.insert(ch, u32::from(gid));
        mappings.push((ch as u32, u32::from(gid)));
        loca.push(glyf.len() as u32);
        if ch == ' ' {
            push_u16(&mut hmtx, 300);
            push_i16(&mut hmtx, 0);
        } else {
            let w = if ch.is_ascii_digit() { 600 } else { 800 };
            let g = rect_glyf(40, 0, (w - 40) as i16, 700);
            glyf.extend_from_slice(&g);
            push_u16(&mut hmtx, w);
            push_i16(&mut hmtx, 40);
        }
    }
    loca.push(glyf.len() as u32);
    let num_glyphs = next_gid;

    let mut loca_bytes = Vec::new();
    for off in loca {
        push_u32(&mut loca_bytes, off);
    }
    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[40..42].copy_from_slice(&1000i16.to_be_bytes());
    head[42..44].copy_from_slice(&800i16.to_be_bytes());
    head[50..52].copy_from_slice(&1i16.to_be_bytes()); // loca format 1

    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());

    let mut maxp = Vec::new();
    push_u32(&mut maxp, 0x0001_0000);
    push_u16(&mut maxp, num_glyphs);
    maxp.resize(32, 0);

    let mut post = Vec::new();
    push_u32(&mut post, 0x0003_0000);
    post.resize(32, 0);

    let cmap = build_cmap_format12(&mappings);
    // Mark Basic Latin, Hebrew, Arabic, CJK Unified Ideographs, and Hangul Syllables bits.
    let os2 = build_os2_table([1 | (1 << 11) | (1 << 13), 1 << 24, 1 << 27, 0]);
    let name = build_name_table(
        "FormaTestScripts",
        "FormaTestScripts Regular",
        "FormaTestScripts-Regular",
    );

    let font = assemble_sfnt(vec![
        (b"OS/2", os2),
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca_bytes),
        (b"maxp", maxp),
        (b"name", name),
        (b"post", post),
    ]);
    (font, char_to_gid)
}

fn build_forma_test_emoji_font() -> Vec<u8> {
    // 9 glyphs: 0=.notdef, 1=U+1F468, 2=U+1F469, 3=U+1F467, 4=U+1F466, 5=U+200D(adv 0),
    // 6=ZWJ family ligature base (COLR v0), 7=left rect layer (red), 8=right rect layer (blue).
    let g_base = rect_glyf(100, 100, 900, 700);
    let g_left = rect_glyf(0, 0, 500, 800);
    let g_right = rect_glyf(500, 0, 1000, 800);

    let mut glyf = Vec::new();
    let o1 = glyf.len() as u32;
    glyf.extend_from_slice(&g_base);
    let o2 = glyf.len() as u32;
    glyf.extend_from_slice(&g_base);
    let o3 = glyf.len() as u32;
    glyf.extend_from_slice(&g_base);
    let o4 = glyf.len() as u32;
    glyf.extend_from_slice(&g_base);
    let o5 = glyf.len() as u32; // U+200D empty
    let o6 = glyf.len() as u32; // gid 6 base painted via COLR v0
    let o7 = glyf.len() as u32;
    glyf.extend_from_slice(&g_left);
    let o8 = glyf.len() as u32;
    glyf.extend_from_slice(&g_right);
    let o9 = glyf.len() as u32;

    let mut loca = Vec::new();
    for off in [0u32, o1, o2, o3, o4, o5, o6, o7, o8, o9] {
        push_u32(&mut loca, off);
    }

    let mut hmtx = Vec::new();
    for (adv, lsb) in [
        (1000u16, 0i16),
        (1000, 100),
        (1000, 100),
        (1000, 100),
        (1000, 100),
        (0, 0),
        (1000, 0),
        (1000, 0),
        (1000, 500),
    ] {
        push_u16(&mut hmtx, adv);
        push_i16(&mut hmtx, lsb);
    }

    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[40..42].copy_from_slice(&1000i16.to_be_bytes());
    head[42..44].copy_from_slice(&800i16.to_be_bytes());
    head[50..52].copy_from_slice(&1i16.to_be_bytes());

    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[34..36].copy_from_slice(&9u16.to_be_bytes());

    let mut maxp = Vec::new();
    push_u32(&mut maxp, 0x0001_0000);
    push_u16(&mut maxp, 9);
    maxp.resize(32, 0);

    let mut post = Vec::new();
    push_u32(&mut post, 0x0003_0000);
    post.resize(32, 0);

    let cmap = build_cmap_format12(&[
        (0x200D, 5),
        (0x1F466, 4),
        (0x1F467, 3),
        (0x1F468, 1),
        (0x1F469, 2),
    ]);

    // CPAL v0: 1 palette, 2 BGRA entries (red, blue).
    let mut cpal = Vec::new();
    push_u16(&mut cpal, 0); // version
    push_u16(&mut cpal, 2); // numPaletteEntries
    push_u16(&mut cpal, 1); // numPalettes
    push_u16(&mut cpal, 2); // numColorRecords
    push_u32(&mut cpal, 14); // colorRecordsArrayOffset
    push_u16(&mut cpal, 0); // colorRecordIndices[0]
    cpal.extend_from_slice(&[0, 0, 255, 255]); // red (BGRA)
    cpal.extend_from_slice(&[255, 0, 0, 255]); // blue (BGRA)

    // COLR v0: base glyph 6 -> layers (gid 7, pal 0) + (gid 8, pal 1).
    let mut colr = Vec::new();
    push_u16(&mut colr, 0); // version
    push_u16(&mut colr, 1); // numBaseGlyphRecords
    push_u32(&mut colr, 14); // baseGlyphRecordsOffset
    push_u32(&mut colr, 20); // layerRecordsOffset
    push_u16(&mut colr, 2); // numLayerRecords
    push_u16(&mut colr, 6); // baseGlyphID = 6
    push_u16(&mut colr, 0); // firstLayerIndex
    push_u16(&mut colr, 2); // numLayers
    push_u16(&mut colr, 7); // layer 0 glyphID
    push_u16(&mut colr, 0); // layer 0 paletteIndex (red)
    push_u16(&mut colr, 8); // layer 1 glyphID
    push_u16(&mut colr, 1); // layer 1 paletteIndex (blue)

    // GSUB v1.0: ScriptList(DFLT) -> FeatureList(liga, rlig sorted alphabetically)
    // -> LookupList(lookupType = 4 ligature, [1, 5, 2, 5, 3, 5, 4] -> 6).
    let mut script_list = Vec::new();
    push_u16(&mut script_list, 1); // scriptCount
    script_list.extend_from_slice(b"DFLT");
    push_u16(&mut script_list, 8); // scriptOffset relative to script_list
    push_u16(&mut script_list, 4); // defaultLangSysOffset relative to ScriptTable
    push_u16(&mut script_list, 0); // langSysCount
    push_u16(&mut script_list, 0); // lookupOrder
    push_u16(&mut script_list, 0xFFFF); // requiredFeatureIndex
    push_u16(&mut script_list, 2); // featureIndexCount
    push_u16(&mut script_list, 0); // liga
    push_u16(&mut script_list, 1); // rlig

    // FeatureList records ordered alphabetically: b"liga" before b"rlig".
    let mut feature_list = Vec::new();
    push_u16(&mut feature_list, 2); // featureCount
    let feat0_off = (2 + 2 * 6) as u16;
    let feat1_off = feat0_off + 6;
    feature_list.extend_from_slice(b"liga");
    push_u16(&mut feature_list, feat0_off);
    feature_list.extend_from_slice(b"rlig");
    push_u16(&mut feature_list, feat1_off);
    for _ in 0..2 {
        push_u16(&mut feature_list, 0); // featureParams
        push_u16(&mut feature_list, 1); // lookupIndexCount
        push_u16(&mut feature_list, 0); // lookupListIndices[0]
    }

    let mut subtable = Vec::new();
    push_u16(&mut subtable, 1); // substFormat = 1
    push_u16(&mut subtable, 8); // coverageOffset relative to subtable
    push_u16(&mut subtable, 1); // ligatureSetCount
    push_u16(&mut subtable, 14); // ligatureSetOffsets[0] relative to subtable
    // CoverageFormat1 (offset 8, len 6): glyph [1]
    push_u16(&mut subtable, 1); // coverageFormat
    push_u16(&mut subtable, 1); // glyphCount
    push_u16(&mut subtable, 1); // glyphArray[0] = 1 (U+1F468)
    // LigatureSet (offset 14, len 4): offset 4 -> Ligature
    push_u16(&mut subtable, 1); // ligatureCount
    push_u16(&mut subtable, 4); // ligatureOffsets[0] relative to LigatureSet
    // Ligature: ligatureGlyph = 6, componentCount = 7, componentGlyphIDs = [5, 2, 5, 3, 5, 4]
    push_u16(&mut subtable, 6);
    push_u16(&mut subtable, 7);
    for gid in [5u16, 2, 5, 3, 5, 4] {
        push_u16(&mut subtable, gid);
    }

    let mut lookup_list = Vec::new();
    push_u16(&mut lookup_list, 1); // lookupCount
    push_u16(&mut lookup_list, 4); // lookupOffsets[0] relative to lookup_list
    push_u16(&mut lookup_list, 4); // lookupType = Ligature Substitution
    push_u16(&mut lookup_list, 0); // lookupFlag = 0
    push_u16(&mut lookup_list, 1); // subTableCount
    push_u16(&mut lookup_list, 8); // subTableOffsets[0] relative to Lookup
    lookup_list.extend_from_slice(&subtable);

    let script_off = 10u16;
    let feat_off = script_off + script_list.len() as u16;
    let lookup_off = feat_off + feature_list.len() as u16;
    let mut gsub = Vec::new();
    push_u16(&mut gsub, 1); // majorVersion
    push_u16(&mut gsub, 0); // minorVersion
    push_u16(&mut gsub, script_off);
    push_u16(&mut gsub, feat_off);
    push_u16(&mut gsub, lookup_off);
    gsub.extend_from_slice(&script_list);
    gsub.extend_from_slice(&feature_list);
    gsub.extend_from_slice(&lookup_list);

    let os2 = build_os2_table([0, 0, 0, 0]);
    let name = build_name_table(
        "FormaTestEmoji",
        "FormaTestEmoji Regular",
        "FormaTestEmoji-Regular",
    );

    assemble_sfnt(vec![
        (b"COLR", colr),
        (b"CPAL", cpal),
        (b"GSUB", gsub),
        (b"OS/2", os2),
        (b"cmap", cmap),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
        (b"post", post),
    ])
}

fn add_box(
    tree: &mut NodeArena,
    parent: forma_kernel::NodeId,
    styles: &mut StyleTable,
    style: Style,
) -> forma_kernel::NodeId {
    let id = tree.create_node();
    tree.insert_child(parent, id, InsertPos::Append).unwrap();
    styles.insert(id, style);
    id
}

#[test]
fn i18n_catalog_arabic_cldr_plural_categories_and_fallback() {
    let cases = [
        (0, PluralCategory::Zero),
        (1, PluralCategory::One),
        (2, PluralCategory::Two),
        (3, PluralCategory::Few),
        (11, PluralCategory::Many),
        (100, PluralCategory::Other),
        (103, PluralCategory::Few),
        (111, PluralCategory::Many),
        (200, PluralCategory::Other),
    ];
    for (count, expected) in cases {
        assert_eq!(
            plural_category_for("ar-SA", count),
            expected,
            "ar-SA count={count}"
        );
    }

    assert_eq!(plural_category_for("he-IL", 1), PluralCategory::One);
    assert_eq!(plural_category_for("iw", 2), PluralCategory::Two);
    assert_eq!(plural_category_for("he-IL", 20), PluralCategory::Many);
    assert_eq!(plural_category_for("he-IL", 10), PluralCategory::Other);
    assert_eq!(plural_category_for("zh-CN", 1), PluralCategory::Other);
    assert_eq!(plural_category_for("ja-JP", 5), PluralCategory::Other);
    assert_eq!(plural_category_for("en-US", 1), PluralCategory::One);
    assert_eq!(plural_category_for("en-US", 2), PluralCategory::Other);

    let mut cat = I18nCatalog::new("");
    assert_eq!(cat.locale(), "en");
    cat.set_locale("ar_sa");
    assert_eq!(cat.locale(), "ar-SA");
    cat.set_locale("   ");
    assert_eq!(cat.locale(), "ar-SA");

    cat.insert("en", "greeting", "Hello");
    cat.insert("ar", "greeting", "مرحبا");
    cat.insert("AR_SA", "only_sa", "السعودية");
    assert_eq!(cat.get("greeting").as_deref(), Some("مرحبا"));
    assert_eq!(cat.get("only_sa").as_deref(), Some("السعودية"));
    assert_eq!(cat.t("missing.key"), "missing.key");

    cat.insert_plural("ar-SA", "items", PluralCategory::Zero, "لا عناصر");
    cat.insert_plural("ar-SA", "items", PluralCategory::One, "عنصر واحد");
    cat.insert_plural("ar-SA", "items", PluralCategory::Two, "عنصران");
    cat.insert_plural("ar-SA", "items", PluralCategory::Few, "{count} عناصر");
    cat.insert_plural("ar-SA", "items", PluralCategory::Many, "{count} عنصرًا");
    cat.insert_plural("ar-SA", "items", PluralCategory::Other, "{count} عنصر");
    cat.insert_plural("en", "items", PluralCategory::Other, "{count} items");

    assert_eq!(cat.format_plural("items", 0), "لا عناصر");
    assert_eq!(cat.format_plural("items", 1), "عنصر واحد");
    assert_eq!(cat.format_plural("items", 2), "عنصران");
    assert_eq!(cat.format_plural("items", 3), "3 عناصر");
    assert_eq!(cat.format_plural("items", 11), "11 عنصرًا");
    assert_eq!(cat.format_plural("items", 100), "100 عنصر");

    let rtl_res = resolve(&EnvironmentInput {
        platform: Platform::MacOS,
        locale: "ar-SA",
        ..EnvironmentInput::default()
    });
    assert_eq!(rtl_res.text_direction, TextDirection::Rtl);
    assert_eq!(rtl_res.dlp_id, "dlp-apple-hig");

    let ltr_res = resolve(&EnvironmentInput {
        platform: Platform::MacOS,
        locale: "en-US",
        ..EnvironmentInput::default()
    });
    assert_eq!(ltr_res.text_direction, TextDirection::Ltr);
}

#[test]
fn rtl_layout_mirrors_flex_grid_block_and_nested_dirty_rerun() {
    let viewport = Size {
        width: 200.0,
        height: 200.0,
    };

    // Flex Row with asymmetric padding.
    let mut tree = NodeArena::new();
    let mut styles = StyleTable::new();
    let root = tree.create_node();
    styles.insert(
        root,
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Row,
            size: Size {
                width: Dimension::length(200.0),
                height: Dimension::length(100.0),
            },
            padding: forma_layout::Rect {
                left: forma_layout::LengthPercentage::length(10.0),
                right: forma_layout::LengthPercentage::length(30.0),
                top: forma_layout::LengthPercentage::length(0.0),
                bottom: forma_layout::LengthPercentage::length(0.0),
            },
            ..Style::default()
        },
    );
    let a = add_box(
        &mut tree,
        root,
        &mut styles,
        Style {
            size: Size {
                width: Dimension::length(40.0),
                height: Dimension::length(20.0),
            },
            ..Style::default()
        },
    );
    let b = add_box(
        &mut tree,
        root,
        &mut styles,
        Style {
            size: Size {
                width: Dimension::length(60.0),
                height: Dimension::length(20.0),
            },
            ..Style::default()
        },
    );

    let mut cache = LayoutCacheTable::new();
    run_layout_with_direction(
        &tree,
        root,
        viewport,
        &styles,
        &mut cache,
        LayoutDirection::Rtl,
    )
    .unwrap();
    let root_rtl = cache.final_layout(root).unwrap();
    assert_eq!(root_rtl.padding.left, 30.0);
    assert_eq!(root_rtl.padding.right, 10.0);
    assert_eq!(cache.final_layout(a).unwrap().location.x, 150.0);
    assert_eq!(cache.final_layout(b).unwrap().location.x, 90.0);

    // Direction toggle Rtl -> Ltr -> Rtl invalidates cache cleanly.
    run_layout_with_direction(
        &tree,
        root,
        viewport,
        &styles,
        &mut cache,
        LayoutDirection::Ltr,
    )
    .unwrap();
    assert_eq!(cache.final_layout(a).unwrap().location.x, 10.0);
    assert_eq!(cache.final_layout(b).unwrap().location.x, 50.0);
    run_layout_with_direction(
        &tree,
        root,
        viewport,
        &styles,
        &mut cache,
        LayoutDirection::Rtl,
    )
    .unwrap();
    assert_eq!(cache.final_layout(a).unwrap().location.x, 150.0);
    assert_eq!(cache.final_layout(b).unwrap().location.x, 90.0);

    // RowReverse double-flips back to LTR.
    let mut rr_tree = NodeArena::new();
    let mut rr_styles = StyleTable::new();
    let rr_root = rr_tree.create_node();
    rr_styles.insert(
        rr_root,
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::RowReverse,
            size: Size {
                width: Dimension::length(200.0),
                height: Dimension::length(50.0),
            },
            ..Style::default()
        },
    );
    let rr_a = add_box(
        &mut rr_tree,
        rr_root,
        &mut rr_styles,
        Style {
            size: Size {
                width: Dimension::length(40.0),
                height: Dimension::length(20.0),
            },
            ..Style::default()
        },
    );
    let mut rr_cache = LayoutCacheTable::new();
    run_layout_with_direction(
        &rr_tree,
        rr_root,
        viewport,
        &rr_styles,
        &mut rr_cache,
        LayoutDirection::Rtl,
    )
    .unwrap();
    assert_eq!(rr_cache.final_layout(rr_a).unwrap().location.x, 0.0);

    // Flex Column with narrow FlexStart child (40px in 200px) lands at x=160.
    let mut c_tree = NodeArena::new();
    let mut c_styles = StyleTable::new();
    let c_root = c_tree.create_node();
    c_styles.insert(
        c_root,
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            align_items: Some(AlignItems::FlexStart),
            size: Size {
                width: Dimension::length(200.0),
                height: Dimension::length(60.0),
            },
            ..Style::default()
        },
    );
    let c_child = add_box(
        &mut c_tree,
        c_root,
        &mut c_styles,
        Style {
            size: Size {
                width: Dimension::length(40.0),
                height: Dimension::length(20.0),
            },
            ..Style::default()
        },
    );
    let mut c_cache = LayoutCacheTable::new();
    run_layout_with_direction(
        &c_tree,
        c_root,
        viewport,
        &c_styles,
        &mut c_cache,
        LayoutDirection::Rtl,
    )
    .unwrap();
    assert_eq!(c_cache.final_layout(c_child).unwrap().location.x, 160.0);

    // 3-level nested dirty rerun: clean container + leaf grandchild must not double-mirror.
    let mut n_tree = NodeArena::new();
    let mut n_styles = StyleTable::new();
    let n_root = n_tree.create_node();
    n_styles.insert(
        n_root,
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Column,
            align_items: Some(AlignItems::FlexStart),
            size: Size {
                width: Dimension::length(200.0),
                height: Dimension::length(200.0),
            },
            ..Style::default()
        },
    );
    let container = add_box(
        &mut n_tree,
        n_root,
        &mut n_styles,
        Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Row,
            size: Size {
                width: Dimension::length(120.0),
                height: Dimension::length(60.0),
            },
            ..Style::default()
        },
    );
    let leaf = add_box(
        &mut n_tree,
        container,
        &mut n_styles,
        Style {
            size: Size {
                width: Dimension::length(30.0),
                height: Dimension::length(20.0),
            },
            ..Style::default()
        },
    );
    let sibling = add_box(
        &mut n_tree,
        n_root,
        &mut n_styles,
        Style {
            size: Size {
                width: Dimension::length(40.0),
                height: Dimension::length(20.0),
            },
            ..Style::default()
        },
    );

    let mut n_cache = LayoutCacheTable::new();
    run_layout_with_text_dpr_dir(
        &n_tree,
        n_root,
        viewport,
        &n_styles,
        &mut n_cache,
        None,
        None,
        1.5,
        LayoutDirection::Rtl,
    )
    .unwrap();
    let container_x_before = n_cache.final_layout(container).unwrap().location.x;
    let leaf_x_before = n_cache.final_layout(leaf).unwrap().location.x;
    assert_eq!(container_x_before, 80.0);
    assert_eq!(leaf_x_before, 90.0);
    assert_eq!(n_cache.final_layout(sibling).unwrap().location.x, 160.0);

    // Mutate sibling width and run dirty layout targeting only sibling.
    n_styles.insert(
        sibling,
        Style {
            size: Size {
                width: Dimension::length(50.0),
                height: Dimension::length(20.0),
            },
            ..Style::default()
        },
    );
    run_layout_with_text_dpr_dir(
        &n_tree,
        n_root,
        viewport,
        &n_styles,
        &mut n_cache,
        None,
        Some(&[sibling]),
        1.5,
        LayoutDirection::Rtl,
    )
    .unwrap();
    assert_eq!(
        n_cache.final_layout(container).unwrap().location.x,
        container_x_before
    );
    assert_eq!(
        n_cache.final_layout(leaf).unwrap().location.x,
        leaf_x_before,
        "grandchild leaf must not double-mirror on dirty rerun"
    );
    assert_eq!(n_cache.final_layout(sibling).unwrap().location.x, 150.0);
}

#[test]
fn complex_scripts_zero_tofu_rtl_bidi_and_color_emoji_pixels() {
    let (scripts_bytes, char_to_gid) = build_forma_test_scripts_font();
    let emoji_bytes = build_forma_test_emoji_font();

    let mut engine = TextEngine::new();
    assert!(engine.register_optional_font_pack(b"").is_err());
    assert!(engine.register_optional_font_pack(b"bad!").is_err());
    assert!(engine.register_optional_font_pack(&scripts_bytes).unwrap() >= 1);
    assert!(engine.register_optional_font_pack(&emoji_bytes).unwrap() >= 1);

    let script_spec_ltr = TextSpec::body()
        .with_family(FontFamily::Named("FormaTestScripts".to_owned()))
        .with_font_size(24.0)
        .with_direction(ShapeDirection::Ltr);
    let script_spec_rtl = script_spec_ltr
        .clone()
        .with_direction(ShapeDirection::Rtl)
        .with_locale(Some("ar-SA".to_owned()));

    // CJK + Hangul: zero tofu.
    let cjk = engine.shape_glyph_runs_spec("中文日本한", &script_spec_ltr, &[], None, (0.0, 0.0));
    assert!(!cjk.runs.is_empty());
    for run in &cjk.runs {
        assert!(!run.run.is_color);
        for g in &run.run.glyphs {
            assert_ne!(g.glyph_id, 0, "CJK/Hangul tofu glyph detected");
        }
    }

    // Hebrew RTL: zero tofu.
    let hebrew = engine.shape_glyph_runs_spec(
        "שלום",
        &script_spec_rtl
            .clone()
            .with_locale(Some("he-IL".to_owned())),
        &[],
        None,
        (0.0, 0.0),
    );
    assert!(!hebrew.runs.is_empty());
    for run in &hebrew.runs {
        for g in &run.run.glyphs {
            assert_ne!(g.glyph_id, 0, "Hebrew tofu glyph detected");
        }
    }

    // Arabic BiDi ("مرحبا 123"): zero tofu, RTL progression for Arabic, LTR progression for digits.
    let arabic_bidi =
        engine.shape_glyph_runs_spec("مرحبا 123", &script_spec_rtl, &[], None, (0.0, 0.0));
    assert!(!arabic_bidi.runs.is_empty());
    let mut gid_x = BTreeMap::new();
    for run in &arabic_bidi.runs {
        for g in &run.run.glyphs {
            assert_ne!(g.glyph_id, 0, "Arabic BiDi tofu glyph detected");
            gid_x.insert(g.glyph_id, g.x);
        }
    }
    let x_of = |ch: char| -> f32 {
        let gid = char_to_gid[&ch];
        *gid_x
            .get(&gid)
            .expect("expected glyph in Arabic BiDi output")
    };
    assert!(x_of('م') > x_of('ر'));
    assert!(x_of('ر') > x_of('ح'));
    assert!(x_of('ح') > x_of('ب'));
    assert!(x_of('ب') > x_of('ا'));
    assert!(x_of('1') < x_of('2'));
    assert!(x_of('2') < x_of('3'));
    assert!(x_of('3') < x_of('ا'));

    // Color emoji ZWJ sequence with transparent foreground rgba ([0, 0, 0, 0]).
    let zwj_text = "👨\u{200d}👩\u{200d}👧\u{200d}👦";
    let emoji_spec = TextSpec::body()
        .with_family(FontFamily::Named("FormaTestEmoji".to_owned()))
        .with_font_size(40.0);
    let transparent_span = TextSpanSpec {
        start: 0,
        end: zwj_text.len() as u32,
        weight: 400,
        size: 40.0,
        color: Some([0, 0, 0, 0]),
        ..TextSpanSpec::default()
    };
    let emoji =
        engine.shape_glyph_runs_spec(zwj_text, &emoji_spec, &[transparent_span], None, (8.0, 8.0));
    assert_eq!(emoji.runs.len(), 1);
    let emoji_run = &emoji.runs[0];
    assert!(
        emoji_run.run.is_color,
        "COLR v0 font must set is_color=true"
    );
    assert_eq!(emoji_run.run.rgba, [0, 0, 0, 0]);
    assert_eq!(
        emoji_run.run.glyphs.len(),
        1,
        "GSUB ZWJ ligature must collapse into 1 glyph"
    );
    assert_eq!(emoji_run.run.glyphs[0].glyph_id, 6);

    let mut backend = CpuBackend::new(64, 64);
    let bytes: Arc<[u8]> = engine
        .font_bytes(emoji_run.run.font_id)
        .expect("cached emoji font bytes");
    backend
        .register_font_bytes(emoji_run.run.font_id, bytes)
        .unwrap();
    let frame = RecordedSceneFrame {
        frame_index: 1,
        items: vec![
            SceneItem::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 64.0,
                    height: 64.0,
                },
                rgba: [0, 0, 0, 255],
                clip: None,
            },
            SceneItem::GlyphRun {
                run: emoji_run.run.clone(),
                bounds: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 64.0,
                    height: 64.0,
                },
                clip: None,
            },
        ],
    };
    backend.submit_frame(&frame).unwrap();
    let rgba = backend.readback_rgba(None).unwrap().rgba;
    let pixels = rgba.as_chunks::<4>().0;
    let has_red = pixels.iter().any(|p| p[0] > 180 && p[2] < 80 && p[3] > 200);
    let has_blue = pixels.iter().any(|p| p[2] > 180 && p[0] < 80 && p[3] > 200);
    let non_bg: Vec<(usize, usize, [u8; 4])> = pixels
        .iter()
        .enumerate()
        .filter(|(_, p)| p[0] > 0 || p[1] > 0 || p[2] > 0)
        .step_by(37)
        .take(12)
        .map(|(i, p)| (i % 64, i / 64, *p))
        .collect();
    let max_r = pixels.iter().map(|p| p[0]).max().unwrap_or(0);
    let max_b = pixels.iter().map(|p| p[2]).max().unwrap_or(0);
    assert!(
        has_red && has_blue,
        "COLR v0 emoji must render non-monochrome red and blue pixels even with rgba=[0,0,0,0] (has_red={has_red}, has_blue={has_blue}, max_r={max_r}, max_b={max_b}, glyph={:?}, bounds={:?}, non_bg={non_bg:?})",
        emoji_run.run.glyphs,
        emoji_run.bounds,
    );
}

#[test]
fn system_locale_all_platforms_return_valid_bcp47() {
    let locales = [
        ("host", query_system_locale()),
        ("macos", forma_platform::macos::query_system_locale()),
        ("win32", forma_platform::win32::query_system_locale()),
        ("linux", forma_platform::linux::query_system_locale()),
        ("ios", forma_platform::ios::query_system_locale()),
        ("android", forma_platform::android::query_system_locale()),
        (
            "harmonyos",
            forma_platform::harmonyos::query_system_locale(),
        ),
        ("web", forma_platform::web::query_system_locale()),
    ];
    for (name, loc) in locales {
        assert!(!loc.is_empty(), "{name} returned empty locale");
        assert!(
            is_valid_bcp47(&loc),
            "{name} returned invalid BCP 47 tag: {loc:?}"
        );
    }
}
