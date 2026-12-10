//! `forma` 命令行入口:参数来自 `std::env::args`,输出到 stdout,错误到 stderr。
//!
//! 门禁类子命令(`bench --gate`)越线时报告仍然输出到 stdout,只有退出码变化
//! (ai-native §2.4 确定性退出码表),方便 `--json > baseline.json` 直接落盘。

use std::process::ExitCode;

use forma_cli::{EXIT_OK, run_with_status};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run_with_status(&args) {
        Ok((output, code)) => {
            print!("{output}");
            if code != EXIT_OK {
                eprintln!("forma: exit code {code}");
            }
            ExitCode::from(code.clamp(0, 255) as u8)
        }
        Err(error) => {
            eprintln!("forma: {}", error.message);
            ExitCode::from(error.code.clamp(0, 255) as u8)
        }
    }
}
