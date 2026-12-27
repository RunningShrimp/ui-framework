# forma-window-demo(M7)

FormaUI TypeScript 窗口宿主示例:同一 `src/main.ts` 由
`cargo run -p forma-runtime-ts --example window_demo`(macOS NSWindow)加载,
宿主内 oxc 剥型后 QuickJS 直跑;按钮点击经 `FUEV` v2 `onTrigger` / `forma.dispatchEvents()` 桥回 TS 状态机。
无 node 构建步骤;`tsconfig.json` 仅用于 `tsc --noEmit` 类型检查(非 CI 门禁)。
SSOT 契约:`packages/forma-ts/src/forma.js`(M6 锁定)。
