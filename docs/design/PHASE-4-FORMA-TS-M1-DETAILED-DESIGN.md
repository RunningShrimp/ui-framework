# Phase 4 · Forma-TS 宿主 M1 详细设计(桥接层)

> 状态:实现级设计(M1 最小闭环)。上游规范:总纲 §3/§7.2、core-engine §2.3/§3.3/§7.2、ADR-001/ADR-004(QuickJS-NG 零 JIT 合规)。
> 命名说明:总纲 L220 早期写作 `forma-ts-host`;core-engine §2.3 物理边界表定名 **`forma-runtime-ts`**。本设计采用后者(与 crate 依赖图一致),总纲行留待后续 ADR 统一(doc drift 已登记)。

## 1. 目标与范围

**M1 目标**:建立"TypeScript 声明式建树 → Rust 引擎 → CPU 光栅化 → PNG"的最小闭环,验证宿主桥接契约(句柄传递/属性解码/错误映射),为完整 `@formaui/core` 语义原语(Q2 起)铺路。

- In:M1 宿主 crate、rquickjs 嵌入、五个宿主函数、JS 侧最小 `forma` 命名空间、NodeKind 三型(View/Text/Button)、props JSON 解码、单帧渲染 PNG。
- Out:完整 24 原语与 DLP 皮肤、Signals 双向绑定、热重载、Wasm 轨道、`.qbc` 预编译、AccessKit 平台同步。

## 2. Crate 与依赖

```
crates/forma-runtime-ts/        # [Bridge] L4 宿主运行时
├── Cargo.toml                  # rquickjs(bundled) + serde_json + 引擎/渲染/语义层
└── src/
    ├── lib.rs                  # TsRuntime:脚本求值 + 建树 + 渲染入口
    └── bridge.rs               # JS ↔ Rust 句柄表与错误映射
```

依赖收口:该 crate 仅依赖 `forma-kernel`(错误/句柄)、`forma-layout`(样式类型)、`forma-text`(文本样式)、`forma-engine`(帧循环)、`forma-render`(CPU 光栅 + PNG)、`forma-design`(typography 角色)。**不得依赖 `forma-ax`/`forma-shell`/前端包**。

外部依赖登记(AGENTS.md 同步):
- `rquickjs`(features `bundled`):QuickJS-NG 零 JIT 宿主(ADR-001 §3,总纲 L220)。C 源码由构建脚本编译,`unsafe` 全部封装在依赖内,不触碰 workspace `unsafe_code=deny`。
- `serde_json`:宿主函数 props 解码(桥接协议,与 ax 同理由)。
- `png`:渲染截图导出(从 `forma-ax` 迁移到 `forma-render::encode_png`,单一出处)。

## 3. 桥接契约(M1)

JS 侧全局 `forma`:

```js
// 建节点:kind ∈ "view" | "text" | "button";props 为 JSON 字符串
//   view:   { "direction":"row"|"column", "gap":number, "padding":number,
//             "background": number(scene index), "width":number, "height":number }
//   text:   { "role":"title"|"body"|"caption", "color": number }
//   button: { "background": number, "width":number, "height":number }
const n = forma.createNode(kind, propsJson);          // → u64 句柄
forma.appendChild(parent, child);                      // 挂载(根不挂)
forma.setText(node, text);                             // 文本叶子
forma.setAccessible(node, roleName, accessibleName);   // 语义树
```

约束:句柄 ≤ 2^53-1(JS Number 安全区);`createNode` 失败抛 JS 异常并映射 `FormaError`;`appendChild` 校验句柄存在与环(复用 `insert_child` 的 `NodeCycle`)。颜色在 M1 用"调色板索引"(0..=15,由 Rust 预设 RGBA 表),避免 JSON 颜色解析;Q2 换 DTCG Token 引用。

Rust 侧:先求值用户脚本(定义 `function app(){...}` 并调用,或直接顶层执行建树),再 `TsRuntime::render() -> PixelBuffer`,由调用方 `forma_render::encode_png` 落盘。

## 4. 错误与守卫

| 场景 | 错误 | 备注 |
| --- | --- | --- |
| 脚本语法/运行时异常 | `FormaError::InvalidOperation{reason}` | 附 JS 异常文本(截断 200 字符) |
| 未知句柄 | 同上 | 句柄表 `BTreeMap<u64, NodeId>` |
| 非法 kind/props | 同上 | serde_json 错误降为字符串 |
| 建树超过 `MAX_JS_NODES=4096` | `CapabilityDenied{extension:"forma-runtime-ts", reason}` | 防沙箱外失控分配 |
| 未设置根就渲染 | `InvalidOperation` | 强制显式 `finish` |

## 5. 测试(全无头)

1. `script_builds_tree_and_renders_pixels`:内联 JS 建 5 节点,渲染后像素覆盖 > 0 且根尺寸正确。
2. `invalid_script_maps_to_forma_error`:语法错误 → 错误字符串包含 "SyntaxError"。
3. `unknown_handle_is_rejected`:appendChild(999, ...) → InvalidOperation。
4. `node_budget_is_enforced`:循环创建 5000 节点 → CapabilityDenied。
5. `accessible_roles_land_in_semantic_tree`:JS 注册 role/name 后 `ax` 可查。
6. `text_role_uses_dlp_type_scale`:JS 文本 role=title → 字形高度与 tokens 一致(与 typography 适配器联动)。

## 6. 门禁

- 既有四门禁 + podman Linux 交叉验证(容器内需 gcc,已具备;rquickjs `bundled` 首次编译约 1-2 分钟)。
- PNG 视觉核对:demo 输出 `target/ts-host-demo.png`(与组件树 demo 布局近似,证明同一引擎链路)。

## 7. 里程碑

- **M1(本轮)**:本文 + crate + 桥接 + 6 测试 + demo PNG。
- Q2:Signals 双向绑定(`format 状态 → 指令` 批量补丁)、`.qbc` 预编译、热重载 `<80 ms`(宿主级)。
- Q3:接入 `forma-ax` 的 `execute_tool` 与 HITL 盾(JS `agentAction` 声明 → 宿主注册)。
