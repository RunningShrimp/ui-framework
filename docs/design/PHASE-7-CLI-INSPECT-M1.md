# PHASE-7 · CLI INSPECT M1(规范 §7.4 `forma inspect`)

## 1. 目标

规范 ai-native §7.4 L257 定义 `forma inspect --compact --diff --max-nodes 80 --root <@eN>`
(<50 ms):CLI 侧一次性导出紧凑语义快照或增量 Diff。M1 落地 `--compact`/`--diff`/
`--max-nodes`;`--root` 下钻留 M2(内核 `render_compact_from` 已支持 `root: Option<NodeId>`,
CLI 侧还缺 `@eN`→`NodeId` 的会话解析面,随 dev 命令一起做)。

## 2. 数据源(与 bench 同构)

无 dev 会话可attach,M1 场景 = CLI 内置确定性示例场景(与 `bench` 的引擎装配同构,
无渲染后端——inspect 只读语义面,不装 CpuBackend):

- 根列 + `Role::List`「示例列表」容器 + `items` 个 `Role::ListItem`「第 N 项」,
  经 `ax.register` 逐个注册;`--max-nodes` 决定 items 数(上限 `MAX_COMPACT_NODES=150`,
  缺省 80)。
- `engine.tick(&ReactiveGraph::new(), root)` 一帧后
  `render_compact_from(&engine.tree, &engine.ax, None, |n| engine.hit_rect(n))`。
- `--diff`:同一 `CompactProjector` 两轮投影;第二轮前
  `ax.update_states(首项, AxStates::CHECKED)`,输出 `projection.diff.render()`。
- 非 diff 输出 `snapshot.render()`;两者都是纯文本,规范时长红线(<50 ms)留 bench 体系。

## 3. 接线

- `crates/forma-cli/src/inspect.rs`:`pub struct InspectConfig { diff: bool, max_nodes: usize }`
  (Default = `{false, 80}`)+ `pub fn run_inspect(&config) -> Result<String, FormaError>`。
- `lib.rs`:`Command::Inspect(InspectConfig)`;解析 `inspect --compact --diff --max-nodes N`;
  `max_nodes` 必须 `1..=150`(超界用法错误,退出码 1)。
- 退出码:恒 `EXIT_OK`(观测类命令,无门禁语义)。

## 4. 测试

- `max_nodes 超界被拒`(151 → usage 错误);
- `compact 输出含列表锚点与计数`(`@eN role=list count=…`);
- `diff 输出标记首项状态变化`(checked);
- 引擎场景在禁用渲染后端下可 tick(保证 <50 ms 量级)。
