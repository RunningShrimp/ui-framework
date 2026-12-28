# forma-ts

FormaUI 的 TS 上层(SSOT:`packages/forma-ts`)。本包提供 **Forma-TS 反应式核心、
`Modifier` 链式 API、生成的 `FUIC` v2 / `FUEV` v2 线协议常量、手维护编解码器以及宿主
API 类型契约**。Rust 宿主 `forma-runtime-ts` 通过 `include_str!` 直接内嵌
`src/generated_ir.js`、`src/ir_codec.js` 与 `src/forma.js`,npm 消费者与内嵌宿主拿到的是
同一份运行时。

## 内容

- `src/generated_ir.js` / `types/generated_ir.d.ts` — 由 `forma codegen-ir` 自动生成
  (禁止手改;`forma codegen-ir --check` 强校验)。仅导出冻结协议常量与枚举鉴别表。
- `src/ir_codec.js` / `types/ir_codec.d.ts` — 手维护的 `FUIC` v2 / `FUEV` v2 二进制
  编解码器。消费 `globalThis.FormaIR` 常量(CJS 下自动回退 `require("./generated_ir.js")`),
  将 `FuicBatch` 与 `decodeEvents` 挂载到 `globalThis.FormaIR` 并导出(`"forma-ts/ir"`)。
- `src/forma.js` — 运行时(IIFE,挂到 `globalThis.FormaTS`):
  - 内核驱动响应式:`signal` / `memo` / `computed` / `effect` / `createRoot` /
    `snapshotSignals` / `restoreSignals`
  - 声明式视图与 `Modifier`:`h` / `column` / `row` / `stack` / `scroll` / `text` /
    `title` / `caption` / `button` / `input` / `checkbox` / `radio` / `Modifier` /
    `mount` / `defineView` / `app`
  - `SPEC-V2-04` 瘦身镜像:`formSchema` / `field` / `useForm` / `AutoForm` / `gesture` /
    `transition` / `customPaint`
  - 交互与治理:`dispatchEvents`(别名 `dispatchActions`)/ `agentAction`
- `types/forma-ts.d.ts` — TS 类型契约,从 `./ir_codec` 导入/再导出全部枚举与
  `ModifierOp`/`UiEvent` 类型(零手写重复枚举)。

## 加载顺序与环境

### CommonJS / Node

`require("forma-ts")` 或 `require("./src/forma.js")` 在 `globalThis.FormaIR` 或
`globalThis.FormaIR.FuicBatch` 未预加载时会自动依次加载 `./generated_ir.js` 与
`./ir_codec.js`。

### ESM

`src/index.mjs` 固定按顺序导入:`./generated_ir.js` → `./ir_codec.js` → `./forma.js`。

### 浏览器 `<script>` 与 `wasm32` 原生模式

浏览器脚本标签加载**必须**保持顺序(先 `generated_ir.js`,再 `ir_codec.js`,最后 `forma.js`):

```html
<script src="generated_ir.js"></script>
<script src="ir_codec.js"></script>
<script src="forma.js"></script>
```

在 `wasm32` 原生模式下,由 `forma-platform` 的 WASM 宿主实现 `globalThis.forma`
(`submitBatch` / `drainEvents` / `lastError` / `tick` / 审批与 `__rx*` 桥),
所有 `FUIC` v2 命令与 `FUEV` v2 事件均走同一条二进制通道。

### QuickJS 内嵌宿主

`crates/forma-runtime-ts` 在求值 `src/forma.js` 之前先依次注入 `src/generated_ir.js` 与
`src/ir_codec.js` 以预加载完整的 `globalThis.FormaIR`。

## 校验与运行

```bash
# 校验 generated_ir.js / generated_ir.d.ts 与 Rust 源头一致
cargo run -q -p forma-cli -- codegen-ir --check

# QuickJS 宿主示例
cargo run -p forma-runtime-ts --example ts_demo
```
