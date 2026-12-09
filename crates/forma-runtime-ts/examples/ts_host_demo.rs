//! Forma-TS 宿主 M1 demo:同一棵组件树由 JS 脚本组建,经 P0–P7
//! 单帧闭环光栅化为 PNG(无平台窗口,CI 可跑)。
//!
//! 运行:`cargo run -p forma-runtime-ts --example ts_host_demo`

use std::fs;
use std::io::BufWriter;
use std::path::PathBuf;

use forma_render::encode_png;
use forma_runtime_ts::TsRuntime;

const SCRIPT: &str = r#"
const root = forma.createNode("view",
    '{"width":480,"height":320,"padding":24,"gap":8,"background":0}');
if (root < 0) throw new Error(forma.lastError());
forma.setAccessible(root, "Generic", "Forma-TS 演示窗口");

const title = forma.createNode("text", '{"role":"title","color":3}');
if (title < 0) throw new Error(forma.lastError());
forma.setText(title, "FormaUI · Forma-TS 宿主");
forma.setAccessible(title, "Heading", "FormaUI · Forma-TS 宿主");
if (forma.appendChild(root, title) < 0) throw new Error(forma.lastError());

const card = forma.createNode("view",
    '{"padding":16,"gap":8,"background":1}');
if (card < 0) throw new Error(forma.lastError());
forma.setAccessible(card, "Generic", "内容卡片");
if (forma.appendChild(root, card) < 0) throw new Error(forma.lastError());

const cardTitle = forma.createNode("text", '{"role":"body","color":3}');
if (cardTitle < 0) throw new Error(forma.lastError());
forma.setText(cardTitle, "JS 描述树 · Rust 执行帧循环");
forma.setAccessible(cardTitle, "Text", "JS 描述树 · Rust 执行帧循环");
if (forma.appendChild(card, cardTitle) < 0) throw new Error(forma.lastError());

const subtitle = forma.createNode("text", '{"role":"caption","color":4}');
if (subtitle < 0) throw new Error(forma.lastError());
forma.setText(subtitle, "同一棵组件树,两套皮肤,一个内核");
forma.setAccessible(subtitle, "Text", "同一棵组件树,两套皮肤,一个内核");
if (forma.appendChild(card, subtitle) < 0) throw new Error(forma.lastError());

// M2:信号驱动的增量更新 —— effect 在信号变更后重写文本并 tick 重绘。
const count = FormaTS.signal(0);
const counter = forma.createNode("text", '{"role":"body","color":3}');
if (counter < 0) throw new Error(forma.lastError());
forma.setText(counter, "点击 0 次");
if (forma.appendChild(card, counter) < 0) throw new Error(forma.lastError());
FormaTS.effect(() => {
    forma.updateNode(counter, JSON.stringify({ text: "点击 " + count.get() + " 次" }));
    forma.tick();
});

// M2:agentAction 运行时 —— reversible 立即执行,destructive 挂 HITL 待人工确认。
const increment = FormaTS.agentAction({
    name: "increment",
    description: "计数器 +1",
    risk: "reversible",
    run: () => { count.set(count.get() + 1); },
});
increment.invokeFromUser();
increment.invokeFromUser();

const archive = FormaTS.agentAction({
    name: "archive",
    description: "归档演示(破坏性)",
    risk: "destructive",
    run: () => { count.set(99); },
});
let request = -1;
try { archive.invokeFromAgent({}); } catch (e) {
    if (!e || e.code !== "approval_required") throw e;
    request = e.request;
}
if (request < 0) throw new Error("expected approval_required");
// 二次 Agent 调用仍被拦(新请求入队,旧请求未批准不消失)。
try { archive.invokeFromAgent({}); } catch (e) {
    if (!e || e.code !== "approval_required") throw e;
}
// 人工确认通道:核销后执行,计数跳到 99。
archive.approve(request);
if (count.get() !== 99) throw new Error("approved action did not run");
if (forma.pendingApprovals() !== 1) throw new Error("expected one pending approval");

const button = forma.createNode("button",
    '{"width":140,"height":40,"background":5}');
if (button < 0) throw new Error(forma.lastError());
forma.setAccessible(button, "Button", "运行");
if (forma.appendChild(card, button) < 0) throw new Error(forma.lastError());

const label = forma.createNode("text", '{"role":"body","color":6}');
if (label < 0) throw new Error(forma.lastError());
forma.setText(label, "运行");
if (forma.appendChild(button, label) < 0) throw new Error(forma.lastError());

const footer = forma.createNode("text", '{"role":"caption","color":4}');
if (footer < 0) throw new Error(forma.lastError());
forma.setText(footer, "P0→P7 单帧闭环 · QuickJS 宿主 · 无平台窗口");
forma.setAccessible(footer, "Text", "单帧闭环说明");
if (forma.appendChild(root, footer) < 0) throw new Error(forma.lastError());

if (forma.finish(root) < 0) throw new Error(forma.lastError());
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = TsRuntime::new(480, 320);
    runtime.eval(SCRIPT)?;
    let pixels = runtime.render()?;
    let png = encode_png(&pixels)?;

    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/formats-demo");
    fs::create_dir_all(&out_dir)?;
    let path = out_dir.join("formats-host-default.png");
    let file = fs::File::create(&path)?;
    let mut writer = BufWriter::new(file);
    std::io::Write::write_all(&mut writer, &png)?;

    let opaque = pixels
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] == 255)
        .count();
    let total = pixels.width as usize * pixels.height as usize;
    println!(
        "[formats-demo] Forma-TS 宿主渲染完成:{}x{},覆盖 {}/{} px ({:.1}%)",
        pixels.width,
        pixels.height,
        opaque,
        total,
        (opaque as f64) * 100.0 / (total as f64)
    );
    println!("PNG → {}", path.display());
    Ok(())
}
