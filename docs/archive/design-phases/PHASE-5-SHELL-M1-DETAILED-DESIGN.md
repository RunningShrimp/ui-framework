# PHASE-5 · 壳层 M1(窗口生命周期与事件泵)实现设计

> 状态:实现级设计(M1) | 真相源:docs/architecture/FORMAUI-ARCHITECTURE-MASTER.md(L85、L213-216)、core-engine-and-ergonomic-api.md(§4.1 帧相位、§2.3 接线)
> 日期:2026-12-10

## 1. 范围

M1 交付**表面抽象 + 无头实现**,不含任何 OS 窗口系统后端:

| 进入 | 不进入 |
| --- | --- |
| `Surface` trait(九方法)与 `WindowId`/`WindowSpec`/`ShellEvent` 契约 | macOS/Win/Linux/Web 真实窗口后端 |
| `HeadlessShell`(脚本化事件注入,零 OS 依赖) | 平台原生菜单/文件选择器(走 kernel `OsShellBridge`) |
| `apply_event` → `FrameEngine`(viewport 更新、退出信号) | 输入法候选窗、全局快捷键 |
| 锁步 demo(窗口事件 → P3 重排 → PNG) | P6 GPU 提交(render 层职责) |

理由:总纲 L85 把壳层定为 L1「OS 壳层桥接与跨平台无障碍层」;kernel 的 `OsShellBridge` 管装饰/合成器/菜单(I-05/08/13/22),窗口生命周期与事件泵不在其内。真实后端需平台 SDK(违反 kernel 零依赖与 CI 无显示环境),故 M1 先以可测抽象 + 无头实现闭环,后端在 M2 以 `Surface` 实现方接入。

## 2. 契约

```text
WindowId(u64)                       // 壳层内唯一,不跨进程
WindowSpec { title,width,height,scale_factor }   // 逻辑尺寸 + 缩放因子
ShellEvent = Opened | Resized{..} | ScaleChanged | FocusChanged
           | RedrawRequested | CloseRequested
trait Surface {
  open(&WindowSpec) -> Result<WindowId, FormaError>
  poll() -> Vec<ShellEvent>          // 排空,顺序=发生顺序
  close(WindowId) -> Result<..>      // 幂等
  set_title / request_redraw / size / scale_factor / is_open
}
apply_event(&mut FrameEngine, &ShellEvent) -> bool   // true=宿主退出事件泵
```

**约束**:

1. 事件只改壳层状态与 `engine.viewport`,不写业务 Signal(P3 后禁写窗口由调度器守卫);尺寸/缩放变更后,宿主在下一 `tick` 前调用即可(P3 重排生效)。
2. `poll` 必须排空(返回后队列为空),重复调用返回空列表。
3. `close` 幂等:重复关闭返回 Ok;关闭后 `is_open=false`、`request_redraw` 报 `InvalidOperation`。
4. 零尺寸窗口在 `open` 拒绝(`InvalidOperation`),避免布局除零。
5. 无外部依赖(仅 kernel/engine/layout),`unsafe` 禁,库代码禁 unwrap/expect。

## 3. HeadlessShell(确定性实现)

- `windows: BTreeMap<u64, HeadlessWindow{title,scale_factor,size,focused,open}>`(BTreeMap 保证迭代稳定)。
- `queue: Vec<ShellEvent>` 由 `push_event` 注入,`poll` 以 `mem::take` 排空;`redraw_requests` 独立累积供 `drain_redraw_requests`。
- `open` 分配递增 id 并推入 `ShellEvent::Opened`(宿主首个事件)。
- CI/测试/podman 无显示环境下完全确定,PNG 字节可复现(见 render 的 `encode_png` 契约)。

## 4. 测试(9 个,行为化命名)

surface.rs(4):`window_spec_size_and_scale_roundtrip`、`resize_event_updates_engine_viewport`、`close_request_asks_host_to_exit`、`redraw_and_focus_events_keep_running`。
headless.rs(5):`open_returns_increasing_ids_and_records_size`、`zero_size_window_is_rejected`、`poll_drains_queued_events_in_order`、`close_is_idempotent_and_blocks_redraw`、`redraw_requests_are_accumulated_and_drained`。

## 5. 锁步 demo

`crates/forma-shell/examples/shell_lockstep_demo.rs`:

1. `HeadlessShell::open` → 收到 `Opened`;
2. 构造同一棵组件树(标题/说明/按钮/滚动列表),注入 `Resized{640,480}`,经 `apply_event` 更新 viewport,`FrameEngine::tick` 重排;
3. 注入 `ScaleChanged{2.0}` 并在宿主侧记录(缩放由宿主绘制栈应用,引擎只消费逻辑尺寸);
4. 通过 `engine.ax.take_tree_update()` 确认 P7 语义增量;
5. `CpuBackend` 渲染 PNG(默认 480×320、放大 640×480 各一张)落盘 `target/shell-demo/`;
6. 注入 `CloseRequested` → `apply_event` 返回 true → 泵退出。

## 6. 门禁

- 四门禁:fmt/clippy(-D warnings)/test(全 workspace)/no_std kernel。
- podman:rust:1.99-trixie 全量测试(含 shell 9 测试)。
- 文档:ADR-006 若需登记新 crate 依赖策略 → 本设计已隐含 kernel OsShellBridge 边界,不再新增 ADR(复用总纲 L85 定位)。
