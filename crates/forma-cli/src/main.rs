//! `forma` 命令行入口:参数来自 `std::env::args`,输出到 stdout,错误到 stderr。

use std::process::ExitCode;

use forma_cli::{EXIT_OK, run};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(output) => {
            print!("{output}");
            ExitCode::from(EXIT_OK as u8)
        }
        Err(error) => {
            eprintln!("forma: {}", error.message);
            ExitCode::from(error.code.clamp(0, 255) as u8)
        }
    }
}
