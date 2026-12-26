# PHASE-4 · Forma-TS M6:产品面(npm 包 SSOT + TS 直跑)

- 状态:已裁决(2026-12-14)
- 关联:总纲 L85/L213-216(上层语言 TS);core-engine §7.2;ADR-008;
  PHASE-4-FORMA-TS-M1..M5;依赖登记 DEPENDENCY-REGISTRY.md

## 背景

M1-M5 已在 `forma-runtime-ts` 内实现完整 Forma-TS(桥、反应式、声明式、
结构 diff、键控列表差量),但运行时 JS 与类型契约散落在 crate 内部,
TS 开发者没有包、没有类型、没有可跑的 TS 示例 —— 愿景「上层语言必须 TS」
缺少产品面入口。

## 决策

1. **npm 包 SSOT**:`packages/forma-ts/` 是 Forma-TS 运行时唯一真源。
   `crates/forma-runtime-ts/src/bridge.rs` 经 `include_str!` 内嵌
   `packages/forma-ts/src/forma.js`(编译期对拍测试锁定),
   npm 消费者与 Rust 宿主拿到同一份运行时。
2. **类型契约**:`packages/forma-ts/types/forma-ts.d.ts` 描述 `FormaTS.*`
   API 与宿主注入的 `forma` 全局(FormaHost 13 方法);`ts_demo` example
   与 tsc 类型检查共同消费该契约。
3. **TS 直跑管线**:示例 TS 由 `oxc`(parse → typescript transform 剥型 →
   codegen 重渲 JS)在宿主内剥型后按脚本模式交给 QuickJS 求值 —— 「TS 即构建产物」:
   开发者写 TS,引擎直接跑,八端宿主不需要 node 工具链。
   约束:示例只用可擦除 TS(类型标注/接口/泛型),不用 enum/namespace/export
   (enum 是不可擦除语法,需代码生成,超出 M6;export 会改变脚本求值形态)。
4. **dev 依赖边界**:oxc 六件(`oxc_allocator`/`oxc_parser`/`oxc_semantic`/
   `oxc_transformer`/`oxc_codegen`/`oxc_span`,精确锁 0.126.0)以
   dev-dependencies 形式挂在 `forma-runtime-ts`(仅示例与测试消费,
   不进入库公共面);已同步 `arch_gate.rs::allowed_externals` 与
   `DEPENDENCY-REGISTRY.md`。初选 `swc_fast_ts_strip` 因 swc_common 13.x
   要求 serde 根级 `__private` 导出(serde 1.0.220+ 已移除),与本仓
   parley→icu→zerovec 的 serde 地板(^1.0.220)不可共存,见风险段。
5. **示例布局**:`examples/forma-demo-ts/`(src/main.ts + tsconfig.json +
   package.json)是八端 demo 的单一 TS 真源;`crates/forma-runtime-ts/
   examples/ts_demo.rs` 是 headless runner(读 TS → 剥型 → 挂载 → 状态变更 →
   双帧 PNG)。

## 验证级别(诚实口径)

| 层 | 证据 | 状态 |
| --- | --- | --- |
| 运行时行为(M1-M5) | cargo test -p forma-runtime-ts(既有)+ SSOT 对拍测试 | 已验证 |
| TS 剥型管线 | ts_demo example 双帧渲染 + 剥型单测 + 类型擦除断言 | 已验证 |
| 类型契约 | forma-ts.d.ts(tsc --noEmit 随 M7 接入 CI,本机手工核验) | 非门禁 |
| npm 发布形态 | package.json v0.1.0 private(未发布,发布归后续里程碑) | 备案 |
| 窗口/Web 宿主接入 | TsRuntime engine 尚未接 ShellRuntime(M7 议题) | 备案 |

## 风险与遗留

- oxc dev-dep 精确锁 0.126.0(该家族 API 面变动快);升级随 M7 统一评估。
  死路备案(2026-12-14 实测):swc_fast_ts_strip 23.0.2 → swc_common 13.0.4
  `use serde::__private` 在 serde ≥1.0.220 编译失败(E0432),而本仓
  forma-text→parley→icu→zerovec 把 serde 地板钉在 ^1.0.220,降 pin 需动
  生产栈 —— swc 全路线废弃,改用 oxc(零 serde 冲突)。
- ts_demo 的 TS 约束(可擦除子集)写进示例头注释,违反即剥型/求值失败,
  无静默回退。
- npm 发布、tsc CI 门禁、窗口宿主、React/Vue 风格绑定均归 M7+。
