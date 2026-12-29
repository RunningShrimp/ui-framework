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
  await send(
    "Emulation.setDeviceMetricsOverride",
    { width: 1280, height: 900, deviceScaleFactor: 1, mobile: false },
    sessionId,
  );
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
  const scaleX = rect.w / 1120;
  const scaleY = rect.h / 700;

  // 1) 读取真实导出的 Workbench 调试探针与无障碍节点数。
  const initialHash = await evaluate(sessionId, "window.__forma.debug_hash()");
  assert(typeof initialHash === "string" && initialHash.startsWith("#"), `路由 hash 异常: ${initialHash}`);
  const axCount = await evaluate(sessionId, "window.__forma.debug_ax_count()");
  assert(axCount > 0, `AX 节点数应 > 0: ${axCount}`);
  const initialStats = await evaluate(sessionId, "JSON.parse(window.__forma.debug_stats())");
  assert(initialStats.active_case && initialStats.hash === initialHash, `运行态快照异常: ${JSON.stringify(initialStats)}`);
  console.log(`PASS 初始状态 case=${initialStats.active_case} ax=${axCount} hash=${initialHash}`);

  // 2) 通过真实导出 API 测试搜索查询往返与复位。
  await evaluate(sessionId, `window.__forma.debug_set_search_query("button")`);
  const queryAfter = await evaluate(sessionId, "window.__forma.debug_search_query()");
  assert(queryAfter === "button", `搜索查询应为 button,实际为 ${JSON.stringify(queryAfter)}`);
  await evaluate(sessionId, `window.__forma.debug_set_search_query("")`);
  const queryReset = await evaluate(sessionId, "window.__forma.debug_search_query()");
  assert(queryReset === "", `搜索查询复位失败: ${JSON.stringify(queryReset)}`);
  console.log("PASS 搜索查询读写与复位");

  // 3) 真实指针点击主题切换动作(wb:theme),断言主题状态更新与 hash 同步。
  const themeCenter = await evaluate(sessionId, `window.__forma.debug_action_center("wb:theme")`);
  assert(themeCenter && themeCenter.includes(","), `未找到 wb:theme 坐标: ${JSON.stringify(themeCenter)}`);
  const [tx, ty] = themeCenter.split(",").map(Number);
  const clickX = rect.x + tx * scaleX;
  const clickY = rect.y + ty * scaleY;
  for (const type of ["mousePressed", "mouseReleased"]) {
    await send(
      "Input.dispatchMouseEvent",
      { type, x: clickX, y: clickY, button: "left", clickCount: 1 },
      sessionId,
    );
  }
  const initialTheme = initialStats.theme;
  await waitFor(
    sessionId,
    `JSON.parse(window.__forma.debug_stats()).theme !== ${JSON.stringify(initialTheme)}`,
    "点击 wb:theme 切换主题",
  );
  const afterStats = await evaluate(sessionId, "JSON.parse(window.__forma.debug_stats())");
  assert(afterStats.hash === (await evaluate(sessionId, "window.__forma.debug_hash()")), "hash 与 stats 不一致");
  console.log(`PASS 指针点击 wb:theme → ${initialTheme} -> ${afterStats.theme}`);

  // 4) 事件队列被宿主 drain(残留 0)。
  await waitFor(sessionId, "window.__forma.debug_queued() === 0", "事件队列排空");
  console.log("PASS 壳事件队列排空");

  // 5) 上屏规划器在静态帧跳过贴图(全帧/局部/跳过统计)。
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

  // 6) 键盘 Tab 导航事件被宿主正常消费且保持队列排空。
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
  await waitFor(sessionId, "window.__forma.debug_queued() === 0", "Tab 事件排空");
  const postTabHash = await evaluate(sessionId, "window.__forma.debug_hash()");
  assert(typeof postTabHash === "string" && postTabHash.startsWith("#"), `Tab 后 hash 异常: ${postTabHash}`);
  console.log("PASS Tab 键盘事件派发与排空");

  // 7) 画布已呈现非空白像素(按实际 backing buffer 尺寸采样多个位置)。
  const nonBlank = await evaluate(
    sessionId,
    `(() => { const c = document.getElementById('stage');
        const ctx = c.getContext('2d');
        const w = c.width, h = c.height;
        const sample = ctx.getImageData(0, 0, Math.min(w, 64), Math.min(h, 64)).data;
        const mid = ctx.getImageData(Math.floor(w * 0.5), Math.floor(h * 0.5), 1, 1).data;
        let opaque = 0;
        for (let i = 3; i < sample.length; i += 4) if (sample[i] >= 250) opaque++;
        return { opaque, mid: Array.from(mid) }; })()`,
  );
  assert(nonBlank.opaque > 0 && nonBlank.mid[3] >= 250, `画布渲染异常: ${JSON.stringify(nonBlank)}`);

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
