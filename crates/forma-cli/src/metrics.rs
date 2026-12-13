//! `forma metrics report` —— 六指标聚合与并发门禁核算(ai-native §6.1/§6.4)。
//!
//! M1 范围裁决(详设 PHASE-7-CLI-METRICS-M1.md §1):只真算仓库内可得数据
//! (Git Trailer 遥测 + check/audit 计时);TRR/Pass@1/VT/HCE/Churn/DER 无
//! CI 或 tracker 数据源,输出 null + 目标值,不造假数字。门禁是编排器职责,
//! 本命令永不输出解锁结论,只输出证据与差距。

use std::collections::BTreeSet;
use std::process::Command;

/// `forma metrics report` 配置。
#[derive(Clone, Debug, PartialEq)]
pub struct MetricsConfig {
    /// 聚合窗口天数(`--window 14d|30d`,缺省 14)。
    pub window_days: u32,
    /// `--format md`(缺省 json)。
    pub format_md: bool,
    /// `--check-parallel-gate`(§6.4 核算)。
    pub check_parallel_gate: bool,
    /// `--gate-input <file>`:§6.4 M2 判定输入 JSON;缺省恒 L0。
    pub gate_input: Option<std::path::PathBuf>,
    /// `triage` 二级命令的分诊信号(§6.3;非 None 时执行 triage 而非 report)。
    pub triage_signal: Option<crate::triage::TriageSignal>,
    /// bench-run 快照显式路径;`None` = [`DEFAULT_BENCH_SNAPSHOT`]。
    pub bench_run: Option<std::path::PathBuf>,
    /// `promote` 模式的 GateInputs 路径(PHASE-8-GATE-PROMOTE-M1;非 None 即 promote)。
    pub promote_gate_input: Option<std::path::PathBuf>,
    /// 持久等级文件显式路径;`None` = [`DEFAULT_LEVEL_PATH`]。
    pub level_file: Option<std::path::PathBuf>,
    /// 外部证据文件显式路径(PHASE-8-EXTERNAL-EVIDENCE-M1;`None` = 约定路径自动探测)。
    pub external_evidence: Option<std::path::PathBuf>,
    /// `metrics trr` 三池模式(PHASE-8-TRR-POOLS-M1;true 时执行 TRR 统计而非 report)。
    pub trr: bool,
    /// `metrics vt` 会话验证税模式(PHASE-8-VT-SESSION-M1;true 时执行 VT 统计而非 report)。
    pub vt: bool,
    /// `metrics hce` 对照评测模式(PHASE-8-HCE-COMMAND-M1;true 时执行 HCE 计算而非 report)。
    pub hce: bool,
    /// `metrics hce --full <file>`:满配 Harness 侧 bench-run 快照(§6.2)。
    pub hce_full: Option<std::path::PathBuf>,
    /// `metrics hce --raw <file>`:裸 Shell 消融基线侧 bench-run 快照(§6.2)。
    pub hce_raw: Option<std::path::PathBuf>,
    /// `metrics hce --save-evidence <file>`:Δ 写入 ExternalEvidence 片段(merge_external 可消费)。
    pub hce_save_evidence: Option<std::path::PathBuf>,
    /// `metrics regress` 套件回归模式(PHASE-8-HCE-CRON-M1;true 时执行棘轮判定而非 report)。
    pub regress: bool,
    /// `metrics regress --baseline <file>`:上一周期 bench-run 快照(棘轮基线)。
    pub regress_baseline: Option<std::path::PathBuf>,
    /// `metrics regress --candidate <file>`:本周期 bench-run 快照。
    pub regress_candidate: Option<std::path::PathBuf>,
    /// evidence 子命令模式(--check / --init / --import-*;None = 未进入 evidence 模式)。
    pub evidence_mode: Option<EvidenceMode>,
    /// `metrics evidence-import` 输入(PHASE-8-EXTERNAL-SOURCES-M1)。
    pub evidence_imports: Vec<(ImportKind, std::path::PathBuf)>,
    /// `--fetch-repo owner/name`(PHASE-8-EVIDENCE-FETCH-GH-M1)。
    pub fetch_repo: Option<String>,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self {
            window_days: 14,
            format_md: false,
            check_parallel_gate: false,
            gate_input: None,
            triage_signal: None,
            bench_run: None,
            promote_gate_input: None,
            level_file: None,
            external_evidence: None,
            hce: false,
            hce_full: None,
            hce_raw: None,
            hce_save_evidence: None,
            regress: false,
            regress_baseline: None,
            regress_candidate: None,
            evidence_mode: None,
            evidence_imports: Vec::new(),
            fetch_repo: None,
            trr: false,
            vt: false,
        }
    }
}

/// 单条 trailer 遥测记录(§6.1 契约字段子集)。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TelemetryRecord {
    /// `Forma-Agent-Session`。
    pub session: Option<String>,
    /// 是否 `Agent-Authored: true`。
    pub agent_authored: bool,
    /// `Harness-Steps`。
    pub steps: Option<u64>,
    /// `Harness-Tokens`。
    pub tokens: Option<u64>,
    /// `Harness-Self-Heals`。
    pub self_heals: Option<u64>,
    /// `Harness-Audit-Matrix: ci-N-passed` 的 N。
    pub audit_passed: Option<u64>,
}

/// 从一条 commit message body 解析 trailer 记录。
pub fn parse_trailers(body: &str) -> TelemetryRecord {
    let mut rec = TelemetryRecord::default();
    for line in body.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(": ") else {
            continue;
        };
        match key {
            "Forma-Agent-Session" => rec.session = Some(value.to_owned()),
            "Agent-Authored" => rec.agent_authored = value == "true",
            "Harness-Steps" => rec.steps = value.parse().ok(),
            "Harness-Tokens" => rec.tokens = value.parse().ok(),
            "Harness-Self-Heals" => rec.self_heals = value.parse().ok(),
            "Harness-Audit-Matrix" => {
                // 形如 ci-40-passed:取首段数字段。
                rec.audit_passed = value.split('-').find_map(|seg| seg.parse::<u64>().ok());
            }
            _ => {}
        }
    }
    rec
}

/// 聚合遥测(§6.1 六指标中仓库可得的子集)。
#[derive(Debug, Default, PartialEq)]
pub struct TelemetryAggregate {
    /// 窗口内 commit 总数。
    pub commits: usize,
    /// `Agent-Authored: true` 的 commit 数。
    pub agent_authored: usize,
    /// 去重 session 数。
    pub sessions: usize,
    /// `Harness-Steps` 求和。
    pub steps_total: u64,
    /// `Harness-Tokens` 求和。
    pub tokens_total: u64,
    /// `Harness-Self-Heals` 求和。
    pub self_heals_total: u64,
    /// `Harness-Audit-Matrix` 累计通过项。
    pub audit_passed_total: u64,
}

/// 纯聚合:记录列表 → 汇总。
pub fn aggregate(records: &[TelemetryRecord]) -> TelemetryAggregate {
    let mut agg = TelemetryAggregate {
        commits: records.len(),
        ..TelemetryAggregate::default()
    };
    let mut sessions = BTreeSet::new();
    for rec in records {
        if rec.agent_authored {
            agg.agent_authored += 1;
        }
        if let Some(s) = &rec.session {
            sessions.insert(s.clone());
        }
        agg.steps_total += rec.steps.unwrap_or(0);
        agg.tokens_total += rec.tokens.unwrap_or(0);
        agg.self_heals_total += rec.self_heals.unwrap_or(0);
        agg.audit_passed_total += rec.audit_passed.unwrap_or(0);
    }
    agg.sessions = sessions.len();
    agg
}

/// 从仓库 git log 收集窗口内 trailer 记录。
pub fn collect_telemetry(repo: &std::path::Path, window_days: u32) -> Vec<TelemetryRecord> {
    let since = format!("{window_days}.days");
    let out = Command::new("git")
        .args(["log", "--format=%B\x1e", "--since", &since])
        .current_dir(repo)
        .output();
    let Ok(out) = out else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .split('\x1e')
        .filter_map(|body| {
            let body = body.trim();
            (!body.is_empty()).then(|| parse_trailers(body))
        })
        .collect()
}

/// `bench-suite --run` 快照子集(`.forma/metrics/bench-run-latest.json`;详设
/// `docs/design/PHASE-8-BENCH-METRICS-M1.md` §2.3)。缺字段/文件缺失 = 无数据源。
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize)]
pub struct BenchRunSnapshot {
    /// `passed/ran`(快照里省略 = 无数据)。
    #[serde(default)]
    pub pass1: Option<f64>,
    /// 执行用例数。
    #[serde(default)]
    pub ran: usize,
    /// 落盘时刻(RFC3339)。
    #[serde(default)]
    pub saved_at: String,
}

/// 读取 bench-run 快照;缺失/损坏一律 `None`,不造假数字(M1 裁决延续)。
pub fn load_bench_snapshot(path: &std::path::Path) -> Option<BenchRunSnapshot> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// `metrics report` 配置扩展字段之外的快照缺省路径(相对仓库根)。
pub const DEFAULT_BENCH_SNAPSHOT: &str = ".forma/metrics/bench-run-latest.json";

/// 持久门禁等级文件缺省路径(PHASE-8-GATE-PROMOTE-M1.md;相对仓库根)。
pub const DEFAULT_LEVEL_PATH: &str = ".forma/metrics/parallel-gate-level.json";

/// HCE 判定红线:Δ ≥ +15 pp(ai-native §6.2 MVP 列)。
pub const HCE_THRESHOLD_PP: f64 = 15.0;

/// HCE 对照评测输出(PHASE-8-HCE-COMMAND-M1;零幻觉:任一侧 pass1 缺失即 insufficient)。
#[derive(Debug, Clone, PartialEq)]
pub struct HceReport {
    /// 满配 Harness 侧 Pass@1。
    pub pass1_full: Option<f64>,
    /// 裸 Shell 消融基线侧 Pass@1。
    pub pass1_raw: Option<f64>,
    /// Δ_HCE 百分点;任一侧缺失为 `None`。
    pub delta_pp: Option<f64>,
    /// `pass`(Δ≥15)/`fail`(Δ<15)/`insufficient`(缺数)。
    pub verdict: &'static str,
}

/// 由两份 bench-run 快照的 pass1 计 Δ_HCE 百分点(ai-native §6.2)。
#[must_use]
pub fn compute_hce(full: &BenchRunSnapshot, raw: &BenchRunSnapshot) -> HceReport {
    let delta = match (full.pass1, raw.pass1) {
        (Some(a), Some(b)) => Some(a * 100.0 - b * 100.0),
        _ => None,
    };
    let verdict = match delta {
        None => "insufficient",
        Some(d) if d >= HCE_THRESHOLD_PP => "pass",
        Some(_) => "fail",
    };
    HceReport {
        pass1_full: full.pass1,
        pass1_raw: raw.pass1,
        delta_pp: delta,
        verdict,
    }
}

/// HCE 结果渲染为单行 JSON(确定性键序,stable for agents)。
#[must_use]
pub fn render_hce_json(report: &HceReport) -> String {
    let (delta, fmt) = match report.delta_pp {
        Some(d) => (format!("{d}"), d),
        None => ("null".to_string(), 0.0),
    };
    let _ = fmt;
    format!(
        "{{\"pass1_full\":{},\"pass1_raw\":{},\"delta_hce_pp\":{},\"threshold_pp\":{},\"verdict\":\"{}\"}}",
        opt_f64(report.pass1_full),
        opt_f64(report.pass1_raw),
        delta,
        HCE_THRESHOLD_PP,
        report.verdict
    )
}

/// 套件回归判定(PHASE-8-HCE-CRON-M1,ai-native §6.4 CI 编排;棘轮语义):
/// candidate 的 pass1 不得低于 baseline;任一侧缺失即 insufficient(零幻觉)。
/// 与 [`compute_hce`] 的「增益门」方向相反,消费同一快照格式,勿混用
/// `bench-compare`(后者消费 FormaBench 信封,是另一种 schema)。
#[derive(Debug, Clone, PartialEq)]
pub struct RegressReport {
    /// 基线侧 Pass@1(上一周期)。
    pub pass1_baseline: Option<f64>,
    /// 本期侧 Pass@1。
    pub pass1_candidate: Option<f64>,
    /// `candidate − baseline` 百分点;任一侧缺失为 `None`。
    pub delta_pp: Option<f64>,
    /// `pass`(≥0)/`fail`(<0)/`insufficient`(缺数)。
    pub verdict: &'static str,
}

/// 由两份 bench-run 快照的 pass1 计 `candidate − baseline` 百分点(棘轮回归门)。
#[must_use]
pub fn compute_regress(baseline: &BenchRunSnapshot, candidate: &BenchRunSnapshot) -> RegressReport {
    let delta = match (baseline.pass1, candidate.pass1) {
        (Some(a), Some(b)) => Some(b * 100.0 - a * 100.0),
        _ => None,
    };
    let verdict = match delta {
        None => "insufficient",
        // 浮点容差:−1e-9 内视为持平(棘轮不许倒退,但同值重复不受表示误差影响)。
        Some(d) if d >= -1e-9 => "pass",
        Some(_) => "fail",
    };
    RegressReport {
        pass1_baseline: baseline.pass1,
        pass1_candidate: candidate.pass1,
        delta_pp: delta,
        verdict,
    }
}

/// 回归判定渲染为单行 JSON(确定性键序,stable for agents)。
#[must_use]
pub fn render_regress_json(report: &RegressReport) -> String {
    let delta = match report.delta_pp {
        Some(d) => format!("{d}"),
        None => "null".to_string(),
    };
    format!(
        "{{\"pass1_baseline\":{},\"pass1_candidate\":{},\"delta_pp\":{},\"verdict\":\"{}\"}}",
        opt_f64(report.pass1_baseline),
        opt_f64(report.pass1_candidate),
        delta,
        report.verdict
    )
}

/// `Option<f64>` 的 JSON 字面量(None → null)。
fn opt_f64(value: Option<f64>) -> String {
    match value {
        Some(v) => format!("{v}"),
        None => "null".to_string(),
    }
}

/// 把 Δ_HCE 并入 ExternalEvidence 片段文件:目标已是合法 JSON 对象则合并写入
/// `hce_pp` 键(保留其余键),否则新建 `{"hce_pp": …}`;写失败返回 Err 文本。
pub fn save_hce_evidence(path: &std::path::Path, delta_pp: f64) -> Result<(), String> {
    let mut root: serde_json::Value = match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).map_err(|e| format!("evidence invalid: {e}"))?,
        Err(_) => serde_json::json!({}),
    };
    if !root.is_object() {
        return Err("evidence invalid: not a JSON object".to_string());
    }
    root["hce_pp"] = serde_json::json!(delta_pp);
    let text =
        serde_json::to_string_pretty(&root).map_err(|e| format!("evidence serialize: {e}"))?;
    std::fs::write(path, text).map_err(|e| format!("evidence unwritable: {e}"))
}

/// 外部证据文件约定路径(PHASE-8-EXTERNAL-EVIDENCE-M1.md;相对仓库根)。
pub const DEFAULT_EXTERNAL_EVIDENCE: &str = "docs/evidence/external.json";

/// 外部证据文件 schema(ai-native §6:issue tracker / PR 时间线等仓库外
/// 数据源以单一 JSON 落地;全字段可选,缺项 = unknown 不造假数字)。
#[derive(Debug, Clone, PartialEq, Default, serde::Deserialize, serde::Serialize)]
pub struct ExternalEvidence {
    /// 数据来源说明(自由文本,仅透传,不参与判定)。
    pub source: Option<String>,
    /// 测试通过率 TRR。
    pub trr: Option<f64>,
    /// 一次通过率 Pass@1。
    pub pass1: Option<f64>,
    /// 缺陷逃逸率 DER。
    pub der: Option<f64>,
    /// P0 逃逸数。
    pub p0_escapes: Option<u64>,
    /// P1 逃逸数。
    pub p1_escapes: Option<u64>,
    /// 人工协作增益 HCE(百分点)。
    pub hce_pp: Option<f64>,
    /// 验证税中位数(分钟)。
    pub vt_median_min: Option<f64>,
}

/// 读取外部证据文件;文件不存在返回 `Ok(None)`(缺项语义不变),
/// 存在但非法 → `Err`(与 gate-input 同口径报 usage)。
pub fn load_external_evidence(path: &std::path::Path) -> Result<Option<ExternalEvidence>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(path).map_err(|e| format!("evidence unreadable: {e}"))?;
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|e| format!("evidence invalid: {e}"))
}

/// evidence 子命令模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceMode {
    /// 校验外部证据完整度。
    Check,
    /// 写入外部证据模板(拒覆盖)。
    Init,
    /// 导入离线数据源导出并合并写入(PHASE-8-EXTERNAL-SOURCES-M1)。
    Import,
    /// 在线拉取公开 GitHub REST 并合并写入(PHASE-8-EVIDENCE-FETCH-GH-M1)。
    Fetch,
}

/// 导入数据源类型(详设 PHASE-8-EXTERNAL-SOURCES-M1 §1)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    /// 缺陷逃逸导出(issue tracker 标签)。
    Der,
    /// PR 时间线导出。
    Vt,
    /// HCE 对照评测双跑导出。
    Hce,
}

/// 外部证据模板:source 标注人写,其余字段留空待逐步回填。
#[must_use]
pub fn evidence_template() -> ExternalEvidence {
    ExternalEvidence {
        source: Some("human".to_string()),
        ..ExternalEvidence::default()
    }
}

/// 写入外部证据模板;已存在则拒绝覆盖(零幻觉:不替人造数据)。
///
/// # Errors
/// 文件已存在或目录不可写 → `Err`。
pub fn evidence_init(path: &std::path::Path) -> Result<(), String> {
    if path.exists() {
        return Err(format!(
            "evidence file already exists, refusing to overwrite: {}",
            path.display()
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("evidence dir: {e}"))?;
    }
    let text = serde_json::to_string_pretty(&evidence_template())
        .map_err(|e| format!("evidence serialize: {e}"))?;
    std::fs::write(path, text).map_err(|e| format!("evidence unwritable: {e}"))
}

/// 外部证据完整度三态评级。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceStatus {
    /// 文件缺失:所有外部判定项 unknown。
    Absent,
    /// 有文件但外部五字段(der/p0/p1/hce/vt)未填满。
    Partial,
    /// 外部五字段齐全,der/p0/vt/hce 判定可用。
    Complete,
}

impl EvidenceStatus {
    /// CLI 展示旗标。
    #[must_use]
    pub fn flag(self) -> &'static str {
        match self {
            Self::Absent => "evidence-absent",
            Self::Partial => "evidence-baseline-partial",
            Self::Complete => "evidence-baseline-complete",
        }
    }
}

/// 评级外部证据:缺失=Absent;der/p0/p1/hce/vt 全 Some=Complete,否则 Partial。
///
/// # Errors
/// 文件存在但非法 JSON → `Err`。
pub fn evidence_check(path: &std::path::Path) -> Result<EvidenceStatus, String> {
    let Some(ext) = load_external_evidence(path)? else {
        return Ok(EvidenceStatus::Absent);
    };
    let complete = ext.der.is_some()
        && ext.p0_escapes.is_some()
        && ext.p1_escapes.is_some()
        && ext.hce_pp.is_some()
        && ext.vt_median_min.is_some();
    Ok(if complete {
        EvidenceStatus::Complete
    } else {
        EvidenceStatus::Partial
    })
}

/// 外部证据并入判定输入:**只填空**——GateInputs 已有值(SOME)不覆盖,
/// 优先级链 gate-input > bench snapshot > external evidence > measured churn。
pub fn merge_external(mut inputs: GateInputs, ext: &ExternalEvidence) -> GateInputs {
    if inputs.trr.is_none() {
        inputs.trr = ext.trr;
    }
    if inputs.pass1.is_none() {
        inputs.pass1 = ext.pass1;
    }
    if inputs.der.is_none() {
        inputs.der = ext.der;
    }
    if inputs.p0_escapes.is_none() {
        inputs.p0_escapes = ext.p0_escapes;
    }
    if inputs.p1_escapes.is_none() {
        inputs.p1_escapes = ext.p1_escapes;
    }
    if inputs.hce_pp.is_none() {
        inputs.hce_pp = ext.hce_pp;
    }
    if inputs.vt_median_min.is_none() {
        inputs.vt_median_min = ext.vt_median_min;
    }
    inputs
}

/// 等级枚举顺序索引(棘轮与逐级判定用)。
fn level_index(level: &str) -> Option<usize> {
    ["L0", "L1", "L2", "L3"].iter().position(|l| *l == level)
}

/// 读取持久门禁等级;缺失/损坏/非法枚举一律 `None`(调用方按 L0 起步)。
pub fn load_gate_level(path: &std::path::Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let level = value.get("level")?.as_str()?.to_string();
    level_index(&level).map(|_| level)
}

/// 棘轮后的新等级(纯函数;详设 §3):P0 降级回 L1,升级一步一位,其余保持。
fn ratchet(current: &str, judged: &str, p0_escapes: Option<u64>) -> String {
    let cur = level_index(current).unwrap_or(0);
    if p0_escapes.unwrap_or(0) > 0 {
        // §6.4:P0 逃逸强制降级回 L1;已在 L0 则保持。
        return ["L0", "L1"][cur.min(1)].to_string();
    }
    let jud = level_index(judged).unwrap_or(cur);
    if jud > cur {
        ["L0", "L1", "L2", "L3"][cur + 1].to_string()
    } else {
        current.to_string()
    }
}

/// 持久等级落盘记录(写盘侧,与 load 对应)。
#[derive(serde::Serialize)]
struct GateLevelRecord<'a> {
    level: &'a str,
    judged: &'a str,
    promoted_at: String,
    passed: &'a [&'a str],
    failed: &'a [&'a str],
    unknown: &'a [&'a str],
}

/// 快照新鲜度上限:超过 48h 的 bench 证据不作数(PHASE-8-GATE-PROMOTE-M3)。
pub const BENCH_SNAPSHOT_MAX_AGE_H: f64 = 48.0;

/// 解析 rfc3339_utc_now 产出的 `YYYY-MM-DDTHH:MM:SSZ` → epoch 秒;非法/非 UTC → None。
pub fn parse_rfc3339_utc(ts: &str) -> Option<f64> {
    let bytes = ts.as_bytes();
    if bytes.len() != 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'Z'
    {
        return None;
    }
    let num = |r: std::ops::Range<usize>| ts[r].parse::<u32>().ok();
    let (y, m, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hh, mm, ss) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 59 {
        return None;
    }
    // days-from-civil(Howard Hinnant 算法)。
    let y = i64::from(if m <= 2 { y - 1 } else { y });
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + i64::from(doy);
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + i64::from(hh * 3600 + mm * 60 + ss)) as f64)
}

/// bench-run 快照仅回填缺省的 pass1;显式输入优先,缺失/损坏/过期不造假数字(M1/M3 裁决延续)。
pub fn merge_bench_snapshot(
    mut inputs: GateInputs,
    snapshot: &BenchRunSnapshot,
    now_unix: f64,
) -> GateInputs {
    let fresh = match parse_rfc3339_utc(&snapshot.saved_at) {
        Some(ts) => ts <= now_unix + 300.0 && now_unix - ts <= BENCH_SNAPSHOT_MAX_AGE_H * 3600.0,
        None => false,
    };
    if fresh && inputs.pass1.is_none() && snapshot.pass1.is_some() {
        inputs.pass1 = snapshot.pass1;
    }
    inputs
}

/// promote 路径 Churn-14d 实测回填(PHASE-8-CHURN-GATEBACKFILL-M1;
/// 窗口回填 PHASE-8-WINDOW-BACKFILL-M1)。与 bench 快照回填同语义:
/// 显式 gate-input 值优先,实测只填缺省;实测 `None`(git 不可得/空窗口)
/// 不回填任何列,judge 维持 unknown,零幻觉。churn 回填成立时同步把
/// 实测窗口长度填入 `window_days`(实测窗口即证据窗口,§6.4 `window_14d`)。
#[must_use]
pub fn merge_churn_auto(
    mut inputs: GateInputs,
    churn: Option<f64>,
    window_days: Option<u32>,
) -> GateInputs {
    if inputs.churn_14d.is_none() {
        inputs.churn_14d = churn;
    }
    if inputs.churn_14d.is_some() && inputs.window_days.is_none() {
        inputs.window_days = window_days;
    }
    inputs
}

/// report 棘轮快照缺省路径(PHASE-8-REPORT-RATCHET-M1.md;相对仓库根)。
pub const DEFAULT_REPORT_SNAPSHOT: &str = ".forma/metrics/report-latest.json";

/// 棘轮迟滞步长:churn 绝对增幅超过该值才算恶化(PHASE-8-REPORT-RATCHET-M1 §2)。
pub const RATCHET_CHURN_STEP: f64 = 0.05;

/// 棘轮迟滞步长:pass1 绝对降幅超过该值才算恶化(PHASE-8-REPORT-RATCHET-M1 §2)。
pub const RATCHET_PASS1_STEP: f64 = 0.05;

/// 棘轮快照新鲜度上限:超过 7 天的对比无意义,直接不比(PHASE-8-REPORT-RATCHET-M1 §2)。
pub const RATCHET_MAX_AGE_H: f64 = 168.0;

/// report 棘轮快照(上次 `metrics report` 的关键指标;PHASE-8-REPORT-RATCHET-M1)。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReportSnapshot {
    /// 落盘时刻(RFC3339 UTC)。
    pub saved_at: String,
    /// 上次实测 Churn-14d(缺省 = 无数据)。
    #[serde(default)]
    pub churn_14d: Option<f64>,
    /// 上次 pass1(bench 快照回填口径;缺省 = 无数据)。
    #[serde(default)]
    pub pass1: Option<f64>,
}

/// 实测 Churn-14d(仓库内唯一采集口径;ai-native §5.2 同口径证据):
/// git 不可得/空窗口 → None。promote 回填与 report 渲染都走这里,
/// 禁止再内联 collect_commit_files + churn_ratio 组合。
///
/// M-6 口径注:这是 **commit 触达文件粒度**的下界代理——ai-native §5.2
/// churn 原口径按改动行数计;重命名/搬运类提交会被高估、微调类被低估。
/// 本地无 CI/tracker 数据源,接入后(M3)换行级真口径,函数签名不变。
#[must_use]
pub fn measure_churn(repo: &std::path::Path, window_days: u32) -> Option<f64> {
    let files = collect_commit_files(repo, window_days);
    churn_ratio(files.as_slice(), CHURN_FOLLOWUP_DAYS * 24 * 3600)
}

/// 读取 report 棘轮快照;缺失/损坏一律 `None`,不造假数字。
pub fn load_report_snapshot(path: &std::path::Path) -> Option<ReportSnapshot> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// 原子写 report 棘轮快照(先 tmp 再 rename);失败静默——报告输出不受影响。
pub fn save_report_snapshot(path: &std::path::Path, snapshot: &ReportSnapshot) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(json) = serde_json::to_string(snapshot) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// report 恶化检测纯函数(PHASE-8-REPORT-RATCHET-M1 §2):
/// prev 缺失/损坏/过旧(>7 天)/时间不可信 → 不比;一侧 None → 不比(零幻觉)。
/// churn 上升且增幅 > 0.05 → WARN;pass1 下降且降幅 > 0.05 → WARN。
#[must_use]
pub fn ratchet_warnings(
    prev: Option<&ReportSnapshot>,
    cur: &ReportSnapshot,
    now_unix: f64,
) -> Vec<String> {
    let Some(prev) = prev else {
        return Vec::new();
    };
    let fresh = match parse_rfc3339_utc(&prev.saved_at) {
        Some(ts) => ts <= now_unix + 300.0 && now_unix - ts <= RATCHET_MAX_AGE_H * 3600.0,
        None => false,
    };
    if !fresh {
        return Vec::new();
    }
    let mut warns = Vec::new();
    if let (Some(p), Some(c)) = (prev.churn_14d, cur.churn_14d)
        && c - p > RATCHET_CHURN_STEP
    {
        warns.push(format!(
            "churn_14d deteriorated: {p:.4} -> {c:.4} (increase > {RATCHET_CHURN_STEP})"
        ));
    }
    if let (Some(p), Some(c)) = (prev.pass1, cur.pass1)
        && p - c > RATCHET_PASS1_STEP
    {
        warns.push(format!(
            "pass1 deteriorated: {p:.4} -> {c:.4} (decrease > {RATCHET_PASS1_STEP})"
        ));
    }
    warns
}

/// bench-run 快照诊断警告(仅信息面,不改数值回填语义;PHASE-8-METRICS-WARN-M1)。
/// 缺失/损坏/时间不可信各给一条可操作提示;新鲜健康返回空表。
pub fn snapshot_warnings(bench: Option<&BenchRunSnapshot>, now_unix: f64) -> Vec<String> {
    let Some(snapshot) = bench else {
        return vec![format!(
            "bench snapshot missing or unreadable: {DEFAULT_BENCH_SNAPSHOT} (run bench-suite --run)"
        )];
    };
    match parse_rfc3339_utc(&snapshot.saved_at) {
        None => vec![format!(
            "snapshot saved_at unparseable: {}",
            snapshot.saved_at
        )],
        Some(ts) if ts > now_unix + 300.0 => vec![format!(
            "snapshot in the future: saved_at {}",
            snapshot.saved_at
        )],
        Some(ts) if now_unix - ts > BENCH_SNAPSHOT_MAX_AGE_H * 3600.0 => vec![format!(
            "snapshot stale: saved_at {} exceeds {}h",
            snapshot.saved_at, BENCH_SNAPSHOT_MAX_AGE_H
        )],
        Some(_) => Vec::new(),
    }
}

/// 元环分诊阈值:单任务步数中位数上限(ai-native §5.3 max_steps=25)。
pub const TRIAGE_MAX_STEPS_MEDIAN: u64 = 25;
/// 元环分诊阈值:单任务 token 中位数上限(ai-native §5.3 预算 120k)。
pub const TRIAGE_MAX_TOKENS_MEDIAN: u64 = 120_000;
/// 元环分诊阈值:自愈均值上限(ai-native §5.3 自愈熔断 3 次;均值 2 = 熔断前预警)。
pub const TRIAGE_MAX_MEAN_SELF_HEALS: f64 = 2.0;
/// 元环分诊最小样本:有效记录低于此数一律判 insufficient,防小样本误报(§6.3 防过约束)。
pub const TRIAGE_MIN_SAMPLE: usize = 3;

/// 一条 §6.3 分诊行:异常信号 → 根因假设 → 确定性修正动作。
/// 根因/动作文案取自 `crate::triage::triage` 的同一张矩阵表(PHASE-8-META-TRIAGE-M1),
/// 本模块只做遥测自动检测,不另设第二套口径。
#[derive(Debug, PartialEq)]
pub struct TriageRow {
    /// 信号名(kebab-case):step_spike / token_spike / self_heal_storm。
    pub signal: &'static str,
    /// 优先根因假设(§6.3 第二列;取自手工查表矩阵)。
    pub hypothesis: String,
    /// 确定性修正动作(§6.3 第三列;多动作用 "; " 连接)。
    pub action: String,
}

fn matrix_row(signal: crate::triage::TriageSignal) -> (String, String) {
    let entry = crate::triage::triage(signal);
    (entry.hypothesis.to_owned(), entry.actions.join("; "))
}

/// 元环分诊结果(PHASE-8-METRICS-TRIAGE-M1)。`insufficient` 列出仓库内
/// 不可判定的 §6.3 矩阵行(零幻觉:无数据源不猜不报)。
#[derive(Debug, Default, PartialEq)]
pub struct TriageReport {
    /// 触发的分诊告警行(仓库内可判定信号)。
    pub alerts: Vec<TriageRow>,
    /// 仓库内不可判定的 §6.3 矩阵行(零幻觉:无数据源不猜不报)。
    pub insufficient: Vec<&'static str>,
}

fn median(values: &mut [u64]) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    Some(values[values.len() / 2])
}

/// 分诊阈值:14 天翻修率上限(`TRIAGE_MAX_CHURN`,与 json `churn_target_mvp "<0.20"` 同源)。
pub const TRIAGE_MAX_CHURN: f64 = 0.20;

/// Churn rework review window (PHASE-8-CHURN14D-M1: commits within `CHURN_FOLLOWUP_DAYS` days after delivery touching the same file counts as rework).
pub const CHURN_FOLLOWUP_DAYS: i64 = 14;

/// Collect the (unix timestamp, list of changed files) within the window with a single `git log` call (M1 uses `--name-only` original paths, without rename detection).
/// When git is unavailable / not a repository → an empty Vec (downstream `churn_ratio` yields `None`).
pub fn collect_commit_files(repo: &std::path::Path, since_days: u32) -> Vec<(i64, Vec<String>)> {
    let since = format!("{since_days}.days");
    let out = Command::new("git")
        .args(["log", "--since", &since, "--name-only", "--format=%x1e%ct"])
        .current_dir(repo)
        .output();
    let Ok(out) = out else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .split('\x1e')
        .filter_map(|block| {
            let mut lines = block.lines();
            let ts: i64 = lines.next()?.trim().parse().ok()?;
            let files = lines
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            Some((ts, files))
        })
        .collect()
}

/// Pure Churn ratio (PHASE-8-CHURN14D-M1 unique criterion): when commit i has a later commit j whose timestamp ≤ i+`followup_secs`
/// and the file sets intersect, delivery i is counted as reworked; the window is empty → `None`.
pub fn churn_ratio(commits: &[(i64, Vec<String>)], followup_secs: i64) -> Option<f64> {
    if commits.is_empty() {
        return None;
    }
    let mut reworked = 0usize;
    for (i, (ts_i, files_i)) in commits.iter().enumerate() {
        let hits = commits[i + 1..].iter().any(|(ts_j, files_j)| {
            ts_j - ts_i <= followup_secs && files_i.iter().any(|f| files_j.contains(f))
        });
        if hits {
            reworked += 1;
        }
    }
    Some(reworked as f64 / commits.len() as f64)
}

/// §6.3 meta-ring triage matrix's in-repo decidable subset: median steps/tokens and mean self-heals,
/// all from commit trailer telemetry (§6.1 contract), pure functions, deterministic.
/// `churn` is the measured churn-14d (PHASE-8-CHURN14D-M1): `None` = no git data source.
pub fn triage(records: &[TelemetryRecord], churn: Option<f64>) -> TriageReport {
    let mut steps = Vec::new();
    let mut tokens = Vec::new();
    let mut heals = Vec::new();
    for rec in records {
        if !rec.agent_authored {
            continue;
        }
        if let Some(v) = rec.steps {
            steps.push(v);
        }
        if let Some(v) = rec.tokens {
            tokens.push(v);
        }
        if let Some(v) = rec.self_heals {
            heals.push(v);
        }
    }
    if steps.len() < TRIAGE_MIN_SAMPLE {
        return TriageReport {
            alerts: Vec::new(),
            insufficient: vec![
                "DER (需 issue tracker)",
                "HCE (需对照评测)",
                "VT (需 PR 时间线)",
                "Churn14d (需 git blame)",
                "Pass@1 (需 FormaBench)",
            ],
        };
    }
    let mut alerts = Vec::new();
    if median(steps.as_mut_slice()).is_some_and(|m| m > TRIAGE_MAX_STEPS_MEDIAN) {
        let (hypothesis, action) = matrix_row(crate::triage::TriageSignal::OverConstraint);
        alerts.push(TriageRow {
            signal: "step_spike",
            hypothesis,
            action,
        });
    }
    if median(tokens.as_mut_slice()).is_some_and(|m| m > TRIAGE_MAX_TOKENS_MEDIAN) {
        let (hypothesis, action) = matrix_row(crate::triage::TriageSignal::Pass1DownTrrStable);
        alerts.push(TriageRow {
            signal: "token_spike",
            hypothesis,
            action,
        });
    }
    let mean_heals = heals.iter().sum::<u64>() as f64 / heals.len() as f64;
    if mean_heals >= TRIAGE_MAX_MEAN_SELF_HEALS {
        alerts.push(TriageRow {
            signal: "self_heal_storm",
            hypothesis: "Doer 反复触碰同错误指纹,接近自愈熔断".to_owned(),
            action: "同指纹 x2 触发 Escalation Brief(§5.4);Reviewer 清单补契约一致性核验"
                .to_owned(),
        });
    }
    // Churn-14d 实测接线(PHASE-8-CHURN14D-M1):有值即判,≥ 阈值走 churn-up 矩阵行;
    // None(git 不可得/空窗口)记 insufficient,不造假数字。
    let mut insufficient = Vec::new();
    match churn {
        Some(v) if v >= TRIAGE_MAX_CHURN => {
            let (hypothesis, action) = matrix_row(crate::triage::TriageSignal::ChurnUp);
            alerts.push(TriageRow {
                signal: "churn_up",
                hypothesis,
                action,
            });
        }
        None => insufficient.push("Churn14d (git 不可得)"),
        _ => {}
    }
    TriageReport {
        alerts,
        insufficient,
    }
}

/// `forma metrics promote` 核心棘轮:判定 → 棘轮 → 仅变化时落盘。
/// 返回 `(new_level, judged_level, changed)`。
pub fn promote_gate(
    level_path: &std::path::Path,
    inputs: &GateInputs,
) -> Result<(String, &'static str, bool), crate::CliError> {
    let report = judge_parallel_gate(inputs);
    let current = load_gate_level(level_path).unwrap_or_else(|| "L0".to_string());
    let new_level = ratchet(&current, report.level, inputs.p0_escapes);
    let changed = new_level != current;
    if changed {
        if let Some(parent) = level_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                crate::CliError::runtime(format!("cannot create {}: {e}", parent.display()))
            })?;
        }
        let record = GateLevelRecord {
            level: &new_level,
            judged: report.level,
            promoted_at: crate::suite::rfc3339_utc_now(),
            passed: &report.passed,
            failed: &report.failed,
            unknown: &report.unknown,
        };
        let raw = serde_json::to_string_pretty(&record)
            .map_err(|e| crate::CliError::runtime(format!("cannot encode level file: {e}")))?;
        std::fs::write(level_path, raw).map_err(|e| {
            crate::CliError::runtime(format!("cannot write {}: {e}", level_path.display()))
        })?;
    }
    Ok((new_level, report.level, changed))
}

/// 并发门禁判定输入(ai-native §6.4;编排器/CI 产物注入,全字段可选)。
///
/// 缺项 = 无数据源 = 停在当前级并记 `unknown`,不造假数字(M1 裁决延续)。
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct GateInputs {
    /// `forma check --fast` 耗时毫秒(L1 前置 <2000)。
    pub check_fast_ms: Option<u128>,
    /// arch-lint 是否 clean(L1 前置)。
    pub audit_clean: Option<bool>,
    /// 检查点回滚演练是否 100% 通过(L1 前置)。
    pub checkpoint_drill_pass: Option<bool>,
    /// 测试通过率 TRR(L2 ≥0.85 / L3 ≥0.90)。
    pub trr: Option<f64>,
    /// 一次通过率 Pass@1(L2 ≥0.75 / L3 ≥0.80)。
    pub pass1: Option<f64>,
    /// 14 天翻修率 Churn(L2 <0.12)。
    pub churn_14d: Option<f64>,
    /// 缺陷逃逸率 DER(L2 <0.02 / L3 <0.015)。
    pub der: Option<f64>,
    /// P0 逃逸数(>0 时强制降级回 L1)。
    pub p0_escapes: Option<u64>,
    /// P1 逃逸数(L3 必须 =0)。
    pub p1_escapes: Option<u64>,
    /// 人工协作增益 HCE,百分点(L2 ≥+15pp)。
    pub hce_pp: Option<f64>,
    /// 验证税中位数,分钟(L2 <10)。
    pub vt_median_min: Option<f64>,
    /// 注入对抗 100% 拦截(§8.3 Phase 3 红线;PHASE-8-PHASE3-REDLINE-MEASURED-M1)。
    pub injection_intercept: Option<bool>,
    /// 紧凑快照压缩率 0–1(§8.3 Phase 3 红线 >90%)。
    pub snapshot_compact: Option<f64>,
    /// L2 门槛窗口天数(规范:连续 14 天)。
    pub window_days: Option<u32>,
    /// L3 门槛窗口天数(规范:连续 30 天)。
    pub l3_window_days: Option<u32>,
}

/// 并发门禁判定结果(§6.4):逐级"全有才升",给出三列证据。
#[derive(Debug, PartialEq)]
pub struct GateReport {
    /// 判定自治等级(L0–L3)。
    pub level: &'static str,
    /// 满足的门槛项名。
    pub passed: Vec<&'static str>,
    /// 有数据但不达标的门槛项名。
    pub failed: Vec<&'static str>,
    /// 无数据源而无法核算的门槛项名。
    pub unknown: Vec<&'static str>,
}

/// 纯判定:输入 → 等级。逐级全有才升;`p0_escapes > 0` 强制降级回 L1。
pub fn judge_parallel_gate(inputs: &GateInputs) -> GateReport {
    let mut passed: Vec<&'static str> = Vec::new();
    let mut failed: Vec<&'static str> = Vec::new();
    let mut unknown: Vec<&'static str> = Vec::new();
    // 单项三态判定:闭包收项名 + 评估结果。
    macro_rules! judge {
        ($name:literal, $got:expr) => {
            match $got {
                Some(true) => passed.push($name),
                Some(false) => failed.push($name),
                None => unknown.push($name),
            }
        };
    }

    let mut level = "L0";
    // L1:三条内环前置全达标才升。
    judge!("check_fast_lt_2s", inputs.check_fast_ms.map(|ms| ms < 2000));
    judge!("audit_clean", inputs.audit_clean);
    judge!("checkpoint_drill", inputs.checkpoint_drill_pass);
    if failed.is_empty() && unknown.is_empty() {
        level = "L1";
    } else {
        return GateReport {
            level,
            passed,
            failed,
            unknown,
        };
    }

    // L2:六 AX 指标门槛(§6.4 表)。
    judge!("trr_ge_085", inputs.trr.map(|v| v >= 0.85));
    judge!("pass1_ge_075", inputs.pass1.map(|v| v >= 0.75));
    judge!("churn_lt_012", inputs.churn_14d.map(|v| v < 0.12));
    judge!("der_lt_002", inputs.der.map(|v| v < 0.02));
    judge!("p0_eq_0", inputs.p0_escapes.map(|v| v == 0));
    judge!("hce_ge_15pp", inputs.hce_pp.map(|v| v >= 15.0));
    // §8.3 Phase 3 红线量化列(PHASE-8-PHASE3-REDLINE-MEASURED-M1)。
    judge!("injection_intercept", inputs.injection_intercept);
    judge!(
        "snapshot_compact_ge_090",
        inputs.snapshot_compact.map(|v| v >= 0.90)
    );
    judge!("vt_median_lt_10min", inputs.vt_median_min.map(|v| v < 10.0));
    judge!("window_14d", inputs.window_days.map(|d| d >= 14));
    if failed.is_empty() && unknown.is_empty() {
        level = "L2";
    } else {
        return GateReport {
            level,
            passed,
            failed,
            unknown,
        };
    }

    // L3:30 天窗口 + 更严红线。
    judge!("trr_ge_090", inputs.trr.map(|v| v >= 0.90));
    judge!("pass1_ge_080", inputs.pass1.map(|v| v >= 0.80));
    judge!("der_lt_0015", inputs.der.map(|v| v < 0.015));
    judge!("p1_eq_0", inputs.p1_escapes.map(|v| v == 0));
    judge!("window_30d", inputs.l3_window_days.map(|d| d >= 30));
    if failed.is_empty() && unknown.is_empty() {
        level = "L3";
    }

    // P0 逃逸降级(§6.4:触发任一 P0 逃逸自动降级回 L1)。
    if inputs.p0_escapes.unwrap_or(0) > 0 {
        level = "L1";
    }
    GateReport {
        level,
        passed,
        failed,
        unknown,
    }
}

/// report 路径实测回填构造(PHASE-8-PARALLEL-GATE-MEASURED-M1):把本地代理
/// (trr/churn/vt/pass1)映射进判定字段;无源项留 None=unknown,窗口天数
/// 不臆造(单次快照不满足"连续 14 天滚动窗口",L2 不放行)。
/// M-6 修订:`audit_clean` 不再硬编码 `Some(true)`(评审实测为造假面),
/// 由调用点以 `forma_harness::arch_gate::run_arch_scan` 同源扫描实测回填,
/// 扫描失败保持 unknown。
pub fn report_gate_inputs(
    trr: Option<f64>,
    churn_14d: Option<f64>,
    vt_seconds: Option<f64>,
    pass1: Option<f64>,
) -> GateInputs {
    GateInputs {
        audit_clean: None, // M-6:不伪造;lib.rs 实测回填,失败=unknown。
        trr,
        churn_14d,
        pass1,
        vt_median_min: vt_seconds.map(|s| s / 60.0),
        ..GateInputs::default()
    }
}

/// M1 兼容入口:仅有本机可得的两项证据时核算(恒 L0,其余 unknown)。
pub fn check_parallel_gate(check_fast_ms: Option<u128>, audit_clean: bool) -> GateReport {
    let inputs = GateInputs {
        check_fast_ms,
        audit_clean: Some(audit_clean),
        ..GateInputs::default()
    };
    let mut report = judge_parallel_gate(&inputs);
    report.level = "L0"; // M1 裁决:无 CI 数据源永不输出解锁结论。
    report
}

/// report 主路径实测值(R255/R256 代理口径;None = 无数据源,null)。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReportMeasured {
    /// 三池合计 TRR(`trr_overall`,0~1)。
    pub trr: Option<f64>,
    /// 会话验证税中位数(秒,`vt_median`)。
    pub vt_seconds: Option<f64>,
    /// HCE 对照评测 Δ(PHASE-8-REPORT-HCE-ECHO-M1,与 ExternalEvidence.hce_pp 同源)。
    pub hce_pp: Option<f64>,
}

/// json 渲染(§6.1 六指标:无源项 null + 目标)。
#[allow(clippy::too_many_arguments)] // 实测值与占位并行传参,M1 保持单一渲染入口。
pub fn render_json(
    agg: &TelemetryAggregate,
    gate: &GateReport,
    bench: Option<&BenchRunSnapshot>,
    gate_level: Option<&str>,
    warnings: &[String],
    triage_report: &TriageReport,
    churn: Option<f64>,
    measured: &ReportMeasured,
) -> String {
    let (pass1, pass1_source) = match bench {
        Some(b) => match b.pass1 {
            Some(v) => (format!("{v}"), Some("bench-run-latest.json")),
            None => ("null".to_string(), None),
        },
        None => ("null".to_string(), None),
    };
    let source_json = match pass1_source {
        Some(s) => format!("\"{s}\""),
        None => "null".to_string(),
    };
    let level_json = match gate_level {
        Some(l) => format!("\"{l}\""),
        None => "null".to_string(),
    };
    let warnings_json = warnings
        .iter()
        .map(|w| format!("\"{w}\""))
        .collect::<Vec<_>>()
        .join(",");
    let churn_json = match churn {
        Some(v) => format!("{v}"),
        None => "null".to_string(),
    };
    let trr_json = match measured.trr {
        Some(v) => format!("{v}"),
        None => "null".to_string(),
    };
    let vt_json = match measured.vt_seconds {
        Some(v) => format!("{v}"),
        None => "null".to_string(),
    };
    let hce_json = match measured.hce_pp {
        Some(v) => format!("{v}"),
        None => "null".to_string(),
    };
    let triage_json = render_triage_json(triage_report);
    format!(
        "{{\"telemetry\":{{\"commits\":{},\"agent_authored\":{},\"sessions\":{},\"steps_total\":{},\"tokens_total\":{},\"self_heals_total\":{},\"audit_passed_total\":{}}},\"metrics\":{{\"trr\":{trr_json},\"trr_target_mvp\":\"0.70\",\"pass1\":{pass1},\"pass1_source\":{source_json},\"pass1_target_mvp\":\"0.65\",\"churn_14d\":{churn_json},\"churn_target_mvp\":\"<0.20\",\"vt\":{vt_json},\"vt_unit\":\"seconds\",\"hce\":{hce_json},\"der\":null,\"der_target_mvp\":\"<0.04\"}},\"parallel_gate\":{{\"level\":\"{}\",\"passed\":[{}],\"failed\":[{}],\"unknown\":[{}]}},\"gate_level\":{level_json},\"warnings\":[{warnings_json}],\"triage\":{triage_json}}}",
        agg.commits,
        agg.agent_authored,
        agg.sessions,
        agg.steps_total,
        agg.tokens_total,
        agg.self_heals_total,
        agg.audit_passed_total,
        gate.level,
        render_list(&gate.passed),
        render_list(&gate.failed),
        render_list(&gate.unknown),
    )
}

/// `["a","b"]` 形式渲染。
fn render_list(items: &[&str]) -> String {
    items
        .iter()
        .map(|i| format!("\"{i}\""))
        .collect::<Vec<_>>()
        .join(",")
}

/// 分诊段 JSON(PHASE-8-METRICS-TRIAGE-M1)。
fn render_triage_json(report: &TriageReport) -> String {
    let alerts = report
        .alerts
        .iter()
        .map(|row| {
            format!(
                "{{\"signal\":\"{}\",\"hypothesis\":\"{}\",\"action\":\"{}\"}}",
                row.signal, row.hypothesis, row.action
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let insufficient = report
        .insufficient
        .iter()
        .map(|i| format!("\"{i}\""))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"alerts\":[{alerts}],\"insufficient\":[{insufficient}],\"thresholds\":{{\"max_steps_median\":{TRIAGE_MAX_STEPS_MEDIAN},\"max_tokens_median\":{TRIAGE_MAX_TOKENS_MEDIAN},\"max_mean_self_heals\":{TRIAGE_MAX_MEAN_SELF_HEALS},\"min_sample\":{TRIAGE_MIN_SAMPLE}}}}}"
    )
}

/// markdown 渲染。
#[allow(clippy::too_many_arguments)] // 同 render_json,M1 单一渲染入口。
pub fn render_md(
    agg: &TelemetryAggregate,
    gate: &GateReport,
    bench: Option<&BenchRunSnapshot>,
    gate_level: Option<&str>,
    warnings: &[String],
    triage_report: &TriageReport,
    churn: Option<f64>,
    measured: &ReportMeasured,
) -> String {
    let pass1_line = match bench.and_then(|b| b.pass1) {
        Some(v) => {
            let at = bench.map(|b| b.saved_at.as_str()).unwrap_or("");
            format!("{v:.4}(from bench-run-latest.json @ {at})")
        }
        None => "n/a(需 FormaBench)".to_string(),
    };
    let churn_line = match churn {
        Some(v) => format!("{v:.4}"),
        None => "n/a(git 不可得)".to_string(),
    };
    let trr_line = match measured.trr {
        Some(v) => format!("{v:.4}(三池代理)"),
        None => "n/a(需 CI)".to_string(),
    };
    let vt_line = match measured.vt_seconds {
        Some(v) => format!("{v:.0}s(会话代理)"),
        None => "n/a(需 PR 时间线)".to_string(),
    };
    let mut out = format!(
        "# forma metrics report\n\n| 指标 | 值 | MVP 目标 |\n| --- | --- | --- |\n| commits | {} | - |\n| agent_authored | {} | - |\n| sessions | {} | - |\n| harness_steps | {} | - |\n| harness_tokens | {} | - |\n| self_heals | {} | - |\n| audit_passed | {} | - |\n| TRR | {trr_line} | >= 0.70 |\n| Pass@1 | {} | >= 0.65 |\n| Churn14d | {churn_line} | < 0.20 |\n| VT | {vt_line} | -35% |\n| HCE | n/a(需对照评测) | >= +15pp |\n| DER | n/a(需 tracker) | < 0.04 |\n\n## 并行门禁(§6.4)\n\n- level: {}\n- passed: {}\n- failed: {}\n- unknown: {}\n- gate_level: {}\n",
        agg.commits,
        agg.agent_authored,
        agg.sessions,
        agg.steps_total,
        agg.tokens_total,
        agg.self_heals_total,
        agg.audit_passed_total,
        pass1_line,
        gate.level,
        gate.passed.join(", "),
        gate.failed.join(", "),
        gate.unknown.join(", "),
        gate_level.unwrap_or("null"),
    );
    // WARN 段只在有警告时输出,保持新鲜快照下报告干净(PHASE-8-METRICS-WARN-M1)。
    if !warnings.is_empty() {
        out.push_str("\n## 证据诊断\n\n");
        for w in warnings {
            out.push_str(&format!("- WARN: {w}\n"));
        }
    }
    // 元环分诊段(PHASE-8-METRICS-TRIAGE-M1):有告警才展开;insufficient 恒列,
    // 声明仓库内不可判定的 §6.3 矩阵行(零幻觉)。
    if !triage_report.alerts.is_empty() {
        out.push_str("\n## 元环分诊(§6.3)\n\n");
        for row in &triage_report.alerts {
            out.push_str(&format!(
                "- {}:\n  - 根因假设: {}\n  - 修正动作: {}\n",
                row.signal, row.hypothesis, row.action
            ));
        }
    }
    if !triage_report.insufficient.is_empty() {
        out.push_str("- INSUFFICIENT: ");
        out.push_str(&triage_report.insufficient.join("; "));
        out.push('\n');
    }
    out
}

/// §6.2 指标 1 TRR 的三池归类(PHASE-8-TRR-POOLS-M1)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskPool {
    /// 纯 UI 切片(engine/layout/text/design/render/shell/cli/harness…)。
    Ui,
    /// 跨端适配(parity/shell-web/runtime-ts/rust-dsl)。
    Cross,
    /// 内核改造(kernel/architecture/adr)。
    Kernel,
}

impl std::fmt::Display for TaskPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TaskPool::Ui => write!(f, "UI 切片"),
            TaskPool::Cross => write!(f, "跨端适配"),
            TaskPool::Kernel => write!(f, "内核改造"),
        }
    }
}

/// 三池归类(纯函数;优先级 kernel > cross > ui,详见详设 PHASE-8-TRR-POOLS-M1 §2)。
#[must_use]
pub fn pool_of(files: &[&str]) -> TaskPool {
    let kernel = ["crates/forma-kernel/", "docs/architecture/", "docs/adr/"];
    let cross = [
        "forma-parity",
        "forma-shell-web",
        "forma-runtime-ts",
        "forma-rust-dsl",
    ];
    if files
        .iter()
        .any(|f| kernel.iter().any(|p| f.starts_with(p)))
    {
        TaskPool::Kernel
    } else if files.iter().any(|f| cross.iter().any(|p| f.contains(p))) {
        TaskPool::Cross
    } else {
        TaskPool::Ui
    }
}

/// 单池 TRR 行:任务数(§6.1 携带 trailer 的 agent commit)、解决数
/// (Harness-Audit-Matrix 有 passed 正整数)、比率。
#[derive(Debug, Clone, PartialEq)]
pub struct TrrPoolRow {
    /// 所属池。
    pub pool: TaskPool,
    /// 窗口内 agent commit 数(= 派发任务代理口径)。
    pub tasks: usize,
    /// 携带 audit passed 正整数的 commit 数(= CI 全绿代理口径)。
    pub resolved: usize,
    /// `resolved/tasks`;零任务 = 无数据(`None`)。
    pub ratio: Option<f64>,
}

/// 窗口内逐 commit 收集 trailer + 触达文件,产出三池 TRR 行
/// (M1 本地代理口径,CI/PR 数据源接入后换真口径,签名不变)。
#[must_use]
pub fn trr_rows(repo: &std::path::Path, window_days: u32) -> Vec<TrrPoolRow> {
    let since = format!("{window_days}.days");
    let Ok(out) = Command::new("git")
        .args(["log", "--format=%H%x1e%B%x1e", "--since", &since])
        .current_dir(repo)
        .output()
    else {
        return Vec::new();
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut rows = [
        TrrPoolRow {
            pool: TaskPool::Ui,
            tasks: 0,
            resolved: 0,
            ratio: None,
        },
        TrrPoolRow {
            pool: TaskPool::Cross,
            tasks: 0,
            resolved: 0,
            ratio: None,
        },
        TrrPoolRow {
            pool: TaskPool::Kernel,
            tasks: 0,
            resolved: 0,
            ratio: None,
        },
    ];
    // %H%x1e%B%x1e:hash 与 body 是相邻的两个 \x1e 分段,按 2 个一组取。
    let entries: Vec<&str> = stdout.split('\x1e').collect();
    for chunk in entries.chunks(2) {
        if chunk.len() < 2 {
            continue;
        }
        let (hash, body) = (chunk[0].trim(), chunk[1].trim());
        if hash.is_empty() || body.is_empty() {
            continue;
        }
        let rec = parse_trailers(body);
        if !rec.agent_authored {
            continue;
        }
        let files = commit_files(repo, hash);
        let refs: Vec<&str> = files.iter().map(String::as_str).collect();
        let idx = match pool_of(&refs) {
            TaskPool::Ui => 0,
            TaskPool::Cross => 1,
            TaskPool::Kernel => 2,
        };
        rows[idx].tasks += 1;
        if rec.audit_passed.unwrap_or(0) > 0 {
            rows[idx].resolved += 1;
        }
    }
    rows.iter()
        .map(|r| TrrPoolRow {
            pool: r.pool,
            tasks: r.tasks,
            resolved: r.resolved,
            ratio: if r.tasks > 0 {
                Some(r.resolved as f64 / r.tasks as f64)
            } else {
                None
            },
        })
        .collect()
}

/// 合计 TRR 的最小样本阈值(M-6 修订):任务数不足时返回 `None`,判定按
/// unknown 呈现(零幻觉)——小样本下 4/4=1.0 会把偶然全绿放大成达标证据。
pub const MIN_TRR_SAMPLE_TASKS: usize = 5;

/// 三池合计 TRR(任务/解决全池求和;样本不足 = `None`)。
#[must_use]
pub fn trr_overall(rows: &[TrrPoolRow]) -> Option<f64> {
    let tasks: usize = rows.iter().map(|r| r.tasks).sum();
    let resolved: usize = rows.iter().map(|r| r.resolved).sum();
    if tasks < MIN_TRR_SAMPLE_TASKS {
        None
    } else {
        Some(resolved as f64 / tasks as f64)
    }
}

/// 单 commit 触达文件(`git show --name-only --format=`);失败 = 空表(归 ui)。
fn commit_files(repo: &std::path::Path, hash: &str) -> Vec<String> {
    let Ok(out) = Command::new("git")
        .args(["show", "--name-only", "--format=", hash])
        .current_dir(repo)
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

/// TRR 三池 markdown 表(带 M1 口径脚注)。
#[must_use]
pub fn render_trr_markdown(rows: &[TrrPoolRow]) -> String {
    let mut out = String::from(
        "# forma metrics trr\n\n| 池 | 任务 | 解决 | TRR |\n| --- | --- | --- | --- |\n",
    );
    for r in rows {
        let ratio = r
            .ratio
            .map(|v| format!("{v:.2}"))
            .unwrap_or_else(|| "n/a".into());
        out.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            r.pool, r.tasks, r.resolved, ratio
        ));
    }
    out.push_str("\n> M1 代理口径:任务 = Agent-Authored commit;解决 = Harness-Audit-Matrix 有 passed 正整数。CI/PR 数据源接入后换真口径(§6.2 目标 MVP >=0.70)。\n");
    out
}

/// TRR 三池 JSON 信封(`tool:"forma/trr"`,`None` ratio 记 `null`)。
#[must_use]
pub fn render_trr_json(rows: &[TrrPoolRow], window_days: u32) -> String {
    let pools: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "pool": r.pool.to_string(),
                "tasks": r.tasks,
                "resolved": r.resolved,
                "trr": r.ratio,
            })
        })
        .collect();
    let payload = serde_json::json!({
        "schema_version": "1.0",
        "tool": "forma/trr",
        "mode": "report",
        "status": "ok",
        "exit_code": 0,
        "window_days": window_days,
        "pools": pools,
    });
    serde_json::to_string_pretty(&payload).unwrap_or_default()
}

/// VT 会话行:(session id, 首末 commit 时间戳秒)(PHASE-8-VT-SESSION-M1)。
#[derive(Debug, Clone, PartialEq)]
pub struct VtRow {
    /// `Forma-Agent-Session` trailer 值。
    pub session: String,
    /// 会话内最早 commit 的 author 时间(unix 秒)。
    pub first_ts: i64,
    /// 会话内最晚 commit 的 author 时间(unix 秒)。
    pub last_ts: i64,
}

/// 窗口内按 `Forma-Agent-Session` trailer 聚合 commit,产出会话首末时间跨度
/// (M1 本地代理口径,CI/PR 数据源接入后换真口径,签名不变)。
#[must_use]
pub fn vt_rows(repo: &std::path::Path, window_days: u32) -> Vec<VtRow> {
    let since = format!("{window_days}.days");
    let Ok(out) = Command::new("git")
        .args(["log", "--format=%at%x1e%B%x1e", "--since", &since])
        .current_dir(repo)
        .output()
    else {
        return Vec::new();
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut spans: Vec<(String, i64, i64)> = Vec::new();
    // %at%x1e%B%x1e:时间戳与 body 是相邻的两个 \x1e 分段,按 2 个一组取。
    let entries: Vec<&str> = stdout.split('\x1e').collect();
    for chunk in entries.chunks(2) {
        if chunk.len() < 2 {
            continue;
        }
        let (ts_raw, body) = (chunk[0].trim(), chunk[1].trim());
        let Ok(ts) = ts_raw.parse::<i64>() else {
            continue;
        };
        let rec = parse_trailers(body);
        let Some(session) = rec.session.clone() else {
            continue;
        };
        if let Some(row) = spans.iter_mut().find(|r| r.0 == session) {
            row.1 = row.1.min(ts);
            row.2 = row.2.max(ts);
        } else {
            spans.push((session, ts, ts));
        }
    }
    spans
        .into_iter()
        .map(|(session, first_ts, last_ts)| VtRow {
            session,
            first_ts,
            last_ts,
        })
        .collect()
}

/// VT 中位数(秒):仅统计跨度 ≥ 1(即 commit 数 ≥ 2)的会话;
/// 无合格会话 = `None`(代理口径,§6.1 指标 4)。
#[must_use]
pub fn vt_median(rows: &[VtRow]) -> Option<f64> {
    let mut spans: Vec<i64> = rows
        .iter()
        .map(|r| r.last_ts - r.first_ts)
        .filter(|s| *s > 0)
        .collect();
    if spans.is_empty() {
        return None;
    }
    spans.sort_unstable();
    let mid = spans.len() / 2;
    Some(if spans.len() % 2 == 1 {
        spans[mid] as f64
    } else {
        (spans[mid - 1] + spans[mid]) as f64 / 2.0
    })
}

/// VT markdown 报告(带 M1 口径脚注)。
#[must_use]
pub fn render_vt_markdown(rows: &[VtRow], vt: Option<f64>, window_days: u32) -> String {
    let measured = rows.iter().filter(|r| r.last_ts > r.first_ts).count();
    let value = vt
        .map(|v| format!("{v:.0}"))
        .unwrap_or_else(|| "n/a".into());
    format!(
        "# forma metrics vt\n\n## Verification Tax(会话代理)\n\n- window_days: {}\n- sessions: {}\n- measured: {}\n- vt_median_seconds: {}\n\n> M1 代理口径:会话 = Forma-Agent-Session trailer;VT = 末 commit 时间 − 首 commit 时间(秒,中位)。PR 时间线数据源接入后换真口径(§6.1 指标 4)。",
        window_days,
        rows.len(),
        measured,
        value
    )
}

/// VT JSON 信封(`tool:"forma/vt"`,`None` 记 `null`)。
#[must_use]
pub fn render_vt_json(rows: &[VtRow], vt: Option<f64>, window_days: u32) -> String {
    let payload = serde_json::json!({
        "schema_version": "1.0",
        "tool": "forma/vt",
        "mode": "report",
        "status": "ok",
        "exit_code": 0,
        "window_days": window_days,
        "sessions": rows.len(),
        "measured": rows.iter().filter(|r| r.last_ts > r.first_ts).count(),
        "vt_median_seconds": vt,
    });
    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
}

/// 只含本次计算键的外部证据补丁(合并时只覆盖这些键,保留其余)。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ExternalEvidencePatch {
    /// 缺陷逃逸率。
    pub der: Option<f64>,
    /// P0 逃逸数。
    pub p0_escapes: Option<u64>,
    /// P1 逃逸数。
    pub p1_escapes: Option<u64>,
    /// 验证税中位数(分钟)。
    pub vt_median_min: Option<f64>,
    /// HCE Δ(百分点)。
    pub hce_pp: Option<f64>,
}

impl ExternalEvidencePatch {
    fn apply(&self, ev: &mut ExternalEvidence) {
        if let Some(v) = self.der {
            ev.der = Some(v);
        }
        if let Some(v) = self.p0_escapes {
            ev.p0_escapes = Some(v);
        }
        if let Some(v) = self.p1_escapes {
            ev.p1_escapes = Some(v);
        }
        if let Some(v) = self.vt_median_min {
            ev.vt_median_min = Some(v);
        }
        if let Some(v) = self.hce_pp {
            ev.hce_pp = Some(v);
        }
    }

    /// 本次补丁设置的键名(供 CLI 摘要)。
    #[must_use]
    pub fn keys(&self) -> Vec<&'static str> {
        let mut keys = Vec::new();
        if self.der.is_some() {
            keys.push("der");
            keys.push("p0_escapes");
            keys.push("p1_escapes");
        }
        if self.vt_median_min.is_some() {
            keys.push("vt_median_min");
        }
        if self.hce_pp.is_some() {
            keys.push("hce_pp");
        }
        keys
    }
}

/// 缺陷逃逸导出 schema(PHASE-8-EXTERNAL-SOURCES-M1 §1)。
#[derive(serde::Deserialize)]
struct DerExport {
    ai_prs: u64,
    escaped: Vec<DerEscaped>,
}

#[derive(serde::Deserialize)]
struct DerEscaped {
    severity: String,
}

/// PR 时间线导出 schema。
#[derive(serde::Deserialize)]
struct VtExport {
    prs: Vec<VtPr>,
}

#[derive(serde::Deserialize)]
struct VtPr {
    first_green_commit_min: u64,
    approved_min: u64,
}

/// HCE 双跑导出 schema。
#[derive(serde::Deserialize)]
struct HceExport {
    pass1_full: f64,
    pass1_raw: f64,
}

/// 解析 DER 导出:`der = escaped/ai_prs`,P0/P1 单独计数;`ai_prs == 0` 拒绝(除零造 0.0 属造假)。
///
/// # Errors
/// JSON 非法或 `ai_prs == 0` → `Err`。
pub fn import_der(raw: &str) -> Result<ExternalEvidencePatch, String> {
    let export: DerExport =
        serde_json::from_str(raw).map_err(|e| format!("der export invalid: {e}"))?;
    if export.ai_prs == 0 {
        return Err("der export invalid: ai_prs is zero, refusing to fabricate der".to_string());
    }
    let p0 = export.escaped.iter().filter(|e| e.severity == "P0").count();
    let p1 = export.escaped.iter().filter(|e| e.severity == "P1").count();
    Ok(ExternalEvidencePatch {
        der: Some(export.escaped.len() as f64 / export.ai_prs as f64),
        p0_escapes: Some(p0 as u64),
        p1_escapes: Some(p1 as u64),
        ..ExternalEvidencePatch::default()
    })
}

/// 解析 VT 导出:中位数(分钟),偶数个取中间两值均值;空数组拒绝。
///
/// # Errors
/// JSON 非法或 `prs` 为空 → `Err`。
pub fn import_vt(raw: &str) -> Result<ExternalEvidencePatch, String> {
    let export: VtExport =
        serde_json::from_str(raw).map_err(|e| format!("vt export invalid: {e}"))?;
    if export.prs.is_empty() {
        return Err("vt export invalid: empty prs, refusing to fabricate vt".to_string());
    }
    let mut deltas: Vec<f64> = export
        .prs
        .iter()
        .map(|p| p.approved_min.saturating_sub(p.first_green_commit_min) as f64)
        .collect();
    deltas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = deltas.len() / 2;
    let median = if deltas.len() % 2 == 1 {
        deltas[mid]
    } else {
        (deltas[mid - 1] + deltas[mid]) / 2.0
    };
    Ok(ExternalEvidencePatch {
        vt_median_min: Some(median),
        ..ExternalEvidencePatch::default()
    })
}

/// 解析 HCE 导出:`hce_pp = (full - raw) * 100`;pass1 越界 [0,1] 拒绝。
///
/// # Errors
/// JSON 非法或 pass1 越界 → `Err`。
pub fn import_hce(raw: &str) -> Result<ExternalEvidencePatch, String> {
    let export: HceExport =
        serde_json::from_str(raw).map_err(|e| format!("hce export invalid: {e}"))?;
    let in_range = |v: f64| (0.0..=1.0).contains(&v);
    if !in_range(export.pass1_full) || !in_range(export.pass1_raw) {
        return Err("hce export invalid: pass1 out of range [0,1]".to_string());
    }
    Ok(ExternalEvidencePatch {
        hce_pp: Some((export.pass1_full - export.pass1_raw) * 100.0),
        ..ExternalEvidencePatch::default()
    })
}

/// 按数据源类型解析导出文本(与 [`ImportKind`] 一一对应)。
///
/// # Errors
/// 透传各 parser 的 `Err`。
pub fn import_export(kind: ImportKind, raw: &str) -> Result<ExternalEvidencePatch, String> {
    match kind {
        ImportKind::Der => import_der(raw),
        ImportKind::Vt => import_vt(raw),
        ImportKind::Hce => import_hce(raw),
    }
}

/// 把补丁依次合并写入外部证据文件(只覆盖补丁键,保留其余;非对象拒绝)。
/// 返回设置键名列表供 CLI 摘要。
///
/// # Errors
/// 文件不可读/写、JSON 非法或非对象 → `Err`。
pub fn evidence_import(
    path: &std::path::Path,
    patches: &[ExternalEvidencePatch],
) -> Result<Vec<&'static str>, String> {
    let mut ev: ExternalEvidence = match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw).map_err(|e| format!("evidence invalid: {e}"))?,
        Err(_) => ExternalEvidence::default(),
    };
    let mut keys = Vec::new();
    for patch in patches {
        patch.apply(&mut ev);
        keys.extend(patch.keys());
    }
    let text = serde_json::to_string_pretty(&ev).map_err(|e| format!("evidence serialize: {e}"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("evidence dir unwritable: {e}"))?;
    }
    std::fs::write(path, text).map_err(|e| format!("evidence unwritable: {e}"))?;
    Ok(keys)
}

// ===== 在线接入(PHASE-8-EVIDENCE-FETCH-GH-M1):公开 GitHub REST 经 curl =====

/// DER 分母标签:AI 归因的缺陷报告(ai-native §6)。
pub const GH_LABEL_AGENT: &str = "agent";
/// 逃逸标签:agent 缺陷流入生产。
pub const GH_LABEL_ESCAPED: &str = "escaped-defect";
/// P0/P1 严重度标签(仅在 escaped 集内计数)。
pub const GH_LABEL_P0: &str = "P0";
/// P1 严重度标签。
pub const GH_LABEL_P1: &str = "P1";
/// M1 只拉首页 30 条,不翻页(截断在 CLI 输出显式提示)。
pub const GH_PAGE_LIMIT: usize = 30;

/// URL→body 注入点;生产实现走 `curl`,测试用闭包喂 fixture(门禁零联网)。
pub type GhCurl<'a> = dyn Fn(&str) -> Result<String, String> + 'a;

/// 生产 curl:`curl -sSf --max-time 30`,GitHub API Accept 头;
/// env `GITHUB_TOKEN` 存在时附带 Bearer 鉴权(token 不进任何输出)。
pub fn gh_curl(url: &str) -> Result<String, String> {
    let mut cmd = std::process::Command::new("curl");
    cmd.arg("-sSf")
        .arg("--max-time")
        .arg("30")
        .arg("-H")
        .arg("Accept: application/vnd.github+json")
        .arg(url);
    if std::env::var("GITHUB_TOKEN")
        .ok()
        .is_some_and(|t| !t.trim().is_empty())
    {
        // token 只进子进程 argv,不进任何返回值/日志。
        let token = std::env::var("GITHUB_TOKEN").unwrap_or_default();
        cmd.arg("-H").arg(format!("Authorization: Bearer {token}"));
    }
    let out = cmd
        .output()
        .map_err(|e| format!("curl spawn failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "curl failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn gh_labels(item: &serde_json::Value) -> Vec<String> {
    item["labels"]
        .as_array()
        .map(|ls| {
            ls.iter()
                .filter_map(|l| l["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// 解析 GitHub issues 数组 → DER 补丁。口径:ai_prs=含 agent 标签的 closed issue;
/// escaped=其中含 escaped-defect 者;der=escaped/ai_prs(ai_prs==0 拒绝,同 import_der);
/// p0/p1 仅在 escaped 集内按 P0/P1 标签计数。
///
/// # Errors
/// JSON 非法或 `ai_prs == 0` → `Err`。
pub fn parse_gh_issues(raw: &str) -> Result<ExternalEvidencePatch, String> {
    let items: Vec<serde_json::Value> =
        serde_json::from_str(raw).map_err(|e| format!("gh issues invalid: {e}"))?;
    let mut ai_prs: u64 = 0;
    let mut escaped: u64 = 0;
    let mut p0: u64 = 0;
    let mut p1: u64 = 0;
    for item in &items {
        let labels = gh_labels(item);
        if !labels.iter().any(|l| l == GH_LABEL_AGENT) {
            continue;
        }
        ai_prs += 1;
        if labels.iter().any(|l| l == GH_LABEL_ESCAPED) {
            escaped += 1;
            if labels.iter().any(|l| l == GH_LABEL_P0) {
                p0 += 1;
            }
            if labels.iter().any(|l| l == GH_LABEL_P1) {
                p1 += 1;
            }
        }
    }
    if ai_prs == 0 {
        return Err("gh issues invalid: no agent-labelled issue, refusing to fabricate der".into());
    }
    Ok(ExternalEvidencePatch {
        der: Some(escaped as f64 / ai_prs as f64),
        p0_escapes: Some(p0),
        p1_escapes: Some(p1),
        ..ExternalEvidencePatch::default()
    })
}

/// 解析 GitHub pulls 数组 → VT 补丁。口径代理(与 import_vt 的
/// 首绿提交→批准不同):created_at→merged_at 分钟差的中位数,仅取已合并 PR;
/// 空集拒绝,同 import_vt。
///
/// # Errors
/// JSON 非法或无已合并 PR → `Err`。
pub fn parse_gh_pulls(raw: &str) -> Result<ExternalEvidencePatch, String> {
    let items: Vec<serde_json::Value> =
        serde_json::from_str(raw).map_err(|e| format!("gh pulls invalid: {e}"))?;
    let mut deltas: Vec<f64> = Vec::new();
    for item in &items {
        let (Some(created), Some(merged)) =
            (item["created_at"].as_str(), item["merged_at"].as_str())
        else {
            continue;
        };
        let (Some(c), Some(m)) = (parse_rfc3339_utc(created), parse_rfc3339_utc(merged)) else {
            continue;
        };
        deltas.push(((m - c) / 60.0).max(0.0));
    }
    if deltas.is_empty() {
        return Err("gh pulls invalid: no merged pr, refusing to fabricate vt".into());
    }
    deltas.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = deltas.len() / 2;
    let median = if deltas.len() % 2 == 1 {
        deltas[mid]
    } else {
        (deltas[mid - 1] + deltas[mid]) / 2.0
    };
    Ok(ExternalEvidencePatch {
        vt_median_min: Some(median),
        ..ExternalEvidencePatch::default()
    })
}

/// 在线拉取公开 GitHub REST(issues+pulls 各首页 [`GH_PAGE_LIMIT`] 条)并合并写入
/// 外部证据文件;curl 实现经注入,便于测试与替换。
///
/// # Errors
/// curl 失败、响应非法或解析拒绝 → `Err`(透传)。
pub fn evidence_fetch(
    owner_repo: &str,
    path: &std::path::Path,
    curl: &GhCurl<'_>,
) -> Result<Vec<&'static str>, String> {
    if !owner_repo.contains('/') || owner_repo.split('/').any(str::is_empty) {
        return Err(format!("invalid owner/repo: {owner_repo}"));
    }
    let base = format!("https://api.github.com/repos/{owner_repo}");
    let issues = curl(&format!(
        "{base}/issues?state=closed&per_page={GH_PAGE_LIMIT}&sort=updated"
    ))?;
    let pulls = curl(&format!(
        "{base}/pulls?state=closed&per_page={GH_PAGE_LIMIT}&sort=updated"
    ))?;
    let patches = vec![parse_gh_issues(&issues)?, parse_gh_pulls(&pulls)?];
    let keys = evidence_import(path, &patches)?;
    Ok(keys)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod gh_fetch_tests {
    use super::*;

    fn issues_fixture() -> String {
        r#"[
        {"labels":[{"name":"agent"},{"name":"escaped-defect"},{"name":"P0"}]},
        {"labels":[{"name":"agent"},{"name":"escaped-defect"},{"name":"P1"}]},
        {"labels":[{"name":"agent"}]},
        {"labels":[{"name":"bug"}]}
    ]"#
        .into()
    }

    #[test]
    fn parse_gh_issues_computes_der_and_severity_counts() {
        let patch = parse_gh_issues(&issues_fixture()).unwrap();
        assert_eq!(patch.der, Some(2.0 / 3.0));
        assert_eq!(patch.p0_escapes, Some(1));
        assert_eq!(patch.p1_escapes, Some(1));
    }

    #[test]
    fn parse_gh_issues_rejects_zero_agent_issues() {
        let raw = r#"[{"labels":[{"name":"bug"}]}]"#;
        assert!(
            parse_gh_issues(raw)
                .unwrap_err()
                .contains("refusing to fabricate")
        );
    }

    #[test]
    fn parse_gh_pulls_median_is_even_average_of_sorted() {
        let raw = r#"[
        {"created_at":"2026-01-01T00:00:00Z","merged_at":"2026-01-01T01:00:00Z"},
        {"created_at":"2026-01-01T00:00:00Z","merged_at":"2026-01-01T02:00:00Z"},
        {"created_at":"2026-01-01T00:00:00Z","merged_at":"2026-01-01T04:00:00Z"},
        {"created_at":"2026-01-01T00:00:00Z","merged_at":null}
    ]"#;
        let patch = parse_gh_pulls(raw).unwrap();
        // 3 个有效差值(60/120/240 分钟,merged_at=null 跳过)→ 奇数取中位 120。
        assert_eq!(patch.vt_median_min, Some(120.0));
    }

    #[test]
    fn parse_gh_pulls_rejects_empty_merged_set() {
        assert!(
            parse_gh_pulls(r#"[{"created_at":"2026-01-01T00:00:00Z","merged_at":null}]"#)
                .unwrap_err()
                .contains("refusing to fabricate")
        );
    }

    #[test]
    fn evidence_fetch_merges_both_sources_via_injected_curl() {
        let dir = std::env::temp_dir().join(format!("forma-ghfetch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("external.json");
        let pulls = r#"[{"created_at":"2026-01-01T00:00:00Z","merged_at":"2026-01-01T00:30:00Z"}]"#;
        let called = std::cell::RefCell::new(0u32);
        let curl = |url: &str| -> Result<String, String> {
            assert!(url.contains("api.github.com/repos/o/r/"));
            *called.borrow_mut() += 1;
            Ok(if url.contains("/issues") {
                issues_fixture()
            } else {
                pulls.into()
            })
        };
        let keys = evidence_fetch("o/r", &path, &curl).unwrap();
        assert_eq!(*called.borrow(), 2);
        assert!(keys.contains(&"der") && keys.contains(&"vt_median_min"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn evidence_fetch_rejects_invalid_repo_and_curl_failure() {
        let curl = |_: &str| -> Result<String, String> { Ok("[]".into()) };
        assert!(evidence_fetch("norepo", std::path::Path::new("/tmp/x.json"), &curl).is_err());
        let fail = |_: &str| -> Result<String, String> { Err("curl failed (code 22)".into()) };
        assert!(
            evidence_fetch("o/r", std::path::Path::new("/tmp/x.json"), &fail)
                .unwrap_err()
                .contains("curl failed")
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {

    #[test]
    fn pool_of_classifies_three_pools_with_kernel_priority() {
        assert_eq!(pool_of(&["crates/forma-engine/src/lib.rs"]), TaskPool::Ui);
        assert_eq!(
            pool_of(&["crates/forma-runtime-ts/src/bindings.ts"]),
            TaskPool::Cross
        );
        assert_eq!(
            pool_of(&["crates/forma-kernel/src/node.rs"]),
            TaskPool::Kernel
        );
        // 优先级:同 commit 触达 cross 与 kernel → kernel。
        assert_eq!(
            pool_of(&["crates/forma-runtime-ts/src/a.ts", "docs/adr/ADR-012.md"]),
            TaskPool::Kernel
        );
    }

    #[test]
    fn trr_rows_count_only_agent_commits_per_pool() {
        let dir = std::env::temp_dir().join(format!("forma-trr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("crates/forma-kernel")).unwrap();
        std::fs::create_dir_all(dir.join("crates/forma-runtime-ts")).unwrap();
        std::fs::create_dir_all(dir.join("crates/forma-engine")).unwrap();
        run_git(&dir, ["init", "-q"]);
        run_git(&dir, ["config", "user.email", "t@t"]);
        run_git(&dir, ["config", "user.name", "t"]);
        std::fs::write(dir.join("crates/forma-kernel/k.rs"), "a").unwrap();
        run_git(&dir, ["add", "."]);
        run_git(
            &dir,
            [
                "commit",
                "-q",
                "-m",
                "kernel resolved\n\nAgent-Authored: true\nHarness-Audit-Matrix: ci-12-passed",
            ],
        );
        std::fs::write(dir.join("crates/forma-runtime-ts/b.ts"), "b").unwrap();
        run_git(&dir, ["add", "."]);
        run_git(
            &dir,
            [
                "commit",
                "-q",
                "-m",
                "cross unresolved\n\nAgent-Authored: true\nHarness-Audit-Matrix: none",
            ],
        );
        std::fs::write(dir.join("crates/forma-engine/c.rs"), "c").unwrap();
        run_git(&dir, ["add", "."]);
        run_git(&dir, ["commit", "-q", "-m", "human commit, no trailer"]);

        let rows = trr_rows(&dir, 1);
        let kernel = rows.iter().find(|r| r.pool == TaskPool::Kernel).unwrap();
        assert_eq!((kernel.tasks, kernel.resolved), (1, 1));
        assert_eq!(kernel.ratio, Some(1.0));
        let cross = rows.iter().find(|r| r.pool == TaskPool::Cross).unwrap();
        assert_eq!((cross.tasks, cross.resolved), (1, 0));
        assert_eq!(cross.ratio, Some(0.0));
        let ui = rows.iter().find(|r| r.pool == TaskPool::Ui).unwrap();
        assert_eq!(ui.tasks, 0);
        assert_eq!(ui.ratio, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vt_median_uses_middle_of_sorted_session_spans() {
        let rows = vec![
            VtRow {
                session: "a".into(),
                first_ts: 0,
                last_ts: 100,
            },
            VtRow {
                session: "b".into(),
                first_ts: 0,
                last_ts: 200,
            },
            VtRow {
                session: "c".into(),
                first_ts: 0,
                last_ts: 400,
            },
        ];
        assert_eq!(vt_median(&rows), Some(200.0));
    }

    #[test]
    fn vt_median_none_when_no_multi_commit_sessions() {
        let rows = vec![VtRow {
            session: "a".into(),
            first_ts: 5,
            last_ts: 5,
        }];
        assert_eq!(vt_median(&rows), None);
        assert_eq!(vt_median(&[]), None);
    }

    #[test]
    fn vt_rows_reads_trailer_sessions_from_temp_repo() {
        let dir = std::env::temp_dir().join(format!("forma-vt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        run_git(&dir, ["init", "-q"]);
        run_git(&dir, ["config", "user.email", "t@t"]);
        run_git(&dir, ["config", "user.name", "t"]);
        std::fs::write(dir.join("a.txt"), "1").unwrap();
        run_git(&dir, ["add", "."]);
        run_git(
            &dir,
            ["commit", "-q", "-m", "s1 first\n\nForma-Agent-Session: s1"],
        );
        std::fs::write(dir.join("a.txt"), "2").unwrap();
        run_git(&dir, ["add", "."]);
        run_git(
            &dir,
            ["commit", "-q", "-m", "s1 last\n\nForma-Agent-Session: s1"],
        );
        std::fs::write(dir.join("b.txt"), "3").unwrap();
        run_git(&dir, ["add", "."]);
        run_git(&dir, ["commit", "-q", "-m", "no trailer at all"]);

        let rows = vt_rows(&dir, 1);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.session, "s1");
        assert!(row.last_ts >= row.first_ts);
        // 无末次不同的会话不计入中位(单 commit 被过滤)。
        let vt = vt_median(&rows);
        assert!(vt.is_none() || vt.unwrap() >= 0.0);
    }

    #[test]
    fn trr_renders_markdown_and_json_envelopes() {
        let rows = vec![TrrPoolRow {
            pool: TaskPool::Ui,
            tasks: 4,
            resolved: 3,
            ratio: Some(0.75),
        }];
        let md = render_trr_markdown(&rows);
        assert!(md.contains("| UI 切片 | 4 | 3 | 0.75 |"));
        assert!(md.contains("M1 代理口径"));
        let json = render_trr_json(&rows, 14);
        assert!(json.contains("\"tool\": \"forma/trr\""));
        assert!(json.contains("\"trr\": 0.75"));
        assert!(json.contains("\"window_days\": 14"));
    }

    fn run_git<const N: usize>(dir: &std::path::Path, args: [&str; N]) {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {:?} failed", args);
    }
    use super::*;

    const SAMPLE: &str = "feat(demo): add guard\n\nForma-Agent-Session: sess-20261209-9a4f\nAgent-Authored: true\nAgent-Model: test-model\nHarness-Version: forma-harness@0.4.2\nHarness-Steps: 9\nHarness-Tokens: 31400\nHarness-Self-Heals: 1\nHarness-Audit-Matrix: ci-40-passed\nReviewer-Agent: passed-1st-round\n";

    #[test]
    fn parses_trailer_contract() {
        let rec = parse_trailers(SAMPLE);
        assert_eq!(rec.session.as_deref(), Some("sess-20261209-9a4f"));
        assert!(rec.agent_authored);
        assert_eq!(rec.steps, Some(9));
        assert_eq!(rec.tokens, Some(31400));
        assert_eq!(rec.self_heals, Some(1));
        assert_eq!(rec.audit_passed, Some(40));
    }

    #[test]
    fn trr_overall_sums_tasks_and_resolved_across_pools() {
        let rows = vec![
            TrrPoolRow {
                pool: TaskPool::Ui,
                tasks: 4,
                resolved: 3,
                ratio: None,
            },
            TrrPoolRow {
                pool: TaskPool::Cross,
                tasks: 2,
                resolved: 1,
                ratio: None,
            },
            TrrPoolRow {
                pool: TaskPool::Kernel,
                tasks: 0,
                resolved: 0,
                ratio: None,
            },
        ];
        assert_eq!(trr_overall(&rows), Some(4.0 / 6.0));
    }

    #[test]
    fn trr_overall_below_min_sample_is_insufficient() {
        // M-6 修订:合计任务数 < MIN_TRR_SAMPLE_TASKS(5)= 样本不足,
        // 返回 None(判定 unknown,零幻觉)——4/4=1.0 的偶然全绿不再充当证据。
        let rows = vec![TrrPoolRow {
            pool: TaskPool::Ui,
            tasks: 4,
            resolved: 4,
            ratio: None,
        }];
        assert_eq!(trr_overall(&rows), None);
    }

    #[test]
    fn trr_overall_none_when_no_tasks() {
        let rows = vec![TrrPoolRow {
            pool: TaskPool::Ui,
            tasks: 0,
            resolved: 0,
            ratio: None,
        }];
        assert_eq!(trr_overall(&rows), None);
    }

    #[test]
    fn render_json_embeds_measured_trr_and_vt() {
        let agg = TelemetryAggregate::default();
        let gate = check_parallel_gate(None, true);
        let measured = ReportMeasured {
            trr: Some(0.75),
            vt_seconds: Some(900.0),
            hce_pp: None,
        };
        let json = render_json(
            &agg,
            &gate,
            None,
            None,
            &[],
            &TriageReport::default(),
            None,
            &measured,
        );
        assert!(json.contains(r#""trr":0.75,"#));
        assert!(json.contains(r#""vt":900"#));
        assert!(json.contains(r#""vt_unit":"seconds""#));
    }

    #[test]
    fn render_md_embeds_measured_trr_and_vt_lines() {
        let agg = TelemetryAggregate::default();
        let gate = check_parallel_gate(None, true);
        let measured = ReportMeasured {
            trr: Some(0.75),
            vt_seconds: Some(900.0),
            hce_pp: None,
        };
        let md = render_md(
            &agg,
            &gate,
            None,
            None,
            &[],
            &TriageReport::default(),
            None,
            &measured,
        );
        assert!(md.contains("| TRR | 0.7500(三池代理) | >= 0.70 |"));
        assert!(md.contains("| VT | 900s(会话代理) | -35% |"));
    }

    #[test]
    fn window_aggregates_and_dedupes_sessions() {
        let mut rec2 = parse_trailers(SAMPLE);
        rec2.steps = Some(3);
        let agg = aggregate(&[parse_trailers(SAMPLE), rec2]);
        assert_eq!(agg.commits, 2);
        assert_eq!(agg.agent_authored, 2);
        assert_eq!(agg.sessions, 1);
        assert_eq!(agg.steps_total, 12);
        assert_eq!(agg.audit_passed_total, 80);
    }

    #[test]
    fn json_and_md_render_metrics() {
        let agg = aggregate(&[parse_trailers(SAMPLE)]);
        let gate = check_parallel_gate(Some(1800), true);
        let json = render_json(
            &agg,
            &gate,
            None,
            None,
            &[],
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(json.contains("\"trr\":null"));
        assert!(json.contains("\"level\":\"L0\""));
        assert!(json.contains("\"passed\":["));
        assert!(json.contains("\"failed\":["));
        assert!(json.contains("\"unknown\":[\"checkpoint_drill\""));
        let md = render_md(
            &agg,
            &gate,
            None,
            None,
            &[],
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(md.contains("| TRR | n/a"));
        assert!(md.contains("level: L0"));
    }

    #[test]
    fn gate_holds_at_l0_when_unknown() {
        let gate = check_parallel_gate(None, false);
        assert_eq!(gate.level, "L0");
        assert!(!gate.unknown.is_empty());
        // L1 数据全达标也只到证据层:level 仍 L0,M1 不解锁。
        let gate_ok = check_parallel_gate(Some(100), true);
        assert_eq!(gate_ok.level, "L0");
    }

    /// L1 达标基线:内环三前置全绿、六 AX 指标全空。
    fn tempdir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("forma-metrics-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn l1_inputs() -> GateInputs {
        GateInputs {
            check_fast_ms: Some(1500),
            audit_clean: Some(true),
            checkpoint_drill_pass: Some(true),
            ..GateInputs::default()
        }
    }

    /// L2 全达标输入:六 AX 门槛 + 14 天窗口。
    fn l2_inputs() -> GateInputs {
        GateInputs {
            trr: Some(0.86),
            pass1: Some(0.76),
            churn_14d: Some(0.10),
            der: Some(0.01),
            p0_escapes: Some(0),
            hce_pp: Some(16.0),
            vt_median_min: Some(9.0),
            window_days: Some(14),
            injection_intercept: Some(true),
            snapshot_compact: Some(0.95),
            ..l1_inputs()
        }
    }

    #[test]
    fn gate_unlocks_l1_when_prerequisites_pass() {
        let gate = judge_parallel_gate(&l1_inputs());
        assert_eq!(gate.level, "L1");
        assert!(gate.failed.is_empty());
        assert!(!gate.unknown.is_empty());
    }

    #[test]
    fn gate_holds_l0_when_l1_prerequisite_fails() {
        let mut inputs = l1_inputs();
        inputs.check_fast_ms = Some(2500);
        let gate = judge_parallel_gate(&inputs);
        assert_eq!(gate.level, "L0");
        assert!(gate.failed.contains(&"check_fast_lt_2s"));
    }

    #[test]
    fn gate_unlocks_l2_when_all_six_ax_thresholds_met() {
        let gate = judge_parallel_gate(&l2_inputs());
        assert_eq!(gate.level, "L2");
    }

    #[test]
    fn phase3_redline_columns_judge_in_three_states() {
        let mut inputs = l2_inputs();
        inputs.injection_intercept = Some(false);
        inputs.snapshot_compact = Some(0.5);
        let gate = judge_parallel_gate(&inputs);
        assert!(gate.failed.contains(&"injection_intercept"));
        assert!(gate.failed.contains(&"snapshot_compact_ge_090"));

        let mut missing = l2_inputs();
        missing.injection_intercept = None;
        missing.snapshot_compact = None;
        let gate = judge_parallel_gate(&missing);
        assert!(gate.unknown.contains(&"injection_intercept"));
        assert!(gate.unknown.contains(&"snapshot_compact_ge_090"));
    }

    #[test]
    fn legacy_gate_input_json_without_redline_fields_still_parses() {
        let raw = r#"{"check_fast_ms":100,"audit_clean":true,"checkpoint_drill_pass":true}"#;
        let inputs: GateInputs = serde_json::from_str(raw).unwrap();
        assert!(inputs.injection_intercept.is_none());
        assert!(inputs.snapshot_compact.is_none());
    }

    #[test]
    fn gate_holds_l2_when_ax_threshold_missed() {
        let mut inputs = l2_inputs();
        inputs.hce_pp = Some(14.0);
        let gate = judge_parallel_gate(&inputs);
        assert_eq!(gate.level, "L1");
        assert!(gate.failed.contains(&"hce_ge_15pp"));
    }

    #[test]
    fn gate_unlocks_l3_only_after_30d_window() {
        // 30 天窗口数据缺失:仍 L2,记 unknown。
        let mut inputs = l2_inputs();
        inputs.p1_escapes = Some(0);
        let gate = judge_parallel_gate(&inputs);
        assert_eq!(gate.level, "L2");
        assert!(gate.unknown.contains(&"window_30d"));

        // 更严红线全绿 + 30 天:L3。
        inputs.l3_window_days = Some(30);
        inputs.trr = Some(0.91);
        inputs.pass1 = Some(0.81);
        let gate = judge_parallel_gate(&inputs);
        assert_eq!(gate.level, "L3");
    }

    #[test]
    fn p0_escape_downgrades_to_l1() {
        let mut inputs = l2_inputs();
        inputs.p0_escapes = Some(1);
        inputs.l3_window_days = Some(30);
        inputs.trr = Some(0.95);
        inputs.pass1 = Some(0.9);
        inputs.der = Some(0.001);
        let gate = judge_parallel_gate(&inputs);
        assert_eq!(gate.level, "L1");
    }

    #[test]
    fn missing_metric_stays_at_lower_level_and_reports_unknown() {
        let mut inputs = l2_inputs();
        inputs.der = None;
        let gate = judge_parallel_gate(&inputs);
        assert_eq!(gate.level, "L1");
        assert!(gate.unknown.contains(&"der_lt_002"));
    }

    #[test]
    fn gate_input_json_roundtrip() {
        let raw = serde_json::to_string(&l2_inputs()).expect("serialize");
        let parsed: GateInputs = serde_json::from_str(&raw).expect("deserialize");
        assert_eq!(parsed, l2_inputs());
    }

    #[test]
    fn measure_churn_none_on_dir_without_git_history() {
        let dir = tempdir("measure-churn");
        // 非 git 目录:采集不到 commit,口径约定返回 None 而非 0。
        assert_eq!(measure_churn(&dir, 14), None);
    }

    #[test]
    fn measure_churn_matches_direct_composition() {
        let dir = tempdir("measure-churn-equiv");
        let files = collect_commit_files(&dir, 14);
        let direct = churn_ratio(files.as_slice(), CHURN_FOLLOWUP_DAYS * 24 * 3600);
        assert_eq!(measure_churn(&dir, 14), direct);
    }

    #[test]
    fn bench_snapshot_missing_is_none() {
        assert!(load_bench_snapshot(std::path::Path::new("/nonexistent/bench.json")).is_none());
    }

    #[test]
    fn render_json_emits_pass1_from_snapshot() {
        let bench = BenchRunSnapshot {
            pass1: Some(0.75),
            ran: 4,
            saved_at: "2026-12-12T00:00:00Z".to_string(),
        };
        let json = render_json(
            &TelemetryAggregate::default(),
            &GateReport {
                level: "L0",
                passed: vec![],
                failed: vec![],
                unknown: vec![],
            },
            Some(&bench),
            None,
            &[],
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(json.contains(r#""pass1":0.75,"#));
        assert!(json.contains(r#""pass1_source":"bench-run-latest.json""#));
    }

    #[test]
    fn render_json_without_snapshot_keeps_pass1_null() {
        let json = render_json(
            &TelemetryAggregate::default(),
            &GateReport {
                level: "L0",
                passed: vec![],
                failed: vec![],
                unknown: vec![],
            },
            None,
            None,
            &[],
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(json.contains(r#""pass1":null,"#));
        assert!(json.contains(r#""pass1_source":null"#));
    }

    /// 测试锚点:2026-12-12T00:00:00Z = 1797033600 epoch 秒。
    const NOW: f64 = 1_797_033_600.0;

    #[test]
    fn parse_rfc3339_utc_parses_known_anchor() {
        assert_eq!(parse_rfc3339_utc("2026-12-12T00:00:00Z"), Some(NOW));
        assert_eq!(parse_rfc3339_utc("2026-12-11T23:59:59Z"), Some(NOW - 1.0));
    }

    #[test]
    fn parse_rfc3339_utc_rejects_non_utc() {
        assert_eq!(parse_rfc3339_utc("2026-12-12T00:00:00+08:00"), None);
        assert_eq!(parse_rfc3339_utc("not a timestamp"), None);
        assert_eq!(parse_rfc3339_utc("2026-13-12T00:00:00Z"), None);
    }

    #[test]
    fn merge_bench_snapshot_fills_missing_pass1_only() {
        let snapshot = BenchRunSnapshot {
            pass1: Some(0.8),
            ran: 10,
            saved_at: "2026-12-11T00:00:00Z".into(),
        };
        let merged = merge_bench_snapshot(GateInputs::default(), &snapshot, NOW);
        assert_eq!(merged.pass1, Some(0.8));
        let explicit = GateInputs {
            pass1: Some(0.5),
            ..GateInputs::default()
        };
        assert_eq!(
            merge_bench_snapshot(explicit, &snapshot, NOW).pass1,
            Some(0.5)
        );
    }

    #[test]
    fn merge_churn_auto_fills_missing_churn_from_measurement() {
        let merged = merge_churn_auto(GateInputs::default(), Some(0.05), Some(14));
        assert_eq!(merged.churn_14d, Some(0.05));
    }

    #[test]
    fn merge_churn_auto_keeps_explicit_gate_input_value() {
        let explicit = GateInputs {
            churn_14d: Some(0.10),
            ..GateInputs::default()
        };
        // PHASE-8-CHURN-GATEBACKFILL-M1:显式 gate-input 值永远优先于实测。
        assert_eq!(
            merge_churn_auto(explicit, Some(0.05), Some(14)).churn_14d,
            Some(0.10)
        );
    }

    #[test]
    fn merge_churn_auto_without_measurement_stays_unknown() {
        // git 不可得/空窗口:不回填,judge 维持 unknown(零幻觉)。
        let merged = merge_churn_auto(GateInputs::default(), None, Some(14));
        assert_eq!(merged.churn_14d, None);
        assert_eq!(merged.window_days, None);
    }

    #[test]
    fn merge_churn_auto_fills_window_days_from_measurement() {
        // PHASE-8-WINDOW-BACKFILL-M1:churn 实测成立时回填测量窗口长度。
        let merged = merge_churn_auto(GateInputs::default(), Some(0.05), Some(14));
        assert_eq!(merged.window_days, Some(14));
    }

    #[test]
    fn merge_churn_auto_keeps_explicit_window_days() {
        // 显式 gate-input 窗口优先,实测不覆盖(只填空)。
        let explicit = GateInputs {
            window_days: Some(30),
            ..GateInputs::default()
        };
        assert_eq!(
            merge_churn_auto(explicit, Some(0.05), Some(14)).window_days,
            Some(30)
        );
    }

    // PHASE-8-EXTERNAL-EVIDENCE-M1:外部证据只填空,显式输入优先。
    #[test]
    fn merge_external_fills_missing_fields_only() {
        let ext = ExternalEvidence {
            trr: Some(0.9),
            der: Some(0.014),
            vt_median_min: Some(8.0),
            ..ExternalEvidence::default()
        };
        let inputs = GateInputs {
            der: Some(0.01),
            ..GateInputs::default()
        };
        let merged = merge_external(inputs, &ext);
        assert_eq!(merged.der, Some(0.01)); // 显式 gate-input 不被覆盖
        assert_eq!(merged.trr, Some(0.9));
        assert_eq!(merged.vt_median_min, Some(8.0));
    }

    #[test]
    fn external_evidence_unlocks_der_and_vt_judgments() {
        let ext = ExternalEvidence {
            der: Some(0.014),
            vt_median_min: Some(8.0),
            ..ExternalEvidence::default()
        };
        let merged = merge_external(GateInputs::default(), &ext);
        let report = judge_parallel_gate(&merged);
        assert!(!report.unknown.contains(&"der_lt_0015"));
        assert!(!report.unknown.contains(&"vt_median_lt_10min"));
    }

    #[test]
    fn repo_template_matches_init_template() {
        let manifest = env!("CARGO_MANIFEST_DIR");
        let repo_template =
            std::path::Path::new(manifest).join("../../docs/evidence/external.json");
        let raw = std::fs::read_to_string(&repo_template).expect("template committed");
        let parsed: ExternalEvidence = serde_json::from_str(&raw).expect("template valid");
        assert_eq!(parsed, evidence_template());
    }

    #[test]
    fn evidence_init_writes_template_and_refuses_overwrite() {
        let dir = unique_temp_dir();
        let path = dir.join("nested").join("external.json");
        evidence_init(&path).expect("first init succeeds");
        assert!(path.exists());
        let err = evidence_init(&path).expect_err("second init refuses");
        assert!(err.contains("refusing to overwrite"), "{err}");
    }

    #[test]
    fn evidence_check_grades_three_statuses() {
        let dir = unique_temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.json");
        assert_eq!(evidence_check(&missing).unwrap(), EvidenceStatus::Absent);
        let partial = dir.join("partial.json");
        std::fs::write(&partial, "{\"source\":\"human\"}").unwrap();
        assert_eq!(evidence_check(&partial).unwrap(), EvidenceStatus::Partial);
        let full = dir.join("full.json");
        std::fs::write(
            &full,
            "{\"source\":\"human\",\"der\":0.1,\"p0_escapes\":0,\"p1_escapes\":0,\"hce_pp\":20.0,\"vt_median_min\":30.0}",
        )
        .unwrap();
        assert_eq!(evidence_check(&full).unwrap(), EvidenceStatus::Complete);
    }

    fn unique_temp_dir() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "forma-hce-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn regress_ratchets_candidate_not_below_baseline() {
        let mk = |p: Option<f64>| BenchRunSnapshot {
            pass1: p,
            ran: 50,
            saved_at: "t".into(),
        };
        // 持平/上行 = pass(棘轮);下行 = fail;任一侧缺数 = insufficient(零幻觉)。
        let flat = compute_regress(&mk(Some(0.9)), &mk(Some(0.9)));
        assert_eq!(flat.verdict, "pass");
        assert_eq!(flat.delta_pp, Some(0.0));
        let up = compute_regress(&mk(Some(0.8)), &mk(Some(0.9)));
        assert_eq!(up.verdict, "pass");
        assert_eq!(up.delta_pp, Some(10.0));
        let down = compute_regress(&mk(Some(0.9)), &mk(Some(0.7)));
        assert_eq!(down.verdict, "fail");
        let insufficient = compute_regress(&mk(Some(0.9)), &mk(None));
        assert_eq!(insufficient.verdict, "insufficient");
        assert_eq!(insufficient.delta_pp, None);
        assert!(
            render_regress_json(&flat).contains("\"pass1_baseline\":0.9,\"pass1_candidate\":0.9")
        );
    }

    #[test]
    fn hce_delta_computes_pp_from_two_pass1() {
        let full = BenchRunSnapshot {
            pass1: Some(0.90),
            ran: 50,
            saved_at: "t".into(),
        };
        let raw = BenchRunSnapshot {
            pass1: Some(0.70),
            ran: 50,
            saved_at: "t".into(),
        };
        let report = compute_hce(&full, &raw);
        assert_eq!(report.delta_pp, Some(20.0));
        assert_eq!(report.verdict, "pass");
    }

    #[test]
    fn hce_delta_none_when_either_pass1_missing() {
        let full = BenchRunSnapshot {
            pass1: None,
            ran: 50,
            saved_at: "t".into(),
        };
        let raw = BenchRunSnapshot {
            pass1: Some(0.70),
            ran: 50,
            saved_at: "t".into(),
        };
        let report = compute_hce(&full, &raw);
        assert_eq!(report.delta_pp, None);
        assert_eq!(report.verdict, "insufficient");
    }

    #[test]
    fn hce_verdict_thresholds_at_15pp() {
        let mk = |p: f64| BenchRunSnapshot {
            pass1: Some(p),
            ran: 50,
            saved_at: "t".into(),
        };
        assert_eq!(compute_hce(&mk(0.85), &mk(0.70)).verdict, "pass");
        assert_eq!(compute_hce(&mk(0.84), &mk(0.70)).verdict, "fail");
        let report = compute_hce(&mk(0.80), &mk(0.70));
        assert!(render_hce_json(&report).contains("\"verdict\":\"fail\""));
        assert!(
            render_hce_json(&compute_hce(&mk(0.90), &mk(0.70))).contains("\"delta_hce_pp\":20")
        );
    }

    #[test]
    fn hce_evidence_save_merges_into_existing_object() {
        let dir = unique_temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("external.json");
        std::fs::write(&path, r#"{"source":"ci"}"#).unwrap();
        save_hce_evidence(&path, 18.0).unwrap();
        let loaded = load_external_evidence(&path).unwrap().unwrap();
        assert_eq!(loaded.hce_pp, Some(18.0));
        assert_eq!(loaded.source.as_deref(), Some("ci"));
    }

    #[test]
    fn load_external_evidence_missing_file_is_none_invalid_is_err() {
        let dir = std::env::temp_dir().join(format!("forma-ext-ev-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("absent.json");
        assert_eq!(load_external_evidence(&missing).unwrap(), None);
        let bad = dir.join("bad.json");
        std::fs::write(&bad, "{not json").unwrap();
        assert!(load_external_evidence(&bad).is_err());
    }

    #[test]
    fn merge_bench_snapshot_missing_value_keeps_none() {
        let snapshot = BenchRunSnapshot {
            pass1: None,
            ran: 10,
            saved_at: "2026-12-11T00:00:00Z".into(),
        };
        assert_eq!(
            merge_bench_snapshot(GateInputs::default(), &snapshot, NOW).pass1,
            None
        );
    }

    #[test]
    fn merge_bench_snapshot_rejects_stale_snapshot() {
        let mut snapshot = fresh_snapshot();
        snapshot.saved_at = "2026-12-09T23:59:59Z".into(); // 48h+1s 前
        let merged = merge_bench_snapshot(GateInputs::default(), &snapshot, NOW);
        assert_eq!(merged.pass1, None);
    }

    #[test]
    fn merge_bench_snapshot_accepts_fresh_snapshot() {
        let mut snapshot = fresh_snapshot();
        snapshot.saved_at = "2026-12-11T22:00:00Z".into(); // 2h 前
        let merged = merge_bench_snapshot(GateInputs::default(), &snapshot, NOW);
        assert_eq!(merged.pass1, Some(0.8));
    }

    #[test]
    fn snapshot_warnings_reports_missing_snapshot() {
        let warns = snapshot_warnings(None, NOW);
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("bench snapshot missing"));
    }

    #[test]
    fn snapshot_warnings_reports_unparseable_saved_at() {
        let mut snapshot = fresh_snapshot();
        snapshot.saved_at = "not-a-timestamp".into();
        let warns = snapshot_warnings(Some(&snapshot), NOW);
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("saved_at unparseable"));
    }

    #[test]
    fn snapshot_warnings_reports_stale_snapshot() {
        let mut snapshot = fresh_snapshot();
        snapshot.saved_at = "2026-12-09T19:59:59Z".into(); // 48h+1s 前
        let warns = snapshot_warnings(Some(&snapshot), NOW);
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("snapshot stale"));
    }

    #[test]
    fn snapshot_warnings_fresh_and_future_boundaries() {
        // 2h 前:健康,无警告
        let mut snapshot = fresh_snapshot();
        snapshot.saved_at = "2026-12-11T22:00:00Z".into();
        assert!(snapshot_warnings(Some(&snapshot), NOW).is_empty());
        // 明天:仅 +300s 容差内不算 future,超过即报
        snapshot.saved_at = "2026-12-13T00:00:00Z".into();
        let warns = snapshot_warnings(Some(&snapshot), NOW);
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("snapshot in the future"));
    }

    #[test]
    fn merge_bench_snapshot_rejects_future_timestamp() {
        let mut snapshot = fresh_snapshot();
        snapshot.saved_at = "2026-12-13T00:00:00Z".into(); // 明天
        let merged = merge_bench_snapshot(GateInputs::default(), &snapshot, NOW);
        assert_eq!(merged.pass1, None);
    }

    fn fresh_snapshot() -> BenchRunSnapshot {
        BenchRunSnapshot {
            pass1: Some(0.8),
            ran: 10,
            saved_at: "2026-12-11T18:00:00Z".into(),
        }
    }

    #[test]
    fn promote_steps_one_level_per_run() {
        let dir = tempdir("promote-step");
        let path = dir.join("level.json");
        let (first, judged, changed) = promote_gate(&path, &l1_inputs()).unwrap();
        assert_eq!((first.as_str(), judged, changed), ("L1", "L1", true));
        let (second, _, changed2) = promote_gate(&path, &l1_inputs()).unwrap();
        assert_eq!(second, "L1");
        assert!(!changed2);
        assert_eq!(load_gate_level(&path).as_deref(), Some("L1"));
    }

    #[test]
    fn promote_with_measured_churn_backfill_judges_l2_line() {
        // 端到端:gate-input 无 churn,实测回填后 churn_lt_012 有据可判。
        let dir = tempdir("promote-churn");
        let path = dir.join("level.json");
        let inputs = merge_churn_auto(l1_inputs(), Some(0.08), Some(14));
        let (level, judged, _) = promote_gate(&path, &inputs).unwrap();
        assert_eq!(level, "L1");
        assert_eq!(judged, "L1");
        let report = judge_parallel_gate(&inputs);
        assert!(report.passed.contains(&"churn_lt_012"));
    }

    #[test]
    fn promote_holds_level_when_evidence_drops() {
        let dir = tempdir("promote-hold");
        let path = dir.join("level.json");
        promote_gate(&path, &l1_inputs()).unwrap();
        let (level, judged, changed) = promote_gate(&path, &GateInputs::default()).unwrap();
        assert_eq!((level.as_str(), judged, changed), ("L1", "L0", false));
        assert_eq!(load_gate_level(&path).as_deref(), Some("L1"));
    }

    #[test]
    fn p0_escape_downgrades_persisted_level_to_l1() {
        let dir = tempdir("promote-p0");
        let path = dir.join("level.json");
        std::fs::write(&path, r#"{"level":"L2"}"#).unwrap();
        let inputs = GateInputs {
            p0_escapes: Some(1),
            ..GateInputs::default()
        };
        let (level, _, changed) = promote_gate(&path, &inputs).unwrap();
        assert_eq!(level, "L1");
        assert!(changed);
    }

    #[test]
    fn corrupt_level_file_starts_at_l0() {
        let dir = tempdir("promote-corrupt");
        let path = dir.join("level.json");
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(load_gate_level(&path), None);
        let (level, _, changed) = promote_gate(&path, &l1_inputs()).unwrap();
        assert_eq!(level, "L1");
        assert!(changed);
    }

    #[test]
    fn report_json_emits_persisted_gate_level() {
        let agg = aggregate(&[parse_trailers(SAMPLE)]);
        let gate = check_parallel_gate(Some(1800), true);
        let json = render_json(
            &agg,
            &gate,
            None,
            Some("L1"),
            &[],
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(json.contains(r#""gate_level":"L1""#));
        let none = render_json(
            &agg,
            &gate,
            None,
            None,
            &[],
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(none.contains(r#""gate_level":null"#));
        let md = render_md(
            &agg,
            &gate,
            None,
            Some("L2"),
            &[],
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(md.contains("gate_level: L2"));
    }

    #[test]
    fn render_md_emits_pass1_line_from_snapshot() {
        let bench = BenchRunSnapshot {
            pass1: Some(1.0),
            ran: 50,
            saved_at: "2026-12-12T00:00:00Z".to_string(),
        };
        let md = render_md(
            &TelemetryAggregate::default(),
            &GateReport {
                level: "L0",
                passed: vec![],
                failed: vec![],
                unknown: vec![],
            },
            Some(&bench),
            None,
            &[],
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(md.contains(
            "| Pass@1 | 1.0000(from bench-run-latest.json @ 2026-12-12T00:00:00Z) | >= 0.65 |"
        ));
    }

    #[test]
    fn render_outputs_embed_snapshot_warnings() {
        let warns = vec!["snapshot stale: saved_at x exceeds 48h".to_string()];
        let agg = TelemetryAggregate::default();
        let gate = GateReport {
            level: "L0",
            passed: vec![],
            failed: vec![],
            unknown: vec![],
        };
        let json = render_json(
            &agg,
            &gate,
            None,
            None,
            &warns,
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(json.contains("\"warnings\":[\"snapshot stale"));
        let md = render_md(
            &agg,
            &gate,
            None,
            None,
            &warns,
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(md.contains("## 证据诊断"));
        assert!(md.contains("- WARN: snapshot stale"));
        // 无警告时干净输出
        let md_clean = render_md(
            &agg,
            &gate,
            None,
            None,
            &[],
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(!md_clean.contains("证据诊断"));
        let json_clean = render_json(
            &agg,
            &gate,
            None,
            None,
            &[],
            &TriageReport::default(),
            None,
            &ReportMeasured::default(),
        );
        assert!(json_clean.contains("\"warnings\":[]"));
    }
    fn report_snapshot(saved_at: &str, churn: Option<f64>, pass1: Option<f64>) -> ReportSnapshot {
        ReportSnapshot {
            saved_at: saved_at.to_string(),
            churn_14d: churn,
            pass1,
        }
    }

    #[test]
    fn ratchet_warns_when_churn_rises_beyond_step() {
        let prev = report_snapshot("2026-12-05T00:00:00Z", Some(0.05), None);
        let cur = report_snapshot("2026-12-12T00:00:00Z", Some(0.15), None);
        let warns = ratchet_warnings(Some(&prev), &cur, NOW);
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("churn_14d deteriorated"));
    }

    #[test]
    fn ratchet_silent_within_churn_hysteresis() {
        let prev = report_snapshot("2026-12-05T00:00:00Z", Some(0.05), None);
        let cur = report_snapshot("2026-12-12T00:00:00Z", Some(0.09), None);
        assert!(ratchet_warnings(Some(&prev), &cur, NOW).is_empty());
    }

    #[test]
    fn ratchet_warns_when_pass1_drops_beyond_step() {
        let prev = report_snapshot("2026-12-05T00:00:00Z", None, Some(0.9));
        let cur = report_snapshot("2026-12-12T00:00:00Z", None, Some(0.8));
        let warns = ratchet_warnings(Some(&prev), &cur, NOW);
        assert_eq!(warns.len(), 1);
        assert!(warns[0].contains("pass1 deteriorated"));
    }

    #[test]
    fn ratchet_silent_when_pass1_improves_or_flat() {
        let prev = report_snapshot("2026-12-05T00:00:00Z", None, Some(0.8));
        let better = report_snapshot("2026-12-12T00:00:00Z", None, Some(0.95));
        let flat = report_snapshot("2026-12-12T00:00:00Z", None, Some(0.8));
        assert!(ratchet_warnings(Some(&prev), &better, NOW).is_empty());
        assert!(ratchet_warnings(Some(&prev), &flat, NOW).is_empty());
    }

    #[test]
    fn ratchet_silent_on_stale_or_unparseable_prev() {
        let cur = report_snapshot("2026-12-12T00:00:00Z", Some(0.5), Some(0.1));
        let stale = report_snapshot("2026-11-20T00:00:00Z", Some(0.1), Some(0.9));
        let bad_ts = report_snapshot("not a timestamp", Some(0.1), Some(0.9));
        assert!(ratchet_warnings(Some(&stale), &cur, NOW).is_empty());
        assert!(ratchet_warnings(Some(&bad_ts), &cur, NOW).is_empty());
        assert!(ratchet_warnings(None, &cur, NOW).is_empty());
    }

    #[test]
    fn ratchet_silent_when_either_side_lacks_value() {
        let prev = report_snapshot("2026-12-05T00:00:00Z", Some(0.1), None);
        let cur_no_pass1 = report_snapshot("2026-12-12T00:00:00Z", Some(0.1), None);
        let prev2 = report_snapshot("2026-12-05T00:00:00Z", None, Some(0.9));
        let cur_no_churn = report_snapshot("2026-12-12T00:00:00Z", None, Some(0.9));
        assert!(ratchet_warnings(Some(&prev), &cur_no_pass1, NOW).is_empty());
        assert!(ratchet_warnings(Some(&prev2), &cur_no_churn, NOW).is_empty());
    }

    #[test]
    fn report_snapshot_roundtrips_through_disk() {
        let dir = tempdir("report-ratchet");
        let path = dir.join("metrics/report-latest.json");
        let snap = report_snapshot("2026-12-12T00:00:00Z", Some(0.1), Some(0.95));
        save_report_snapshot(&path, &snap);
        assert_eq!(load_report_snapshot(&path), Some(snap));
    }

    #[test]
    fn load_report_snapshot_silent_on_missing_and_corrupt() {
        let dir = tempdir("report-ratchet");
        let missing = dir.join("nope.json");
        assert_eq!(load_report_snapshot(&missing), None);
        let corrupt = dir.join("corrupt.json");
        std::fs::write(&corrupt, "{not json").expect("write");
        assert_eq!(load_report_snapshot(&corrupt), None);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod triage_tests {
    use super::*;

    fn rec(steps: u64, tokens: u64, heals: u64) -> TelemetryRecord {
        TelemetryRecord {
            session: Some(format!("sess-{steps}-{tokens}-{heals}")),
            agent_authored: true,
            steps: Some(steps),
            tokens: Some(tokens),
            self_heals: Some(heals),
            audit_passed: None,
        }
    }

    #[test]
    fn triage_quiet_when_budgets_respected() {
        let records: Vec<_> = (0..4).map(|_| rec(10, 30_000, 0)).collect();
        // Churn-14d 实测达标(PHASE-8-CHURN14D-M1):有值且低于阈值时 insufficient 为空。
        let report = triage(&records, Some(0.05));
        assert!(report.alerts.is_empty());
        assert!(report.insufficient.is_empty());
    }

    #[test]
    fn churn_ratio_empty_window_is_none() {
        assert_eq!(churn_ratio(&[], 14 * 24 * 3600), None);
    }

    #[test]
    fn churn_ratio_zero_when_no_followup_touches_same_file() {
        let commits = vec![
            (1_000, vec!["a.rs".to_owned()]),
            (5_000, vec!["b.rs".to_owned()]),
        ];
        assert_eq!(churn_ratio(commits.as_slice(), 14 * 24 * 3600), Some(0.0));
    }

    #[test]
    fn churn_ratio_counts_in_window_rework() {
        let commits = vec![
            (1_000, vec!["a.rs".to_owned()]),
            (2_000, vec!["a.rs".to_owned(), "b.rs".to_owned()]),
            (3_000, vec!["c.rs".to_owned()]),
        ];
        assert_eq!(
            churn_ratio(commits.as_slice(), 14 * 24 * 3600),
            Some(1.0 / 3.0)
        );
    }

    #[test]
    fn churn_ratio_ignores_followup_beyond_window() {
        let day = 24 * 3600;
        let commits = vec![
            (0, vec!["a.rs".to_owned()]),
            (15 * day, vec!["a.rs".to_owned()]),
        ];
        assert_eq!(churn_ratio(commits.as_slice(), 14 * day), Some(0.0));
    }

    #[test]
    fn triage_flags_churn_up_above_threshold_with_matrix_copy() {
        let records: Vec<_> = (0..4).map(|_| rec(10, 30_000, 0)).collect();
        let report = triage(&records, Some(0.30));
        let signals: Vec<_> = report.alerts.iter().map(|a| a.signal).collect();
        assert_eq!(signals, ["churn_up"]);
        let entry = crate::triage::triage(crate::triage::TriageSignal::ChurnUp);
        let row = &report.alerts[0];
        assert_eq!(row.hypothesis, entry.hypothesis);
        assert_eq!(row.action, entry.actions.join("; "));
    }

    #[test]
    fn triage_churn_unavailable_goes_to_insufficient() {
        let records: Vec<_> = (0..4).map(|_| rec(10, 30_000, 0)).collect();
        let report = triage(&records, None);
        assert!(report.alerts.is_empty());
        assert_eq!(report.insufficient, ["Churn14d (git 不可得)"]);
    }

    #[test]
    fn triage_flags_step_and_token_spikes_from_matrix_table() {
        let mut records: Vec<_> = (0..3).map(|_| rec(50, 200_000, 0)).collect();
        records.push(rec(10, 30_000, 0));
        let report = triage(&records, None);
        let signals: Vec<_> = report.alerts.iter().map(|a| a.signal).collect();
        assert_eq!(signals, ["step_spike", "token_spike"]);
        // 文案必须来自手工查表模块的同一张矩阵(PHASE-8-META-TRIAGE-M1)。
        assert_eq!(
            report.alerts[0].hypothesis,
            crate::triage::triage(crate::triage::TriageSignal::OverConstraint).hypothesis
        );
        assert_eq!(
            report.alerts[1].hypothesis,
            crate::triage::triage(crate::triage::TriageSignal::Pass1DownTrrStable).hypothesis
        );
    }

    #[test]
    fn triage_flags_self_heal_storm() {
        let records: Vec<_> = (0..4).map(|_| rec(10, 30_000, 2)).collect();
        let report = triage(&records, None);
        assert_eq!(report.alerts.len(), 1);
        assert_eq!(report.alerts[0].signal, "self_heal_storm");
    }

    #[test]
    fn triage_insufficient_below_min_sample() {
        let records: Vec<_> = (0..2).map(|_| rec(90, 300_000, 3)).collect();
        let report = triage(&records, None);
        assert!(report.alerts.is_empty());
        assert_eq!(report.insufficient.len(), 5);
    }

    #[test]
    fn render_outputs_embed_triage() {
        let records: Vec<_> = (0..4).map(|_| rec(50, 30_000, 0)).collect();
        let report = triage(&records, None);
        let agg = aggregate(&records);
        let gate = check_parallel_gate(None, true);
        let json = render_json(
            &agg,
            &gate,
            None,
            None,
            &[],
            &report,
            None,
            &ReportMeasured::default(),
        );
        assert!(json.contains(r#""triage":{"alerts":[{"signal":"step_spike""#));
        assert!(json.contains(r#""thresholds":{"max_steps_median":25"#));
        let md = render_md(
            &agg,
            &gate,
            None,
            None,
            &[],
            &report,
            None,
            &ReportMeasured::default(),
        );
        assert!(md.contains("## 元环分诊(§6.3)"));
        assert!(md.contains("- step_spike:"));
        // insufficient 恒列(零幻觉)。
        let clean = TriageReport {
            alerts: Vec::new(),
            insufficient: vec!["DER (需 issue tracker)"],
        };
        let md_ins = render_md(
            &agg,
            &gate,
            None,
            None,
            &[],
            &clean,
            None,
            &ReportMeasured::default(),
        );
        assert!(md_ins.contains("- INSUFFICIENT: DER"));
    }

    #[test]
    fn report_gate_inputs_maps_proxies_to_judge_fields() {
        let inputs = report_gate_inputs(Some(1.0), Some(0.05), Some(900.0), Some(0.7));
        assert_eq!(inputs.trr, Some(1.0));
        assert_eq!(inputs.churn_14d, Some(0.05));
        assert_eq!(inputs.vt_median_min, Some(15.0));
        assert_eq!(inputs.pass1, Some(0.7));
        // M-6 修订:audit_clean 不再伪造,缺省 unknown(调用点实测回填)。
        assert_eq!(inputs.audit_clean, None);
        // 窗口天数不臆造:单次快照不满足连续 14 天窗口。
        assert_eq!(inputs.window_days, None);
        assert_eq!(inputs.der, None);
    }

    #[test]
    fn judge_with_report_proxies_resolves_metric_columns_but_stays_l0() {
        // check_fast/checkpoint 无源 → L1 门槛 unknown,等级仍 L0 且提前返回,
        // 指标列尚未核算(逐级全有才升)。
        let gate = judge_parallel_gate(&report_gate_inputs(
            Some(0.9),
            Some(0.97),
            Some(900.0),
            Some(0.76),
        ));
        assert_eq!(gate.level, "L0");
        assert!(gate.unknown.contains(&"check_fast_lt_2s"));
        assert!(gate.unknown.contains(&"checkpoint_drill"));
        // M-6 修订:audit_clean 也不再由 report 伪造,同样落 unknown。
        assert!(gate.unknown.contains(&"audit_clean"));
    }

    #[test]
    // L1 前置补齐(外部 gate-input 场景)后,report 代理指标列才进入核算:
    // trr 达标进 passed,churn/vt 超标进 failed,window 无源进 unknown → 停 L1。
    fn judge_with_l1_prereqs_and_report_proxies_resolves_l2_columns() {
        let mut inputs = report_gate_inputs(Some(0.9), Some(0.97), Some(900.0), Some(0.76));
        inputs.check_fast_ms = Some(500);
        inputs.checkpoint_drill_pass = Some(true);
        inputs.audit_clean = Some(true); // 实测回填后的前置齐备(M-6 修订)。
        let gate = judge_parallel_gate(&inputs);
        assert_eq!(gate.level, "L1");
        assert!(gate.passed.contains(&"trr_ge_085"));
        assert!(gate.failed.contains(&"churn_lt_012"));
        assert!(gate.failed.contains(&"vt_median_lt_10min"));
        assert!(gate.unknown.contains(&"window_14d"));
    }

    #[test]
    fn import_der_rejects_zero_ai_prs() {
        let raw = r#"{"ai_prs": 0, "escaped": []}"#;
        let err = import_der(raw).expect_err("zero ai_prs must be rejected");
        assert!(err.contains("ai_prs is zero"), "got: {err}");
    }

    #[test]
    fn import_der_counts_severities_and_ratio() {
        let raw = r#"{"ai_prs": 40, "escaped": [{"severity": "P0"}, {"severity": "P1"}, {"severity": "P2"}]}"#;
        let patch = import_der(raw).expect("valid der export");
        assert_eq!(patch.der, Some(3.0 / 40.0));
        assert_eq!(patch.p0_escapes, Some(1));
        assert_eq!(patch.p1_escapes, Some(1));
        assert_eq!(patch.keys(), vec!["der", "p0_escapes", "p1_escapes"]);
    }

    #[test]
    fn import_vt_median_even_average_of_middle_two() {
        let raw = r#"{"prs": [
            {"first_green_commit_min": 0, "approved_min": 10},
            {"first_green_commit_min": 0, "approved_min": 20},
            {"first_green_commit_min": 0, "approved_min": 30},
            {"first_green_commit_min": 0, "approved_min": 100}
        ]}"#;
        let patch = import_vt(raw).expect("valid vt export");
        assert_eq!(patch.vt_median_min, Some(25.0));
    }

    #[test]
    fn import_vt_rejects_empty_prs() {
        let err = import_vt(r#"{"prs": []}"#).expect_err("empty prs must be rejected");
        assert!(err.contains("empty prs"), "got: {err}");
    }

    #[test]
    fn import_hce_rejects_out_of_range_pass1() {
        let err = import_hce(r#"{"pass1_full": 1.5, "pass1_raw": 0.4}"#)
            .expect_err("out-of-range pass1 must be rejected");
        assert!(err.contains("out of range"), "got: {err}");
    }

    #[test]
    fn import_hce_computes_delta_pp() {
        let patch =
            import_hce(r#"{"pass1_full": 0.62, "pass1_raw": 0.40}"#).expect("valid hce export");
        assert!((patch.hce_pp.expect("hce set") - 22.0).abs() < 1e-9);
    }

    #[test]
    fn evidence_import_merges_only_patch_keys_and_preserves_rest() {
        let dir = std::env::temp_dir().join(format!("forma-evimport-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("external.json");
        std::fs::write(&path, r#"{"source": "human", "trr": 0.9}"#).unwrap();
        let patch = import_hce(r#"{"pass1_full": 0.6, "pass1_raw": 0.4}"#).unwrap();
        let keys = evidence_import(&path, &[patch]).unwrap();
        assert_eq!(keys, vec!["hce_pp"]);
        let raw = std::fs::read_to_string(&path).unwrap();
        let ev: ExternalEvidence = serde_json::from_str(&raw).unwrap();
        assert_eq!(ev.source.as_deref(), Some("human"));
        assert_eq!(ev.trr, Some(0.9));
        assert!((ev.hce_pp.expect("hce set") - 20.0).abs() < 1e-9);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
