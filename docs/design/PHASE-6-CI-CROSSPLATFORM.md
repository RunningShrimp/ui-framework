# 跨平台 CI(Phase 6)

## 目标

把「提交前必须全绿」从本机约定升级为三平台自动门禁:Linux(ubuntu)、
macOS、Windows 跑同一组命令,任何平台失败即红。

## 门禁矩阵

| 步骤 | ubuntu | macos | windows |
| --- | --- | --- | --- |
| `cargo fmt --all --check` | ✓ | ✓ | ✓ |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | ✓ | ✓ | ✓ |
| `cargo test --workspace` | ✓ | ✓ | ✓ |
| `cargo build -p forma-kernel --no-default-features` | ✓ | ✓ | – |
| `cargo build -p forma-shell-web --target wasm32-unknown-unknown` | ✓ | ✓ | – |

Shell 统一用 `bash`(Windows 上由 Git Bash 提供),保证三条命令与 AGENTS.md 逐字一致。

## WS 冒烟 job(ubuntu)

真实 socket 上的传输行为单列一个 job,不与三平台矩阵混跑(只在 Linux 上有意义):

| 步骤 | 说明 |
| --- | --- |
| `bash scripts/ws-concurrency-smoke.sh 2` | 2 个并发客户端,断言握手 / 9 工具 / `-32000` / accepted 数 |
| `bash scripts/ws-backpressure-smoke.sh` | 5 MiB 慢读帧,断言 `Close(1009)` 与断开 |

两个脚本已在 `podman run rust:1.99-trixie` 容器内实测通过(2026-12-10),job 超时 15 分钟。

## 平台门控前提

- `forma-shell-native-macos` 的 objc2 依赖挂在 `[target.'cfg(target_os = "macos")'.dependencies]`,非 macOS 目标编译为空壳(`PLATFORM_SUPPORTED=false`),因此 Windows/Linux 可直接 `--workspace`;
- `forma-shell-web` 的 wasm 依赖同样按目标声明,原生构建为空壳。

## 与 podman 本地门禁的关系

podman `rust:1.99-trixie` 容器仍是提交前的本机 Linux 交叉验证;CI 是第二道
门(Windows 只能靠 CI 覆盖)。工具链版本固定 `1.99`,与 AGENTS.md 的 rustc 记录一致。

## 范围外

- 产物(wasm 包/截图)上传与发布流水线;
- Android/iOS 目标构建(需 ndk/模拟器,另立里程碑)。
