//! Dual-target entry point for `Forma-HMI-Twin` (`--features device` / `--features console`).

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
        DEVICE_HEIGHT_DP, DEVICE_WIDTH_DP, DeviceShellState, build_device_view, device_theme,
        render_strip_budget_report,
    };
    use forma_kernel::ReactiveGraph;
    use forma_runtime::Size;
    use forma_rust_dsl::prelude::{FrameEngine, mount, sync_mounted};
    use std::sync::Arc;

    let state = DeviceShellState::default();
    let view = build_device_view(twin, coordinator, &state);
    let mut engine = FrameEngine::new(Size {
        width: DEVICE_WIDTH_DP,
        height: DEVICE_HEIGHT_DP,
    });
    engine.set_theme(Arc::new(device_theme()));
    let Ok(mounted) = mount(&mut engine, None, &view) else {
        eprintln!("device mount failed");
        return ExitCode::FAILURE;
    };
    if sync_mounted(&mut engine, &mounted).is_err() {
        eprintln!("device semantic sync failed");
        return ExitCode::FAILURE;
    }
    let graph = ReactiveGraph::new();
    if engine.tick(&graph, mounted.root).is_err() {
        eprintln!("device initial tick failed");
        return ExitCode::FAILURE;
    }
    let temp = twin.telemetry.latest().map_or(0.0, |s| s.temp_c);
    let Ok(strip) = render_strip_budget_report(temp, twin.mode()) else {
        eprintln!("device strip renderer failed");
        return ExitCode::FAILURE;
    };
    println!(
        "Forma-HMI-Twin [device] mounted {DEVICE_WIDTH_DP:.0}x{DEVICE_HEIGHT_DP:.0}, mode={}, mono_strip={}B, rgb565_strip={}B",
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
