//! 自定义绘制载荷(`CustomPaint`, Wave 11B):区分静态绘制指令与按几何/令牌
//! 动态生成的回调。

use std::sync::Arc;

use forma_design::Theme;
use forma_kernel::{Rect, ResolvedTokenSet, SceneItem};

/// 动态自定义绘制回调类型(节点局部包围盒 + 当前主题 + 当前解析令牌集 → 局部绘制指令)。
pub type CustomPaintFn =
    Arc<dyn Fn(Rect, &Theme, &ResolvedTokenSet) -> Vec<SceneItem> + Send + Sync>;

/// 节点自定义绘制载荷(节点局部坐标系)。
#[derive(Clone)]
pub enum CustomPaint {
    /// 静态绘制指令列表。
    Static(Vec<SceneItem>),
    /// P5 场景记录阶段按节点局部包围盒与当前令牌集动态生成的绘制指令。
    Dynamic(CustomPaintFn),
}

impl PartialEq for CustomPaint {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Static(a), Self::Static(b)) => a == b,
            (Self::Dynamic(a), Self::Dynamic(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl std::fmt::Debug for CustomPaint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Static(items) => f.debug_tuple("Static").field(items).finish(),
            Self::Dynamic(cb) => f.debug_tuple("Dynamic").field(&Arc::as_ptr(cb)).finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forma_kernel::ColorRole;

    #[test]
    fn custom_paint_partial_eq_compares_static_slices_and_dynamic_arc_ptrs() {
        let rect = Rect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        let s1 = CustomPaint::Static(vec![SceneItem::Rect {
            rect,
            rgba: [1, 2, 3, 255],
            clip: None,
        }]);
        let s2 = CustomPaint::Static(vec![SceneItem::Rect {
            rect,
            rgba: [1, 2, 3, 255],
            clip: None,
        }]);
        let s3 = CustomPaint::Static(vec![]);
        assert_eq!(s1, s2);
        assert_ne!(s1, s3);

        let cb1: CustomPaintFn = Arc::new(|r, _theme, t| {
            vec![SceneItem::Rect {
                rect: r,
                rgba: t.get(ColorRole::Accent),
                clip: None,
            }]
        });
        let cb2: CustomPaintFn = Arc::new(|_, _, _| vec![]);
        let d1 = CustomPaint::Dynamic(Arc::clone(&cb1));
        let d1_clone = CustomPaint::Dynamic(cb1);
        let d2 = CustomPaint::Dynamic(cb2);
        assert_eq!(d1, d1_clone);
        assert_ne!(d1, d2);
        assert_ne!(s1, d1);
    }
}
