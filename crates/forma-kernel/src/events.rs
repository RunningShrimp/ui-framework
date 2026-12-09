//! 事件通道占位:三段派发相位(设计 §4.4;M2 落三段派发与焦点栈)。
//!
//! M1 仅锁定 `EventPhase` 词汇,供调度器与扩展契约引用;
//! 事件总线、焦点栈与合成点击屏蔽(InputSource)随 M2 落地。

/// 事件传播相位(DOM 同构三段模型)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum EventPhase {
    /// 捕获段:自根向目标下行。
    Capture,
    /// 目标段:命中节点自身。
    Target,
    /// 冒泡段:自目标向根上行。
    Bubble,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn phases_order_capture_target_bubble() {
        assert!(EventPhase::Capture < EventPhase::Target);
        assert!(EventPhase::Target < EventPhase::Bubble);
    }
}
