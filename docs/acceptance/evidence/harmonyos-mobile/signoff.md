# harmonyos-mobile 人工走查签字单（§8.4 signoff）

- commit: <待填：被验收的 commit>
- 日期: <待填>
- 证据包: <待填：evidence/harmonyos-mobile/ 各子目录指针>

## 走查判定（Go / No-Go，§9）

| 角色 | 职责（§8.3） | 判定 | 签字 / 日期 |
| :-- | :-- | :-- | :-- |
| 框架负责人 | G1–G4、Entry Criteria、非功能指标 | ☐ Go ☐ No-Go | |
| 平台负责人 | 本端平台能力与运行级证据 | ☐ Go ☐ No-Go | |
| 设计负责人 | 设计语言一致性走查 | ☐ Go ☐ No-Go | |
| 安全/合规负责人 | 安全、权限、审计、合规、商店 | ☐ Go ☐ No-Go | |
| 验收主持人 | 汇总证据包、判定 Go/No-Go | ☐ Go ☐ No-Go | |

> 本单为模板。签字前置条件：探针全绿（`verify --json`）、像素/a11y 基线通过（`capture --check` / `snapshot-a11y --expect`）、端上 E2E 报告、nfr 报告。证据齐备前禁止预签。