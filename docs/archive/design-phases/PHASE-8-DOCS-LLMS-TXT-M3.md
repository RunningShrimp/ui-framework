# PHASE-8-DOCS-LLMS-TXT-M3 详设(ai-native §7.3)

## 目标

补齐 §7.3 剩余两条能力中可在本仓库落地的部分:

1. **前端锁文件绑定**:生成时若根目录存在 `pnpm-lock.yaml`,解析其中 `forma-*` 相关包的精确版本,与 `Cargo.lock` 版本并列为文档头部的版本绑定段(Cargo 侧标注 `rust:`、前端侧标注 `pnpm:`);不存在则维持现状仅 rust 侧。解析器只取 `importers` 之外 `packages:` 段中 `forma-` 前缀包名的 `version:` 行,pnpm-lock v9 格式(`packages:\n  'forma-foo@1.2.3':` 与 `  forma-foo:\n    version: 1.2.3` 两种形态都容),逐字校验由内容哈希承担。
2. **在线站点静态产物**:`forma docs --llms-site <dir>` 在指定目录写出规范要求的标准协议文件——`llms.txt`(精简分层导航:每 crate 一行 `# <crate> <version>: <首个 pub 项签名>` 链接到 llms-full.txt 锚点)与 `llms-full.txt`(去噪纯文本全量,内容与 llms-local.txt 同源同文,直接复制生成串)。目录不存在则创建;写出后打印两文件路径与 sha256。

## 非目标

- HTTP 服务与内容协商(`Accept: text/markdown`、`Link: agent-skills`)属文档站部署侧(官方站基础设施),本仓库仅产出其标准输入文件。
- Upstash Context7 适配(外部服务)。

## 实现要点

- `LlmsTxtConfig` 增 `site: Option<PathBuf>`;`run_llms_txt` 在生成 doc 串后,`Some(dir)` 时 `create_dir_all` + 写 `llms.txt` / `llms-full.txt`(同 `out` 覆盖策略:已有文件直接覆盖,哈希随内容)。
- `pnpm_versions(root) -> Vec<(String, String)>`:逐行扫 `pnpm-lock.yaml`,命中 `forma-` 前缀行提取包名,向下找最近 `version: x.y.z`;简单状态机,不引 yaml 依赖(锁文件解析为零依赖文本扫描,与 Cargo.lock 同法)。
- 版本绑定段:rust 侧每行 `rust: <crate> <ver>`,pnpm 侧 `pnpm: <pkg> <ver>`;两者都进哈希与 verify-sync。
- CLI:`--llms-site <dir>` 参数;与 `--verify-sync` 互斥报错(exit 2 语义沿用 drift 通道不合适,直接参数错误 `FormaError` → CLI exit 1)。

## 验证

- fixture:含 pnpm-lock.yaml(v9 两形态)→ 版本段含 `pnpm:` 行;site 目录生成两文件且 llms-full.txt 与 llms-local.txt 逐字节一致;`--llms-site` + `--verify-sync` 组合报参数错。
- 门禁:全量 cargo test + clippy -D warnings + arch-lint + 双平台。
