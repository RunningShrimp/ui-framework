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

## 平台门控前提

- `forma-shell-native-macos` 的 objc2 依赖挂在 `[target.'cfg(target_os = "macos")'.dependencies]`,非 macOS 目标编译为空壳(`PLATFORM_SUPPORTED=false`),因此 Windows/Linux 可直接 `--workspace`;
- `forma-shell-web` 的 wasm 依赖同样按目标声明,原生构建为空壳。

## 与 podman 本地门禁的关系

podman `rust:1.99-trixie` 容器仍是提交前的本机 Linux 交叉验证;CI 是第二道
门(Windows 只能靠 CI 覆盖)。工具链版本固定 `1.99`,与 AGENTS.md 的 rustc 记录一致。

## 范围外

- 产物(wasm 包/截图)上传与发布流水线;
- Android/iOS 目标构建(需 ndk/模拟器,另立里程碑)。
