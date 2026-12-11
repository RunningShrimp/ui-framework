# PHASE-8-DOCS-LLMS-TXT-M1 详设(ai-native §7.3)

## 目标

`forma docs --llms-txt`:按锁文件精确版本汇总 workspace `forma-*` crate 的扁平公共 API,写入 `.forma/llms-local.txt` + 内容哈希 `.forma/llms-local.sha256`;`--verify-sync` 校验源码 API 与已生成文档是否漂移,漂移阻断(退出码 2)。

## 范围(M1)

- 输入:`crates/*/Cargo.toml` 成员清单 + 根 `Cargo.lock` 的精确版本(锁文件绑定,§7.3 单源)。
- 提取:逐 `src/**/*.rs` 正则扫描 `pub fn/struct/enum/trait/const/type` 首行(扁平签名,无历史废弃接口);跳过 `#[cfg(test)]` 与 `pub(crate)`。
- 输出:按 crate 名排序,`## <crate> <lockfile-version>` + `<sig>  (<rel_path>:<line>)`;内容 sha256(纯 Rust 手写,零新外部依赖)写 `.forma/llms-local.sha256`。
- `--verify-sync`:重算期望内容与哈希,与盘上两文件逐字节对拍;不一致报 `llms-sync drift` 退出 2。

## 非目标(M2+)

- 包级 `SKILL.md` 汇总、pnpm-lock.yaml 前端侧、在线 `/llms.txt` 站点与 HTTP 内容协商(§7.3 其余两条)。
- 语义级 API 提取(rustdoc JSON);M1 扁平首行签名已满足「无幻觉速查」。

## 验证

- 单测:临时 workspace fixture(锁文件 + 假 crate)生成/校验/漂移三态。
- 门禁:全量 cargo test + clippy -D warnings + arch-lint。
