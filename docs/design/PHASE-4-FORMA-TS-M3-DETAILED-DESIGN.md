# PHASE-4 · Forma-TS M3:声明式组件层(h / mount / defineView)

> 状态:已实现（提交见 git log）。真相源:`docs/architecture/ai-native-harness-and-governance.md`
> §2.3(按需发现/token 预算)、core-engine §7.2(defineView 示例契约)。
> M1/M2 的宿主函数直调(`forma.createNode` 等)保持不变;M3 只在其上加 JS 侧
> 声明式层,**不新增宿主 API**。

## 1. 目标与边界

M1 验证了「JS 写脚本 → 宿主函数建树 → Rust 帧循环渲染」;M3 让组件以
声明式方式书写:

- `FormaTS.h(kind, props, ...children)` 构造 vnode;
- `FormaTS.mount(vnode)` 把纯 vnode 树一次挂到宿主(host handle);
- `FormaTS.defineView({ state, render })` 组合状态与渲染函数:mount 时建树,
  signal 变化经 `effect` 增量 patch。

边界:patch 只覆盖「同形更新 + 子节点增长」;结构化删除/重排留待 M4
(需要宿主 `removeNode`/`insertBefore`)。无模板编译、无 JSX、无路由。

## 2. API 契约

### 2.1 h(kind, props, ...children) -> vnode

`kind ∈ {"view","text","button"}`;`props` 为普通对象,透传宿主既有样式键
(`width/height/padding/gap/direction/align/justify/background/color/role/
text`);`children` 展平一层(允许数组)。vnode 为纯数据 `{ kind, props,
children }`。

### 2.2 mount(vnode) -> host handle

深度优先创建宿主节点:`forma.setAccessible(handle, role, label)`(label 取
props.text|props.label|kind)、样式逐键下发(颜色转 `#rrggbb`)。返回根 handle;
失败返回 -1,`forma.lastError()` 取原因。挂载后调用一次 `forma.finish(root)`。

### 2.3 defineView({ state, render }) -> { state, render, mount }

- `state()` 建响应式状态集(内部 signal);
- `render(vm)` 返回 vnode(`vm = { state }`);
- `mount()` 建树并建立 `effect(() => render(vm))`,effect 捕获 signal 依赖;
- signal 变化 → effect 重跑纯 vnode → `patchNode` 增量更新:
  - 同 type 同子数:更新 props(背景色/尺寸等)+ text;
  - 子节点变多:新增子节点 `appendChild`;
  - 宿主句柄经 `vnode.__h` 挂载(内部约定,不进公共 API)。

## 3. 运行时持久化

`eval` 原实现每次调用新建 `Runtime/Context`,导致 `defineView` 状态跨 eval
丢失。M3 改为**惰性持久上下文**:`TsRuntime.ctx: RefCell<Option<Context>>`,
首次 `eval` 创建并安装 `forma` 全局,后续复用;`render()` 不变。

注意:脚本包在 IIFE 内执行(`const` 为函数作用域);跨 eval 持有对象需显式
`globalThis.app = ...`(文档化约定,测试与 demo 均按此写)。

## 4. 测试(18 个,新增 3)

- `js_defineview_mounts_declarative_tree`:声明式挂载后渲染出非透明像素;
- `js_defineview_state_change_patches_text_in_place`:set(5) 后像素变化;
- `js_defineview_grows_children_on_state_switch`:条件子节点增长后仍渲染。

## 5. 演示

`crates/forma-runtime-ts/examples/declarative_demo.rs`:标题/正文/计数/条件
节点;`count.set(42); done.set(true)` 前后两张 PNG
(`target/declarative-demo/declarative-{before,after}.png`),验证真实文字渲染
与增量 patch。

## 6. 门禁

`cargo fmt --all --check`、`cargo clippy --workspace --all-targets
--all-features -- -D warnings`、`cargo test --workspace`、no_std 线;podman
Linux(`rust:1.99-trixie`)复跑测试。
