# FormaUI

FormaUI is a Rust microkernel cross-platform UI framework with dual isomorphic frontends (`Forma-Rust` and `Forma-TS`), headless `vello_cpu` verification, and native MCP/AX tooling.

- **Rust**: Edition 2024, MSRV `1.96` (required by `parley 0.14.0`; CI pinned to `1.99`)
- **Architecture**: L0–L4 DAG ([ADR-018](docs/adr/ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md)) and ergonomic v2 design ([ADR-024](docs/adr/ADR-024-ERGONOMIC-V2-RADICAL-REDESIGN.md))
- **Safety defaults**: workspace-wide `unsafe_code = deny` (isolated FFI boundaries only), `unwrap_used = deny`, `expect_used = deny`
- **API & protocol hygiene**: zero `*V2`/`*V3` public Rust APIs; remote inspection uses a single MCP JSON-RPC 2.0 protocol (phantom `AttachProtocol` v1 removed)

## Architecture (L0–L4)

Core crates live under `crates/` with strict downward-only dependencies enforced by `forma-cli arch-lint`:

| Layer | Crates | Responsibility |
| --- | --- | --- |
| **L0** | `forma-kernel` | Zero-dependency `no_std` microkernel: reactive DAG, retained node tree, dirty flags, environment keys, command IDs/chords, accesskit semantics tree, event bus, and error contracts (`FormaError`). L0 purification moves `HitlLedger`/`CommandRegistry`/`accesskit_wire` to `forma-runtime`, `MotionPhysicsTable`/`FocusKind`/`BoxShadowSpec` to `forma-design`, and `AgentTool*` to `forma-ax`. |
| **L1** | `forma-layout`, `forma-text`, `forma-render` | Independent engines depending only on `forma-kernel`: Taffy-based layout, text shaping/layout, and `vello_cpu` headless rendering (plus optional `gpu` feature via `wgpu`/`vello`). |
| **L2** | `forma-design` | Semantic primitive catalog, DTCG tokens, pure composable `Theme` + `ControlSkinSpec` (replacing `DlpRegistry`; all 4 legacy traits removed), motion/focus/shadow specs, headless behavior state machines, and form schemas (depends only on `forma-kernel`). |
| **L3** | `forma-runtime`, `forma-platform`, `forma-rust-dsl`, `forma-runtime-ts` | Frame-loop orchestrator (with `HitlLedger`, `CommandRegistry`, `accesskit_wire`, and all 10 `FoldedNode` modifier fields backed), unified cross-platform shell backends (`rlib`, including zero-`unsafe` Linux `wayland-client 0.31` + `wayland-protocols 0.32`), `Forma-Rust` isomorphic DSL, and `Forma-TS` QuickJS-NG host runtime (Android enables `rquickjs/bindgen` via `scripts/check-android.sh`). |
| **L4** | `forma-ax`, `forma-cli` | Embedded MCP/AX tool surface (single MCP JSON-RPC 2.0 protocol; phantom `AttachProtocol` v1 removed; `AgentTool*` hosted here; A2UI 1.0 `genui` compiler with `TrustCatalog`, `EI-08`, and `EI-07` `HitlLedger` gating; truthful `EI-05`/`EI-07` runtime checks in `audit_with`) and developer CLI (`arch-lint`, `codegen-ir`, diagnostics, scaffolding). |

Supporting directories outside `crates/`:

- `bindings/`: Standalone multi-language binding workspaces (`forma-uniffi`, `forma-ohos-napi`) isolated outside the root `Cargo.toml` workspace.
- `packages/`: Extracted optional packages (`forma-syntax`, `forma-render-embedded`, `forma-ts`).
- `examples/`: Demo, verification, and native host apps (`forma-workbench`, `forma-shell-web-demo`, `forma-embedded-demo`, `forma-acceptance-app`, `android-e2e`, `forma-ios-host`, `forma-ohos-host`, `forma-demo-ts`, `forma-window-demo`, plus standalone `forma-embedded-mcu` and `forma-embedded-rpi`).
- `apps/`: Standalone flagship desktop/device applications (`forma-inspect` with `--gui` / `--self-mcp`, `forma-hmi-twin` with `--gui`).
- `tests/`: E2E and dual-frontend parity suites (`tests/e2e`, `tests/parity`).
- `recipes/`: 8 reusable UI recipe definitions (`ai-chat-stream`, `auth-form`, `charts`, `crud-table`, `dashboard-kpi`, `markdown`, `master-detail`, `settings-shell`).

See [docs/sdd/README.md](docs/sdd/README.md) and [AGENTS.md](AGENTS.md) for specifications and repository invariants. [ADR-025](docs/adr/ADR-025-V1-API-STABILITY-CONTRACT.md) (`v1.0` API freeze) is **Accepted (`v1.0` Locked — Wave 23)** and enforced by `tests/parity/tests/v1_contract_freeze.rs` (`8/8`).

## Platform Maturity

FormaUI is **not 8/8 GA; `pending-physical-board / pending-commercial-agc`**. Unit tests, emulators, simulators, and translation layers do not replace physical silicon sign-off or commercial store signing (see [8-platform audit (2026-12-29)](docs/research/FORMAUI-8-PLATFORM-AUDIT-2026-12-29.md) and [architecture review](docs/research/FORMAUI-CRITICAL-ARCHITECTURE-REVIEW-2026-12-29.md)).

- **Most mature**:
  - **macOS**: `NSPasteboard` clipboard, `NSTextInputClient` IME (11 required methods, `Option+Space` routing, per-window caret isolation, `macos_ime` `3 passed / 0 failed`), VoiceOver hierarchy, and optional `gpu` surface with transient `Occluded`/`Timeout` frame skip (`supports_scene_direct()`, `gpu_skipped_present_count`, `PresentOutcome::SkippedStatic`; `FORMA_GPU=1` smoke `FOUND_FALLBACK=False`).
  - **Web (`wasm32-unknown-unknown`)**: `FuicWebHost` + Chrome CDP E2E (`scripts/check-web-e2e.sh` PASS, `raw_gz9 = 1,313,699 B` / `opt_gz9 = 1,364,810 B` under `1.5 MiB`, bare `/` zero 404s, `packages/forma-ts` `6/0`).
- **Emulator / VM / preview verified** (not GA):
  - **Windows Win32** (carried from Wave 32 / §13): `Windows 11` ARM64 Prism `x86_64` emulation — live COM `IRawElementProviderSimple` + `WM_GETOBJECT` multi-window UIA sync, per-window focus isolation, and per-HWND IME caret isolation (`win32::*` `42 passed / 0 failed`, `forma-platform --lib` `152 passed / 0 failed`); `forma-inspect --offline` native MSVC `43/0`.
  - **Linux (Wayland / GTK4)** (carried from Wave 33 / §14): `Ubuntu 26.04 ARM64` `wayland-0` — zero-`unsafe` `wayland-client 0.31` + `wayland-protocols 0.32` with `wl_data_device_manager` clipboard (`pending_offers: VecDeque`, strict Mutter roundtrip), `zwp_text_input_v3` IME gated by `seat`, dynamic `wl_output` hot-plug, and deterministic key-repeat engine (`MAX_KEY_REPEATS_PER_TICK = 8`, `on_keyboard_key_at`/`tick_key_repeat`, `destroy_window` cleanup via `on_keyboard_leave`; `forma-platform --features linux-wayland,fbdev` **`146 passed / 0 failed`**, `on_keyboard_key` `dead_code` warning gated in `2a1dac6`).
  - **HarmonyOS NEXT (Mobile & PC `2in1`, API `26`)**: `examples/forma-ohos-host` zero-`libc++` C++17 shim (`libforma_ohos_host.so` **`24,480 B`**, `onKey`/`onComposition`/`onTextInput` N-API bindings) + `release-small` `libforma_ohos_napi.so` (**`2,857,616 B`**, `DT_NEEDED: [libc.so]`): `entry-unsigned.hap` **`2,898,519 B` (`2.76 MiB`)**, signed `.hap` **`2,967,536 B`** (`Mate 90 Pro`) / **`2,967,523 B`** (`MateBook Pro`), both `< 3.00 MB`, passing 8-marker interactive E2E (`Mate 90 Pro` succeeded on attempt #7 after early-boot `hdc probe` retries 1–6; `MateBook Pro` zero retries; `dark=0/1 ax=4`, `AVOID_AREA ok=true`, `IME_COMPOSITION began=1 updated=1 ended=1 cancelled=1 ok=true`, `TEXT_INPUT rc=1 ok=true` mutating focused `Quick Note` `TextInput`, `FHMC_ROUNDTRIP bytes=23 ok=true`).
  - **Android 15 (`pixel7_api35` AVD)** (carried from Wave 33 / §14): `FormaActivity` + `FormaSurfaceView` with Predictive Back (`e2e_back count=1`, run before `FormaIME`), `onKeyDown` printable Unicode forwarding (`e2e_ime` `F`..`FormaIME`, `e2e_ime=1`), TalkBack (`AccessibilityNodeProvider`, `ax-tree.json` `146` shell / `28` preview nodes), `rquickjs/bindgen`, `11` inputs, cold launch **`753 ms`**, and `forma-e2e.apk` **`4,010,512 B`** (16 KiB `PT_LOAD` aligned).
  - **iOS (`27.2` Simulator / `iPhoneSimulator27.3.sdk`, `iPhone 18 Pro`)** (carried from Wave 32 / §13): `examples/forma-ios-host` (`UIWindowScene` + `CAMetalLayer` + `CADisplayLink` + `UITextInput` + VoiceOver; `swift test` **`8 passed / 0 failed`**, standalone `FormaUIKitSimProbe` **`45` checks**) and simulator `forma-platform --lib` **`147 passed / 0 failed`** (`ios::*` **`22 passed / 0 failed`**).
- **Flagship GUIs (Wave 29–33)**: **BOTH** `apps/forma-inspect` (`--gui` / `--gui --self-mcp`, `1280×800`, **`145,183 B`**, `2bd4b1d4...fc377`) and `apps/forma-hmi-twin` (`--gui`, `1280×800`, **`81,851 B`**, `26ea0bb1...6e3c`, `clamp_window_dim` + close guard) achieve **3-OS byte-for-byte SHA-256 parity** across `macOS`, `Win11 Prism`, and `Ubuntu Wayland`.
- **Local CI mirror (Wave 34 / §15, `5a754cc`)**: `bash scripts/local-ci.sh` passed **`7/7` stages** (`247s`, zero `rustc`/`clippy`/`actionlint`/`shellcheck` warnings, no `--skip-*` flags): `lint`, `gates-macos`, `gates-linux` (Podman), `android-ndk` OK, `cross-check` (`23 crate-slots × 5`), `standalone` (`132 passed / 0 failed`), and `embedded` (3 bare-metal `no_std` MCU targets). `Final Post-Docs Gate: pending` at docs commit.
- **Release readiness (`v0.1.0`, Wave 35 / §16, `df80111`)**: See [docs/acceptance/RELEASE-READINESS-V0.1.md](docs/acceptance/RELEASE-READINESS-V0.1.md) (`not 8/8 GA; pending-physical-board / pending-commercial-agc`) — `scripts/check-release.sh` **`6/6`** (`43s`, `11` core `.crate` tarballs totaling **`3,180,511 B`**, `forma-inspect` stripped `3,448,000 B < 8,388,608 B`, `v1_contract_freeze` **`8/0`**) and full `scripts/local-ci.sh` **`7/7`** (`186s`, `0` Rust/clippy/actionlint/shellcheck warnings, `0` BSD `size -t` errors).

Remaining cross-platform gaps include native display-link VSync on desktop (currently paced via a software-timer `VsyncScheduler`), Wayland GPU `SceneDirect` (blocked under zero-`unsafe`), direct JS→Rust `napi-ohos`/`napi-derive-ohos` registration, and physical silicon / commercial AGC sign-off (`pending-physical-board / pending-commercial-agc`).

## Quickstart

```bash
# Run workspace tests
cargo test --workspace

# Verify no_std microkernel build
cargo build -p forma-kernel --no-default-features

# Check optional GPU render backend (wgpu / vello)
cargo check -p forma-render --features gpu

# Build unified platform crate for Web (wasm32)
cargo build -p forma-platform --target wasm32-unknown-unknown

# Check L0–L4 architecture, dependencies, and unsafe boundaries
cargo run -q -p forma-cli -- arch-lint

# Check Forma-TS FUIC v2 generated artifacts for drift
cargo run -q -p forma-cli -- codegen-ir --check
```

Cloud GitHub Actions is currently disabled on this repository (`enabled: false`); `.github/workflows/*.yml` are retained as the local-CI/`act` source, and `bash scripts/local-ci.sh` is the primary CI gate:

```bash
# Local CI gate (supports --with-wasm and --with-linux)
bash scripts/gate.sh

# Primary CI gate (8 default stages: lint, Podman-backed act, macOS/Linux gates,
# Android NDK, cross-check, standalone, embedded; plus opt-in --job release)
bash scripts/local-ci.sh

# Run only workflow lint and Podman-backed act branch-flow checks
bash scripts/local-ci.sh --job lint,act

# Release readiness check
bash scripts/check-release.sh

# Web (wasm32) release-small size budget + Chrome CDP E2E
bash scripts/check-web-e2e.sh

# Android 15 AVD interactive E2E (Predictive Back + TalkBack)
bash scripts/check-android-run.sh

# HarmonyOS NEXT zero-libc++ host build & emulator verification
bash scripts/build-ohos-host.sh --sign-and-test

# iOS Simulator host & platform check
bash scripts/check-ios-sim.sh [--run-sim]
```

## License

Dual-licensed under either of:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

at your option (`MIT OR Apache-2.0`).

> **Note (`MPL-2.0` isolation boundary)**: The root Cargo workspace (`Cargo.toml` / `Cargo.lock`) is pure `MIT OR Apache-2.0` with **zero `uniffi` entries**. The optional `bindings/forma-uniffi` crate depends on `uniffi 0.33.0` (9 transitive `MPL-2.0` crates) and is physically isolated as a standalone `[workspace]` with its own `Cargo.lock` and [`bindings/forma-uniffi/NOTICE`](bindings/forma-uniffi/NOTICE). Enforced by `forma-cli arch-lint` and CI; see [docs/design/DEPENDENCY-REGISTRY.md](docs/design/DEPENDENCY-REGISTRY.md).
