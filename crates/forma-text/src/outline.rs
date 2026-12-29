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
}
