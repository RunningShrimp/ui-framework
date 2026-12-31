# Wave 45 Acceptance Gate Log (`SPEC-V5-04`)

- **Spec:** `docs/sdd/v5/SPEC-V5-04-LINUX-X11-PORTAL-AND-IDLE-HARVEST.md`
- **Branch:** `feat/wave45-linux-x11-portal-and-idle-harvest`
- **Base Commit (`git rev-parse --short c04df49^`):** `a65a490` (`docs(acceptance): stamp Wave 44 dual-OS exit gate metrics`)
  - Task 1: `c04df49` (`feat(x11): add viewport/DPI/fonts/XIM/XInput2/VSync and GPU golden CI`)
  - Task 1 fix: `21db1f7` (`fix(x11): emit PointerMoved from XI_Motion so core suppression preserves hover/drag`)
  - Task 2: `3f109bf` (`feat(linux): wire linux-portal appearance listeners and enable CI gate`)
  - Task 3: `4fa6e14` (`feat(harvest): wire DPR/RTL layout, locale, DisplayP3 config, VSync, Router, and Web drain`)
  - Task 3 fix: `6f45786` (`fix(harvest): restore Web preview wheel scroll and make RTL tests hermetic`)
  - Task 4: `3b47684` (`feat(layout,design): expose Grid DSL, wire FenwickHeights virtual scroll, gate --variable-height`)
  - Task 5: `86d3623` (`feat(forma-ts): replace hollow widget wrappers and add behavioral catalog gate`)
  - Task 5 fix: `07b8f1f` (`fix(forma-ts): strip leaked scroll/drag/width props from outer widget wrappers`)
  - Contract amendment: `43b504e` (`test(parity): record additive OP_GRID (0x0F) in ADR-025 and v1_contract_freeze` — `ADR-025` / `v1_contract_freeze` SemVer-minor amendment: `MODIFIER_OP_TAGS` 42 → 43, append-only `(0x0F, "Grid")`, `FUIC_VERSION = 2` unchanged)
- **Host OS / Toolchain:** macOS (arm64), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `node v26.15.0`
- **Linux Container:** `localhost/forma-wayland-vm:trixie` (`--offline --locked -j 1`, host cargo config + registry + `forma-linux-target` volume) via Podman (`node` is **not** installed in the Podman image)
- **Search Tool Note:** `rg` (ripgrep) is not installed on the local macOS host; `git grep -nE` was used as the local equivalent.

## `SPEC-V5-04` AC1–AC8 Tracking Table

| AC | Criterion | Evidence / Commit | Task Local Status | Final Dual-OS / Remote Status |
| --- | --- | --- | --- | --- |
| **AC1** | `register_font_bytes` in `x11/surface.rs`, zero `viewport: _, scale_factor: _`, `XOpenIM` in `x11/input.rs` | Tasks 1 (`c04df49`, `21db1f7`); live check: `crates/forma-platform/src/linux/x11/surface.rs:1898,1910,1981` (`register_font_bytes`), `crates/forma-platform/src/linux/x11/input.rs:143,165,177` (doc comments referencing `XOpenIM`) while native `XOpenIM` `dlsym` loads live in `crates/forma-platform/src/linux/x11/ffi.rs:671,733,769,889`, zero matches for `viewport: _, scale_factor: _` | **PASS** (landed in `c04df49`/`21db1f7`) | **PASS** (Dual-OS Gate at `43b504e`) / `PENDING-HARDWARE-X11` |
| **AC2** | `platform-matrix.yml` `linux-x11` runs `--features gpu` and `capture --check --backends cpu,gpu` with zero silent skip | Task 1 (`c04df49`); `.github/workflows/platform-matrix.yml:246` runs `cargo run -q -p forma-cli -- capture --check --backends cpu,gpu`; `actionlint .github/workflows/*.yml` PASS | **PASS** (workflow wired) | **PASS** (local `actionlint` & `--features gpu` at `43b504e`) / `PENDING-CI-REMOTE` |
| **AC3** | Wayland/X11 `read_appearance_settings` / `parse_setting_changed_signal` hits `>= 2`; CI enables `--features linux-portal` | Task 2 (`3f109bf`); live grep hit count `AC3_HITS=6` across `crates/forma-platform/src/linux/{wayland,x11}`; `.github/workflows/ci.yml:154-157` and `platform-matrix.yml:173-174,254-255` enable `--features linux-portal` (**ruling:** `crates/forma-platform/Cargo.toml:31-32` keeps `linux-portal = []` opt-in so WASM/OHOS stay free of D-Bus code) | **PASS** (landed in `3f109bf`) | **PASS** (Dual-OS `linux-portal` at `43b504e`) / `PENDING-CI-REMOTE` |
| **AC4** | Production call sites for `run_layout_with_text_dpr_dir`, `query_system_locale`, `attach_with_config`, and `vsync_driver_mut` | Task 3 (`4fa6e14`, `6f45786`); `run_layout_with_text_dpr_dir` (`crates/forma-runtime/src/engine/mod.rs:2166-2167`, grep hits `34`), `query_system_locale` (grep hits `228`), `attach_with_config` (`crates/forma-platform/src/macos/ffi.rs:2138`, `crates/forma-platform/src/ios/ffi.rs:245`, grep hits `2`), `MacSurface::vsync_driver_mut()` (`crates/forma-platform/src/macos/surface.rs:374,1304,1308`), `Win32Surface::vsync_driver_mut()` (`crates/forma-platform/src/win32/surface.rs:221,784,1165`), plus `harmonyos/surface.rs:216,756,760`, `android/mod.rs:47`, `harmonyos/mod.rs:94` (total `vsync_driver_mut` hits `55`); `LC_ALL=ar_SA.UTF-8 cargo test -p forma-runtime --lib` passed `362/362` (`6f45786`) | **PASS** (landed in `4fa6e14`/`6f45786`) | **PASS** (Dual-OS Gate at `43b504e`) / `PENDING-HARDWARE-*` |
| **AC5** | `ci.yml` `bench-gate` contains `--variable-height` and 100k variable-height bench PASS; `DataTable`/`LogViewer` `FenwickHeights` + `clamp_sticky_header_y` tests PASS | Task 4 (`3b47684`); `.github/workflows/ci.yml:516-517` runs `cargo run --release -p forma-cli -- bench --runs 3 --items 100000 --frames 500 --variable-height --check --max-p95-ms 10.0 --json`; release `virtual-window-variable` (100k items × 500 frames × 3 runs): `p50_ms=0.00025`, `p95_ms=0.000292`, `p99_ms=0.000334`, `artifact_bytes=20102928` (budget `10.0 ms`; Task 4 initial run `p95_ms=0.000791`) | **PASS** (landed in `3b47684`) | **PASS** (release bench at `43b504e`) / `PENDING-CI-REMOTE` |
| **AC6** | `forma-rust-dsl` + `forma-ts` `Grid` builder behavior tests + example render; Web demo unified event drain test | Task 4 (`3b47684`: `Grid` / `OP_GRID = 0x0F`, `crates/forma-rust-dsl/examples/grid_demo.rs`, `packages/forma-ts/tests/forma_ts.test.mjs` `grid builder and Modifier.grid encode OP_GRID and reject invalid tracks`) + `43b504e` (`ADR-025` / `v1_contract_freeze` SemVer-minor amendment: `MODIFIER_OP_TAGS` 42 → 43, append-only `(0x0F, "Grid")`, `FUIC_VERSION = 2` unchanged) + Task 3 (`4fa6e14`/`6f45786`: Web unified event drain); Task 5 preserves Task 4's `Grid` exports untouched | **PASS** (landed in `4fa6e14`/`6f45786` + `3b47684` + `43b504e`) | **PASS** (Dual-OS Gate at `43b504e`) / `PENDING-NODE-PODMAN` |
| **AC7** | `codegen-ir --check-widget-catalog` behavioral checks PASS; negative hollow `widgetBox("Generic", ...)` fixture rejected (`EXIT_GATE = 1`, red→green logged) | Task 5 (`86d3623`, `07b8f1f`): upgraded `crates/forma-cli/src/codegen_ir.rs` with pure-Rust `WidgetContract`, `required_literals`, comment/string/template-`${...}`/regex-aware JS scanner, export-binding & duplicate-declaration checks, hollow-stub ban (excluding Task 4's `grid` primitive), and negative fixture tests; replaced all 21 hollow/under-implemented wrappers in `packages/forma-ts/src/forma.js` (`07b8f1f` stripped leaked scroll/drag/width props from outer widget wrappers) + wired `CALLBACK_EVENT.Input -> onChange` + aligned `RichEditor` with `primitives.rs:154-166` + additive `types/forma-ts.d.ts` unions + 5 behavioral test suites in `forma_ts.test.mjs` | **PASS** (`162 stubs -> 0`, `79/79 aligned`, `forma-ts 20/20`, `forma-cli 108/108`, `forma-runtime-ts 69/69`) | **PASS** (Dual-OS Gate at `43b504e`) |
| **AC8** | Unified Dual-OS Wave Exit Gate (macOS + Podman Linux + cross-targets + `no_std` + `arch-lint` + `codegen-ir --check` + `forma-ts` Node tests + `AGENTS.md` / `forma-kernel` LOC / `SAFETY_AUDIT`) | Stamped at HEAD `43b504eba9503f2c67359f25230c893f53f9d488` (`task-3369.log`, `task-3370.log`) | **PASS** (`43b504e`) | **PASS** (Dual-OS Exit Gate at `43b504e`) |

## Honest Caveats & Pending Remote / Hardware Gates

1. **`PENDING-CI-REMOTE`:** Remote GitHub Actions execution of `.github/workflows/ci.yml` (`linux-portal` checks at lines `154-157`, Linux `js syntax check` + `forma-ts tests` at lines `172-191`, release `--variable-height` `bench-gate` at lines `516-517`) and `.github/workflows/platform-matrix.yml` (`linux-x11` GPU + goldens at line `246`, `linux-portal` at lines `173-174,254-255`) is pending push/PR CI run.
2. **`PENDING-NODE-PODMAN`:** `node` is not installed in `localhost/forma-wayland-vm:trixie`. `node --check packages/forma-ts/src/*.js packages/forma-ts/src/*.mjs` and `npm --prefix packages/forma-ts test` (`20/20 pass`) run on macOS locally and in `.github/workflows/ci.yml:172-191` on Linux. `codegen-ir --check-widget-catalog` runs in pure Rust with zero `node` subprocess dependency so it passes on macOS, Podman Linux, and CI Rust jobs alike.
3. **`PENDING-TSC-LOCAL`:** `tsc` is not installed on the local macOS host (`which tsc` -> `tsc not found`); `packages/forma-ts/types/forma-ts.d.ts` additive unions were inspected manually against `forma.js` and `forma_ts.test.mjs` without running `tsc --noEmit`.
4. **`PENDING-HARDWARE-*`:** Live X11/Wayland compositor appearance-portal signals, XIM (`XOpenIM`/`XCreateIC`) IME composition, `XInput2` smooth scroll/multitouch, Apple DisplayP3/HDR output, OHOS VSync, and Win32 VSync hardware verification remain pending physical/desktop runners.
5. **Opt-in `linux-portal` ruling (Task 2):** `crates/forma-platform/Cargo.toml:31-32` intentionally keeps `linux-portal = []` opt-in (default off) so WASM and OHOS builds do not compile D-Bus code; Linux CI jobs explicitly enable `--features linux-portal`.
6. **Task 5 `onChange` scoping:** `buildCreateModifiers` wires `CALLBACK_EVENT.Input` -> `onChange` specifically on `vnode.kind === "input"` and `p.role === "TextInput"` nodes (`OtpInput`, `RichEditor`) so domain-valued `onChange(number | [low, high])` callbacks on `NumberInput`/`Slider`/`RangeSlider`/`SeekBar` never receive raw `FUEV v2` `Callback` event objects.
7. **Task 5 `decodeFuicModifierOps` scope:** Replaced widgets emit only decoded `FUIC v2` ops; `forma_ts.test.mjs` extends `decodeFuicModifierOps` only to return `BindCallback.{event,id}`, `Flex.wrap`, and `SetText.{value,role,multiline}` for behavioral assertions.

## Task 5 Red → Green Evidence

```text
# Step 1 (RED — unmodified packages/forma-ts/src/forma.js with upgraded behavioral gate)
cargo test -p forma-cli --lib codegen_ir
  -> test result: FAILED. 11 passed; 2 failed; 0 ignored; 0 measured; 95 filtered out
  -> failures:
       codegen_ir::tests::widget_catalog_check_real_repo_reports_zero_diff
       tests::codegen_ir_supports_check_widget_catalog_flag_and_combined_mode
  -> codegen-ir --check-widget-catalog FAILED (rust=79, ts=79, missing=0, extra=0, stubs=162)
  -> (Earlier CLI smoke before refining nested widgetBox/widgetItemsBar check exited 1 with stubs=172.)

# Step 2 (GREEN — 21 hollow wrappers replaced + Input->onChange + RichEditor alignment + d.ts + tests)
cargo fmt --all --check -> exit 0
cargo clippy -p forma-cli --all-targets -- -D warnings -> exit 0
cargo test -p forma-cli -> lib: 108 passed; 0 failed | integration: 2 passed (2 ignored) + 1 passed; 0 failed
cargo test -p forma-runtime-ts -> 69 passed; 0 failed; 0 ignored
cargo run -q -p forma-cli -- codegen-ir --check -> codegen-ir --check OK: forma-design parity and Forma-TS IR v2 artifacts match.
cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog -> codegen-ir --check-widget-catalog OK: 79/79 widgets aligned (missing=0, extra=0, stubs=0).
cargo run -q -p forma-cli -- arch-lint -> arch-lint: clean (11 crates checked, 0 violations)
node --check packages/forma-ts/src/*.js packages/forma-ts/src/*.mjs -> exit 0
npm --prefix packages/forma-ts test -> tests 20, pass 20, fail 0 (84.13ms)
```

- **Podman Linux (`localhost/forma-wayland-vm:trixie`, `--offline --locked -j 1`, host cargo config + registry + `forma-linux-target` volume):**
  - `cargo test -p forma-cli --lib codegen_ir --offline --locked -j 1`: `test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 95 filtered out; finished in 0.07s` (exit `0`)

## Dual-OS Wave Exit Gate (PASS — Stamped 2026-12-31 at `43b504e`)

Verified at HEAD `43b504eba9503f2c67359f25230c893f53f9d488` (`task-3369.log` on macOS and `task-3370.log` on Podman Linux):

- **macOS (arm64, `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `task-3369.log`, PASS, exit `0`, `59Gi` free):**
  - `cargo fmt --all --check`: **PASS**
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`: **PASS**
  - `cargo test --workspace --quiet`: **PASS** (`63` suites, `1,739 passed; 0 failed; 2 ignored`, including `forma-parity` `v1_contract_freeze` `8/8`)
  - `cargo test -p forma-platform --test macos_main_thread --quiet`: **PASS** (`13/13 passed`)
  - `LC_ALL=ar_SA.UTF-8 cargo test -p forma-runtime --lib`: **PASS** (`362/362`, Task 3 fix `6f45786`)
  - `cargo run --release -p forma-cli -- bench --runs 3 --items 100000 --frames 500 --variable-height --check --max-p95-ms 10.0 --json`: **PASS** (`virtual-window-variable`: `p50_ms=0.00025`, `p95_ms=0.000292`, `p99_ms=0.000334`, `artifact_bytes=20102928`, budget `10.0 ms`; Task 4 initial run `p95_ms=0.000791`)
  - `node --check packages/forma-ts/src/*.js packages/forma-ts/src/*.mjs`: **PASS**
  - `npm --prefix packages/forma-ts test`: **PASS** (`20/20 pass`, `87.32ms`)
  - `actionlint .github/workflows/*.yml`: **PASS**
  - Live AC symbol/grep checks: `AC3_HITS=6`, `AC4_run_layout_with_text_dpr_dir=34`, `AC4_query_system_locale=228`, `AC4_attach_with_config=2`, `AC4_vsync_driver_mut=55`
  - Permanent anti-fake-green greps (`gpu.rs`, `overlay_pane.rs`, `continue-on-error: true`, `dtolnay/rust-toolchain@nightly`): **PASS** (exit `0`, zero hits)
- **Podman Linux (`localhost/forma-wayland-vm:trixie`, `--offline --locked -j 1`, `task-3370.log`, `4.1G` free on `/` at end, PASS, exit `0`; no `node` in image):**
  - `cargo test --workspace --offline --locked -j 1 --quiet`: **PASS** (`63` suites, `1,698 passed; 0 failed; 2 ignored`)
  - `cargo test -p forma-platform --features linux-portal --offline --locked -j 1 --quiet`: **PASS** (`236 + 4 passed; 0 failed; 0 ignored`)
  - `cargo test -p forma-platform --features linux-x11 --offline --locked -j 1 --quiet`: **PASS** (`260 + 5 passed; 0 failed; 2 ignored`)
  - `cargo check -p forma-platform --features linux-wayland,fbdev`: **PASS**
  - `cargo check -p forma-platform --features linux-atspi`: **PASS**
  - `cargo test -p forma-design --no-default-features --lib --no-run`: **PASS**
- **Cross-targets & `no_std` (`task-3369.log`, PASS):**
  - `cargo build -p forma-kernel --no-default-features`: **PASS**
  - `forma-design`, `forma-kernel`, `forma-layout` `--no-default-features --lib --no-run`: **PASS**
  - `cargo check -p forma-render --features gpu`: **PASS**
  - `cargo build -p forma-platform --target wasm32-unknown-unknown`: **PASS**
  - `cargo check -p forma-platform --target x86_64-pc-windows-gnu`: **PASS** (1 pre-existing `unused_parens` warning in `win32/surface.rs`)
  - `cargo check -p forma-platform --target aarch64-unknown-linux-ohos`: **PASS**
- **Architecture, IR & Safety Gates (`task-3369.log`, PASS):**
  - `cargo run -q -p forma-cli -- arch-lint`: **PASS** (`clean (11 crates checked, 0 violations)`)
  - `cargo run -q -p forma-cli -- codegen-ir --check`: **PASS** (`OK: forma-design parity and Forma-TS IR v2 artifacts match.`)
  - `cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog`: **PASS** (`OK: 79/79 widgets aligned (missing=0, extra=0, stubs=0).`)
  - `AGENTS_MD_CHARS=2841` (`<= 3000`): **PASS**
  - `FORMA_KERNEL_LOC=11143` (`< 15000`): **PASS**
  - `SAFETY_AUDIT total_prod_unsafe=610 missing=0`: **PASS**
