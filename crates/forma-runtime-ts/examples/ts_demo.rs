//! Forma-TS 产品面示例:TypeScript 直跑(M6)。
//!
//! 读取 examples/forma-demo-ts/src/main.ts → oxc 解析 + TypeScript transform 剥除类型 →
//! QuickJS 求值 → 声明式挂载 → 状态变更增量 patch → CPU 光栅 PNG。
//!
//! 运行:`cargo run -p forma-runtime-ts --example ts_demo`
//!
//! 证据:target/forma-ts-demo/ 下 frame-0.png(初始帧)与 frame-1.png(状态变更
//! 后),两帧像素必不相同(反应式 diff 生效)。

#![allow(clippy::expect_used)]

use std::fs;
use std::path::PathBuf;

use forma_render::encode_png;
use forma_runtime_ts::TsRuntime;

mod common;

fn main() {
    let ts_path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/forma-demo-ts/src/main.ts");
    let ts_path = ts_path.canonicalize().expect("demo main.ts exists");
    let ts_source = fs::read_to_string(&ts_path).expect("read demo main.ts");
    assert!(
        ts_source.contains("interface DemoState"),
        "demo source is TypeScript"
    );

    let js = common::strip_typescript("main.ts", &ts_source).expect("strip demo typescript");
    assert!(
        !js.contains("interface DemoState"),
        "type declarations are erased"
    );
    println!("ts → js: {} bytes → {} bytes", ts_source.len(), js.len());

    let runtime = TsRuntime::with_backend(
        480,
        320,
        forma_render::make_backend(480, 320, forma_render::gpu_env_requested()),
    );
    runtime.eval(&js).expect("typescript demo mounts");

    let first = runtime.render().expect("first frame renders");
    fs::create_dir_all("target/forma-ts-demo").expect("demo dir");
    fs::write(
        "target/forma-ts-demo/frame-0.png",
        encode_png(&first).expect("png encodes"),
    )
    .expect("write frame-0");

    runtime
        .eval("app.state.count.set(7); app.state.filter.set(\"al\");")
        .expect("state updates apply");
    let second = runtime.render().expect("second frame renders");
    fs::write(
        "target/forma-ts-demo/frame-1.png",
        encode_png(&second).expect("png encodes"),
    )
    .expect("write frame-1");

    println!("frames differ: {}", first.rgba != second.rgba);
    println!("frame-0 → target/forma-ts-demo/frame-0.png");
    println!("frame-1 → target/forma-ts-demo/frame-1.png");
}
