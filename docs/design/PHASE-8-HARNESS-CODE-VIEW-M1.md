# PHASE-8-HARNESS-CODE-VIEW-M1 · `forma/code_view` H-M10

## 0. 背景与差距

ai-native §2.3 族 3 缺口:code_view / symbol_graph / code_edit_atomic。
本里程碑收 `forma/code_view`(带行号窗口读源码,与 read_docs_local 同构;
纯文件读、零平台调用)。code_edit_atomic(M2)与 symbol_graph(M3)后续。

## 1. 语义

- 入参:`path`(仓库根相对路径,必填)、`start_line`(可选,1 基,缺省 1)、
  `end_line`(可选,含端,缺省 start_line+99)、`max_chars`(可选,缺省 8000,硬顶 8000)。
- 路径守卫与 read_docs_local 一致:拒 `..` 与绝对路径;文件不存在/非 UTF-8
  报 `InvalidOperation`。
- 越界处理:start<1 报错;start>文件行数报错(并列出总行数);end 超文件尾
  自动夹到末行;end<start 报错。
- 输出:每行 `<line_no>: <content>`,头部带 `path @ L<start>-L<end>` 锚;
  超预算时按整行截断并追加 `\n…(truncated at N chars)`。
- 用途:§2.3 code_edit_atomic 前的精确读窗(行锚即补丁定位坐标)。

## 2. 落点

- `crates/forma-harness/src/code_view.rs`:`ReadCodeCommand` + `execute` +
  `CodeViewProvider`(工具名 `TOOL_CODE_VIEW`);`lib.rs` 导出。
- 路径守卫/截断 helper 与 docs_tools.rs 保持行为一致(独立小函数,不跨模块
  pub 复用——两工具演化方向不同,避免过早耦合)。

## 3. 测试

- read_window_with_line_numbers / out_of_range_start_lists_total /
  end_clamped_to_last_line / end_before_start_rejected /
  path_escape_rejected / truncation_marks_budget / provider_read_only。
- 门禁照旧(fmt/clippy/test/arch-lint/no_std + podman + gpu 编译线)。

## 4. 留痕

- 落点:`crates/forma-harness/src/code_view.rs`(TOOL_CODE_VIEW /
  ReadCodeCommand / execute / CodeViewProvider)+ `lib.rs` 导出;测试 7 个
  (行号窗口/缺省 100 行自动夹紧/越界列总行数/end<start 与 start=0 拒绝/
  路径逃逸拒绝/截断标记/provider 只读)。
- 差异:start=0 也拒绝(1 基);helper 独立小函数未跨模块复用(详设§2 既定);
  clippy collapsible_if 用 let-chain(edition 2024)收敛。
