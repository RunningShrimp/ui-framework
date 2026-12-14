//! Win32 原生窗口演示:PeekMessage 事件泵 → P0…P7 → StretchDIBits。
//!
//! 运行(Windows):`cargo run -p forma-shell-native-win32 --example window`
//! 30 秒后自动退出,或点窗口关闭按钮退出;`FORMA_SNAPSHOT=1` 时首帧落盘
//! `target/win32-window-frame.png`。

#[cfg(windows)]
fn main() -> Result<(), forma_kernel::FormaError> {
    use std::time::{Duration, Instant};

    use forma_engine::{EngineInput, FrameEngine};
    use forma_kernel::events::EventType;
    use forma_kernel::{InputSource, Key, ReactiveGraph};
    use forma_layout::Size;
    use forma_render::{CpuBackend, encode_png};
    use forma_rust_dsl::mount;
    use forma_rust_dsl::view::{Button, Element, Text, View};
    use forma_shell::{ShellRuntime, WindowSpec};
    use forma_shell_native::input_event;
    use forma_shell_native_win32::Win32Surface;

    const WIDTH: u32 = 480;
    const HEIGHT: u32 = 320;

    fn build_view() -> View {
        Element::column(12.0)
            .padding(20.0)
            .fill([250, 250, 250, 255])
            .push(Text::title("FormaUI Win32 窗口").color([24, 24, 27, 255]))
            .push(
                Text::new("Win32 message loop -> P0..P7 -> StretchDIBits")
                    .color([107, 114, 128, 255]),
            )
            .push(Button::new("点我").fill([59, 130, 246, 255]))
            .into()
    }

    let surface = Win32Surface::new()?;
    let mut runtime = ShellRuntime::new(surface);
    let id = runtime.open(&WindowSpec::new("FormaUI Win32 窗口", WIDTH, HEIGHT))?;

    let graph = ReactiveGraph::new();
    let view = build_view();
    let mut engine = FrameEngine::new(Size {
        width: WIDTH as f32,
        height: HEIGHT as f32,
    });
    engine.backend = Box::new(CpuBackend::new(WIDTH as u16, HEIGHT as u16));
    let mounted = mount(&mut engine, None, &view)?;
    for sem in &mounted.semantics {
        engine.ax.register(sem.node, sem.role, &sem.name)?;
    }
    runtime.attach(id, engine, mounted.root)?;

    let started = Instant::now();
    let mut snapshot_saved = false;
    // E2E 模式(K5 运行级证据):不注入任何合成输入,焦点只由真实 OS 事件驱动;
    // 每批真实输入打一行 stdout,退出时刻另存快照供前后对比。
    let e2e = std::env::var_os("FORMA_E2E_LOG").is_some();
    let snapshot_wanted = e2e || std::env::var_os("FORMA_SNAPSHOT").is_some();
    loop {
        let pump = runtime.pump(&graph)?;
        if pump.exited {
            break;
        }
        let inputs: Vec<_> = {
            let surface = runtime.shell_mut();
            let native = surface.take_native();
            native.iter().filter_map(input_event).collect()
        };
        if e2e && !inputs.is_empty() {
            println!("e2e_input n={} {:?}", inputs.len(), inputs);
        }
        runtime.tick_with_inputs(id, &graph, &inputs)?;
        if !e2e && !snapshot_saved && snapshot_wanted {
            // 快照前合成一次 Tab:验证「Win32 键事件→焦点遍历→聚焦环」可渲染。
            runtime.tick_with_inputs(
                id,
                &graph,
                &[EngineInput {
                    event_type: EventType::KeyDown,
                    source: InputSource::Human,
                    at: forma_layout::Point { x: 0.0, y: 0.0 },
                    delta: 0.0,
                    key: Some(Key::Tab),
                    shift: false,
                }],
            )?;
            if let Some(engine) = runtime.engine_mut(id) {
                let frame = engine.capture_rgba()?;
                let png = encode_png(&frame)?;
                std::fs::write("target/win32-window-frame.png", png).ok();
            }
            snapshot_saved = true;
        }
        runtime.present_in_shell(id)?;
        if started.elapsed() > Duration::from_secs(30) {
            break;
        }
        std::thread::sleep(forma_shell_native_win32::POLL_INTERVAL);
    }
    if e2e && let Some(engine) = runtime.engine_mut(id) {
        let frame = engine.capture_rgba()?;
        let png = encode_png(&frame)?;
        std::fs::write("target/win32-window-e2e-final.png", png).ok();
    }
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("forma-shell-native-win32 示例仅在 Windows 上构建运行");
}
