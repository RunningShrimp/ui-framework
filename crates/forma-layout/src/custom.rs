//! 自定义布局契约与尺寸卫生校验(Wave 11A L1)。

use alloc::vec::Vec;
use forma_kernel::Rect;
use taffy::{AvailableSpace, Size};

/// 自定义布局安排出的单个子节点位置与尺寸。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ChildPlacement {
    /// 子节点在父容器子列表中的下标。
    pub index: usize,
    /// 子节点相对于父容器左上角的布局矩形。
    pub rect: Rect,
}

/// 自定义布局算法契约(L1 扩展点,不依赖特定引擎实现)。
pub trait CustomLayout: Send + Sync {
    /// 在给定可用空间与子节点数量下测量容器理想尺寸。
    fn measure(&self, available: Size<AvailableSpace>, child_count: usize) -> Size<f32>;

    /// 在给定容器边界与各子节点测量尺寸下计算各子节点摆放矩形。
    fn arrange(&self, bounds: Size<f32>, child_sizes: &[Size<f32>]) -> Vec<ChildPlacement>;
}

/// 净化单个浮点维度:将 `NaN` / `±INFINITY` / 负数钳制为 `0.0`。
fn sanitize_component(value: f32) -> (f32, bool) {
    if value.is_finite() && value >= 0.0 {
        (value, false)
    } else {
        (0.0, true)
    }
}

/// 净化二维布局尺寸:将 `NaN` / `±INFINITY` / 负数分量钳制为 `0.0`。
///
/// 返回 `(sanitized_size, clamped)`;任一分量被钳制时 `clamped == true`。
#[must_use]
pub fn sanitize_size(size: Size<f32>) -> (Size<f32>, bool) {
    let (width, clamped_w) = sanitize_component(size.width);
    let (height, clamped_h) = sanitize_component(size.height);
    (Size { width, height }, clamped_w || clamped_h)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use forma_kernel::Rect;
    use taffy::{AvailableSpace, Size};

    struct StackLayout;

    impl CustomLayout for StackLayout {
        fn measure(&self, available: Size<AvailableSpace>, child_count: usize) -> Size<f32> {
            let width = match available.width {
                AvailableSpace::Definite(w) => w,
                AvailableSpace::MinContent | AvailableSpace::MaxContent => 100.0,
            };
            Size {
                width,
                height: (child_count as f32) * 20.0,
            }
        }

        fn arrange(
            &self,
            bounds: Size<f32>,
            child_sizes: &[Size<f32>],
        ) -> alloc::vec::Vec<ChildPlacement> {
            let mut y = 0.0;
            let mut out = alloc::vec::Vec::with_capacity(child_sizes.len());
            for (index, size) in child_sizes.iter().enumerate() {
                out.push(ChildPlacement {
                    index,
                    rect: Rect {
                        x: 0.0,
                        y,
                        width: bounds.width.min(size.width),
                        height: size.height,
                    },
                });
                y += size.height;
            }
            out
        }
    }

    #[test]
    fn custom_layout_clamps_nan_inf_and_negative_sizes() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -5.0] {
            let (sanitized, clamped) = sanitize_size(Size {
                width: bad,
                height: 12.0,
            });
            assert_eq!(sanitized.width, 0.0);
            assert_eq!(sanitized.height, 12.0);
            assert!(clamped);

            let (sanitized, clamped) = sanitize_size(Size {
                width: 8.0,
                height: bad,
            });
            assert_eq!(sanitized.width, 8.0);
            assert_eq!(sanitized.height, 0.0);
            assert!(clamped);
        }

        let (ok, clamped) = sanitize_size(Size {
            width: 0.0,
            height: 24.5,
        });
        assert_eq!(ok.width, 0.0);
        assert_eq!(ok.height, 24.5);
        assert!(!clamped);

        let layout = StackLayout;
        let measured = layout.measure(
            Size {
                width: AvailableSpace::Definite(120.0),
                height: AvailableSpace::MaxContent,
            },
            2,
        );
        assert_eq!(
            measured,
            Size {
                width: 120.0,
                height: 40.0
            }
        );
        let placements = layout.arrange(
            measured,
            &[
                Size {
                    width: 80.0,
                    height: 15.0,
                },
                Size {
                    width: 150.0,
                    height: 25.0,
                },
            ],
        );
        assert_eq!(placements.len(), 2);
        assert_eq!(
            placements[0],
            ChildPlacement {
                index: 0,
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: 80.0,
                    height: 15.0
                },
            }
        );
        assert_eq!(
            placements[1],
            ChildPlacement {
                index: 1,
                rect: Rect {
                    x: 0.0,
                    y: 15.0,
                    width: 120.0,
                    height: 25.0
                },
            }
        );
    }
}
