# FormaUI Phase 0 / 内核 M2 详细设计(Agent 贴身层)

> 状态:as-built(实现与文档同步,2026-12-09)· 上游依据:`core-engine-and-ergonomic-api.md`
> §4.1(P2/P7 行)、§5.2(HITL)、§6.3(Agent 硬边界)、§6.3.1(L516 强制紧凑)、§7.3(L760 示例形制)
> 范围:`forma-kernel` 里程碑 M2 = 事件总线实装 + 无障碍语义树 + HITL 台账 + @eN 紧凑渲染。
> 上游文档:M1 详设见 `PHASE-0-KERNEL-M1-DETAILED-DESIGN.md`。

## 1. 里程碑定位与出口判据

| 项 | 内容 | 出口判据(已达成) |
| --- | --- | --- |
| events 总线实装 | 三段派发、焦点无关的目标链遍历 | `cargo test -p forma-kernel events` 绿 |
| accesskit | P2 交互校验 + P7 增量 TreeUpdate | 短名交互节点被拒;TreeUpdate 按 NodeId 增量 |
| hitl | 人类独占签发 + 一次性核销 + 队列熔断 | AI 无法签发;重复核销失败;超 64 拒入队 |
| compact | 强制紧凑 + 双熔断 + 增量 Diff | 9 测试;超 150 节点/2500 token 截断附钻取提示 |

提交链:`2680f08`(accesskit)→ `21dbc18`(hitl)→ `31b1d85`(compact)。
门禁现状:102 测试 macOS + podman Linux 双平台全绿;no_std 线绿;kernel LOC 6183/15000。

## 2. `events.rs` — 事件总线(M2 实装)

- `EventPhase { Capture, Target, Bubble }`;`Event { event_type: EventType, target: NodeId, phase: EventPhase }`。
- `EventType` 开放枚举(Press/Change/Focus/Blur/…,M2 内核只作值传递,语义解释归前端层)。
- `EventListener` = 闭包 `Fn(&Event) -> bool`(返回 true 表示已消费,停止传播)。
- `EventBus`:`register(node, phase, listener) -> ListenerId`、`unregister(id)`、`dispatch(event)`。
- 派发顺序:Capture 沿目标祖先链 `[root..父]` 正序下行 → Target → Bubble 反序上行;任一 listener 返回 true 即停。节点删除时自动摘除其 listener(`remove_subtree` 钩子)。
- 写守卫联动:`[P3, P7]` 守卫期内派发携带业务写入的 listener 由上层负责(M2 内核不内置拦截,设计注:Phase 1 前端接入时经 `GuardViolation` 收口)。

## 3. `accesskit.rs` — 无障碍语义树镜像

- `Role`:17 变体闭集(button/checkbox/radio/switch/textbox/slider/tab/tab_panel/list/list_item/heading/text/image/link/dialog/progressbar/unknown);`is_interactive()` 覆盖 8 个交互角色(button/checkbox/radio/switch/textbox/slider/tab/link)。
- `AxStates`:u16 手写位掩码(Disabled/Focused/Checked/Expanded/Selected/Required/ReadOnly/MultiSelectable),union/minus/intersects/bits 操作;复制语义 `Copy`。
- `AxEntry { role, name: CompactString 风格 String, states }`:`Clone`(镜像按值投影)。
- `AccessibilityTree`:`entries: BTreeMap<NodeId, AxEntry>`(NodeId 全序 = 快照输出稳定序,确定性红线);`register(node, role, name, states)` 重复登记整条覆盖;`remove_node` 级联由树删除钩子调用。
- **P2 校验**:`validate_interactive(node)` —— `is_interactive(role) && name.is_empty()` → `Err(MissingAccessibleName)`(规范 L267:新交互节点必须携带 Role + 非空 AccessibleName)。
- **P7 增量**:`take_tree_update() -> TreeUpdate`(内部 dirty 集按 NodeId 记账,取走即清空;`Create/Delete/Props` 三类变更)。`entries()` 为 owned 迭代器(红线 4:公共 API 禁借用迭代器)。

## 4. `hitl.rs` — HITL 审批核销台账

- 依据 §5.2/§6.3:Destructive 与不可逆操作必须"人类独占签发、一次性核销"。
- `HitlApprovalProof { approval_id: u64, tool: String, issued_by: HitlIssuer }`;`HitlIssuer::Human`(唯一签发者,AI 无签发 API——类型层面收口)。
- `HitlLedger`:`issue_human(tool) -> HitlApprovalProof`(人类侧调用);`redeem(proof)` 校验 tool 匹配 + 未用过 → 标记 consumed,重复核销 → `Err(HitlProofAlreadyUsed)`;未知 id → `Err(HitlProofInvalid)`。
- 队列熔断:待核销审批 > `MAX_PENDING_APPROVALS = 64` → `Err(ApprovalQueueFull)`(error.rs 新变体)。
- 与 `extension.rs` 的 `RiskTier::Destructive` 契约联动:Phase 1 注册表落地时,provider 调用 Destructive 工具前必须持有效 proof。

## 5. `compact.rs` — @eN 紧凑快照渲染器(§6.3.1)

- `render_compact(tree, root) -> CompactSnapshot`:
  - **投影过滤**:仅交互节点(`is_interactive`)+ Heading 锚点进入快照(强制紧凑,非"可选压缩");**AX-M12 起扩到语义容器**(`List`/`ListItem`/`Navigation`/`TabPanel`/`Dialog`),矩形仍只属于交互角色,见 `PHASE-3-AX-M12-SEMANTIC-CONTAINER-ANCHORS.md`;**AX-M13 起列表容器另带 `count` 与选中项引用**,见 `PHASE-3-AX-M13-CONTAINER-STRUCTURE.md`;
  - **@eN 短引用**:按 NodeId 全序连续编号 `@e1..@eN`,行形制 `"@e1": { role: heading, name: "工作区项目" }`(§7.3 L760 逐字对齐;交互角色追加 `focusable: true`);
  - **双熔断**:`MAX_COMPACT_NODES = 150`、`MAX_COMPACT_TOKENS = 2500`(估算:每 4 字符折 1 token);超限截断并在尾部附 `drill_hint`:"已截断…请按 NodeId(index=…,generation=…)定向钻取"。
- `render_diff(before, after) -> CompactDiff`:按 NodeId 键三分量 added/removed/changed;文本渲染 `+`(增)/`-`(删)/`~`(改)前缀,行体与快照共用 `format_entry_body`(无缩进无项目符)。
- `CompactProjector`:维护上一快照,`snapshot()` 返回 `Projection { snapshot, diff: Option }`——首轮 diff 为 None,后续轮次默认增量 Diff(Agent 消费的常规路径)。
- `escape_name`:引号/反斜杠转义,名称注入不破坏行形制。

## 6. 与规范的映射自查表

| 设计点 | 规范出处 |
| --- | --- |
| P2 校验交互节点短名 | core §4.1 P2 行(L267) |
| P7 增量 TreeUpdate/@eN SSOT | core §4.1 P7 行(L272)+ §4.3(L292) |
| 强制紧凑/短引用/预算熔断/钻取提示/增量 Diff | core §6.3.1(L516) |
| 快照行形制(含 focusable) | core §7.3 示例(L760-773) |
| CLI 面 `forma inspect --compact --diff --max-nodes` | core L801(Phase 1 CLI 落点) |
| HITL 人类独占签发/一次性核销/风险三档 | core §5.2 + §6.3 硬边界三 |
| Token 预算熔断 + ContentTrust::Untrusted 隔离 | core §6.3 硬边界一/二(隔离归 Phase 1 forma-ax) |
| `MAX_SELF_HEAL_RETRIES = 3` 五步闭环 | core §6.3 硬边界四/五(Phase 1 形态闭环) |

## 7. 验证门禁(同 M1,双平台)

macOS 本地 + `podman run --rm -v "$PWD:/work" -w /work docker.io/library/rust:1.99-trixie`(容器内补 rustfmt/clippy 组件)各跑一轮;提交前四门禁全绿。

## 8. M2 未做与 Phase 1 接线点

- 消费侧 `forma-ax`(L1 内嵌 MCP Server)尚不存在:render_compact/render_diff/take_tree_update/redeem 的实际接线属 Phase 1;
- hit_rect 等布局派生字段投影:依赖 forma-layout(M2 后半)→ 已由 AX-M11 落地:内核只提供 `render_compact_with(tree, rect_of)`(矩形由上层以闭包注入,内核仍不知布局),引擎在帧末注入取整布局,见 `PHASE-3-AX-M11-HIT-RECT-PROJECTION.md`;
- 锚点规则扩到语义容器(`List`/`ListItem`/`Navigation`/`TabPanel`/`Dialog`,矩形策略不变)→ 已由 AX-M12 落地,见 `PHASE-3-AX-M12-SEMANTIC-CONTAINER-ANCHORS.md`;
- 容器结构发布(`count`、`selected: "@eN"` 引用、`root` 下钻;结构取自内核节点树 `NodeArena`,语义树仍平铺不加 parent 字段)→ 已由 AX-M13 落地,见 `PHASE-3-AX-M13-CONTAINER-STRUCTURE.md`;
- 事件守卫拦截、焦点栈语义:前端接入时收口;
- checkpoint 回放 / TransactionLog:M2+ 独立里程碑。
