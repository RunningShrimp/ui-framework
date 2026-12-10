//! OS 表面抽象(总纲 L1 壳层;core-engine §4.1 P6 宿主驱动侧的最小闭环)。
//!
//! 本 crate 只定义「窗口是什么、事件怎么来」,不绑定任何平台:
//! 平台壳层(macOS / Windows / Linux / Web / 移动)实现 [`Surface`] 后由宿主驱动
//! P0 输入与 P6 提交。M1 提供确定性无头实现 [`HeadlessShell`](crate::HeadlessShell),
//! 供测试、CI 与 podman 交叉验证使用。
//!
//! 依赖收口:kernel + layout + engine;不依赖 ax/harness 等 L6 层。

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod headless;
pub mod present;
pub mod runtime;
pub mod surface;

pub use headless::HeadlessShell;
pub use present::{
    MemoryTarget, PresentDecision, PresentPlanner, PresentReport, PresentStats, PresentTarget,
    ScrimDecision, decide_scrim,
};
pub use runtime::{PumpReport, ShellRuntime};
pub use surface::{ShellEvent, Surface, WindowId, WindowSpec, apply_event};

/// 壳层表面 ABI 版本(事件/窗口规格变更须递增并同步规范)。
pub const SHELL_ABI_VERSION: u32 = 1;
