# PHASE-3-AX · AX-M20a 角色投影串对齐规范样例(listbox/option)

## 1. 背景与规范锚点
规范 core-engine §7.3 样例(L770-771)的语义容器条目是
`role: listbox` + `role: option`;白板「已登记差距」记为「选择联动只认 `list`
角色(规范样例的 `listbox`/`option` 角色名未对齐)」。内核 `Role` 枚举只有
`List`/`ListItem` 两个变体,`Display` 串此前输出 `list`/`list_item`——即
`@eN` 紧凑快照、`inspect_node`、对拍基线里的角色名与规范样例不一致。

## 0. 作废留痕(设计初稿)
本文件初稿(2026-12-11 03:19 写入)主张「引擎侧新增 `Role::Listbox` 判定、
三处选择联动判定放宽」——**作废**。核对 `crates/forma-kernel/src/accesskit.rs:31`
后确认 `Role` 枚举**没有** `Listbox`/`Option` 变体(引擎改动已回退,提交前
`git checkout` 留痕);真实缺口是**投影串命名**而非联动判定:`List`/`ListItem`
就是样例的 listbox/option 概念,联动判定认 `Role::List` 本身正确。

## 2. 设计(修正版)
- `Role::List` 的 `Display` 串 `list` → **`listbox`**;`Role::ListItem` 的
  `list_item` → **`option`**(`crates/forma-kernel/src/accesskit.rs`)。
  枚举变体名不动(改枚举属规范常量变更,需走 ADR;本次是投影串对齐样例)。
- 下游断言同步:kernel compact.rs、engine、ax server、parity 全部
  `role: list`/`role: list_item` 字面量更新;`forma-ax` 的 `inspect_tree`
  语义容器断言随之修正。
- 行为变更留痕:此前输出的 `list`/`list_item` 字符串是 MCP 消费面的一部分
  (AI Agent 可见),本变更为可见口径变更;枚举与 JSON `role` 字段(如有数字
  编码)不受影响,AccessKit v3 线格式里 role 用 u8 编码,不受影响。

## 3. 测试
- 全量回归 819/0/40(macOS;Linux 由 podman 复验)。
- kernel `accesskit` Display 测试改断新串;parity 对拍两侧同源自动跟随。

## 4. 非目标
- 新增 `Role::Listbox`/`Option` 枚举变体(需规范+ADR,另行评估)。
- 引擎选择联动判定放宽(初稿方案作废,判定本就正确)。
- TS/DSL 侧字符串(经内核 `Display` 同源输出,自动跟随)。
