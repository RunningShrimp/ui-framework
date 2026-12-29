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
- **Bounded memory & framing**: `BoundedLogRing` caps at `10,000` entries and clamps `timestamp + source + message <= 512 B` UTF-8-safely; `SseCoalescer` enforces `<= 30 Hz`, drops oversized frames cleanly, and caps cumulative frame bytes and `data:` line count; diagnostic bundles stay strictly `< 2,000 tokens` with dynamic backtick fencing and `4 MiB` clipboard guard.
- **Fail-closed parsers**: `verify_journal_jsonl` returns `intact: false` when built with `--no-default-features` (no SHA-256 engine); `parse_audit_ergonomics_reply` and `parse_telemetry_reply` unwrap MCP `content[0].text` and reject missing fields or `"ok"` stubs.

## Known Upstream Limitations & `pending-hardware`

- **Upstream `forma-ax/src/transport.rs:761`**: `tool_result` emits `{"content":[{"type":"text","text":"ok"}]}` when `untrusted_text` is absent; `Forma-Inspect`'s client parsers fail closed on that shape until upstream wraps structured JSON for `audit_ergonomics` and `query_telemetry`.
- **Upstream `crates/forma-ax/Cargo.toml:15`**: Pulls `forma-runtime` default features (`embedded-cjk-font` + `cjk-segmentation`). Release builds use `lto = "fat"` to stay under `8 MiB` (`8,388,608 B`) with `--features mcp`; `--no-default-features` (`embedded-latin-font` only) is `~3.4 MiB`.
- **Upstream widget `EI-01`/`EI-02` findings**: App-owned spacing (`Search Tree`/`Diff Only`, overlay chip row) and body text roles have `0` violations; remaining findings originate inside upstream `crates/forma-rust-dsl` (`TreeView` `12×12` toggle icon, `SplitPane` sash, `DockTabs`, `DataTable` header gaps, `SegmentedControl`, `LogViewer` `"Jump to latest"`, `ToolBar` gap) and default `Theme` `TextMuted` / `BadgeTone::{Info,Warning}` APCA contrast (`58–74` vs `75`).
- **`pending-hardware`**: Verified headless on macOS (`FrameEngine` + live loopback `LiveAxBridge`). Native desktop windowing (`forma-platform` macOS/Win32/Wayland/HarmonyOS PC `2in1`), Linux container `podman` build/test, Wayland `VmRSS < 30 MB`, cold-start `< 50 ms`, and dirty-frame `< 3.5 ms` measurements remain pending Wave 12–14 hardware runs.
