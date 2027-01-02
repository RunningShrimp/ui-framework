//! Packable runtime font-pack metadata and validation (`SPEC-V5-06-R4`).
//!
//! Keeps `wasm32` / `web-slim` free of mandatory embedded Arabic/CJK/Emoji blobs while
//! allowing desktop/mobile/web hosts to mount verified SFNT/TTC font packs at runtime.

/// Upper byte bound for a single runtime font pack (32 MiB; DoS guard).
pub const MAX_FONT_PACK_BYTES: usize = 32 * 1024 * 1024;

/// Representative codepoint probes shared with `TextEngine::register_font_bytes_internal`.
pub(crate) const SCRIPT_PROBES: [([u8; 4], &[char]); 8] = [
    (*b"Hani", &['中', '布']),
    (*b"Hira", &['あ']),
    (*b"Kana", &['ア']),
    (*b"Hang", &['한']),
    (*b"Arab", &['م', 'ع', 'ر', 'ب']),
    (*b"Hebr", &['ש', 'א']),
    (*b"Deva", &['अ']),
    (*b"Thai", &['ก']),
];

/// Category of a dynamically loadable or optionally embedded font pack (`SPEC-V5-06-R4`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontPackKind {
    /// Latin / Western script pack.
    Latin,
    /// CJK (`Hani`/`Hira`/`Kana`/`Hang`) pack.
    Cjk,
    /// Arabic (`Arab`) shaping/fallback pack.
    Arabic,
    /// Color or monochrome Emoji (`GenericFamily::Emoji`) pack.
    Emoji,
}

/// Flat owned metadata describing an external or split font pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontPackDescriptor {
    /// Semantic pack category.
    pub kind: FontPackKind,
    /// Stable pack identifier (e.g. `"noto-sans-sc-v1"`).
    pub id: String,
    /// Expected payload byte length.
    pub byte_len: usize,
    /// Lowercase SHA-256 hex digest of the raw font payload.
    pub sha256_hex: String,
    /// OpenType 4-byte script tags carried by the pack.
    pub scripts: Vec<[u8; 4]>,
}

/// Report returned by [`crate::TextEngine::register_font_pack`].
///
/// Intentionally omits `Default` because a successful report always carries a concrete
/// [`FontPackKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontPackLoadReport {
    /// Requested pack category registered for this payload.
    pub kind: FontPackKind,
    /// Number of faces successfully registered into `fontique`.
    pub faces_registered: usize,
    /// `true` when at least one face carries color glyph tables (`COLR`/`sbix`/`CBDT`/`SVG`).
    pub has_color_emoji: bool,
    /// Matched script flags indexed identically to [`SCRIPT_PROBES`].
    pub matched_scripts: [bool; 8],
}

/// Validate a font pack slice before handing bytes to `fontique`.
///
/// Returns the validated face count (`>= 1`). Rejects empty, oversized (`> MAX_FONT_PACK_BYTES`),
/// bad-magic, and unparseable SFNT/TTC payloads without panicking.
pub(crate) fn validate_font_pack_bytes(bytes: &[u8]) -> Result<usize, forma_kernel::FormaError> {
    if bytes.len() < 4 {
        return Err(forma_kernel::FormaError::InvalidOperation {
            reason: "font pack is empty or truncated".to_owned(),
        });
    }
    if bytes.len() > MAX_FONT_PACK_BYTES {
        return Err(forma_kernel::FormaError::InvalidOperation {
            reason: format!(
                "font pack size {} exceeds MAX_FONT_PACK_BYTES ({MAX_FONT_PACK_BYTES})",
                bytes.len()
            ),
        });
    }
    let magic = &bytes[..4];
    let valid_magic = matches!(
        magic,
        [0x00, 0x01, 0x00, 0x00] | b"OTTO" | b"true" | b"ttcf" | b"typ1"
    );
    if !valid_magic {
        return Err(forma_kernel::FormaError::InvalidOperation {
            reason: "font pack has invalid SFNT/TTC magic".to_owned(),
        });
    }
    if magic == b"ttcf" {
        let Some(count) = crate::outline::sfnt_collection_len(bytes) else {
            return Err(forma_kernel::FormaError::InvalidOperation {
                reason: "TTC font pack contains zero faces".to_owned(),
            });
        };
        for idx in 0..count {
            if crate::outline::validate_sfnt_face(bytes, idx).is_none() {
                return Err(forma_kernel::FormaError::InvalidOperation {
                    reason: format!("TTC font pack failed SFNT validation at face {idx}"),
                });
            }
        }
        Ok(count as usize)
    } else if crate::outline::validate_sfnt_face(bytes, 0).is_none() {
        Err(forma_kernel::FormaError::InvalidOperation {
            reason: "font pack failed SFNT header validation".to_owned(),
        })
    } else {
        Ok(1)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::sync::Arc;

    use super::*;
    use crate::{TextEngine, TextSpec};

    #[cfg(feature = "embedded-cjk-font")]
    const CJK_OTF: &[u8] = include_bytes!("../assets/NotoSansSC-Regular.otf");
    #[cfg(feature = "embedded-latin-font")]
    const LATIN_TTF: &[u8] = include_bytes!("../assets/NotoSans-Regular.ttf");

    #[test]
    fn font_pack_registers_scripts_emoji_and_rejects_invalid_or_oversize() {
        let mut engine = TextEngine::new();

        // Empty payload rejected.
        assert!(matches!(
            engine.register_font_pack(FontPackKind::Cjk, Arc::from(&[][..])),
            Err(forma_kernel::FormaError::InvalidOperation { .. })
        ));

        // Corrupt magic rejected.
        assert!(matches!(
            engine.register_font_pack(FontPackKind::Arabic, Arc::from(&b"NOPE1234"[..])),
            Err(forma_kernel::FormaError::InvalidOperation { .. })
        ));

        // Truncated TTC collection rejected without panicking.
        assert!(matches!(
            engine.register_font_pack(FontPackKind::Emoji, Arc::from(&b"ttcf\0\x01\0\0"[..])),
            Err(forma_kernel::FormaError::InvalidOperation { .. })
        ));

        // Oversized payload (> 32 MiB) rejected before parsing.
        let mut huge = vec![0u8; MAX_FONT_PACK_BYTES + 1];
        huge[..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]);
        assert!(matches!(
            engine.register_font_pack(FontPackKind::Cjk, Arc::from(huge)),
            Err(forma_kernel::FormaError::InvalidOperation { .. })
        ));

        #[cfg(feature = "embedded-latin-font")]
        {
            let report = engine
                .register_font_pack(FontPackKind::Latin, Arc::from(LATIN_TTF))
                .expect("valid Latin pack registers");
            assert_eq!(report.kind, FontPackKind::Latin);
            assert!(report.faces_registered >= 1);
            assert!(engine.loaded_font_packs().contains(&FontPackKind::Latin));
            // Duplicate registration deduplicates loaded_packs while remaining idempotent.
            let _ = engine
                .register_font_pack(FontPackKind::Latin, Arc::from(LATIN_TTF))
                .expect("idempotent re-register");
            assert_eq!(
                engine
                    .loaded_font_packs()
                    .iter()
                    .filter(|&&k| k == FontPackKind::Latin)
                    .count(),
                1
            );
            assert!(engine.has_glyph_for_char('A'));
        }

        #[cfg(feature = "embedded-cjk-font")]
        {
            let report = engine
                .register_font_pack(FontPackKind::Cjk, Arc::from(CJK_OTF))
                .expect("valid CJK pack registers");
            assert_eq!(report.kind, FontPackKind::Cjk);
            assert!(report.faces_registered >= 1);
            assert!(report.matched_scripts[0], "Hani script probe must match");
            assert!(engine.has_glyph_for_char('你'));
            let spec = TextSpec::body().with_embedded_noto(false);
            assert_eq!(engine.missing_glyph_count("你好", &spec), 0);
        }
    }
}
