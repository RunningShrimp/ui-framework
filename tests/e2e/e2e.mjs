#!/usr/bin/env node
// FormaUI Web 端到端 E2E(无第三方依赖):CDP 驱动 headless Chrome,
// 真实指针/键盘事件 → wasm demo → 断言后端协商、原生 DPR、事件队列、焦点与真实 PNG 合成像素。
//
// 依赖:Node ≥ 22(全局 WebSocket/fetch)、Chrome(`CHROME_BIN` 或 PATH 上的 google-chrome/chromium)。
// 用法:先起静态服务器(端口 8080)+ headless Chrome(调试端口 9222),
// 再 `node tests/e2e/e2e.mjs`。
// 环境变量:E2E_URL / CDP_PORT / E2E_TIMEOUT_MS / E2E_SCREENSHOT / E2E_DPR / EXPECT_BACKEND。

import { inflateSync } from "node:zlib";

const URL_UNDER_TEST = process.env.E2E_URL ?? "http://127.0.0.1:8080/";
const CDP_PORT = Number(process.env.CDP_PORT ?? 9222);
const TIMEOUT_MS = Number(process.env.E2E_TIMEOUT_MS ?? 20000);
const SCREENSHOT = process.env.E2E_SCREENSHOT ?? "";
const E2E_DPR = Number(process.env.E2E_DPR ?? 1);
const EXPECT_BACKEND = (process.env.EXPECT_BACKEND ?? "")
  .split(",")
  .map((s) => s.trim())
  .filter(Boolean);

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

function paeth(a, b, c) {
  const p = a + b - c;
  const pa = Math.abs(p - a);
  const pb = Math.abs(p - b);
  const pc = Math.abs(p - c);
  if (pa <= pb && pa <= pc) return a;
  if (pb <= pc) return b;
  return c;
}

function decodePng(buf) {
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  assert(buf.length >= 8 && buf.subarray(0, 8).equals(sig), "PNG 文件头无效");

  let offset = 8;
  let width = 0;
  let height = 0;
  let bitDepth = 0;
  let colorType = 0;
  let interlace = 0;
  const idatChunks = [];

  while (offset + 8 <= buf.length) {
    const length = buf.readUInt32BE(offset);
    const type = buf.subarray(offset + 4, offset + 8).toString("ascii");
    const dataStart = offset + 8;
    const dataEnd = dataStart + length;
    assert(dataEnd + 4 <= buf.length, `PNG chunk ${type} 越界`);
    const data = buf.subarray(dataStart, dataEnd);
    if (type === "IHDR") {
      assert(length === 13, `IHDR 长度异常: ${length}`);
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      bitDepth = data[8];
      colorType = data[9];
      interlace = data[12];
    } else if (type === "IDAT") {
      idatChunks.push(data);
    } else if (type === "IEND") {
      break;
    }
    offset = dataEnd + 4;
  }

  assert(width > 0 && height > 0, `PNG 尺寸无效: ${width}x${height}`);
  assert(bitDepth === 8, `不支持的 PNG bitDepth=${bitDepth}`);
  assert(colorType === 2 || colorType === 6, `不支持的 PNG colorType=${colorType}`);
  assert(interlace === 0, `不支持隔行 PNG interlace=${interlace}`);
  assert(idatChunks.length > 0, "PNG 缺少 IDAT");

  const bpp = colorType === 6 ? 4 : 3;
  const stride = width * bpp;
  const raw = inflateSync(Buffer.concat(idatChunks));
  assert(raw.length === height * (stride + 1), `PNG 解压长度异常: ${raw.length}`);

  const pixels = new Uint8Array(height * stride);
  for (let y = 0; y < height; y++) {
    const rowIn = y * (stride + 1);
    const filter = raw[rowIn];
    const rowOut = y * stride;
    const prevOut = (y - 1) * stride;
    for (let x = 0; x < stride; x++) {
      const val = raw[rowIn + 1 + x];
      const left = x >= bpp ? pixels[rowOut + x - bpp] : 0;
      const up = y > 0 ? pixels[prevOut + x] : 0;
      const upLeft = y > 0 && x >= bpp ? pixels[prevOut + x - bpp] : 0;
      let recon;
      switch (filter) {
        case 0:
          recon = val;
          break;
        case 1:
          recon = (val + left) & 0xff;
          break;
        case 2:
          recon = (val + up) & 0xff;
          break;
        case 3:
          recon = (val + ((left + up) >> 1)) & 0xff;
          break;
        case 4:
          recon = (val + paeth(left, up, upLeft)) & 0xff;
          break;
        default:
          throw new Error(`不支持的 PNG filter=${filter}`);
      }
      pixels[rowOut + x] = recon;
    }
  }
  return { width, height, bpp, pixels };
}

function sampleStageRgb(png, rect, viewport) {
  const sx = png.width / viewport.w;
  const sy = png.height / viewport.h;
  const inset = 24;
  const x0 = Math.max(0, Math.round((rect.x + inset) * sx));
  const x1 = Math.min(png.width - 1, Math.round((rect.x + rect.w - inset) * sx));
  const y0 = Math.max(0, Math.round((rect.y + inset) * sy));
  const y1 = Math.min(png.height - 1, Math.round((rect.y + rect.h - inset) * sy));
  assert(x1 > x0 && y1 > y0, "PNG #stage 采样区域无效");

  const samples = [];
  const distinct = new Set();
  const cols = 16;
  const rows = 10;
  for (let r = 0; r < rows; r++) {
    const py = Math.round(y0 + ((y1 - y0) * r) / (rows - 1));
    for (let c = 0; c < cols; c++) {
      const px = Math.round(x0 + ((x1 - x0) * c) / (cols - 1));
      const idx = (py * png.width + px) * png.bpp;
      const rgb = [png.pixels[idx], png.pixels[idx + 1], png.pixels[idx + 2]];
      samples.push(rgb);
      distinct.add(`${rgb[0]},${rgb[1]},${rgb[2]}`);
    }
  }
  return { samples, distinctCount: distinct.size };
}

async function captureStageSamples(sessionId, rect, viewport) {
  await evaluate(
    sessionId,
    "new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))",
  );
  const shot = await send("Page.captureScreenshot", { format: "png" }, sessionId);
  const pngBuf = Buffer.from(shot.data, "base64");
  const png = decodePng(pngBuf);
  const sampled = sampleStageRgb(png, rect, viewport);
  return { pngBuf, png, ...sampled };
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
  assert(Number.isFinite(E2E_DPR) && E2E_DPR >= 1 && E2E_DPR <= 4, `E2E_DPR 无效: ${E2E_DPR}`);
  await connect();
  const { targetId } = await send("Target.createTarget", { url: URL_UNDER_TEST });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  await send(
    "Emulation.setDeviceMetricsOverride",
    { width: 1280, height: 900, deviceScaleFactor: E2E_DPR, mobile: false },
    sessionId,
  );
  await send("Page.enable", {}, sessionId);
  await send("Runtime.enable", {}, sessionId);

  await waitFor(
    sessionId,
    "window.__forma_boot === 'ready' && typeof window.__forma !== 'undefined'",
    "demo 启动(ready 标记)",
  );

  const metrics = await evaluate(
    sessionId,
    `(() => { const r = document.getElementById('stage').getBoundingClientRect();
        return {
          rect: { x: r.x, y: r.y, w: r.width, h: r.height },
          viewport: { w: window.innerWidth, h: window.innerHeight },
          hasLegacyBuffer: document.getElementById('forma-logical-buffer') !== null,
        }; })()`,
  );
  const { rect, viewport } = metrics;
  assert(rect.w > 0 && rect.h > 0, "画布可见");
  assert(metrics.hasLegacyBuffer === false, "不应再存在 #forma-logical-buffer 离屏拉伸画布");
  const scaleX = rect.w / 1120;
  const scaleY = rect.h / 700;

  // 1) 读取真实导出的 Workbench 调试探针、协商后端、DPR 与后备缓冲尺寸。
  const initialHash = await evaluate(sessionId, "window.__forma.debug_hash()");
  assert(typeof initialHash === "string" && initialHash.startsWith("#"), `路由 hash 异常: ${initialHash}`);
  const axCount = await evaluate(sessionId, "window.__forma.debug_ax_count()");
  assert(axCount > 0, `AX 节点数应 > 0: ${axCount}`);
  const initialStats = await evaluate(sessionId, "JSON.parse(window.__forma.debug_stats())");
  assert(initialStats.active_case && initialStats.hash === initialHash, `运行态快照异常: ${JSON.stringify(initialStats)}`);
  assert(
    ["webgpu", "webgl2", "canvas2d"].includes(initialStats.backend),
    `未知后端标签: ${JSON.stringify(initialStats.backend)}`,
  );
  if (EXPECT_BACKEND.length > 0) {
    assert(
      EXPECT_BACKEND.includes(initialStats.backend),
      `后端 ${initialStats.backend} 不在期望列表 [${EXPECT_BACKEND.join(",")}] 中`,
    );
  }
  assert(
    Math.abs(initialStats.dpr - E2E_DPR) <= 1e-3,
    `DPR 不匹配: stats=${initialStats.dpr} expected=${E2E_DPR}`,
  );
  const [bw, bh] = initialStats.backing.split("x").map(Number);
  const expBw = Math.round(1120 * E2E_DPR);
  const expBh = Math.round(700 * E2E_DPR);
  assert(
    Math.abs(bw - expBw) <= 1 && Math.abs(bh - expBh) <= 1,
    `backing 尺寸不匹配: stats=${initialStats.backing} expected=${expBw}x${expBh}`,
  );
  console.log(
    `PASS 初始状态 backend=${initialStats.backend} dpr=${initialStats.dpr} backing=${initialStats.backing} case=${initialStats.active_case} ax=${axCount} hash=${initialHash}`,
  );

  const isGpuBackend = initialStats.backend === "webgpu" || initialStats.backend === "webgl2";
  const hasFontParam = URL_UNDER_TEST.includes("font=");
  if (isGpuBackend && hasFontParam) {
    // Wait for async font fetch + next SceneDirect frame so glyph_atlas_uploads avoids startup race.
    await waitFor(
      sessionId,
      "JSON.parse(window.__forma.debug_present_stats()).glyph_atlas_uploads >= 1",
      "SceneDirect 字体加载并上传字形图集 (glyph_atlas_uploads >= 1)",
    );
  }
  const initialPresent = await evaluate(
    sessionId,
    "JSON.parse(window.__forma.debug_present_stats())",
  );
  if (isGpuBackend) {
    assert(
      initialPresent.scene_direct_frames >= 1,
      `GPU 后端应走 SceneDirect: ${JSON.stringify(initialPresent)}`,
    );
    assert(
      initialPresent.cpu_pixels_uploads === 0 && initialPresent.cpu_pixels_bytes_uploaded === 0,
      `GPU 后端不应发生 CpuPixels 全屏上传: ${JSON.stringify(initialPresent)}`,
    );
  } else {
    assert(
      initialPresent.scene_direct_frames === 0,
      `Canvas2d 不应走 SceneDirect: ${JSON.stringify(initialPresent)}`,
    );
    assert(
      initialPresent.cpu_pixels_uploads >= 1,
      `Canvas2d 应记录 CpuPixels 上传: ${JSON.stringify(initialPresent)}`,
    );
  }
  console.log(
    `PASS SceneDirect 统计校验 backend=${initialStats.backend} scene_direct=${initialPresent.scene_direct_frames} cpu_uploads=${initialPresent.cpu_pixels_uploads} cpu_bytes=${initialPresent.cpu_pixels_bytes_uploaded} atlas_uploads=${initialPresent.glyph_atlas_uploads}`,
  );

  // 2) 通过真实导出 API 测试搜索查询往返与复位。
  await evaluate(sessionId, `window.__forma.debug_set_search_query("button")`);
  const queryAfter = await evaluate(sessionId, "window.__forma.debug_search_query()");
  assert(queryAfter === "button", `搜索查询应为 button,实际为 ${JSON.stringify(queryAfter)}`);
  await evaluate(sessionId, `window.__forma.debug_set_search_query("")`);
  const queryReset = await evaluate(sessionId, "window.__forma.debug_search_query()");
  assert(queryReset === "", `搜索查询复位失败: ${JSON.stringify(queryReset)}`);
  console.log("PASS 搜索查询读写与复位");

  // 2.5) 主题点击前截取真实合成器 PNG 并校验非空白/多色 RGB 方差。
  const preShot = await captureStageSamples(sessionId, rect, viewport);
  assert(
    preShot.distinctCount >= 3,
    `点击前 #stage 采样颜色过少(疑似白屏/纯色): distinct=${preShot.distinctCount}`,
  );
  const prePresent = await evaluate(sessionId, "JSON.parse(window.__forma.debug_present_stats())");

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
    `JSON.parse(window.__forma.debug_stats()).theme !== ${JSON.stringify(initialTheme)} && JSON.parse(window.__forma.debug_present_stats()).full > ${prePresent.full}`,
    "点击 wb:theme 切换主题并重绘",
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
  if (isGpuBackend) {
    assert(
      stats.scene_direct_frames - prePresent.scene_direct_frames >= 1,
      `主题切换后应新增 SceneDirect 帧: before=${JSON.stringify(prePresent)} after=${JSON.stringify(stats)}`,
    );
    assert(
      stats.cpu_pixels_uploads - prePresent.cpu_pixels_uploads === 0 &&
        stats.cpu_pixels_bytes_uploaded - prePresent.cpu_pixels_bytes_uploaded === 0,
      `主题切换不应触发 CpuPixels 上传: before=${JSON.stringify(prePresent)} after=${JSON.stringify(stats)}`,
    );
  }
  console.log(
    `PASS 上屏规划器 full=${stats.full} partial=${stats.partial} skipped=${stats.skipped} scene_direct=${stats.scene_direct_frames} cpu_uploads=${stats.cpu_pixels_uploads} atlas_uploads=${stats.glyph_atlas_uploads}`,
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

  // 6.5) 点击已挂载的 Role::TextInput 检视器输入框,断言隐藏 IME <input> 锚点 left > 0 且失焦回退离屏。
  const inputCenter = await evaluate(sessionId, "window.__forma.debug_text_input_center()");
  assert(inputCenter && inputCenter.includes(","), `未找到 Role::TextInput 坐标: ${JSON.stringify(inputCenter)}`);
  const [ix, iy] = inputCenter.split(",").map(Number);
  const inputClickX = rect.x + ix * scaleX;
  const inputClickY = rect.y + iy * scaleY;
  for (const type of ["mousePressed", "mouseReleased"]) {
    await send(
      "Input.dispatchMouseEvent",
      { type, x: inputClickX, y: inputClickY, button: "left", clickCount: 1 },
      sessionId,
    );
  }
  await waitFor(
    sessionId,
    "(() => { const el = document.querySelector('input[aria-hidden=\"true\"]'); return el !== null && el.getBoundingClientRect().left > 0; })()",
    "点击 Role::TextInput 后隐藏 IME <input> 定位到 left > 0",
  );
  const imeLeft = await evaluate(
    sessionId,
    "document.querySelector('input[aria-hidden=\"true\"]').getBoundingClientRect().left",
  );
  assert(imeLeft > 0, `隐藏 IME <input> left 应 > 0,实际为 ${imeLeft}`);
  console.log(`PASS 隐藏 IME <input> 动态定位 left=${imeLeft.toFixed(1)}px`);

  // 7) 主题切换后真实 PNG 合成像素校验(兼容 WebGPU/WebGL2/Canvas2d 全部后端)。
  const postShot = await captureStageSamples(sessionId, rect, viewport);
  assert(
    postShot.distinctCount >= 3,
    `点击后 #stage 采样颜色过少(疑似白屏/纯色): distinct=${postShot.distinctCount}`,
  );
  let changedPixels = 0;
  for (let i = 0; i < preShot.samples.length; i++) {
    const a = preShot.samples[i];
    const b = postShot.samples[i];
    if (a[0] !== b[0] || a[1] !== b[1] || a[2] !== b[2]) {
      changedPixels++;
    }
  }
  assert(
    changedPixels > 0,
    `wb:theme 点击前后 #stage 合成 RGB 像素未变化(backend=${initialStats.backend}, png=${postShot.png.width}x${postShot.png.height})`,
  );
  console.log(
    `PASS PNG 合成校验 backend=${initialStats.backend} png=${postShot.png.width}x${postShot.png.height} distinct=${preShot.distinctCount}->${postShot.distinctCount} theme_rgb_delta_px=${changedPixels}/${preShot.samples.length}`,
  );

  // 8) 真实 DOM ARIA 镜像快照校验(SPEC-V5-05-R4):在帧刷完后断言节点数与 debug_ax_count() 精确一致。
  await waitFor(
    sessionId,
    `(() => {
      const m = document.querySelector('[data-forma-aria-mirror="true"]');
      const n = window.__forma.debug_ax_count();
      return m !== null && n > 0 && m.children.length === n;
    })()`,
    "ARIA 镜像容器子节点数与 debug_ax_count() 精确一致",
  );
  const ariaSnap = await evaluate(
    sessionId,
    `(() => {
      const m = document.querySelector('[data-forma-aria-mirror="true"]');
      const axCount = window.__forma.debug_ax_count();
      if (!m) return { exists: false, axCount };
      const validRoles = new Set([
        "button", "textbox", "switch", "checkbox", "radio", "link", "slider",
        "tab", "tabpanel", "dialog", "img", "paragraph", "heading", "listbox",
        "option", "navigation", "group", "progressbar", "alert", "menu",
        "menuitem", "tree", "grid", "combobox", "tooltip", "tablist", "status",
      ]);
      const interactiveRoles = new Set(["button", "textbox", "tab", "checkbox"]);
      const checkableRoles = new Set(["checkbox", "switch", "radio"]);
      const children = Array.from(m.children);
      let missingId = 0;
      let missingLabel = 0;
      let invalidRoles = [];
      let interactiveLabeled = 0;
      let badChecked = 0;
      let focusedCount = 0;
      for (const el of children) {
        const fid = el.getAttribute("data-forma-id");
        if (!fid || !fid.includes(":")) missingId++;
        const role = el.getAttribute("role");
        if (!role || role === "text" || !validRoles.has(role)) invalidRoles.push(role);
        const label = el.getAttribute("aria-label");
        if (label === null) missingLabel++;
        if (interactiveRoles.has(role) && label && label.trim().length > 0) interactiveLabeled++;
        if (checkableRoles.has(role)) {
          const checked = el.getAttribute("aria-checked");
          if (checked !== "true" && checked !== "false") badChecked++;
        }
        if (el.getAttribute("tabindex") === "0" || el.getAttribute("data-forma-focused") === "true") {
          focusedCount++;
        }
      }
      return {
        exists: true,
        axCount,
        childCount: children.length,
        missingId,
        missingLabel,
        invalidRoles,
        interactiveLabeled,
        badChecked,
        focusedCount,
      };
    })()`,
  );
  assert(ariaSnap.exists === true, "缺少 [data-forma-aria-mirror=\"true\"] 容器");
  assert(
    ariaSnap.axCount > 0 && ariaSnap.childCount === ariaSnap.axCount,
    `ARIA 镜像节点数不匹配: children=${ariaSnap.childCount} axCount=${ariaSnap.axCount}`,
  );
  assert(ariaSnap.missingId === 0, `存在缺少有效 data-forma-id 的 ARIA 节点: ${ariaSnap.missingId}`);
  assert(ariaSnap.missingLabel === 0, `存在缺少 aria-label 的 ARIA 节点: ${ariaSnap.missingLabel}`);
  assert(
    ariaSnap.invalidRoles.length === 0,
    `存在非法 ARIA role(含禁止的 "text"): ${JSON.stringify(ariaSnap.invalidRoles)}`,
  );
  assert(
    ariaSnap.interactiveLabeled >= 1,
    `至少应有 1 个带非空 aria-label 的交互节点: ${JSON.stringify(ariaSnap)}`,
  );
  assert(ariaSnap.badChecked === 0, `可勾选节点 aria-checked 非法: ${ariaSnap.badChecked}`);
  console.log(
    `PASS ARIA 镜像 DOM 校验 nodes=${ariaSnap.childCount}/${ariaSnap.axCount} interactive_labeled=${ariaSnap.interactiveLabeled} focused=${ariaSnap.focusedCount}`,
  );

  if (SCREENSHOT) {
    const { writeFile } = await import("node:fs/promises");
    await writeFile(SCREENSHOT, postShot.pngBuf);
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
