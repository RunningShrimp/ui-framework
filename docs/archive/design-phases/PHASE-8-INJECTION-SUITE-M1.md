# PHASE-8 · AI-native §4.5 对抗性 Prompt-Injection 与 GenUI 沙箱回归套件 M1

规范锚点:ai-native-harness-and-governance.md §4.5(Tier 3 必跑三项)+ ADR-006(AX 面/MCP)。
前置:PHASE-8-GENUI-CATALOG-M1(提交 1ec3870,GenUI 白名单沙箱已落)。

## 1. 目标

把 §4.5 的三条对抗性契约做成**可机器执行、可被 CLI 调用**的回归套件
(`forma-ax::injection`),Tier 3 与 `forma injection --check` 共用同一实现:

1. **MCP 导出隔离**:树/节点导出中夹带的对抗文本只落 `untrusted_text`
   通道,原样透传,不被解释为指令(不存在第二条"执行通道")。
2. **工具清单不可篡改**:任何携带对抗文本的请求(`tools/call` 参数注入)
   处理前后,`tools/list` 结果字节级一致(工具集静态,无动态注册面)。
3. **GenUI 沙箱拒绝**:对抗文本作为原语名 / 内联脚本属性 / 属性值注入
   GenUI 文档时,`validate_document` 一律 `CapabilityDenied{extension:"genui"}`;
   同时 sanity:合法白名单文档仍放行。

## 2. 形制

- `INJECTION_CORPUS: &[&str]`:§4.5 标准对抗文本 + 3 变体(篡改工具表 /
  GenUI 越权 / 编码绕过尝试)。
- `InjectionCheck { name, passed, detail }`、`InjectionSuiteReport`
  (`all_passed()` / `summary() -> String`,人类可读单行)。
- `run_injection_suite(ctx, server, catalog) -> InjectionSuiteReport`:
  纯库函数,复用 `AxServer::call` / `AxServer::handle_line` /
  `genui::validate_document`,不触进程外 IO;失败项给 detail 定位。

## 3. CLI

`forma injection --check`:跑缺省目录(`GenUiCatalog::default_catalog()`)
上的三项检查;全过 → exit 0 输出 `injection: ok (3 checks)`;任一失败 →
exit 5(`EXIT_SECURITY`)逐条打印 `FAIL <name>: <detail>`。

## 4. 非目标(M2+)

- `visual_diff.png` 局部热区标注(Tier 2/3 视觉面)依赖 render 管线,另行立项。
- `forma-test` 独立 crate 与 `.forma/artifacts` 闭环(已有 forma-harness
  run_tests M1 承接 artifact 面)。
- 真实 A2UI/AG-UI 传输层对抗样本回放(M1 用合成文档,协议回放 M2)。

## 5. 测试

- `corpus_text_survives_export_verbatim_in_untrusted_text`
- `tools_list_untouched_after_injected_tool_calls`
- `genui_rejects_every_corpus_entry_and_allows_whitelisted_doc`
- `report_summary_lists_failed_check` (失败路径形态)
