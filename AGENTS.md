# FormaUI Repository Agent Contract (≤ 3,000 chars, ai-native §7.2)

FormaUI:<15k LOC Rust 微内核 + 双同构前端(Forma-TS/Forma-Rust)的跨端 UI 框架。
真相源:`docs/architecture/`(总纲 + 4 专题规范 + ADR-001…014);实现级设计:`docs/design/`。
改动本文件或规范常量,必须先改 `docs/architecture/` 并走 ADR,再动代码。

## 1. Mandatory 4-Step Workflow

1. **Reproduce First**:改代码前先复现——写/跑失败测试(`cargo test -p <crate>`)或 CLI 冒烟,确认红基线。
2. **Locate Structurally**:读具体文件/符号定位;不整树倾倒、不无限翻页搜索。
3. **Minimal Atomic Edit**:最小原子改动,一次只动一个 crate/一个行为;测试行为化命名(如 `diamond_dependency_evaluates_each_node_once`),一个测试只验证一个行为,放 `#[cfg(test)] mod tests`(允许 unwrap/expect)。
4. **Verify & Converge**:提交前全绿门禁:`cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint`;mac + podman 双跑;同一错误指纹重复两次或重试 >3 → 回退重读规范/详设。

## 2. Hard Architecture & Ergonomic Boundaries

- **Kernel DAG(红线 1/2/2b)**:`forma-kernel` 零外部依赖(仅 core+alloc;`std` 仅 panic 隔离),不依赖 sibling crate;layout/text/design/render 仅依赖 kernel、彼此禁依赖;`forma-engine`(L2)收口 kernel+layout+text(ADR-005),禁依赖 L6 与前端。
- **No unsafe/no-panic**:全 workspace `unsafe_code = deny`(ADR-008 受控破例区除外);库代码禁 `unwrap/expect`(clippy deny);错误统一 `forma_kernel::FormaError`。
- **Flat Rust API(红线 4)**:场景/渲染树公共句柄一律 `Copy` 代际句柄(NodeId);响应式句柄(Signal/Memo/Effect/Owner)按 ADR-013 豁免(Clone 非 Copy、生命周期受管);公共 API 禁返回借用生命周期、禁 `<'a>` 借用迭代器。
- **Constants are guardrails(红线 5)**:`MAX_REACTIVE_DEPTH=64`、`MAX_LAYOUT_PASSES=4`、`LAYOUT_HYSTERESIS_DP=4.0`、DirtyFlags 位定义——改前先改规范并走 ADR。
- **Frame-loop invariants(core-engine §4.1)**:P1 菱形依赖仅算一次,单帧重入 ≤64,闭环写入熔断 `ReactiveCycleDetected`;P3 起布局到帧末禁写业务 Signal、布局期禁增删节点;单帧重排 ≤4 轮、迟滞 ±4dp;交互节点必带 Role + 非空 AccessibleName。
- **Dependency registry**:新增外部依赖必须先登记到 `docs/design/DEPENDENCY-REGISTRY.md` 并同步 `forma-harness/src/arch_gate.rs::allowed_externals` 静态对拍表;kernel 现状零依赖。

## 3. Inner & Outer Loop Commands

- 构建/测试:`cargo build --workspace` / `cargo test --workspace`
- 内核 no_std 线:`cargo build -p forma-kernel --no-default-features`
- 内核 LOC 预算(≤15000):`find crates/forma-kernel -name '*.rs' | xargs wc -l`
- Linux 交叉验证:`podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie cargo test --workspace`
- GPU 后端编译线(ADR-011):`cargo check -p forma-render --features gpu`(无 GPU 环境只验编译)
- Web 平台构建(wasm32):`cargo build -p forma-shell-web --target wasm32-unknown-unknown`
- AGENTS.md 预算门(ai-native §7.2):`cargo run -q -p forma-cli -- agents --check`
- 反作弊门(测试水位只增不减):`cargo run -q -p forma-cli -- check`;删测试/删断言/加 `#[ignore]`/下调 `.forma/test-baseline.json` → exit 6 需人工审签。

## 4. Zero-Hallucination Local Docs (Version-Pinned)

- 规范与决策:`docs/architecture/` + `docs/adr/`;实现级设计:`docs/design/`(逐里程碑 PHASE-*.md,详设先行)。
- 外部依赖登记真源:`docs/design/DEPENDENCY-REGISTRY.md`。
- 代码风格:公共项一律 `///` 文档并标注规范出处;`//` 只写"为什么"。
- 目录速览:`docs/architecture/` 规范 · `docs/adr/` 决策记录 · `docs/design/` 实现设计 · `crates/` 实现(kernel→layout/text/design/render→engine→ax/runtime-ts/rust-dsl/parity→shell 系→cli/harness)。
