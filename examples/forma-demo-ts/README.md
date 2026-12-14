# forma-demo-ts

FormaUI 官方 TypeScript 示例(M6 产品面)。`src/main.ts` 是八端 demo 的单一真源:

- 由 Rust 宿主 `crates/forma-runtime-ts` 经 oxc(parse → typescript transform →
  codegen)剥除类型后在
  QuickJS 里直接执行 —— **无 node 构建步骤**:

  ```bash
  cargo run -p forma-runtime-ts --example ts_demo
  ```

- `tsconfig.json` 供 `tsc --noEmit` 类型检查使用;类型契约来自
  `packages/forma-ts/types/forma-ts.d.ts`。
- 约束:只用可擦除 TS 语法(类型标注/接口/泛型),不用 enum/namespace,
  保证宿主剥型即可执行。
