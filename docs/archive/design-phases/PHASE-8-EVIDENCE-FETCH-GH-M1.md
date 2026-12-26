# PHASE-8 · 外部数据源在线接入 M1(GitHub REST 经 curl)

规范出处:`docs/architecture/ai-native.md` §6(DER=issue tracker 根因标签;
VT=PR 时间线);运维项①(coverage-audit 结论)。前置:离线导出链路
PHASE-8-EXTERNAL-SOURCES-M1(`metrics evidence-import`)。

## 1. 缺口
离线导入要求人手工准备导出 JSON;有公开 GitHub 仓库时,issue/PR 数据可直接经
REST 拉取。本仓库无 tracker 凭据,M1 约定:**无鉴权公开 API + `curl`**,
`GITHUB_TOKEN` 环境变量存在时自动附带鉴权头。

## 2. 设计(metrics.rs)
- `GhCurl = fn(&str) -> Result<String, String>`:URL→body 注入点。生产实现
  `gh_curl` 用 `std::process::Command` 调 `curl -sSf --max-time 30`,头
  `Accept: application/vnd.github+json`,env 有 `GITHUB_TOKEN` 时加
  `Authorization: Bearer <token>`(不回显 token)。测试用闭包喂 fixture,门禁零联网。
- `parse_gh_issues(raw)`:GitHub issues 数组 → labels 并集判定:
  `ai_prs = 含 "agent" 标签的 issue 数`;`escaped = 其中含 "escaped-defect" 者`;
  `der = escaped/ai_prs`(ai_prs==0 拒绝,与 import_der 同口径);p0/p1 取
  escaped 中含 `P0`/`P1` 标签计数。标签常量集中定义并 `///` 注明规范出处。
- `parse_gh_pulls(raw)`:pulls 数组中 `merged_at` 非空者,取
  `created_at→merged_at` 分钟差,中位数 → `vt_median_min`
  (复用 `parse_rfc3339_utc`;空集拒绝,与 import_vt 同口径)。口径差异(代理:
  建库→合并,而非首绿提交→批准)在函数 `///` 注明。
- `evidence_fetch(owner_repo, path, curl)`:两接口各拉首页 30 条(`?state=closed
  &per_page=30&sort=updated`),依次 `evidence_import` 合并;返回设置键列表。
  分页截断在 CLI 输出显式提示 `page-limited(30)`。

## 3. CLI
`metrics evidence --fetch-repo owner/name [--external-evidence PATH]`
→ `EvidenceMode::Fetch`;usage 缺参报错与既有 evidence 族一致。

## 4. 不做(M1 边界)
不新增 crate 依赖(curl 走 std::process);不自动定时(远端 CI 属运维项②);
不解析 issue body(根因标签即真源)。

## 5. 验证
- 单测:issues 解析(der/p0/p1/ai_prs==0 拒绝)、pulls 中位数(奇偶)、fetch 注入
  runner 全链路合并、curl 失败透传。
- 门禁:cargo test → fmt/clippy -D → gate.sh → cross-check → 原子提交+sleep20。
