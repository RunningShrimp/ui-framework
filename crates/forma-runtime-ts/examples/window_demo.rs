//! Forma-TS M7 窗口宿主:examples/forma-window-demo/src/main.ts 跑进真实 NSWindow。
//!
//! 组合方式(详设 PHASE-4-FORMA-TS-M7-WINDOW-HOST.md 决策 D1):不搬引擎——
//! `MacSurface`(impl `Surface` + `PresentTarget`)与 `TsRuntime` 直接组合:
//! 每帧 `poll → apply_event / input_event → tick_with_inputs → eval(__formaFlush)
//! → render → present`。用户动作由引擎派发 `Click`,经 `forma.pollActions()`
//! 桥回 TS 状态机(决策 D2)。
//!
//! 运行(macOS):`cargo run -p forma-runtime-ts --example window_demo`
//! - `FORMA_SNAPSHOT=1`:首帧落盘 `target/ts-window-frame.png`;
//! - `FORMA_E2E=1`:合成 Tab+Enter 两轮取证(动作 JSON + 像素差异)后退出;
//! - 30 秒无关闭则自动退出。非 macOS 目标编译为显式 unavailable
//!   (其余平台窗口宿主不在本里程碑范围,不伪造运行级证据)。

#![allow(clippy::expect_used)]

use std::path::Path;

fn main() -> Result<(), forma_kernel::FormaError> {
    if cfg!(target_os = "macos") {
        run_window()
    } else {
        Err(forma_kernel::FormaError::InvalidOperation {
            reason: "window_demo 需要 target_os = macos(其余平台窗口宿主未实现)".to_owned(),
        })
    }
}

/// 剥除 TypeScript 类型(oxc parser → typescript transform → codegen;与
/// ts_demo.rs 同链路,示例间不共享代码故就地复制)。
fn strip_typescript(filename: &str, source: &str) -> Result<String, String> {
    let allocator = oxc_allocator::Allocator::default();
    let source_type = oxc_span::SourceType::ts();
    let mut parsed = oxc_parser::Parser::new(&allocator, source, source_type).parse();
    if !parsed.errors.is_empty() {
        return Err(format!("parse: {}", parsed.errors[0]));
    }
    let semantic = oxc_semantic::SemanticBuilder::new().build(&parsed.program);
    let transformed = oxc_transformer::Transformer::new(
        &allocator,
        Path::new(filename),
        &oxc_transformer::TransformOptions::default(),
    )
    .build_with_scoping(semantic.semantic.into_scoping(), &mut parsed.program);
    if !transformed.errors.is_empty() {
        return Err(format!("transform: {}", transformed.errors[0]));
    }
    Ok(oxc_codegen::Codegen::new().build(&parsed.program).code)
}

/// 合成键输入(运行级取证用;正常交互由 NSWindow 真实事件驱动)。
fn key_input(key: forma_kernel::Key) -> forma_engine::EngineInput {
    forma_engine::EngineInput {
        event_type: forma_kernel::EventType::KeyDown,
        source: forma_kernel::InputSource::Human,
        at: forma_layout::Point { x: 0.0, y: 0.0 },
        delta: 0.0,
        key: Some(key),
        shift: false,
    }
}

fn flush_script() -> &'static str {
    "globalThis.__formaFlush && globalThis.__formaFlush();"
}

#[cfg(target_os = "macos")]
fn run_window() -> Result<(), forma_kernel::FormaError> {
    use std::time::{Duration, Instant};

    use forma_render::encode_png;
    use forma_runtime_ts::TsRuntime;
    use forma_shell::{Surface, WindowSpec, apply_event};
    use forma_shell_native::input_event;
    use forma_shell_native_macos::{MacSurface, POLL_INTERVAL};

    const WIDTH: u16 = 480;
    const HEIGHT: u16 = 320;

    let mtm = forma_shell_native_macos::MainThreadMarker::new().ok_or_else(|| {
        forma_kernel::FormaError::InvalidOperation {
            reason: "必须在主线程运行".to_owned(),
        }
    })?;

    let mut surface = MacSurface::new(mtm);
    let runtime = TsRuntime::new(WIDTH, HEIGHT);

    // TS 源(M6 同链路):oxc 剥型 → QuickJS 脚本求值;挂载与 __formaFlush
    // 都由 main.ts 定义。
    let ts_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/forma-window-demo/src/main.ts");
    let source = std::fs::read_to_string(&ts_path).map_err(|err| {
        forma_kernel::FormaError::InvalidOperation {
            reason: format!("读取 {}: {err}", ts_path.display()),
        }
    })?;
    let js = strip_typescript("main.ts", &source)
        .map_err(|err| forma_kernel::FormaError::InvalidOperation { reason: err })?;
    runtime.eval(&js)?;

    let id = surface.open(&WindowSpec::new(
        "FormaUI TS 窗口宿主",
        u32::from(WIDTH),
        u32::from(HEIGHT),
    ))?;
    runtime.eval(flush_script())?;

    let e2e = std::env::var_os("FORMA_E2E").is_some();
    if e2e {
        // 第一轮:Tab 聚焦 + Enter 激活 → 引擎派发 Click → 桥回动作 JSON。
        runtime.tick_with_inputs(&[
            key_input(forma_kernel::Key::Tab),
            key_input(forma_kernel::Key::Enter),
        ])?;
        println!("e2e_actions={}", runtime.poll_actions());
        // 第二轮:TS flush 消费动作 → 状态变更 → 像素差异;断言在 JS 侧复述。
        let before = runtime.render()?;
        runtime.tick_with_inputs(&[key_input(forma_kernel::Key::Enter)])?;
        runtime.eval(flush_script())?;
        runtime.eval(
            "if (app.state.count.get() !== 1) throw new Error('count=' + app.state.count.get());",
        )?;
        let after = runtime.render()?;
        println!("e2e_frame_differs={}", before.rgba != after.rgba);
        std::fs::write("target/ts-window-e2e-before.png", encode_png(&before)?).ok();
        std::fs::write("target/ts-window-e2e-after.png", encode_png(&after)?).ok();
        println!("e2e_flush=PASS");
        let _ = surface.close(id);
        return Ok(());
    }

    let snapshot_wanted = std::env::var_os("FORMA_SNAPSHOT").is_some();
    let mut snapshot_saved = false;
    let started = Instant::now();
    loop {
        let mut close_requested = false;
        for event in surface.poll() {
            if apply_event(&mut runtime.engine_mut(), &event) {
                close_requested = true;
            }
        }
        if close_requested {
            break;
        }
        let native = surface.take_native();
        let inputs: Vec<_> = native.iter().filter_map(input_event).collect();
        if !inputs.is_empty() {
            runtime.tick_with_inputs(&inputs)?;
        }
        runtime.eval(flush_script())?;
        let frame = runtime.render()?;
        if snapshot_wanted && !snapshot_saved {
            std::fs::write("target/ts-window-frame.png", encode_png(&frame)?).ok();
            snapshot_saved = true;
        }
        // PresentTarget 直提交(尺寸契约:窗口逻辑尺寸 == 帧尺寸,无缩放)。
        use forma_shell::PresentTarget;
        surface.present(&frame)?;
        if started.elapsed() > Duration::from_secs(30) {
            break;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    let _ = surface.close(id);
    Ok(())
}
