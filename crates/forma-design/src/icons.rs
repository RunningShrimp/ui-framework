//! 零依赖 24×24 矢量图标注册表([`IconId`], `no_std + alloc`, 取代 ASCII 图标拼接)。

use alloc::vec;
use alloc::vec::Vec;

use forma_kernel::{Path, SceneItem};

/// 图标标准设计视口边长(dp)。
pub const ICON_VIEWBOX: f32 = 24.0;

/// 内置语义矢量图标枚举(16 枚高频 UI 图标)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum IconId {
    /// 对勾/确认。
    Check,
    /// 关闭/叉号。
    Close,
    /// 右尖括号。
    ChevronRight,
    /// 下尖括号。
    ChevronDown,
    /// 左尖括号。
    ChevronLeft,
    /// 上尖括号。
    ChevronUp,
    /// 加号。
    Plus,
    /// 减号。
    Minus,
    /// 搜索放大镜。
    Search,
    /// 汉堡菜单。
    Menu,
    /// 设置齿轮简化符。
    Settings,
    /// 信息圆标。
    Info,
    /// 警告三角。
    Warning,
    /// 错误圆叉。
    Error,
    /// 左箭头。
    ArrowLeft,
    /// 右箭头。
    ArrowRight,
}

/// 全部 16 枚内置矢量图标列表。
pub const ALL_ICONS: [IconId; 16] = [
    IconId::Check,
    IconId::Close,
    IconId::ChevronRight,
    IconId::ChevronDown,
    IconId::ChevronLeft,
    IconId::ChevronUp,
    IconId::Plus,
    IconId::Minus,
    IconId::Search,
    IconId::Menu,
    IconId::Settings,
    IconId::Info,
    IconId::Warning,
    IconId::Error,
    IconId::ArrowLeft,
    IconId::ArrowRight,
];

/// 按目标像素尺寸生成缩放后的 24×24 基准矢量 [`Path`]。
#[must_use]
pub fn icon_path(id: IconId, size_px: f32) -> Path {
    let s = if size_px.is_finite() && size_px > 0.0 {
        size_px / ICON_VIEWBOX
    } else {
        1.0
    };
    let mut p = Path::new();
    let mv = |p: &mut Path, x: f32, y: f32| p.move_to(x * s, y * s);
    let ln = |p: &mut Path, x: f32, y: f32| p.line_to(x * s, y * s);

    match id {
        IconId::Check => {
            mv(&mut p, 4.0, 12.5);
            ln(&mut p, 9.5, 18.0);
            ln(&mut p, 20.0, 6.5);
        }
        IconId::Close => {
            mv(&mut p, 6.0, 6.0);
            ln(&mut p, 18.0, 18.0);
            mv(&mut p, 18.0, 6.0);
            ln(&mut p, 6.0, 18.0);
        }
        IconId::ChevronRight => {
            mv(&mut p, 9.0, 6.0);
            ln(&mut p, 15.0, 12.0);
            ln(&mut p, 9.0, 18.0);
        }
        IconId::ChevronDown => {
            mv(&mut p, 6.0, 9.0);
            ln(&mut p, 12.0, 15.0);
            ln(&mut p, 18.0, 9.0);
        }
        IconId::ChevronLeft => {
            mv(&mut p, 15.0, 6.0);
            ln(&mut p, 9.0, 12.0);
            ln(&mut p, 15.0, 18.0);
        }
        IconId::ChevronUp => {
            mv(&mut p, 6.0, 15.0);
            ln(&mut p, 12.0, 9.0);
            ln(&mut p, 18.0, 15.0);
        }
        IconId::Plus => {
            mv(&mut p, 12.0, 5.0);
            ln(&mut p, 12.0, 19.0);
            mv(&mut p, 5.0, 12.0);
            ln(&mut p, 19.0, 12.0);
        }
        IconId::Minus => {
            mv(&mut p, 5.0, 12.0);
            ln(&mut p, 19.0, 12.0);
        }
        IconId::Search => {
            add_diamond_circle(&mut p, 10.5, 10.5, 6.0, s);
            mv(&mut p, 15.0, 15.0);
            ln(&mut p, 20.0, 20.0);
        }
        IconId::Menu => {
            mv(&mut p, 4.0, 6.0);
            ln(&mut p, 20.0, 6.0);
            mv(&mut p, 4.0, 12.0);
            ln(&mut p, 20.0, 12.0);
            mv(&mut p, 4.0, 18.0);
            ln(&mut p, 20.0, 18.0);
        }
        IconId::Settings => {
            add_diamond_circle(&mut p, 12.0, 12.0, 7.5, s);
            add_diamond_circle(&mut p, 12.0, 12.0, 3.0, s);
        }
        IconId::Info => {
            add_diamond_circle(&mut p, 12.0, 12.0, 9.0, s);
            mv(&mut p, 12.0, 10.5);
            ln(&mut p, 12.0, 16.5);
            mv(&mut p, 12.0, 7.5);
            ln(&mut p, 12.0, 8.2);
        }
        IconId::Warning => {
            mv(&mut p, 12.0, 3.5);
            ln(&mut p, 21.0, 19.5);
            ln(&mut p, 3.0, 19.5);
            p.close();
            mv(&mut p, 12.0, 9.5);
            ln(&mut p, 12.0, 14.0);
            mv(&mut p, 12.0, 16.5);
            ln(&mut p, 12.0, 17.2);
        }
        IconId::Error => {
            add_diamond_circle(&mut p, 12.0, 12.0, 9.0, s);
            mv(&mut p, 9.0, 9.0);
            ln(&mut p, 15.0, 15.0);
            mv(&mut p, 15.0, 9.0);
            ln(&mut p, 9.0, 15.0);
        }
        IconId::ArrowLeft => {
            mv(&mut p, 19.0, 12.0);
            ln(&mut p, 5.0, 12.0);
            mv(&mut p, 11.0, 6.0);
            ln(&mut p, 5.0, 12.0);
            ln(&mut p, 11.0, 18.0);
        }
        IconId::ArrowRight => {
            mv(&mut p, 5.0, 12.0);
            ln(&mut p, 19.0, 12.0);
            mv(&mut p, 13.0, 6.0);
            ln(&mut p, 19.0, 12.0);
            ln(&mut p, 13.0, 18.0);
        }
    }
    p
}

/// 生成可直接交给渲染后端的图标 [`SceneItem`] 列表。
#[must_use]
pub fn icon_scene_items(
    id: IconId,
    size_px: f32,
    color: [u8; 4],
    _stroke_width: f32,
) -> Vec<SceneItem> {
    vec![SceneItem::Path {
        path: icon_path(id, size_px),
        rgba: color,
        clip: None,
    }]
}

fn add_diamond_circle(p: &mut Path, cx: f32, cy: f32, r: f32, s: f32) {
    let k = r * 0.552_284_8;
    p.move_to((cx + r) * s, cy * s);
    p.cubic_to(
        (cx + r) * s,
        (cy + k) * s,
        (cx + k) * s,
        (cy + r) * s,
        cx * s,
        (cy + r) * s,
    );
    p.cubic_to(
        (cx - k) * s,
        (cy + r) * s,
        (cx - r) * s,
        (cy + k) * s,
        (cx - r) * s,
        cy * s,
    );
    p.cubic_to(
        (cx - r) * s,
        (cy - k) * s,
        (cx - k) * s,
        (cy - r) * s,
        cx * s,
        (cy - r) * s,
    );
    p.cubic_to(
        (cx + k) * s,
        (cy - r) * s,
        (cx + r) * s,
        (cy - k) * s,
        (cx + r) * s,
        cy * s,
    );
    p.close();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn all_icons_produce_non_empty_paths_and_scene_items() {
        for size in [16.0, 24.0] {
            for id in ALL_ICONS {
                let path = icon_path(id, size);
                assert!(!path.is_empty(), "{id:?} path empty at {size}px");
                let items = icon_scene_items(id, size, [17, 24, 39, 255], 1.5);
                assert_eq!(items.len(), 1);
                assert!(matches!(items[0], SceneItem::Path { .. }));
            }
        }
    }
}
