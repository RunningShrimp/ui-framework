# PHASE-8 · GenUI Catalog M1 实现级详设(运行期 GenUI 白名单沙箱)

规范锚点:core-engine §5.2「运行期 GenUI 白名单契约(GenUiCatalog)」、
ai-native §4.5 对抗套件第③项(GenUI 白名单逃逸 → 退出码 5 = EXIT_SECURITY)、
ADR-006(运行期 eval 生成脚本 = 高危安全漏洞,禁止)。

## 1. 目标与非目标

- 目标:宿主显式注册 `GenUiCatalog` 原语白名单;Agent 经 A2UI/AG-UI 形制下发
  动态界面文档时,校验器把「未列入目录的原语」与「内联脚本/着色器」整篇拒绝,
  错误统一 `FormaError::CapabilityDenied { extension: "genui" }`(沙箱拒绝语义,
  复用既有内核变体,不新增 kernel API);CLI 门禁映射 EXIT_SECURITY(5)。
- 非目标:M2 再做节点实例化与 `Provenance::AgentGenerated` 标记(需动 kernel,
  走 ADR);MCP server 工具面挂接(`forma/genui_apply`,M2);A2UI/AG-UI 全协议
  兼容(M1 只定义本仓库最小文档形制并版本化 `schema: "forma-genui/1"`);
  布局/渲染执行。

## 2. 语义

- `GenUiCatalog`:`primitives: BTreeSet<String>`。构造
  `GenUiCatalog::from_primitives(iter)`;`allows(name) -> bool`;
  `default_catalog()` 按规范示例注册受控语义原语
  `Surface / CollectionView / ActionTrigger / TextField`。
- 文档形制(JSON,PayloadValue 承载):
  `{"schema": "forma-genui/1", "root": <node>}`;
  node = `{"primitive": "<目录内名字>", "props": {..任意标量..}, "children": [<node>..]}`
  (children/props 可省)。
- `validate_document(&catalog, &PayloadValue) -> Result<(), FormaError>` 校验序:
  1. 顶层必须是 object 且 `schema == "forma-genui/1"`(不符 → invalid,usage 语义);
  2. 递归遍历 root:每节点必须是 object;`primitive` 为非空 str;
  3. **原语不在目录** → `CapabilityDenied { extension: "genui",
     reason: "primitive \"X\" not in GenUiCatalog" }`(§4.5③ 白名单逃逸);
  4. **内联脚本/着色器**:任一 prop key 命中黑名单
     (`script`、`on_*` 事件处理器、`shader`、`glsl`、`eval`、`expression`)
     或任一字符串值含 `javascript:`、`<script` → 同上 CapabilityDenied
     (ADR-006:严禁任意 JS/Rust 代码);
  5. 遍历深度 > `MAX_GENUI_DEPTH = 32` → invalid(防深递归 DoS);
     节点总数 > `MAX_GENUI_NODES = 4096` → invalid(控容,同 2,000 token 精神)。
- 错误分层:形制错误(1/5)走 `FormaError::InvalidOperation`(usage);
  白名单/脚本逃逸(3/4)走 `CapabilityDenied`(安全语义)。

## 3. 结构落点

- 新文件 `crates/forma-ax/src/genui.rs`:`GenUiCatalog`(from_primitives /
  allows / default_catalog)、`MAX_GENUI_DEPTH`、`MAX_GENUI_NODES`、
  `validate_document`;lib.rs `pub mod genui;` + 导出四符号。
- CLI:`forma genui --check <file>`(`-` 读 stdin):读 JSON →
  serde_json→PayloadValue → default_catalog 校验;通过打印
  `genui: ok (<n> nodes, <m> primitives)`;CapabilityDenied →
  `CliError { code: EXIT_SECURITY, message }`;形制错误 → EXIT_RUNTIME。
  lib.rs 增 `Command::Genui(GenuiConfig { path: String })` 与解析分支。
  外部依赖:复用已登记的 forma-ax `serde_json`(CLI 已依赖)。

## 4. 测试清单(行为化命名,`#[cfg(test)] mod tests`)

- `default_catalog_allows_spec_primitives`(规范示例四原语全放行)
- `known_primitive_document_passes`(Surface 树含 children/props 校验通过)
- `unknown_primitive_rejected_as_capability_denied`(白名单逃逸 → extension=="genui")
- `inline_script_prop_rejected`(props.script → CapabilityDenied)
- `on_click_handler_prop_rejected`(props.on_click → CapabilityDenied)
- `javascript_uri_value_rejected`(字符串值 `javascript:` → CapabilityDenied)
- `shader_prop_rejected`(props.shader → CapabilityDenied)
- `malformed_schema_rejected_as_invalid`(缺 schema → InvalidOperation)
- `depth_and_node_budget_enforced`(33 层 → invalid;超 4096 节点 → invalid)
- `cli_check_maps_capability_denied_to_security_exit`(CliError code==5)

## 5. 留痕

- 落点:`crates/forma-ax/src/genui.rs` + lib.rs 导出 + forma-cli lib.rs
  Command::Genui / EXIT_SECURITY 映射;kernel 零改动(复用 CapabilityDenied)。
- 差异记录:exit 5 经 CLI 门禁层映射(`From<FormaError>` 缺省仍为
  EXIT_RUNTIME,仅 genui 子命令特判 extension=="genui" → EXIT_SECURITY),
  MCP 面 M2 挂接时在 server 层同样映射。
