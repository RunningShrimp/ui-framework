/**
 * FormaUI 官方 TypeScript 示例 —— M7 窗口宿主 demo(八端同一真源)。
 *
 * 由 Rust 窗口宿主(crates/forma-runtime-ts/examples/window_demo.rs,QuickJS)
 * 经 oxc 剥除类型后以脚本模式执行;约束同 M6:只用可擦除 TS,不用
 * enum/namespace/export。用户交互经 `forma.pollActions()` 从引擎桥回本脚本。
 */

interface DemoState {
  count: number;
}

const app = FormaTS.defineView<DemoState>({
  state: () => ({ count: 0 }),
  render: (vm) => {
    const count: number = vm.state.count.get();
    return FormaTS.h(
      "view",
      { name: "win-root", width: 480, height: 320, padding: 24, gap: 10, background: 0 },
      FormaTS.h("text", { role: "title", text: "FormaUI · TS 窗口宿主", color: 3 }),
      FormaTS.h("text", { role: "caption", text: "按钮点击经引擎桥回 QuickJS(M7)", color: 4 }),
      FormaTS.h("button", {
        key: "inc",
        label: "点我 +1",
        width: 160,
        height: 48,
        background: 5,
      }),
      FormaTS.h("text", { key: "count-text", role: "body", text: "count = " + count, color: 3 }),
    );
  },
});

if (app.mount() < 0) {
  throw new Error(forma.lastError());
}

// 窗口宿主每帧调用:排干桥回的用户动作并驱动状态变更。
// 按钮的 AccessibleName 来自 label(forma.js:150-157 契约)。
(globalThis as unknown as { __formaFlush: () => void }).__formaFlush = function __formaFlush(): void {
  const actions: FormaTS.PollAction[] = forma.pollActions();
  for (const action of actions) {
    if (action.name === "点我 +1") {
      app.state.count.set(app.state.count.get() + 1);
    }
  }
};

(globalThis as unknown as { app: unknown }).app = app;
