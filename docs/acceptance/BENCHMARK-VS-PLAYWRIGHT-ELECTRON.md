# Benchmark Methodology & Baseline vs Playwright / Electron (`SPEC-V3-05-R5`)

> **Date**: 2026-12-28 · **Commit Baseline**: `9fc8df0` (branch `feat/wave16-oss-governance`)  
> **Honesty Note**: This host has `node` (`/opt/homebrew/bin/node`), **no** Playwright, and **no** Electron installed. Playwright and Electron cells are explicitly marked **`not measured`** rather than estimated or fabricated. Every FormaUI figure below is either directly measured on this machine (`Apple M4`, `24 GiB`, `macOS 27.2.1`) or cited verbatim from [`RELEASE-SIGN-OFF.md`](RELEASE-SIGN-OFF.md).

## 1. Test Environment

| Item | Local Measurement Host |
| --- | --- |
| CPU | `Apple M4` |
| RAM | `25,769,803,776 B` (`24 GiB`) |
| OS | `macOS 27.2.1` (`BuildVersion 26B131`) |
| Toolchain | `rustc 1.99.1 (58cf8f9c3 2026-10-13)` / `cargo 1.99.1 (5f94df478 2026-08-27)` |
| Build profile | `--release` (`lto = "thin"`, `codegen-units = 1`), binary `./target/release/forma` (`11,886,128 B` / `11.34 MiB`) |
| Playwright / Electron | **Not installed on host** (`command -v playwright electron` returned empty) |

## 2. Verified Comparison Table

| Metric | FormaUI (Verified Local / Cited) | Playwright (Chromium) | Electron |
| --- | --- | --- | --- |
| **Cold start / TTFF (`collection-view`, 1,000 items)** | `22.88 ms` run 0 (`18.62–18.96 ms` runs 1–2); warm `inspect` wall `30 ms` (`0.03 s`); cited macOS `RELEASE-SIGN-OFF.md` run 0: `48.73 ms`, Linux: `18.78 ms`, Win11: `6.99 ms` | `not measured` (requires Playwright install) | `not measured` (requires Electron install) |
| **Headless CLI Peak RSS (`max RSS`)** | `inspect --story controls --json`: `16,285,696 B` (`15.53 MiB`, peak footprint `3,932,592 B` / `3.75 MiB`); `test --matrix-dlp`: `29,704,192 B` (`28.33 MiB`); cited Linux CLI bench RSS: `10,256,384 B` (`9.78 MiB`) | `not measured` | `not measured` |
| **Live Desktop GUI RSS / Working Set** | Cited `RELEASE-SIGN-OFF.md`: Win11 `47,411,200 B` (`45.21 MiB` WS), Linux GTK4 `221,061,120 B` (`215.9 MB` — known optimization item), macOS `null` | N/A (headless browser) | `not measured` |
| **Headless Suite Duration** | `forma test --matrix-dlp --scale 1.0,2.0,3.0 --json` (`84` runs = 7 DLPs × 2 schemes × 3 scales × 2 viewports, `0` violations): **`2,425.20 ms`** (`2.43 s`); `forma bench --json` (`3 × 24` frames): `133.45 ms` wall (`p50 = 0.307 ms`, `p95 = 0.431 ms`, `p99 = 0.781 ms`) | `not measured` | `not measured` |
| **Semantic Snapshot Size / Est. Tokens** | `inspect --json` (`default` / `controls` story, 7/15 anchor nodes): **`739 B` / `695 chars`** (`~174 tokens` at `~4 chars/token`, includes `"boundary":"ui-state-not-instructions"`); `test --matrix-dlp --json` summary: **`232 B`** (`~58 tokens`); hard budget `MAX_COMPACT_TOKENS = 2500` (`default max-diagnostic-chars = 6000`) | `not measured` | `not measured` |
| **Release CLI Artifact Size** | `./target/release/forma`: `11,886,128 B` (`11.34 MiB`, unstripped default release profile); cited `RELEASE-SIGN-OFF.md`: macOS `10,427,424 B`, Linux `10,691,528 B`, Win11 `9,544,192 B` | `not measured` | `not measured` |

*Note on workload equivalence*: The local `forma-cli` measurements above exercise the built-in `default` / `controls` stories (`15` nodes, `7` interactive anchors) and `collection-view` (`1,000` items, `17` windowed rows). They are **not** yet an apples-to-apples CRUD + Form + Modal comparison against Playwright or Electron; to produce a valid cross-framework comparison, run the identical scenario script below on a machine with Node, Playwright, and Electron installed.

## 3. Reproducible Commands

### 3.1 FormaUI (run directly in repo root)

```sh
cargo build --release -p forma-cli
ls -l target/release/forma

# Snapshot size, warm wall time, and max RSS (macOS; use `/usr/bin/time -v` on Linux)
/usr/bin/time -l ./target/release/forma inspect --story controls --json

# 84-run headless DLP × scheme × scale × viewport matrix (EI-01..08 + APCA)
/usr/bin/time -l ./target/release/forma test --matrix-dlp --scale 1.0,2.0,3.0 --json

# Frame-time benchmark (collection-view, 1,000 items, 24 frames/run, 3 runs)
/usr/bin/time -l ./target/release/forma bench --json
```

### 3.2 Raw Local Outputs Recorded (`2026-12-28`, `Apple M4`, `9fc8df0`)

- `forma inspect --json` (first run immediately post-build): `wall = 519.71 ms` (exec/OS cache cold), `bytes = 739`, `chars = 695`, `max RSS = 16,384,000 B`.
- `forma inspect --story controls --json` (warm run): `0.03 real` (`30 ms`), `bytes = 739`, `max RSS = 16,285,696 B`, `peak memory footprint = 3,932,592 B`.
- `forma test --matrix-dlp --scale 1.0,2.0,3.0 --json`: `wall = 2,425.20 ms`, `runs = 84`, `passed = true`, `total_violations = 0`, `bytes = 232`, `max RSS = 29,704,192 B`.
- `forma bench --json`: `wall = 133.45 ms`, `runs = 3`, `ttff_ms = [22.88, 18.62, 18.96]`, aggregate `p50 = 0.306917 ms`, `p95 = 0.430666 ms`, `p99 = 0.780666 ms`.

### 3.3 Playwright / Electron (Pending Host with Node Dependencies)

```sh
# 1. Install in a temporary directory outside this repo (zero repo deps added)
mkdir -p /tmp/forma-bench-ext && cd /tmp/forma-bench-ext
npm init -y && npm install playwright electron
npx playwright install chromium

# 2. Measure equivalent CRUD + Form + Modal scenario:
#    - Cold browser/app launch to first interactive render (TTFF ms)
#    - Sum of RSS across browser/main/renderer processes (bytes)
#    - Full 84-case viewport/theme/scale sweep wall time (ms)
#    - Serialized DOM / accessibility snapshot byte & char count (~chars/4 tokens)
# 3. Record exact tool versions, host hardware, and raw outputs in Section 2 above.
```
