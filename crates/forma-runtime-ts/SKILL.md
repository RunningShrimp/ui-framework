# forma-runtime-ts

## When to use
写或调试 Forma-TS 组件脚本宿主桥(QuickJS 嵌入式执行面)时,先读本卡对齐桥接语义。

## Contract
- 宿主函数把 JS 侧组件树操作映射到内核保留树+布局样式+文本载荷;`render()`
  驱动 P0–P7 单帧闭环并回读像素;JS 信号不在本桥(M1 起引擎 `tick_with_inputs` 承担)。
- 节点句柄一律 `f64`(JS number 侧等价);错误统一 `FormaError`,宿主不 panic。
- 有界人工升级:危险宿主调用走 `request_approval`/`confirm_approval`
  (§5.4),未批准前不得执行。
- 依赖登记:serde_json/quickjs-rust 均以 `docs/design/DEPENDENCY-REGISTRY.md` 为准,新增先登记。

## Commands
- 测试:`cargo test -p forma-runtime-ts`
- 桥 API 面:`grep -n 'pub fn' crates/forma-runtime-ts/src/bridge.rs`
