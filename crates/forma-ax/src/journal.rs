//! 审计台账落盘(K9,E7):append-only JSONL 段文件 + SHA-256 哈希链 + 保留期。
//!
//! 关闭标准(验收计划 :61):append-only 落盘 + actor/session + 密码学摘要 + 哈希链 + 保留期。
//! 详设 `docs/design/PHASE-8-GOVERNANCE-E7-M1.md` §3。内存审计面(`governance::AuditLog`)
//! 仍是权威窗口;本模块把记录增量密封进磁盘段文件,链跨会话与跨段连续。
//!
//! 零外部依赖:SHA-256 按 NIST FIPS 180-4 自实现(forma-ax 登记面仅 serde_json)。

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::governance::{AuditRecord, AuditVerdict};
use forma_kernel::RiskTier;
use serde_json::{Value, json};

/// 段文件字节数上界(超过后封段开新段)。
pub const SEGMENT_MAX_BYTES: u64 = 64 * 1024;
/// 保留段数(轮转时删除更旧段;尺寸制保留期,上界约 512 KiB/目录)。
pub const RETENTION_SEGMENTS: usize = 8;
/// 链首 `prev_hash`(创世占位;`seq == 0` 必须锚定此值,保留期裁头后仅校验连续性)。
pub const GENESIS_HASH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

const SHA_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256 消息摘要(FIPS 180-4;零依赖自实现)。
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let (full_blocks, rest) = data.as_chunks::<64>();
    let mut blocks: Vec<&[u8; 64]> = full_blocks.iter().collect();
    let rem = rest.len();
    // 填充:0x80 + 零 + 8 字节大端长度;rem+9>64 时补一个整块零。
    let mut tail = vec![0u8; if rem + 9 > 64 { 128 } else { 64 }];
    if rem > 0 {
        tail[..rem].copy_from_slice(&data[data.len() - rem..]);
    }
    // 0x80 必须紧跟消息字节:先填消息尾,再放填充标记(顺序颠倒会覆盖 0x80)。
    tail[rem] = 0x80;
    let tail_len = tail.len();
    tail[tail_len - 8..].copy_from_slice(&bit_len.to_be_bytes());
    // 填充尾可能是 128 字节(需两个块):按 64 字节逐块入列,不得整段当单块。
    let (tail_blocks, _) = tail.as_chunks::<64>();
    for chunk in tail_blocks {
        blocks.push(chunk);
    }
    for block in &blocks {
        let mut w = [0u32; 64];
        for (t, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[t] = u32::from_be_bytes(*word);
        }
        for t in 16..64 {
            let s0 = w[t - 15].rotate_right(7) ^ w[t - 15].rotate_right(18) ^ (w[t - 15] >> 3);
            let s1 = w[t - 2].rotate_right(17) ^ w[t - 2].rotate_right(19) ^ (w[t - 2] >> 10);
            w[t] = w[t - 16]
                .wrapping_add(s0)
                .wrapping_add(w[t - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for (t, k) in SHA_K.iter().enumerate() {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ ((!v[4]) & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(*k)
                .wrapping_add(w[t]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v[7] = v[6];
            v[6] = v[5];
            v[5] = v[4];
            v[4] = v[3].wrapping_add(t1);
            v[3] = v[2];
            v[2] = v[1];
            v[1] = v[0];
            v[0] = t1.wrapping_add(t2);
        }
        for (s, r) in h.iter_mut().zip(v) {
            *s = s.wrapping_add(r);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// SHA-256 十六进制摘要(小写)。
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for byte in sha256(data) {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn risk_label(risk: &RiskTier) -> &'static str {
    match risk {
        RiskTier::ReadOnly => "readonly",
        RiskTier::ReversibleMutation => "reversible",
        RiskTier::Destructive => "destructive",
    }
}

/// Optional audit metadata attached to `dev/reload_script` journal records (`SPEC-V6-01-R1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevReloadAuditMeta {
    /// Lowercase hex SHA-256 digest of the serialized JSON-RPC `params` bytes.
    pub payload_sha256: String,
    /// Byte length of the serialized JSON-RPC `params` bytes.
    pub byte_len: u64,
    /// Payload classification: `"fuic_ir"`, `"js_bundle"`, `"dtcg_json"`,
    /// `"js_bundle+dtcg_json"`, `"mixed"`, `"empty"`, or `"unknown"`.
    pub payload_kind: String,
    /// Decision outcome: `"allowed"`, `"denied"`, or `"rolled_back"`.
    pub outcome: String,
}

/// 台账记录(磁盘形态;`risk`/`verdict` 取稳定标签,checkpoint 只留 id)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalRecord {
    /// 全局单调序号。
    pub seq: u64,
    /// 调用时刻(虚拟时钟刻度)。
    pub tick_ns: u64,
    /// 工具名。
    pub tool: String,
    /// 风险标签。
    pub risk: String,
    /// 裁决标签。
    pub verdict: String,
    /// 关联检查点 id(仅可逆工具)。
    pub checkpoint: Option<u64>,
    /// 参数 FNV-1a 摘要(参数不入日志)。
    pub params_digest: u64,
    /// Optional `dev/reload_script` metadata (`payload_sha256`, `byte_len`, `payload_kind`, `outcome`).
    pub dev_reload: Option<DevReloadAuditMeta>,
}

/// 台账行:身份 + 链 + 记录(磁盘上另有 `hash` 字段)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalLine {
    /// 操作者身份(宿主注入,缺省 `local`)。
    pub actor: String,
    /// 会话标识(宿主注入,缺省 `stdio`)。
    pub session: String,
    /// 前一行哈希(链)。
    pub prev_hash: String,
    /// 审计记录。
    pub record: JournalRecord,
}

impl JournalLine {
    /// 从内存审计记录构造(身份由宿主供给)。
    #[must_use]
    pub fn of_record(actor: &str, session: &str, prev_hash: &str, record: &AuditRecord) -> Self {
        Self {
            actor: actor.to_owned(),
            session: session.to_owned(),
            prev_hash: prev_hash.to_owned(),
            record: JournalRecord {
                seq: record.seq,
                tick_ns: record.tick_ns,
                tool: record.tool.clone(),
                risk: risk_label(&record.risk).to_owned(),
                verdict: record.verdict.as_str().to_owned(),
                checkpoint: record.checkpoint.map(|c| c.0),
                params_digest: record.params_digest,
                dev_reload: None,
            },
        }
    }

    /// 规范 JSON(哈希输入;写入与校验共用同一构造,字节恒一致)。
    #[must_use]
    pub fn canonical_json(&self) -> Value {
        let mut record = json!({
            "seq": self.record.seq,
            "tick_ns": self.record.tick_ns,
            "tool": self.record.tool,
            "risk": self.record.risk,
            "verdict": self.record.verdict,
            "checkpoint": self.record.checkpoint,
            "params_digest": self.record.params_digest,
        });
        if let Some(meta) = &self.record.dev_reload {
            record["dev_reload"] = json!({
                "payload_sha256": meta.payload_sha256,
                "byte_len": meta.byte_len,
                "payload_kind": meta.payload_kind,
                "outcome": meta.outcome,
            });
        }
        json!({
            "actor": self.actor,
            "session": self.session,
            "prev_hash": self.prev_hash,
            "record": record,
        })
    }

    /// 从解析后的 JSON 行恢复(不含 `hash` 字段)。
    fn from_value(value: &Value) -> Option<Self> {
        let record = value.get("record")?;
        let dev_reload = match record.get("dev_reload") {
            None => None,
            Some(meta) => {
                let obj = meta.as_object()?;
                Some(DevReloadAuditMeta {
                    payload_sha256: obj.get("payload_sha256")?.as_str()?.to_owned(),
                    byte_len: obj.get("byte_len")?.as_u64()?,
                    payload_kind: obj.get("payload_kind")?.as_str()?.to_owned(),
                    outcome: obj.get("outcome")?.as_str()?.to_owned(),
                })
            }
        };
        Some(Self {
            actor: value.get("actor")?.as_str()?.to_owned(),
            session: value.get("session")?.as_str()?.to_owned(),
            prev_hash: value.get("prev_hash")?.as_str()?.to_owned(),
            record: JournalRecord {
                seq: record.get("seq")?.as_u64()?,
                tick_ns: record.get("tick_ns")?.as_u64()?,
                tool: record.get("tool")?.as_str()?.to_owned(),
                risk: record.get("risk")?.as_str()?.to_owned(),
                verdict: record.get("verdict")?.as_str()?.to_owned(),
                checkpoint: record.get("checkpoint").and_then(Value::as_u64),
                params_digest: record.get("params_digest")?.as_u64()?,
                dev_reload,
            },
        })
    }
}

fn segment_name(start_seq: u64) -> String {
    format!("audit-{start_seq:012}.jsonl")
}

/// 段文件名按起始 seq 升序。
fn list_segments(dir: &Path) -> Vec<PathBuf> {
    let mut names: Vec<(String, PathBuf)> = match fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let name = path.file_name()?.to_str()?.to_owned();
                if name.starts_with("audit-") && name.ends_with(".jsonl") {
                    Some((name.clone(), path))
                } else {
                    None
                }
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort_by(|a, b| a.0.cmp(&b.0));
    names.into_iter().map(|(_, path)| path).collect()
}

fn last_line_hash(path: &Path) -> std::io::Result<Option<(String, u64)>> {
    let mut file = OpenOptions::new().read(true).open(path)?;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    let Some(line) = text.lines().last() else {
        return Ok(None);
    };
    let value: Value = serde_json::from_str(line).map_err(|err| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("corrupt journal tail {}: {err}", path.display()),
        )
    })?;
    let hash = value
        .get("hash")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("journal tail {} missing hash", path.display()),
            )
        })?
        .to_owned();
    let parsed = JournalLine::from_value(&value).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("journal tail {} missing fields", path.display()),
        )
    })?;
    let actual = sha256_hex(parsed.canonical_json().to_string().as_bytes());
    if actual != hash {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("journal tail {} hash mismatch", path.display()),
        ));
    }
    Ok(Some((hash, parsed.record.seq)))
}

fn segment_bytes(path: &Path) -> u64 {
    fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

/// 审计台账 journal:append-only 段文件 + 跨段哈希链 + 保留期。
#[derive(Debug)]
pub struct AuditJournal {
    dir: PathBuf,
    current: Option<(PathBuf, File, u64)>,
    prev_hash: String,
    next_seq: u64,
    segment_limit: u64,
    retention: usize,
    #[cfg(test)]
    fail_writes: bool,
}

impl AuditJournal {
    /// 打开(或惰性创建)目录下的 journal;恢复既有链尾哈希。
    ///
    /// # Errors
    /// 目录创建或段尾读取失败时返回 IO 错误。
    pub fn open(dir: &Path) -> std::io::Result<Self> {
        Self::open_with(dir, SEGMENT_MAX_BYTES, RETENTION_SEGMENTS)
    }

    /// 显式参数变体(测试/嵌入宿主用;生产缺省见 [`AuditJournal::open`])。
    ///
    /// # Errors
    /// 目录创建或段尾校验失败时返回 IO 错误。
    pub fn open_with(dir: &Path, segment_limit: u64, retention: usize) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let segments = list_segments(dir);
        let mut tail: Option<(String, u64)> = None;
        for path in segments.iter().rev() {
            if let Some(found) = last_line_hash(path)? {
                tail = Some(found);
                break;
            }
        }
        let (prev_hash, next_seq) = match tail {
            Some((hash, last_seq)) => (hash, last_seq.saturating_add(1)),
            None => (GENESIS_HASH.to_owned(), 0),
        };
        let current = segments
            .last()
            .filter(|path| segment_bytes(path) < segment_limit)
            .map(|path| -> std::io::Result<(PathBuf, File, u64)> {
                let file = OpenOptions::new().append(true).open(path)?;
                let bytes = segment_bytes(path);
                Ok((path.clone(), file, bytes))
            })
            .transpose()?;
        Ok(Self {
            dir: dir.to_path_buf(),
            current,
            prev_hash,
            next_seq,
            segment_limit,
            retention,
            #[cfg(test)]
            fail_writes: false,
        })
    }

    #[cfg(test)]
    pub(crate) fn set_fail_writes(&mut self, fail: bool) {
        self.fail_writes = fail;
    }

    /// Next monotonic sequence number assigned on append (survives reopen).
    #[must_use]
    pub const fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Open or rotate the active segment without pruning older retained segments.
    ///
    /// Callers must invoke this before executing irreversible side effects so
    /// unwritable or faulted journals fail closed without deleting history.
    pub(crate) fn prepare_write(&mut self) -> std::io::Result<()> {
        self.ensure_segment_open()
    }

    fn ensure_segment_open(&mut self) -> std::io::Result<()> {
        #[cfg(test)]
        if self.fail_writes {
            return Err(std::io::Error::other(
                "injected audit journal write failure",
            ));
        }
        // Rotate when full or absent; pruning is deferred until sync_data() succeeds.
        let need_rotate = match &self.current {
            Some((_, _, bytes)) => *bytes >= self.segment_limit,
            None => true,
        };
        if need_rotate {
            let path = self.dir.join(segment_name(self.next_seq));
            let file = OpenOptions::new().create(true).append(true).open(&path)?;
            self.current = Some((path, file, 0));
        }
        Ok(())
    }

    /// 追加一条审计记录,返回其密封哈希。
    ///
    /// # Errors
    /// 写盘失败时返回 IO 错误(调用方应视为台账不可用,不得静默丢失)。
    pub fn append(
        &mut self,
        actor: &str,
        session: &str,
        record: &AuditRecord,
    ) -> std::io::Result<String> {
        self.append_inner(actor, session, record, None)
    }

    /// Append a `dev/reload_script` audit record with payload digest metadata.
    ///
    /// # Errors
    /// Returns an IO error if segment open, write, flush, or `sync_data` fails.
    pub(crate) fn append_dev_reload(
        &mut self,
        actor: &str,
        session: &str,
        tick_ns: u64,
        verdict: AuditVerdict,
        params_digest: u64,
        meta: DevReloadAuditMeta,
    ) -> std::io::Result<String> {
        let record = AuditRecord {
            seq: 0,
            tick_ns,
            tool: "dev/reload_script".to_owned(),
            risk: RiskTier::Destructive,
            verdict,
            checkpoint: None,
            params_digest,
        };
        self.append_inner(actor, session, &record, Some(meta))
    }

    fn append_inner(
        &mut self,
        actor: &str,
        session: &str,
        record: &AuditRecord,
        dev_reload: Option<DevReloadAuditMeta>,
    ) -> std::io::Result<String> {
        self.ensure_segment_open()?;
        let journal_seq = self.next_seq;
        let mut line = JournalLine::of_record(actor, session, &self.prev_hash, record);
        line.record.seq = journal_seq;
        line.record.dev_reload = dev_reload;
        let canonical = line.canonical_json().to_string();
        let hash = sha256_hex(canonical.as_bytes());
        let mut on_disk = line.canonical_json();
        on_disk["hash"] = json!(hash);
        let encoded = on_disk.to_string();
        let Some((_, file, bytes)) = self.current.as_mut() else {
            return Err(std::io::Error::other("journal segment missing"));
        };
        writeln!(file, "{encoded}")?;
        file.flush()?;
        file.sync_data()?;
        *bytes += encoded.len() as u64 + 1;
        self.prev_hash = hash.clone();
        self.next_seq = journal_seq.saturating_add(1);
        // Prune only after the new record is durably synced.
        self.prune();
        Ok(hash)
    }

    /// 当前链尾哈希。
    #[must_use]
    pub fn tail_hash(&self) -> &str {
        &self.prev_hash
    }

    fn prune(&mut self) {
        let keep = self.retention.max(1);
        let segments = list_segments(&self.dir);
        if segments.len() <= keep {
            return;
        }
        let excess = segments.len() - keep;
        for path in segments.into_iter().take(excess) {
            if self
                .current
                .as_ref()
                .is_some_and(|(cur, _, _)| cur == &path)
            {
                continue;
            }
            let _ = fs::remove_file(path);
        }
    }
}

/// `verify_dir` 的对账报告。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalReport {
    /// 参与校验的段文件数。
    pub segments: usize,
    /// 参与校验的记录数。
    pub records: usize,
    /// 首处破坏(哈希不匹配/链断裂/seq 不连续/行不可解析);`None` = 全链干净。
    pub first_break: Option<String>,
}

/// 对账校验:按段序遍历,逐行重算哈希、校验链与 seq 连续性。
///
/// 保留期裁掉的链头不强校验创世(段内与跨段连续性即防篡改面)。
#[must_use]
pub fn verify_dir(dir: &Path) -> JournalReport {
    let segments = list_segments(dir);
    let mut records = 0usize;
    let mut prev_hash: Option<String> = None;
    let mut expect_seq: Option<u64> = None;
    for path in &segments {
        let mut text = String::new();
        let Ok(mut file) = OpenOptions::new().read(true).open(path) else {
            return JournalReport {
                segments: segments.len(),
                records,
                first_break: Some(format!("segment unreadable: {}", path.display())),
            };
        };
        if file.read_to_string(&mut text).is_err() {
            return JournalReport {
                segments: segments.len(),
                records,
                first_break: Some(format!("segment not utf8: {}", path.display())),
            };
        }
        for (idx, line) in text.lines().enumerate() {
            let where_ = format!("{}#{}", path.display(), idx);
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                return JournalReport {
                    segments: segments.len(),
                    records,
                    first_break: Some(format!("{where_}: malformed json")),
                };
            };
            let claimed = value
                .get("hash")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let Some(parsed) = JournalLine::from_value(&value) else {
                return JournalReport {
                    segments: segments.len(),
                    records,
                    first_break: Some(format!("{where_}: missing fields")),
                };
            };
            let actual = sha256_hex(parsed.canonical_json().to_string().as_bytes());
            if actual != claimed {
                return JournalReport {
                    segments: segments.len(),
                    records,
                    first_break: Some(format!("{where_}: hash mismatch")),
                };
            }
            match &prev_hash {
                Some(prev) => {
                    if parsed.prev_hash != *prev {
                        return JournalReport {
                            segments: segments.len(),
                            records,
                            first_break: Some(format!("{where_}: chain break")),
                        };
                    }
                }
                None => {
                    if parsed.record.seq == 0 && parsed.prev_hash != GENESIS_HASH {
                        return JournalReport {
                            segments: segments.len(),
                            records,
                            first_break: Some(format!("{where_}: genesis prev_hash mismatch")),
                        };
                    }
                }
            }
            if let Some(expect) = expect_seq
                && parsed.record.seq != expect
            {
                return JournalReport {
                    segments: segments.len(),
                    records,
                    first_break: Some(format!(
                        "{}: seq gap (expect {expect}, got {})",
                        where_, parsed.record.seq
                    )),
                };
            }
            expect_seq = Some(parsed.record.seq + 1);
            prev_hash = Some(claimed);
            records += 1;
        }
    }
    JournalReport {
        segments: segments.len(),
        records,
        first_break: None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use forma_kernel::CheckpointId;
    use std::sync::atomic::{AtomicU64, Ordering};

    static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = DIR_SEQ.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("forma-journal-{tag}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn record(seq: u64, tool: &str) -> AuditRecord {
        AuditRecord {
            seq,
            tick_ns: seq * 1_000_000,
            tool: tool.to_owned(),
            risk: RiskTier::ReadOnly,
            verdict: AuditVerdict::Allowed,
            checkpoint: (seq == 1).then_some(CheckpointId(7)),
            params_digest: 42,
        }
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn journal_roundtrip_and_chain_hold() {
        let dir = temp_dir("roundtrip");
        let mut journal = AuditJournal::open(&dir).expect("open");
        for seq in 0..3u64 {
            let hash = journal
                .append("local", "stdio", &record(seq, "forma/inspect_tree"))
                .expect("append");
            assert_eq!(journal.tail_hash(), hash);
        }
        let report = verify_dir(&dir);
        assert_eq!(report.records, 3, "report: {report:?}");
        assert_eq!(report.first_break, None, "report: {report:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_resumes_chain_across_reopen() {
        let dir = temp_dir("resume");
        {
            let mut journal = AuditJournal::open(&dir).expect("open");
            for seq in 0..2u64 {
                journal
                    .append("actor-a", "sess-1", &record(seq, "forma/inspect_tree"))
                    .expect("append");
            }
        }
        let mut journal = AuditJournal::open(&dir).expect("reopen");
        for seq in 2..4u64 {
            journal
                .append("actor-b", "sess-2", &record(seq, "forma/query_telemetry"))
                .expect("append");
        }
        let report = verify_dir(&dir);
        assert_eq!(report.records, 4, "report: {report:?}");
        assert_eq!(report.first_break, None, "report: {report:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn journal_rotates_and_prunes_by_retention() {
        let dir = temp_dir("rotate");
        let mut journal = AuditJournal::open_with(&dir, 64, 3).expect("open");
        for seq in 0..12u64 {
            journal
                .append("local", "stdio", &record(seq, "forma/inspect_tree"))
                .expect("append");
        }
        let segments = list_segments(&dir);
        assert!(
            segments.len() <= 3,
            "retention must prune, got {} segments: {segments:?}",
            segments.len()
        );
        let report = verify_dir(&dir);
        // 保留期按设计裁掉链头(旧记录随段删除);幸存段内+跨段链必须完整可验。
        assert!(
            report.records >= 1,
            "surviving records must remain verifiable: {report:?}"
        );
        assert_eq!(
            report.first_break, None,
            "chain must survive pruning: {report:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_line_is_detected() {
        let dir = temp_dir("tamper");
        let mut journal = AuditJournal::open(&dir).expect("open");
        for seq in 0..3u64 {
            journal
                .append("local", "stdio", &record(seq, "forma/inspect_tree"))
                .expect("append");
        }
        drop(journal);
        let segment = list_segments(&dir).remove(0);
        let mut text = fs::read_to_string(&segment).expect("read");
        text = text.replacen("forma/inspect_tree", "forma/tampered", 1);
        fs::write(&segment, text).expect("write");
        let report = verify_dir(&dir);
        assert!(
            report
                .first_break
                .as_deref()
                .is_some_and(|b| b.contains("hash mismatch")),
            "report: {report:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleted_line_breaks_seq_continuity() {
        let dir = temp_dir("gap");
        let mut journal = AuditJournal::open(&dir).expect("open");
        for seq in 0..3u64 {
            journal
                .append("local", "stdio", &record(seq, "forma/inspect_tree"))
                .expect("append");
        }
        drop(journal);
        let segment = list_segments(&dir).remove(0);
        let text = fs::read_to_string(&segment).expect("read");
        let mut lines: Vec<&str> = text.lines().collect();
        lines.remove(1);
        fs::write(&segment, lines.join("\n") + "\n").expect("write");
        let report = verify_dir(&dir);
        // 删行同时破坏链(prev_hash 指向被删行)与 seq;链校验先行,标签为 chain break。
        assert!(
            report
                .first_break
                .as_deref()
                .is_some_and(|b| b.contains("chain break")),
            "report: {report:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reopen_continues_seq_even_when_caller_resets_to_zero() {
        let dir = temp_dir("reopen-seq");
        {
            let mut journal = AuditJournal::open(&dir).expect("open");
            journal
                .append("a", "s1", &record(0, "forma/inspect_tree"))
                .expect("append 0");
            journal
                .append("a", "s1", &record(1, "forma/query_telemetry"))
                .expect("append 1");
        }
        let mut reopened = AuditJournal::open(&dir).expect("reopen");
        assert_eq!(reopened.next_seq(), 2);
        reopened
            .append("b", "s2", &record(0, "forma/inspect_tree"))
            .expect("append reset seq");
        let report = verify_dir(&dir);
        assert_eq!(report.records, 3, "{report:?}");
        assert_eq!(report.first_break, None, "{report:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_fails_closed_on_corrupt_tail() {
        let dir = temp_dir("corrupt-tail");
        {
            let mut journal = AuditJournal::open(&dir).expect("open");
            journal
                .append("a", "s1", &record(0, "forma/inspect_tree"))
                .expect("append");
        }
        let segment = list_segments(&dir).remove(0);
        let mut file = OpenOptions::new().append(true).open(&segment).unwrap();
        writeln!(file, "{{not valid json").unwrap();
        let err = AuditJournal::open(&dir).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_dir_rejects_bad_genesis_prev_hash() {
        let dir = temp_dir("bad-genesis");
        fs::create_dir_all(&dir).unwrap();
        let rec = record(0, "forma/inspect_tree");
        let line = JournalLine::of_record("a", "s1", "f".repeat(64).as_str(), &rec);
        let hash = sha256_hex(line.canonical_json().to_string().as_bytes());
        let mut on_disk = line.canonical_json();
        on_disk["hash"] = json!(hash);
        fs::write(dir.join(segment_name(0)), format!("{on_disk}\n")).unwrap();
        let report = verify_dir(&dir);
        assert!(
            report
                .first_break
                .as_deref()
                .is_some_and(|b| b.contains("genesis prev_hash mismatch")),
            "report: {report:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn retention_zero_keeps_newly_opened_segment() {
        let dir = temp_dir("ret-zero");
        let mut journal = AuditJournal::open_with(&dir, 64, 0).expect("open");
        for seq in 0..4u64 {
            journal
                .append("local", "stdio", &record(seq, "forma/inspect_tree"))
                .expect("append");
        }
        let segments = list_segments(&dir);
        assert_eq!(segments.len(), 1, "active segment must never be deleted");
        let report = verify_dir(&dir);
        assert_eq!(report.records, 1, "{report:?}");
        assert_eq!(report.first_break, None, "{report:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dev_reload_journal_meta_roundtrips_and_detects_tampering() {
        let dir = temp_dir("dev-reload-meta");
        let mut journal = AuditJournal::open(&dir).expect("open");
        journal
            .append("local", "stdio", &record(0, "forma/inspect_tree"))
            .expect("append legacy");
        let meta = DevReloadAuditMeta {
            payload_sha256: sha256_hex(br#"{"bundle":"1"}"#),
            byte_len: 14,
            payload_kind: "js_bundle".to_owned(),
            outcome: "denied".to_owned(),
        };
        journal
            .append_dev_reload(
                "live-mcp",
                "live",
                1_000_000,
                AuditVerdict::Blocked,
                7,
                meta,
            )
            .expect("append dev_reload");
        drop(journal);

        let segment = list_segments(&dir).remove(0);
        let original = fs::read_to_string(&segment).expect("read");
        let raw_lines: Vec<&str> = original.lines().collect();
        assert_eq!(raw_lines.len(), 2);
        let legacy: Value = serde_json::from_str(raw_lines[0]).expect("parse legacy");
        assert!(legacy["record"].get("dev_reload").is_none());

        let report = verify_dir(&dir);
        assert_eq!(report.records, 2, "{report:?}");
        assert_eq!(report.first_break, None, "{report:?}");

        // Mutating outcome must break hash verification.
        fs::write(&segment, original.replacen("denied", "allowed", 1)).unwrap();
        let bad_outcome = verify_dir(&dir);
        assert!(
            bad_outcome
                .first_break
                .as_deref()
                .is_some_and(|b| b.contains("hash mismatch")),
            "{bad_outcome:?}"
        );

        // Mutating payload_sha256 must break hash verification.
        let sha = sha256_hex(br#"{"bundle":"1"}"#);
        let bad_sha_text = original.replacen(&sha, &"f".repeat(64), 1);
        fs::write(&segment, bad_sha_text).unwrap();
        let bad_sha = verify_dir(&dir);
        assert!(
            bad_sha
                .first_break
                .as_deref()
                .is_some_and(|b| b.contains("hash mismatch")),
            "{bad_sha:?}"
        );

        // Injecting "dev_reload": null on the legacy line must fail parsing/verification.
        let mut legacy_null = legacy;
        legacy_null["record"]["dev_reload"] = Value::Null;
        fs::write(&segment, format!("{legacy_null}\n{}\n", raw_lines[1])).unwrap();
        let bad_null = verify_dir(&dir);
        assert!(
            bad_null
                .first_break
                .as_deref()
                .is_some_and(|b| b.contains("missing fields")),
            "{bad_null:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prepare_write_does_not_prune_retained_segments() {
        let dir = temp_dir("prepare-no-prune");
        let mut journal = AuditJournal::open_with(&dir, 64, 2).expect("open");
        journal
            .append("local", "stdio", &record(0, "forma/inspect_tree"))
            .expect("append 0");
        journal
            .append("local", "stdio", &record(1, "forma/inspect_tree"))
            .expect("append 1");
        let before = list_segments(&dir);
        assert_eq!(before.len(), 2, "{before:?}");
        journal.prepare_write().expect("prepare_write");
        let after = list_segments(&dir);
        assert!(
            before.iter().all(|p| after.contains(p)),
            "prepare_write must never delete older retained segments: before={before:?} after={after:?}"
        );
        // Pruning still happens once a record is durably synced.
        journal
            .append("local", "stdio", &record(2, "forma/inspect_tree"))
            .expect("append 2");
        let after_append = list_segments(&dir);
        assert!(after_append.len() <= 2, "{after_append:?}");
        assert_eq!(verify_dir(&dir).first_break, None);
        let _ = fs::remove_dir_all(&dir);
    }
}
