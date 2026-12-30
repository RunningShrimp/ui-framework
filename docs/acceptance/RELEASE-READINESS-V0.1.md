# FormaUI `v0.1.0` Release Readiness & Publish Runbook

> **Status**: `Wave 35C verified at df80111 — ready for human maintainer publish (not 8/8 GA; pending-physical-board / pending-commercial-agc)`  
> **Baseline**: Branch `feat/wave35-release-readiness-packaging-and-signoff` @ `df80111` · **Toolchain**: `rustc 1.99.1` (workspace MSRV `1.96`, Edition `2024`, `MIT OR Apache-2.0`)  
> **Specs & Contracts**: [`SPEC-V3-05`](../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) · [`ADR-018`](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [`ADR-025`](../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) · [Wave 35 Plan](../superpowers/plans/2026-12-30-wave-35-release-readiness-packaging-and-signoff.md)

> [!WARNING]
> **Honesty Statement — `not 8/8 GA; pending-physical-board / pending-commercial-agc`**  
> This document tracks `v0.1.0` **open-source repository readiness** and **11 core crate `crates.io` publication readiness** only. It does **not** certify 8-platform General Availability. Unit tests, headless CLI suites, Chrome CDP, iOS Simulator, Android AVD, HarmonyOS emulators, Ubuntu Wayland VMs, and Windows 11 ARM64 Prism `x86_64` translation do **not** replace physical silicon validation or commercial AppGallery Connect (AGC) release signing.
>
> **Relationship to [`RELEASE-SIGN-OFF.md`](RELEASE-SIGN-OFF.md)**: `RELEASE-SIGN-OFF.md` is preserved untouched as a verbatim historical archive of the Wave 6 (`7ce1ce9`) snapshot; its legacy `"8/8 GA"` summary is superseded by [`README.md`](../../README.md) (`Platform Maturity`) and [`FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md`](../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md). Use **this** file (`RELEASE-READINESS-V0.1.md`) as the active `v0.1.0` readiness ledger.

---

## 1. Release Scope & Honest Verdict

- **In scope for `v0.1.0`**:
  - Root OSS repository governance, licensing (`MIT OR Apache-2.0`), agent discovery metadata (`llms.txt`, `.well-known/skills/index.json`), and reusable CI Action (`.github/actions/forma-test/action.yml`).
  - Publication readiness for the **11 `ADR-018` core crates** under `crates/` (version `0.1.0`, zero `publish = false`, zero copyleft-only dependencies in the root closure, `v1.0` SemVer API contract frozen by `ADR-025`).
  - Dual flagship reference apps (`apps/forma-inspect/`, `apps/forma-hmi-twin/`) verified as standalone `publish = false` workspaces outside `crates/`.
  - Human-maintainer runbook covering `feature -> dev -> main` promotion, `v0.1.0` tagging, and L0 → L4 topological `cargo publish`.
- **Explicitly out of scope / not claimed**:
  - Physical hardware sign-off across desktop, mobile, HarmonyOS, Raspberry Pi DRM/KMS, or bare-metal MCU boards (`pending-physical-board`).
  - Commercial AppGallery Connect (AGC) signing for HarmonyOS HAPs (`pending-commercial-agc`).
  - Direct `crates.io` publication of `bindings/forma-uniffi` (`MPL-2.0` isolation), `bindings/forma-ohos-napi`, `packages/forma-render-embedded`, `packages/forma-syntax`, or either flagship app (see §4).
  - Automated execution of `git push`, PR creation/merge, `git tag`, or `cargo publish` by agents (see §7).
- **Platform verification summary (aligned with audit §14–§15, [`FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md`](../research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md))**:
  - **Host / browser verified (preview, not GA)**: macOS `arm64` (`NSPasteboard`, `NSTextInputClient`, VoiceOver, optional `gpu` smoke with `SkippedStatic` skip counting) and Web `wasm32-unknown-unknown` (Chrome CDP E2E, `raw_gz9`/`opt_gz9` under `1.5 MiB` in Wave 33/34 runs).
  - **Emulator / VM / translation verified (prototype/preview, not GA)**: HarmonyOS NEXT Mobile & PC `2in1` emulators (API `26`, 8-marker interactive E2E with local debug certs, signed HAPs `< 3.00 MB`, §14–§15), Ubuntu `26.04 ARM64` Wayland VM (`wayland-0` deterministic key-repeat engine, §14), Android 15 `pixel7_api35` AVD (Predictive Back + `FormaIME` printable Unicode E2E, §14), Windows 11 ARM64 Prism `x86_64` emulation (per-HWND IME caret isolation & UIA, §13), iOS `27.2` Simulator (`UIWindowScene`/`CAMetalLayer`/`UITextInput`/VoiceOver, §13).
  - **Flagship GUI byte parity (emulator/VM/host)**: Both `apps/forma-inspect` and `apps/forma-hmi-twin` achieved 3-OS byte-for-byte PNG SHA-256 parity across macOS, Win11 Prism, and Ubuntu Wayland (§13–§14).
  - **Still open**: Physical silicon & commercial AGC (`pending-physical-board / pending-commercial-agc`), `napi-ohos`/`napi-derive-ohos` registry wiring, Wayland GPU `SceneDirect` under zero-`unsafe`, and desktop native display-link VSync (currently paced via software-timer `VsyncScheduler`).
- **Verdict (Wave 35C @ `df80111`)**: **Ready for human maintainer `v0.1.0` publish of the 11 core crates (`not 8/8 GA; pending-physical-board / pending-commercial-agc`)** — Station 1 (`scripts/check-release.sh`, `6/6`, `43s`) and Station 2 (`scripts/local-ci.sh`, `7/7`, `186s`) both passed with zero Rust/clippy/actionlint/shellcheck warnings and clean workspace hygiene (see §5).

---

## 2. `SPEC-V3-05 AC1–AC9` Checklist

Criteria are mapped verbatim from [`SPEC-V3-05` §5](../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md).

| AC | Criterion (`SPEC-V3-05` §5) | Current Evidence / Verification Command | Status | Honest Notes / Discrepancies |
| :---: | --- | --- | :---: | --- |
| **AC1** | `cargo build --release -p forma-inspect` (stripped) `< 8,388,608` B (`8 MiB`); headless/Wayland RSS `< 30 MB`; `forma attach` reads its own `@eN` tree | [`apps/forma-inspect/Cargo.toml`](../../apps/forma-inspect/Cargo.toml) (`[profile.release]` `opt-level = "z"`, `lto = "fat"`, `strip = "symbols"`); [`apps/forma-inspect/README.md`](../../apps/forma-inspect/README.md); [`apps/forma-inspect/tests/forma_inspect_e2e.rs`](../../apps/forma-inspect/tests/forma_inspect_e2e.rs); `scripts/check-release.sh` Check 4 | `PARTIAL` | Standalone workspace uses `--manifest-path apps/forma-inspect/Cargo.toml`. **Binary budget verified**: `pre_strip_bytes=3,447,968`, `stripped=3,448,000` (`+32 B` macOS `strip` Mach-O padding/re-sign, `< 8,388,608 B`, `0` compiler warnings, `31.64s`). Runtime RSS `< 30 MB` & `forma attach` self-inspect were not re-measured in Wave 35C. |
| **AC2** | `apps/forma-hmi-twin` builds with both `--features device` and `--features console`; `pytest apps/forma-hmi-twin/hil/test_hmi_twin.py` passes HITL block/allow assertions | [`apps/forma-hmi-twin/Cargo.toml`](../../apps/forma-hmi-twin/Cargo.toml); [`apps/forma-hmi-twin/README.md`](../../apps/forma-hmi-twin/README.md); [`apps/forma-hmi-twin/hil/test_hmi_twin.py`](../../apps/forma-hmi-twin/hil/test_hmi_twin.py); `scripts/check-release.sh` Check 4 & `scripts/local-ci.sh` `standalone` | `PARTIAL` | `console` `17/0`, `device` `15/0` (`local-ci.sh` `standalone`). HIL via stdlib `unittest` (`python3 -m unittest discover -s apps/forma-hmi-twin/hil -v`): `Ran 5 tests in 3.227s — OK (skipped=1)` (`4 passed`, `1` honest skip `pending-native-build` for unbuilt `forma_uniffi` cdylib). Physical RPi DRM/KMS remains `pending-physical-board`. |
| **AC3** | `crates/forma-harness` in `docs/architecture/` appears only in explicit historical archive notes; `docs/adr/ADR-H01*.md`..`ADR-H06*.md` headers contain `Superseded` | [`ai-native-harness-and-governance.md`](../architecture/ai-native-harness-and-governance.md) (`:127` archive errata); [`FORMAUI-ARCHITECTURE-MASTER.md`](../architecture/FORMAUI-ARCHITECTURE-MASTER.md) (`:210` archive note); [`ADR-H01`](../adr/ADR-H01-DUAL-INTERFACE-MCP-HEADLESS-CLI.md)–[`ADR-H06`](../adr/ADR-H06-AX-METRIC-METARING-PARALLELIZE-LAST.md) (all start with `Superseded by ADR-018 / ADR-024 (2026-12-28)`) | `PARTIAL` | `ADR-H01..H06` and `docs/architecture/` cleanup is **done**. However, `SPEC-V3-05` §3.3 / `R3` also referenced `docs/project/INSTANCE.md`, and `docs/project/` is currently **empty** (`INSTANCE.md` absent — see §6). |
| **AC4** | `.well-known/skills/index.json` is valid JSON with every `path` existing on disk; root `LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, `SECURITY.md`, `llms.txt` exist and are non-empty | [`.well-known/skills/index.json`](../../.well-known/skills/index.json) (`11` skills, `0` missing paths; stored `total_chars=9760 <= budget_chars=12000`, raw sum of the 11 `SKILL.md` files on disk `10,520 <= 12,000`); [`LICENSE-MIT`](../../LICENSE-MIT) (`1,077 B`); [`LICENSE-APACHE`](../../LICENSE-APACHE) (`10,847 B`); [`CONTRIBUTING.md`](../../CONTRIBUTING.md) (`4,290 B`); [`SECURITY.md`](../../SECURITY.md) (`3,148 B`); [`llms.txt`](../../llms.txt) (`6,860 B`) | `PASS` | Verified in Wave 35C via `scripts/check-release.sh` Check 1 (`8` files, `11` skills all paths exist, `AGENTS.md 2,841/3,000`). Optional `CODE_OF_CONDUCT.md` is absent (non-blocker; noted in §6). |
| **AC5** | `cargo publish --dry-run -p <crate>` L0→L4 check passes with `publish = false` removed for 4 target crates (`forma-design`, `forma-layout`, `forma-rust-dsl`, `forma-uniffi`) | All 11 core `crates/*/Cargo.toml` omit `publish = false` and carry `description`/`repository`/`readme`/`categories`/`keywords`; [`bindings/forma-uniffi/NOTICE`](../../bindings/forma-uniffi/NOTICE); `scripts/check-release.sh` Check 3 | `PARTIAL` | All 11 core crates pack cleanly via `--exclude-lockfile` (`3,180,511 B` total, each `< 10,485,760 B`), and `forma-kernel` is standalone compile-verified (`22` files, `77.4 KiB` compressed, `0.22s`). **`bindings/forma-uniffi` intentionally remains `publish = false`** in an isolated `[workspace]` per Wave 22 Decision A5 because `uniffi 0.33.0` pulls 9 `MPL-2.0` crates (see §4 & §6). |
| **AC6** | `.github/actions/forma-test/action.yml` passes YAML syntax validation and produces headless test results plus `< 2,000 token` diagnostic bundle in CI rehearsal | [`.github/actions/forma-test/action.yml`](../../.github/actions/forma-test/action.yml) (`4,735 B`); YAML syntax check in `scripts/check-release.sh` Check 1 & `actionlint` in `scripts/local-ci.sh` `lint` | `PARTIAL` | `action.yml` YAML valid (`name=forma-test`) and `actionlint` reported `0` diagnostics in Wave 35C. Remote GitHub Actions runner execution is deferred until maintainer pushes branch / opens PR. |
| **AC7** | `docs/acceptance/BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md` contains reproducible measurement commands and cold-start / RSS / duration / token comparison table | [`BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md`](BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md) (recorded `2026-12-28` on `Apple M4`, `9fc8df0`) | `PARTIAL` | Reproducible commands and all 4 FormaUI rows exist. Playwright and Electron cells are honestly marked **`not measured`** (neither tool installed on the measurement host), and workload equivalence is not yet apples-to-apples CRUD + Form + Modal (see §6). |
| **AC8** | `ADR-025` and golden contract tests cover `FUIC v2` magic/opcode, `forma-ax` 11-tool schema, and `forma-kernel` core enums/error codes; unapproved breaking changes fail red | [`ADR-025`](../adr/ADR-025-V1-API-STABILITY-CONTRACT.md) (Accepted, `v1.0` Locked — Wave 23); [`tests/parity/tests/v1_contract_freeze.rs`](../../tests/parity/tests/v1_contract_freeze.rs); `scripts/check-release.sh` Check 6 | `PASS` | `ADR-025` Accepted and locked at Wave 23; Wave 35C `forma-parity::v1_contract_freeze`: `8 passed; 0 failed; 0 ignored` (`0.46s`). |
| **AC9** | `cargo run -q -p forma-cli -- arch-lint` confirms core `crates/` count is strictly `11`, and `test $(wc -m < AGENTS.md) -le 3000` | `crates/` contains exactly `11` directories (`forma-ax`, `forma-cli`, `forma-design`, `forma-kernel`, `forma-layout`, `forma-platform`, `forma-render`, `forma-runtime`, `forma-runtime-ts`, `forma-rust-dsl`, `forma-text`); `AGENTS.md` is `2,841` chars (`<= 3,000`); `scripts/check-release.sh` Checks 1 & 5 | `PASS` | Verified in Wave 35C: `11` core crates, `AGENTS.md 2,841/3,000`, `forma arch-lint` `clean (11 crates checked, 0 violations)`. |

> Note: [`SPEC-V3-05`](../sdd/v3/SPEC-V3-05-FLAGSHIP-APPS-OSS-RELEASE-AND-V1-FREEZE.md) §1/§3.3 also cites `forma-uniffi` removal of `publish = false` and `docs/project/INSTANCE.md` backfill; both deviations are documented transparently above and in §6 rather than silently marked `PASS`.

---

## 3. 11 Core Crates Topological Publish Matrix (`L0` → `L4`)

All 11 crates under `crates/` inherit `version = "0.1.0"`, `edition = "2024"`, `rust-version = "1.96"`, `license = "MIT OR Apache-2.0"`, have **no** `publish = false`, and include `crates.io` metadata (`description`, `repository`, `readme`, `categories`, `keywords`). Layers follow [`ADR-018`](../adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md).

| Layer | Crate | Version | External Deps Policy | `.crate` Tarball Bytes | Standalone Verify |
| :---: | --- | :---: | --- | ---: | :---: |
| **L0** | `forma-kernel` | `0.1.0` | **Zero** external deps (`no_std + alloc`; default `std` only for panic isolation) | `79,197` | PASS (`22` files, `77.4 KiB` compressed, `0.22s` via `cargo package --offline --allow-dirty -p forma-kernel`) |
| **L1** | `forma-layout` | `0.1.0` | `taffy 0.9` (`no_std + alloc`; default `std`) | `21,129` | PASS (`--no-verify --exclude-lockfile`) |
| **L1** | `forma-text` | `0.1.0` | `parley 0.14.0`, `ttf-parser 0.25`, `unicode-segmentation 1.14` (OFL fallback fonts behind features) | `1,889,352` | PASS (`--no-verify --exclude-lockfile`) |
| **L1** | `forma-render` | `0.1.0` | Optional `vello_cpu 0.5.0`, `png 0.18` (default); optional `gpu`: `wgpu 29`, `vello 0.9`, `pollster 0.4` (transitive via `wgpu` `dx12`: `range-alloc 0.1.5`) | `70,683` | PASS (`--no-verify --exclude-lockfile`) |
| **L2** | `forma-design` | `0.1.0` | **Zero** external deps (`no_std + alloc`; default `std`) | `107,099` | PASS (`--no-verify --exclude-lockfile`) |
| **L3** | `forma-runtime` | `0.1.0` | **Zero** external deps (internal composition of L0/L1/L2 only; `dev-dependency`: `forma-render`) | `238,959` | PASS (`--no-verify --exclude-lockfile`) |
| **L3** | `forma-platform` | `0.1.0` | Target-gated/optional: Linux `wayland-client 0.31` / `wayland-protocols 0.32` (`linux-wayland`); macOS `objc2*`; Windows `windows-sys 0.59`; `wasm32` `wasm-bindgen`/`js-sys`/`web-sys` | `290,692` | PASS (`--no-verify --exclude-lockfile`) |
| **L3** | `forma-rust-dsl` | `0.1.0` | **Zero** external deps (internal deps only; `dev-dependencies` include `forma-ax`, `forma-layout`, `forma-render`) | `159,755` | PASS (`--no-verify --exclude-lockfile`) |
| **L3** | `forma-runtime-ts` | `0.1.0` | `rquickjs 0.9.0` (`bindgen` feature on Android/iOS/OHOS/Win-ARM64), `serde 1`, `serde_json 1.0` (`oxc_* = 0.126.0` in `dev-dependencies` only) | `38,056` | PASS (`--no-verify --exclude-lockfile`) |
| **L4** | `forma-ax` | `0.1.0` | `base64 0.22`, `serde_json 1` (internal `dev-dependency`: `forma-layout`) | `153,179` | PASS (`--no-verify --exclude-lockfile`) |
| **L4** | `forma-cli` | `0.1.0` | `base64 0.22`, `clap 4.6`, `serde 1.0`, `serde_json 1.0` (optional `gpu` passthrough to `forma-render/gpu`) | `132,410` | PASS (`--no-verify --exclude-lockfile`) |
| — | **Total (`11` crates)** | `0.1.0` | All `< 10,485,760` B (`10 MiB`) `crates.io` tarball limit | **`3,180,511`** | PASS (`df80111`, `check-release.sh` Check 3) |

> **Intra-layer publish dependency note**: For real `cargo publish` (with verification builds enabled), `forma-runtime` must be published before the other L3 crates (`forma-platform`, `forma-rust-dsl`, `forma-runtime-ts`); `forma-platform` must precede `forma-runtime-ts` (versioned `dev-dependency`); and `forma-ax` must precede both `forma-rust-dsl` (versioned `dev-dependency`) and `forma-cli` (direct dependency). See §7.4 for the exact cycle-free publish sequence.

---

## 4. Excluded (`publish = false`) Manifests

All 6 non-core manifests below explicitly keep `publish = false` and are excluded from `v0.1.0` `crates.io` publication:

| Manifest | Workspace Isolation | License / Boundary | Rationale for `publish = false` |
| --- | :---: | --- | --- |
| [`bindings/forma-uniffi/Cargo.toml`](../../bindings/forma-uniffi/Cargo.toml) | Standalone `[workspace]` | Crate source `MIT OR Apache-2.0`; transitive `uniffi 0.33.0` (9 crates) is **`MPL-2.0`** | Physically isolated from root `Cargo.toml` / `Cargo.lock` per Wave 22 Decision A5 ([`NOTICE`](../../bindings/forma-uniffi/NOTICE), [`DEPENDENCY-REGISTRY.md`](../design/DEPENDENCY-REGISTRY.md)). Keeps the root `crates.io` closure free of `MPL-2.0` copyleft dependencies. |
| [`bindings/forma-ohos-napi/Cargo.toml`](../../bindings/forma-ohos-napi/Cargo.toml) | Standalone `[workspace]` | `MIT OR Apache-2.0` (path deps on core crates) | Thin HarmonyOS NEXT NDK C-ABI / ArkTS NAPI host bridge (`cdylib`, `rlib`). Its optional `ohos-napi` feature is a host-offline stub awaiting `napi-ohos` / `napi-derive-ohos` registration in `DEPENDENCY-REGISTRY.md` and OHOS NDK toolchain binding. |
| [`packages/forma-render-embedded/Cargo.toml`](../../packages/forma-render-embedded/Cargo.toml) | Root workspace member | `MIT OR Apache-2.0` | Optional low-resource strip/embedded renderer extracted outside `crates/` (`ADR-018` 11-crate cap); depends via unversioned path on `forma-kernel` and lacks `crates.io` metadata (`repository`/`readme`/`categories`/`keywords`). |
| [`packages/forma-syntax/Cargo.toml`](../../packages/forma-syntax/Cargo.toml) | Root workspace member | `MIT OR Apache-2.0` | Optional zero-dependency incremental syntax highlighter extracted outside `crates/` (`ADR-018` 11-crate cap); internal helper consumed by `apps/forma-inspect` without `crates.io` publishing metadata. |
| [`apps/forma-inspect/Cargo.toml`](../../apps/forma-inspect/Cargo.toml) | Standalone `[workspace]` | `MIT OR Apache-2.0` (binary app) | Flagship self-inspectable MCP debugger application (`SPEC-V3-05-R1`), kept outside `crates/` with local path dependencies (including `packages/forma-syntax`) and app-level `[profile.release]` (`opt-level = "z"`, `lto = "fat"`, `panic = "abort"`, `strip = "symbols"`). |
| [`apps/forma-hmi-twin/Cargo.toml`](../../apps/forma-hmi-twin/Cargo.toml) | Standalone `[workspace]` | `MIT OR Apache-2.0` (dual-target app) | Flagship dual-target industrial HMI & companion console reference app (`SPEC-V3-05-R2`), kept outside `crates/` with local path dependencies (including optional `packages/forma-render-embedded`) and HIL harness scripts. |

*Footnote*: `examples/forma-embedded-mcu/Cargo.toml` and `examples/forma-embedded-rpi/Cargo.toml` are standalone `[workspace]` manifests (only 5 of 7 `examples/*` are root-workspace members), and all 7 `examples/*/Cargo.toml` plus `tests/parity/Cargo.toml` (`forma-parity`) explicitly set `publish = false`.

---

## 5. Wave 35C Live Verification Results (`df80111`)

All metrics below were measured live at `df80111` (prior Wave 35 commits: `d46038d`, `5b7bcda`, `2738de2` [`APPROVE`, `0 Critical / 0 Important`], `df80111` [`--exclude-lockfile`, `+2/-1`]).

### 5.1 `scripts/check-release.sh` (6 Checks, exit `0`, `43s`)

| Check # | Scope | Key Metrics / Pass Criterion | Live Wave 35C Result (`df80111`) |
| :---: | --- | --- | --- |
| **1** | OSS Governance & Agent Discovery | `8` required files non-empty; `.well-known/skills/index.json` valid JSON shape & referenced files exist/non-empty (`scripts/check-release.sh` Check 1); `.github/actions/forma-test/action.yml` valid YAML; `AGENTS.md <= 3000` chars; `forma-kernel` LOC `<= 15000` | **PASS** — `8` files, `11` skills (all paths exist; stored `total_chars=9760` in `index.json`, raw disk sum `10,520 <= 12,000`), `action.yml` YAML valid (`name=forma-test`), `AGENTS.md=2,841/3,000 chars`, `forma-kernel=8,457/15,000 LOC` |
| **2** | Dependency License & Isolation Audit | `cargo metadata --format-version 1 --locked --offline`: `0` missing `license`, `0` copyleft-only crates after SPDX `OR` evaluation (`self_cell 1.3.0` accepted under `Apache-2.0`), root `Cargo.lock` `uniffi == 0` | **PASS** — `284` packages audited (`missing=0`, `rejected=0`, `uniffi=0`, `mpl=0`, `dual_notes=1`: `self_cell 1.3.0: Apache-2.0 OR GPL-2.0-only`), root `Cargo.lock uniffi=0` |
| **3** | Topological `crates.io` Tarball Packaging | 11 core `.crate` sizes (each `< 10,485,760 B` / `10 MiB`) via `cargo package --offline --no-verify --allow-dirty --exclude-lockfile`; full `cargo package --offline --allow-dirty -p forma-kernel` | **PASS** — `11` core crates, total **`3,180,511` B** (exact per-crate sizes in §3, each `< 10,485,760` B); standalone `forma-kernel` compile-verified (`22` files, `77.4 KiB` compressed, `0.22s`) |
| **4** | Flagship Release Budget & HIL | `apps/forma-inspect` (`strip = "symbols"` in `Cargo.toml`) stripped `< 8,388,608 B` (`8 MiB`); `python3 -m unittest discover -s apps/forma-hmi-twin/hil -v` | **PASS** — `pre_strip_bytes=3,447,968`, `stripped=3,448,000` (`+32 B`, `< 8,388,608`, `0` compiler warnings, `31.64s`); HIL: `Ran 5 tests in 3.227s — OK (skipped=1)` (`4 passed`, `1` honest skip `pending-native-build` for unbuilt `forma_uniffi` cdylib) |
| **5** | DX CLI User-Journey Smoke | `forma test --matrix-dlp`, `forma arch-lint` (`11 crates / 0 violations`), `forma codegen-ir --check`, temp-dir `forma new` + `forma add` (cleaned by `EXIT`/`INT`/`TERM` trap) | **PASS** — `forma test --matrix-dlp` (`84 runs across 7 DLPs, 0 violations`), `forma arch-lint` (`clean (11 crates checked, 0 violations)`), `forma codegen-ir --check` OK, `forma new release-smoke` + `forma add settings-shell --no-verify` (`forma add` reported adding `5` files; Check 5 asserts `6` smoke artifacts across `forma new` + `forma add`, cleaned up on trap) |
| **6** | `v1.0` Contract Freeze | `v1_contract_freeze` (`tests/parity/tests/v1_contract_freeze.rs`): pass/fail count | **PASS** — `forma-parity::v1_contract_freeze`: `8 passed; 0 failed; 0 ignored` (`0.46s`) |
| **Hygiene** | Post-run repository state | Clean tree, tracked `Cargo.lock` count unchanged, no temp leftovers | **PASS** — clean `git status -sb`, exact `4` tracked `Cargo.lock`s, `0` temp dirs left behind |

> **Why `stripped` (`3,448,000 B`) is `+32 B` larger than `pre_strip_bytes` (`3,447,968 B`)**: `apps/forma-inspect/Cargo.toml` already configures `strip = "symbols"` in `[profile.release]`. Re-running macOS `strip` on an already Cargo-stripped Mach-O binary adds `+32 B` of Mach-O padding/re-signing overhead; the binary remains `4,940,608 B` under the `8,388,608 B` (`8 MiB`) budget.

### 5.2 Full 7-Stage `scripts/local-ci.sh` (NO `--skip-*`, exit `0`, `186s` / `3m6s`)

| Stage | Elapsed | Live Wave 35C Result (`df80111`) |
| --- | :---: | --- |
| `lint` | `1s` | **PASS** — `actionlint` OK, `shellcheck -S warning` `9` scripts OK, `AGENTS.md 2,841/3,000`, `forma-kernel 8,457/15,000`, `uniffi 0` |
| `gates-macos` | `93s` | **PASS** — `gate.sh` PASS: workspace `57` suites `1,473/0`, `forma-render --features gpu` `49/0`, `g2` reproducible build PASS, governance audit smoke (`records=1, segments=1, chain=valid`); `forma-platform` lib `181/0`, `backdrop 2/0`, `macos_ime 3/0`; `forma-design 107/0`; `forma-text 33/0`; `check-ios-sim` default (`swift test 8/0`, Swift 6 typecheck, `aarch64-apple-ios-sim` check); `forma-ts 6/0` |
| `gates-linux` | `57s` | **PASS** — `SUMMARY: rc1=0 rc2=0 rc3=0 rc4=0 rc5=0 rc6=0 rc7=0 rc8=0`; `61` suites `1,715/0`: workspace `1,429/0`, `forma-platform linux-wayland,fbdev` `146/0`, `forma-render --features gpu` OK (`rc3`), `workbench`/`hmi-twin`/`inspect` `--features linux-wayland` OK (`rc4`–`rc6`), `design 107/0`, `text 33/0` |
| `android-ndk` | `8s` | **PASS** — `NDK=27.2.12479018 API=24`, `check-android: OK` |
| `cross-check` | `20s` | **PASS** — `23 crate-slots × 5` 平台检查线 (incl. `linux-gnu gtk-ffi (podman)`) |
| `standalone` | `7s` | **PASS** — `22` suites `132/0`: `inspect 44`, `hmi-twin console 17 / device 15`, `ohos-napi 9`, `uniffi 29`, `mcu 9`, `rpi 9` |
| `embedded` | `0s` | **PASS** — `3` targets (`thumbv8m.main-none-eabihf`, `thumbv7em-none-eabihf`, `riscv32imac-unknown-none-elf`), `4` `.rlib` artifacts each; `[embedded] non-GNU size detected; reporting artifact byte lengths` (**`0` BSD `size -t` errors**) |
| **Overall** | **`186s`** | **PASS** — exit `0`, **`0` Rust/clippy warnings**, **`0` Rust errors**, **`0` actionlint/shellcheck warnings** (note: `1` non-Rust `npm warn Unknown env config "disturl"`), clean `git status -sb`, exact `4` tracked `Cargo.lock`s, `0` stray temp dirs from this run |

---

## 6. Known Non-Blockers & Residual Risks

1. **Dual-licensed transitive dependency `self_cell 1.3.0`**: Locked in root `Cargo.lock` under SPDX expression `Apache-2.0 OR GPL-2.0-only`. FormaUI elects the permissive **`Apache-2.0`** option, compatible with `MIT OR Apache-2.0` (verified by `scripts/check-release.sh` Check 2).
2. **Not `8/8 GA` (`pending-physical-board / pending-commercial-agc`)**: Physical silicon verification (macOS/Win/Linux/Android/iOS/HarmonyOS/RPi/MCU) and commercial HarmonyOS AppGallery Connect signing remain open. Do not market `v0.1.0` as GA across all 8 platforms.
3. **Optional community doc absent (`CODE_OF_CONDUCT.md`)**: Root contains `LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, `SECURITY.md`, and `llms.txt`, but no `CODE_OF_CONDUCT.md`. Recommended follow-up, not a `SPEC-V3-05 AC4` blocker.
4. **Missing `docs/project/INSTANCE.md`**: `SPEC-V3-05` §1/§3.3/`R3` called for backfilling `docs/project/INSTANCE.md`, but `docs/project/` is currently empty on this branch. Either recreate it from current strategy records or formally supersede that requirement in `SPEC-V3-05` in a follow-up docs PR.
5. **`forma-uniffi` stays `publish = false` (divergence from draft `SPEC-V3-05 AC5`)**: Wave 22 Decision A5 intentionally isolated `bindings/forma-uniffi` (`uniffi 0.33.0`, 9 `MPL-2.0` crates) outside the root workspace and kept `publish = false` so the core `crates.io` release stays strictly `MIT OR Apache-2.0`. Publishing `forma-uniffi` separately requires an explicit license review and `MPL-2.0` distribution compliance.
6. **Competitor benchmark gaps (`AC7`)**: [`BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md`](BENCHMARK-VS-PLAYWRIGHT-ELECTRON.md) records verified FormaUI metrics, but Playwright and Electron columns remain `not measured` (not installed on host) and the measured stories are lighter than an apples-to-apples CRUD + Form + Modal app.
7. **Historical archive confusion risk**: [`RELEASE-SIGN-OFF.md`](RELEASE-SIGN-OFF.md) still retains the verbatim Wave 6 `"8/8 GA"` table beneath its deprecation warning banner. Keep external release notes pointing to `README.md` (`Platform Maturity`) and this document.
8. **Platform engineering gaps**: `napi-ohos` / `napi-derive-ohos` are not yet registered in `DEPENDENCY-REGISTRY.md`; Wayland GPU `SceneDirect` remains blocked under zero-`unsafe`; desktop frames use software-timer `VsyncScheduler` rather than native display-link VSync; `test_uniffi_native_harness_smoke` skips when the native UniFFI Python library is unbuilt.
9. **Existing local tag `v0.1.0` collision**: Local annotated tag `v0.1.0` (`6c910e06145d939261b1effae64eb18e3b9af532`, `2026-12-27`) already exists on historical ancestor commit `8d5e030` with legacy annotation `"FormaUI v0.1.0 — 8-platform GA microkernel UI framework & self-hosted Widgetbook"`. Running `git tag -s v0.1.0 ...` blindly fails with `fatal: tag 'v0.1.0' already exists`; follow the remote-check and non-force-move procedure in §7.3 before cutting a release tag.

---

## 7. Human Maintainer Publish Runbook (NEVER Auto-Executed by Agents)

> [!CAUTION]
> Agents **MUST NOT** execute any `git push`, `gh pr create`, `gh pr merge`, `git tag`, or real `cargo publish` command. A human maintainer executes the steps below on the verified Wave 35C baseline recorded in §5.

### 7.1 Pre-Flight Verification

```sh
# 1. Confirm clean tree on the release branch and pass both local gates
git status -sb
bash scripts/check-release.sh
bash scripts/local-ci.sh

# 2. Authenticate with crates.io (interactive token entry; never commit tokens)
cargo login
```

### 7.2 Branch Promotion (`feature -> dev -> main` per [`.github/workflows/branch-flow.yml`](../../.github/workflows/branch-flow.yml))

`branch-flow.yml` enforces that `dev` accepts only feature/topic branches and `main` accepts only PRs from `dev` in the same repository.

```sh
# Step A: Promote feature branch -> dev
git push -u origin feat/wave35-release-readiness-packaging-and-signoff
gh pr create --base dev --head feat/wave35-release-readiness-packaging-and-signoff \
  --title "release(v0.1.0): Wave 35 release readiness, check-release gate, and sign-off docs" \
  --body "See docs/acceptance/RELEASE-READINESS-V0.1.md (not 8/8 GA; pending-physical-board / pending-commercial-agc)."

# After CI is green and the PR is reviewed/merged into dev:
# Step B: Promote dev -> main
git fetch origin dev main
gh pr create --base main --head dev \
  --title "release(v0.1.0): promote dev to main" \
  --body "Promotes verified v0.1.0 OSS & 11 core crates release baseline from dev to main."
```

### 7.3 Tag the Release on `main` (Check Existing `v0.1.0` Collision First)

> [!WARNING]
> Local annotated tag `v0.1.0` (`6c910e06145d939261b1effae64eb18e3b9af532`, `2026-12-27`) already exists on historical ancestor commit `8d5e030` with legacy annotation `"FormaUI v0.1.0 — 8-platform GA microkernel UI framework & self-hosted Widgetbook"`. **Do NOT force-move a published tag.**

```sh
# After Step B merges into main:
git checkout main
git pull --ff-only origin main

# 1. Check remote tags before creating or pushing any tag
git ls-remote --tags origin 'v0.1*'

# 2. Choose the tag explicitly:
#    - If `v0.1.0` is already on `origin` (or to avoid colliding with historical `8d5e030`),
#      bump the workspace version and cut a fresh tag such as `v0.1.1` or `v0.2.0`:
git tag -s v0.1.1 -m "FormaUI v0.1.1 — 11 core crates (not 8/8 GA; pending-physical-board / pending-commercial-agc)"
git push origin v0.1.1

#    - Only if `v0.1.0` is purely local/unpublished and the maintainer deliberately chooses
#      to replace it locally should they explicitly decide how to handle historical `8d5e030`
#      before creating a new `v0.1.0` tag (prefer a GPG/SSH-signed tag, or `-a` if signing
#      is unavailable). Never force-push over a published tag.
```

### 7.4 Topological `cargo publish` (`L0` → `L1` → `L2` → `L3` → `L4`)

Wait for `crates.io` index visibility (typically 15–60 seconds; poll `cargo search <crate> --limit 1` or retry if the next crate reports `no matching package`) between dependency tiers. The exact sequence below is cycle-free **including** versioned `dev-dependencies`:

```sh
# Optional pre-check on L0 (other crates can run --dry-run --no-verify until upstream tiers are live)
cargo publish --dry-run -p forma-kernel

# Tier 0 — L0 Microkernel
cargo publish -p forma-kernel
# Wait until forma-kernel 0.1.0 is visible on crates.io index

# Tier 1 — L1 Engines & L2 Design (all depend only on forma-kernel)
cargo publish -p forma-layout
cargo publish -p forma-text
cargo publish -p forma-render
cargo publish -p forma-design
# Wait until forma-layout, forma-text, forma-render, forma-design 0.1.0 are visible

# Tier 2 — L3 Orchestrator (depends on L0/L1/L2)
cargo publish -p forma-runtime
# Wait until forma-runtime 0.1.0 is visible

# Tier 3 — L3 Platform Shell & L4 MCP Server
cargo publish -p forma-platform
cargo publish -p forma-ax
# Wait until forma-platform and forma-ax 0.1.0 are visible

# Tier 4 — L3 Frontends (versioned dev-deps require Tier 3: platform -> runtime-ts, ax -> rust-dsl)
cargo publish -p forma-runtime-ts
cargo publish -p forma-rust-dsl
# Wait until forma-rust-dsl 0.1.0 is visible

# Tier 5 — L4 CLI (depends on forma-ax + forma-rust-dsl)
cargo publish -p forma-cli
```

*Note*: If you prefer publishing strictly in layer-group order (`forma-rust-dsl` / `forma-runtime-ts` before `forma-ax`), pass `--no-verify` only for crates whose `dev-dependencies` point ahead — the sequence above avoids `--no-verify` completely.

*Mirror & lockfile note (from empirical Test B1)*: If your Cargo config replaces `crates-io` with a mirror (for example, `ustc`), pass `--registry crates-io` to `cargo publish`. Do **not** pass `--exclude-lockfile` when publishing; `--exclude-lockfile` is only for offline pre-publish packaging of unpublished sibling crates (`scripts/check-release.sh` Check 3).

### 7.5 Post-Publish Verification

```sh
# 1. Confirm all 11 crates appear at 0.1.0 on crates.io
for c in forma-kernel forma-layout forma-text forma-render forma-design \
         forma-runtime forma-platform forma-rust-dsl forma-runtime-ts \
         forma-ax forma-cli; do
  cargo info "$c@0.1.0"
done

# 2. Clean out-of-tree consumer smoke test (no_std kernel + DSL/design check)
SMOKE_DIR="$(mktemp -d)"
(
  cd "$SMOKE_DIR"
  cargo new --lib forma-nostd-smoke
  (
    cd forma-nostd-smoke
    cargo add forma-kernel@0.1.0 --no-default-features
    printf '#![no_std]\npub use forma_kernel::DirtyFlags;\n' > src/lib.rs
    cargo check
  )
  cargo new --lib forma-consumer-smoke
  (
    cd forma-consumer-smoke
    cargo add forma-design@0.1.0 forma-rust-dsl@0.1.0
    cargo check
  )
)
rm -rf "$SMOKE_DIR"

# 3. Verify published CLI binary installs cleanly (optional)
cargo install forma-cli@0.1.0 --locked
forma --help
```
