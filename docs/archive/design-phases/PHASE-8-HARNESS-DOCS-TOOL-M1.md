# PHASE-8-HARNESS-DOCS-TOOL-M1 · `forma/read_docs_local` H-M9

## 0. 背景与差距

ai-native §2.3 工具目录 19 项盘点(对照源码字面量 `"forma/*"`):

- **应用内嵌 11 项已落**(`forma-ax`):inspect_tree / inspect_node / capture_frame /
  query_telemetry / dispatch_input / set_adaptive_env / advance_clock /
  invoke_agent_action / patch_nodes(超集替代 code_edit_atomic 的单节点面)/
  audit_ergonomics / escalate_to_human。
- **Harness 检查点族已落**(`forma-harness`):checkpoint_create/list/diff/restore
  + worktree_acquire/list/release + lease_renew。
- **缺口**:code_view、symbol_graph、code_edit_atomic、read_docs_local(族 3 全部)、
  check_arch、run_tests(族 4 编排壳)。

本里程碑先收 `forma/read_docs_local`(族 3 最薄一块,纯文件读、零平台调用):
带章节滑窗的本地文档阅读,输出硬顶(§2.3:≤ 2,000 tok ≈ 8,000 字符)。

## 1. 语义

- 入参:`path`(仓库根相对路径,必填)、`section`(可选,`##` 标题精确匹配)、
  `max_chars`(可选,缺省 8000,硬顶 8000)。
- 路径守卫:拒绝 `..` 组件与绝对路径;文件不存在报 `InvalidOperation`。
- `section` 命中:从该 `## <section>` 行起,到下一个同级(`## `)或更高级标题
  (`# `)前;未命中报错并列出前 5 个可用标题(零幻觉)。
- 截断:超限时截到 `max_chars` 并追加 `\n…(truncated at N chars)`。
- 输出:前缀 `path:line` 锚(`## <section> @ L<start>`),便于后续 code_view 定位。

## 2. 落点

- `crates/forma-harness/src/docs_tools.rs`:`DocsCommand::{Read}` + `execute` +
  `DocsProvider`(工具名常量 `TOOL_READ_DOCS_LOCAL`);导出进 `lib.rs`。
- `forma mcp serve` 目录是否挂 provider 留 M2(当前 checkpoint 族同样独立于
  serve 会话目录,不阻塞)。

## 3. 测试

- read_whole_file_within_budget / read_section_slice / section_not_found_lists_titles /
  path_escape_rejected / truncation_marks_budget。
- 门禁照旧(fmt/clippy/test/arch-lint/no_std + podman)。

## 4. 留痕

- 落点:`crates/forma-harness/src/docs_tools.rs`(TOOL_READ_DOCS_LOCAL /
  ReadDocsCommand / execute / DocsProvider)+ `lib.rs` 导出;测试 6 个
  (整读/章节切片/未命中列标题/路径逃逸拒绝/截断标记/provider 只读)。
- 差异:章节体行级扫描未用 peekable(plain for 即可);测试夹具不引 tempfile
  依赖(std::env::temp_dir + pid+nanos 唯一子目录),零新外部依赖。
- 门禁:macOS 全绿(clippy -D warnings / test 906/0 / arch-lint / kernel
  no_std);podman Linux 结果见提交说明。
