# Web E2E(CDP 直连,无测试框架依赖)

`e2e.mjs` 用 Node 内置 `fetch`/`WebSocket`(Node ≥ 22)直接驱动 headless Chrome 的
DevTools 协议,对 wasm demo 做真实指针/键盘事件断言。CI 定时任务见
`.github/workflows/e2e-cron.yml`。

## 断言契约

| # | 断言 | 读法 |
|---|------|------|
| 1 | 指针点击「加一」→ `点击次数:1` | `debug_count()` |
| 2 | 壳事件队列已排空 | `debug_queued()` 为 0 |
| 3 | 上屏规划器走通 Skip/Full | `debug_present_stats()`:`full ≥ 1` 且 `skipped ≥ 1` |
| 4 | Tab 聚焦到输入框 | `debug_focus()` 非空 |
| 5 | 按钮像素为不透明蓝 | 画布采样 `rgb ≈ [62,131,246]`,alpha ≥ 250 |

任一断言失败即退出码非 0;截图写 `tests/e2e/out/screenshot.png`(可用 `E2E_SCREENSHOT` 改路径)。

## 本地复现

前置:Node ≥ 22、Chrome/Chromium、`rustup target add wasm32-unknown-unknown`、
与本仓库 `Cargo.lock` 一致的 `wasm-bindgen-cli`。

```bash
# 1) 构建 wasm 演示并打包
cargo build -p forma-shell-web-demo --target wasm32-unknown-unknown --release
wasm-bindgen \
  target/wasm32-unknown-unknown/release/forma_shell_web_demo.wasm \
  --target web --out-dir examples/forma-shell-web-demo/pkg

# 2) 静态服务
python3 -m http.server 8080 --directory examples/forma-shell-web-demo &

# 3) headless Chrome(CDP 9222)
google-chrome --headless=new --disable-gpu --no-first-run \
  --remote-debugging-port=9222 --user-data-dir=/tmp/chrome-e2e about:blank &

# 4) 跑断言
E2E_URL=http://127.0.0.1:8080/ E2E_SCREENSHOT=tests/e2e/out/screenshot.png \
  node tests/e2e/e2e.mjs
```

环境变量:`E2E_URL`(默认 `http://127.0.0.1:8080/`)、`CDP_PORT`(默认 9222)、
`E2E_TIMEOUT_MS`(默认 30000,等待 `window.__forma_boot === 'ready'`)、`E2E_SCREENSHOT`。

## 环境假设与坑

- 页面自报就绪信号是 `window.__forma_boot`(`ready` / 错误信息),不是 DOM dataset。
- 隐藏标签页的 rAF 会被暂停,demo 用 200ms `setInterval` 兜底驱动帧;断言前需等待就绪。
- Canvas 背景透明处 `getImageData` 返回 alpha 0;像素断言只采按钮内部。
- wasm-bindgen-cli 版本必须与 crate 精确一致,否则加载时报版本不匹配。
- CI 侧 Chrome 由 runner 预装(`headless=new` 需 Chrome ≥ 96);本地版本不同不影响断言契约。
