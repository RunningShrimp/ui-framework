//! `forma bench --gate` 性能棘轮门禁(H-M4)。
//!
//! 规范锚点:ai-native §2.4 工具表(`forma bench --gate`,`--baseline <file>` `--json`)
//! 与 §2.5 `FormaDiagnosticEnvelope`;core-engine 性能红线表(120Hz P99 帧时、L1 文本缓存
//! 命中率、TTFF、内存)与 Phase 1 验收门禁(10,000 项虚拟列表)。实现级设计见
//! `docs/design/PHASE-3-HARNESS-H4-BENCH-GATE.md`。
//!
//! # 设计边界
//! - 内建负载是回收式虚拟列表:数据一万项,只实例化可视行;
//! - 计时经 [`Stopwatch`] 注入,测试不依赖墙钟;
//! - 帧循环不读任何指标;判定是纯函数 [`evaluate`];
//! - `--json` 输出一个诊断信封,否则输出 markdown 表。

use std::collections::BTreeMap;
use std::fmt;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use forma_engine::FrameEngine;
use forma_kernel::{FormaError, FramePhase, InsertPos, NodeId, ReactiveGraph};
use forma_layout::{Dimension, FlexDirection, Overflow, Point, Size, Style};
use serde::{Deserialize, Serialize};

use crate::{EXIT_OK, EXIT_PERF};

/// 负载数据项数(规范 Phase 1 验收门禁:10,000 项虚拟列表)。
pub const BENCH_ITEMS: usize = 10_000;
/// 行高(dp)。
pub const BENCH_ROW_H: f32 = 32.0;
/// 滚动阶段帧数(3 秒 @120 Hz)。
pub const BENCH_SCROLL_FRAMES: u32 = 360;
/// 缩放阶段帧数(2.5 秒;帧数太少时最近秩 P99 退化为最大值)。
pub const BENCH_RESIZE_FRAMES: u32 = 300;
/// 重复测量遍数:时间类取稳态 P99 最小的一遍,字节类取最大值(ai-native §2.4 门禁须可重复)。
pub const BENCH_REPETITIONS: u32 = 5;
/// 每帧滚动距离(dp,1200 dp/s @120 Hz)。
pub const BENCH_SCROLL_PX: f32 = 10.0;
/// TTFF 红线(ms)。
pub const TTFF_LIMIT_MS: f64 = 150.0;
/// 稳态帧时 P99 红线(ms)。
pub const FRAME_P99_LIMIT_MS: f64 = 8.33;
/// 稳态帧时 P95 红线(ms)。
pub const FRAME_P95_LIMIT_MS: f64 = 6.5;
/// L1 文本缓存命中率红线(下限,缩放阶段)。
pub const L1_HIT_RATE_MIN: f64 = 0.95;
/// 内存红线(字节)。
pub const MEMORY_LIMIT_BYTES: u64 = 20 * 1024 * 1024;
/// 全程预算(ms)。
pub const DURATION_LIMIT_MS: f64 = 45_000.0;
/// 基线比较容差(相对):字节类与命中率。
pub const BASELINE_TOLERANCE: f64 = 0.05;
/// 时间类指标相对基线的漂移提示阈值(相对)。只出 info 级诊断,不判失败。
pub const TIMING_DRIFT_REPORT_THRESHOLD: f64 = 0.50;
/// 信封 schema 版本。
pub const SCHEMA_VERSION: &str = "1.1";

/// 校准参考负载数据项数(校准化相对计时;H4-BENCH-GATE §5)。
pub const CAL_ITEMS: usize = 32;
/// 校准参考负载滚动帧数。
pub const CAL_SCROLL_FRAMES: u32 = 16;
/// 校准参考负载缩放帧数。
pub const CAL_RESIZE_FRAMES: u32 = 2;
/// 信封里的工具名。
pub const TOOL_NAME: &str = "forma/bench";

/// TTFF 越线。
pub const CODE_TTFF_OVER: &str = "FORMA_BENCH_TTFF_OVER";
/// P99 帧时越线。
pub const CODE_FRAME_P99_OVER: &str = "FORMA_BENCH_FRAME_P99_OVER";
/// P95 帧时越线。
pub const CODE_FRAME_P95_OVER: &str = "FORMA_BENCH_FRAME_P95_OVER";
/// L1 命中率低于红线。
pub const CODE_L1_HIT_RATE_UNDER: &str = "FORMA_BENCH_L1_HIT_RATE_UNDER";
/// 内存越线。
pub const CODE_RSS_OVER: &str = "FORMA_BENCH_RSS_OVER";
/// 全程超预算。
pub const CODE_DURATION_OVER: &str = "FORMA_BENCH_DURATION_OVER";
/// 相对基线退化。
pub const CODE_BASELINE_REGRESSION: &str = "FORMA_BENCH_BASELINE_REGRESSION";
/// 当前平台读不到常驻内存(info 级)。
pub const CODE_RSS_UNAVAILABLE: &str = "FORMA_BENCH_RSS_UNAVAILABLE";
/// 时间类指标相对基线漂移(info 级,不判失败)。
pub const CODE_TIMING_DRIFT: &str = "FORMA_BENCH_TIMING_DRIFT";

const VIEWPORT_W: f32 = 800.0;
const VIEWPORT_H: f32 = 600.0;
const RESIZE_STEP: f32 = 4.0;
const DOC_ENGINE: &str = "docs/architecture/core-engine-and-ergonomic-api.md";
const DOC_HARNESS: &str = "docs/architecture/ai-native-harness-and-governance.md";

/// 观测时钟(详设 §2.4)。只用于测量,不进入帧循环。
pub trait Stopwatch {
    /// 单调时间戳(纳秒)。
    fn now_ns(&mut self) -> u64;
}

/// 墙钟(`Instant`)。
pub struct WallStopwatch {
    origin: Instant,
}

impl WallStopwatch {
    /// 从现在起计时。
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for WallStopwatch {
    fn default() -> Self {
        Self::new()
    }
}

impl Stopwatch for WallStopwatch {
    fn now_ns(&mut self) -> u64 {
        self.origin.elapsed().as_nanos() as u64
    }
}

/// bench 运行错误(引擎错误或基线文件 I/O)。
#[derive(Debug)]
pub enum BenchError {
    /// 帧循环或树操作返回的内核错误。
    Engine(FormaError),
    /// 基线文件读写或格式错误。
    Io(String),
}

impl fmt::Display for BenchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Engine(error) => write!(f, "bench workload failed: {error}"),
            Self::Io(message) => write!(f, "{message}"),
        }
    }
}

impl From<FormaError> for BenchError {
    fn from(error: FormaError) -> Self {
        Self::Engine(error)
    }
}

/// `forma bench` 参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BenchConfig {
    /// 越线时以非零退出码阻断;否则只报告。
    pub gate: bool,
    /// 输出诊断信封 JSON。
    pub json: bool,
    /// 负载数据项数。
    pub items: usize,
    /// 滚动阶段帧数。
    pub scroll_frames: u32,
    /// 缩放阶段帧数。
    pub resize_frames: u32,
    /// 请求 GPU 后端(ADR-011;等义 `FORMA_GPU=1`,适配器不可用自动落 CPU)。
    pub gpu: bool,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            gate: false,
            json: false,
            items: BENCH_ITEMS,
            scroll_frames: BENCH_SCROLL_FRAMES,
            resize_frames: BENCH_RESIZE_FRAMES,
            gpu: false,
        }
    }
}

impl BenchConfig {
    fn validate(&self) -> Result<(), BenchError> {
        if self.items <= visible_rows() {
            return Err(BenchError::Io(format!(
                "--items must be greater than {} (实例化行数)",
                visible_rows()
            )));
        }
        if self.scroll_frames == 0 || self.resize_frames == 0 {
            return Err(BenchError::Io(
                "--scroll-frames and --resize-frames must be at least 1".to_owned(),
            ));
        }
        Ok(())
    }
}

/// 实例化行数:可视行 + 1(详设 §2.2)。
pub fn visible_rows() -> usize {
    (VIEWPORT_H / BENCH_ROW_H).ceil() as usize + 1
}

/// 度量结果(详设 §2.3;`None` 序列化为 `null`)。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    /// 冷启动首帧耗时(ms)。
    pub ttff_ms: f64,
    /// 滚动阶段稳态帧时 P99(ms)。
    pub frame_p99_ms: f64,
    /// 滚动阶段稳态帧时 P95(ms)。
    pub frame_p95_ms: f64,
    /// 缩放阶段帧时 P99(ms)。
    pub resize_p99_ms: f64,
    /// 缩放阶段 L1 命中率;阶段内无查找时为空。
    pub l1_hit_rate: Option<f64>,
    /// 滚动阶段 L1 命中率。
    pub scroll_l1_hit_rate: Option<f64>,
    /// 进程常驻内存(字节);当前平台读不到时为空。
    pub rss_bytes: Option<u64>,
    /// 像素缓冲 + 留存场景字节(内存下界)。
    pub structural_bytes: u64,
    /// CLI 可执行文件字节数。
    pub artifact_bytes: Option<u64>,
    /// 全程耗时(ms)。
    pub duration_ms: f64,
    /// 校准参考负载每帧微秒(机器速度标尺;1.1 起出现,旧基线缺省 0)。
    #[serde(default)]
    pub ref_load_us: f64,
    /// 滚动 P99 的无量纲相对帧时(`frame_p99_ms / ref_load_ms`;旧基线缺省 0)。
    #[serde(default)]
    pub frame_p99_norm: f64,
    /// ttff 的无量纲相对值(`ttff_ms / ref_load_ms`;旧基线缺省 0;1.2 起出现)。
    #[serde(default)]
    pub ttff_norm: f64,
    /// 滚动 P95 的无量纲相对值;旧基线缺省 0。
    #[serde(default)]
    pub frame_p95_norm: f64,
    /// 缩放 P99 的无量纲相对值;旧基线缺省 0。
    #[serde(default)]
    pub resize_p99_norm: f64,
}

/// 逐指标标尺归一(`value_ms / ref_ms_per_frame`;参考无效时退化 0)。
fn normalize_all(metrics: &mut Metrics, ref_ms_per_frame: f64) {
    metrics.frame_p99_norm = normalize_ratio(metrics.frame_p99_ms, ref_ms_per_frame);
    metrics.ttff_norm = normalize_ratio(metrics.ttff_ms, ref_ms_per_frame);
    metrics.frame_p95_norm = normalize_ratio(metrics.frame_p95_ms, ref_ms_per_frame);
    metrics.resize_p99_norm = normalize_ratio(metrics.resize_p99_ms, ref_ms_per_frame);
}

/// 负载描述。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workload {
    name: String,
    items: usize,
    rows: usize,
    scroll_frames: u32,
    resize_frames: u32,
    scroll_px: f32,
    viewport: String,
    backend: String,
    /// 重复测量遍数。
    repetitions: u32,
}

/// 单个相位的耗时统计(微秒)。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhaseStat {
    mean_us: f64,
    max_us: f64,
}

/// 诊断条目(字段对齐 ai-native §2.5)。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// 诊断码。
    pub code: String,
    /// 诊断指纹(`fnv1a64:` + 16 位十六进制)。
    pub fingerprint: String,
    /// `error` 或 `info`。
    pub severity: String,
    /// 类别。
    pub category: String,
    /// 违反的不变量(本工具不产生)。
    pub invariant: Option<String>,
    /// 切片(本工具不产生)。
    pub slice: Option<String>,
    /// 位置(本工具不产生)。
    pub location: Option<String>,
    /// 节点(本工具不产生)。
    pub node_id: Option<String>,
    /// 人类可读原因。
    pub reason: String,
    /// 上下文片段(失败诊断附 P0–P7 相位剖析)。
    pub context_snippet: Option<String>,
    /// 建议补丁(本工具不产生)。
    pub suggested_patch: Option<String>,
    /// 规范出处。
    pub doc_ref: Option<String>,
    /// 是否可自动修复。
    pub fixable: bool,
}

/// 棘轮计数(字段对齐 ai-native §2.5)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ratchet {
    /// 基线里的 error 级诊断数。
    pub baseline_violations: u32,
    /// 本次的 error 级诊断数。
    pub current_violations: u32,
    /// 基线没有、本次出现的诊断码数。
    pub new_violations: u32,
    /// 基线有、本次消失的诊断码数。
    pub resolved_violations: u32,
    /// 本次可以成为新基线(无新增且无退化)。
    pub can_tighten: bool,
}

/// 诊断信封(ai-native §2.5 + 度量块)。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    schema_version: String,
    tool: String,
    mode: String,
    status: String,
    exit_code: i32,
    truncated: bool,
    token_estimate: u32,
    diagnostics: Vec<Diagnostic>,
    ratchet: Ratchet,
    workload: Workload,
    metrics: Metrics,
    profile: BTreeMap<String, PhaseStat>,
}

impl Envelope {
    /// 信封进程退出码(规范退出码表:0 通过,4 性能/预算红线)。
    pub fn exit_code(&self) -> i32 {
        self.exit_code
    }

    /// 诊断信封 JSON。
    ///
    /// 类型均为基本类型,序列化失败只可能是程序错误;此时退化为空对象,
    /// 不让一个格式问题吞掉度量结果之外的诊断信息。
    pub fn to_json(&self) -> String {
        let mut json = serde_json::to_string_pretty(self).unwrap_or_default();
        if json.is_empty() {
            json = String::from("{}");
        }
        json
    }

    /// 供测试与调用方读取的度量。
    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    /// 工具名。
    pub fn tool(&self) -> &str {
        &self.tool
    }

    /// `gate` 或 `report`。
    pub fn mode(&self) -> &str {
        &self.mode
    }

    /// `pass` 或 `fail`。
    pub fn status(&self) -> &str {
        &self.status
    }

    /// token 估算(JSON 字符数 / 4)。
    pub fn token_estimate(&self) -> u32 {
        self.token_estimate
    }
}

/// FNV-1a 64 位(稳定、确定性;仓库没有 SHA-256 实现,不为指纹引入依赖)。
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
    }
    hash
}

/// 指纹:诊断码 + 度量键。
fn fingerprint(code: &str, key: &str) -> String {
    let mut bytes = Vec::with_capacity(code.len() + key.len() + 1);
    bytes.extend_from_slice(code.as_bytes());
    bytes.push(b'\0');
    bytes.extend_from_slice(key.as_bytes());
    format!("fnv1a64:{:016x}", fnv1a(&bytes))
}

/// error 级诊断。
/// error 级诊断:计入违规,决定退出码。
fn error(code: &str, key: &str, reason: String, doc_ref: &str) -> Diagnostic {
    diagnostic("error", code, key, reason, doc_ref)
}

/// info 级诊断:只提示,不计入违规。
fn info(code: &str, key: &str, reason: String, doc_ref: &str) -> Diagnostic {
    diagnostic("info", code, key, reason, doc_ref)
}

fn diagnostic(severity: &str, code: &str, key: &str, reason: String, doc_ref: &str) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        fingerprint: fingerprint(code, key),
        severity: severity.to_owned(),
        category: String::from("performance_budget"),
        invariant: None,
        slice: None,
        location: None,
        node_id: None,
        reason,
        context_snippet: None,
        suggested_patch: None,
        doc_ref: Some(doc_ref.to_owned()),
        fixable: false,
    }
}

/// 附加 P0–P7 相位剖析(规范:退出码 4 须附帧遥测剖析)。
fn with_context(mut diagnostic: Diagnostic, context: &str) -> Diagnostic {
    diagnostic.context_snippet = Some(context.to_owned());
    diagnostic
}

/// 校准化相对计时(H4-BENCH-GATE §5):值除以参考负载每帧毫秒,得无量纲比值;
/// 参考负载无效(≤ 0)时返回 0.0(如实退化,不伪造归一值)。
#[must_use]
pub fn normalize_ratio(value_ms: f64, ref_ms_per_frame: f64) -> f64 {
    if ref_ms_per_frame.is_finite() && ref_ms_per_frame > 0.0 {
        value_ms / ref_ms_per_frame
    } else {
        0.0
    }
}

/// 最近秩百分位:升序第 `ceil(p × n)` 个;空样本或非法 p 返回 `None`。
#[must_use]
pub fn percentile(samples: &[f64], p: f64) -> Option<f64> {
    if samples.is_empty() || !(0.0..=1.0).contains(&p) {
        return None;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (p * sorted.len() as f64).ceil().max(1.0) as usize;
    sorted.get(rank - 1).copied()
}

/// 命中率 = 命中 / (命中 + 未中);无查找时为 `None`。
pub fn hit_rate(hits: u64, misses: u64) -> Option<f64> {
    let total = hits.saturating_add(misses);
    (total > 0).then(|| hits as f64 / total as f64)
}

/// 读进程常驻内存(字节)。
///
/// 只在 Linux 上可读:`/proc/self/smaps_rollup` 的 `Rss:` 行(已含页大小,
/// 不依赖 `sysconf`)。其他平台没有 std 接口,红线禁 `unsafe`,返回 `None`。
pub fn resident_bytes() -> Option<u64> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let text = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    let rss_line = text.lines().find(|line| line.starts_with("Rss:"))?;
    let kib: u64 = rss_line.split_whitespace().nth(1)?.parse().ok()?;
    kib.checked_mul(1024)
}

/// CLI 可执行文件字节数(`current_exe` 元数据)。
///
/// 口径注(M-11 评审澄清):这是 bench 工具自身二进制的体积,按
/// PHASE-3-HARNESS-H4-BENCH-GATE §3 只入基线棘轮、**无绝对红线**;
/// core-engine L831 的「应用单文件 <6 MB」红线对象是 shell 应用产物
/// (发布流水线测量),不是本字段——不要把两者混为一谈。
pub fn artifact_bytes() -> Option<u64> {
    std::env::current_exe()
        .ok()?
        .metadata()
        .ok()
        .map(|meta| meta.len())
}

fn metric_value(metrics: &Metrics, key: &str) -> Option<f64> {
    Some(match key {
        "ttff_ms" => metrics.ttff_ms,
        "frame_p99_ms" => metrics.frame_p99_ms,
        "frame_p95_ms" => metrics.frame_p95_ms,
        "resize_p99_ms" => metrics.resize_p99_ms,
        "l1_hit_rate" => metrics.l1_hit_rate?,
        "scroll_l1_hit_rate" => metrics.scroll_l1_hit_rate?,
        "rss_bytes" => metrics.rss_bytes? as f64,
        "structural_bytes" => metrics.structural_bytes as f64,
        "artifact_bytes" => metrics.artifact_bytes? as f64,
        "duration_ms" => metrics.duration_ms,
        _ => return None,
    })
}

/// 判定(纯函数):绝对红线 + 基线棘轮,返回诊断与棘轮计数。
///
/// 不带 `--gate` 时调用方丢弃退出码,诊断照常产出。
pub fn evaluate(metrics: &Metrics, baseline: Option<&Envelope>) -> (Vec<Diagnostic>, Ratchet) {
    let mut diagnostics = Vec::new();
    if metrics.ttff_ms >= TTFF_LIMIT_MS {
        diagnostics.push(error(
            CODE_TTFF_OVER,
            "ttff_ms",
            format!(
                "冷启动首帧 {:.2} ms 达到或超过红线 {} ms",
                metrics.ttff_ms, TTFF_LIMIT_MS
            ),
            &format!("{DOC_ENGINE}#L830"),
        ));
    }
    if metrics.frame_p99_ms >= FRAME_P99_LIMIT_MS {
        diagnostics.push(error(
            CODE_FRAME_P99_OVER,
            "frame_p99_ms",
            format!(
                "滚动阶段帧时 P99 {:.2} ms 达到或超过红线 {} ms",
                metrics.frame_p99_ms, FRAME_P99_LIMIT_MS
            ),
            &format!("{DOC_ENGINE}#L834"),
        ));
    }
    if metrics.frame_p95_ms >= FRAME_P95_LIMIT_MS {
        diagnostics.push(error(
            CODE_FRAME_P95_OVER,
            "frame_p95_ms",
            format!(
                "滚动阶段帧时 P95 {:.2} ms 达到或超过红线 {} ms",
                metrics.frame_p95_ms, FRAME_P95_LIMIT_MS
            ),
            &format!("{DOC_ENGINE}#L834"),
        ));
    }
    if let Some(rate) = metrics.l1_hit_rate
        && rate <= L1_HIT_RATE_MIN
    {
        diagnostics.push(error(
            CODE_L1_HIT_RATE_UNDER,
            "l1_hit_rate",
            format!(
                "缩放阶段 L1 文本缓存命中率 {:.1}% 未高于红线 {:.0}%",
                rate * 100.0,
                L1_HIT_RATE_MIN * 100.0
            ),
            &format!("{DOC_ENGINE}#L835"),
        ));
    }
    match metrics.rss_bytes {
        Some(rss) if rss >= MEMORY_LIMIT_BYTES => diagnostics.push(error(
            CODE_RSS_OVER,
            "rss_bytes",
            format!(
                "常驻内存 {:.2} MB 达到或超过红线 {:.0} MB",
                rss as f64 / 1_048_576.0,
                MEMORY_LIMIT_BYTES as f64 / 1_048_576.0
            ),
            &format!("{DOC_ENGINE}#L846"),
        )),
        None if metrics.structural_bytes >= MEMORY_LIMIT_BYTES => diagnostics.push(error(
            CODE_RSS_OVER,
            "rss_bytes",
            format!(
                "像素缓冲与留存场景已占 {:.2} MB(内存下界),超过红线 {:.0} MB",
                metrics.structural_bytes as f64 / 1_048_576.0,
                MEMORY_LIMIT_BYTES as f64 / 1_048_576.0
            ),
            &format!("{DOC_ENGINE}#L846"),
        )),
        None => diagnostics.push(info(
            CODE_RSS_UNAVAILABLE,
            "rss_bytes",
            String::from("当前平台没有 std 接口可读常驻内存;内存只按像素缓冲与留存场景的下界判定"),
            &format!("{DOC_ENGINE}#L846"),
        )),
        Some(_) => {}
    }
    if metrics.duration_ms > DURATION_LIMIT_MS {
        diagnostics.push(error(
            CODE_DURATION_OVER,
            "duration_ms",
            format!(
                "全程 {:.0} ms 超出预算 {} ms",
                metrics.duration_ms, DURATION_LIMIT_MS
            ),
            &format!("{DOC_HARNESS}#L259"),
        ));
    }

    let mut regressed = false;
    if let Some(baseline) = baseline {
        // 会判失败的退化只看确定性指标(命中率、字节)。时间类不参与:尾延迟与冷启动
        // 随机器负载起伏,实测同一台机器连续运行可差 ×1.8,任何容差下都会把噪声
        // 当成退化;时间类只提示。`duration_ms` 是墙钟总时长,只对 45 s 预算负责。
        const KEYS: [(&str, bool); 5] = [
            ("l1_hit_rate", false),
            ("scroll_l1_hit_rate", false),
            ("rss_bytes", true),
            ("structural_bytes", true),
            ("artifact_bytes", true),
        ];
        for (key, lower_is_better) in KEYS {
            let (Some(now), Some(before)) = (
                metric_value(metrics, key),
                metric_value(&baseline.metrics, key),
            ) else {
                continue;
            };
            let worse = if lower_is_better {
                now > before * (1.0 + BASELINE_TOLERANCE)
            } else {
                now < before * (1.0 - BASELINE_TOLERANCE)
            };
            if worse {
                regressed = true;
                diagnostics.push(error(
                    CODE_BASELINE_REGRESSION,
                    key,
                    format!(
                        "相对基线退化:{key} 由 {before:.4} 变为 {now:.4}(容差 ±{:.0}%)",
                        BASELINE_TOLERANCE * 100.0
                    ),
                    DOC_HARNESS,
                ));
            }
        }
        const TIMING_KEYS: [&str; 4] = ["ttff_ms", "frame_p99_ms", "frame_p95_ms", "resize_p99_ms"];
        for key in TIMING_KEYS {
            let (Some(now), Some(before)) = (
                metric_value(metrics, key),
                metric_value(&baseline.metrics, key),
            ) else {
                continue;
            };
            if now > before * (1.0 + TIMING_DRIFT_REPORT_THRESHOLD) {
                diagnostics.push(info(
                    CODE_TIMING_DRIFT,
                    key,
                    format!(
                        "时间类指标相对基线漂移:{key} 由 {before:.4} 变为 {now:.4}(只提示,不判失败)"
                    ),
                    DOC_HARNESS,
                ));
            }
        }
    }

    fn error_codes(diagnostics: &[Diagnostic]) -> std::collections::BTreeSet<String> {
        diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == "error")
            .map(|diagnostic| diagnostic.code.clone())
            .collect()
    }
    let current_errors = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == "error")
        .count() as u32;
    let current_codes = error_codes(&diagnostics);
    let (baseline_count, new, resolved) = match baseline {
        Some(baseline) => {
            let before_codes = error_codes(&baseline.diagnostics);
            (
                before_codes.len() as u32,
                current_codes.difference(&before_codes).count() as u32,
                before_codes.difference(&current_codes).count() as u32,
            )
        }
        None => (0, current_errors, 0),
    };
    let ratchet = Ratchet {
        baseline_violations: baseline_count,
        current_violations: current_errors,
        new_violations: new,
        resolved_violations: resolved,
        can_tighten: new == 0 && !regressed,
    };
    (diagnostics, ratchet)
}

/// P0–P7 相位剖析(全程均值与峰值,微秒)。
fn profile(engine: &FrameEngine) -> BTreeMap<String, PhaseStat> {
    let stats = engine.telemetry();
    let mut out = BTreeMap::new();
    for phase in FramePhase::all() {
        out.insert(
            phase.name().to_owned(),
            PhaseStat {
                mean_us: stats.mean_ns(phase) as f64 / 1000.0,
                max_us: stats.max_ns(phase) as f64 / 1000.0,
            },
        );
    }
    out
}

/// 剖析文本(失败诊断的上下文片段)。
fn profile_snippet(profile: &BTreeMap<String, PhaseStat>) -> String {
    let mut out = String::new();
    for (name, stat) in profile {
        let _ = write!(
            out,
            "{name} 均值 {:.0}µs 峰值 {:.0}µs; ",
            stat.mean_us, stat.max_us
        );
    }
    out
}

fn label(index: usize) -> String {
    format!("Row {index} · 项目 {index}")
}

fn fixed(width: f32, height: f32) -> Style {
    Style {
        size: Size {
            width: Dimension::length(width),
            height: Dimension::length(height),
        },
        flex_shrink: 0.0,
        ..Style::default()
    }
}

/// 回收式虚拟列表负载(详设 §2.2):数据全部在模型里,只实例化可视行。
struct VirtualList {
    root: NodeId,
    scroller: NodeId,
    top_pad: NodeId,
    bottom_pad: NodeId,
    texts: Vec<NodeId>,
    shown: Vec<usize>,
    items: usize,
    first: usize,
    top_pad_height: f32,
}

impl VirtualList {
    fn new(engine: &mut FrameEngine, items: usize) -> Result<Self, BenchError> {
        let root = engine.tree.create_node();
        let scroller = engine.tree.create_node();
        let top_pad = engine.tree.create_node();
        let bottom_pad = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, scroller, InsertPos::Append)?;
        engine
            .tree
            .insert_child(scroller, top_pad, InsertPos::Append)?;
        engine
            .tree
            .insert_child(scroller, bottom_pad, InsertPos::Append)?;

        engine.styles.insert(
            root,
            Style {
                flex_direction: FlexDirection::Column,
                ..fixed(VIEWPORT_W, VIEWPORT_H)
            },
        );
        // 滚动容器:纵向裁剪(ADR-007:滚动偏移 + 裁剪,不产生布局变化)。
        engine.styles.insert(
            scroller,
            Style {
                flex_direction: FlexDirection::Column,
                overflow: Point {
                    x: Overflow::Visible,
                    y: Overflow::Hidden,
                },
                ..fixed(VIEWPORT_W, VIEWPORT_H)
            },
        );
        engine.colors.insert(scroller, [250, 250, 250, 255]);
        engine.styles.insert(top_pad, fixed(VIEWPORT_W, 0.0));
        engine.styles.insert(
            bottom_pad,
            fixed(
                VIEWPORT_W,
                (items.saturating_sub(visible_rows()) as f32) * BENCH_ROW_H,
            ),
        );

        let rows = visible_rows();
        let mut texts = Vec::with_capacity(rows);
        for index in 0..rows {
            let fill = engine.tree.create_node();
            let text = engine.tree.create_node();
            engine
                .tree
                .insert_child(scroller, fill, InsertPos::Append)?;
            engine.tree.insert_child(fill, text, InsertPos::Append)?;
            engine.styles.insert(fill, fixed(VIEWPORT_W, BENCH_ROW_H));
            engine.styles.insert(text, Style::default());
            engine.colors.insert(
                fill,
                if index % 2 == 0 {
                    [255, 255, 255, 255]
                } else {
                    [243, 244, 246, 255]
                },
            );
            engine.colors.insert(text, [24, 24, 27, 255]);
            engine.set_leaf_text(text, label(index), 14.0, 400, Some(20.0));
            texts.push(text);
        }
        Ok(Self {
            root,
            scroller,
            top_pad,
            bottom_pad,
            texts,
            shown: (0..rows).collect(),
            items,
            first: 0,
            top_pad_height: 0.0,
        })
    }

    /// 滚到 `offset`:占位高度与行文案只在可视窗口跨行时改写。
    fn scroll_to(&mut self, engine: &mut FrameEngine, offset: f32) -> Result<(), BenchError> {
        let first = (offset.max(0.0) / BENCH_ROW_H).floor() as usize;
        if first != self.first {
            self.first = first;
            self.top_pad_height = first as f32 * BENCH_ROW_H;
            engine
                .styles
                .insert(self.top_pad, fixed(VIEWPORT_W, self.top_pad_height));
            let remaining = self.items.saturating_sub(first + self.texts.len());
            engine.styles.insert(
                self.bottom_pad,
                fixed(VIEWPORT_W, remaining as f32 * BENCH_ROW_H),
            );
            // 样式表直写不经引擎写入口,布局指纹看不到,必须显式失效。
            engine.invalidate_layout();
            for (slot, text) in self.texts.iter().enumerate() {
                let index = first + slot;
                if self.shown[slot] != index {
                    engine.set_leaf_text(*text, label(index), 14.0, 400, Some(20.0));
                    self.shown[slot] = index;
                }
            }
        }
        engine.set_scroll_offset(self.scroller, offset)?;
        Ok(())
    }
}

fn l1_delta(before: (u64, u64), after: (u64, u64)) -> (u64, u64) {
    (
        after.0.saturating_sub(before.0),
        after.1.saturating_sub(before.1),
    )
}

fn l1_counters(engine: &FrameEngine) -> (u64, u64) {
    let stats = engine.text.cache_stats();
    (stats.shape_hits, stats.shape_misses)
}

/// GPU 请求通道合并:CLI flag 或 `FORMA_GPU=1` 环境变量任一为真即请求(详设 §2)。
fn prefer_gpu(config: &BenchConfig) -> bool {
    config.gpu || forma_render::gpu_env_requested()
}

/// 一遍负载的度量。
struct Run {
    metrics: Metrics,
    profile: BTreeMap<String, PhaseStat>,
}

/// 跑一遍负载:冷启动首帧 + 滚动阶段 + 缩放阶段。
///
/// 首帧同时是 TTFF 的终点,不计入稳态样本;两个阶段的帧时样本分开统计。
fn measure_once(config: &BenchConfig, stopwatch: &mut dyn Stopwatch) -> Result<Run, BenchError> {
    let started = stopwatch.now_ns();
    let mut engine = FrameEngine::new(Size {
        width: VIEWPORT_W,
        height: VIEWPORT_H,
    });
    engine.backend =
        forma_render::make_backend(VIEWPORT_W as u16, VIEWPORT_H as u16, prefer_gpu(config));
    let mut list = VirtualList::new(&mut engine, config.items)?;
    let graph = ReactiveGraph::new();
    let _owner = graph.owner();
    engine.tick(&graph, list.root)?;
    let first_frame = stopwatch.now_ns();

    let mut scroll_samples = Vec::with_capacity(config.scroll_frames as usize);
    let l1_before_scroll = l1_counters(&engine);
    for frame in 0..config.scroll_frames {
        let began = stopwatch.now_ns();
        list.scroll_to(&mut engine, frame as f32 * BENCH_SCROLL_PX)?;
        engine.tick(&graph, list.root)?;
        let ended = stopwatch.now_ns();
        scroll_samples.push(ended.saturating_sub(began) as f64 / 1_000_000.0);
    }
    let l1_scroll = l1_delta(l1_before_scroll, l1_counters(&engine));

    let mut resize_samples = Vec::with_capacity(config.resize_frames as usize);
    let l1_before_resize = l1_counters(&engine);
    for frame in 0..config.resize_frames {
        // 宽度按 +4, +4, −4, −4 往复(窗口拖拽微调);高度与行数不变。
        let step = [RESIZE_STEP, RESIZE_STEP, -RESIZE_STEP, -RESIZE_STEP][frame as usize % 4];
        engine.set_viewport(Size {
            width: VIEWPORT_W + step,
            height: VIEWPORT_H,
        })?;
        let began = stopwatch.now_ns();
        engine.tick(&graph, list.root)?;
        let ended = stopwatch.now_ns();
        resize_samples.push(ended.saturating_sub(began) as f64 / 1_000_000.0);
    }
    let l1_resize = l1_delta(l1_before_resize, l1_counters(&engine));
    // 每遍以一次终点读数收尾:遍内读数次数固定,便于按脚本时钟推算。
    stopwatch.now_ns();

    let watermark = engine.memory_watermark();
    // 校准位由 run_bench 统一填(参考负载属进程级,非单遍);单遍缺省 0。
    let metrics = Metrics {
        ref_load_us: 0.0,
        frame_p99_norm: 0.0,
        ttff_norm: 0.0,
        frame_p95_norm: 0.0,
        resize_p99_norm: 0.0,
        ttff_ms: first_frame.saturating_sub(started) as f64 / 1_000_000.0,
        frame_p99_ms: percentile(&scroll_samples, 0.99).unwrap_or(0.0),
        frame_p95_ms: percentile(&scroll_samples, 0.95).unwrap_or(0.0),
        resize_p99_ms: percentile(&resize_samples, 0.99).unwrap_or(0.0),
        l1_hit_rate: hit_rate(l1_resize.0, l1_resize.1),
        scroll_l1_hit_rate: hit_rate(l1_scroll.0, l1_scroll.1),
        rss_bytes: resident_bytes(),
        structural_bytes: watermark
            .pixel_buffer_bytes
            .saturating_add(watermark.retained_scene_bytes),
        artifact_bytes: artifact_bytes(),
        // 时长在聚合时按全部遍数另计。
        duration_ms: 0.0,
    };
    let profile = profile(&engine);
    Ok(Run { metrics, profile })
}

/// 聚合多遍:时间类与相位剖析取稳态 P99 最小的一遍(最不受 CPU 争用影响),
/// 字节类取最大值(内存红线按最坏情况判),命中率取较小值。
fn merge_runs(mut runs: Vec<Run>, total_ns: u64) -> (Metrics, BTreeMap<String, PhaseStat>) {
    let best = runs
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.metrics.frame_p99_ms.total_cmp(&b.metrics.frame_p99_ms))
        .map_or(0, |(index, _)| index);
    let profile = runs[best].profile.clone();
    let mut metrics = runs.swap_remove(best).metrics;
    for run in &runs {
        metrics.rss_bytes = metrics.rss_bytes.max(run.metrics.rss_bytes);
        metrics.structural_bytes = metrics.structural_bytes.max(run.metrics.structural_bytes);
        metrics.artifact_bytes = metrics.artifact_bytes.max(run.metrics.artifact_bytes);
        metrics.l1_hit_rate = min_rate(metrics.l1_hit_rate, run.metrics.l1_hit_rate);
        metrics.scroll_l1_hit_rate =
            min_rate(metrics.scroll_l1_hit_rate, run.metrics.scroll_l1_hit_rate);
    }
    metrics.duration_ms = total_ns as f64 / 1_000_000.0;
    (metrics, profile)
}

/// 命中率取较小值;任一端没有读数(阶段内零查找)则保留另一端。
fn min_rate(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(only), None) | (None, Some(only)) => Some(only),
        (None, None) => None,
    }
}

/// 跑负载并判定:整段负载重复 [`BENCH_REPETITIONS`] 遍后聚合。
pub fn run_bench(
    config: &BenchConfig,
    stopwatch: &mut dyn Stopwatch,
    baseline: Option<&Envelope>,
) -> Result<Envelope, BenchError> {
    config.validate()?;

    // 校准参考负载(H4-BENCH-GATE §5):同进程先跑固定小负载,得机器速度标尺;
    // 时间类指标仍不进棘轮,`_norm` 列供人工对比两份 JSON 时抵消机器漂移。
    // 标尺负载与主负载同后端,否则 GPU/CPU 混跑会扭曲归一化比率。
    let ref_config = BenchConfig {
        items: CAL_ITEMS,
        scroll_frames: CAL_SCROLL_FRAMES,
        resize_frames: CAL_RESIZE_FRAMES,
        gpu: config.gpu,
        ..BenchConfig::default()
    };
    let ref_started = stopwatch.now_ns();
    let ref_run = measure_once(&ref_config, stopwatch)?;
    let ref_ns = stopwatch.now_ns().saturating_sub(ref_started);
    let ref_frames = f64::from(CAL_SCROLL_FRAMES + CAL_RESIZE_FRAMES);
    // M-11 修订:换算收口到纯函数 `reference_scales`(旧实现把 ns/1e3 当
    // 毫秒、再 ×1e3 当微秒,单位错 1000 倍,实测 ref_load_us=1817384.27)。
    let (ref_ms_per_frame, ref_load_us) = reference_scales(ref_ns, ref_frames);

    // 后端与名字只解析一次,信封如实上报实际后端(详设 §2;适配器不可用落 CPU 名)。
    let backend_name =
        forma_render::make_backend_named(VIEWPORT_W as u16, VIEWPORT_H as u16, prefer_gpu(config))
            .1;

    let started = stopwatch.now_ns();
    let mut runs = Vec::with_capacity(BENCH_REPETITIONS as usize);
    for _ in 0..BENCH_REPETITIONS {
        runs.push(measure_once(config, stopwatch)?);
    }
    let finished = stopwatch.now_ns();
    let (mut metrics, profile) = merge_runs(runs, finished.saturating_sub(started));
    metrics.ref_load_us = ref_load_us;
    normalize_all(&mut metrics, ref_ms_per_frame);
    let _ = ref_run;
    let (diagnostics, ratchet) = evaluate(&metrics, baseline);
    let errors = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == "error")
        .count();
    let snippet = profile_snippet(&profile);
    let diagnostics = diagnostics
        .into_iter()
        .map(|diagnostic| {
            if diagnostic.severity == "error" {
                with_context(diagnostic, &snippet)
            } else {
                diagnostic
            }
        })
        .collect();
    Ok(Envelope {
        schema_version: SCHEMA_VERSION.to_owned(),
        tool: TOOL_NAME.to_owned(),
        mode: if config.gate {
            String::from("gate")
        } else {
            String::from("report")
        },
        status: if errors == 0 {
            String::from("pass")
        } else {
            String::from("fail")
        },
        exit_code: if errors == 0 { EXIT_OK } else { EXIT_PERF },
        truncated: false,
        token_estimate: 0,
        diagnostics,
        ratchet,
        workload: Workload {
            name: String::from("virtual-list"),
            items: config.items,
            rows: visible_rows(),
            scroll_frames: config.scroll_frames,
            resize_frames: config.resize_frames,
            scroll_px: BENCH_SCROLL_PX,
            viewport: String::from("800x600"),
            backend: String::from(backend_name),
            repetitions: BENCH_REPETITIONS,
        },
        metrics,
        profile,
    })
}

/// 完成信封:补上 token 估算(按最终 JSON 的字符数 / 4,与 `forma-ax` 同口径)。
pub fn finalize(envelope: &Envelope) -> Envelope {
    let mut envelope = envelope.clone();
    // 估算值本身写进 JSON 会改变字符数:迭代到读数稳定(位数只增不减,两轮内收敛)。
    for _ in 0..8 {
        let estimate = envelope.to_json().chars().count().div_ceil(4) as u32;
        if estimate == envelope.token_estimate {
            break;
        }
        envelope.token_estimate = estimate;
    }
    envelope
}

/// bench-compare 守卫常量:Token 爆炸上限(ai-native §6.2;详设
/// PHASE-8-BENCH-COMPARE-M1 §5)。改动须先改规范并走 ADR。
pub const BENCH_COMPARE_TOKEN_EXPLOSION_RATIO: f64 = 1.5;
/// bench-compare 守卫常量:校准化帧时退化上限(详设 §5)。
pub const BENCH_COMPARE_PERF_REGRESSION_RATIO: f64 = 1.25;

/// 对照守卫判定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareVerdict {
    /// 守卫通过。
    Pass,
    /// 一侧缺数据(旧基线全 0),不判 fail 也不判 pass。
    Unknown,
    /// 守卫违反,阻断合入(退出码 4)。
    Fail,
}

impl CompareVerdict {
    fn from_ratio(ratio: Option<f64>, cap: f64) -> Self {
        match ratio {
            // 任一侧无效(≤0)按未测处理;比值有限且超上限才 fail。
            Some(r) if r.is_finite() && r > cap => Self::Fail,
            Some(r) if r.is_finite() => Self::Pass,
            _ => Self::Unknown,
        }
    }
}

/// 单条校准化指标对照行。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PerfCompareRow {
    /// 指标键(如 `frame_p99_norm`)。
    pub key: String,
    /// 基线值(无量纲)。
    pub base: f64,
    /// 候选值(无量纲)。
    pub candidate: f64,
    /// `candidate / base`;一侧 ≤0 时为空。
    pub ratio: Option<f64>,
    /// 判定(上限 [`BENCH_COMPARE_PERF_REGRESSION_RATIO`])。
    pub verdict: CompareVerdict,
}

/// A/B 对照报告(§6.2 确定性守卫层;详设 §3)。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompareReport {
    /// 基线诊断 token 估算。
    pub token_base: u32,
    /// 候选诊断 token 估算。
    pub token_candidate: u32,
    /// `candidate / base`;基线为 0 时为空。
    pub token_ratio: Option<f64>,
    /// Token 守卫判定(上限 [`BENCH_COMPARE_TOKEN_EXPLOSION_RATIO`])。
    pub token_guard: CompareVerdict,
    /// Δ_HCE 确定性代理(百分点):`(base - cand) / base * 100`;基线为 0 时为空。
    /// 仅报告不判定——§6.2 真判定属多模型双跑流程。
    pub hce_proxy_pp: Option<f64>,
    /// 逐指标对照行。
    pub perf_rows: Vec<PerfCompareRow>,
    /// 全部守卫通过(unknown 不阻断)。
    pub passed: bool,
}

/// 两份 bench 信封的确定性 A/B 对照(§6.2;详设 PHASE-8-BENCH-COMPARE-M1)。
/// 纯函数:不跑 bench、不读盘,消费方自备两份 `finalize` 后的信封。
#[must_use]
pub fn compare(baseline: &Envelope, candidate: &Envelope) -> CompareReport {
    let token_base = baseline.token_estimate();
    let token_candidate = candidate.token_estimate();
    let token_ratio = ratio_of(f64::from(token_candidate), f64::from(token_base));
    let token_guard = CompareVerdict::from_ratio(token_ratio, BENCH_COMPARE_TOKEN_EXPLOSION_RATIO);
    let hce_proxy_pp = (token_base > 0).then(|| {
        (f64::from(token_base) - f64::from(token_candidate)) / f64::from(token_base) * 100.0
    });
    let keys = [
        (
            "frame_p99_norm",
            baseline.metrics.frame_p99_norm,
            candidate.metrics.frame_p99_norm,
        ),
        (
            "ttff_norm",
            baseline.metrics.ttff_norm,
            candidate.metrics.ttff_norm,
        ),
        (
            "frame_p95_norm",
            baseline.metrics.frame_p95_norm,
            candidate.metrics.frame_p95_norm,
        ),
        (
            "resize_p99_norm",
            baseline.metrics.resize_p99_norm,
            candidate.metrics.resize_p99_norm,
        ),
    ];
    let perf_rows: Vec<PerfCompareRow> = keys
        .iter()
        .map(|(key, base, cand)| {
            let ratio = ratio_of(*cand, *base);
            PerfCompareRow {
                key: (*key).to_owned(),
                base: *base,
                candidate: *cand,
                ratio,
                verdict: CompareVerdict::from_ratio(ratio, BENCH_COMPARE_PERF_REGRESSION_RATIO),
            }
        })
        .collect();
    let passed = token_guard != CompareVerdict::Fail
        && perf_rows
            .iter()
            .all(|row| row.verdict != CompareVerdict::Fail);
    CompareReport {
        token_base,
        token_candidate,
        token_ratio,
        token_guard,
        hce_proxy_pp,
        perf_rows,
        passed,
    }
}

/// 多模型对照最少模型数(ai-native §6.2:≥2 个不同家族/档位)。
pub const BENCH_MULTI_MIN_MODELS: usize = 2;

/// 单个模型的双跑对照行。
#[derive(Debug, Clone)]
pub struct MultiModelRow {
    /// 模型名(调用方命名,仅透传)。
    pub name: String,
    /// raw(基线) vs full(候选) 的 A/B 对照。
    pub report: CompareReport,
    /// `hce_proxy_pp > 0`(None 视为不可验证 → false)。
    pub hce_positive: bool,
}

/// 多模型聚合裁决(ai-native §6.2;详设 PHASE-8-BENCH-MULTI-MODEL-M1)。
#[derive(Debug, Clone)]
pub struct MultiModelReport {
    /// 逐模型行。
    pub rows: Vec<MultiModelRow>,
    /// 全部模型通过且模型数达下限。
    pub passed: bool,
}

/// 多模型双跑聚合:每模型 compare(raw, full),裁决 `report.passed && hce > 0`
/// 全绿且模型数 ≥ [`BENCH_MULTI_MIN_MODELS`]。纯函数,不跑 bench、不读盘。
#[must_use]
pub fn multi_model(models: &[(String, Envelope, Envelope)]) -> MultiModelReport {
    let rows: Vec<MultiModelRow> = models
        .iter()
        .map(|(name, full, raw)| {
            let report = compare(raw, full);
            let hce_positive = report.hce_proxy_pp.is_some_and(|pp| pp > 0.0);
            MultiModelRow {
                name: name.clone(),
                report,
                hce_positive,
            }
        })
        .collect();
    let passed = rows.len() >= BENCH_MULTI_MIN_MODELS
        && rows.iter().all(|row| row.hce_positive && row.report.passed);
    MultiModelReport { rows, passed }
}

/// 多模型聚合 JSON(§2.4 单行信封)。
#[must_use]
pub fn render_multi_model_json(report: &MultiModelReport) -> String {
    let rows: Vec<String> = report
        .rows
        .iter()
        .map(|row| {
            format!(
                "{{\"name\":\"{}\",\"hce_proxy_pp\":{},\"passed\":{}}}",
                row.name,
                opt_f64_json(row.report.hce_proxy_pp),
                row.hce_positive && row.report.passed
            )
        })
        .collect();
    let models_json = format!("[{}]", rows.join(","));
    format!(
        "{{\"tool\":\"bench-multi\",\"models\":{models_json},\"passed\":{}}}",
        report.passed
    )
}

/// 多模型聚合 Markdown。
#[must_use]
pub fn render_multi_model_markdown(report: &MultiModelReport) -> String {
    let mut out = String::from("# bench-multi\n\n");
    for row in &report.rows {
        let hce = row
            .report
            .hce_proxy_pp
            .map_or_else(|| "unknown".to_string(), |pp| format!("{pp:.1}pp"));
        out.push_str(&format!(
            "- {}: hce_proxy={} guards={} -> {}\n",
            row.name,
            hce,
            if row.report.passed { "green" } else { "red" },
            if row.hce_positive && row.report.passed {
                "pass"
            } else {
                "fail"
            }
        ));
    }
    out.push_str(&format!(
        "\nverdict: {}\n",
        if report.passed { "pass" } else { "fail" }
    ));
    out
}

/// 可选 f64 的 JSON 字面量(None → null)。
fn opt_f64_json(value: Option<f64>) -> String {
    value.map_or_else(|| "null".to_string(), |v| format!("{v}"))
}

/// 比值:分母或分子非有限/≤0 时返回 `None`(如实退化,不伪造)。
fn ratio_of(numerator: f64, denominator: f64) -> Option<f64> {
    if numerator.is_finite() && numerator > 0.0 && denominator.is_finite() && denominator > 0.0 {
        Some(numerator / denominator)
    } else {
        None
    }
}

/// 对照报告 JSON(§2.4 单行信封)。
#[must_use]
pub fn render_compare_json(report: &CompareReport) -> String {
    let exit_code = i32::from(!report.passed) * 4;
    let value = serde_json::json!({
        "tool": "bench-compare",
        "schema_version": SCHEMA_VERSION,
        "exit_code": exit_code,
        "token_base": report.token_base,
        "token_candidate": report.token_candidate,
        "token_ratio": report.token_ratio,
        "token_guard": report.token_guard,
        "hce_proxy_pp": report.hce_proxy_pp,
        "perf_rows": report.perf_rows,
        "passed": report.passed,
    });
    serde_json::to_string(&value).unwrap_or_else(|_| String::from("{}"))
}

/// 对照报告人读视图(markdown)。
#[must_use]
pub fn render_compare_markdown(report: &CompareReport) -> String {
    let mut out = String::from("# forma bench compare\n\n");
    out.push_str(&format!(
        "- tokens: {} -> {} ({})\n",
        report.token_base,
        report.token_candidate,
        report
            .token_ratio
            .map_or_else(|| String::from("n/a"), |r| format!("x{r:.2}")),
    ));
    out.push_str(&format!("- token_guard: {:?}\n", report.token_guard));
    if let Some(hce) = report.hce_proxy_pp {
        out.push_str(&format!("- hce_proxy_pp: {hce:.1}\n"));
    }
    out.push_str("\n| 指标 | 基线 | 候选 | 比值 | 判定 |\n| --- | --- | --- | --- | --- |\n");
    for row in &report.perf_rows {
        out.push_str(&format!(
            "| {} | {:.4} | {:.4} | {} | {:?} |\n",
            row.key,
            row.base,
            row.candidate,
            row.ratio
                .map_or_else(|| String::from("n/a"), |r| format!("x{r:.2}")),
            row.verdict,
        ));
    }
    out.push_str(&format!(
        "\n结论: {}\n",
        if report.passed { "PASS" } else { "FAIL" }
    ));
    out
}

/// 读基线文件(上一轮 `--json` 输出)。
pub fn load_baseline(path: &Path) -> Result<Envelope, BenchError> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| BenchError::Io(format!("read {}: {error}", path.display())))?;
    // 先看信封头,再看整体:版本或工具不符与文件残缺要给出不同的原因。
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|error| {
        BenchError::Io(format!(
            "baseline {} is not a bench envelope: {error}",
            path.display()
        ))
    })?;
    let version = value
        .get("schema_version")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("<missing>");
    let tool = value
        .get("tool")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("<missing>");
    if version != SCHEMA_VERSION || tool != TOOL_NAME {
        return Err(BenchError::Io(format!(
            "baseline {}: expected {TOOL_NAME} schema {SCHEMA_VERSION}, got {tool} schema {version}",
            path.display()
        )));
    }
    let envelope: Envelope = serde_json::from_value(value).map_err(|error| {
        BenchError::Io(format!(
            "baseline {} is not a complete bench envelope: {error}",
            path.display()
        ))
    })?;
    Ok(envelope)
}

/// 把校准后的信封落盘为基线快照(PHASE-8-BENCH-SAVE-BASELINE-M1)。
///
/// 复用 [`Envelope::to_json`] 保证与 stdout `--json` 同源;写入内容经
/// [`load_baseline`] 天然可回读。I/O 失败走 [`BenchError::Io`]。
pub fn save_baseline(path: &Path, envelope: &Envelope) -> Result<(), BenchError> {
    std::fs::write(path, format!("{}\n", envelope.to_json()))
        .map_err(|error| BenchError::Io(format!("write {}: {error}", path.display())))
}

/// M-11 修订(评审 ui-framework-REVIEW-2026-12-13.md):参考负载换算唯一入口。
/// `ref_ns` 是参考负载总耗时,均摊到每帧:毫秒 = ns/1e6/frames,微秒 = ns/1e3/frames;
/// 帧数为零或非正 = 未校准,返回 (0.0, 0.0)(消费侧按 n/a 呈现)。两刻度恒差 1000 倍。
fn reference_scales(ref_ns: u64, ref_frames: f64) -> (f64, f64) {
    if ref_frames <= 0.0 {
        return (0.0, 0.0);
    }
    let ns = ref_ns as f64;
    let ms = ns / 1_000_000.0 / ref_frames;
    let us = ns / 1_000.0 / ref_frames;
    (ms, us)
}

fn mb(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / 1_048_576.0)
}

/// 人类可读报告(markdown)。
pub fn render_markdown(envelope: &Envelope) -> String {
    let metrics = &envelope.metrics;
    let workload = &envelope.workload;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "## forma bench · {} · {}",
        workload.name, envelope.status
    );
    let _ = writeln!(
        out,
        "负载:{} 项 / 实例化 {} 行,滚动 {} 帧,缩放 {} 帧,重复 {} 遍,视口 {}。",
        workload.items,
        workload.rows,
        workload.scroll_frames,
        workload.resize_frames,
        workload.repetitions,
        workload.viewport
    );
    let _ = writeln!(out, "| 指标 | 实测 | 红线 |");
    let _ = writeln!(out, "| --- | --- | --- |");
    let _ = writeln!(
        out,
        "| ttff_ms | {:.2} | < {} |",
        metrics.ttff_ms, TTFF_LIMIT_MS
    );
    let _ = writeln!(
        out,
        "| frame_p99_ms | {:.2} | < {} |",
        metrics.frame_p99_ms, FRAME_P99_LIMIT_MS
    );
    let norm_cell = if metrics.ref_load_us > 0.0 {
        format!("{:.3}", metrics.frame_p99_norm)
    } else {
        String::from("n/a")
    };
    let _ = writeln!(out, "| frame_p99_norm | {norm_cell} | 标尺归一(相对负载) |");
    let norm_row = |name: &str, value: f64| -> String {
        if metrics.ref_load_us > 0.0 {
            format!("| {name} | {value:.3} | 标尺归一(相对负载) |")
        } else {
            format!("| {name} | n/a | 标尺归一(相对负载) |")
        }
    };
    let _ = writeln!(out, "{}", norm_row("ttff_norm", metrics.ttff_norm));
    let _ = writeln!(
        out,
        "{}",
        norm_row("frame_p95_norm", metrics.frame_p95_norm)
    );
    let _ = writeln!(
        out,
        "{}",
        norm_row("resize_p99_norm", metrics.resize_p99_norm)
    );
    let _ = writeln!(
        out,
        "| frame_p95_ms | {:.2} | < {} |",
        metrics.frame_p95_ms, FRAME_P95_LIMIT_MS
    );
    let _ = writeln!(
        out,
        "| resize_p99_ms | {:.2} | 基线 |",
        metrics.resize_p99_ms
    );
    let _ = writeln!(
        out,
        "| l1_hit_rate(缩放) | {} | > {:.0}% |",
        metrics.l1_hit_rate.map_or_else(
            || String::from("n/a"),
            |rate| format!("{:.1}%", rate * 100.0)
        ),
        L1_HIT_RATE_MIN * 100.0
    );
    let _ = writeln!(
        out,
        "| scroll_l1_hit_rate | {} | 基线 |",
        metrics.scroll_l1_hit_rate.map_or_else(
            || String::from("n/a"),
            |rate| format!("{:.1}%", rate * 100.0)
        )
    );
    let _ = writeln!(
        out,
        "| rss_bytes | {} | < {} MB |",
        metrics.rss_bytes.map_or_else(|| String::from("null"), mb),
        MEMORY_LIMIT_BYTES / 1_048_576
    );
    let _ = writeln!(
        out,
        "| structural_bytes | {} MB | 同上(下界) |",
        mb(metrics.structural_bytes)
    );
    let _ = writeln!(
        out,
        "| artifact_bytes | {} | 基线(CLI 可执行文件;非 L831 应用单文件口径) |",
        metrics
            .artifact_bytes
            .map_or_else(|| String::from("null"), |bytes| format!("{} MB", mb(bytes)))
    );
    let _ = writeln!(
        out,
        "| duration_ms | {:.0} | ≤ {:.0} |",
        metrics.duration_ms, DURATION_LIMIT_MS
    );
    let _ = writeln!(
        out,
        "棘轮:基线 {} / 本次 {} / 新增 {} / 消失 {},可收紧 = {}。",
        envelope.ratchet.baseline_violations,
        envelope.ratchet.current_violations,
        envelope.ratchet.new_violations,
        envelope.ratchet.resolved_violations,
        envelope.ratchet.can_tighten
    );
    for diagnostic in &envelope.diagnostics {
        let _ = writeln!(
            out,
            "- [{}] {}: {}",
            diagnostic.severity, diagnostic.code, diagnostic.reason
        );
        if let Some(context) = &diagnostic.context_snippet {
            let _ = writeln!(out, "  - 相位剖析:{context}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use std::fs;

    /// 固定步长时钟:每次读数递增一步,帧样本与 TTFF 因此可预测。
    struct StepStopwatch {
        now: u64,
        step: u64,
    }

    impl Stopwatch for StepStopwatch {
        fn now_ns(&mut self) -> u64 {
            self.now += self.step;
            self.now
        }
    }

    fn tiny_config() -> BenchConfig {
        BenchConfig {
            gate: true,
            json: true,
            items: 60,
            scroll_frames: 3,
            resize_frames: 2,
            gpu: false,
        }
    }

    fn passing_metrics() -> Metrics {
        Metrics {
            ttff_ms: 20.0,
            frame_p99_ms: 3.0,
            frame_p95_ms: 2.0,
            resize_p99_ms: 1.5,
            l1_hit_rate: Some(1.0),
            scroll_l1_hit_rate: Some(0.95),
            rss_bytes: Some(8 * 1024 * 1024),
            structural_bytes: 2 * 1024 * 1024,
            artifact_bytes: Some(4 * 1024 * 1024),
            duration_ms: 4_000.0,
            ref_load_us: 0.0,
            frame_p99_norm: 0.0,
            ttff_norm: 0.0,
            frame_p95_norm: 0.0,
            resize_p99_norm: 0.0,
        }
    }

    fn envelope_of(metrics: Metrics) -> Envelope {
        let (diagnostics, ratchet) = evaluate(&metrics, None);
        Envelope {
            schema_version: SCHEMA_VERSION.to_owned(),
            tool: TOOL_NAME.to_owned(),
            mode: String::from("gate"),
            status: String::from("synthetic"),
            exit_code: EXIT_OK,
            truncated: false,
            token_estimate: 0,
            diagnostics,
            ratchet,
            workload: Workload {
                name: String::from("virtual-list"),
                items: 0,
                rows: 0,
                scroll_frames: 0,
                resize_frames: 0,
                scroll_px: 0.0,
                viewport: String::new(),
                backend: String::new(),
                repetitions: BENCH_REPETITIONS,
            },
            metrics,
            profile: BTreeMap::new(),
        }
    }

    #[test]
    fn gpu_flag_defaults_off_and_names_cpu_backend() {
        let config = BenchConfig::default();
        assert!(!config.gpu);
        let (_, name) = forma_render::make_backend_named(8, 8, false);
        assert_eq!(name, "vello_cpu_headless");
    }

    #[test]
    fn percentile_uses_nearest_rank() {
        let samples = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        // ceil(0.99 × 10) = 10 → 最大值;ceil(0.95 × 10) = 10;ceil(0.5 × 10) = 5。
        assert_eq!(percentile(&samples, 0.99), Some(10.0));
        assert_eq!(percentile(&samples, 0.95), Some(10.0));
        assert_eq!(percentile(&samples, 0.5), Some(5.0));
        // 乱序输入先排序。
        assert_eq!(percentile(&[4.0, 1.0, 3.0, 2.0], 0.5), Some(2.0));
        assert_eq!(percentile(&[], 0.99), None);
        assert_eq!(percentile(&[1.0], 1.5), None);
    }

    #[test]
    fn hit_rate_is_none_without_lookups() {
        assert_eq!(hit_rate(0, 0), None);
        assert_eq!(hit_rate(19, 1), Some(0.95));
        assert_eq!(hit_rate(0, 3), Some(0.0));
    }

    #[test]
    fn virtual_list_recycles_only_changed_rows() {
        let mut engine = FrameEngine::new(Size {
            width: VIEWPORT_W,
            height: VIEWPORT_H,
        });
        let mut list = VirtualList::new(&mut engine, 100).unwrap();
        let rows = visible_rows();
        assert_eq!(list.texts.len(), rows);

        // 未跨行:行文案与占位都不动,只有滚动偏移变化。
        list.scroll_to(&mut engine, 5.0).unwrap();
        assert_eq!(list.first, 0);
        assert_eq!(list.shown[0], 0);
        assert_eq!(list.top_pad_height, 0.0);
        assert_eq!(engine.scroll[&list.scroller], 5.0);

        // 跨一行:首行换成第 1 项,末行换成第 20 项,上占位高 32。
        list.scroll_to(&mut engine, 40.0).unwrap();
        assert_eq!(list.shown[0], 1);
        assert_eq!(list.shown[rows - 1], rows);
        assert_eq!(engine.leaf_texts[&list.texts[0]].content, label(1));
        assert_eq!(list.top_pad_height, BENCH_ROW_H);
    }

    #[test]
    fn frame_samples_and_ttff_come_from_the_stopwatch() {
        // 读数序列:每遍 起点、首帧、每帧两次(5 帧)、终点 = 13 次,外加总起点与总终点;步长 1 ms。
        let envelope = run_bench(
            &tiny_config(),
            &mut StepStopwatch {
                now: 0,
                step: 1_000_000,
            },
            None,
        )
        .unwrap();
        let metrics = envelope.metrics();
        assert_eq!(metrics.ttff_ms, 1.0);
        assert_eq!(metrics.frame_p99_ms, 1.0);
        assert_eq!(metrics.frame_p95_ms, 1.0);
        assert_eq!(metrics.resize_p99_ms, 1.0);
        // 每遍 13 次读数 = 遍内 12 个间隔;遍间、总起点、总终点各 1 个。
        let intervals = 13 * u64::from(BENCH_REPETITIONS) + 1;
        assert_eq!(metrics.duration_ms, intervals as f64);
        assert_eq!(envelope.workload.rows, visible_rows());
        assert_eq!(envelope.workload.repetitions, BENCH_REPETITIONS);
    }

    /// 递增步长时钟:越晚的读数间隔越大,模拟后两遍被争用拖慢。
    struct RampStopwatch {
        now: u64,
        step: u64,
    }

    impl Stopwatch for RampStopwatch {
        fn now_ns(&mut self) -> u64 {
            self.now += self.step;
            self.step += 1_000;
            self.now
        }
    }

    #[test]
    fn repetitions_take_the_least_contended_run() {
        let envelope = run_bench(
            &tiny_config(),
            &mut RampStopwatch {
                now: 0,
                step: 1_000,
            },
            None,
        )
        .unwrap();
        // 校准负载在前消费读数,TTFF 的绝对值随读数偏移变化;断言相对关系:
        // 正值、时长对全部遍数负责(远大于采纳那一遍的 TTFF)。
        assert!(envelope.metrics().ttff_ms > 0.0);
        assert_eq!(envelope.workload.repetitions, BENCH_REPETITIONS);
        assert!(envelope.metrics().duration_ms > envelope.metrics().ttff_ms * 3.0);
        // 校准位:参考负载每帧标尺为正,归一化 P99 = 值/标尺 > 0。
        assert!(envelope.metrics().ref_load_us > 0.0);
        assert!(envelope.metrics().frame_p99_norm > 0.0);
    }

    #[test]
    fn l1_hit_rate_comes_from_the_phase_delta() {
        // 缩放阶段只改视口宽度:文本键不变,重排全部命中 L1,未中为 0。
        let mut config = tiny_config();
        // 滚动 6 帧(60 px)跨过一行:换文案的那一行键级未中,其余命中。
        config.scroll_frames = 6;
        let envelope = run_bench(
            &config,
            &mut StepStopwatch {
                now: 0,
                step: 1_000_000,
            },
            None,
        )
        .unwrap();
        let metrics = envelope.metrics();
        assert_eq!(metrics.l1_hit_rate, Some(1.0));
        // 滚动阶段跨行必然换文案:有未中,命中率低于 1。
        let scroll = metrics.scroll_l1_hit_rate.unwrap();
        assert!(scroll < 1.0, "scroll hit rate {scroll}");
    }

    #[test]
    fn calibrates_all_norm_metrics_from_reference() {
        let mut metrics = passing_metrics();
        metrics.ttff_ms = 50.0;
        metrics.frame_p95_ms = 1.0;
        metrics.resize_p99_ms = 5.0;
        normalize_all(&mut metrics, 10.0);
        assert_eq!(metrics.frame_p99_norm, 0.3);
        assert_eq!(metrics.ttff_norm, 5.0);
        assert_eq!(metrics.frame_p95_norm, 0.1);
        assert_eq!(metrics.resize_p99_norm, 0.5);
    }

    #[test]
    fn markdown_reports_all_norm_rows_with_calibrated_reference() {
        let mut metrics = passing_metrics();
        metrics.ref_load_us = 250.0;
        metrics.ttff_norm = 5.0;
        metrics.frame_p95_norm = 0.1;
        metrics.resize_p99_norm = 0.5;
        let md = render_markdown(&envelope_of(metrics));
        assert!(md.contains("ttff_norm | 5.000"));
        assert!(md.contains("frame_p95_norm | 0.100"));
        assert!(md.contains("resize_p99_norm | 0.500"));
    }

    #[test]
    fn markdown_hides_new_norm_rows_without_calibration() {
        let mut metrics = passing_metrics();
        metrics.ref_load_us = 0.0;
        let md = render_markdown(&envelope_of(metrics));
        assert!(md.contains("ttff_norm | n/a"));
        assert!(md.contains("frame_p95_norm | n/a"));
        assert!(md.contains("resize_p99_norm | n/a"));
    }

    #[test]
    fn markdown_reports_norm_row_with_calibrated_reference() {
        let mut metrics = passing_metrics();
        metrics.ref_load_us = 250.0;
        metrics.frame_p99_norm = 0.05;
        let md = render_markdown(&envelope_of(metrics));
        assert!(md.contains("frame_p99_norm | 0.050"));
    }

    #[test]
    fn markdown_hides_norm_without_calibration() {
        let mut metrics = passing_metrics();
        metrics.ref_load_us = 0.0;
        assert!(render_markdown(&envelope_of(metrics)).contains("frame_p99_norm | n/a"));
    }

    #[test]
    fn markdown_labels_artifact_row_as_cli_binary_scope() {
        // M-11:artifact_bytes 只量 CLI 自身二进制(棘轮无绝对线),
        // markdown 行必须显式标注口径,避免误读成 L831 应用单文件 <6 MB 红线。
        let md = render_markdown(&envelope_of(passing_metrics()));
        assert!(
            md.contains("| artifact_bytes | 4.00 MB | 基线(CLI 可执行文件"),
            "artifact row label missing: {}",
            md.lines()
                .find(|l| l.contains("artifact_bytes"))
                .unwrap_or("(no row)")
        );
    }

    #[test]
    fn reference_scales_convert_ns_to_true_ms_and_us_per_frame() {
        // M-11 红基线:评审实测旧公式下 ref_load_us=1817384.27(实为纳秒值)。
        // 2ms 总耗时摊 10 帧 = 每帧 0.2ms = 200µs;两刻度恒差 1000 倍。
        let (ms, us) = reference_scales(2_000_000, 10.0);
        assert_eq!(ms, 0.2);
        assert_eq!(us, 200.0);
        assert_eq!(ms * 1_000.0, us);
    }

    #[test]
    fn reference_scales_zero_inputs_mean_uncalibrated() {
        let (ms, us) = reference_scales(0, 0.0);
        assert_eq!((ms, us), (0.0, 0.0));
        assert_eq!(reference_scales(123, -1.0), (0.0, 0.0));
    }

    #[test]
    fn gate_passes_within_red_lines() {
        let (diagnostics, ratchet) = evaluate(&passing_metrics(), None);
        assert!(diagnostics.is_empty());
        assert_eq!(ratchet.current_violations, 0);
        assert!(ratchet.can_tighten);
    }

    #[test]
    fn gate_reports_one_diagnostic_per_breached_line() {
        let mut metrics = passing_metrics();
        metrics.ttff_ms = 200.0;
        metrics.frame_p99_ms = 9.0;
        metrics.frame_p95_ms = 7.0;
        metrics.l1_hit_rate = Some(0.90);
        metrics.rss_bytes = Some(25 * 1024 * 1024);
        metrics.duration_ms = 50_000.0;
        let (diagnostics, ratchet) = evaluate(&metrics, None);
        let codes: Vec<&str> = diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(
            codes,
            vec![
                CODE_TTFF_OVER,
                CODE_FRAME_P99_OVER,
                CODE_FRAME_P95_OVER,
                CODE_L1_HIT_RATE_UNDER,
                CODE_RSS_OVER,
                CODE_DURATION_OVER,
            ]
        );
        assert!(diagnostics.iter().all(|d| d.severity == "error"));
        assert!(
            diagnostics
                .iter()
                .all(|d| d.fingerprint.starts_with("fnv1a64:"))
        );
        assert!(diagnostics.iter().all(|d| d.doc_ref.is_some()));
        assert_eq!(ratchet.current_violations, 6);
        assert!(!ratchet.can_tighten);

        // 红线是开边界:恰好等于红线即越线。
        let mut edge = passing_metrics();
        edge.frame_p99_ms = FRAME_P99_LIMIT_MS;
        let (diagnostics, _) = evaluate(&edge, None);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, CODE_FRAME_P99_OVER);
    }

    #[test]
    fn rss_unavailable_is_info_not_failure() {
        let mut metrics = passing_metrics();
        metrics.rss_bytes = None;
        metrics.structural_bytes = 1024 * 1024;
        let (diagnostics, ratchet) = evaluate(&metrics, None);
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, CODE_RSS_UNAVAILABLE);
        assert_eq!(diagnostics[0].severity, "info");
        assert_eq!(ratchet.current_violations, 0);

        // 读不到 RSS 时,下界越线仍然判失败。
        metrics.structural_bytes = MEMORY_LIMIT_BYTES;
        let (diagnostics, _) = evaluate(&metrics, None);
        assert_eq!(diagnostics[0].code, CODE_RSS_OVER);
        assert_eq!(diagnostics[0].severity, "error");
    }

    #[test]
    fn baseline_regression_is_detected() {
        // 基线结构字节 = 1,000,000;当前 +4% 在 ±5% 容差内,不算退化。
        let mut before = passing_metrics();
        before.structural_bytes = 1_000_000;
        let baseline = envelope_of(before);
        let mut current = passing_metrics();
        current.structural_bytes = 1_040_000;
        let (diagnostics, ratchet) = evaluate(&current, Some(&baseline));
        assert!(diagnostics.is_empty());
        assert!(ratchet.can_tighten);

        // +10% 超过容差:逐指标报退化。
        current.structural_bytes = 1_100_000;
        let (diagnostics, ratchet) = evaluate(&current, Some(&baseline));
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, CODE_BASELINE_REGRESSION);
        assert!(diagnostics[0].reason.contains("structural_bytes"));
        assert!(!ratchet.can_tighten);
        assert_eq!(ratchet.new_violations, 1);

        // 时间类只提示不判:帧时漂移超过 50%(仍在红线内)出 info 级诊断,不算退化。
        let mut current = passing_metrics();
        current.structural_bytes = 1_000_000;
        current.frame_p99_ms = 5.0;
        let (diagnostics, ratchet) = evaluate(&current, Some(&baseline));
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, CODE_TIMING_DRIFT);
        assert_eq!(diagnostics[0].severity, "info");
        assert!(ratchet.can_tighten);

        // 命中率越大越好:下跌超过 5% 才算退化(0.77 仍在容差内,0.75 超出)。
        let mut before = passing_metrics();
        before.l1_hit_rate = Some(0.80);
        let baseline = envelope_of(before);
        let mut current = passing_metrics();
        current.l1_hit_rate = Some(0.77);
        let (diagnostics, _) = evaluate(&current, Some(&baseline));
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code != CODE_BASELINE_REGRESSION)
        );
        current.l1_hit_rate = Some(0.75);
        let (diagnostics, _) = evaluate(&current, Some(&baseline));
        assert_eq!(
            diagnostics
                .iter()
                .filter(|diagnostic| diagnostic.code == CODE_BASELINE_REGRESSION)
                .count(),
            1
        );

        // 基线里的越线本次消失:记为 resolved,可以收紧。
        let mut before = passing_metrics();
        before.ttff_ms = 200.0;
        let baseline = envelope_of(before);
        assert_eq!(baseline.ratchet.current_violations, 1);
        let (diagnostics, ratchet) = evaluate(&passing_metrics(), Some(&baseline));
        assert!(diagnostics.is_empty());
        assert_eq!(ratchet.baseline_violations, 1);
        assert_eq!(ratchet.resolved_violations, 1);
        assert!(ratchet.can_tighten);
    }

    #[test]
    fn baseline_with_wrong_schema_is_a_runtime_error() {
        let path =
            std::env::temp_dir().join(format!("forma-bench-baseline-{}.json", std::process::id()));
        fs::write(&path, r#"{"schema_version":"0.9","tool":"forma/bench"}"#).unwrap();
        let error = load_baseline(&path).unwrap_err();
        assert!(error.to_string().contains("schema"), "{error}");
        assert!(matches!(error, BenchError::Io(_)));

        // 基线就是上一轮的 --json 输出:能原样读回。
        fs::write(&path, finalize(&envelope_of(passing_metrics())).to_json()).unwrap();
        let loaded = load_baseline(&path).unwrap();
        assert_eq!(loaded.metrics, passing_metrics());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn envelope_json_roundtrips() {
        let envelope = finalize(&envelope_of(passing_metrics()));
        let json = envelope.to_json();
        assert!(json.contains(r#""schema_version": "1.1""#));
        assert!(json.contains(r#""tool": "forma/bench""#));
        assert!(json.contains(r#""can_tighten""#));
        let parsed: Envelope = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, envelope);
        // token 估算 = 字符数 / 4(向上取整)。
        assert_eq!(
            envelope.token_estimate,
            json.chars().count().div_ceil(4) as u32
        );
        assert!(envelope.token_estimate > 0);
    }

    #[test]
    fn invalid_scale_is_rejected() {
        let mut config = tiny_config();
        config.items = visible_rows();
        assert!(run_bench(&config, &mut StepStopwatch { now: 0, step: 1 }, None).is_err());
        config.items = 60;
        config.scroll_frames = 0;
        assert!(run_bench(&config, &mut StepStopwatch { now: 0, step: 1 }, None).is_err());
    }

    fn envelope_with(tokens: u32, norms: (f64, f64, f64, f64)) -> Envelope {
        let mut metrics = passing_metrics();
        metrics.frame_p99_norm = norms.0;
        metrics.ttff_norm = norms.1;
        metrics.frame_p95_norm = norms.2;
        metrics.resize_p99_norm = norms.3;
        let mut envelope = envelope_of(metrics);
        envelope.token_estimate = tokens;
        envelope
    }

    #[test]
    fn compare_passes_identical_envelopes() {
        let report = compare(
            &envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
            &envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
        );
        assert!(report.passed);
        assert_eq!(report.token_guard, CompareVerdict::Pass);
        assert_eq!(report.hce_proxy_pp, Some(0.0));
        assert!(
            report
                .perf_rows
                .iter()
                .all(|row| row.verdict == CompareVerdict::Pass)
        );
    }

    #[test]
    fn compare_token_explosion_fails() {
        let report = compare(
            &envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
            &envelope_with(200, (1.0, 1.0, 1.0, 1.0)),
        );
        assert!(!report.passed);
        assert_eq!(report.token_guard, CompareVerdict::Fail);
        assert_eq!(report.token_ratio, Some(2.0));
        // Δ_HCE 代理为负(诊断变贵),仅报告不判定。
        assert_eq!(report.hce_proxy_pp, Some(-100.0));
        assert!(render_compare_json(&report).contains(r#""exit_code":4"#));
    }

    #[test]
    fn compare_perf_regression_fails_and_hce_proxy_is_positive_when_cheaper() {
        // 诊断更便宜、单指标 1.3× 退化(超 1.25 上限)→ 性能守卫 fail。
        let report = compare(
            &envelope_with(200, (1.0, 1.0, 1.0, 1.0)),
            &envelope_with(100, (1.3, 1.0, 1.0, 1.0)),
        );
        assert!(!report.passed);
        assert_eq!(report.token_guard, CompareVerdict::Pass);
        assert_eq!(report.hce_proxy_pp, Some(50.0));
        let row = report
            .perf_rows
            .iter()
            .find(|row| row.key == "frame_p99_norm")
            .unwrap();
        assert_eq!(row.verdict, CompareVerdict::Fail);
        assert_eq!(row.ratio, Some(1.3));
    }

    #[test]
    fn compare_zero_baseline_norms_reads_unknown_not_fail() {
        // 旧基线(1.1 前)无校准化指标 → 全 unknown,不误伤合入。
        let report = compare(
            &envelope_with(100, (0.0, 0.0, 0.0, 0.0)),
            &envelope_with(100, (5.0, 5.0, 5.0, 5.0)),
        );
        assert!(report.passed);
        assert!(
            report
                .perf_rows
                .iter()
                .all(|row| row.verdict == CompareVerdict::Unknown)
        );
        assert!(report.perf_rows.iter().all(|row| row.ratio.is_none()));
    }

    #[test]
    fn compare_json_envelope_carries_verdict_fields() {
        let report = compare(
            &envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
            &envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
        );
        let json = render_compare_json(&report);
        assert!(json.contains(r#""tool":"bench-compare""#));
        assert!(json.contains(r#""exit_code":0"#));
        assert!(json.contains(r#""passed":true"#));
        let parsed: CompareReport = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, report);
    }

    #[test]
    fn save_baseline_roundtrips_through_load_baseline() {
        let dir = std::env::temp_dir().join(format!("forma-bench-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("snapshot.json");
        let envelope = envelope_with(100, (1.0, 1.0, 1.0, 1.0));

        save_baseline(&path, &envelope).unwrap();
        let loaded = load_baseline(&path).unwrap();
        assert_eq!(loaded, envelope);
        // 落盘内容与 stdout --json 同源(除尾换行)。
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, format!("{}\n", envelope.to_json()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_baseline_reports_io_error_on_unwritable_path() {
        let envelope = envelope_with(100, (1.0, 1.0, 1.0, 1.0));
        let error = save_baseline(Path::new("/nonexistent-dir/snap.json"), &envelope)
            .expect_err("不可写路径应报 Io");
        assert!(matches!(error, BenchError::Io(ref m) if m.contains("write")));
    }
    #[test]
    fn multi_model_requires_two_models() {
        let models = vec![(
            "m-a".to_string(),
            envelope_with(80, (1.0, 1.0, 1.0, 1.0)),
            envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
        )];
        let report = multi_model(&models);
        assert!(!report.passed);
        assert_eq!(report.rows.len(), 1);
    }

    #[test]
    fn multi_model_fails_when_any_model_hce_not_positive() {
        let models = vec![
            (
                "m-a".to_string(),
                envelope_with(80, (1.0, 1.0, 1.0, 1.0)),
                envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
            ),
            (
                "m-b".to_string(),
                envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
                envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
            ),
        ];
        let report = multi_model(&models);
        assert!(!report.passed);
        assert!(report.rows[0].hce_positive);
        assert!(!report.rows[1].hce_positive);
    }

    #[test]
    fn multi_model_fails_when_unverifiable_zero_token_raw() {
        let models = vec![
            (
                "m-a".to_string(),
                envelope_with(80, (1.0, 1.0, 1.0, 1.0)),
                envelope_with(0, (1.0, 1.0, 1.0, 1.0)),
            ),
            (
                "m-b".to_string(),
                envelope_with(80, (1.0, 1.0, 1.0, 1.0)),
                envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
            ),
        ];
        let report = multi_model(&models);
        assert!(!report.passed);
        assert!(report.rows[0].report.hce_proxy_pp.is_none());
    }

    #[test]
    fn multi_model_passes_when_all_models_positive_and_guards_green() {
        let models = vec![
            (
                "m-a".to_string(),
                envelope_with(80, (1.0, 1.0, 1.0, 1.0)),
                envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
            ),
            (
                "m-b".to_string(),
                envelope_with(70, (1.0, 1.0, 1.0, 1.0)),
                envelope_with(100, (1.0, 1.0, 1.0, 1.0)),
            ),
        ];
        let report = multi_model(&models);
        assert!(report.passed);
        let json = render_multi_model_json(&report);
        assert!(json.contains(r#""tool":"bench-multi""#));
        assert!(json.contains(r#""passed":true"#));
        let md = render_multi_model_markdown(&report);
        assert!(md.contains("verdict: pass"));
    }
}

#[allow(clippy::expect_used)]
#[test]
fn calibrated_old_baseline_json_still_deserializes() {
    // 1.1 之前存档的基线没有 ref_load_us / frame_p99_norm;serde default 兜底,
    // ratchet 只比诊断计数,旧基线文件继续可用。
    let old = r#"{
        "schema_version": "1.0", "tool": "forma/bench", "mode": "gate",
        "status": "pass", "exit_code": 0, "truncated": false,
        "token_estimate": 1, "diagnostics": [],
        "ratchet": {"baseline_violations":0,"current_violations":0,"new_violations":0,"resolved_violations":0,"can_tighten":true},
        "workload": {"name":"virtual-list","items":40,"rows":11,"scroll_frames":3,"resize_frames":2,"scroll_px":48.0,"viewport":"800x600","backend":"vello_cpu_headless","repetitions":3},
        "metrics": {"ttff_ms":1.0,"frame_p99_ms":2.0,"frame_p95_ms":1.5,"resize_p99_ms":1.0,"l1_hit_rate":null,"scroll_l1_hit_rate":null,"rss_bytes":null,"structural_bytes":1,"artifact_bytes":null,"duration_ms":5.0},
        "profile": {}
    }"#;
    let parsed: Envelope = serde_json::from_str(old).expect("旧基线应可反序列化");
    let metrics = parsed.metrics();
    assert_eq!(metrics.ref_load_us, 0.0);
    assert_eq!(metrics.frame_p99_norm, 0.0);
}

#[test]
fn normalize_ratio_degenerates_on_invalid_reference() {
    assert_eq!(normalize_ratio(5.0, 0.0), 0.0);
    assert_eq!(normalize_ratio(5.0, -1.0), 0.0);
    assert_eq!(normalize_ratio(5.0, f64::NAN), 0.0);
    assert!((normalize_ratio(6.0, 3.0) - 2.0).abs() < f64::EPSILON);
}
