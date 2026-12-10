# PHASE-7 · CLI ARCH-LINT M1(H-M8)

规范锚点:ai-native §2.4(退出码 2 = `ARCH_OR_LINT_VIOLATION`)、AGENTS.md 架构红线 1/2/2b。

## 1. 目标

`forma arch-lint`——扫描 workspace `crates/*/Cargo.toml`,按红线表校验依赖闭包,违例逐行输出并退出码 2(AGENTS.md 红线即规范,本命令是机器可执行面)。

## 2. 红线表(允许的依赖白名单)

| crate(前缀匹配) | 允许的 path 依赖 | 允许的外部依赖 |
| --- | --- | --- |
| `forma-kernel` | — | —(红线 1:零依赖) |
| `forma-layout` / `forma-text` / `forma-design` / `forma-render` | `forma-kernel` | `taffy` / `parley` / `vello_cpu`+`png` 分别登记(AGENTS.md 外部依赖登记表) |
| `forma-engine` | `forma-kernel` `forma-layout` `forma-text` | —(ADR-005) |
| 其余(L6 与前端) | 全部 | 按 AGENTS.md 登记表(机器校验只查红线三层,L6 白名单留 M2) |

- 外部依赖白名单校验仅对红线 1/2 三层 crate 生效;未知外部依赖 = 违例。
- 解析:逐行扫描 `[dependencies]` 段;`name = { path = "…" }` 或 `name = { workspace = true }` 与裸 `name = "ver"` 都识别;`[dev-dependencies]`/`[target).'…` 段跳过;`[features]` 依赖如 `taffy?/std` 忽略。

## 3. 输出与退出码

- 无违例:`arch-lint: clean (N crates checked)` 退出 0。
- 有违例:每条 `- <crate>: <kind> <dep>(<rule>)` + `arch-lint: N violations`,退出 2(`EXIT_ARCH`)。

## 4. 测试

- 干净 workspace 通过;手工构造违例 Cargo.toml(临时目录)被检出;kernel 加一个外部依赖即违例;engine 依赖 render 即违例。
- 门禁照旧四件套 + podman。
