# PHASE-8 HARNESS `forma/symbol_graph` M1 详设

规范锚点:`docs/architecture/ai-native-harness-and-governance.md` §2.2 约束 2(符号检索内嵌核心编辑工具链)、§2.3 族 3(`forma/symbol_graph`,ReadOnly,≤50 项 / ≤1,500 tok)、§7.2 Step 2(Locate Structurally)。

## 1. M1 范围

- **Rust 面**:基于 `syn`(default-features 关闭,仅 `parsing`+`full`)对目标文件做 AST 解析(语法闸门:解析失败即报错,零幻觉);对 fn/struct/enum/trait/type/mod/const/static 七类项做定义定位与名字查询。
- **引用图**:对命中符号名做跨文件标识符扫描(逐行分词,排除定义行自身),返回 `{path, line}` 引用列表。
- **查询语义**:`query` 精确匹配符号名(不做子串模糊,杜绝噪声);`path` 可选——给定则仅扫描该文件+其引用面,缺省扫描仓库根递归全部 `.rs`(跳 `target/`、`assets/`、`.git`、`node_modules`,文件数硬顶 500)。
- **硬上限**:结果 ≤50 项;超限截断并附 `narrow_hint`(§2.2 约束 1:禁翻页原语)。输出字符硬顶 6,000(≈1,500 tok)。
- **RiskTier**:ReadOnly。

## 2. 非目标(M2+)

- TS/TSX 面(`oxc_parser`)——本仓库 TS 源当前为空,延后。
- 行号归属走 `proc_macro2` span-locations——M1 用确定性文本锚扫描(`fn <name>` / `struct <name>` …)定位定义行,语义等价且零额外特性;M2 如需列级归属再引入。
- 跨切片 `@slice/` 导入边、组件 Prop/Token Schema 查询。

## 3. 执行体

```rust
pub struct SymbolGraphCommand {
    pub repo: PathBuf,
    pub query: String,          // 精确符号名,非空
    pub path: Option<String>,   // 仓库根相对路径,可选
    pub max_results: usize,     // 缺省/硬顶 50
}
pub fn execute(command: &SymbolGraphCommand) -> Result<String, FormaError>;
pub struct SymbolGraphProvider; // AgentToolProvider, RiskTier::ReadOnly
```

流程:
1. 路径守卫:同 code_view——拒 `..` 与绝对路径(校验 `path` 与 `repo` 拼接后的最终路径)。
2. 收集候选 `.rs` 文件(给定 `path` 则单文件;否则 `crates/` 递归,跳 `target/`、`assets/`)。
3. 逐文件 `syn::parse_file`(失败:`cannot parse <path>: <err>`);文本锚扫描七类定义,`query` 精确匹配。
4. 命中后扫引用面(同候选集):逐行标识符分词,统计出现处(排除定义行)。
5. 输出:定义块 `def  kind name  path:L<line>  <原文行>` + 引用块 `ref  path:L<line>  <原文行>`;超 50 项截断加 `truncated: N -> 50; narrow_hint: "请传入 path 钻取单文件"`;超 6,000 字符整行截断。

## 4. 错误面(全部 FormaError::InvalidOperation)

- `query` 为空;`path` 越狱;`path` 不存在;syn 解析失败;查询零命中(`no symbol matching '<query>'`)。

## 5. 测试行为表

| 测试 | 验证行为 |
| --- | --- |
| `finds_fn_definition_with_line_anchor` | 命中 fn 定义,含路径与 1 基行号 |
| `exact_query_does_not_match_substring` | `format` 不命中 `forma_format` |
| `references_are_listed_across_files` | 跨文件引用含 path:L |
| `definition_line_excluded_from_references` | 定义行本身不计引用 |
| `results_capped_at_50_with_narrow_hint` | 超限截断 + narrow_hint |
| `path_escape_and_absolute_are_rejected` | `..` 与绝对路径拒绝 |
| `syntax_error_reports_parse_failure` | 非法 Rust 报解析错误 |
| `provider_lists_symbol_graph_read_only` | provider spec ReadOnly |

## 6. 门禁与留痕

- cargo fmt / clippy(all-features,-D warnings)/ test(mac 全量 + podman Linux)/ kernel no_std / arch-lint / GPU 编译线。
- AGENTS.md 外部依赖登记:`syn` → forma-harness(§2.2 约束 2 AST 索引;纯 Rust 无 FFI;default-features 关闭)。

## 5. 实现留痕

- `crates/forma-harness/src/symbol_graph.rs`:SymbolGraphCommand/execute/SymbolGraphProvider(ReadOnly);syn 2.0(default-features 关,仅 parsing+full)作语法闸门,仅对文本含 query 的文件解析(预滤);定义定位=关键字+紧随标识符精确匹配的确定性文本锚扫描;引用面=排除定义行的逐行标识符分词;≤50 项超限 `truncated: N -> 50; narrow_hint` + 6000 字符硬顶整行截断。
- lib.rs:`pub mod symbol_graph;` + 导出 SymbolGraphProvider/SymbolGraphCommand/TOOL_SYMBOL_GRAPH/execute_symbol_graph;Cargo.toml 登记 syn;AGENTS.md 外部依赖表登记。
- 测试 +8 → forma-harness **64/0**;mac 全量 **929/0**、podman Linux **904/0**;fmt/clippy(all-features,-D warnings)/no_std/arch-lint/GPU 编译线全绿。
- clippy 修法两处:`is_some_and(|next| *next == query)`(双引用比较需解引用);`tokenize(text).contains(&query)`(manual_contains);测试模块需模块级 `#![allow(clippy::unwrap_used, clippy::expect_used)]`。
