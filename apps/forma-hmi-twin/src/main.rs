//! Dual-target entry point for `Forma-HMI-Twin` (`--features device` / `--features console`).
//!
//! Runs headless `FrameEngine` mounts, `forma-render-embedded::StripRenderer` budget checks,
//! and `--hil-scenario` regression assertions today. On-board Raspberry Pi DRM/KMS/`evdev`/
//! `HMI_CJK_16` rendering, `< 100 ms` cold boot measurement, and HarmonyOS `onContinue`
//! runtime delivery remain `pending-hardware` (see `README.md`).

use std::process::ExitCode;

use forma_hmi_twin::domain::{CalibrationCoordinator, TwinState};
use forma_hmi_twin::run_hil_scenario;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--hil-scenario") {
        let name = args.get(pos + 1).map_or("all", String::as_str);
        return match run_hil_scenario(name) {
            Ok(report) => {
                println!("{report}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("HIL scenario error: {err}");
                ExitCode::FAILURE
            }
        };
    }

    let twin = TwinState::seeded("edge-01", "Zone-A");
    let coordinator = CalibrationCoordinator::default();
    run_target(&twin, &coordinator)
}

#[cfg(feature = "device")]
fn run_target(twin: &TwinState, coordinator: &CalibrationCoordinator) -> ExitCode {
    use forma_hmi_twin::ui_device::{
        DEVICE_HEIGHT_DP, DEVICE_WIDTH_DP, DeviceShellState, mount_device_with_shield,
        render_strip_budget_report,
    };

    let state = DeviceShellState::default();
    let Ok((_, _, armed)) = mount_device_with_shield(twin, coordinator, &state) else {
        eprintln!("device mount failed");
        return ExitCode::FAILURE;
    };
    let temp = twin.telemetry.latest().map_or(0.0, |s| s.temp_c);
    let Ok(strip) = render_strip_budget_report(temp, twin.mode()) else {
        eprintln!("device strip renderer failed");
        return ExitCode::FAILURE;
    };
    println!(
        "Forma-HMI-Twin [device] mounted {DEVICE_WIDTH_DP:.0}x{DEVICE_HEIGHT_DP:.0}, mode={}, armed_hitl_shields={armed}, mono_strip={}B, rgb565_strip={}B",
        twin.mode().label(),
        strip.mono_128x64_strip_bytes,
        strip.rgb565_320x240_strip_bytes
    );
    ExitCode::SUCCESS
}

#[cfg(all(feature = "console", not(feature = "device")))]
fn run_target(twin: &TwinState, coordinator: &CalibrationCoordinator) -> ExitCode {
    use forma_hmi_twin::ui_console::{
        CONSOLE_HEIGHT_DP, CONSOLE_WIDTH_DP, ConsoleShellState, mount_console_with_shield,
    };

    let state = ConsoleShellState::default();
    match mount_console_with_shield(twin, coordinator, &state) {
        Ok((_, _, armed)) => {
            println!(
                "Forma-HMI-Twin [console] mounted {CONSOLE_WIDTH_DP:.0}x{CONSOLE_HEIGHT_DP:.0}, mode={}, armed_hitl_shields={armed}",
                twin.mode().label()
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("console mount failed: {err}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(not(feature = "device"), not(feature = "console")))]
fn run_target(twin: &TwinState, _coordinator: &CalibrationCoordinator) -> ExitCode {
    println!(
        "Forma-HMI-Twin [domain-only] node={}, mode={}",
        twin.node_id,
        twin.mode().label()
    );
    ExitCode::SUCCESS
}
