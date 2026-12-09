#!/usr/bin/env node
// FormaUI Web 端到端 E2E(无第三方依赖):CDP 驱动 headless Chrome,
// 真实指针/键盘事件 → wasm demo → 断言计数、事件队列、焦点。
//
// 依赖:Node ≥ 22(全局 WebSocket/fetch)、Chrome(`CHROME_BIN` 或 PATH 上的 google-chrome/chromium)。
// 用法:先起静态服务器(端口 8080)+ headless Chrome(调试端口 9222),
// 再 `node tests/e2e/e2e.mjs`。
// 环境变量:E2E_URL / CDP_PORT / E2E_TIMEOUT_MS / E2E_SCREENSHOT。

const URL_UNDER_TEST = process.env.E2E_URL ?? "http://127.0.0.1:8080/";
const CDP_PORT = Number(process.env.CDP_PORT ?? 9222);
const TIMEOUT_MS = Number(process.env.E2E_TIMEOUT_MS ?? 20000);
const SCREENSHOT = process.env.E2E_SCREENSHOT ?? "";

let ws;
let nextId = 1;
const pending = new Map();

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function send(method, params = {}, sessionId = undefined) {
  const id = nextId++;
  const payload = { id, method, params };
  if (sessionId) payload.sessionId = sessionId;
  ws.send(JSON.stringify(payload));
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    setTimeout(() => {
      if (pending.has(id)) {
        pending.delete(id);
        reject(new Error(`CDP ${method} 超时(${TIMEOUT_MS}ms)`));
      }
    }, TIMEOUT_MS);
  });
}

function onMessage(raw) {
  const msg = JSON.parse(raw);
  if (msg.id && pending.has(msg.id)) {
    const { resolve, reject } = pending.get(msg.id);
    pending.delete(msg.id);
    if (msg.error) reject(new Error(`${msg.error.message} (${msg.error.code})`));
    else resolve(msg.result);
  }
}

async function evaluate(sessionId, expression) {
  const result = await send(
    "Runtime.evaluate",
    { expression, returnByValue: true, awaitPromise: true },
    sessionId,
  );
  if (result.exceptionDetails) {
    throw new Error(`evaluate 异常: ${result.exceptionDetails.text}`);
  }
  return result.result.value;
}

async function waitFor(sessionId, expression, what) {
  const deadline = Date.now() + TIMEOUT_MS;
  while (Date.now() < deadline) {
    if (await evaluate(sessionId, expression)) return;
    await sleep(100);
  }
  throw new Error(`等待超时: ${what}`);
}

function assert(cond, message) {
  if (!cond) throw new Error(`断言失败: ${message}`);
}

async function connect() {
  const version = await fetch(`http://127.0.0.1:${CDP_PORT}/json/version`);
  const { webSocketDebuggerUrl } = await version.json();
  ws = new WebSocket(webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.onopen = resolve;
    ws.onerror = (event) => reject(new Error(`CDP 连接失败: ${event.message ?? event}`));
  });
  ws.onmessage = (event) => onMessage(event.data);
}

async function main() {
  await connect();
  const { targetId } = await send("Target.createTarget", { url: URL_UNDER_TEST });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  await send("Page.enable", {}, sessionId);
  await send("Runtime.enable", {}, sessionId);

  await waitFor(
    sessionId,
    "window.__forma_boot === 'ready' && typeof window.__forma !== 'undefined'",
    "demo 启动(ready 标记)",
  );

  const rect = await evaluate(
    sessionId,
    `(() => { const r = document.getElementById('stage').getBoundingClientRect();
        return { x: r.x, y: r.y, w: r.width, h: r.height }; })()`,
  );
  assert(rect.w > 0 && rect.h > 0, "画布可见");
  const scale = rect.w / 480;

  // 1) 真实指针点击「加一」按钮(逻辑坐标:按钮 49×40 @ x=20..69, y≈88..128)。
  const clickX = rect.x + 44 * scale;
  const clickY = rect.y + 108 * scale;
  for (const type of ["mousePressed", "mouseReleased"]) {
    await send(
      "Input.dispatchMouseEvent",
      { type, x: clickX, y: clickY, button: "left", clickCount: 1 },
      sessionId,
    );
  }
  await waitFor(sessionId, "window.__forma.debug_count() === 1", "点击计数 → 1");
  console.log("PASS 指针点击 → 计数 1");

  // 2) 事件队列被宿主 drain(残留 0)。
  await waitFor(sessionId, "window.__forma.debug_queued() === 0", "事件队列排空");
  console.log("PASS 壳事件队列排空");

  // 2b) R-M6:上屏规划器在静态帧跳过贴图(全帧/局部/跳过统计)。
  await waitFor(
    sessionId,
    "JSON.parse(window.__forma.debug_present_stats()).skipped >= 1",
    "静态帧跳过上屏",
  );
  const stats = await evaluate(
    sessionId,
    "JSON.parse(window.__forma.debug_present_stats())",
  );
  assert(stats.full >= 1, `首帧应整帧上屏: ${JSON.stringify(stats)}`);
  console.log(
    `PASS 上屏规划器 full=${stats.full} partial=${stats.partial} skipped=${stats.skipped}`,
  );

  // 3) 键盘 Tab 聚焦输入框(输出焦点 + 编辑目标)。
  await send(
    "Input.dispatchKeyEvent",
    { type: "keyDown", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9 },
    sessionId,
  );
  await send(
    "Input.dispatchKeyEvent",
    { type: "keyUp", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9 },
    sessionId,
  );
  await waitFor(sessionId, "window.__forma.debug_text().includes('focus=Some')", "Tab 聚焦");
  console.log("PASS Tab 聚焦");

  // 4) 画布已呈现:按钮 (44,108) 处应为不透明蓝(alpha=255);
  //    根节点无 fill,画布其余区域本来透明,不能用中心像素当断言。
  const pixel = await evaluate(
    sessionId,
    `(() => { const c = document.getElementById('stage');
        return Array.from(c.getContext('2d').getImageData(44, 108, 1, 1).data); })()`,
  );
  assert(pixel[3] >= 250 && pixel[2] > 200, `按钮像素异常: ${JSON.stringify(pixel)}`);

  if (SCREENSHOT) {
    const shot = await send("Page.captureScreenshot", { format: "png" }, sessionId);
    const { writeFile } = await import("node:fs/promises");
    await writeFile(SCREENSHOT, Buffer.from(shot.data, "base64"));
    console.log(`INFO 截图 → ${SCREENSHOT}`);
  }

  await send("Target.closeTarget", { targetId });
  console.log("E2E PASS");
}

main()
  .catch((error) => {
    console.error("E2E FAIL:", error.message);
    process.exitCode = 1;
  })
  .finally(() => {
    ws?.close();
    setTimeout(() => process.exit(process.exitCode ?? 0), 50);
  });
