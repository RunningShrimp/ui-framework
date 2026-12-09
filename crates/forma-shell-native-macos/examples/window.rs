//! macOS 原生窗口演示:NSApplication 事件泵 → P0…P7 → NSImageView。
//!
//! 运行(macOS):`cargo run -p forma-shell-native-macos --example window`
//! 30 秒后自动退出,或点窗口关闭按钮退出;`FORMA_SNAPSHOT=1` 时首帧落盘
//! `target/native-window-frame.png`(无屏幕录制权限的 CI 用)。

#[cfg(target_os = "macos")]
fn main() -> Result<(), forma_kernel::FormaError> {
    use std::time::{Duration, Instant};

    use forma_engine::{EngineInput, FrameEngine};
    use forma_kernel::events::EventType;
    use forma_kernel::{InputSource, Key, ReactiveGraph};
    use forma_layout::{Point, Size};
    use forma_render::{CpuBackend, encode_png};
    use forma_rust_dsl::mount;
    use forma_rust_dsl::view::{Button, Element, Text, View};
    use forma_shell::{ShellRuntime, WindowSpec};
    use forma_shell_native::input_event;
    use forma_shell_native_macos::MacSurface;
    use objc2::MainThreadMarker;

    const WIDTH: u32 = 480;
    const HEIGHT: u32 = 320;

    fn build_view() -> View {
        Element::column(12.0)
            .padding(20.0)
            .fill([250, 250, 250, 255])
            .push(Text::title("FormaUI 原生窗口").color([24, 24, 27, 255]))
            .push(
                Text::new("NSApplication event loop -> P0..P7 -> NSImageView")
                    .color([107, 114, 128, 255]),
            )
            .push(Button::new("点我").fill([59, 130, 246, 255]))
            .into()
    }

    let mtm =
        MainThreadMarker::new().ok_or_else(|| forma_kernel::FormaError::InvalidOperation {
            reason: "必须在主线程运行".to_owned(),
        })?;
    let surface = MacSurface::new(mtm);
    let mut runtime = ShellRuntime::new(surface);
    let id = runtime.open(&WindowSpec::new("FormaUI 原生窗口", WIDTH, HEIGHT))?;

    let graph = ReactiveGraph::new();
    let view = build_view();
    let mut engine = FrameEngine::new(Size {
        width: WIDTH as f32,
        height: HEIGHT as f32,
    });
    engine.backend = Box::new(CpuBackend::new(WIDTH as u16, HEIGHT as u16));
    let mounted = mount(&mut engine, None, &view)?;
    // 语义登记(与 web demo 同口径):交互节点必须入无障碍树,Tab 才能遍历到。
    for sem in &mounted.semantics {
        engine.ax.register(sem.node, sem.role, &sem.name)?;
    }
    runtime.attach(id, engine, mounted.root)?;

    let started = Instant::now();
    let mut snapshot_saved = false;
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
        runtime.tick_with_inputs(id, &graph, &inputs)?;
        if !snapshot_saved && std::env::var_os("FORMA_SNAPSHOT").is_some() {
            // 快照前合成一次 Tab:验证「原生键事件→焦点遍历→聚焦环」可渲染。
            runtime.tick_with_inputs(
                id,
                &graph,
                &[EngineInput {
                    event_type: EventType::KeyDown,
                    source: InputSource::Human,
                    at: Point { x: 0.0, y: 0.0 },
                    delta: 0.0,
                    key: Some(Key::Tab),
                    shift: false,
                }],
            )?;
        }
        if !snapshot_saved
            && std::env::var_os("FORMA_SNAPSHOT").is_some()
            && let Some(engine) = runtime.engine_mut(id)
        {
            let frame = engine.capture_rgba()?;
            let png = encode_png(&frame)?;
            std::fs::write("target/native-window-frame.png", png).ok();
            snapshot_saved = true;
        }
        runtime.present_in_shell(id)?;
        if started.elapsed() > Duration::from_secs(30) {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("forma-shell-native-macos 示例仅在 macOS 上构建运行");
}
