//! 具名路径(矢量绘制契约的最小中性面)。
//!
//! 渲染契约(§5.2)只承载「已定位的几何 + 颜色」,不承载字体/文本语义;
//! 文本层把字形轮廓展开为命令行,渲染后端消费本类型(ADR-003 确定性光栅)。
//! kernel 不依赖任何字体/渲染库:`PathCommand` 由文本或矢量层产出,
//! 后端按自身坐标约定解释(单位:逻辑像素,左上原点,y 向下)。

#![allow(clippy::derive_partial_eq_without_eq)]

use alloc::vec::Vec;

/// 单条路径指令(绝对坐标,逻辑像素)。
#[derive(Clone, Debug, PartialEq)]
pub enum PathCommand {
    /// 起点。
    MoveTo(f32, f32),
    /// 直线。
    LineTo(f32, f32),
    /// 二次贝塞尔(控制点 + 终点)。
    QuadTo(f32, f32, f32, f32),
    /// 三次贝塞尔(控制点一、控制点二、终点)。
    CubicTo(f32, f32, f32, f32, f32, f32),
    /// 闭合子路径。
    Close,
}

/// 具名路径(有序命令行)。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    /// 命令行,按绘制序排列。
    pub commands: Vec<PathCommand>,
}

impl Path {
    /// 空路径。
    pub fn new() -> Self {
        Self::default()
    }

    /// 是否无任何指令。
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// 追加一条指令。
    pub fn push(&mut self, command: PathCommand) {
        self.commands.push(command);
    }

    /// `MoveTo` 便捷方法。
    pub fn move_to(&mut self, x: f32, y: f32) {
        self.push(PathCommand::MoveTo(x, y));
    }

    /// `LineTo` 便捷方法。
    pub fn line_to(&mut self, x: f32, y: f32) {
        self.push(PathCommand::LineTo(x, y));
    }

    /// `QuadTo` 便捷方法。
    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.push(PathCommand::QuadTo(cx, cy, x, y));
    }

    /// `CubicTo` 便捷方法。
    pub fn cubic_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
        self.push(PathCommand::CubicTo(c1x, c1y, c2x, c2y, x, y));
    }

    /// `Close` 便捷方法。
    pub fn close(&mut self) {
        self.push(PathCommand::Close);
    }
}
