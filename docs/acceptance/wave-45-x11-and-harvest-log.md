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
  - Task 5: `(this commit)` (`feat(forma-ts): replace hollow widget wrappers and add behavioral catalog gate`)
- **Host OS / Toolchain:** macOS (arm64), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `node v26.15.0`
- **Linux Container:** `localhost/forma-wayland-vm:trixie` (`--offline --locked -j 1`, host cargo config + registry + `forma-linux-target` volume) via Podman (`node` is **not** installed in the Podman image)
- **Search Tool Note:** `rg` (ripgrep) is not installed on the local macOS host; `git grep -nE` was used as the local equivalent.

## `SPEC-V5-04` AC1–AC8 Tracking Table

| AC | Criterion | Evidence / Commit | Task Local Status | Final Dual-OS / Remote Status |
| --- | --- | --- | --- | --- |
| **AC1** | `register_font_bytes` in `x11/surface.rs`, zero `viewport: _, scale_factor: _`, `XOpenIM` in `x11/input.rs` | Tasks 1 (`c04df49`, `21db1f7`); live check: `crates/forma-platform/src/linux/x11/surface.rs:1898,1910,1981` (`register_font_bytes`), `crates/forma-platform/src/linux/x11/input.rs:143,165,177` (`XOpenIM`), zero matches for `viewport: _, scale_factor: _` | **PASS** (landed in `c04df49`/`21db1f7`) | `PENDING-STEP6-GATE` / `PENDING-HARDWARE-X11` |
| **AC2** | `platform-matrix.yml` `linux-x11` runs `--features gpu` and `capture --check --backends cpu,gpu` with zero silent skip | Task 1 (`c04df49`); `.github/workflows/platform-matrix.yml:246` runs `cargo run -q -p forma-cli -- capture --check --backends cpu,gpu` | **PASS** (workflow wired) | `PENDING-CI-REMOTE` / `PENDING-STEP6-GATE` |
| **AC3** | Wayland/X11 `read_appearance_settings` / `parse_setting_changed_signal` hits `>= 2`; CI enables `--features linux-portal` | Task 2 (`3f109bf`); live grep hit count = `6` across `crates/forma-platform/src/linux/{wayland,x11}`; `.github/workflows/ci.yml:154-157` and `platform-matrix.yml:173-174,254-255` enable `--features linux-portal` (**ruling:** `crates/forma-platform/Cargo.toml:31-32` keeps `linux-portal = []` opt-in so WASM/OHOS stay free of D-Bus code) | **PASS** (landed in `3f109bf`) | `PENDING-CI-REMOTE` / `PENDING-STEP6-GATE` |
| **AC4** | Production call sites for `run_layout_with_text_dpr_dir`, `query_system_locale`, `attach_with_config`, and `vsync_driver_mut` | Task 3 (`4fa6e14`, `6f45786`); production calls verified across `crates/forma-runtime/src`, `crates/forma-platform/src`, and `examples/` (e.g. `harmonyos/surface.rs:216,756,760`, `android/mod.rs:47`, `harmonyos/mod.rs:94`) | **PASS** (landed in `4fa6e14`/`6f45786`) | `PENDING-STEP6-GATE` / `PENDING-HARDWARE-*` |
| **AC5** | `ci.yml` `bench-gate` contains `--variable-height` and 100k variable-height bench PASS; `DataTable`/`LogViewer` `FenwickHeights` + `clamp_sticky_header_y` tests PASS | Task 4 (`3b47684`); `.github/workflows/ci.yml:516-517` runs `cargo run --release -p forma-cli -- bench --runs 3 --items 100000 --frames 500 --variable-height --check --max-p95-ms 10.0 --json` | **PASS** (landed in `3b47684`) | `PENDING-CI-REMOTE` / `PENDING-STEP6-GATE` |
| **AC6** | `forma-rust-dsl` + `forma-ts` `Grid` builder behavior tests + example render; Web demo unified event drain test | Task 4 (`3b47684`: `Grid` / `OP_GRID = 0x0F`, `crates/forma-rust-dsl/examples/grid_demo.rs`, `packages/forma-ts/tests/forma_ts.test.mjs` `grid builder and Modifier.grid encode OP_GRID and reject invalid tracks`) + Task 3 (`4fa6e14`/`6f45786`: Web unified event drain); Task 5 preserves Task 4's `Grid` exports untouched | **PASS** (landed in `4fa6e14`/`6f45786` + `3b47684`) | `PENDING-STEP6-GATE` / `PENDING-NODE-PODMAN` |
| **AC7** | `codegen-ir --check-widget-catalog` behavioral checks PASS; negative hollow `widgetBox("Generic", ...)` fixture rejected (`EXIT_GATE = 1`, red→green logged) | Task 5 (this commit): upgraded `crates/forma-cli/src/codegen_ir.rs` with pure-Rust `WidgetContract`, `required_literals`, comment/string/template-`${...}`/regex-aware JS scanner, export-binding & duplicate-declaration checks, hollow-stub ban (excluding Task 4's `grid` primitive), and negative fixture tests; replaced all 21 hollow/under-implemented wrappers in `packages/forma-ts/src/forma.js` + wired `CALLBACK_EVENT.Input -> onChange` + aligned `RichEditor` with `primitives.rs:154-166` + additive `types/forma-ts.d.ts` unions + 5 behavioral test suites in `forma_ts.test.mjs` | **PASS** (`162 stubs -> 0`, `79/79 aligned`, `forma-ts 20/20`, `forma-cli 108/108`, `forma-runtime-ts 69/69`) | `PENDING-STEP6-GATE` |
| **AC8** | Unified Dual-OS Wave Exit Gate (macOS + Podman Linux + cross-targets + `no_std` + `arch-lint` + `codegen-ir --check` + `forma-ts` Node tests + `AGENTS.md` / `forma-kernel` LOC / `SAFETY_AUDIT`) | Stamped in Step 6 after full workspace dual-OS run | `PENDING-STEP6-GATE` | `PENDING-STEP6-GATE` |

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

## Dual-OS Wave Exit Gate (`PENDING-STEP6-GATE`)

- **macOS (`rustc 1.99.1 (58cf8f9c3 2026-10-13)`):**
  - `cargo fmt --all --check`: `PENDING-STEP6-GATE`
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`: `PENDING-STEP6-GATE`
  - `cargo test --workspace --quiet`: `PENDING-STEP6-GATE`
  - `node --check packages/forma-ts/src/*.js packages/forma-ts/src/*.mjs`: **PASS** (Task 5; re-verify in Step 6)
  - `npm --prefix packages/forma-ts test`: **PASS** (`20/20`, Task 5; re-verify in Step 6)
- **Podman Linux (`localhost/forma-wayland-vm:trixie`, `--offline --locked -j 1`; no `node` in image):**
  - `cargo test --workspace --offline --locked -j 1 --quiet`: `PENDING-STEP6-GATE`
  - `cargo check -p forma-platform --features linux-x11`: `PENDING-STEP6-GATE`
  - `cargo check -p forma-platform --features linux-wayland,fbdev`: `PENDING-STEP6-GATE`
  - `cargo check -p forma-platform --features linux-atspi`: `PENDING-STEP6-GATE`
  - `cargo check -p forma-platform --features linux-portal`: `PENDING-STEP6-GATE`
- **Cross-targets & `no_std`:**
  - `cargo build -p forma-kernel --no-default-features`: `PENDING-STEP6-GATE`
  - `cargo build -p forma-platform --target wasm32-unknown-unknown`: `PENDING-STEP6-GATE`
  - `cargo check -p forma-platform --target x86_64-pc-windows-gnu`: `PENDING-STEP6-GATE`
  - `cargo check -p forma-platform --target aarch64-unknown-linux-ohos`: `PENDING-STEP6-GATE`
- **Architecture, IR & Safety Gates:**
  - `cargo run -q -p forma-cli -- arch-lint`: **PASS** (`clean (11 crates checked, 0 violations)`, Task 5)
  - `cargo run -q -p forma-cli -- codegen-ir --check`: **PASS** (Task 5)
  - `cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog`: **PASS** (`79/79 widgets aligned (missing=0, extra=0, stubs=0)`, Task 5)
  - `AGENTS_MD_CHARS` (`<= 3000`): `PENDING-STEP6-GATE`
  - `FORMA_KERNEL_LOC` (`< 15000`): `PENDING-STEP6-GATE`
  - `SAFETY_AUDIT`: `PENDING-STEP6-GATE`
