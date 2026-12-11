# PHASE-8 · Gate Linux Clippy 线 M2

规范出处:ai-native §1(Verify & Converge「mac + podman 双跑」)、AGENTS.md §1 门禁定义。
前置:R243 发现 `rust:1.99-trixie` 镜像缺 rustfmt/clippy 组件,历史「podman clippy 绿」口径作废;`rehearse-ci.sh` 已修,gate.sh 未跟上。

## 现状

- `scripts/gate.sh:38-41` `--with-linux` 仅 `cargo test --workspace`,无组件安装、无 clippy/fmt。
- `scripts/rehearse-ci.sh:62-66` 已含 `rustup component add rustfmt clippy`,但同样只复刻 test。

## 目标(非目标)

- 目标:gate.sh `--with-linux` 在容器内依序执行 `rustup component add rustfmt clippy` → `cargo fmt --all --check` → `cargo clippy --workspace --all-targets --all-features -- -D warnings` → `cargo test --workspace`,与 mac 门禁全量对拍;rehearse-ci.sh `--with-linux` 同步补 fmt+clippy 两步(组件安装已有)。
- 非目标:不改 ci.yml(远端 runner 自带组件);不缓存容器层(保持 `--rm` 简单性);不动 gate.sh 其余步骤。

## 设计

1. 两个脚本容器命令统一为 `bash -c "rustup component add rustfmt clippy >/dev/null 2>&1; <steps>"`——组件安装静默(输出噪声大),失败会由后续 fmt/clippy 步自然暴露(缺组件时 cargo 直接报 not installed,set -e 语义下 gate.sh 立即非零退出;rehearse-ci.sh 记 FAIL)。
2. gate.sh 顺序即门禁顺序(§1);容器内任一步非零即整个 `bash -c` 非零,gate.sh `set -euo pipefail` 中止。
3. 无新依赖、无常量变更,不触发 ADR。

## 验收

- `bash -n scripts/gate.sh scripts/rehearse-ci.sh` 通过。
- podman 冒烟:容器内 `rustup component list --installed` 含 clippy 与 rustfmt;`cargo clippy -p forma-kernel -- -D warnings` exit 0(最小 crate 快验,全量 clippy 由门禁正式跑承担)。
- 脚本语义审查:两脚本容器命令逐行比对 ci.yml/AGENTS §1 步骤集合一致。

## 成本

- 全量容器 clippy 冷跑 30–60 分钟,门禁正式运行时承担;本 M2 只验命令形状。
