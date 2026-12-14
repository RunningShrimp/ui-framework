# 验收证据包（§8.4）填充规则

每端一份（8 个目录）；子目录由首个对应工具产物落盘时创建并移除 `.gitkeep`。
证据齐备前**不得**填写 `signoff.md`（签字单模板已预置,禁止预签）。

| 目录 | 内容 | 产出工具 |
| :-- | :-- | :-- |
| `build/` | 构建日志、源码树哈希、产物哈希、SBOM、签名 | `scripts/gate.sh` 日志（记录 sha256）、`scripts/reproducible-build.sh`（G2）、`forma agents --check` |
| `probes/` | 设计语言探针 JSON、平台绑定表、EI 探针 | `forma verify --platform all --json`、`forma audit`（含 ei_status） |
| `visual/` | 像素基线对比报告（SSIM）、关键截图/录屏 | `forma capture --baseline` / `capture --check` |
| `a11y/` | a11y 树快照、读屏录屏 | `forma snapshot-a11y --out` / `--expect` |
| `e2e/` | L-b 端上 E2E 报告（真实输入/输入法/平台能力） | E4 三端取证脚本（macOS 本机 / Win32 VM / Android AVD）;iOS/鸿蒙/Linux 待 E10 资源 |
| `nfr/` | 稳定性/性能/包体/安全/审计/可观测报告 | `forma bench-compare`（ADR-016 相对棘轮）、`forma audit`、`forma audit-verify` |

关账判定见验收计划 §9（Go 需 8 端证据包齐备 + 人工走查签字）。