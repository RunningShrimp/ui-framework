//! 零外部依赖内置矢量图标注册表(24×24 viewBox,闭合实心轮廓)。
//!
//! `forma-render` 对 `SceneItem::Path` 仅执行填充光栅化；全部 25 个内置图标均编码为
//! 闭合轮廓，`filled: false` 的自定义描边路径在 [`IconRegistry::to_scene_item`] 中
//! 展开为宽度为 `stroke_width` 的闭合四边形。

use alloc::borrow::Cow;
use alloc::vec::Vec;
use forma_kernel::{Path, Rect, SceneItem};

use crate::math::sqrt_f32;

/// 图标语义标识(`#[non_exhaustive]`，保留扩展槽位)。
#[non_exhaustive]
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Ord, PartialOrd)]
pub enum IconId {
    /// 勾选。
    Check,
    /// 减号。
    Minus,
    /// 加号。
    Plus,
    /// 关闭。
    Close,
    /// 向上折叠箭头。
    ChevronUp,
    /// 向下折叠箭头。
    ChevronDown,
    /// 向左折叠箭头。
    ChevronLeft,
    /// 向右折叠箭头。
    ChevronRight,
    /// 向上箭头。
    ArrowUp,
    /// 向下箭头。
    ArrowDown,
    /// 搜索放大镜。
    Search,
    /// 水平省略号。
    MoreHorizontal,
    /// 垂直省略号。
    MoreVertical,
    /// 信息。
    Info,
    /// 警告。
    Warning,
    /// 错误。
    Error,
    /// 成功。
    Success,
    /// 日历。
    Calendar,
    /// 文件夹(闭合)。
    Folder,
    /// 文件夹(展开)。
    FolderOpen,
    /// 文件。
    File,
    /// 复制。
    Copy,
    /// 删除。
    Trash,
    /// 设置。
    Settings,
    /// 全球/语言。
    Globe,
    /// 自定义图标 ID。
    Custom(u32),
}

impl IconId {
    /// 全部 25 个内置图标枚举值。
    pub const BUILTINS: [Self; 25] = [
        Self::Check,
        Self::Minus,
        Self::Plus,
        Self::Close,
        Self::ChevronUp,
        Self::ChevronDown,
        Self::ChevronLeft,
        Self::ChevronRight,
        Self::ArrowUp,
        Self::ArrowDown,
        Self::Search,
        Self::MoreHorizontal,
        Self::MoreVertical,
        Self::Info,
        Self::Warning,
        Self::Error,
        Self::Success,
        Self::Calendar,
        Self::Folder,
        Self::FolderOpen,
        Self::File,
        Self::Copy,
        Self::Trash,
        Self::Settings,
        Self::Globe,
    ];
}

/// 图标路径单条命令(viewBox 局部坐标)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum IconCmd {
    /// 移动到起点。
    MoveTo(f32, f32),
    /// 直线段。
    LineTo(f32, f32),
    /// 二次贝塞尔曲线。
    QuadTo(f32, f32, f32, f32),
    /// 三次贝塞尔曲线。
    CubicTo(f32, f32, f32, f32, f32, f32),
    /// 闭合当前子路径。
    Close,
}

/// 图标几何定义。
#[derive(Clone, Debug, PartialEq)]
pub struct IconPath {
    /// 逻辑视口尺寸(内置图标统一为 `24.0`)。
    pub view_box: f32,
    /// 命令序列。
    pub commands: Cow<'static, [IconCmd]>,
    /// `true` 为闭合实心轮廓;`false` 为开放描边(展开为四边形)。
    pub filled: bool,
    /// `filled == false` 时的描边宽度(viewBox 单位)。
    pub stroke_width: f32,
}

// 4-segment cubic Bezier circle constant (4/3 * (sqrt(2) - 1)).
const K: f32 = 0.552_284_8;

// Compact DSL: `M x y ... Z` poly, `R`/`r` CW/CCW rect, `E`/`e` CW/CCW ellipse, `O` ring (r=10/8).
fn icon_spec(id: IconId) -> Option<&'static str> {
    Some(match id {
        IconId::Check => "M 4.8 12.48 10.08 17.76 19.68 7.2 17.52 5.04 10.08 13.44 6.96 10.32 Z",
        IconId::Minus => "R 4 11 20 13",
        IconId::Plus => "M 11 4 13 4 13 11 20 11 20 13 13 13 13 20 11 20 11 13 4 13 4 11 11 11 Z",
        IconId::Close => "M 6.4 5 19 17.6 17.6 19 5 6.4 Z M 17.6 5 19 6.4 6.4 19 5 17.6 Z",
        IconId::ChevronUp => "M 5 15 12 8 19 15 17.5 16.5 12 11 6.5 16.5 Z",
        IconId::ChevronDown => "M 5 9 6.5 7.5 12 13 17.5 7.5 19 9 12 16 Z",
        IconId::ChevronLeft => "M 15 5 16.5 6.5 11 12 16.5 17.5 15 19 8 12 Z",
        IconId::ChevronRight => "M 9 5 16 12 9 19 7.5 17.5 13 12 7.5 6.5 Z",
        IconId::ArrowUp => "M 12 4 19 11 17.5 12.5 13 8 13 20 11 20 11 8 6.5 12.5 5 11 Z",
        IconId::ArrowDown => "M 11 4 13 4 13 16 17.5 11.5 19 13 12 20 5 13 6.5 11.5 11 16 Z",
        IconId::Search => "E 10.5 10.5 7 7 e 10.5 10.5 5 5 M 16 14.6 20.6 19.2 19.2 20.6 14.6 16 Z",
        IconId::MoreHorizontal => "E 5 12 2 2 E 12 12 2 2 E 19 12 2 2",
        IconId::MoreVertical => "E 12 5 2 2 E 12 12 2 2 E 12 19 2 2",
        IconId::Info => "O R 11 7 13 9 R 11 11 13 17",
        IconId::Warning => {
            "M 12 2.5 22 20.5 2 20.5 Z M 12 6.2 5.2 18.5 18.8 18.5 Z R 11 9.5 13 14.2 R 11 15.6 13 17.4"
        }
        IconId::Error => {
            "O M 8.8 7.6 16.4 15.2 15.2 16.4 7.6 8.8 Z M 15.2 7.6 16.4 8.8 8.8 16.4 7.6 15.2 Z"
        }
        IconId::Success => "O M 7.4 12.2 10.6 15.4 16.8 8.8 15.4 7.4 10.6 12.6 8.8 10.8 Z",
        IconId::Calendar => "R 3 5 21 21 r 5 10 19 19 R 7 2.5 9 5.5 R 15 2.5 17 5.5",
        IconId::Folder => "M 2 5 9.5 5 11.5 7.5 22 7.5 22 19.5 2 19.5 Z",
        IconId::FolderOpen => {
            "M 2 5 9.5 5 11.5 7.5 20 7.5 20 10 4 10 2 18 Z M 5 11.5 22.5 11.5 20 19.5 2.5 19.5 Z"
        }
        IconId::File => {
            "M 5 2 14.5 2 19.5 7 19.5 22 5 22 Z M 7 4 7 20 17.5 20 17.5 8 13.5 8 13.5 4 Z"
        }
        IconId::Copy => "M 3 3 15 3 15 5 5 5 5 15 3 15 Z R 8 8 21 21 r 10 10 19 19",
        IconId::Trash => {
            "M 3 5.5 8.5 5.5 9.5 3 14.5 3 15.5 5.5 21 5.5 21 7.5 3 7.5 Z M 5 9 19 9 17.5 21 6.5 21 Z M 7.2 11 8.3 19 15.7 19 16.8 11 Z R 10 12.2 11.3 17.8 R 12.7 12.2 14 17.8"
        }
        IconId::Settings => {
            "M 10 2 14 2 14.6 5.2 17.4 3.8 20.2 6.6 18.8 9.4 22 10 22 14 18.8 14.6 20.2 17.4 17.4 20.2 14.6 18.8 14 22 10 22 9.4 18.8 6.6 20.2 3.8 17.4 5.2 14.6 2 14 2 10 5.2 9.4 3.8 6.6 6.6 3.8 9.4 5.2 Z e 12 12 3.5 3.5"
        }
        IconId::Globe => "O R 3.5 11.2 20.5 12.8 E 12 12 4.5 9 e 12 12 3 7.8",
        IconId::Custom(_) => return None,
    })
}

fn push_ellipse(out: &mut Vec<IconCmd>, cx: f32, cy: f32, rx: f32, ry: f32, cw: bool) {
    let sx = if cw { rx } else { -rx };
    let (kx, ky, x0, x1, y0, y1) = (sx * K, ry * K, cx + sx, cx - sx, cy - ry, cy + ry);
    out.extend([
        IconCmd::MoveTo(cx, y0),
        IconCmd::CubicTo(cx + kx, y0, x0, cy - ky, x0, cy),
        IconCmd::CubicTo(x0, cy + ky, cx + kx, y1, cx, y1),
        IconCmd::CubicTo(cx - kx, y1, x1, cy + ky, x1, cy),
        IconCmd::CubicTo(x1, cy - ky, cx - kx, y0, cx, y0),
        IconCmd::Close,
    ]);
}

fn expand_spec(spec: &str) -> Vec<IconCmd> {
    let toks: Vec<&str> = spec.split_ascii_whitespace().collect();
    let (mut out, mut i) = (Vec::new(), 0);
    let num = |idx: usize| toks.get(idx).and_then(|s| s.parse::<f32>().ok());
    while let Some(&op) = toks.get(i) {
        i += 1;
        match op {
            "M" => {
                let mut first = true;
                while let (Some(x), Some(y)) = (num(i), num(i + 1)) {
                    out.push(if first {
                        IconCmd::MoveTo(x, y)
                    } else {
                        IconCmd::LineTo(x, y)
                    });
                    first = false;
                    i += 2;
                }
            }
            "Z" => out.push(IconCmd::Close),
            "R" | "r" => {
                if let (Some(x0), Some(y0), Some(x1), Some(y1)) =
                    (num(i), num(i + 1), num(i + 2), num(i + 3))
                {
                    let (a, b) = if op == "R" {
                        ((x1, y0), (x0, y1))
                    } else {
                        ((x0, y1), (x1, y0))
                    };
                    out.extend([
                        IconCmd::MoveTo(x0, y0),
                        IconCmd::LineTo(a.0, a.1),
                        IconCmd::LineTo(x1, y1),
                        IconCmd::LineTo(b.0, b.1),
                        IconCmd::Close,
                    ]);
                    i += 4;
                }
            }
            "E" | "e" => {
                if let (Some(cx), Some(cy), Some(rx), Some(ry)) =
                    (num(i), num(i + 1), num(i + 2), num(i + 3))
                {
                    push_ellipse(&mut out, cx, cy, rx, ry, op == "E");
                    i += 4;
                }
            }
            "O" => {
                push_ellipse(&mut out, 12.0, 12.0, 10.0, 10.0, true);
                push_ellipse(&mut out, 12.0, 12.0, 8.0, 8.0, false);
            }
            _ => {}
        }
    }
    out
}

fn step_quad(path: &mut Path, cur: &mut (f32, f32), p1: (f32, f32), hw: f32) {
    let p0 = *cur;
    *cur = p1;
    let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
    let len = sqrt_f32(dx * dx + dy * dy);
    if len <= 1e-6 || hw <= 0.0 {
        return;
    }
    let (nx, ny) = (-dy / len * hw, dx / len * hw);
    path.move_to(p0.0 + nx, p0.1 + ny);
    path.line_to(p1.0 + nx, p1.1 + ny);
    path.line_to(p1.0 - nx, p1.1 - ny);
    path.line_to(p0.0 - nx, p0.1 - ny);
    path.close();
}

/// 内置 + 自定义图标注册表。
#[derive(Clone, Debug, Default)]
pub struct IconRegistry {
    custom: Vec<(u32, IconPath)>,
    #[cfg(feature = "std")]
    builtin_cache: Vec<(IconId, IconPath)>,
}

impl IconRegistry {
    /// 创建包含全部 25 个内置图标的注册表。
    #[must_use]
    pub fn with_builtins() -> Self {
        Self::default()
    }

    /// 返回进程级缓存的 25 个预解析内置图标注册表(零重复 DSL 解析)。
    #[cfg(feature = "std")]
    #[must_use]
    pub fn builtins() -> &'static Self {
        static BUILTINS: std::sync::OnceLock<IconRegistry> = std::sync::OnceLock::new();
        BUILTINS.get_or_init(|| {
            let mut reg = Self::default();
            for id in IconId::BUILTINS {
                if let Some(spec) = icon_spec(id) {
                    reg.builtin_cache.push((
                        id,
                        IconPath {
                            view_box: 24.0,
                            commands: Cow::Owned(expand_spec(spec)),
                            filled: true,
                            stroke_width: 0.0,
                        },
                    ));
                }
            }
            reg
        })
    }

    /// 注册或覆盖自定义图标(`IconId::Custom(id)`)。
    pub fn register(&mut self, id: u32, path: IconPath) {
        if let Some((_, slot)) = self.custom.iter_mut().find(|(k, _)| *k == id) {
            *slot = path;
        } else {
            self.custom.push((id, path));
        }
    }

    /// 查询图标定义(无借用生命周期返回)。
    #[must_use]
    pub fn get(&self, id: IconId) -> Option<IconPath> {
        match id {
            IconId::Custom(cid) => self
                .custom
                .iter()
                .find(|(k, _)| *k == cid)
                .map(|(_, v)| v.clone()),
            other => {
                #[cfg(feature = "std")]
                if let Some((_, cached)) = self.builtin_cache.iter().find(|(k, _)| *k == other) {
                    return Some(cached.clone());
                }
                Some(IconPath {
                    view_box: 24.0,
                    commands: Cow::Owned(expand_spec(icon_spec(other)?)),
                    filled: true,
                    stroke_width: 0.0,
                })
            }
        }
    }

    /// 将图标投影到目标矩形并产出 `SceneItem::Path`。
    #[must_use]
    pub fn to_scene_item(
        &self,
        id: IconId,
        rect: Rect,
        rgba: [u8; 4],
        clip: Option<Rect>,
    ) -> Option<SceneItem> {
        #[cfg(feature = "std")]
        let cached_ref = match id {
            IconId::Custom(cid) => self.custom.iter().find(|(k, _)| *k == cid).map(|(_, v)| v),
            other => self
                .builtin_cache
                .iter()
                .find(|(k, _)| *k == other)
                .map(|(_, v)| v),
        };
        #[cfg(not(feature = "std"))]
        let cached_ref = match id {
            IconId::Custom(cid) => self.custom.iter().find(|(k, _)| *k == cid).map(|(_, v)| v),
            _ => None,
        };
        let owned_fallback;
        let icon = if let Some(icon) = cached_ref {
            icon
        } else {
            owned_fallback = self.get(id)?;
            &owned_fallback
        };
        let s = rect.width.min(rect.height);
        if !icon.view_box.is_finite() || icon.view_box <= 0.0 || !s.is_finite() || s <= 0.0 {
            return None;
        }
        let (ox, oy) = (
            rect.x + (rect.width - s) * 0.5,
            rect.y + (rect.height - s) * 0.5,
        );
        let scale = s / icon.view_box;
        let pt = |x: f32, y: f32| (ox + x * scale, oy + y * scale);
        let mut path = Path::new();
        let hw = (icon.stroke_width * 0.5 * scale).max(0.5);
        let (mut cur, mut start) = ((ox, oy), (ox, oy));
        for cmd in icon.commands.iter() {
            if icon.filled {
                match *cmd {
                    IconCmd::MoveTo(x, y) => {
                        let p = pt(x, y);
                        path.move_to(p.0, p.1);
                    }
                    IconCmd::LineTo(x, y) => {
                        let p = pt(x, y);
                        path.line_to(p.0, p.1);
                    }
                    IconCmd::QuadTo(cx, cy, x, y) => {
                        let (c, e) = (pt(cx, cy), pt(x, y));
                        path.quad_to(c.0, c.1, e.0, e.1);
                    }
                    IconCmd::CubicTo(x1, y1, x2, y2, x, y) => {
                        let (a, b, e) = (pt(x1, y1), pt(x2, y2), pt(x, y));
                        path.cubic_to(a.0, a.1, b.0, b.1, e.0, e.1);
                    }
                    IconCmd::Close => path.close(),
                }
            } else {
                match *cmd {
                    IconCmd::MoveTo(x, y) => {
                        cur = pt(x, y);
                        start = cur;
                    }
                    IconCmd::LineTo(x, y) => step_quad(&mut path, &mut cur, pt(x, y), hw),
                    IconCmd::QuadTo(cx, cy, x, y) => {
                        let (p0, c, e) = (cur, pt(cx, cy), pt(x, y));
                        for k in 1..=6 {
                            let (t, m) = (k as f32 / 6.0, 1.0 - k as f32 / 6.0);
                            step_quad(
                                &mut path,
                                &mut cur,
                                (
                                    m * m * p0.0 + 2.0 * m * t * c.0 + t * t * e.0,
                                    m * m * p0.1 + 2.0 * m * t * c.1 + t * t * e.1,
                                ),
                                hw,
                            );
                        }
                    }
                    IconCmd::CubicTo(x1, y1, x2, y2, x, y) => {
                        let (p0, a, b, e) = (cur, pt(x1, y1), pt(x2, y2), pt(x, y));
                        for k in 1..=8 {
                            let (t, m) = (k as f32 / 8.0, 1.0 - k as f32 / 8.0);
                            let (m2, t2) = (m * m, t * t);
                            step_quad(
                                &mut path,
                                &mut cur,
                                (
                                    m2 * m * p0.0
                                        + 3.0 * m2 * t * a.0
                                        + 3.0 * m * t2 * b.0
                                        + t2 * t * e.0,
                                    m2 * m * p0.1
                                        + 3.0 * m2 * t * a.1
                                        + 3.0 * m * t2 * b.1
                                        + t2 * t * e.1,
                                ),
                                hw,
                            );
                        }
                    }
                    IconCmd::Close => step_quad(&mut path, &mut cur, start, hw),
                }
            }
        }
        Some(SceneItem::Path { path, rgba, clip })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use alloc::vec;

    use forma_kernel::PathCommand;

    use super::*;

    fn signed_area(commands: &[PathCommand]) -> f32 {
        let mut area = 0.0_f32;
        let mut start = (0.0_f32, 0.0_f32);
        let mut cur = (0.0_f32, 0.0_f32);
        for cmd in commands {
            match *cmd {
                PathCommand::MoveTo(x, y) => {
                    start = (x, y);
                    cur = (x, y);
                }
                PathCommand::LineTo(x, y) => {
                    area += cur.0 * y - x * cur.1;
                    cur = (x, y);
                }
                PathCommand::QuadTo(_, _, x, y) | PathCommand::CubicTo(_, _, _, _, x, y) => {
                    area += cur.0 * y - x * cur.1;
                    cur = (x, y);
                }
                PathCommand::Close => {
                    area += cur.0 * start.1 - start.0 * cur.1;
                    cur = start;
                }
            }
        }
        area.abs() * 0.5
    }

    #[test]
    fn icon_registry_builtins_and_custom_project_to_scene_item() {
        let mut reg = IconRegistry::with_builtins();
        let rect = Rect {
            x: 10.0,
            y: 20.0,
            width: 24.0,
            height: 24.0,
        };
        let color = [255, 255, 255, 255];

        for id in IconId::BUILTINS {
            let icon = reg
                .get(id)
                .unwrap_or_else(|| panic!("missing builtin icon {id:?}"));
            assert!(icon.filled, "builtin {id:?} must be filled: true");
            let item = reg
                .to_scene_item(id, rect, color, None)
                .unwrap_or_else(|| panic!("failed to project {id:?}"));
            match item {
                SceneItem::Path { path, rgba, clip } => {
                    assert!(!path.is_empty(), "empty path for {id:?}");
                    assert!(
                        path.commands.contains(&PathCommand::Close),
                        "builtin {id:?} must be closed"
                    );
                    assert_eq!(rgba, color);
                    assert_eq!(clip, None);
                }
                other => panic!("expected SceneItem::Path, got {other:?}"),
            }
        }

        // Verify IconId::Check matches checkmark_polygon normalized to 24x24.
        let check = reg.get(IconId::Check).unwrap();
        assert_eq!(
            check.commands.as_ref(),
            &[
                IconCmd::MoveTo(4.8, 12.48),
                IconCmd::LineTo(10.08, 17.76),
                IconCmd::LineTo(19.68, 7.2),
                IconCmd::LineTo(17.52, 5.04),
                IconCmd::LineTo(10.08, 13.44),
                IconCmd::LineTo(6.96, 10.32),
                IconCmd::Close,
            ]
        );

        // Verify Globe inner ellipse matches exact original coordinates.
        let globe = reg.get(IconId::Globe).unwrap();
        assert!(globe.commands.contains(&IconCmd::MoveTo(12.0, 4.2)));
        assert!(globe.commands.contains(&IconCmd::CubicTo(
            12.0 + 3.0 * K,
            19.8,
            15.0,
            12.0 + 7.8 * K,
            15.0,
            12.0
        )));

        let custom = IconPath {
            view_box: 24.0,
            commands: Cow::Owned(vec![
                IconCmd::MoveTo(4.0, 12.0),
                IconCmd::LineTo(20.0, 12.0),
            ]),
            filled: false,
            stroke_width: 2.0,
        };
        reg.register(7, custom);
        assert!(reg.get(IconId::Custom(7)).is_some());
        let item = reg
            .to_scene_item(IconId::Custom(7), rect, color, None)
            .expect("custom line icon should project");
        match item {
            SceneItem::Path { path, .. } => {
                assert!(
                    path.commands.contains(&PathCommand::Close),
                    "open stroke must expand to closed quad outline"
                );
                assert!(
                    signed_area(&path.commands) > 10.0,
                    "expanded stroke quad must have positive area"
                );
            }
            other => panic!("expected SceneItem::Path, got {other:?}"),
        }
    }
}
