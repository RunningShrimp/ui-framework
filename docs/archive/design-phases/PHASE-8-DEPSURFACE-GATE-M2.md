# PHASE-8 依赖面门禁 M2 详设(评审批次4:M-4 + M-5)

状态:已评审落地 · 日期 2026-12-13 · 来源:ui-framework-REVIEW-2026-12-13.md §4 M-4/M-5
前置:B-2(189af4f)已完成 `dependency_names` 全依赖表解析;本阶段把对拍表本身补全。

## 1. 问题陈述

### 1.1 M-4:对拍表只覆盖 6 个 L1/L2 crate,13 个 crate 整体逃逸

`forma-harness/src/arch_gate.rs` 的 `allowed_path_deps` / `allowed_externals` 仅枚举
kernel/design/layout/text/render/engine 六个 crate,其余 13 个 crate(L6 工具面与 shell 系)
`lint_crate` 直接返回空集,仅以 unlinted 行提示。后果:

- `forma-ax` 实际依赖 6 个 crate(design/engine/kernel/layout/render/text)+ dev(rust-dsl),
  与 ai-native §1.3 允许表「仅 forma-kernel」冲突,但门禁零输出;
- `forma-cli` 直接依赖 engine/kernel/layout/render,超出 ai-native §1.3 两行
(无头子命令行:kernel/layout/text/render/design;扩展行:harness+ax)的并集——`forma-engine` 不在任何允许行;
- shell 系 / runtime-ts / parity / rust-dsl 的 path 依赖完全无对拍。

### 1.2 M-5:外部依赖静态表缺口

`docs/design/DEPENDENCY-REGISTRY.md`(文档真源)与 `arch_gate::allowed_externals`(静态对拍表)缺 10 条实际在用依赖:

| 依赖 | 宿主 | 现状 |
| --- | --- | --- |
| `syn` | forma-harness | 两处均未登记 |
| `rquickjs` | forma-runtime-ts | 两处均未登记 |
| `serde_json` | forma-runtime-ts | 文档只登记 ax/cli/harness 行;runtime-ts 行缺 |
| `objc2` / `objc2-app-kit` / `objc2-core-foundation` / `objc2-foundation` | forma-shell-native-macos | 文档只登记 quartz-core 一条 |
| `windows-sys` | forma-shell-native-win32(嵌套表) | 文档有行;静态表无 |
| `wasm-bindgen` / `js-sys` / `web-sys` | forma-shell-web-demo | 文档行宿主只写 forma-shell-web |

## 2. 设计

### 2.1 决策(ADR-015):依赖面实然化

对拍表按「全量枚举、与实然一致」原则覆盖全部 19 crate:表即现实,任何新依赖必须
先改 DEPENDENCY-REGISTRY.md + 本表(同 AGENTS.md §2 登记纪律),否则 arch-lint exit 2。
forma-ax 全栈只读依赖与 forma-cli engine 直依由 ADR-015 溯源豁免(理由见 ADR);
ai-native §1.3 表同步修订,消除 forma-cli 双行冲突。

### 2.2 `allowed_path_deps` 全量表(19 crate,含 dev;与实然 Cargo.toml 一致)

```text
forma-kernel               -> []
forma-design               -> [forma-kernel]
forma-layout               -> [forma-kernel]
forma-text                 -> [forma-kernel]
forma-render               -> [forma-kernel]
forma-engine               -> [forma-kernel, forma-layout, forma-text]
forma-runtime-ts           -> [forma-design, forma-engine, forma-kernel, forma-layout, forma-render, forma-text]
forma-rust-dsl             -> [forma-ax, forma-design, forma-engine, forma-kernel, forma-layout, forma-render]
forma-parity               -> [forma-design, forma-engine, forma-kernel, forma-layout, forma-render, forma-runtime-ts, forma-rust-dsl, forma-text]
forma-ax                   -> [forma-design, forma-engine, forma-kernel, forma-layout, forma-render, forma-rust-dsl, forma-text]
forma-harness              -> [forma-kernel]
forma-cli                  -> [forma-ax, forma-engine, forma-harness, forma-kernel, forma-layout, forma-render]
forma-shell                -> [forma-design, forma-engine, forma-kernel, forma-layout, forma-render, forma-text]
forma-shell-native         -> [forma-engine, forma-kernel, forma-layout, forma-rust-dsl, forma-shell]
forma-shell-native-android -> [forma-engine, forma-kernel, forma-layout, forma-render, forma-shell, forma-shell-native]
forma-shell-native-macos   -> [forma-engine, forma-kernel, forma-layout, forma-render, forma-rust-dsl, forma-shell, forma-shell-native]
forma-shell-native-win32   -> [forma-engine, forma-kernel, forma-layout, forma-render, forma-rust-dsl, forma-shell, forma-shell-native]
forma-shell-web            -> [forma-engine, forma-kernel, forma-layout, forma-shell]
forma-shell-web-demo       -> [forma-engine, forma-kernel, forma-layout, forma-render, forma-rust-dsl, forma-shell, forma-shell-web]
```

### 2.3 `allowed_externals` 全量表

```text
forma-kernel/design/engine/parity/rust-dsl/shell/shell-native/shell-native-android -> []
forma-layout               -> [taffy]
forma-text                 -> [parley, ttf-parser]
forma-render               -> [vello_cpu, png, wgpu, vello, pollster]
forma-runtime-ts           -> [rquickjs, serde, serde_json]
forma-ax                   -> [serde_json]
forma-cli                  -> [serde, serde_json]
forma-harness              -> [serde, serde_json, syn]
forma-shell-native-macos   -> [objc2, objc2-app-kit, objc2-core-foundation, objc2-foundation, objc2-quartz-core]
forma-shell-native-win32   -> [windows-sys]
forma-shell-web            -> [js-sys, wasm-bindgen, web-sys]
forma-shell-web-demo       -> [js-sys, wasm-bindgen, web-sys]
```

`lint_crate` 对 `None`(未登记新 crate)行为不变:跳过并进 unlinted 通道显式报告。
填表后当前 workspace 的 unlinted 集应为空;该通道保留作未来新 crate 的逃逸警报。

### 2.4 文档同步

- `docs/design/DEPENDENCY-REGISTRY.md`:补 syn(harness)、rquickjs(runtime-ts)、
  serde_json(runtime-ts)、objc2 四件套(macos)、shell-web-demo 并入 wasm-bindgen/js-sys/web-sys 行;
- `docs/architecture/ai-native-harness-and-governance.md` §1.3 表:forma-ax 行扩为
  全栈只读视图(ADR-015);forma-cli 两行合并为一行,允许集 = harness、ax、engine、kernel、layout、render。

### 2.5 测试计划(TDD)

| 测试(行为化命名) | 断言 | 红基线形态 |
| --- | --- | --- |
| `forma_ax_unknown_path_dep_is_a_violation` | 临时 manifest(forma-ax + forma-harness)→ 1 条 red-1/2/2b | 红(现为空集) |
| `external_dep_registered_only_for_its_host_is_a_violation_elsewhere` | runtime-ts + syn → 1 条 external-registry | 红(现为空集) |
| `forma_ax_and_cli_real_manifests_pass_full_surface_gate` | 真实两 manifest lint_crate 均空违例 | 现在即绿(跳过),填表后变真绿——防回归锚 |
| `clean_workspace_passes`(既有) | 全 workspace 0 违例 | 保持绿,兜住表格缺漏 |

## 3. 非目标

- 不重构 forma-cli/forma-ax 的实际依赖(削减依赖面属后续 PHASE);
- 不动 petgraph/切片门禁(H03 语义);
- dev-dependencies 与普通依赖同表对拍(同红线,不放宽)。

## 4. 验证口径

1. `cargo test -p forma-harness` 全绿(含 4 个新/旧 gate 测试);
2. `cargo run -q -p forma-cli -- arch-lint` exit 0 且 unlinted 为空(输出不再含 "not in boundary map" 行);
3. mac 五门 + workspace 全量 + podman Linux 双跑全绿;
4. 负向自证:向任一已登记 crate 临时加未登记依赖 → arch-lint exit 2(e2e 冒烟,不落盘)。