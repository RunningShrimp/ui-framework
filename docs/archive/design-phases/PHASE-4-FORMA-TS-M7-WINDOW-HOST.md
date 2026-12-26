# PHASE-4 · Forma-TS M7:真实窗口宿主(macOS 先行)

- 状态:已实现(2026-12-14;§6 实测)
- 依据:`docs/architecture/` core-engine §5/§7.2;ADR-001(代际句柄);ADR-008(平台 FFI 破例);
  PHASE-4-FORMA-TS-M6-PRODUCT-SURFACE.md(产品面 SSOT 与 oxc 剥型管线)。
- 上游事实来源:bridge.rs / forma-shell / forma-shell-native-macos 现源逐行核实,锚点见正文。

## 1. 目标与非目标

目标:把 M6 的 TypeScript demo(宿主内剥型、QuickJS 求值)接入**真实原生窗口**——
macOS NSWindow 先行。TS 侧声明 UI;Rust 窗口宿主把原生事件翻译成 `EngineInput` 驱动引擎;
引擎内的用户交互(指针命中/键盘激活)以 `Click` 事件回到 QuickJS,驱动 TS 状态机。

非目标:Windows/Linux/鸿蒙窗口宿主(壳层就绪后同构接入,归后续里程碑);
文本输入法组合的窗口级接线(M8.6 路径,壳层已有 Composition* 事件,本轮不做);GPU 呈现。

## 2. 决策

### D1:不搬 engine——组合而非融合

`TsRuntime` 的 `BridgeState { engine: FrameEngine, graph: ReactiveGraph, .. }` 持有于
`Rc<RefCell<BridgeState>>`(bridge.rs:892,复核更正:33cc846 自身 +215 行使原锚 :836-838 漂移),JS 宿主闭包全靠这块共享状态。
`ShellRuntime::attach(id, engine, node)` 按值搬移 engine,会撕裂借用模型,不可行。

因此窗口宿主**直接组合两个既有抽象**,不引入新的运行时:

```text
MacSurface (impl Surface + PresentTarget)
TsRuntime  (impl 引擎驱动 + QuickJS)
每帧: surface.poll() → apply_event / input_event → ts.tick_with_inputs
      → eval("__formaFlush()") → ts.render() → surface.present(&frame)
```

尺寸契约:`MacSurface::open` 保存 `WindowSpec` 的逻辑尺寸,`PresentTarget::size()`
返回 `(w.width as u16, w.height as u16)`(surface.rs:856-860)——**present 不做缩放**,
宿主以 480x320 帧直配窗口,无 retina 适配复杂度(与 examples/window.rs 同一口径)。

### D2:用户事件回 QuickJS 的通道 = `forma.pollActions()`

引擎在两处派发 `EventType::Click`:指针命中(engine.rs:2667 附近)与聚焦键活
(Enter/Space,engine.rs:2078/:2098)。M2 已有 `EventBus::add_listener`
(kernel events.rs:276):`add_listener(node, event_type, phase, Fn(&mut UiEvent))`。

接线:

1. `BridgeState` 增加 `fired: Rc<RefCell<Vec<NodeId>>>`;`create_node` 对全部交互 kind
   (button/input/checkbox/radio)在创建出口统一注册 `Click/Bubble` 监听器,回调把目标
   `NodeId` 推进 `fired`。注册失败走既有 `fail_err`(返回 -1)。
2. 新宿主函数 `pollActions()`(M7):排干 `fired`,去重保序,反查句柄表与 a11y 名,
   返回 JSON 数组 `[{"node":<handle>,"kind":"click","name":"<AccessibleName>"}]`。
   `node` 取反查到的最小句柄(BTreeMap 升序首个,确定性);`name` 经 `engine.ax.name`
   (accesskit.rs:508)查询,查询失败记空串。
3. TS 侧契约(`examples/forma-window-demo/src/main.ts`):定义 `__formaFlush()`,每帧
   `forma.pollActions()` → 按名分派状态变更;窗口宿主每帧 `eval("__formaFlush && __formaFlush()")`。
   空 `fired` 时 pollActions 返回 `[]`,flush 为无操作,不产生额外渲染脏区以外的成本。

证据口径:headless 单测覆盖「监听器 → fired → pollActions → 状态变更 → 第二帧像素差」
全链;窗口运行级证据由 `FORMA_E2E=1` 的 window_demo 产出(合成 Tab+Enter → 截帧哈希 +
动作 JSON 打印),**仅 macOS 本机有效,不主张其他平台**。

## 3. 文件交付物

| 文件 | 内容 |
| --- | --- |
| `crates/forma-runtime-ts/src/bridge.rs` | `fired` + 交互 kind 监听器 + `poll_actions()` + install 注册 `pollActions` |
| `crates/forma-runtime-ts/examples/window_demo.rs` | 窗口宿主 runner(macOS 真窗口;非 mac 编译为显式 unavailable) |
| `examples/forma-window-demo/` | `src/main.ts` + `tsconfig.json` + `package.json` + `README.md`(M6 布局范式) |
| `packages/forma-ts/src/forma.js` | `h()` 对带 `label` 的 button 合成可见文本子节点(SSOT;字节对拍测试自动同步) |
| `packages/forma-ts/types/forma-ts.d.ts` | `FormaHost` 增 `pollActions(): PollAction[]` |
| `crates/forma-shell-native-macos/src/lib.rs` | 增 re-export `objc2::MainThreadMarker`(窗口宿主取用,不新增依赖面) |
| `crates/forma-runtime-ts/Cargo.toml` | dev-deps:forma-shell / forma-shell-native / forma-shell-native-macos(path) |
| `crates/forma-harness/src/arch_gate.rs` | `allowed_path_deps` runtime-ts 行补三个 shell crate(M7 注释) |

path dev-dependencies 不登记外部依赖表(`DEPENDENCY-REGISTRY.md` 只管外部 crate;
`allowed_externals` 不变,`allowed_path_deps` 是壳层依赖的静态对拍面)。

## 4. 验证级别(不伪造)

| 级别 | 内容 | 状态 |
| --- | --- | --- |
| 单元/集成(headless) | bridge 监听器注册、pollActions JSON、defineView 全链(事件→flush→状态→双帧像素差) | 门禁内 cargo test |
| 窗口运行级 | NSWindow 打开 + 首帧呈现 + 合成 Tab/Enter → 动作回流 → 第二帧差异 + 截图哈希 | 本机 macOS 实测(FORMA_E2E=1) |
| tsc 类型检查 | main.ts + d.ts 契约 | 非 CI 门禁(M6 口径) |
| 其他平台窗口 | — | 不主张,归后续里程碑 |

## 5. 风险与边界

- 监听器上限:`EventBus` 有容量护栏,溢出 `add_listener` 返 `Err` → create_node 返 -1,
  JS 侧抛错(与既有 `MAX_EVENT_LISTENERS` 行为一致)。
- `eval` 每帧一次 flush:字符串常量、无分配型调用;rquickjs 脚本求值开销可忽略(帧间隔 8ms)。
- 窗口宿主不触碰 `ShellRuntime`/`MacShellBridge`,不含新 unsafe;全部走 MacSurface 公共 API。
- TCC:窗口宿主与 examples/window.rs 同权限面,无辅助功能授权诉求。

## 6. 实测(2026-12-14,本机 macOS)

实现中修正的两处契约(与 §2 的偏差已回写本节):

1. `pollActions()` 的宿主函数返回 JSON **字符串**(rquickjs 无 serde 反序列化特性);
   install 侧注册原始通道 `__pollActionsRaw` 并注入 shim
   `forma.pollActions = function () { return JSON.parse(forma.__pollActionsRaw()); }`,
   保住 `.d.ts` 的 `pollActions(): PollAction[]` 数组契约。
2. 按钮标签可见化:`forma.js` 原本只把 `label` 写进无障碍名,按钮渲染成纯色块;
   `h()` 层对 `label != null` 且无显式子节点的 button 合成文本子节点
   (`color = props.color ?? 6`(on_accent),与 DSL Button 白字同规则),创建与 patch 两侧
   同形,不破坏 M4/M5 差量契约(SSOT 字节对拍测试自动同步)。

绿态证据(全部本机实测):

- `cargo test -p forma-runtime-ts`:43 passed / 0 failed(含 4 个 M7 新测试:
  键盘激活动作回流、指针点击动作回流、remove_node 注销监听器、
  defineView flush 循环双帧像素差)。
- `FORMA_E2E=1 cargo run -p forma-runtime-ts --example window_demo`(真实 NSWindow):
  `e2e_actions=[{"kind":"click","name":"点我 +1","node":4}]`、
  `e2e_frame_differs=true`、`e2e_flush=PASS`,EXIT=0;帧哈希
  before `5b2e4a69…030f00` / after `cb4a6cb3…88ebb3`(sha256 截断)。
- `FORMA_SNAPSHOT=1`:首帧 `target/ts-window-frame.png`
  sha256 `8f6c9dfa4feadd3ab7e57880f1ba6a698b47571e567f19949e8c478fe9828acd`,
  目检:标题/副题/蓝底白字按钮「点我 +1」/`count = 0` 全部可辨。
- `npx -y -p typescript@5.9.3 tsc --noEmit -p examples/forma-window-demo/tsconfig.json`:EXIT=0。
- `cargo fmt --all --check` EXIT=0;`cargo clippy -p forma-runtime-ts -p forma-shell-native-macos --all-targets -- -D warnings` EXIT=0。
- 全量门禁 `scripts/gate.sh`:/tmp/m7_gates.log 1974 行
  sha256 `8c67af1b597daa37464deed3d80f18b1a7a5d4578cc487aff79031a8a82b92e2`,
  :1973 `RESULT: PASS` / :1974 `GATES_EXIT=0`,12 步全 PASS
  (fmt:2/clippy:105/test workspace:1874/arch-lint:1877/g3:1944/g2:1953/
  snapshot a11y:1957/agents:1959/check:1966/metrics:1968/injection:1970/drill:1972)。
- 独立复核(m7-reviewer 子代理,2026-12-14):**verdict = pass**,8 项取证全过
  (详设对拍/bridge 四机制/forma.js 同形/运行级复跑含截屏哈希字节级一致/
  门禁哈希复算/约束审查/提交一致性),复核证据 /tmp/m7_review.log
  sha256 `f9d024f5a5cef5a7e028e76b6c7e356f5b4d93ef5a750991d6540ac203fd2e50`;
  4 条非阻断 low:D1 锚点漂移(已按复核更正)、按钮 label 跨 patch 时
  无障碍名不随可见文本更新(M3/M4 既有语义,备案)、metrics churn_lt_012
  信息性报告(既有,与本里程碑无关)、Cargo.lock 未列交付物表(dev-deps 隐含)。