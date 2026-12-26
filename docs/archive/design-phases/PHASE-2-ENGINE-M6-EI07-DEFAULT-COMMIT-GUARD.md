# PHASE-2 · ENGINE-M6 · EI-07 内核级默认提交拦截

规范锚点:`platform-design-languages-and-adaptive-architecture.md` §5.1 EI-07(破坏性动作禁止绑定默认 Enter 提交;Undo ≥5s 或二次确认);`core-engine-and-ergonomic-api.md` §5.2(`ActionTrigger(intent)` 语义原语)。

## 1. 契约

- 节点可声明**动作意图**(`ActionIntent::Primary | Secondary | Destructive`)。
- `Destructive` 节点:**默认 Enter/Space 激活被内核 P0 拦截**——不派发 Click、计入 `TickReport.blocked_actions`。
- 显式指针点击不受拦截(宿主据此进入确认/撤销流程;L6 治理门对 Agent 破坏性工具另有 HITL)。
- 拦截计数每帧重置,随 `TickReport` 上报(便于宿主/遥测发现误用)。

## 2. 实现

| 位置 | 改动 |
| --- | --- |
| `forma-kernel/src/events.rs` | 新增 `ActionIntent` 枚举 + `is_destructive()`;`lib.rs` 导出 |
| `forma-engine/src/engine.rs` | `FrameEngine.action_intents: BTreeMap<NodeId, ActionIntent>`;`blocked_actions: u32`;P0 `apply_key_action` 的 Enter/Space 分支前置拦截;`TickReport.blocked_actions`;tick 开头清零 |

- 拦截顺序:多行文本 Enter 换行 → **破坏性拦截** → 正常 Click 派发;文本编辑中的 Space 作为输入字符优先。
- 意图仅在节点自身生效,不沿祖先继承(EI-07 的绑定对象是按钮/动作节点本身)。
- `action_intents` 只存非默认项(`Primary` ≡ 无条目),与「未声明」语义一致。

### 2.1 双前端同构面

两个前端以**同一份意图表**驱动内核拦截,不各自实现拦截逻辑。

| 前端 | 声明方式 | 写入引擎的入口 |
| --- | --- | --- |
| Forma-Rust DSL | `Button::new("删除").destructive()`;任意容器 `Element::intent(ActionIntent)` / `.destructive()` | `mount.rs::apply_element_style`——挂载与键控差量复用同一入口:非 Primary 写入,Primary 移除,`update()` 翻转不漂移 |
| Forma-TS | `h("button", { intent: "destructive" })`(`primary`/`secondary`/`destructive`;未知值 → `-1` + `lastError`) | `bridge.rs::create_node`(建节点前校验,非法值不留孤儿节点)、`update_node`(给了 `intent` 才同步)、`remove_node`(随子树清理条目);`forma.js::updatePropsJson` 在声明式更新时显式补 `intent: "primary"`,撤掉属性即清除 |

## 3. 测试(`crates/forma-engine/src/engine.rs`)

1. `destructive_intent_blocks_default_enter_and_counts` — Enter 与 Space 均被拦,计数各 1;
2. `primary_intent_keeps_default_enter_activation` — Primary 正常激活、计数 0;
3. `pointer_click_on_destructive_intent_still_reaches_listener` — 指针点击仍到达 Target 监听器、计数 0。

引擎 68 测试全绿。

前端同构回归:

- `forma-rust-dsl/src/mount.rs`:`destructive_button_registers_intent_on_mount`(意图不沿子树扩散)、`update_syncs_intent_when_button_flips`(普通 → 破坏性 → 普通的往返同步);
- `forma-runtime-ts/src/lib.rs`:`js_destructive_prop_registers_intent_and_update_clears_it`(声明式更新撤掉属性后意图表清空)、`js_destructive_button_blocks_default_enter_but_not_pointer`(JS 声明的破坏性按钮经同一内核路径被拦,指针放行)。

门禁:workspace 512 测试 macOS + podman Linux(`rust:1.99-trixie`)双绿,fmt/clippy 0,no_std 绿。

## 4. 边界

- M6 只做**默认键盘提交**的内核级拦截;确认对话框、Undo 横幅与 Agent 侧 HITL 属 L6 宿主职责(治理门已具备)。
- 未实现:焦点在子节点时向祖先破坏性意图的冒泡查询(当前按节点自身声明);如需要,后续以 `action_intents` 祖先遍历扩展。
