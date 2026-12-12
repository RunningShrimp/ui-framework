# PHASE-8 · VoiceOver 手测清单 M1(docs-only)

规范出处:`docs/architecture/accessibility.md` + `docs/adr/ADR-009`;coverage-audit
运维项④:自动化 AX 树断言(PHASE-3-AX 系列)已闭环,真人读屏手测不可自动化,落
可复验清单。目标环境:macOS VoiceOver + iOS VoiceOver。

## 1. 前置
- 示例壳:`cargo run -p forma-shell` 启动示例窗(含 Button/Input/Switch/Scrim);
  iOS 侧用 forma-shell-ios 示例工程。
- VoiceOver:⌘F5 开关(macOS);转子 ⌘U 检查 Role 语义。

## 2. 手测清单(逐项记录 PASS/FAIL + 截图)
| # | 场景 | 操作 | 预期(对应自动化断言) |
|---|------|------|------|
| V1 | 聚焦播报 | Tab 到 Button | 播报 label + Role=button(AXRole 断言已绿) |
| V2 | 转子语义 | ⌘U 检查控件列表 | 每个交互节点出现,名字=AccessibleName 非空 |
| V3 | 值变化 | 切换 Switch | 播报 on/off 状态变化(AXChecked 翻转) |
| V4 | 文本输入 | Input 输入文本 | 光标移动播报、placeholder 语义 |
| V5 | Scrim 弹层 | 打开弹层 | 焦点困在弹层内(focus trap)、ESC 关闭后焦点回落触发点 |
| V6 | 快捷键 | 全键盘走完表单 | Tab 顺序与视觉顺序一致,无焦点黑洞 |
| V7 | 缩放 | 200% 缩放 | 播报不重叠、命中目标语义不丢 |
| V8 | 动效降噪 | 系统开启 Reduce Motion | 无非必要动效播报(Motion 规范) |

## 3. 记录与回归
- 结果写入 `docs/design/PHASE-8-AX-VOICEOVER-RUNS.md`(未建,首次手测时创建):
  每条含 日期/环境版本/结果/截图/发现缺陷链接。
- 发现缺陷走 `forma audit` 建档 + checkpoint Correct 流程,不直改。

## 4. 边界
本清单不改变任何代码;自动化覆盖仍以 harness AX 断言为准,手测只补「语义正确
但播报体验差」一档(自动化不可判)。
