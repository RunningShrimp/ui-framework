//! Forma-Rust 前端 M1(core-engine §7.2 示例 B 的可运行同构子集)。
//!
//! 设计:`docs/design/PHASE-4-FORMA-RUST-M1-DETAILED-DESIGN.md`。
//! M1 范围:
//! - [`Scope`]:包装 kernel Push-Pull 反应图,`signal`/`computed`/`effect`
//!   (与 Forma-TS 的 `signal`/`computed`/`effect` 语义同构,API 形状不同);
//! - 声明式视图树:[`Element`](容器)/[`Text`](文本叶子)/[`Button`](快捷件);
//! - 一次性挂载:[`mount`] 写入 `NodeArena` + 样式表 + 叶子文本 + 底色,
//!   并返回语义登记表(宿主负责 AX 登记,前端不直接依赖 L6)。
//!
//! 动态差量与事件回调为 M2;本层不向引擎注入回调,保证单调数据流。
#![forbid(unsafe_code)]

pub mod mount;
pub mod scope;
pub mod view;

pub use mount::{Mounted, Semantic, mount};
pub use scope::{Binding, MemoBinding, Scope};
pub use view::{Button, Direction, Element, Text, TextKind, View};

/// 常用导入(与 §7.2 `use forma_rust_dsl::prelude::*` 对应)。
pub mod prelude {
    pub use super::{
        Binding, Button, Direction, Element, MemoBinding, Scope, Text, TextKind, View, mount,
    };
    pub use forma_engine::FrameEngine;
    pub use forma_kernel::{FormaError, Role};
}
