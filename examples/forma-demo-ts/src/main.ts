/**
 * FormaUI 官方 TypeScript 示例 —— M6 产品面 demo(八端同一真源)。
 *
 * 本文件由 Rust 宿主(crates/forma-runtime-ts,QuickJS)经 oxc 剥除类型后
 * 以脚本模式直接执行:无 node 构建步骤,TS 即构建产物。
 * 约束:只使用可擦除 TS 语法(类型标注/接口/泛型),不用 enum/namespace/export,
 * 保证宿主剥型后可作为全局脚本求值。
 */

interface DemoState {
  count: number;
  filter: string;
  items: string[];
}

const app = FormaTS.defineView<DemoState>({
  state: () => ({ count: 0, filter: "", items: ["alpha", "beta", "gamma", "delta"] }),
  render: (vm) => {
    const count: number = vm.state.count.get();
    const filter: string = vm.state.filter.get();
    const items: string[] = vm.state.items.get();
    const visible: FormaTS.VNode[] = items
      .filter((item: string): boolean => item.indexOf(filter) >= 0)
      .map((item: string): FormaTS.VNode =>
        FormaTS.h("view", {
          key: item,
          name: item,
          role: "listitem",
          width: 448,
          height: 36,
          background: item.indexOf(filter) === 0 ? 1 : 5,
        }),
      );
    return FormaTS.h(
      "view",
      { name: "demo-root", width: 480, height: 320, padding: 24, gap: 10, background: 0 },
      FormaTS.h("text", { role: "title", text: "FormaUI · TypeScript 直跑", color: 1 }),
      FormaTS.h("text", { role: "body", text: "TS 源经宿主剥型后由引擎渲染(无 node 构建)", color: 2 }),
      FormaTS.h("text", { role: "caption", text: "命中 " + visible.length + " / " + items.length + " · 计数 " + count, color: 3 }),
      FormaTS.h("view", { name: "demo-list", role: "list", direction: "column", gap: 4 }, ...visible),
    );
  },
});

if (app.mount() < 0) {
  throw new Error(forma.lastError());
}

// 宿主 runner(ts_demo)经后续 eval 驱动状态;globalThis 显式承载(类型收紧见 d.ts)。
(globalThis as unknown as { app: unknown }).app = app;
