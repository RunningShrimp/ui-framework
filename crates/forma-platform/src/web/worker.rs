//! Browser Web Worker transport backed by a real Rust WASM worker entry and
//! `SharedArrayBuffer` / `Atomics` SPSC ring buffer (`SPEC-V6-02-R5`, `AC6`).
//!
//! Each Dedicated Worker synchronously instantiates its own isolated `WebAssembly.Instance`
//! from the main thread's already-compiled `WebAssembly.Module` (`wasm_bindgen::module()`),
//! avoiding `__wbindgen_start()`, extra fetches, and duplicate Cargo crates. A real Rust
//! `panic!` (`unreachable` trap under `panic = "abort"`) poisons only that Worker's instance
//! and is isolated as `kind: "wasm-trap"`, then cleanly re-instantiated on the next dispatch.
//!
//! When `crossOriginIsolated && SharedArrayBuffer` is active, requests, responses, and
//! cooperative per-slot cancel flags traverse a lock-free `SharedArrayBuffer` + `Atomics`
//! ring buffer (`HDR_TRAP_CODE` resets to `TRAP_NONE` on each successful completion).
//! Without COOP/COEP (`MessageWorkersOnly`), the same WASM Worker runs over `postMessage`
//! with cooperative cancel messages and the same grace-timeout `terminate()` fallback.

use forma_kernel::FormaError;
use forma_runtime::JobId;

/// Magic header `"FWRK"` stored at word `0` of the `SharedArrayBuffer` control header.
pub const RING_MAGIC: u32 = 0x4657_524B;
/// Ring protocol version stored at word `1`.
pub const RING_VERSION: u32 = 1;
/// Number of slots in each SPSC ring (request ring and response ring; power of 2).
pub const RING_SLOT_COUNT: usize = 8;
/// Control header length in `i32` words (128 bytes, 8-byte aligned).
pub const RING_HEADER_WORDS: usize = 32;
/// Control header length in bytes.
pub const RING_HEADER_BYTES: usize = RING_HEADER_WORDS * 4;
/// Fixed stride per ring slot in bytes (8-byte aligned).
pub const RING_SLOT_BYTES: usize = 4096;
/// Fixed per-slot frame header length in bytes (8-byte aligned).
pub const SLOT_HEADER_BYTES: usize = 48;
/// Maximum payload bytes fitting in one ring slot (`4096 - 48 = 4048`).
pub const MAX_RING_PAYLOAD_BYTES: usize = RING_SLOT_BYTES - SLOT_HEADER_BYTES;
/// Maximum scratch buffer growth allowed inside `forma_worker_buf_ptr` (1 MiB, OOM guard).
pub const MAX_WORKER_SCRATCH_BYTES: usize = 1024 * 1024;
/// Grace window (ms) before cooperative cancel escalates to hard `worker.terminate()`.
pub const CANCEL_GRACE_MS: u64 = 250;
/// Grace window (ns) before cooperative cancel escalates to hard `worker.terminate()`.
pub const CANCEL_GRACE_NS: u64 = CANCEL_GRACE_MS * 1_000_000;
/// Total `SharedArrayBuffer` byte length per worker slot (`128 + 2 * 8 * 4096 = 65,664 B`).
pub const DEFAULT_RING_BUFFER_BYTES: usize =
    RING_HEADER_BYTES + 2 * RING_SLOT_COUNT * RING_SLOT_BYTES;

/// Header word index: magic identifier (`RING_MAGIC`).
pub const HDR_MAGIC: usize = 0;
/// Header word index: protocol version (`RING_VERSION`).
pub const HDR_VERSION: usize = 1;
/// Header word index: monotonic `u32` request write cursor (Main writes).
pub const HDR_REQ_HEAD: usize = 2;
/// Header word index: monotonic `u32` request read cursor (Worker writes on every exit path).
pub const HDR_REQ_TAIL: usize = 3;
/// Header word index: monotonic `u32` response write cursor (Worker writes after frame bytes).
pub const HDR_RESP_HEAD: usize = 4;
/// Header word index: monotonic `u32` response read cursor (Main writes after consuming frame).
pub const HDR_RESP_TAIL: usize = 5;
/// Header word index: latest request trap code (`TRAP_NONE` on successful completion).
pub const HDR_TRAP_CODE: usize = 6;
/// Header word index: slot count per ring (`RING_SLOT_COUNT`).
pub const HDR_CAPACITY: usize = 7;
/// Header word index: slot stride in bytes (`RING_SLOT_BYTES`).
pub const HDR_SLOT_STRIDE: usize = 8;
/// Header word index: wake sequence bumped via `Atomics.add` + `Atomics.notify` after request publish.
pub const HDR_NOTIFY_SEQ: usize = 9;
/// Header word index: completed SAB ring request counter.
pub const HDR_ATOMICS_ROUNDTRIPS: usize = 10;
/// Header word index: diagnostic output byte count of the latest completed request.
pub const HDR_LAST_RESULT_LEN: usize = 11;
/// Header word index: base of per-ring-slot cooperative cancel words (`16..24`).
pub const HDR_CANCEL_BASE: usize = 16;

/// Worker request op: echo input bytes unchanged.
pub const OP_ECHO: u32 = 1;
/// Worker request op: wrapping little-endian `u32` sum (rejects `len % 4 != 0`).
pub const OP_SUM_U32: u32 = 2;
/// Worker request op: deliberate Rust `panic!` triggering real WASM trap isolation.
pub const OP_PANIC_TEST: u32 = 3;
/// Worker request op: cooperative wait until cancel flag or message arrives.
pub const OP_HANG_TEST: u32 = 4;

/// Worker response kind: normal completion.
pub const RESP_COMPLETED: u32 = 1;
/// Worker response kind: non-trap operational or protocol failure.
pub const RESP_FAILED: u32 = 2;
/// Worker response kind: cooperative cancellation acknowledgement.
pub const RESP_CANCELLED: u32 = 3;
/// Worker response kind: caught Rust WASM trap (`unreachable` / runtime error).
pub const RESP_WASM_TRAP: u32 = 4;
/// Worker response kind: intermediate progress report.
pub const RESP_PROGRESS: u32 = 5;

/// Frame flag bit 0: cancellation was observed for this frame.
pub const FRAME_FLAG_CANCELLED: u32 = 1;

/// Trap code: no error.
pub const TRAP_NONE: u32 = 0;
/// Trap code: caught WASM trap (`WebAssembly.RuntimeError` or thrown JS error from WASM).
pub const TRAP_WASM: u32 = 1;
/// Trap code: unrecognized operation discriminant.
pub const TRAP_UNKNOWN_OP: u32 = 2;
/// Trap code: cooperatively cancelled.
pub const TRAP_CANCELLED: u32 = 3;
/// Trap code: payload length invalid or exceeds slot/scratch budget.
pub const TRAP_PAYLOAD_TOO_LARGE: u32 = 4;
/// Trap code: worker WASM module instantiation failed.
pub const TRAP_INIT_FAILED: u32 = 5;

/// Dispatcher error code: unknown operation discriminant.
pub const DISPATCH_ERR_UNKNOWN_OP: i32 = -1;
/// Dispatcher error code: invalid payload length or alignment.
pub const DISPATCH_ERR_BAD_LEN: i32 = -2;

/// Identifies the worker execution engine (`"wasm"`, `SPEC-V6-02-R5`, `AC6`).
#[must_use]
pub const fn worker_kind() -> &'static str {
    "wasm"
}

/// Number of live managed JS `Closure` handles held by Web `canvas`/`worker` slots.
/// Delegates directly to [`crate::web::closure_live_count`] (single source of truth).
#[must_use]
pub fn closure_live_count() -> usize {
    crate::web::closure_live_count()
}

/// Flat snapshot of `BrowserWorkerTransport` execution and cancellation counters (`SPEC-V6-02-R5`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WebWorkerTelemetrySnapshot {
    /// Active data channel (`"atomics-ring"` or `"post-message"`).
    pub transport_mode: &'static str,
    /// Most recent cancel path (`"cooperative"`, `"terminate-fallback"`, or `"none"`).
    pub cancel_mode: &'static str,
    /// Cumulative requests completed through the `SharedArrayBuffer`/`Atomics` ring.
    pub atomics_roundtrips: u64,
    /// Cumulative cooperative cancel acknowledgements observed.
    pub cooperative_cancels: u64,
    /// Cumulative hard `worker.terminate()` fallbacks after grace timeout.
    pub terminate_fallbacks: u64,
    /// Number of worker slots currently awaiting cooperative cancel ack.
    pub pending_cancels: u32,
}

impl Default for WebWorkerTelemetrySnapshot {
    fn default() -> Self {
        Self {
            transport_mode: "post-message",
            cancel_mode: "none",
            atomics_roundtrips: 0,
            cooperative_cancels: 0,
            terminate_fallbacks: 0,
            pending_cancels: 0,
        }
    }
}

/// Map a wire operation name to its numeric ring opcode.
#[must_use]
pub fn op_code_from_name(op: &str) -> Option<u32> {
    match op {
        "echo" => Some(OP_ECHO),
        "sum_u32" => Some(OP_SUM_U32),
        "panic_test" => Some(OP_PANIC_TEST),
        "hang_test" => Some(OP_HANG_TEST),
        _ => None,
    }
}

/// Map a numeric ring opcode back to its diagnostic operation name.
#[must_use]
pub const fn op_name_from_code(code: u32) -> &'static str {
    match code {
        OP_ECHO => "echo",
        OP_SUM_U32 => "sum_u32",
        OP_PANIC_TEST => "panic_test",
        OP_HANG_TEST => "hang_test",
        _ => "unknown",
    }
}

/// Fixed 48-byte little-endian header stored at the start of every ring slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingFrameHeader {
    /// Full 64-bit job identifier (`JobId.0`).
    pub id: u64,
    /// Full 64-bit caller epoch.
    pub epoch: u64,
    /// Full 64-bit worker-slot generation.
    pub generation: u64,
    /// Request opcode (`OP_*`) or response kind (`RESP_*`).
    pub op_or_kind: u32,
    /// Payload length in bytes following the 48-byte header.
    pub payload_len: u32,
    /// Frame flag bitmask (`FRAME_FLAG_*`).
    pub flags: u32,
    /// Trap/outcome code (`TRAP_*`).
    pub trap_code: u32,
}

/// Owned decoded frame extracted from a ring slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RingJobFrame {
    /// Decoded 48-byte header.
    pub header: RingFrameHeader,
    /// Owned payload bytes (`len == header.payload_len`).
    pub payload: Vec<u8>,
}

fn ring_err(reason: &str) -> FormaError {
    FormaError::InvalidOperation {
        reason: reason.to_owned(),
    }
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> Result<u32, FormaError> {
    let slice = buf
        .get(off..off + 4)
        .ok_or_else(|| ring_err("worker ring buffer truncated"))?;
    let mut b = [0u8; 4];
    b.copy_from_slice(slice);
    Ok(u32::from_le_bytes(b))
}

#[inline]
fn read_u64_le(buf: &[u8], off: usize) -> Result<u64, FormaError> {
    let slice = buf
        .get(off..off + 8)
        .ok_or_else(|| ring_err("worker ring buffer truncated"))?;
    let mut b = [0u8; 8];
    b.copy_from_slice(slice);
    Ok(u64::from_le_bytes(b))
}

#[inline]
fn write_u32_le(buf: &mut [u8], off: usize, val: u32) -> Result<(), FormaError> {
    let slice = buf
        .get_mut(off..off + 4)
        .ok_or_else(|| ring_err("worker ring buffer truncated"))?;
    slice.copy_from_slice(&val.to_le_bytes());
    Ok(())
}

#[inline]
fn write_u64_le(buf: &mut [u8], off: usize, val: u64) -> Result<(), FormaError> {
    let slice = buf
        .get_mut(off..off + 8)
        .ok_or_else(|| ring_err("worker ring buffer truncated"))?;
    slice.copy_from_slice(&val.to_le_bytes());
    Ok(())
}

/// Compute total ring buffer byte size for `(capacity, slot_stride)`, checking overflow and power-of-2.
#[must_use]
pub fn ring_buffer_byte_len(capacity: usize, slot_stride: usize) -> Option<usize> {
    if capacity == 0 || !capacity.is_power_of_two() || capacity > RING_SLOT_COUNT {
        return None;
    }
    if slot_stride < SLOT_HEADER_BYTES {
        return None;
    }
    let one_ring = capacity.checked_mul(slot_stride)?;
    let both = one_ring.checked_mul(2)?;
    RING_HEADER_BYTES.checked_add(both)
}

/// Initialize the 128-byte ring control header and clear all cancel/cursor words.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if geometry is invalid or `buf` is too small.
pub fn init_ring_header(
    buf: &mut [u8],
    capacity: usize,
    slot_stride: usize,
) -> Result<(), FormaError> {
    let needed = ring_buffer_byte_len(capacity, slot_stride)
        .ok_or_else(|| ring_err("invalid worker ring geometry"))?;
    if buf.len() < needed {
        return Err(ring_err("worker ring buffer too small"));
    }
    buf[..RING_HEADER_BYTES].fill(0);
    write_u32_le(buf, HDR_MAGIC * 4, RING_MAGIC)?;
    write_u32_le(buf, HDR_VERSION * 4, RING_VERSION)?;
    write_u32_le(buf, HDR_CAPACITY * 4, capacity as u32)?;
    write_u32_le(buf, HDR_SLOT_STRIDE * 4, slot_stride as u32)?;
    Ok(())
}

fn validate_ring_header(buf: &[u8]) -> Result<(usize, usize), FormaError> {
    if buf.len() < RING_HEADER_BYTES {
        return Err(ring_err("worker ring header truncated"));
    }
    if read_u32_le(buf, HDR_MAGIC * 4)? != RING_MAGIC {
        return Err(ring_err("worker ring bad magic"));
    }
    if read_u32_le(buf, HDR_VERSION * 4)? != RING_VERSION {
        return Err(ring_err("worker ring unsupported version"));
    }
    let capacity = read_u32_le(buf, HDR_CAPACITY * 4)? as usize;
    let stride = read_u32_le(buf, HDR_SLOT_STRIDE * 4)? as usize;
    let needed = ring_buffer_byte_len(capacity, stride)
        .ok_or_else(|| ring_err("worker ring corrupt geometry"))?;
    if buf.len() < needed {
        return Err(ring_err("worker ring buffer shorter than header geometry"));
    }
    Ok((capacity, stride))
}

/// Encode a 48-byte frame header and `payload` into `slot_buf`.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `slot_buf` is too small or `payload` exceeds slot capacity.
pub fn encode_job_frame(
    slot_buf: &mut [u8],
    header: RingFrameHeader,
    payload: &[u8],
) -> Result<usize, FormaError> {
    if slot_buf.len() < SLOT_HEADER_BYTES {
        return Err(ring_err("worker slot buffer truncated"));
    }
    let max_payload = slot_buf.len() - SLOT_HEADER_BYTES;
    if payload.len() > max_payload {
        return Err(ring_err("worker payload exceeds ring slot"));
    }
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| ring_err("worker payload length overflows u32"))?;
    write_u64_le(slot_buf, 0, header.id)?;
    write_u64_le(slot_buf, 8, header.epoch)?;
    write_u64_le(slot_buf, 16, header.generation)?;
    write_u32_le(slot_buf, 24, header.op_or_kind)?;
    write_u32_le(slot_buf, 28, payload_len)?;
    write_u32_le(slot_buf, 32, header.flags)?;
    write_u32_le(slot_buf, 36, header.trap_code)?;
    write_u64_le(slot_buf, 40, 0)?;
    if !payload.is_empty() {
        slot_buf[SLOT_HEADER_BYTES..SLOT_HEADER_BYTES + payload.len()].copy_from_slice(payload);
    }
    Ok(SLOT_HEADER_BYTES + payload.len())
}

/// Decode a frame header and return zero-copy `(header, payload_offset, payload_len)` inside `slot_buf`.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `slot_buf` is truncated or `payload_len` exceeds bounds.
pub fn decode_job_frame_view(
    slot_buf: &[u8],
) -> Result<(RingFrameHeader, usize, usize), FormaError> {
    if slot_buf.len() < SLOT_HEADER_BYTES {
        return Err(ring_err("worker slot buffer truncated"));
    }
    let header = RingFrameHeader {
        id: read_u64_le(slot_buf, 0)?,
        epoch: read_u64_le(slot_buf, 8)?,
        generation: read_u64_le(slot_buf, 16)?,
        op_or_kind: read_u32_le(slot_buf, 24)?,
        payload_len: read_u32_le(slot_buf, 28)?,
        flags: read_u32_le(slot_buf, 32)?,
        trap_code: read_u32_le(slot_buf, 36)?,
    };
    let len = header.payload_len as usize;
    let end = SLOT_HEADER_BYTES
        .checked_add(len)
        .ok_or_else(|| ring_err("worker payload length overflow"))?;
    if end > slot_buf.len() {
        return Err(ring_err("worker payload extends past slot boundary"));
    }
    Ok((header, SLOT_HEADER_BYTES, len))
}

/// Decode a frame header and copy its payload into an owned [`RingJobFrame`].
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if `slot_buf` is truncated or corrupt.
pub fn decode_job_frame(slot_buf: &[u8]) -> Result<RingJobFrame, FormaError> {
    let (header, off, len) = decode_job_frame_view(slot_buf)?;
    let payload = slot_buf[off..off + len].to_vec();
    Ok(RingJobFrame { header, payload })
}

#[inline]
fn req_slot_offset(ring_slot: usize, stride: usize) -> usize {
    RING_HEADER_BYTES + ring_slot * stride
}

#[inline]
fn resp_slot_offset(capacity: usize, ring_slot: usize, stride: usize) -> usize {
    RING_HEADER_BYTES + (capacity + ring_slot) * stride
}

/// Push one request frame into the request ring, clearing its per-slot cancel flag before publish.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if the header is invalid, payload overflows, or ring is full.
pub fn ring_push_request(
    ring: &mut [u8],
    header: RingFrameHeader,
    payload: &[u8],
) -> Result<usize, FormaError> {
    let (cap, stride) = validate_ring_header(ring)?;
    let head = read_u32_le(ring, HDR_REQ_HEAD * 4)?;
    let tail = read_u32_le(ring, HDR_REQ_TAIL * 4)?;
    if head.wrapping_sub(tail) as usize >= cap {
        return Err(ring_err("worker ring buffer full"));
    }
    let slot_idx = (head as usize) & (cap - 1);
    write_u32_le(ring, (HDR_CANCEL_BASE + slot_idx) * 4, 0)?;
    let off = req_slot_offset(slot_idx, stride);
    encode_job_frame(&mut ring[off..off + stride], header, payload)?;
    write_u32_le(ring, HDR_REQ_HEAD * 4, head.wrapping_add(1))?;
    Ok(slot_idx)
}

/// Pop one request frame from the request ring, returning `Some((slot_idx, frame))` when non-empty.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if the ring header or slot frame is corrupt.
pub fn ring_pop_request(ring: &mut [u8]) -> Result<Option<(usize, RingJobFrame)>, FormaError> {
    let (cap, stride) = validate_ring_header(ring)?;
    let head = read_u32_le(ring, HDR_REQ_HEAD * 4)?;
    let tail = read_u32_le(ring, HDR_REQ_TAIL * 4)?;
    if head == tail {
        return Ok(None);
    }
    let slot_idx = (tail as usize) & (cap - 1);
    let off = req_slot_offset(slot_idx, stride);
    let frame = decode_job_frame(&ring[off..off + stride])?;
    write_u32_le(ring, HDR_REQ_TAIL * 4, tail.wrapping_add(1))?;
    Ok(Some((slot_idx, frame)))
}

/// Push one response frame into the response ring.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if the header is invalid, payload overflows, or ring is full.
pub fn ring_push_response(
    ring: &mut [u8],
    header: RingFrameHeader,
    payload: &[u8],
) -> Result<usize, FormaError> {
    let (cap, stride) = validate_ring_header(ring)?;
    let head = read_u32_le(ring, HDR_RESP_HEAD * 4)?;
    let tail = read_u32_le(ring, HDR_RESP_TAIL * 4)?;
    if head.wrapping_sub(tail) as usize >= cap {
        return Err(ring_err("worker response ring buffer full"));
    }
    let slot_idx = (head as usize) & (cap - 1);
    let off = resp_slot_offset(cap, slot_idx, stride);
    encode_job_frame(&mut ring[off..off + stride], header, payload)?;
    write_u32_le(ring, HDR_RESP_HEAD * 4, head.wrapping_add(1))?;
    Ok(slot_idx)
}

/// Pop one response frame from the response ring.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if the ring header or slot frame is corrupt.
pub fn ring_pop_response(ring: &mut [u8]) -> Result<Option<RingJobFrame>, FormaError> {
    let (cap, stride) = validate_ring_header(ring)?;
    let head = read_u32_le(ring, HDR_RESP_HEAD * 4)?;
    let tail = read_u32_le(ring, HDR_RESP_TAIL * 4)?;
    if head == tail {
        return Ok(None);
    }
    let slot_idx = (tail as usize) & (cap - 1);
    let off = resp_slot_offset(cap, slot_idx, stride);
    let frame = decode_job_frame(&ring[off..off + stride])?;
    write_u32_le(ring, HDR_RESP_TAIL * 4, tail.wrapping_add(1))?;
    Ok(Some(frame))
}

/// Set the cooperative cancel word for `ring_slot`.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if the ring header is invalid or `ring_slot >= capacity`.
pub fn ring_set_cancel_flag(ring: &mut [u8], ring_slot: usize) -> Result<(), FormaError> {
    let (cap, _) = validate_ring_header(ring)?;
    if ring_slot >= cap {
        return Err(ring_err("worker ring_slot out of bounds"));
    }
    write_u32_le(ring, (HDR_CANCEL_BASE + ring_slot) * 4, 1)
}

/// Query the cooperative cancel word for `ring_slot`.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if the ring header is invalid or `ring_slot >= capacity`.
pub fn ring_is_cancelled(ring: &[u8], ring_slot: usize) -> Result<bool, FormaError> {
    let (cap, _) = validate_ring_header(ring)?;
    if ring_slot >= cap {
        return Err(ring_err("worker ring_slot out of bounds"));
    }
    Ok(read_u32_le(ring, (HDR_CANCEL_BASE + ring_slot) * 4)? != 0)
}

/// Clear the cooperative cancel word for `ring_slot`.
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if the ring header is invalid or `ring_slot >= capacity`.
pub fn ring_clear_cancel_flag(ring: &mut [u8], ring_slot: usize) -> Result<(), FormaError> {
    let (cap, _) = validate_ring_header(ring)?;
    if ring_slot >= cap {
        return Err(ring_err("worker ring_slot out of bounds"));
    }
    write_u32_le(ring, (HDR_CANCEL_BASE + ring_slot) * 4, 0)
}

/// Record `trap_code` inside the ring header diagnostic word (`HDR_TRAP_CODE`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if the ring header is invalid.
pub fn ring_set_trap_code(ring: &mut [u8], trap_code: u32) -> Result<(), FormaError> {
    let _ = validate_ring_header(ring)?;
    write_u32_le(ring, HDR_TRAP_CODE * 4, trap_code)
}

/// Read the latest `trap_code` from the ring header diagnostic word (`HDR_TRAP_CODE`).
///
/// # Errors
/// Returns [`FormaError::InvalidOperation`] if the ring header is invalid.
pub fn ring_trap_code(ring: &[u8]) -> Result<u32, FormaError> {
    let _ = validate_ring_header(ring)?;
    read_u32_le(ring, HDR_TRAP_CODE * 4)
}

/// In-place Rust worker operation dispatcher shared by WASM exports and host tests.
///
/// # Errors
/// Returns [`DISPATCH_ERR_BAD_LEN`] for out-of-bounds or unaligned `OP_SUM_U32` inputs and
/// [`DISPATCH_ERR_UNKNOWN_OP`] for unknown opcodes. [`OP_PANIC_TEST`] intentionally panics to
/// verify real WASM trap isolation inside a Dedicated Worker.
pub fn dispatch_worker_op_in_place(
    op: u32,
    buf: &mut Vec<u8>,
    payload_len: usize,
) -> Result<usize, i32> {
    match op {
        OP_ECHO => {
            if payload_len > buf.len() {
                return Err(DISPATCH_ERR_BAD_LEN);
            }
            Ok(payload_len)
        }
        OP_SUM_U32 => {
            if payload_len > buf.len() || !payload_len.is_multiple_of(4) {
                return Err(DISPATCH_ERR_BAD_LEN);
            }
            let mut sum = 0u32;
            let mut i = 0usize;
            while i + 4 <= payload_len {
                let mut w = [0u8; 4];
                w.copy_from_slice(&buf[i..i + 4]);
                sum = sum.wrapping_add(u32::from_le_bytes(w));
                i += 4;
            }
            if buf.len() < 4 {
                buf.resize(4, 0);
            }
            buf[0..4].copy_from_slice(&sum.to_le_bytes());
            Ok(4)
        }
        OP_PANIC_TEST => {
            panic!("worker panic_test");
        }
        OP_HANG_TEST => Ok(0),
        _ => Err(DISPATCH_ERR_UNKNOWN_OP),
    }
}

/// Decision produced by [`WorkerCancelTracker`] for cooperative-first cancellation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelDecision {
    /// Emit cooperative cancel flag/message and start the grace countdown.
    SignalCooperative,
    /// Grace window has not elapsed yet.
    WaitingGrace,
    /// Worker acknowledged cancellation cooperatively before deadline.
    AckedCooperative,
    /// A newer job generation superseded the pending cancel.
    SkipSuperseded,
    /// Grace window elapsed without ack; escalate to hard `worker.terminate()`.
    TerminateFallback,
}

/// Pending cooperative cancellation metadata tracked per worker slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingCancel {
    /// Cancelled job identifier.
    pub id: JobId,
    /// Worker generation executing the cancelled job.
    pub generation: u64,
    /// SAB ring slot index whose cancel word was raised.
    pub ring_slot: usize,
    /// Monotonic nanosecond deadline for cooperative ack before hard terminate.
    pub grace_deadline_ns: u64,
}

/// Per-slot state machine enforcing cooperative cancel with bounded `terminate()` fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerCancelTracker {
    pending: Option<PendingCancel>,
}

impl WorkerCancelTracker {
    /// Begin tracking a cooperative cancellation for `(id, generation, ring_slot)`.
    pub fn request(
        &mut self,
        id: JobId,
        generation: u64,
        ring_slot: usize,
        now_ns: u64,
    ) -> CancelDecision {
        self.pending = Some(PendingCancel {
            id,
            generation,
            ring_slot,
            grace_deadline_ns: now_ns.saturating_add(CANCEL_GRACE_NS),
        });
        CancelDecision::SignalCooperative
    }

    /// Whether a cooperative cancel acknowledgement is still pending on this slot.
    #[must_use]
    pub const fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Check whether a pending cancel was acknowledged, superseded, or exceeded its grace window.
    pub fn poll_deadline(
        &mut self,
        now_ns: u64,
        acked: Option<(JobId, u64)>,
        active_job: Option<(JobId, u64)>,
    ) -> CancelDecision {
        let Some(p) = self.pending else {
            return CancelDecision::WaitingGrace;
        };
        if let Some((aid, agen)) = acked
            && aid == p.id
            && agen == p.generation
        {
            self.pending = None;
            return CancelDecision::AckedCooperative;
        }
        if let Some((active_id, active_gen)) = active_job
            && (active_id != p.id || active_gen != p.generation)
        {
            self.pending = None;
            return CancelDecision::SkipSuperseded;
        }
        if now_ns >= p.grace_deadline_ns {
            self.pending = None;
            return CancelDecision::TerminateFallback;
        }
        CancelDecision::WaitingGrace
    }

    /// Clear pending cancel metadata only if it matches `(id, generation)`.
    pub fn clear_if_matches(&mut self, id: JobId, generation: u64) -> bool {
        if let Some(p) = self.pending
            && p.id == id
            && p.generation == generation
        {
            self.pending = None;
            return true;
        }
        false
    }

    /// Clear any pending cancel metadata (e.g., on slot termination).
    pub fn clear(&mut self) {
        self.pending = None;
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use forma_kernel::FormaError;
    use forma_runtime::{
        JobId, JobStatus, TaskPriority, WebComputeCapabilities, WorkerComputePool,
        WorkerTaskRequest, WorkerTaskResponse, WorkerTransport, check_shared_memory_ready,
    };
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::prelude::wasm_bindgen;
    use wasm_bindgen::{JsCast, JsValue};

    use super::{
        CancelDecision, DEFAULT_RING_BUFFER_BYTES, DISPATCH_ERR_BAD_LEN, HDR_ATOMICS_ROUNDTRIPS,
        HDR_CANCEL_BASE, HDR_CAPACITY, HDR_MAGIC, HDR_NOTIFY_SEQ, HDR_REQ_HEAD, HDR_RESP_HEAD,
        HDR_RESP_TAIL, HDR_SLOT_STRIDE, HDR_VERSION, MAX_WORKER_SCRATCH_BYTES, RESP_CANCELLED,
        RESP_COMPLETED, RESP_PROGRESS, RESP_WASM_TRAP, RING_HEADER_BYTES, RING_MAGIC,
        RING_SLOT_BYTES, RING_SLOT_COUNT, RING_VERSION, SLOT_HEADER_BYTES, TRAP_NONE,
        WebWorkerTelemetrySnapshot, WorkerCancelTracker, decode_job_frame,
        dispatch_worker_op_in_place, encode_job_frame, op_code_from_name,
    };

    /// Thin dedicated-worker loader (zero JS business ops, zero `eval`/`new Function`).
    /// Synchronously instantiates the main thread's compiled `WebAssembly.Module` without
    /// invoking `__wbindgen_start`, then serves requests over either the `SharedArrayBuffer`
    /// + `Atomics` SPSC ring buffer or `postMessage`.
    const DEFAULT_WORKER_JS: &str = r#"'use strict';
const HDR_REQ_HEAD=2,HDR_REQ_TAIL=3,HDR_RESP_HEAD=4,HDR_RESP_TAIL=5,HDR_TRAP_CODE=6,HDR_CAPACITY=7,HDR_SLOT_STRIDE=8,HDR_NOTIFY_SEQ=9,HDR_ATOMICS_ROUNDTRIPS=10,HDR_LAST_RESULT_LEN=11,HDR_LAST_ID_LO=12,HDR_LAST_ID_HI=13,HDR_LAST_GEN_LO=14,HDR_LAST_GEN_HI=15,HDR_CANCEL_BASE=16;
const HDR_BYTES=128,SLOT_HDR=48;
const OP_HANG=4,R_DONE=1,R_FAIL=2,R_CANCEL=3,R_TRAP=4,F_CANCEL=1;
const T_NONE=0,T_WASM=1,T_UNKNOWN=2,T_CANCEL=3,T_LARGE=4,T_INIT=5;
let wasmMod=null,wasmInst=null,ringSab=null,ctrl=null,sabRunning=false,sabStop=false;
const cancelledKeys=new Set();
const OP_NAMES={1:'echo',2:'sum_u32',3:'panic_test',4:'hang_test'};
function opName(c){return OP_NAMES[c]||'unknown';}
function opCode(s){return s==='echo'?1:s==='sum_u32'?2:s==='panic_test'?3:s==='hang_test'?4:0;}
function encUtf8(s){return new TextEncoder().encode(String(s||''));}
function readUtf8Checked(mem,ptr,len){
  if(!mem||!mem.buffer)return '';
  const p=ptr>>>0,l=len>>>0,buf=mem.buffer;
  if(p+l>buf.byteLength)return '';
  const copy=new Uint8Array(buf,p,l).slice();
  return new TextDecoder().decode(copy);
}
function instantiateWasm(){
  if(!wasmMod)return{ok:false,trapCode:T_INIT,error:'wasm-init-failed: missing module'};
  try{
    const imps=WebAssembly.Module.imports(wasmMod);
    const modMap={};
    for(let i=0;i<imps.length;i++){
      const imp=imps[i];
      if(imp.kind!=='function'){
        return{ok:false,trapCode:T_INIT,error:'unsupported non-function wasm import: '+imp.kind};
      }
      if(!modMap[imp.module])modMap[imp.module]={};
      if(imp.name.indexOf('wbindgen_throw')!==-1){
        modMap[imp.module][imp.name]=function(ptr,len){
          const ex=wasmInst&&wasmInst.exports;
          const m=readUtf8Checked(ex&&ex.memory,ptr,len)||'wasm throw';
          throw new Error(m);
        };
      }else if(imp.name.indexOf('wbindgen_rethrow')!==-1){
        modMap[imp.module][imp.name]=function(){
          throw new Error('wasm throw');
        };
      }else{
        modMap[imp.module][imp.name]=function(){return 0;};
      }
    }
    wasmInst=new WebAssembly.Instance(wasmMod,modMap);
    return{ok:true};
  }catch(e){
    wasmInst=null;
    return{ok:false,trapCode:T_INIT,error:'wasm-init-failed: '+String(e&&e.message||e)};
  }
}
function invokeWasm(op,bytes){
  if(!wasmInst){
    const ir=instantiateWasm();
    if(!ir.ok)return{kind:R_FAIL,msgKind:'failed',trapCode:T_INIT,payload:encUtf8(ir.error),error:ir.error};
  }
  try{
    const ex=wasmInst.exports;
    if(!ex||!ex.memory||typeof ex.forma_worker_buf_ptr!=='function'||typeof ex.forma_worker_dispatch!=='function'){
      wasmInst=null;
      const err='wasm-init-failed: missing forma_worker exports';
      return{kind:R_FAIL,msgKind:'failed',trapCode:T_INIT,payload:encUtf8(err),error:err};
    }
    const inLen=bytes?bytes.byteLength>>>0:0;
    if(inLen>0){
      const p=ex.forma_worker_buf_ptr(inLen)>>>0;
      if(p===0){
        const err='worker payload exceeds scratch cap';
        return{kind:R_FAIL,msgKind:'failed',trapCode:T_LARGE,payload:encUtf8(err),error:err};
      }
      new Uint8Array(ex.memory.buffer,p,inLen).set(bytes);
    }
    const outLen=ex.forma_worker_dispatch(op>>>0,inLen)|0;
    if(outLen<0){
      const tc=outLen===-1?T_UNKNOWN:T_LARGE;
      const err=outLen===-1?'unknown op':'invalid payload length';
      return{kind:R_FAIL,msgKind:'failed',trapCode:tc,payload:encUtf8(err),error:err};
    }
    if(outLen===0){
      return{kind:R_DONE,msgKind:'completed',trapCode:T_NONE,payload:new Uint8Array(0),error:''};
    }
    const opPtr=ex.forma_worker_buf_ptr(0)>>>0;
    if(opPtr===0||opPtr+outLen>ex.memory.buffer.byteLength){
      const err='worker output pointer out of bounds';
      return{kind:R_FAIL,msgKind:'failed',trapCode:T_LARGE,payload:encUtf8(err),error:err};
    }
    return{kind:R_DONE,msgKind:'completed',trapCode:T_NONE,payload:new Uint8Array(ex.memory.buffer,opPtr,outLen).slice(),error:''};
  }catch(e){
    wasmInst=null;
    const err='wasm-trap['+opName(op)+']: '+String(e&&e.message||e);
    return{kind:R_TRAP,msgKind:'wasm-trap',trapCode:T_WASM,payload:encUtf8(err),error:err};
  }
}
function writeRespFrame(cap,stride,idLo,idHi,epLo,epHi,genLo,genHi,kind,flags,trapCode,payload){
  const maxP=stride-SLOT_HDR;
  let pl=payload||new Uint8Array(0);
  if(pl.byteLength>maxP)pl=pl.slice(0,maxP);
  let rHead=Atomics.load(ctrl,HDR_RESP_HEAD)>>>0;
  let rTail=Atomics.load(ctrl,HDR_RESP_TAIL)>>>0;
  let tries=0;
  while(((rHead-rTail)>>>0)>=cap&&tries<20){
    const seq=Atomics.load(ctrl,HDR_NOTIFY_SEQ);
    Atomics.wait(ctrl,HDR_NOTIFY_SEQ,seq,5);
    rHead=Atomics.load(ctrl,HDR_RESP_HEAD)>>>0;
    rTail=Atomics.load(ctrl,HDR_RESP_TAIL)>>>0;
    tries++;
  }
  if(((rHead-rTail)>>>0)>=cap){
    self.postMessage({id:idLo+idHi*4294967296,epoch:epLo+epHi*4294967296,generation:genLo+genHi*4294967296,kind:'failed',error:'response ring full'});
    return;
  }
  const slot=rHead&(cap-1);
  const off=HDR_BYTES+(cap+slot)*stride;
  const dv=new DataView(ringSab,off,SLOT_HDR);
  dv.setUint32(0,idLo>>>0,true);dv.setUint32(4,idHi>>>0,true);
  dv.setUint32(8,epLo>>>0,true);dv.setUint32(12,epHi>>>0,true);
  dv.setUint32(16,genLo>>>0,true);dv.setUint32(20,genHi>>>0,true);
  dv.setUint32(24,kind>>>0,true);dv.setUint32(28,pl.byteLength>>>0,true);
  dv.setUint32(32,flags>>>0,true);dv.setUint32(36,trapCode>>>0,true);
  dv.setUint32(40,0,true);dv.setUint32(44,0,true);
  if(pl.byteLength>0){new Uint8Array(ringSab,off+SLOT_HDR,pl.byteLength).set(pl);}
  Atomics.store(ctrl,HDR_TRAP_CODE,trapCode|0);
  Atomics.store(ctrl,HDR_LAST_RESULT_LEN,pl.byteLength|0);
  Atomics.store(ctrl,HDR_LAST_ID_LO,idLo|0);Atomics.store(ctrl,HDR_LAST_ID_HI,idHi|0);
  Atomics.store(ctrl,HDR_LAST_GEN_LO,genLo|0);Atomics.store(ctrl,HDR_LAST_GEN_HI,genHi|0);
  if(kind===R_DONE)Atomics.add(ctrl,HDR_ATOMICS_ROUNDTRIPS,1);
  Atomics.store(ctrl,HDR_RESP_HEAD,(rHead+1)|0);
  self.postMessage({kind:'ring-wake'});
}
function sabLoop(){
  sabRunning=true;
  sabStop=false;
  function sabTick(){
    if(sabStop||!ctrl||!ringSab){
      sabRunning=false;
      return;
    }
    const cap=Atomics.load(ctrl,HDR_CAPACITY)>>>0;
    const stride=Atomics.load(ctrl,HDR_SLOT_STRIDE)>>>0;
    if(cap===0||(cap&(cap-1))!==0||stride<=SLOT_HDR){
      sabRunning=false;
      self.postMessage({kind:'failed',error:'invalid ring buffer geometry'});
      return;
    }
    const seenSeq=Atomics.load(ctrl,HDR_NOTIFY_SEQ);
    let reqHead=Atomics.load(ctrl,HDR_REQ_HEAD)>>>0;
    let reqTail=Atomics.load(ctrl,HDR_REQ_TAIL)>>>0;
    if(reqHead===reqTail){
      Atomics.wait(ctrl,HDR_NOTIFY_SEQ,seenSeq,50);
      reqHead=Atomics.load(ctrl,HDR_REQ_HEAD)>>>0;
      reqTail=Atomics.load(ctrl,HDR_REQ_TAIL)>>>0;
    }
    while(!sabStop&&reqHead!==reqTail){
      const rs=reqTail&(cap-1);
      const off=HDR_BYTES+rs*stride;
      const dv=new DataView(ringSab,off,SLOT_HDR);
      const idLo=dv.getUint32(0,true),idHi=dv.getUint32(4,true);
      const epLo=dv.getUint32(8,true),epHi=dv.getUint32(12,true);
      const genLo=dv.getUint32(16,true),genHi=dv.getUint32(20,true);
      const op=dv.getUint32(24,true),plen=dv.getUint32(28,true);
      try{
        if(plen>stride-SLOT_HDR){
          writeRespFrame(cap,stride,idLo,idHi,epLo,epHi,genLo,genHi,R_FAIL,0,T_LARGE,encUtf8('payload exceeds slot'));
        }else if(op===OP_HANG){
          const r=invokeWasm(OP_HANG,new Uint8Array(0));
          if(r.kind!==R_DONE){
            writeRespFrame(cap,stride,idLo,idHi,epLo,epHi,genLo,genHi,r.kind,0,r.trapCode,r.payload);
          }else{
            while(!sabStop&&Atomics.load(ctrl,HDR_CANCEL_BASE+rs)===0){
              Atomics.wait(ctrl,HDR_CANCEL_BASE+rs,0,50);
            }
            writeRespFrame(cap,stride,idLo,idHi,epLo,epHi,genLo,genHi,R_CANCEL,F_CANCEL,T_CANCEL,new Uint8Array(0));
          }
        }else{
          const pl=plen>0?new Uint8Array(ringSab,off+SLOT_HDR,plen).slice():new Uint8Array(0);
          const r=invokeWasm(op,pl);
          writeRespFrame(cap,stride,idLo,idHi,epLo,epHi,genLo,genHi,r.kind,0,r.trapCode,r.payload);
        }
      }catch(e){
        writeRespFrame(cap,stride,idLo,idHi,epLo,epHi,genLo,genHi,R_TRAP,0,T_WASM,encUtf8('wasm-trap['+opName(op)+']: '+String(e&&e.message||e)));
      }finally{
        reqTail=(reqTail+1)>>>0;
        Atomics.store(ctrl,HDR_REQ_TAIL,reqTail|0);
      }
      reqHead=Atomics.load(ctrl,HDR_REQ_HEAD)>>>0;
    }
    if(!sabStop){
      setTimeout(sabTick,0);
    }else{
      sabRunning=false;
    }
  }
  sabTick();
}
function runHangPost(id,epoch,generation){
  const key=id+':'+generation;
  const r=invokeWasm(OP_HANG,new Uint8Array(0));
  if(r.kind!==R_DONE){
    cancelledKeys.delete(key);
    self.postMessage({id,epoch,generation,kind:r.msgKind,error:r.error});
    return;
  }
  function step(){
    if(cancelledKeys.has(key)){
      cancelledKeys.delete(key);
      self.postMessage({id,epoch,generation,kind:'cancelled'});
      return;
    }
    setTimeout(step,10);
  }
  step();
}
self.onmessage=function(e){
  const m=e&&e.data;
  if(!m||typeof m!=='object')return;
  if(m.type==='init'){
    wasmMod=m.module||null;
    ringSab=m.ringSab||null;
    ctrl=ringSab?new Int32Array(ringSab,0,32):null;
    if(ctrl&&!sabRunning)sabLoop();
    return;
  }
  if(m.type==='shutdown'){
    sabStop=true;
    return;
  }
  if(m.type==='cancel'){
    const cid=typeof m.id==='number'?Math.trunc(m.id):0;
    const cgen=typeof m.generation==='number'?Math.trunc(m.generation):0;
    cancelledKeys.add(cid+':'+cgen);
    return;
  }
  if(m.type==='run'||typeof m.op==='string'){
    const id=typeof m.id==='number'?Math.trunc(m.id):0;
    const epoch=typeof m.epoch==='number'?Math.trunc(m.epoch):0;
    const generation=typeof m.generation==='number'?Math.trunc(m.generation):0;
    const op=typeof m.op==='number'?m.op:opCode(m.op);
    if(op===OP_HANG){runHangPost(id,epoch,generation);return;}
    const bytes=m.payload instanceof Uint8Array?m.payload:new Uint8Array(m.payload||[]);
    const r=invokeWasm(op,bytes);
    cancelledKeys.delete(id+':'+generation);
    if(r.kind===R_DONE){
      self.postMessage({id,epoch,generation,kind:'completed',payload:r.payload});
    }else{
      self.postMessage({id,epoch,generation,kind:r.msgKind,error:r.error});
    }
  }
};"#;

    thread_local! {
        static WORKER_SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    }

    /// Ensures the Worker-local scratch buffer holds at least `min_len` bytes (capped at
    /// [`MAX_WORKER_SCRATCH_BYTES`]) and returns its linear-memory byte offset, or `0` on cap overflow.
    #[wasm_bindgen]
    pub fn forma_worker_buf_ptr(min_len: u32) -> u32 {
        let n = min_len as usize;
        if n > MAX_WORKER_SCRATCH_BYTES {
            return 0;
        }
        WORKER_SCRATCH.with(|cell| {
            let mut buf = cell.borrow_mut();
            if buf.len() < n {
                buf.resize(n, 0);
            }
            buf.as_ptr() as usize as u32
        })
    }

    /// Executes `op` in-place on `WORKER_SCRATCH[..payload_len]`, returning output byte length or
    /// negative [`DISPATCH_ERR_BAD_LEN`] / `DISPATCH_ERR_UNKNOWN_OP`.
    #[wasm_bindgen]
    pub fn forma_worker_dispatch(op: u32, payload_len: u32) -> i32 {
        WORKER_SCRATCH.with(|cell| {
            let mut buf = cell.borrow_mut();
            match dispatch_worker_op_in_place(op, &mut buf, payload_len as usize) {
                Ok(out_len) => i32::try_from(out_len).unwrap_or(DISPATCH_ERR_BAD_LEN),
                Err(code) => code,
            }
        })
    }

    struct LiveClosureGuard;
    impl LiveClosureGuard {
        fn new() -> Self {
            crate::web::track_closure_created();
            Self
        }
    }
    impl Drop for LiveClosureGuard {
        fn drop(&mut self) {
            crate::web::track_closure_dropped();
        }
    }

    /// Cloneable live telemetry reader for [`BrowserWorkerTransport`] (zero lifetime borrows).
    #[derive(Clone)]
    pub struct WebWorkerTelemetryHandle(Rc<Cell<WebWorkerTelemetrySnapshot>>);

    impl WebWorkerTelemetryHandle {
        /// Return a copy of the latest worker transport telemetry snapshot.
        #[must_use]
        pub fn snapshot(&self) -> WebWorkerTelemetrySnapshot {
            self.0.get()
        }
    }

    #[inline]
    fn jget(t: &JsValue, k: &str) -> Result<JsValue, JsValue> {
        js_sys::Reflect::get(t, &JsValue::from_str(k))
    }
    #[inline]
    fn jset(t: &JsValue, k: &str, v: &JsValue) -> Result<(), JsValue> {
        let _ = js_sys::Reflect::set(t, &JsValue::from_str(k), v)?;
        Ok(())
    }
    #[inline]
    fn jfn(t: &JsValue, k: &str) -> Result<js_sys::Function, JsValue> {
        jget(t, k)?
            .dyn_into::<js_sys::Function>()
            .map_err(|_| JsValue::from_str(k))
    }
    fn werr(reason: &str) -> FormaError {
        FormaError::CapabilityDenied {
            extension: String::from("compute-pool"),
            reason: reason.to_owned(),
        }
    }
    fn jserr(e: JsValue) -> FormaError {
        let s = e
            .as_string()
            .or_else(|| jget(&e, "message").ok().and_then(|m| m.as_string()))
            .unwrap_or_else(|| String::from("worker error"));
        werr(&s)
    }

    fn current_monotonic_ns() -> u64 {
        let ms = web_sys::window()
            .and_then(|w| w.performance())
            .map(|p| p.now())
            .unwrap_or(0.0);
        if ms.is_finite() && ms >= 0.0 {
            let ns = ms * 1_000_000.0;
            if ns >= u64::MAX as f64 {
                u64::MAX
            } else {
                ns as u64
            }
        } else {
            0
        }
    }

    fn sync_clock() {
        forma_runtime::set_monotonic_clock_ns(current_monotonic_ns());
    }

    /// Probe `globalThis.Worker`, `SharedArrayBuffer`, and `crossOriginIsolated` without throwing.
    #[must_use]
    pub fn probe_web_compute_capabilities() -> WebComputeCapabilities {
        let g = js_sys::global();
        WebComputeCapabilities {
            worker_supported: jget(&g, "Worker").is_ok_and(|v| v.is_function()),
            shared_array_buffer: jget(&g, "SharedArrayBuffer").is_ok_and(|v| v.is_function()),
            cross_origin_isolated: jget(&g, "crossOriginIsolated")
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        }
    }

    type WorkerListener = (JsValue, &'static str, Closure<dyn FnMut(JsValue)>);

    #[derive(Clone, Copy)]
    struct ActiveMeta {
        id: JobId,
        epoch: u64,
        generation: u64,
        ring_slot: Option<usize>,
    }

    struct WorkerSlot {
        worker: Option<JsValue>,
        ring_sab: Option<js_sys::SharedArrayBuffer>,
        ring_ctrl: Option<js_sys::Int32Array>,
        synced_roundtrips: u32,
        active: Rc<RefCell<Option<ActiveMeta>>>,
        cancel_tracker: WorkerCancelTracker,
        listeners: Vec<WorkerListener>,
    }

    impl WorkerSlot {
        fn read_roundtrip_delta(&mut self) -> u64 {
            let Some(ctrl) = self.ring_ctrl.as_ref() else {
                return 0;
            };
            let cur = js_sys::Atomics::load(ctrl, HDR_ATOMICS_ROUNDTRIPS as u32)
                .ok()
                .unwrap_or(0) as u32;
            let delta = cur.wrapping_sub(self.synced_roundtrips);
            self.synced_roundtrips = cur;
            u64::from(delta)
        }

        fn terminate(&mut self) -> u64 {
            let delta = self.read_roundtrip_delta();
            for (target, event, closure) in self.listeners.drain(..) {
                if let Ok(f) = jfn(&target, "removeEventListener") {
                    let _ = f.call2(
                        &target,
                        &JsValue::from_str(event),
                        closure.as_ref().unchecked_ref(),
                    );
                }
            }
            if let Some(w) = self.worker.take()
                && let Ok(f) = jfn(&w, "terminate")
            {
                let _ = f.call0(&w);
            }
            self.ring_ctrl = None;
            self.ring_sab = None;
            self.synced_roundtrips = 0;
            self.cancel_tracker.clear();
            if let Ok(mut meta) = self.active.try_borrow_mut() {
                *meta = None;
            }
            delta
        }
    }

    /// Dedicated Web Worker transport implementing [`WorkerTransport`].
    pub struct BrowserWorkerTransport {
        caps: WebComputeCapabilities,
        use_sab_ring: bool,
        script_url: String,
        owns_blob_url: bool,
        slots: Vec<WorkerSlot>,
        inbox: Rc<RefCell<Vec<(usize, WorkerTaskResponse)>>>,
        last_cancel_mode: &'static str,
        atomics_roundtrips: u64,
        cooperative_cancels: u64,
        terminate_fallbacks: u64,
        telemetry: Rc<Cell<WebWorkerTelemetrySnapshot>>,
    }

    impl Drop for BrowserWorkerTransport {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    impl BrowserWorkerTransport {
        fn with_url(
            caps: WebComputeCapabilities,
            script_url: String,
            owns_blob_url: bool,
            count: usize,
        ) -> Self {
            let use_sab_ring = check_shared_memory_ready(caps).is_ok();
            let slots = (0..count.min(16))
                .map(|_| WorkerSlot {
                    worker: None,
                    ring_sab: None,
                    ring_ctrl: None,
                    synced_roundtrips: 0,
                    active: Rc::new(RefCell::new(None)),
                    cancel_tracker: WorkerCancelTracker::default(),
                    listeners: Vec::new(),
                })
                .collect();
            let telemetry = Rc::new(Cell::new(WebWorkerTelemetrySnapshot {
                transport_mode: if use_sab_ring {
                    "atomics-ring"
                } else {
                    "post-message"
                },
                ..WebWorkerTelemetrySnapshot::default()
            }));
            Self {
                caps,
                use_sab_ring,
                script_url,
                owns_blob_url,
                slots,
                inbox: Rc::new(RefCell::new(Vec::new())),
                last_cancel_mode: "none",
                atomics_roundtrips: 0,
                cooperative_cancels: 0,
                terminate_fallbacks: 0,
                telemetry,
            }
        }

        fn push_telemetry(&self) {
            let pending_cancels = self
                .slots
                .iter()
                .filter(|s| s.cancel_tracker.is_pending())
                .count() as u32;
            self.telemetry.set(WebWorkerTelemetrySnapshot {
                transport_mode: if self.use_sab_ring {
                    "atomics-ring"
                } else {
                    "post-message"
                },
                cancel_mode: self.last_cancel_mode,
                atomics_roundtrips: self.atomics_roundtrips,
                cooperative_cancels: self.cooperative_cancels,
                terminate_fallbacks: self.terminate_fallbacks,
                pending_cancels,
            });
        }

        /// Return a cloneable handle reading live transport telemetry without borrowing the pool.
        #[must_use]
        pub fn telemetry_handle(&self) -> WebWorkerTelemetryHandle {
            self.push_telemetry();
            WebWorkerTelemetryHandle(Rc::clone(&self.telemetry))
        }

        /// Most recent cancel mode (`"cooperative"`, `"terminate-fallback"`, or `"none"`).
        #[must_use]
        pub const fn last_cancel_mode(&self) -> &'static str {
            self.last_cancel_mode
        }

        /// Cumulative requests completed through the `SharedArrayBuffer`/`Atomics` ring.
        #[must_use]
        pub const fn atomics_roundtrips(&self) -> u64 {
            self.atomics_roundtrips
        }

        /// Cumulative cooperative cancel acknowledgements received.
        #[must_use]
        pub const fn cooperative_cancels(&self) -> u64 {
            self.cooperative_cancels
        }

        /// Cumulative hard `worker.terminate()` fallbacks after grace timeout.
        #[must_use]
        pub const fn terminate_fallbacks(&self) -> u64 {
            self.terminate_fallbacks
        }

        /// Construct a transport backed by the static Blob-URL [`DEFAULT_WORKER_JS`] loader.
        ///
        /// # Errors
        /// Returns [`FormaError::CapabilityDenied`] if `Worker` is unavailable, `worker_count == 0`,
        /// or Blob URL creation / CSP blocks worker execution.
        pub fn new_default(worker_count: usize) -> Result<Self, FormaError> {
            let caps = probe_web_compute_capabilities();
            if !caps.worker_supported {
                return Err(werr("worker-api-unavailable"));
            }
            if worker_count == 0 {
                return Err(werr("worker-spawn-unavailable"));
            }
            let url = (|| -> Result<String, JsValue> {
                let bag = web_sys::BlobPropertyBag::new();
                bag.set_type("text/javascript");
                let blob = web_sys::Blob::new_with_str_sequence_and_options(
                    &js_sys::Array::of1(&JsValue::from_str(DEFAULT_WORKER_JS)),
                    &bag,
                )?;
                let url_obj = jget(&js_sys::global(), "URL")?;
                jfn(&url_obj, "createObjectURL")?
                    .call1(&url_obj, &blob)?
                    .as_string()
                    .ok_or_else(|| JsValue::from_str("blob url"))
            })()
            .map_err(jserr)?;
            Ok(Self::with_url(caps, url, true, worker_count))
        }

        /// Construct a transport pointing at a same-origin worker script (for strict CSP deployments).
        ///
        /// # Errors
        /// Returns [`FormaError::CapabilityDenied`] if `Worker` is unavailable, `worker_count == 0`,
        /// or `script_url` is not same-origin `http:`/`https:`.
        pub fn new_with_script_url(
            script_url: &str,
            worker_count: usize,
        ) -> Result<Self, FormaError> {
            let caps = probe_web_compute_capabilities();
            if !caps.worker_supported {
                return Err(werr("worker-api-unavailable"));
            }
            if worker_count == 0 {
                return Err(werr("worker-spawn-unavailable"));
            }
            let resolved = (|| -> Result<String, JsValue> {
                let win = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
                let href = win.location().href()?;
                let origin = win.location().origin()?;
                let ctor = jfn(&js_sys::global(), "URL")?;
                let parsed = js_sys::Reflect::construct(
                    &ctor,
                    &js_sys::Array::of2(&JsValue::from_str(script_url), &JsValue::from_str(&href)),
                )?;
                let proto = jget(&parsed, "protocol")?.as_string().unwrap_or_default();
                let po = jget(&parsed, "origin")?.as_string().unwrap_or_default();
                if (proto != "http:" && proto != "https:") || po != origin {
                    return Err(JsValue::from_str("cross-origin worker URL rejected"));
                }
                jget(&parsed, "href")?
                    .as_string()
                    .ok_or_else(|| JsValue::from_str("url"))
            })()
            .map_err(jserr)?;
            Ok(Self::with_url(caps, resolved, false, worker_count))
        }

        fn ensure_worker(&mut self, worker_idx: usize) -> Result<(), JsValue> {
            let use_sab = self.use_sab_ring;
            let script_url = self.script_url.clone();
            let slot = self
                .slots
                .get_mut(worker_idx)
                .ok_or_else(|| JsValue::from_str("bad slot"))?;
            if slot.worker.is_some() {
                return Ok(());
            }
            let ctor = jfn(&js_sys::global(), "Worker")?;
            let worker = js_sys::Reflect::construct(
                &ctor,
                &js_sys::Array::of1(&JsValue::from_str(&script_url)),
            )?;
            let add_fn = jfn(&worker, "addEventListener")?;

            let inbox_msg = Rc::clone(&self.inbox);
            let msg_guard = LiveClosureGuard::new();
            let on_msg = Closure::wrap(Box::new(move |ev: JsValue| {
                let _keep = &msg_guard;
                let Ok(data) = jget(&ev, "data") else { return };
                let kind = jget(&data, "kind")
                    .ok()
                    .and_then(|v| v.as_string())
                    .unwrap_or_default();
                if kind == "ring-wake" {
                    return;
                }
                let id = jget(&data, "id")
                    .ok()
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0) as u64;
                let epoch = jget(&data, "epoch")
                    .ok()
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0) as u64;
                let generation = jget(&data, "generation")
                    .ok()
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0) as u64;
                let resp = match kind.as_str() {
                    "completed" => {
                        let payload = jget(&data, "payload")
                            .ok()
                            .map(|v| {
                                if v.is_instance_of::<js_sys::Uint8Array>() {
                                    js_sys::Uint8Array::new(&v).to_vec()
                                } else if js_sys::Array::is_array(&v) {
                                    let arr = js_sys::Array::from(&v);
                                    (0..arr.length())
                                        .map(|i| arr.get(i).as_f64().unwrap_or(0.0) as u8)
                                        .collect()
                                } else {
                                    Vec::new()
                                }
                            })
                            .unwrap_or_default();
                        WorkerTaskResponse::Completed {
                            id: JobId(id),
                            epoch,
                            generation,
                            payload,
                        }
                    }
                    "cancelled" => WorkerTaskResponse::Cancelled {
                        id: JobId(id),
                        epoch,
                        generation,
                    },
                    "wasm-trap" => WorkerTaskResponse::Failed {
                        id: JobId(id),
                        epoch,
                        generation,
                        error: FormaError::InvalidOperation {
                            reason: jget(&data, "error")
                                .ok()
                                .and_then(|v| v.as_string())
                                .unwrap_or_else(|| String::from("wasm-trap")),
                        },
                    },
                    "failed" => WorkerTaskResponse::Failed {
                        id: JobId(id),
                        epoch,
                        generation,
                        error: FormaError::InvalidOperation {
                            reason: jget(&data, "error")
                                .ok()
                                .and_then(|v| v.as_string())
                                .unwrap_or_else(|| String::from("worker failed")),
                        },
                    },
                    _ => return,
                };
                if let Ok(mut q) = inbox_msg.try_borrow_mut() {
                    q.push((worker_idx, resp));
                }
            }) as Box<dyn FnMut(JsValue)>);

            let push_fail = |inbox: Rc<RefCell<Vec<(usize, WorkerTaskResponse)>>>,
                             active: Rc<RefCell<Option<ActiveMeta>>>,
                             fallback: &'static str| {
                let guard = LiveClosureGuard::new();
                Closure::wrap(Box::new(move |ev: JsValue| {
                    let _keep = &guard;
                    if let Ok(f) = jfn(&ev, "preventDefault") {
                        let _ = f.call0(&ev);
                    }
                    let msg = jget(&ev, "message")
                        .ok()
                        .and_then(|v| v.as_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| String::from(fallback));
                    if let Ok(meta) = active.try_borrow()
                        && let Some(a) = meta.as_ref()
                        && let Ok(mut q) = inbox.try_borrow_mut()
                    {
                        q.push((
                            worker_idx,
                            WorkerTaskResponse::Failed {
                                id: a.id,
                                epoch: a.epoch,
                                generation: a.generation,
                                error: FormaError::InvalidOperation { reason: msg },
                            },
                        ));
                    }
                }) as Box<dyn FnMut(JsValue)>)
            };
            let on_err = push_fail(
                Rc::clone(&self.inbox),
                Rc::clone(&slot.active),
                "worker error",
            );
            let on_merr = push_fail(
                Rc::clone(&self.inbox),
                Rc::clone(&slot.active),
                "worker messageerror",
            );
            // Build init payload before registering listeners so any setup error leaves zero dangling closures or live workers.
            let init_msg = js_sys::Object::new();
            jset(&init_msg, "type", &JsValue::from_str("init"))?;
            jset(&init_msg, "module", &wasm_bindgen::module())?;
            let (ring_sab, ring_ctrl) = if use_sab {
                let sab = js_sys::SharedArrayBuffer::new(DEFAULT_RING_BUFFER_BYTES as u32);
                let ctrl = js_sys::Int32Array::new_with_byte_offset_and_length(
                    &sab,
                    0,
                    (RING_HEADER_BYTES / 4) as u32,
                );
                let _ = js_sys::Atomics::store(&ctrl, HDR_MAGIC as u32, RING_MAGIC as i32);
                let _ = js_sys::Atomics::store(&ctrl, HDR_VERSION as u32, RING_VERSION as i32);
                let _ = js_sys::Atomics::store(&ctrl, HDR_CAPACITY as u32, RING_SLOT_COUNT as i32);
                let _ =
                    js_sys::Atomics::store(&ctrl, HDR_SLOT_STRIDE as u32, RING_SLOT_BYTES as i32);
                jset(&init_msg, "ringSab", &sab)?;
                (Some(sab), Some(ctrl))
            } else {
                jset(&init_msg, "ringSab", &JsValue::NULL)?;
                (None, None)
            };
            let post_fn = jfn(&worker, "postMessage")?;

            let listener_pairs = [
                ("message", on_msg),
                ("error", on_err),
                ("messageerror", on_merr),
            ];
            for (ev, cb) in &listener_pairs {
                let _ = add_fn.call2(&worker, &JsValue::from_str(ev), cb.as_ref().unchecked_ref());
            }
            if let Err(e) = post_fn.call1(&worker, &init_msg) {
                if let Ok(rem_fn) = jfn(&worker, "removeEventListener") {
                    for (ev, cb) in &listener_pairs {
                        let _ = rem_fn.call2(
                            &worker,
                            &JsValue::from_str(ev),
                            cb.as_ref().unchecked_ref(),
                        );
                    }
                }
                if let Ok(term_fn) = jfn(&worker, "terminate") {
                    let _ = term_fn.call0(&worker);
                }
                return Err(e);
            }

            if use_sab {
                slot.ring_sab = ring_sab;
                slot.ring_ctrl = ring_ctrl;
                slot.synced_roundtrips = 0;
            }
            for (ev, cb) in listener_pairs {
                slot.listeners.push((worker.clone(), ev, cb));
            }
            slot.worker = Some(worker);
            Ok(())
        }

        fn settle_cancel_from_response(
            &mut self,
            idx: usize,
            resp: &WorkerTaskResponse,
            now_ns: u64,
        ) {
            let Some(slot) = self.slots.get_mut(idx) else {
                return;
            };
            if !slot.cancel_tracker.is_pending() {
                return;
            }
            let active_job = slot
                .active
                .try_borrow()
                .ok()
                .and_then(|m| m.map(|a| (a.id, a.generation)));
            if matches!(resp, WorkerTaskResponse::Cancelled { .. }) {
                if slot.cancel_tracker.poll_deadline(
                    now_ns,
                    Some((resp.id(), resp.generation())),
                    active_job,
                ) == CancelDecision::AckedCooperative
                {
                    self.cooperative_cancels = self.cooperative_cancels.saturating_add(1);
                }
            } else if matches!(
                resp,
                WorkerTaskResponse::Completed { .. } | WorkerTaskResponse::Failed { .. }
            ) && !slot
                .cancel_tracker
                .clear_if_matches(resp.id(), resp.generation())
            {
                let _ = slot.cancel_tracker.poll_deadline(now_ns, None, active_job);
            }
        }

        fn drain_and_ack_cancels(&mut self) {
            let mut sab_raw = Vec::new();
            self.drain_sab_responses(&mut sab_raw);
            if !sab_raw.is_empty()
                && let Ok(mut q) = self.inbox.try_borrow_mut()
            {
                q.extend(sab_raw);
            }
            let pending_snapshot: Vec<(usize, WorkerTaskResponse)> = self
                .inbox
                .try_borrow()
                .map(|q| q.clone())
                .unwrap_or_default();
            let now_ns = current_monotonic_ns();
            for (idx, resp) in &pending_snapshot {
                self.settle_cancel_from_response(*idx, resp, now_ns);
            }
        }

        fn drive_cancel_deadlines(&mut self) {
            let now_ns = current_monotonic_ns();
            let mut changed = false;
            for slot in &mut self.slots {
                if !slot.cancel_tracker.is_pending() {
                    continue;
                }
                let active_job = slot
                    .active
                    .try_borrow()
                    .ok()
                    .and_then(|m| m.map(|a| (a.id, a.generation)));
                if slot.cancel_tracker.poll_deadline(now_ns, None, active_job)
                    == CancelDecision::TerminateFallback
                {
                    self.atomics_roundtrips =
                        self.atomics_roundtrips.saturating_add(slot.terminate());
                    self.terminate_fallbacks = self.terminate_fallbacks.saturating_add(1);
                    self.last_cancel_mode = "terminate-fallback";
                    changed = true;
                }
            }
            if changed {
                self.push_telemetry();
            }
        }

        fn drain_sab_responses(&mut self, out: &mut Vec<(usize, WorkerTaskResponse)>) {
            for (idx, slot) in self.slots.iter_mut().enumerate() {
                let (Some(sab), Some(ctrl)) = (slot.ring_sab.as_ref(), slot.ring_ctrl.as_ref())
                else {
                    continue;
                };
                let mut r_head = js_sys::Atomics::load(ctrl, HDR_RESP_HEAD as u32)
                    .ok()
                    .unwrap_or(0) as u32;
                let mut r_tail = js_sys::Atomics::load(ctrl, HDR_RESP_TAIL as u32)
                    .ok()
                    .unwrap_or(0) as u32;
                while r_head != r_tail {
                    let rs = (r_tail as usize) & (RING_SLOT_COUNT - 1);
                    let off = (RING_HEADER_BYTES + (RING_SLOT_COUNT + rs) * RING_SLOT_BYTES) as u32;
                    let mut raw_slot = vec![0u8; RING_SLOT_BYTES];
                    js_sys::Uint8Array::new_with_byte_offset_and_length(
                        sab,
                        off,
                        RING_SLOT_BYTES as u32,
                    )
                    .copy_to(&mut raw_slot);
                    if let Ok(frame) = decode_job_frame(&raw_slot) {
                        let h = frame.header;
                        let resp = match h.op_or_kind {
                            RESP_COMPLETED => WorkerTaskResponse::Completed {
                                id: JobId(h.id),
                                epoch: h.epoch,
                                generation: h.generation,
                                payload: frame.payload,
                            },
                            RESP_CANCELLED => WorkerTaskResponse::Cancelled {
                                id: JobId(h.id),
                                epoch: h.epoch,
                                generation: h.generation,
                            },
                            RESP_WASM_TRAP => {
                                let msg = String::from_utf8(frame.payload)
                                    .ok()
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or_else(|| String::from("wasm-trap"));
                                WorkerTaskResponse::Failed {
                                    id: JobId(h.id),
                                    epoch: h.epoch,
                                    generation: h.generation,
                                    error: FormaError::InvalidOperation { reason: msg },
                                }
                            }
                            RESP_PROGRESS => WorkerTaskResponse::Progress {
                                id: JobId(h.id),
                                epoch: h.epoch,
                                generation: h.generation,
                                percent: frame.payload.first().copied().unwrap_or(0),
                                message: String::new(),
                            },
                            _ => {
                                let msg = String::from_utf8(frame.payload)
                                    .ok()
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or_else(|| String::from("worker failed"));
                                WorkerTaskResponse::Failed {
                                    id: JobId(h.id),
                                    epoch: h.epoch,
                                    generation: h.generation,
                                    error: FormaError::InvalidOperation { reason: msg },
                                }
                            }
                        };
                        out.push((idx, resp));
                    }
                    r_tail = r_tail.wrapping_add(1);
                    let _ = js_sys::Atomics::store(ctrl, HDR_RESP_TAIL as u32, r_tail as i32);
                    // Wake worker threads blocked in `writeRespFrame` waiting on a full response ring.
                    let _ = js_sys::Atomics::add(ctrl, HDR_NOTIFY_SEQ as u32, 1);
                    let _ = js_sys::Atomics::notify(ctrl, HDR_NOTIFY_SEQ as u32);
                    r_head = js_sys::Atomics::load(ctrl, HDR_RESP_HEAD as u32)
                        .ok()
                        .unwrap_or(0) as u32;
                }
                self.atomics_roundtrips = self
                    .atomics_roundtrips
                    .saturating_add(slot.read_roundtrip_delta());
            }
        }
    }

    impl WorkerTransport for BrowserWorkerTransport {
        fn capabilities(&self) -> WebComputeCapabilities {
            self.caps
        }
        fn worker_count(&self) -> usize {
            self.slots.len()
        }

        fn dispatch(
            &mut self,
            worker_idx: usize,
            req: WorkerTaskRequest,
        ) -> Result<(), FormaError> {
            self.drain_and_ack_cancels();
            self.drive_cancel_deadlines();
            self.ensure_worker(worker_idx).map_err(jserr)?;
            let use_sab = self.use_sab_ring;
            let slot = self
                .slots
                .get_mut(worker_idx)
                .ok_or_else(|| werr("bad slot"))?;
            if use_sab
                && let (Some(sab), Some(ctrl)) = (slot.ring_sab.as_ref(), slot.ring_ctrl.as_ref())
            {
                let opcode = op_code_from_name(&req.op).unwrap_or(0);
                let head = js_sys::Atomics::load(ctrl, HDR_REQ_HEAD as u32)
                    .ok()
                    .unwrap_or(0) as u32;
                let tail = js_sys::Atomics::load(ctrl, super::HDR_REQ_TAIL as u32)
                    .ok()
                    .unwrap_or(0) as u32;
                if head.wrapping_sub(tail) as usize >= RING_SLOT_COUNT {
                    return Err(FormaError::InvalidOperation {
                        reason: String::from("worker ring buffer full"),
                    });
                }
                let ring_slot = (head as usize) & (RING_SLOT_COUNT - 1);
                let mut frame_buf = vec![0u8; RING_SLOT_BYTES];
                let hdr = super::RingFrameHeader {
                    id: req.id.0,
                    epoch: req.epoch,
                    generation: req.generation,
                    op_or_kind: opcode,
                    payload_len: req.payload.len() as u32,
                    flags: 0,
                    trap_code: TRAP_NONE,
                };
                encode_job_frame(&mut frame_buf, hdr, &req.payload)?;
                let _ = js_sys::Atomics::store(ctrl, (HDR_CANCEL_BASE + ring_slot) as u32, 0);
                let off = (RING_HEADER_BYTES + ring_slot * RING_SLOT_BYTES) as u32;
                js_sys::Uint8Array::new_with_byte_offset_and_length(
                    sab,
                    off,
                    (SLOT_HEADER_BYTES + req.payload.len()) as u32,
                )
                .copy_from(&frame_buf[..SLOT_HEADER_BYTES + req.payload.len()]);
                let _ =
                    js_sys::Atomics::store(ctrl, HDR_REQ_HEAD as u32, head.wrapping_add(1) as i32);
                let _ = js_sys::Atomics::add(ctrl, HDR_NOTIFY_SEQ as u32, 1);
                let _ = js_sys::Atomics::notify(ctrl, HDR_NOTIFY_SEQ as u32);
                if let Ok(mut m) = slot.active.try_borrow_mut() {
                    *m = Some(ActiveMeta {
                        id: req.id,
                        epoch: req.epoch,
                        generation: req.generation,
                        ring_slot: Some(ring_slot),
                    });
                }
                self.push_telemetry();
                return Ok(());
            }

            let worker = slot
                .worker
                .as_ref()
                .ok_or_else(|| werr("worker unavailable"))?;
            if let Ok(mut m) = slot.active.try_borrow_mut() {
                *m = Some(ActiveMeta {
                    id: req.id,
                    epoch: req.epoch,
                    generation: req.generation,
                    ring_slot: None,
                });
            }
            (|| -> Result<(), JsValue> {
                let msg = js_sys::Object::new();
                jset(&msg, "type", &JsValue::from_str("run"))?;
                jset(&msg, "id", &JsValue::from_f64(req.id.0 as f64))?;
                jset(&msg, "epoch", &JsValue::from_f64(req.epoch as f64))?;
                jset(
                    &msg,
                    "generation",
                    &JsValue::from_f64(req.generation as f64),
                )?;
                jset(&msg, "op", &JsValue::from_str(&req.op))?;
                jset(
                    &msg,
                    "payload",
                    &js_sys::Uint8Array::from(req.payload.as_slice()),
                )?;
                let _ = jfn(worker, "postMessage")?.call1(worker, &msg)?;
                Ok(())
            })()
            .map_err(jserr)?;
            self.push_telemetry();
            Ok(())
        }

        fn cancel(&mut self, worker_idx: usize, id: JobId) {
            let now_ns = current_monotonic_ns();
            let Some(slot) = self.slots.get_mut(worker_idx) else {
                return;
            };
            let meta = slot.active.try_borrow().ok().and_then(|m| *m);
            let Some(meta) = meta.filter(|m| m.id == id) else {
                return;
            };
            let ring_slot =
                if let (Some(rs), Some(ctrl)) = (meta.ring_slot, slot.ring_ctrl.as_ref()) {
                    let idx = (HDR_CANCEL_BASE + rs) as u32;
                    let _ = js_sys::Atomics::store(ctrl, idx, 1);
                    let _ = js_sys::Atomics::notify(ctrl, idx);
                    rs
                } else {
                    if let Some(worker) = slot.worker.as_ref()
                        && let Ok(post) = jfn(worker, "postMessage")
                    {
                        let msg = js_sys::Object::new();
                        let _ = jset(&msg, "type", &JsValue::from_str("cancel"));
                        let _ = jset(&msg, "id", &JsValue::from_f64(id.0 as f64));
                        let _ = jset(
                            &msg,
                            "generation",
                            &JsValue::from_f64(meta.generation as f64),
                        );
                        let _ = post.call1(worker, &msg);
                    }
                    0
                };
            let _ = slot
                .cancel_tracker
                .request(id, meta.generation, ring_slot, now_ns);
            self.last_cancel_mode = "cooperative";
            self.push_telemetry();
        }

        fn poll_responses(&mut self) -> Vec<WorkerTaskResponse> {
            let mut raw = self
                .inbox
                .try_borrow_mut()
                .map(|mut v| std::mem::take(&mut *v))
                .unwrap_or_default();
            self.drain_sab_responses(&mut raw);
            let now_ns = current_monotonic_ns();
            let mut out = Vec::with_capacity(raw.len());
            for (idx, resp) in raw {
                self.settle_cancel_from_response(idx, &resp, now_ns);
                out.push(resp);
            }
            self.drive_cancel_deadlines();
            self.push_telemetry();
            out
        }

        fn shutdown(&mut self) {
            for slot in &mut self.slots {
                self.atomics_roundtrips = self.atomics_roundtrips.saturating_add(slot.terminate());
            }
            self.push_telemetry();
            if self.owns_blob_url {
                self.owns_blob_url = false;
                if let Ok(url_obj) = jget(&js_sys::global(), "URL")
                    && let Ok(revoke) = jfn(&url_obj, "revokeObjectURL")
                {
                    let _ = revoke.call1(&url_obj, &JsValue::from_str(&self.script_url));
                }
            }
        }
    }

    fn set_timeout(cb: &js_sys::Function, ms: i32) -> Option<i32> {
        let g = js_sys::global();
        jfn(&g, "setTimeout")
            .ok()?
            .call2(&g, cb, &JsValue::from_f64(f64::from(ms)))
            .ok()?
            .as_f64()
            .map(|v| v as i32)
    }

    fn clear_timeout(id: i32) {
        let g = js_sys::global();
        if let Ok(f) = jfn(&g, "clearTimeout") {
            let _ = f.call1(&g, &JsValue::from_f64(f64::from(id)));
        }
    }

    struct OwnedTimers {
        settled: bool,
        poll_id: Option<i32>,
        timeout_id: Option<i32>,
        poll: Option<Closure<dyn FnMut()>>,
        timeout: Option<Closure<dyn FnMut()>>,
    }

    struct SettledTimers {
        poll_id: Option<i32>,
        timeout_id: Option<i32>,
        poll: Option<Closure<dyn FnMut()>>,
        timeout: Option<Closure<dyn FnMut()>>,
    }

    fn settle_timers(timers: &Rc<RefCell<OwnedTimers>>) -> Option<SettledTimers> {
        let mut t = timers.try_borrow_mut().ok()?;
        if t.settled {
            return None;
        }
        t.settled = true;
        Some(SettledTimers {
            poll_id: t.poll_id.take(),
            timeout_id: t.timeout_id.take(),
            poll: t.poll.take(),
            timeout: t.timeout.take(),
        })
    }

    /// Submit a worker task as a JS `Promise`, driven by owned `setTimeout` closures (zero leaks).
    pub fn run_worker_task_promise(
        pool: &Rc<RefCell<WorkerComputePool<BrowserWorkerTransport>>>,
        op: &str,
        payload: &[u8],
        require_shared_memory: bool,
        timeout_ms: u32,
    ) -> js_sys::Promise {
        let op_owned = op.to_owned();
        let payload_owned = payload.to_vec();
        let pool_rc = Rc::clone(pool);
        js_sys::Promise::new(&mut |resolve, reject| {
            let caps = probe_web_compute_capabilities();
            if !caps.worker_supported {
                let _ = reject.call1(
                    &JsValue::UNDEFINED,
                    &JsValue::from_str("worker-api-unavailable"),
                );
                return;
            }
            if require_shared_memory && let Err(e) = check_shared_memory_ready(caps) {
                let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str(&e.to_string()));
                return;
            }
            sync_clock();
            let timeout_ns = u64::from(timeout_ms).saturating_mul(1_000_000);
            let submit_res = match pool_rc.try_borrow_mut() {
                Ok(mut p) => p
                    .try_submit(
                        TaskPriority::Interactive,
                        1,
                        op_owned.clone(),
                        payload_owned.clone(),
                        Some(timeout_ns),
                    )
                    .map_err(|e| e.to_string()),
                Err(_) => Err(String::from("worker pool busy")),
            };
            let handle = match submit_res {
                Ok(h) => h,
                Err(msg) => {
                    let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str(&msg));
                    return;
                }
            };

            let timers = Rc::new(RefCell::new(OwnedTimers {
                settled: false,
                poll_id: None,
                timeout_id: None,
                poll: None,
                timeout: None,
            }));

            let timers_to = Rc::clone(&timers);
            let pool_to = Rc::clone(&pool_rc);
            let reject_to = reject.clone();
            let to_id = handle.id;
            let to_guard = LiveClosureGuard::new();
            let on_to = Closure::wrap(Box::new(move || {
                let _keep = &to_guard;
                let Some(SettledTimers {
                    poll_id,
                    timeout_id,
                    poll: taken_poll,
                    timeout: taken_self,
                }) = settle_timers(&timers_to)
                else {
                    return;
                };
                if let Some(tid) = poll_id {
                    clear_timeout(tid);
                }
                if let Some(tid) = timeout_id {
                    clear_timeout(tid);
                }
                if let Ok(mut p) = pool_to.try_borrow_mut() {
                    p.cancel(to_id);
                }
                let _ = reject_to.call1(
                    &JsValue::UNDEFINED,
                    &JsValue::from_str("worker job timed out"),
                );
                drop(taken_poll);
                drop(taken_self);
            }) as Box<dyn FnMut()>);

            let job_id = handle.id;
            let timers_cb = Rc::clone(&timers);
            let pool_cb = Rc::clone(&pool_rc);
            let resolve_cb = resolve.clone();
            let reject_cb = reject.clone();
            let poll_guard = LiveClosureGuard::new();
            let cb = Closure::wrap(Box::new(move || {
                let _keep = &poll_guard;
                let already_settled = timers_cb.try_borrow().map(|t| t.settled).unwrap_or(true);
                if already_settled {
                    return;
                }
                sync_clock();
                let hit = pool_cb
                    .try_borrow_mut()
                    .ok()
                    .map(|mut p| p.poll())
                    .unwrap_or_default()
                    .into_iter()
                    .find(|r| {
                        r.id() == job_id && !matches!(r, WorkerTaskResponse::Progress { .. })
                    });
                let term = hit.or_else(|| match handle.status() {
                    JobStatus::Pending => None,
                    JobStatus::Cancelled => Some(WorkerTaskResponse::Cancelled {
                        id: job_id,
                        epoch: 1,
                        generation: 0,
                    }),
                    JobStatus::Failed(e) => Some(WorkerTaskResponse::Failed {
                        id: job_id,
                        epoch: 1,
                        generation: 0,
                        error: e,
                    }),
                    JobStatus::Completed => Some(WorkerTaskResponse::Completed {
                        id: job_id,
                        epoch: 1,
                        generation: 0,
                        payload: Vec::new(),
                    }),
                });
                if let Some(r) = term {
                    let Some(SettledTimers {
                        poll_id,
                        timeout_id,
                        poll: taken_self,
                        timeout: taken_to,
                    }) = settle_timers(&timers_cb)
                    else {
                        return;
                    };
                    if let Some(tid) = poll_id {
                        clear_timeout(tid);
                    }
                    if let Some(tid) = timeout_id {
                        clear_timeout(tid);
                    }
                    match r {
                        WorkerTaskResponse::Completed { payload, .. } => {
                            let _ = resolve_cb.call1(
                                &JsValue::UNDEFINED,
                                &js_sys::Uint8Array::from(payload.as_slice()),
                            );
                        }
                        WorkerTaskResponse::Cancelled { .. } => {
                            let _ = reject_cb.call1(
                                &JsValue::UNDEFINED,
                                &JsValue::from_str("worker job cancelled"),
                            );
                        }
                        WorkerTaskResponse::Failed { error, .. } => {
                            let _ = reject_cb
                                .call1(&JsValue::UNDEFINED, &JsValue::from_str(&error.to_string()));
                        }
                        WorkerTaskResponse::Progress { .. } => {}
                    }
                    drop(taken_to);
                    drop(taken_self);
                    return;
                }
                let next_fn = timers_cb.try_borrow().ok().and_then(|t| {
                    t.poll
                        .as_ref()
                        .map(|c| c.as_ref().unchecked_ref::<js_sys::Function>().clone())
                });
                let Some(next_fn) = next_fn else {
                    return;
                };
                let next_id = set_timeout(&next_fn, 10);
                if let Some(tid) = next_id {
                    let cancel_now = if let Ok(mut t) = timers_cb.try_borrow_mut() {
                        if t.settled {
                            true
                        } else {
                            t.poll_id = Some(tid);
                            false
                        }
                    } else {
                        true
                    };
                    if cancel_now {
                        clear_timeout(tid);
                    }
                } else if let Some(SettledTimers {
                    poll_id,
                    timeout_id,
                    poll: taken_self,
                    timeout: taken_to,
                }) = settle_timers(&timers_cb)
                {
                    if let Some(tid) = poll_id {
                        clear_timeout(tid);
                    }
                    if let Some(tid) = timeout_id {
                        clear_timeout(tid);
                    }
                    let _ = reject_cb.call1(
                        &JsValue::UNDEFINED,
                        &JsValue::from_str("worker timer unavailable"),
                    );
                    drop(taken_to);
                    drop(taken_self);
                }
            }) as Box<dyn FnMut()>);

            let timeout_fn: js_sys::Function =
                on_to.as_ref().unchecked_ref::<js_sys::Function>().clone();
            let poll_fn: js_sys::Function = cb.as_ref().unchecked_ref::<js_sys::Function>().clone();
            if let Ok(mut t) = timers.try_borrow_mut() {
                t.timeout = Some(on_to);
                t.poll = Some(cb);
            }
            let tid = set_timeout(&timeout_fn, timeout_ms.min(i32::MAX as u32) as i32);
            let pid = set_timeout(&poll_fn, 10);
            if let (Some(tid), Some(pid)) = (tid, pid) {
                let cancel_both = if let Ok(mut t) = timers.try_borrow_mut() {
                    if t.settled {
                        true
                    } else {
                        t.timeout_id = Some(tid);
                        t.poll_id = Some(pid);
                        false
                    }
                } else {
                    true
                };
                if cancel_both {
                    clear_timeout(tid);
                    clear_timeout(pid);
                }
            } else {
                if let Some(id) = tid {
                    clear_timeout(id);
                }
                if let Some(id) = pid {
                    clear_timeout(id);
                }
                if let Some(SettledTimers {
                    poll: taken_poll,
                    timeout: taken_to,
                    ..
                }) = settle_timers(&timers)
                {
                    drop(taken_to);
                    drop(taken_poll);
                }
                let _ = reject.call1(
                    &JsValue::UNDEFINED,
                    &JsValue::from_str("worker timer unavailable"),
                );
            }
        })
    }
    /// Submit `"hang_test"`, cancel immediately, and resolve `"cancelled"` once cooperative
    /// cancellation finishes draining (or reject on timeout), keeping zero leaked closures.
    pub fn run_worker_cancel_smoke_promise(
        pool: &Rc<RefCell<WorkerComputePool<BrowserWorkerTransport>>>,
        telemetry: &WebWorkerTelemetryHandle,
        timeout_ms: u32,
    ) -> js_sys::Promise {
        let pool_rc = Rc::clone(pool);
        let tel = telemetry.clone();
        js_sys::Promise::new(&mut |resolve, reject| {
            sync_clock();
            let cancel_res = match pool_rc.try_borrow_mut() {
                Ok(mut p) => match p.try_submit(
                    TaskPriority::Interactive,
                    1,
                    String::from("hang_test"),
                    Vec::new(),
                    Some(5_000_000_000),
                ) {
                    Ok(handle) => {
                        p.cancel(handle.id);
                        if handle.status() == JobStatus::Cancelled {
                            Ok(())
                        } else {
                            Err(String::from("cancel did not transition state"))
                        }
                    }
                    Err(e) => Err(e.to_string()),
                },
                Err(_) => Err(String::from("worker pool busy")),
            };
            if let Err(msg) = cancel_res {
                let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str(&msg));
                return;
            }
            if tel.snapshot().pending_cancels == 0 {
                let _ = resolve.call1(&JsValue::UNDEFINED, &JsValue::from_str("cancelled"));
                return;
            }

            let timers = Rc::new(RefCell::new(OwnedTimers {
                settled: false,
                poll_id: None,
                timeout_id: None,
                poll: None,
                timeout: None,
            }));

            let timers_to = Rc::clone(&timers);
            let reject_to = reject.clone();
            let to_guard = LiveClosureGuard::new();
            let on_to = Closure::wrap(Box::new(move || {
                let _keep = &to_guard;
                let Some(SettledTimers {
                    poll_id,
                    timeout_id,
                    poll: taken_poll,
                    timeout: taken_self,
                }) = settle_timers(&timers_to)
                else {
                    return;
                };
                if let Some(tid) = poll_id {
                    clear_timeout(tid);
                }
                if let Some(tid) = timeout_id {
                    clear_timeout(tid);
                }
                let _ = reject_to.call1(
                    &JsValue::UNDEFINED,
                    &JsValue::from_str("cancel ack timed out"),
                );
                drop(taken_poll);
                drop(taken_self);
            }) as Box<dyn FnMut()>);

            let timers_cb = Rc::clone(&timers);
            let pool_cb = Rc::clone(&pool_rc);
            let tel_cb = tel.clone();
            let resolve_cb = resolve.clone();
            let reject_cb = reject.clone();
            let poll_guard = LiveClosureGuard::new();
            let cb = Closure::wrap(Box::new(move || {
                let _keep = &poll_guard;
                let already_settled = timers_cb.try_borrow().map(|t| t.settled).unwrap_or(true);
                if already_settled {
                    return;
                }
                sync_clock();
                if let Ok(mut p) = pool_cb.try_borrow_mut() {
                    let _ = p.poll();
                }
                if tel_cb.snapshot().pending_cancels == 0 {
                    let Some(SettledTimers {
                        poll_id,
                        timeout_id,
                        poll: taken_self,
                        timeout: taken_to,
                    }) = settle_timers(&timers_cb)
                    else {
                        return;
                    };
                    if let Some(tid) = poll_id {
                        clear_timeout(tid);
                    }
                    if let Some(tid) = timeout_id {
                        clear_timeout(tid);
                    }
                    let _ = resolve_cb.call1(&JsValue::UNDEFINED, &JsValue::from_str("cancelled"));
                    drop(taken_to);
                    drop(taken_self);
                    return;
                }
                let next_fn = timers_cb.try_borrow().ok().and_then(|t| {
                    t.poll
                        .as_ref()
                        .map(|c| c.as_ref().unchecked_ref::<js_sys::Function>().clone())
                });
                let Some(next_fn) = next_fn else {
                    return;
                };
                if let Some(tid) = set_timeout(&next_fn, 10) {
                    let cancel_now = if let Ok(mut t) = timers_cb.try_borrow_mut() {
                        if t.settled {
                            true
                        } else {
                            t.poll_id = Some(tid);
                            false
                        }
                    } else {
                        true
                    };
                    if cancel_now {
                        clear_timeout(tid);
                    }
                } else if let Some(SettledTimers {
                    poll: taken_self,
                    timeout: taken_to,
                    timeout_id,
                    ..
                }) = settle_timers(&timers_cb)
                {
                    if let Some(id) = timeout_id {
                        clear_timeout(id);
                    }
                    let _ = reject_cb.call1(
                        &JsValue::UNDEFINED,
                        &JsValue::from_str("worker timer unavailable"),
                    );
                    drop(taken_to);
                    drop(taken_self);
                }
            }) as Box<dyn FnMut()>);

            let timeout_fn: js_sys::Function =
                on_to.as_ref().unchecked_ref::<js_sys::Function>().clone();
            let poll_fn: js_sys::Function = cb.as_ref().unchecked_ref::<js_sys::Function>().clone();
            if let Ok(mut t) = timers.try_borrow_mut() {
                t.timeout = Some(on_to);
                t.poll = Some(cb);
            }
            let tid = set_timeout(&timeout_fn, timeout_ms.min(i32::MAX as u32) as i32);
            let pid = set_timeout(&poll_fn, 10);
            if let (Some(tid), Some(pid)) = (tid, pid) {
                let cancel_both = if let Ok(mut t) = timers.try_borrow_mut() {
                    if t.settled {
                        true
                    } else {
                        t.timeout_id = Some(tid);
                        t.poll_id = Some(pid);
                        false
                    }
                } else {
                    true
                };
                if cancel_both {
                    clear_timeout(tid);
                    clear_timeout(pid);
                }
            } else {
                if let Some(id) = tid {
                    clear_timeout(id);
                }
                if let Some(id) = pid {
                    clear_timeout(id);
                }
                if let Some(SettledTimers {
                    poll: taken_poll,
                    timeout: taken_to,
                    ..
                }) = settle_timers(&timers)
                {
                    drop(taken_to);
                    drop(taken_poll);
                }
                let _ = reject.call1(
                    &JsValue::UNDEFINED,
                    &JsValue::from_str("worker timer unavailable"),
                );
            }
        })
    }
}

#[cfg(target_arch = "wasm32")]
pub use browser::{
    BrowserWorkerTransport, WebWorkerTelemetryHandle, forma_worker_buf_ptr, forma_worker_dispatch,
    probe_web_compute_capabilities, run_worker_cancel_smoke_promise, run_worker_task_promise,
};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use forma_kernel::FormaError;
    use forma_runtime::JobId;

    #[test]
    fn worker_ring_buffer_roundtrip_and_cooperative_cancel() {
        assert_eq!(worker_kind(), "wasm");

        let mut slot_buf = vec![0u8; RING_SLOT_BYTES];
        let hdr = RingFrameHeader {
            id: 0x0102_0304_0506_0708,
            epoch: 0x1112_1314_1516_1718,
            generation: 0x2122_2324_2526_2728,
            op_or_kind: OP_ECHO,
            payload_len: 5,
            flags: 0,
            trap_code: TRAP_NONE,
        };
        let written = encode_job_frame(&mut slot_buf, hdr, b"hello").unwrap();
        assert_eq!(written, SLOT_HEADER_BYTES + 5);
        let (dec_hdr, off, len) = decode_job_frame_view(&slot_buf).unwrap();
        assert_eq!(dec_hdr, hdr);
        assert_eq!((off, len), (SLOT_HEADER_BYTES, 5));
        assert_eq!(&slot_buf[off..off + len], b"hello");
        let owned = decode_job_frame(&slot_buf).unwrap();
        assert_eq!(owned.header, hdr);
        assert_eq!(owned.payload, b"hello");

        let big = vec![0u8; MAX_RING_PAYLOAD_BYTES + 1];
        assert!(matches!(
            encode_job_frame(&mut slot_buf, hdr, &big),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            decode_job_frame_view(&slot_buf[..12]),
            Err(FormaError::InvalidOperation { .. })
        ));

        let mut ring = vec![0u8; DEFAULT_RING_BUFFER_BYTES];
        init_ring_header(&mut ring, RING_SLOT_COUNT, RING_SLOT_BYTES).unwrap();
        for i in 0..RING_SLOT_COUNT {
            let slot = ring_push_request(
                &mut ring,
                RingFrameHeader {
                    id: (i + 1) as u64,
                    epoch: 1,
                    generation: (i + 10) as u64,
                    op_or_kind: if i % 2 == 0 { OP_ECHO } else { OP_SUM_U32 },
                    payload_len: 4,
                    flags: 0,
                    trap_code: TRAP_NONE,
                },
                &(i as u32).to_le_bytes(),
            )
            .unwrap();
            assert_eq!(slot, i);
        }
        assert!(matches!(
            ring_push_request(&mut ring, hdr, b"x"),
            Err(FormaError::InvalidOperation { .. })
        ));
        for i in 0..RING_SLOT_COUNT {
            let (slot, frame) = ring_pop_request(&mut ring).unwrap().unwrap();
            assert_eq!(slot, i);
            assert_eq!(frame.header.id, (i + 1) as u64);
            assert_eq!(frame.payload, (i as u32).to_le_bytes());
        }
        assert!(ring_pop_request(&mut ring).unwrap().is_none());

        let r_slot = ring_push_response(
            &mut ring,
            RingFrameHeader {
                id: 77,
                epoch: 2,
                generation: 99,
                op_or_kind: RESP_COMPLETED,
                payload_len: 2,
                flags: 0,
                trap_code: TRAP_NONE,
            },
            b"ok",
        )
        .unwrap();
        assert_eq!(r_slot, 0);
        let resp = ring_pop_response(&mut ring).unwrap().unwrap();
        assert_eq!(resp.header.id, 77);
        assert_eq!(resp.payload, b"ok");
        assert!(ring_pop_response(&mut ring).unwrap().is_none());

        let mut bad = ring.clone();
        bad[0] = 0;
        assert!(matches!(
            ring_pop_request(&mut bad),
            Err(FormaError::InvalidOperation { .. })
        ));
        assert!(matches!(
            ring_set_cancel_flag(&mut ring, RING_SLOT_COUNT),
            Err(FormaError::InvalidOperation { .. })
        ));

        ring_set_cancel_flag(&mut ring, 2).unwrap();
        assert!(ring_is_cancelled(&ring, 2).unwrap());
        assert!(!ring_is_cancelled(&ring, 3).unwrap());
        ring_clear_cancel_flag(&mut ring, 2).unwrap();
        assert!(!ring_is_cancelled(&ring, 2).unwrap());
        ring_set_trap_code(&mut ring, TRAP_WASM).unwrap();
        assert_eq!(ring_trap_code(&ring).unwrap(), TRAP_WASM);
        ring_set_trap_code(&mut ring, TRAP_NONE).unwrap();
        assert_eq!(ring_trap_code(&ring).unwrap(), TRAP_NONE);

        let near_max = u32::MAX - 1;
        ring[8..12].copy_from_slice(&near_max.to_le_bytes());
        ring[12..16].copy_from_slice(&near_max.to_le_bytes());
        ring_set_cancel_flag(&mut ring, 0).unwrap();
        for k in 0..4u64 {
            let s = ring_push_request(
                &mut ring,
                RingFrameHeader {
                    id: 500 + k,
                    epoch: 1,
                    generation: 1,
                    op_or_kind: OP_ECHO,
                    payload_len: 1,
                    flags: 0,
                    trap_code: TRAP_NONE,
                },
                &[k as u8],
            )
            .unwrap();
            if s == 0 {
                assert!(!ring_is_cancelled(&ring, 0).unwrap());
            }
            let (popped_s, f) = ring_pop_request(&mut ring).unwrap().unwrap();
            assert_eq!(popped_s, s);
            assert_eq!(f.header.id, 500 + k);
            assert_eq!(f.payload, &[k as u8]);
        }

        let mut tracker = WorkerCancelTracker::default();
        assert_eq!(
            tracker.request(JobId(10), 3, 1, 1_000),
            CancelDecision::SignalCooperative
        );
        assert_eq!(
            tracker.poll_deadline(1_000 + 100, None, None),
            CancelDecision::WaitingGrace
        );
        assert_eq!(
            tracker.poll_deadline(1_000 + 150, Some((JobId(99), 4)), None),
            CancelDecision::WaitingGrace
        );
        assert_eq!(
            tracker.poll_deadline(1_000 + 200, Some((JobId(10), 3)), None),
            CancelDecision::AckedCooperative
        );
        assert_eq!(
            tracker.request(JobId(11), 4, 2, 2_000),
            CancelDecision::SignalCooperative
        );
        assert_eq!(
            tracker.poll_deadline(2_000 + 50, None, Some((JobId(12), 5))),
            CancelDecision::SkipSuperseded
        );
        assert_eq!(
            tracker.request(JobId(13), 6, 3, 3_000),
            CancelDecision::SignalCooperative
        );
        assert_eq!(
            tracker.poll_deadline(3_000 + CANCEL_GRACE_NS, None, None),
            CancelDecision::TerminateFallback
        );

        let mut work = b"abc".to_vec();
        assert_eq!(dispatch_worker_op_in_place(OP_ECHO, &mut work, 3), Ok(3));
        assert_eq!(&work[..3], b"abc");
        let mut sum_buf = Vec::new();
        sum_buf.extend_from_slice(&10u32.to_le_bytes());
        sum_buf.extend_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            dispatch_worker_op_in_place(OP_SUM_U32, &mut sum_buf, 8),
            Ok(4)
        );
        assert_eq!(u32::from_le_bytes(sum_buf[..4].try_into().unwrap()), 9);
        assert_eq!(
            dispatch_worker_op_in_place(OP_SUM_U32, &mut sum_buf, 5),
            Err(DISPATCH_ERR_BAD_LEN)
        );
        assert_eq!(
            dispatch_worker_op_in_place(OP_SUM_U32, &mut sum_buf, 99),
            Err(DISPATCH_ERR_BAD_LEN)
        );
        assert_eq!(
            dispatch_worker_op_in_place(OP_HANG_TEST, &mut work, 0),
            Ok(0)
        );
        assert_eq!(
            dispatch_worker_op_in_place(999, &mut work, 0),
            Err(DISPATCH_ERR_UNKNOWN_OP)
        );
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut b = Vec::new();
            let _ = dispatch_worker_op_in_place(OP_PANIC_TEST, &mut b, 0);
        }));
        assert!(panicked.is_err());
    }
}
