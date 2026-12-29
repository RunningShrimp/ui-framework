//! Companion desktop / HarmonyOS PC `2in1` 4-zone console UI (`--features console`, `HT-FD4`).

pub mod charts;
pub mod hitl_remote;
pub mod shell;
pub mod topology;

pub use shell::{
    CONSOLE_HEIGHT_DP, CONSOLE_WIDTH_DP, ConsoleShellState, build_console_view, console_theme,
    mount_console_with_shield,
};
