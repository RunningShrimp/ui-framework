# PHASE-8 · forma/code_edit_atomic M2 实现级详设

规范锚点:ai-native §2.3 族 3(仓库工具)、§5.2 Level A(Level A 允许自动执行 + 可回滚)、
core-engine §6.3 风险分级;依赖 PHASE-8-HARNESS-CODE-VIEW-M1 的行坐标语义。

## 1. 目标与非目标

- 目标:Agent 用 1 基行号窗口对仓库本地源码做**原子补丁写**:一次调用携带多条
  行段替换,全部校验通过才落盘;任一校验失败则整条拒绝、文件零改动。
- 风险分级:`RiskTier::ReversibleMutation`——回滚走既有 checkpoint Shadow Ref
  (`forma/checkpoint_create` → `forma/checkpoint_restore`),与 restore 同级,
  不强制 HITL(§6.3 仅 Destructive 强制);工具入口仍调用 `require_hitl_approval`。
- 非目标:diff/patch 文本协议(M3 若需要)、符号级重命名(symbol_graph 另立)、
  二进制文件写入、跨文件事务(一次调用一个文件)。

## 2. 语义

- 入参 `EditCodeCommand`:`repo: PathBuf`、`path: String`(仓库相对,守卫同
  code_view:拒绝对路径与 `..`)、`edits: Vec<LineEdit>`、
  `expected_total_lines: Option<usize>`(可选防陈旧读:与磁盘实际总行数不符即拒绝)。
- `LineEdit { start_line: usize, end_line: usize, new_text: String }`:
  1 基含端,把 `[start_line, end_line]` 整段替换为 `new_text`(原样写入,
  不追加换行;删除段落用 `new_text: ""`;`start_line == end_line` 为单行替换;
  `end_line = 0` 表示在第 `start_line` 行之前插入一行语义弃用——统一用
  替换段表达,插入=替换 1 行为"原行 + \n + 新行",由调用方展开)。
- 校验(全部基于**原始文件行坐标**,先验全量后写):
  1. path 守卫;`edits` 非空且 ≤ `MAX_EDITS = 64`;
  2. 每条 `1 <= start_line <= end_line <= total`;
  3. 段间不得重叠(排序后相邻比较);重复段视为重叠;
  4. `expected_total_lines` 给定时必须等于实际总行数。
- 落盘:按 `start_line` **降序**逐条拼接(高位先行,低位锚不受影响),一次
  `std::fs::write` 原子覆盖;不做临时文件 rename(单文件小写,进程崩溃由
  checkpoint 兜底)。
- 输出:`path: +<added> -<removed> lines (<n> edits applied)` 统计新增/删除行数。

## 3. 结构落点

- 新文件 `crates/forma-harness/src/code_edit.rs`:`TOOL_CODE_EDIT_ATOMIC = "forma/code_edit_atomic"`、
  `EditCodeCommand` / `LineEdit` / `execute` / `CodeEditProvider`(单工具,
  `ReversibleMutation`)。复用 code_view 的 `validate_path` 行为(本模块私有副本,
  保持两模块独立,同 docs_tools 惯例)。
- `lib.rs`:`pub mod code_edit;` + 导出四符号。
- CLI 面暂不挂子命令(MCP 工具先行,与 §2.3 族 3 定位一致;CLI 编排属族 4)。

## 4. 测试清单(行为化命名,`#[cfg(test)] mod tests`)

- `replaces_line_range_in_place`(3 行窗口替换,前后行不动)
- `applies_multiple_edits_descending_without_anchor_drift`(两段低位替换,坐标按原文件)
- `overlapping_edits_rejected_atomically`(重叠段 → Err 且文件未被改动)
- `stale_expected_total_lines_rejected`(expected_total_lines 不符 → Err 零写入)
- `out_of_range_end_reports_total`(end > total → Err 报总行数)
- `path_escape_and_absolute_are_rejected`
- `delete_range_with_empty_new_text`
- `provider_lists_code_edit_reversible_mutation`

## 5. 留痕

- 落点:`crates/forma-harness/src/code_edit.rs`(LineEdit/EditCodeCommand/
  execute/CodeEditProvider)+ lib.rs 导出;测试 8 个(详设 §4 清单全落)。
- 差异:替换尾空段对齐 `lines()` 语义(new_text 以 `\n` 结尾时去尾空段);
  重叠校验用排序后 `windows(2)` 相邻比较;`expected_total_lines` 拒绝时
  提示改用 code_view 重读。
- 教训:`let PayloadValue::List(x) = map.get(k) else` 漏 `Some(...)` 前缀
  会连坐出 E0308/E0631 级联;`Option<&T>` 解构必须 `let Some(Pat) = expr`。
