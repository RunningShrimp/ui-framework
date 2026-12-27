# FormaUI Repository Agent Contract (≤ 3,000 chars)

FormaUI: `<15k LOC` Rust 微内核 + 双同构前端(Forma-TS/Forma-Rust)的跨端 UI 框架。
真相源: `docs/architecture/` + `docs/adr/` (分层/OS SSOT: `ADR-018`; v2 人体工学架构: `ADR-024`); 规格: `docs/sdd/`(含 `v2/`)、`docs/design/`。
改本文件或规范常量须先改 `docs/architecture/` 并走 ADR。

## 1. Mandatory 4-Step Workflow

1. **Reproduce First**: 先复现——写/跑失败测试(`cargo test -p <crate>`)或 CLI 冒烟确认红基线。
2. **Locate Structurally**: 读具体文件/符号定位,不整树倾倒、不无限翻页。
3. **Minimal Atomic Edit**: 最小原子改动,单次单 crate/单行为; 测试行为化命名,放 `#[cfg(test)] mod tests`(允许 unwrap/expect)。
4. **Verify & Converge**: `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint`; mac+podman 双跑; 同错 2 次或重试 >3 回退重读规范。

## 2. Hard Architecture Boundaries

- **每一行代码都是负担**(ADR-017):先删冗余/复用,再增代码;保留测试/诊断/安全检查。
- **L0–L4 DAG (ADR-018, 23→11 核心 crate)**:
  - **L0**: `forma-kernel` 零外依(`no_std`,仅 core+alloc;`std` 仅 panic 隔离),禁依 sibling。
  - **L1**: `forma-layout`/`forma-text`/`forma-render` 仅依 kernel,彼此禁依。
  - **L2**: `forma-design` 仅依 kernel。
  - **L3**: `forma-runtime`/`forma-platform`/`forma-rust-dsl`/`forma-runtime-ts`,禁反向依赖与环。
  - **L4**: `forma-ax`/`forma-cli`; `examples/` 与 `tests/` 置于 `crates/` 外。
- **No unsafe/no-panic**: 全仓 `unsafe_code = deny`(仅 ADR-008/011/018 FFI 单点破例,禁公有裸指针);库代码禁 `unwrap/expect`;错误统一 `forma_kernel::FormaError`。
- **Flat Rust API**: 场景/渲染句柄一律 `Copy` 代际 `NodeId`;响应式句柄按 ADR-013(`Clone` 非 `Copy`);公共 API 禁返回借用生命周期/`<'a>` 迭代器。
- **Constants**: `MAX_REACTIVE_DEPTH=64`、`MAX_LAYOUT_PASSES=4`、`LAYOUT_HYSTERESIS_DP=4.0`、DirtyFlags——改前先走 ADR。
- **Frame-loop invariants**: P1 菱形仅算一次、重入 ≤64、闭环熔断 `ReactiveCycleDetected`; P3 起布局到帧末禁写 Signal、禁增删节点; 重排 ≤4 轮、迟滞 ±4dp; 交互节点必带 Role + 非空 AccessibleName。
- **Dependencies**: 新外依先登记 `docs/design/DEPENDENCY-REGISTRY.md`,由 `forma-cli` 的 `arch-lint`(`cargo metadata`)校验;kernel 保持零依赖。

## 3. Commands

- 构建/测试: `cargo build --workspace` / `cargo test --workspace`
- 内核 `no_std`: `cargo build -p forma-kernel --no-default-features`
- 内核 LOC: `find crates/forma-kernel -name '*.rs' | xargs wc -l`
- Linux: `podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace`
- GPU(ADR-011): `cargo check -p forma-render --features gpu`
- Web(wasm32): `cargo build -p forma-platform --target wasm32-unknown-unknown`
- 架构/IR 门: `cargo run -q -p forma-cli -- arch-lint` / `codegen-ir --check`
- DX v2 CLI: `forma {new,add,dev,test --matrix-dlp}`
- 预算门: `test $(wc -m < AGENTS.md) -le 3000`

## 4. Local Docs

- `docs/architecture/` + `docs/adr/` (`ADR-018` 分层/OS SSOT; `ADR-024` v2)
- `docs/sdd/`: 重构规格(`v2/` 为 `SPEC-V2-01..05` 与 Wave 11A–11E)
- `docs/design/`: 活索引(`DEPENDENCY-REGISTRY.md` 等); 历史 `PHASE-*.md` 归档于 `docs/archive/design-phases/`
- 风格: 公共项 `///` 标注规范出处; `//` 只写"为什么"。
