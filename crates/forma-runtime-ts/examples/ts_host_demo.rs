//! Forma-TS 宿主 demo:同一棵组件树由 `FormaTS` 声明式 API 组建,经 `FUIC` v2
//! 批量通道与 P0–P7 单帧闭环光栅化为 PNG(无平台窗口,CI 可跑)。
//!
//! 运行:`cargo run -p forma-runtime-ts --example ts_host_demo`

use std::fs;
use std::io::BufWriter;
use std::path::PathBuf;

use forma_render::encode_png;
use forma_runtime_ts::TsRuntime;

const SCRIPT: &str = r#"
const count = FormaTS.signal(0);

// 声明式视图:信号变更经 FormaTS.defineView 自动编码为 FUIC v2 批次提交。
const app = FormaTS.defineView({
    render: () => FormaTS.h(
        "view",
        { name: "Forma-TS 演示窗口", width: 480, height: 320, padding: 24, gap: 8, background: 0 },
        FormaTS.h("text", { role: "title", text: "FormaUI · Forma-TS 宿主", color: 3 }),
        FormaTS.h(
            "view",
            { name: "内容卡片", padding: 16, gap: 8, background: 1 },
            FormaTS.h("text", { role: "body", text: "JS 描述树 · Rust 执行帧循环", color: 3 }),
            FormaTS.h("text", { role: "caption", text: "同一棵组件树,两套皮肤,一个内核", color: 4 }),
            FormaTS.h("text", { role: "body", text: "点击 " + count.get() + " 次", color: 3 }),
            FormaTS.h("button", {
                key: "run",
                label: "运行",
                width: 140,
                height: 40,
                background: 5,
                color: 6,
                onTrigger: () => { count.set(count.get() + 1); },
            }),
        ),
        FormaTS.h("text", { role: "caption", text: "P0→P7 单帧闭环 · QuickJS 宿主 · 无平台窗口", color: 4 }),
    ),
});
if (app.mount() < 0) throw new Error(forma.lastError());

// agentAction 运行时 —— reversible 立即执行,destructive 挂 HITL 待人工确认。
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
try { archive.invokeFromAgent({}); } catch (e) {
    if (!e || e.code !== "approval_required") throw e;
}
archive.approve(request);
if (count.get() !== 99) throw new Error("approved action did not run");
if (forma.pendingApprovals() !== 1) throw new Error("expected one pending approval");
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runtime = TsRuntime::with_backend(
        480,
        320,
        forma_render::make_backend(480, 320, forma_render::gpu_env_requested()),
    );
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
