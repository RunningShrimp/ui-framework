//! `forma` binary entrypoint: passes CLI args to [`forma_cli::run_with_status`]
//! and maps the result onto deterministic exit codes `0..6` (`SPEC-01-R3.6`).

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
