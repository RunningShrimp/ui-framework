# ADR-026: Web WASM `web-slim` Core Runtime Split, `SceneDirect` Budget, and External Font Packs

- **Status**: Accepted (Wave 47 Task 1, `SPEC-V5-06-R1`)
- **Related**: [ADR-011](./ADR-011-GPU-BACKEND-WGPU-VELLO.md) · [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](./ADR-025-V1-API-STABILITY-CONTRACT.md) · [SPEC-V5-06](../sdd/v5/SPEC-V5-06-WEB-GPU-EXT-TEXTURES-GOLDENS-AND-DX.md)
- **Enforcement**: [`scripts/check-web-e2e.sh`](../../scripts/check-web-e2e.sh) (JSON report at `target/wasm-size-report.json`, dual gzip-9 gates, `cargo tree -e features` bans)

## Context

Empirical inspection of baseline commit `389364c` (`binaryen 134`, `wasm-bindgen 0.2.130`, `rustc release-small` with `opt-level = "z"`, `lto = "fat"`, `strip = "symbols"`) established three key facts:

1. **No embedded fonts exist inside `forma_shell_web_demo.wasm`.** Both `embedded-latin-font` and `embedded-cjk-font` were already disabled in `examples/forma-shell-web-demo/Cargo.toml`, and `NotoSans-Regular.ttf` is served externally via `./fonts/NotoSans-Regular.ttf`. Splitting embedded fonts therefore reclaims `0 B` from the Web demo binary.
2. **`wasm-opt -Oz` and higher `rustc` opt-levels regress `gzip-9`.** Direct measurements on `389364c` (`binaryen 134`):
   - `wasm-opt -O1`: `opt_wasm = 3,391,687 B` (`gz9 = 1,257,974 B`) + `js_gz9 = 10,701 B` = **`1,268,675 B`** (`10,384 B` over `1,258,291 B`)
   - `wasm-opt -Oz`: `opt_wasm = 3,177,454 B` (`gz9 = 1,310,116 B`) + `js_gz9 = 10,701 B` = **`1,320,817 B`** (`+52,142 B` worse under gzip-9)
   - `rustc opt-level = "s"`: `+123,949 B` worse than `"z"` under gzip-9; `opt-level = 1/2/3`: `+320–445 KiB` worse than `"z"`; `strip = "none"`: `+155 B` worse than `strip = "symbols"`.
3. **Unconditional `#[wasm_bindgen]` exports in `forma-platform::web::fuic_host` defeated LTO.** Ten unused `*_fuic_*` / `check_write_guard` exports forced a second `FrameEngine` + `CpuBackend` + `CanvasTarget` graph into every Rust-only Web host, and `BrandMode::DtcgJson` pulled the `41,905 B` `forma_design::dtcg` runtime JSON parser into `forma-shell-web-demo`.

## Decision

We **do not loosen** the `1,258,291 B` (`1.2 MiB`) full Workbench demo ceiling. Instead, we codify a strict dual-artifact packaging budget, feature-gate unused host glue, and formalize external font packs:

### 1. Dual Hard-Gated Web Artifacts (`wasm-opt -O1 --converge`, `gzip-9`)

| Artifact | Purpose & Linked Surface | Build Command | Hard Ceiling (`gzip-9`) | Measured (Wave 47 Task 1) | Headroom |
| --- | --- | --- | ---: | ---: | ---: |
| **`web-slim` Core Web Runtime probe** (`web_slim_probe.wasm` + JS glue) | Real core runtime linking `WebGpuCanvasTarget` (`PresentFrame::SceneDirect`), `GlyphCellRasterizer`, `BrowserWorkerTransport`, and `WorkerComputePool` — **zero** `forma-workbench`, `serde_json`, `embedded-latin-font`, `embedded-cjk-font` | `cargo build -p forma-shell-web-demo --example web_slim_probe --no-default-features --features web-slim-probe --profile release-small --target wasm32-unknown-unknown` | **`<= 1,192,755 B`** (`>= 64 KiB` headroom below `1.2 MiB`) | **`410,350 B`** (`opt_wasm = 1,051,802 B`, `opt_gz9 = 403,730 B`, `js_gz9 = 6,620 B`, `raw_in = 2,057,903 B`) | **`+782,405 B`** |
| **Full Workbench demo** (`forma_shell_web_demo.wasm` + JS glue) | Complete `WorkbenchApp` IDE showcase + `SceneDirect` WebGPU/WebGL2 + `Canvas2d`/`vello_cpu` fallback + Web Worker smoke + ARIA mirror + IME | `cargo build -p forma-shell-web-demo --lib --profile release-small --target wasm32-unknown-unknown` | **`<= 1,258,291 B`** (`1.2 MiB`, never loosened) | **`1,255,781 B`** (`opt_wasm = 3,317,838 B`, `opt_gz9 = 1,245,876 B`, `js_gz9 = 9,905 B`, `raw_in = 4,716,771 B`) | **`+2,510 B`** |

### 2. Verified Size & Hygiene Cuts Applied (Zero Feature Loss)

- **`forma-platform` (`fuic-wasm-exports` feature)**: Enabled in `default` for backwards compatibility with `forma-ts` `attachWebHost` hosts; disabled under `default-features = false` so Rust-only Web hosts drop dead `#[wasm_bindgen]` `fuic_host` exports.
- **`forma-text` (`ttf-parser` trimmed features)**: `default-features = false, features = ["std", "variable-fonts"]` (drops `opentype-layout`, `apple-layout`, and `glyph-names`; `std` retained to avoid adding `core_maths`).
- **`forma-workbench` (`json-export` feature & static wasm32 Sunset tokens)**: Gates `serde_json` behind `json-export` (enabled in `default`, and implied by `ts`); uses static Sunset Amber/Teal tokens matching `SUNSET_DTCG_JSON` on `#[cfg(all(target_arch = "wasm32", not(feature = "full-showcase")))]` while preserving live `load_dtcg_json` parsing on desktop, tests, and `full-showcase`.
- **`forma-shell-web-demo` (`workbench` feature)**: Default-enabled `workbench = ["dep:forma-workbench"]` lets `web_slim_probe` build cleanly with `--no-default-features --features web-slim-probe`, verified via `cargo tree -e features`.
- **Scene compiler & presenter compaction**: Replaced `BTreeMap`/`VecDeque` in `BoundedImageCache` (`<= 64` entries) and `referenced_images` with linear `Vec`, compacted `WEBGPU_SCENE_WGSL` / `WEBGL2_SCENE_*_GLSL` literals, unified presenter error conversion at boundaries, and adopted `wasm-opt -O1 --converge` (strictly keeping `-O1`, never `-Oz`).

### 3. External Font-Pack Contract

- Release `wasm32` builds MUST NOT enable `embedded-latin-font` or `embedded-cjk-font`. `scripts/check-web-e2e.sh` enforces this via `cargo tree --locked ... -e normal,build,features --prefix none --format '{p} {f}'`.
- Fonts are fetched at runtime from same-origin `http:`/`https:` URLs (e.g., `./fonts/NotoSans-Regular.ttf`, optional CJK/Arabic/Emoji packs), capped at `MAX_FONT_BYTES = 16 MiB`, and passed to `PresentTarget::register_font_bytes`, which validates SFNT/TTC headers and invalidates the GPU glyph atlas whenever an existing `font_id` is replaced with different bytes.

### 4. Optimizer Invariant

- Keep `Cargo.toml` `[profile.release-small]` at `opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`, `panic = "abort"`.
- Keep `wasm-opt` at `-O1 --converge` (plus `--low-memory-unused --strip-debug --strip-producers`). Any switch to `-O2`/`-O3`/`-Os`/`-Oz` requires fresh gzip-9 proof showing no regression.

## Consequences

- `web_slim_probe.wasm` proves the genuine `SceneDirect` + `GlyphCellRasterizer` + `WorkerComputePool` Web runtime ships in **`410,350 B` gzip-9** (`0.39 MiB`).
- `full_demo` shrinks **`-12,894 B` gzip-9** below baseline `389364c` (`1,268,675 B` → `1,255,781 B`) while gaining full WebGPU/WebGL2 `SceneDirect` rasterization and Web Worker support, leaving **`+2,510 B`** margin under the unchanged `1,258,291 B` ceiling.
- Note: `crates/forma-platform/src/web/worker.rs` `DEFAULT_WORKER_JS` `"panic_test"` tests JS `onerror`/`messageerror` propagation into `WorkerTaskResponse::Failed`, not Rust WASM panics inside a dedicated Worker.
- Note: Web golden re-capture under `SceneDirect` (if rendered pixels shift from `CpuPixels`) is owned by Task 3; `tests/goldens/manifest.json` thresholds are untouched.
