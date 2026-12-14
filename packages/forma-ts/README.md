# forma-ts

FormaUI 的 TS 上层(愿景:上层语言必须 TS)。本包是 **Forma-TS 反应式核心与
宿主 API 契约的唯一真源(SSOT)**:Rust 宿主 `forma-runtime-ts` 通过
`include_str!` 直接内嵌 `src/forma.js`,npm 消费者与内嵌宿主拿到的是同一份运行时。

## 内容

- `src/forma.js` — 运行时(IIFE,挂到 `globalThis`):`signal` / `computed` /
  `effect` / `agentAction`(HITL 台账对接)+ 声明式层 `h` / `mount` /
  `defineView`(M3 声明式、M4 结构 diff、M5 键控列表差量)。
- `types/forma-ts.d.ts` — TS 类型契约:`FormaTS.*` API 与宿主注入的 `forma` 全局。

## 宿主契约

运行时不是独立 app:必须由实现了 `forma.*` 宿主函数表的引擎宿主驱动
(参考实现 `crates/forma-runtime-ts`,类型见 `types/forma-ts.d.ts` 的 `FormaHost`)。
TS 组件脚本在宿主的 QuickJS 里求值后,所有变更经 `forma.updateNode` /
`forma.tick` 落到内核保留树与帧循环。

## 运行示例

```bash
cargo run -p forma-runtime-ts --example ts_demo
# TS 示例应用见 examples/forma-demo-ts/src/main.ts(经 rquickjs transpiler 直跑)
```
