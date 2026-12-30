//! 帧遥测聚合:P0–P7 相位耗时直方图与缓存命中率(core-engine §4.1 P7 行)。
//!
//! 引擎不读时间:这里只做纯聚合,输入是宿主量好的纳秒数。仿真时间
//! ([`forma_kernel::VirtualClock`])决定动效与快照,观测耗时只进本模块,
//! 帧逻辑不读它的任何输出(AX-M18 详设 §2.1)。单次提交的
//! [`forma_kernel::FrameStats`] 是后端返回值,与本模块的跨帧直方图是两回事。

use forma_kernel::FramePhase;

/// Per-frame reactive and render profiler snapshot (`SPEC-V4-05-R5`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProfilerSnapshot {
    /// Memo/Effect evaluations executed during the last P1 reactive flush.
    pub reactive_eval_count: u64,
    /// Duration of the last P1 reactive flush in microseconds (`last_ns(ReactiveFlush) / 1_000`).
    pub reactive_duration_us: u64,
    /// Contiguous `(SceneItem discriminant, clip bits)` render batches in the last recorded scene.
    pub render_batches: u32,
    /// Draw calls submitted by the backend for the last frame (`0` when scene was reused).
    pub draw_calls: u32,
}

/// 相位耗时桶上界(纳秒):1µs、4µs、16µs、64µs、256µs、1.024ms、4.096ms。
pub const PHASE_BUCKET_BOUNDS_NS: [u64; 7] =
    [1_000, 4_000, 16_000, 64_000, 256_000, 1_024_000, 4_096_000];

/// 整帧耗时桶上界(纳秒):对齐 4ms、8ms、60Hz、30Hz、15Hz、100ms、250ms。
pub const FRAME_BUCKET_BOUNDS_NS: [u64; 7] = [
    4_000_000,
    8_000_000,
    16_700_000,
    33_300_000,
    66_700_000,
    100_000_000,
    250_000_000,
];

/// 桶数:7 个带上界的桶加 1 个开放桶。
pub const TELEMETRY_BUCKET_COUNT: usize = 8;

/// 直方图桶序号:第 `i` 桶覆盖 `(bounds[i-1], bounds[i]]`,末桶为 `> bounds[6]`。
#[must_use]
pub const fn bucket_for(bounds: &[u64; 7], ns: u64) -> usize {
    let mut index = 0;
    while index < 7 && ns > bounds[index] {
        index += 1;
    }
    index
}

/// 跨帧相位耗时直方图(P0–P7 各一套桶,外加整帧一套桶)。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PhaseHistogram {
    phase_buckets: [[u32; TELEMETRY_BUCKET_COUNT]; 8],
    frame_buckets: [u32; TELEMETRY_BUCKET_COUNT],
    last_ns: [u64; 8],
    total_ns: [u64; 8],
    max_ns: [u64; 8],
    frames: u64,
    frame_last_ns: u64,
    frame_total_ns: u64,
    frame_max_ns: u64,
}

impl PhaseHistogram {
    /// 记录一帧:8 个相位各自的耗时(纳秒,按 `FramePhase::index` 顺序)。
    ///
    /// 整帧耗时取 8 段之和;任何一段为 0 都是合法观测(该相位本帧无工作)。
    pub fn record_frame(&mut self, phase_ns: [u64; 8]) {
        let mut frame_ns = 0u64;
        for (phase, &ns) in phase_ns.iter().enumerate() {
            self.phase_buckets[phase][bucket_for(&PHASE_BUCKET_BOUNDS_NS, ns)] += 1;
            self.last_ns[phase] = ns;
            self.total_ns[phase] = self.total_ns[phase].saturating_add(ns);
            self.max_ns[phase] = self.max_ns[phase].max(ns);
            frame_ns = frame_ns.saturating_add(ns);
        }
        self.frame_buckets[bucket_for(&FRAME_BUCKET_BOUNDS_NS, frame_ns)] += 1;
        self.frames += 1;
        self.frame_last_ns = frame_ns;
        self.frame_total_ns = self.frame_total_ns.saturating_add(frame_ns);
        self.frame_max_ns = self.frame_max_ns.max(frame_ns);
    }

    /// 已记录的帧数。
    #[must_use]
    pub const fn frames(&self) -> u64 {
        self.frames
    }

    /// 某相位最近一帧的耗时(纳秒)。
    #[must_use]
    pub const fn last_ns(&self, phase: FramePhase) -> u64 {
        self.last_ns[phase.index() as usize]
    }

    /// 某相位的平均耗时(纳秒,整数除;尚无帧时为 0)。
    #[must_use]
    pub const fn mean_ns(&self, phase: FramePhase) -> u64 {
        if self.frames == 0 {
            return 0;
        }
        self.total_ns[phase.index() as usize] / self.frames
    }

    /// 某相位的最大耗时(纳秒)。
    #[must_use]
    pub const fn max_ns(&self, phase: FramePhase) -> u64 {
        self.max_ns[phase.index() as usize]
    }

    /// 某相位落入某桶的帧数(桶号越界时为 0)。
    #[must_use]
    pub const fn bucket_count(&self, phase: FramePhase, bucket: usize) -> u32 {
        if bucket >= TELEMETRY_BUCKET_COUNT {
            return 0;
        }
        self.phase_buckets[phase.index() as usize][bucket]
    }

    /// 某相位的全部桶计数。
    #[must_use]
    pub const fn bucket_counts(&self, phase: FramePhase) -> [u32; TELEMETRY_BUCKET_COUNT] {
        self.phase_buckets[phase.index() as usize]
    }

    /// 最近一帧的整帧耗时(纳秒)。
    #[must_use]
    pub const fn frame_last_ns(&self) -> u64 {
        self.frame_last_ns
    }

    /// 平均整帧耗时(纳秒)。
    #[must_use]
    pub const fn frame_mean_ns(&self) -> u64 {
        if self.frames == 0 {
            return 0;
        }
        self.frame_total_ns / self.frames
    }

    /// 最大整帧耗时(纳秒)。
    #[must_use]
    pub const fn frame_max_ns(&self) -> u64 {
        self.frame_max_ns
    }

    /// 整帧落入某桶的帧数(桶号越界时为 0)。
    #[must_use]
    pub const fn frame_bucket_count(&self, bucket: usize) -> u32 {
        if bucket >= TELEMETRY_BUCKET_COUNT {
            return 0;
        }
        self.frame_buckets[bucket]
    }

    /// 整帧的全部桶计数。
    #[must_use]
    pub const fn frame_bucket_counts(&self) -> [u32; TELEMETRY_BUCKET_COUNT] {
        self.frame_buckets
    }

    /// 整帧耗时的 P99(纳秒,分桶近似)。
    ///
    /// 取累计计数首次达到 `ceil(99% × frames)` 的桶,回该桶上界;落在开放桶
    /// (超过最后一个上界)时回实测最大值。尚无帧时为 0。
    #[must_use]
    pub const fn frame_p99_ns(&self) -> u64 {
        if self.frames == 0 {
            return 0;
        }
        let target = self.frames.saturating_mul(99).div_ceil(100);
        let mut cumulative = 0u64;
        let mut index = 0;
        while index < 7 {
            cumulative += self.frame_buckets[index] as u64;
            if cumulative >= target {
                return FRAME_BUCKET_BOUNDS_NS[index];
            }
            index += 1;
        }
        self.frame_max_ns
    }
}

/// 一层缓存的命中与未中计数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CacheRate {
    /// 命中次数。
    pub hits: u64,
    /// 未中次数。
    pub misses: u64,
}

impl CacheRate {
    /// 以给定命中与未中计数构造。
    #[must_use]
    pub const fn new(hits: u64, misses: u64) -> Self {
        Self { hits, misses }
    }

    /// 命中率(0..=1);没有任何查询时为 `None`。
    #[must_use]
    pub fn hit_rate(&self) -> Option<f32> {
        let total = self.hits.saturating_add(self.misses);
        (total > 0).then(|| self.hits as f32 / total as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_for_uses_upper_bounds() {
        assert_eq!(bucket_for(&PHASE_BUCKET_BOUNDS_NS, 0), 0);
        assert_eq!(bucket_for(&PHASE_BUCKET_BOUNDS_NS, 1_000), 0);
        assert_eq!(bucket_for(&PHASE_BUCKET_BOUNDS_NS, 1_001), 1);
        assert_eq!(bucket_for(&PHASE_BUCKET_BOUNDS_NS, 4_096_000), 6);
        assert_eq!(bucket_for(&PHASE_BUCKET_BOUNDS_NS, 4_096_001), 7);
    }

    #[test]
    fn record_frame_accumulates_per_phase_and_frame() {
        let mut histogram = PhaseHistogram::default();
        histogram.record_frame([1_000, 2_000, 0, 5_000, 0, 0, 0, 700_000]);
        histogram.record_frame([1_000, 0, 0, 0, 0, 0, 0, 0]);

        assert_eq!(histogram.frames(), 2);
        assert_eq!(histogram.last_ns(FramePhase::InputEnvIngestion), 1_000);
        assert_eq!(histogram.mean_ns(FramePhase::InputEnvIngestion), 1_000);
        assert_eq!(histogram.bucket_count(FramePhase::InputEnvIngestion, 0), 2);
        assert_eq!(histogram.last_ns(FramePhase::LayoutTextCoPass), 0);
        assert_eq!(histogram.mean_ns(FramePhase::LayoutTextCoPass), 2_500);
        assert_eq!(histogram.max_ns(FramePhase::LayoutTextCoPass), 5_000);
        assert_eq!(
            histogram.bucket_counts(FramePhase::LayoutTextCoPass),
            [1, 0, 1, 0, 0, 0, 0, 0]
        );
        // 700_000ns 落在 (256µs, 1.024ms] 桶;第二帧的 0 落在首桶。
        assert_eq!(
            histogram.bucket_counts(FramePhase::SemanticSyncTelemetry),
            [1, 0, 0, 0, 0, 1, 0, 0]
        );
        assert_eq!(histogram.frame_last_ns(), 1_000);
        assert_eq!(histogram.frame_mean_ns(), 354_500);
        assert_eq!(histogram.frame_max_ns(), 708_000);
        assert_eq!(histogram.frame_bucket_counts(), [2, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn frame_p99_returns_bucket_upper_bound() {
        let mut histogram = PhaseHistogram::default();
        for _ in 0..100 {
            histogram.record_frame([1_000_000, 0, 0, 0, 0, 0, 0, 0]);
        }
        assert_eq!(histogram.frame_p99_ns(), FRAME_BUCKET_BOUNDS_NS[0]);

        histogram.record_frame([0, 0, 0, 20_000_000, 0, 0, 0, 0]);
        histogram.record_frame([0, 0, 0, 20_000_000, 0, 0, 0, 0]);
        assert_eq!(histogram.frame_p99_ns(), FRAME_BUCKET_BOUNDS_NS[3]);
    }

    #[test]
    fn frame_p99_in_open_bucket_returns_observed_max() {
        let mut histogram = PhaseHistogram::default();
        assert_eq!(histogram.frame_p99_ns(), 0, "尚无帧时为 0");
        histogram.record_frame([0, 0, 0, 0, 0, 0, 0, 300_000_000]);
        assert_eq!(histogram.frame_p99_ns(), 300_000_000);
    }

    #[test]
    fn hit_rate_is_none_without_lookups() {
        assert_eq!(CacheRate::default().hit_rate(), None);
        let rate = CacheRate::new(3, 1).hit_rate();
        assert_eq!(rate, Some(0.75));
    }
}
