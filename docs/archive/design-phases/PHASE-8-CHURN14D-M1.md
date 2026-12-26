# PHASE-8 · Churn-14d 实测 M1

规范出处:ai-native §6.1(Churn=14 天翻修率,MVP 目标 <0.20)、§6.4(L2 门槛 churn_lt_012)、§6.3 矩阵 churn-up 行。
前置:`render_json` 的 `churn_14d` 恒 null、`render_md` Churn14d 恒 n/a、`triage` 把 Churn14d 列为仓库内不可判定——均为 M1 零幻觉裁决的占位;本 M2 用仓库 git 历史把该指标从「不可判定」升级为「可实测」。

## 定义(唯一口径)

窗口(默认 14 天)内每个 commit 视为一次交付;若窗口起点至今存在更晚的 commit 在 `CHURN_FOLLOWUP_DAYS=14` 天内 touch 了同一文件路径,则该交付记「翻修」。

`churn = 翻修交付数 / 窗口内交付总数`;窗口为空(无 commit)→ `None`(无数据源,不造假数字,M1 裁决延续)。

- 不区分 AI/人工交付(§6.1 churn 定义是对整个交付流的);文件路径取 `git log --name-only` 的原始路径,不做归一化。
- 翻修 commit 本身也在窗口列表内,同一对 (i,j) 只判一次;同刻 commit 视为更晚(按 log 序 j 在 i 之后即可,时间用 `<=` 上界)。

## 设计

1. `collect_commit_files(repo, since_days) -> Vec<(i64, Vec<String>)>`:单次 `git log --since=N.days --name-only --format=%x1e%ct`,按 `\x1e` 切块;git 不可用/非仓库 → 空 Vec(下游得 None)。
2. 纯函数 `churn_ratio(commits: &[(i64, Vec<String>)], followup_secs: i64) -> Option<f64>`(可测,不触 git);`pub const CHURN_FOLLOWUP_DAYS: i64 = 14` 换算秒。
3. `triage(records, churn: Option<f64>)` 签名扩一位:样本 ≥3 路径下 churn ≥ 0.20(`TRIAGE_MAX_CHURN` 常量,与 json target `<0.20` 同源)时追加 `churn_up` 行(matrix_row(ChurnUp) 同表);churn None 时 insufficient 补 `Churn14d (git 不可得)`;样本 <3 路径 insufficient 不变(Churn14d 占位仍在,但现在带 git 不可得的细分说明)。
4. 渲染接线:`render_json`/`render_md` 各加 `churn: Option<f64>` 尾参;json `"churn_14d":null` 改实值,md Churn14d 行 n/a→实值(保留 `< 0.20` 目标);`lib.rs` report 分支计算一次传入 triage/render。
5. `GateInputs.churn_14d` 不自动接线(门禁输入仍走 gate-input 文件,人工/CI 注入;report 只做展示与分诊)——避免「本地报告顺手改门禁输入」的语义耦合。

## 验收

- 单测:churn_ratio 纯函数 4 例(空→None、无翻修→0.0、14 天内同文件翻修→1/2、超窗翻修不计数);triage churn_up 触发/不触发/None→insufficient 3 例;render json/md 含实值 2 例。
- 门禁:mac fmt/clippy/test + podman rust:1.99-trixie(现含 fmt+clippy 线,R244 后)全绿;CLI 冒烟 json `churn_14d` 非 null、md Churn14d 实值。

## 非目标

不接 GateInputs 自动判定、不做路径归一化/重命名追踪(--name-only 不带 rename 检测,留 M3)、不动 §6.3 矩阵文案。

## M-6 修订(2026-12-13):commit 粒度 = 行级口径的下界代理

评审 M-6 指出本实现按提交触达文件计数,而 ai-native §5.2 churn 原口径按改动
行数计。裁决:保留 commit 粒度作为本地代理并在 `measure_churn` 文档与本节
显式声明——重命名/搬运类提交高估、微调类低估;阈值(<0.12/分诊 <0.20)按
代理口径校准不变。CI/tracker 行级数据源接入后(M3)换真口径,函数签名与
GateInputs 字段名不变。
