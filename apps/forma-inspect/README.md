# Forma-Inspect (`apps/forma-inspect/`)

Self-inspectable MCP server and AI agent desktop debugger (`SPEC-V3-05-R1`, `FI-FD1..6`, `FI-NFD1..6`).
Standalone workspace outside `crates/` so core crates remain locked at 11 (`ADR-018`).

## CLI Usage

```sh
# Headless deterministic demo & compact anchor / ergonomics check
cargo run --manifest-path apps/forma-inspect/Cargo.toml -- --headless-demo

# Start embedded loopback LiveAxBridge (FORMA_ATTACH_TOKEN is required; fails closed if unset/blank)
FORMA_ATTACH_TOKEN=your-strong-token \
  cargo run --manifest-path apps/forma-inspect/Cargo.toml -- --self-mcp 127.0.0.1:18923

# Attach to a local target (loopback HTTP/TCP, 0600 Unix socket, or self)
FORMA_ATTACH_TOKEN=your-strong-token \
  cargo run --manifest-path apps/forma-inspect/Cargo.toml -- --attach http://127.0.0.1:18923

# Export < 2,000 token diagnostic bundle (JSON or Markdown)
cargo run --manifest-path apps/forma-inspect/Cargo.toml -- --export-bundle bundle.json

# Verify FIPS 180-4 SHA-256 AuditJournal JSONL chain (requires default `mcp` feature)
cargo run --manifest-path apps/forma-inspect/Cargo.toml -- --verify-journal audit.jsonl
```

## Security & Robustness Invariants

- **Auth fail-closed**: `--self-mcp` rejects missing, empty, whitespace, or CR/LF `FORMA_ATTACH_TOKEN`.
- **Loopback / Unix `0600` only**: Rejects non-loopback TCP hosts, relative Unix paths, symlinks, non-sockets, and sockets with group/other permissions (`mode & 0o077 != 0`).
- **HITL `EI-07`**: Approving buttons carry `.destructive()`, kernel `arm_approval_shield` fails closed if missing, initial focus lands on **Reject**, `HitlQueue::approve` verifies `expected_action` + `expected_params_digest` (TOCTOU guard), and consumed IDs are tracked in a bounded anti-replay set.
- **Bounded memory & framing**: `BoundedLogRing` caps at `10,000` entries and clamps `timestamp + source + message <= 512 B` UTF-8-safely; `SseCoalescer` enforces `<= 30 Hz`, tracks intra-line overflow across trailing lines until the blank-line SSE frame boundary (zero orphan events), and caps cumulative frame bytes and `data:` line count; diagnostic bundles stay strictly `< 2,000 tokens` with dynamic backtick fencing and `4 MiB` clipboard guard.
- **Fail-closed parsers**: `verify_journal_jsonl` returns `intact: false` when built with `--no-default-features` (no SHA-256 engine); `parse_audit_ergonomics_reply` accepts both JSON array and stringified JSON array `violations`; `parse_telemetry_reply` accepts both `{ frame_ms, rss_mb }` and `forma-ax`'s `{ frame_ns, rss_bytes, rss_supported }` wire shape (`rss_bytes: null` allowed only when `rss_supported == false`), rejecting missing fields, `"ok"` stubs, negative values, and non-finite values.

## Wire Verification, Binary Size & `pending-hardware`

- **Live MCP wire roundtrip**: Verified end-to-end in `live_ax_server_wire_roundtrip_parses_audit_and_telemetry` against live `FrameEngine` + `forma_ax::AxServer::handle_line` for both `forma/audit_ergonomics` (asserting real EI violations parse cleanly) and `forma/query_telemetry` (asserting finite non-negative `(frame_ms, rss_mb)`).
- **Release binary size (`--all-features`, macOS arm64)**: `raw = 3,329,088 B`, `stripped = 3,329,104 B` (`~3.17 MiB`, strictly `< 8,388,608 B` / `8 MiB`). Linux `aarch64` release (`rust:1.99-trixie` VM): `3,806,776 B` (`~3.63 MiB`), `max_rss_kb = 10,368` (`10.12 MiB`). Wave A (`crates/forma-ax/Cargo.toml`) set `forma-runtime` to `default-features = false`, dropping the embedded CJK font from default `--features mcp` builds while release builds keep `lto = "fat"` and `strip = "symbols"`.
- **Upstream widget `EI-01`/`EI-02` findings**: App-owned spacing (`Search Tree`/`Diff Only`, overlay chip row) and body text roles have `0` violations; remaining findings originate inside upstream `crates/forma-rust-dsl` (`TreeView` `12×12` toggle icon, `SplitPane` sash, `DockTabs`, `DataTable` header gaps, `SegmentedControl`, `LogViewer` `"Jump to latest"`, `ToolBar` gap) and default `Theme` `TextMuted` / `BadgeTone::{Info,Warning}` APCA contrast (`58–74` vs `75`).
- **`pending-hardware`**: Verified headless on macOS (`FrameEngine` + live loopback `LiveAxBridge`). Native desktop windowing (`forma-platform` macOS/Win32/Wayland/HarmonyOS PC `2in1`), Linux container `podman` build/test, Wayland `VmRSS < 30 MB`, cold-start `< 50 ms`, and dirty-frame `< 3.5 ms` measurements remain pending Wave 12–14 hardware runs.
