# CI 远端实跑清单(M6-R)

> 状态:**远端未实跑**。本仓库当前 `git remote -v` 为空,本文件定义「什么条件下才算跑通」与本地替代证据,
> 不把本地复刻当作远端证据。

## 一、远端前置(一次性)

| # | 项 | 命令/位置 | 通过判据 |
| --- | --- | --- | --- |
| 1 | 配置 remote | `git remote add origin <url>` | `git remote -v` 非空 |
| 2 | 推送到默认分支 | `git push -u origin main` | Actions 页面出现 run |
| 3 | Actions 已启用 | 仓库 Settings → Actions | `ci.yml` 与 `e2e-cron.yml` 出现在 workflow 列表 |
| 4 | 矩阵 runner 可用 | ubuntu-latest / macos-latest / windows-latest | `gates` 三个 OS 均 started |
| 5 | 无必需 secret | — | 两个 workflow 都不引用 `secrets.*`(当前如此;e2e 用 Chrome,不需要 secret) |
| 6 | 产物保留 | 默认 90 天;e2e 截图走 `actions/upload-artifact` | run 页面可下载 artifact |

## 二、本地复刻(有,但不是远端证据)

```bash
scripts/rehearse-ci.sh            # fmt/clippy/test/no_std/wasm32 + workflow YAML 结构校验
scripts/rehearse-ci.sh --with-cross   # 追加 cross-check.sh(windows-gnu + android)
scripts/rehearse-ci.sh --with-linux   # 追加 podman rust:1.99-trixie 的 cargo test
```

CI 步骤与本地命令的对照:

| CI 步骤(ci.yml) | 本地复刻 |
| --- | --- |
| `gates` → fmt/clippy/test | `rehearse-ci.sh` 前 3 步 |
| `gates` → no_std(kernel) | 第 4 步 |
| `gates` → wasm32(shell-web) | 第 5 步 |
| `portable-cross-check` | `--with-cross`(scripts/cross-check.sh) |
| `android-ndk-smoke` | 需 NDK;本机 `scripts/check-android.sh` 走 SKIP 路径 |
| `e2e-cron/web-e2e` | 本机 `tests/e2e` 的 CDP 冒烟(见 tests/e2e/README.md) |

## 三、e2e-cron 的远端专属判据

- runner 需 Chrome ≥ 96(workflow 内安装/使用系统 Chrome);
- `wasm-bindgen-cli` 版本必须与 `Cargo.lock` 的 `wasm-bindgen` 精确一致(当前 0.2.130),否则 wasm 加载失败;
- 页面在 headless 下 `document.hidden` 可能为 true → 依赖 demo 的 `setInterval` 兜底(已知行为,见 PHASE-6-WASM-E2E);
- 通过判据:run 绿色 + artifact 含 `e2e-*.png` + 日志出现 5 条断言 PASS。

## 四、当前阻塞(实测,2026-12-10)

| 项 | 结果 |
| --- | --- |
| `git remote -v` | 空 |
| `act` | 未安装 |
| `docker` | 未安装(podman 可用,但 act 依赖 docker daemon) |
| `python3 -c "import yaml"` | 缺失;改用 `ruby -ryaml`(可用)做 workflow 结构校验 |
| 结论 | 远端实跑不可能在本机完成;`scripts/rehearse-ci.sh` 提供本地等价门禁(已 PASS),据此声明的是「本地复刻,PASS;远端未验证」 |

## 五、验收话术(避免伪证)

- 允许说:「本地复刻 PASS(`rehearse-ci.sh`),远端 Actions 未验证(无 remote)。」
- 不允许说:「CI 通过」——除非给出 Actions run URL 与绿色状态截图。
