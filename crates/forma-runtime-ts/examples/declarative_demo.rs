//! Forma-TS 声明式组件 demo:defineView + h + 状态更新 → CPU 光栅 PNG。
//!
//! 演示 M3 的完整链路:JS 声明组件(状态/渲染函数)→ 挂载为宿主节点树 →
//! 状态变化经 effect 增量 patch → tick 重排重绘 → PNG 截图。
//!
//! 运行:`cargo run -p forma-runtime-ts --example declarative_demo`

#![allow(clippy::expect_used)]

use std::fs;

use forma_render::encode_png;
use forma_runtime_ts::TsRuntime;

const SCRIPT: &str = r#"
globalThis.app = FormaTS.defineView({
  state: () => ({ count: 0, done: false }),
  render: (vm) => FormaTS.h(
    "view",
    { width: 480, height: 320, padding: 32, gap: 12, background: 0 },
    FormaTS.h("text", { role: "title", text: "FormaUI · 声明式组件" }),
    FormaTS.h("text", { role: "body", text: "h() 描述树 → JS 状态驱动 patch" }),
    FormaTS.h("text", { role: "caption", text: "点击次数:" + vm.state.count.get() }),
    vm.state.done.get()
      ? FormaTS.h("text", { role: "body", text: "已完成 · 展开的节点" })
      : FormaTS.h("text", { role: "caption", text: "未完成" })
  ),
});
if (app.mount() < 0) throw new Error(forma.lastError());
"#;

fn main() {
    let runtime = TsRuntime::new(480, 320);
    runtime.eval(SCRIPT).expect("declarative script mounts");

    let first = runtime.render().expect("first frame renders");
    let first_png = encode_png(&first).expect("png encodes");
    fs::create_dir_all("target/declarative-demo").expect("demo dir");
    fs::write("target/declarative-demo/declarative-before.png", first_png).expect("write png");

    runtime
        .eval("app.state.count.set(42); app.state.done.set(true);")
        .expect("state updates apply");
    let second = runtime.render().expect("second frame renders");
    let second_png = encode_png(&second).expect("png encodes");
    fs::write("target/declarative-demo/declarative-after.png", second_png).expect("write png");

    // M4:条件节点收回(子节点减少)——结构 diff 的删除路径。
    runtime
        .eval("app.state.done.set(false);")
        .expect("removal applies");
    let third = runtime.render().expect("third frame renders");
    let third_png = encode_png(&third).expect("png encodes");
    fs::write("target/declarative-demo/declarative-removed.png", third_png).expect("write png");

    let pixels = second.rgba.len() / 4;
    let opaque = second
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] == 255)
        .count();
    println!(
        "declarative demo: {} px, opaque {} ({:.1}%), diff vs before = {}",
        pixels,
        opaque,
        opaque as f32 / pixels as f32 * 100.0,
        first.rgba != second.rgba
    );
    println!("before  → target/declarative-demo/declarative-before.png");
    println!("after   → target/declarative-demo/declarative-after.png");
    println!("removed → target/declarative-demo/declarative-removed.png");
}
