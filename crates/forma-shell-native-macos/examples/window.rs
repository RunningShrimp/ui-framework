//! macOS 原生窗口演示:NSApplication 事件泵 → P0…P7 → NSImageView。
//!
//! 运行(macOS):`cargo run -p forma-shell-native-macos --example window`
//! 30 秒后自动退出,或点窗口关闭按钮退出;`FORMA_SNAPSHOT=1` 时首帧落盘
//! `target/native-window-frame.png`(无屏幕录制权限的 CI 用)。
//! `--gpu`(或 `FORMA_GPU=1`,ADR-011 M5b/M5d):窗口挂 CAMetalLayer 并经
//! `GpuWindowBackend` 上屏,attach 结果打印到 stdout(人工验证清单 M5E §3)。

#[cfg(target_os = "macos")]
fn main() -> Result<(), forma_kernel::FormaError> {
    use std::time::{Duration, Instant};

    use forma_engine::{EngineInput, FrameEngine};
    use forma_kernel::events::EventType;
    use forma_kernel::{InputSource, Key, ReactiveGraph};
    use forma_layout::{Point, Size};
    use forma_render::encode_png;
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
    // --gpu 与 FORMA_GPU=1 等价(M4 通道):旗标存在时统一写回环境变量,
    // 让 MacSurface::open 的金属层分派走同一判定(edition 2024 set_var 是
    // unsafe,仅示例可执行体使用;库代码禁 env 状态,红线不动)。
    if std::env::args().any(|a| a == "--gpu") && !forma_render::gpu_env_requested() {
        // SAFETY:单线程 main 启动早期,无并发读环境。
        unsafe { std::env::set_var("FORMA_GPU", "1") };
    }

    let surface = MacSurface::new(mtm);
    let mut runtime = ShellRuntime::new(surface);
    let id = runtime.open(&WindowSpec::new("FormaUI 原生窗口", WIDTH, HEIGHT))?;

    // --gpu / FORMA_GPU=1(ADR-011 M4 工厂):prefer_gpu 且有适配器才真走 GPU,
    // 否则静默回退 CPU(§6.2),示例不打差异包。
    let prefer_gpu = forma_render::gpu_env_requested();
    let graph = ReactiveGraph::new();
    let view = build_view();
    let mut engine = FrameEngine::new(Size {
        width: WIDTH as f32,
        height: HEIGHT as f32,
    });
    engine.backend = forma_render::make_backend(WIDTH as u16, HEIGHT as u16, prefer_gpu);
    if forma_render::gpu_env_requested() {
        println!("FORMA_GPU=1:窗口将挂 CAMetalLayer,GPU attach 结果见下行");
    }
    let mounted = mount(&mut engine, None, &view)?;
    // 语义登记(与 web demo 同口径):交互节点必须入无障碍树,Tab 才能遍历到。
    for sem in &mounted.semantics {
        engine.ax.register(sem.node, sem.role, &sem.name)?;
    }
    runtime.attach(id, engine, mounted.root)?;

    let started = Instant::now();
    let mut gpu_attach_logged = false;
    let mut snapshot_saved = false;
    // E2E 模式(K5 运行级证据):不注入任何合成输入,焦点只由真实 OS 事件驱动;
    // 每批真实输入打一行 stdout,帧底另存退出时刻快照供前后对比。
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
            && snapshot_wanted
            && let Some(engine) = runtime.engine_mut(id)
        {
            let frame = engine.capture_rgba()?;
            let png = encode_png(&frame)?;
            std::fs::write("target/native-window-frame.png", png).ok();
            snapshot_saved = true;
        }
        runtime.present_in_shell(id)?;
        if !gpu_attach_logged {
            // 人工验证清单 §3:GPU 通路接管时只打一行,不刷屏。
            println!(
                "gpu_attach_windows={}",
                runtime.shell_mut().gpu_attached_windows()
            );
            // §5 追加项 7/8:GPU present 计时与显存水位(仅 GPU 后端在位时输出)。
            if let Some(engine) = runtime.engine_mut(id) {
                if let Some(stats) = &engine.last_frame_stats {
                    println!("gpu_present_ns={}", stats.gpu_time_ns);
                }
                if let Some(bytes) = engine.backend.gpu_memory_bytes() {
                    println!("gpu_mem_bytes={bytes}");
                }
            }
            gpu_attach_logged = true;
        }
        if started.elapsed() > Duration::from_secs(30) {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    if e2e && let Some(engine) = runtime.engine_mut(id) {
        let frame = engine.capture_rgba()?;
        let png = encode_png(&frame)?;
        std::fs::write("target/native-window-e2e-final.png", png).ok();
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("forma-shell-native-macos 示例仅在 macOS 上构建运行");
}
