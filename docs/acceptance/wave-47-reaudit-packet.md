# Wave 47 Re-Audit Evidence Packet (`SPEC-V5-01` .. `SPEC-V5-06`)

> Prepared for a fresh 4-stage dual-track independent re-audit covering SDD v5 Waves 42–47.
> Modelled on [`wave-41-re-audit-packet.md`](wave-41-re-audit-packet.md) with Waves 42–46 metrics pulled verbatim from `docs/acceptance/wave-{42..46}-*.md`.
> Status tables are intentionally split into **Local/Dual-OS Code Status** vs **Remote CI / Hardware Closure Status**. Items awaiting remote CI, physical hardware, owner ruling, or the orchestrator's Step 6 Dual-OS Wave 47 Exit Gate are explicitly tagged `PENDING-*` — zero fabricated green entries.

---

## 1. Header & Baseline Truth

- **SDD v5 Baseline:** `main` = `91798d6` (reference Wave 41 packet: [`wave-41-re-audit-packet.md`](wave-41-re-audit-packet.md)).
- **Wave 47 Branch:** `feat/wave47-web-gpu-ext-textures-goldens-and-dx` (base tip `389364c`, Wave 46 stamped).
- **Host OS / Toolchain:** macOS (arm64), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `node v26.15.0`, Google Chrome + `wasm-bindgen` + `wasm-opt` + `actionlint`.
- **Linux Container:** `localhost/forma-wayland-vm:trixie` (`--offline --locked -j 1`, `forma-linux-target` volume) via Podman (note: `node`, `dbus-run-session`, `dbus-send`, `dbus-daemon`, `at-spi2-core`, and `Xvfb` are absent in the image; `pgrep` is installed).
- **Status Legend:**
  - `PASS (local)` — verified on macOS host in the owning wave/task log.
  - `PASS (dual-OS)` — verified on both macOS and Podman Linux exit gate.
  - `PENDING-STEP6-GATE` — awaiting orchestrator's final Step 6 Dual-OS Wave 47 Exit Gate (do not pre-fill).
  - `PENDING-CI-REMOTE` — implemented in `.github/workflows/*.yml`, awaiting remote GitHub Actions runner execution.
  - `PENDING-HARDWARE-*` — requires physical device, OS compositor, TCC trust, screen reader, or self-hosted runner.
  - `PENDING-OWNER-RULING` — escalated specification wording ruling (never suppressed via dead code or removed guards).

---

## 2. Wave Index (Waves 42–47)

| Wave | Spec | Branch | Tip / Task SHAs | Merge Base | Acceptance Doc | AC Count |
| --- | --- | --- | --- | :---: | --- | :---: |
| W42 | [`SPEC-V5-01`](../sdd/v5/SPEC-V5-01-NO-STD-CI-TRUTH-AND-SAFETY-HYGIENE.md) | `feat/wave42-no-std-ci-truth-and-safety-hygiene` | T1 `e6131ac`, T2 `ec8c7cd`, T3 `232951c`, T4 `1e22a8d`, T5 `bac4886` (stamped `4564007`) | `91798d6` | [`wave-42-gate-log.md`](wave-42-gate-log.md) | 8 (`AC1..AC8`) |
| W43 | [`SPEC-V5-02`](../sdd/v5/SPEC-V5-02-HARMONYOS-ABI-V3-AND-SCENEDIRECT.md) | `feat/wave43-harmonyos-abi-v3-and-scenedirect` | T1 `429598c`, T2 `d70349c`, T3 `eacf362`, T4 `c1f9608` (stamped `a795c49`) | `4564007` | [`wave-43-ohos-abi-v3-log.md`](wave-43-ohos-abi-v3-log.md) | 6 (`AC1..AC6`) |
| W44 | [`SPEC-V5-03`](../sdd/v5/SPEC-V5-03-HYBRID-SURFACE-HOST-8-PLATFORM.md) | `feat/wave44-hybrid-surface-host-8-platform` | T1 `ec48442`+`24d59d5`, T2 `c2441f7`, T3 `f04a2b4`, T4 `7e23013` (stamped `a65a490`) | `a795c49` | [`wave-44-hybrid-embed-log.md`](wave-44-hybrid-embed-log.md) | 7 (`AC1..AC7`) |
| W45 | [`SPEC-V5-04`](../sdd/v5/SPEC-V5-04-LINUX-X11-PORTAL-AND-IDLE-HARVEST.md) | `feat/wave45-linux-x11-portal-and-idle-harvest` | T1 `c04df49`+`21db1f7`, T2 `3f109bf`, T3 `4fa6e14`+`6f45786`, T4 `3b47684`, T5 `86d3623`+`07b8f1f`, Amend `43b504e` (stamped `d2e3d83`) | `a65a490` | [`wave-45-x11-and-harvest-log.md`](wave-45-x11-and-harvest-log.md) | 8 (`AC1..AC8`) |
| W46 | [`SPEC-V5-05`](../sdd/v5/SPEC-V5-05-DEVICE-CI-OS-SHELL-AND-LIVE-A11Y.md) | `feat/wave46-device-ci-os-shell-and-live-a11y` | T1 `2b28500`, T2 `f21eef2`+`2f31d4b`, T3 `bf59f06`+`081a409`, T4 `3eec9f0` (stamped `389364c`) | `d2e3d83` | [`wave-46-device-ci-and-ax-log.md`](wave-46-device-ci-and-ax-log.md) | 7 (`AC1..AC7`) |
| W47 | [`SPEC-V5-06`](../sdd/v5/SPEC-V5-06-WEB-GPU-EXT-TEXTURES-GOLDENS-AND-DX.md) | `feat/wave47-web-gpu-ext-textures-goldens-and-dx` | T1 `83d3e42`+`c126355`, T2 `d17e0d4`+`bd1912b`, T3 `fa12e9b`+`703ae50`, T4 *this commit* | `389364c` | *this packet* | 8 (`AC1..AC8`) |

**Total SDD v5 ACs indexed:** `8 + 6 + 7 + 8 + 7 + 8 = 44`.

---

## 3. Full SDD v5 AC Traceability Matrix (`SPEC-V5-01` .. `SPEC-V5-06`)

### 3.1 Waves 42–46 Summary (Verbatim from `docs/acceptance/wave-{42..46}-*.md`)

| Wave / AC | Key Evidence & Measured Value | Local / Dual-OS Code Status | Remote CI / Hardware Closure Status |
| --- | --- | --- | --- |
| W42 `SPEC-V5-01-AC1..AC8` | `forma-design` `--no-default-features` `115/0`; `forma-inspect` `--no-default-features` `36/0`, `--all-features` `53/0`; `forma-render --features gpu` `67/0`; `cross-check.sh` fail-closed; `SAFETY_AUDIT` `519 / missing=0`; macOS `1,699/0/2`, Linux `1,658/0/2`; `FG-01` citation corrected (`live_ax_attach_e2e` was Windows-only `platform-matrix.yml:75` until W46) | `PASS (dual-OS)` (`bac4886`) | `PENDING-CI-REMOTE` (`nightly-2026-10-15` Miri/ASan, Ubuntu `gtk-ffi`), `PENDING-HARDWARE-OHOS` (`EntryAbility.js` runtime `--sign-and-test`, `test-ohos-hap.sh:1265,1270,1608` caveats) |
| W43 `SPEC-V5-02-AC1..AC6` | OHOS C-ABI v3 (`forma_ohos_abi_version() == 3`, rejects v2 `-10`), `forma-ohos-napi` `18/18` (`panic = "abort"`, stripped `.so` `2,376,664 B <= 2,500,000 B`, `+123,336 B` headroom; `unwind` rejected at `2,961,960 B`), `desktop_2in1` `5/5`, `window.createWindow` present, `NEEDS-ABI-V3` `0` hits; macOS `1,707/0/2`, Linux `1,666/0/2`, `SAFETY_AUDIT` `523 / missing=0` | `PASS (dual-OS)` (`c1f9608`) | `PENDING-HARDWARE-OHOS` (`OhosNativeWindow` `wgpu` swapchain, `SYSTEM_FLOAT_WINDOW` / `BusinessError 201`, single `HostState g_state`, `surface.rs:1424` OHOS test compile error, `hybrid.rs:16` warning, `setAppearance` forwarding) |
| W44 `SPEC-V5-03-AC1..AC7` | Real hybrid native mounting across 9 backends (`hybrid_contract_suite` `4/4` default, `5/5` `--features linux-x11`); `macos_main_thread` `12/12`; Wayland `weston 14.0.2` subsurface `1/1`; X11 `SHAPE` wire `6/6` dual-OS; `swift test` `17/17`; `forma-android-e2e` `8`; OHOS check `0` warnings; macOS `1,720/0/2`, Linux `1,679/0/2`, `SAFETY_AUDIT` `587 / missing=0` | `PASS (dual-OS)` (`7e23013`) | `PENDING-CI-REMOTE` (`x11_hybrid_shape_live_xvfb` & `weston` subsurface CI wiring), `PENDING-HARDWARE-WINDOWS`, `PENDING-HARDWARE-ANDROID-JNI`, `PENDING-HARDWARE-IOS-SIM`, `PENDING-HARDWARE-OHOS` |
| W45 `SPEC-V5-04-AC1..AC8` | X11 viewport/DPI/fonts/XIM/XInput2/VSync; `linux-portal` appearance (`AC3_HITS=6`); `run_layout_with_text_dpr_dir` (`34`), `query_system_locale` (`228`), `attach_with_config` (`2`), `vsync_driver_mut` (`55`); `Grid` / `OP_GRID = 0x0F` (`ADR-025` `42 -> 43`); 100k variable-height release bench `p95_ms=0.000292 <= 10.0`; `codegen-ir --check-widget-catalog` `79/79` (`162 stubs -> 0`); `forma-ts` `20/20`; macOS `1,739/0/2`, Linux `1,698/0/2`, `SAFETY_AUDIT` `610 / missing=0` | `PASS (dual-OS)` (`43b504e`) | `PENDING-CI-REMOTE` (`linux-portal`, Linux JS/`forma-ts`, `--variable-height` bench, `linux-x11` GPU goldens), `PENDING-NODE-PODMAN`, `PENDING-TSC-LOCAL`, `PENDING-HARDWARE-*` |
| W46 `SPEC-V5-05-AC1..AC7` | `platform-matrix.yml`: **7/9 hosted `real-test` vs 2/9 OHOS `exit 2`** (`harmonyos-mobile:816`, `harmonyos-pc:917`); desktop tray/hotkey/notif/TSF/UIA relations + mobile/OHOS clipboard/IME/foldable/Pencil bridges (`28` unconditional stubs eliminated); `live_ax_attach_e2e` macOS `2/2` (Linux `1/1` skipped w/o `dbus-run-session`, fail-closed `rc=101` with `FORMA_REQUIRE_LIVE_ATSPI=1`); `swift test` `21/21`; `forma-ohos-napi` `18/18` (`ci.yml:285-293`); Chrome CDP ARIA `90/90`; `FG-19` closed; macOS `1,760 + 2`, Linux `1,719 + 1`, `SAFETY_AUDIT` `765 / missing=0`; `CAP_DENIED_UPPER=436` / `CAP_DENIED_LOWER=376` split ledger | `PASS (dual-OS)` (`389364c`) | `PENDING-CI-REMOTE` (`platform-matrix.yml`, `ci.yml:285-293` OHOS v3), `PENDING-HARDWARE-VOICEOVER-TCC`, `PENDING-HARDWARE-ORCA-EMBED`, `PENDING-HARDWARE-OHOS` (2/9 `exit 2`), `PENDING-OWNER-RULING` (`CAP_DENIED_UPPER=436`), Wave 46 deferred 3-line safety nits (`win32/ffi.rs:2659`, `:3387`, `harmonyos/ffi.rs:2084`) |

### 3.2 Wave 47 `SPEC-V5-06` (`AC1..AC8`)

| AC | Spec Requirement | Evidence Artifact / Command | Measured Value | Local / Dual-OS Code Status | Remote CI / Hardware Closure Status |
| --- | --- | --- | --- | --- | --- |
| `SPEC-V5-06-AC1` | `web/canvas.rs` `PresentFrame::SceneDirect` (zero per-frame `CpuPixels` uploads on WebGPU/WebGL2) + Web Worker `ComputePool` panic/cancel | T1 (`83d3e42`, `c126355`) + `bash scripts/check-web-e2e.sh` | Chrome Pass 1 (`webgpu@DPR=1`): `scene_direct=5 cpu_uploads=0 atlas_uploads=331`; Worker: `status=message-workers-only echo=forma-ok panic=propagated cancel=cancelled`; Pass 1b COOP/COEP `shared-memory-workers`; Pass 2 (`canvas2d@DPR=2`): `PASS` | `PASS (local + Chrome)` | `PENDING-CI-REMOTE` |
| `SPEC-V5-06-AC2` | `scripts/check-web-e2e.sh` emits WASM size JSON report enforcing dual gzip-9 budgets (`web_slim <= 1,192,755 B`, `full_demo <= 1,258,291 B`) | `target/wasm-size-report.json` (`bash scripts/check-web-e2e.sh` after T4) | `web_slim`: **`412,820 / 1,192,755 B`** (`+779,935 B` headroom); `full_demo`: **`1,257,867 / 1,258,291 B`** (`+424 B` headroom, `pass: true`); `embedded_fonts_in_wasm: false` | `PASS (local)` | `PENDING-CI-REMOTE` (`full_demo` headroom `+424 B` — below `64 KiB` aspirational target; `web_slim` meets `>= 64 KiB` target) |
| `SPEC-V5-06-AC3` | Real external texture `wgpu::Texture` retention/bind/composite zero CPU readback + `WideColor` in `forma-kernel`/`forma-render` (`>= 4` hits) | T2 (`d17e0d4`, `bd1912b`); `forma-kernel` LOC `11,143 -> 11,693` | Landed in T2 (`d17e0d4`, `bd1912b`); `WideColor` promoted to L0 `forma-kernel` | `PASS (T2)` / `PENDING-STEP6-GATE` | `PENDING-CI-REMOTE` (hardware GPU runners) |
| `SPEC-V5-06-AC4` | Bounded LRU `active_atlas_map` (10k glyphs) + `on_resize` `damage_offscreen` + `ImageBlobCache` patchless frame resilience | T2 (`d17e0d4`, `bd1912b`); `forma-render --lib` (`31/31` incl. `active_atlas_map_lru_bounded_under_10000_glyphs`) | `forma-render --lib` `31 passed; 0 failed` | `PASS (local)` / `PENDING-STEP6-GATE` | — |
| `SPEC-V5-06-AC5` | `tests/goldens/manifest.json` multi-OS matrix (`>= 5` OS) + `backdrop_blur`/`wide_color`/`dpr_2x` scenes + `SSIM >= 0.995` | T3 (`fa12e9b`, `703ae50`); v2 manifest verifier fail-closed | Landed in T3 (`fa12e9b`, `703ae50`) | `PASS (T3)` / `PENDING-STEP6-GATE` | `PENDING-CI-REMOTE` (38 non-local OS goldens pending respective OS runners) |
| `SPEC-V5-06-AC6` | CI outputs & enforces `ttff_ms`, `peak_rss_bytes`, and GPU `asan-lsan` | T3 (`fa12e9b`, `703ae50`) | Landed in T3 (`fa12e9b`, `703ae50`) | `PASS (T3)` / `PENDING-STEP6-GATE` | `PENDING-CI-REMOTE` (remote GPU `asan-lsan`) |
| `SPEC-V5-06-AC7` | Visual BiDi+ZWJ cursor (with `CaretAffinity`), packable font fallback, linear-light RGB/BGR subpixel AA, compact CLDR/ICU `intl.rs`, desktop outbound `start_drag` (macOS/Win32/Wayland/X11; GTK4 honest `CapabilityDenied`), rollback-safe `.fuic` incremental hot reload | T4: `forma-text`, `forma-render/src/subpixel.rs`, `forma-runtime/{text_edit,engine/text,ir}.rs`, `forma-ax/src/live.rs`, `forma-cli/{src/dev.rs,tests/dev_reload_e2e.rs}`, `forma-platform` (`shell.rs`, `macos`, `win32`, `wayland`, `x11`) | `forma-text` `42/42`; `forma-render` `31/31`; `forma-runtime` BiDi + rollback `2/2`; `forma-ax` `1/1` (`dispatch_fuic_reload_rpc`); `dev_reload_e2e` `3/3` (incl. live `.fuic` rollback); `macos_main_thread` `16/16`; `wayland`+`x11` outbound DnD `2/2`; `x86_64-pc-windows-gnu --tests` `0` warnings; `added_prod_unsafe=42 missing_safety=0` | `PASS (local)` / `PENDING-STEP6-GATE` | `PENDING-HARDWARE-WIN32-DESKTOP` (modal `DoDragDrop`), `PENDING-CI-REMOTE` (Windows/Linux live DnD + non-bundled Arabic/Emoji fonts) |
| `SPEC-V5-06-AC8` | Deliver `docs/acceptance/wave-47-reaudit-packet.md` with honest open/pending ledger for fresh 4-stage dual-track re-audit | *this document* | Packet authored; Step 6 Dual-OS Exit Gate block carries `PENDING-STEP6-GATE` placeholders until orchestrator executes Exit Gate | `PASS (drafted)` / `PENDING-STEP6-GATE` | Fresh 4-stage re-audit pending Step 6 |

---

## 4. Honest Open Findings, Pending Remote/Hardware & Owner Escalations

| ID | Category | Scope / Location | Status | Notes |
| --- | --- | --- | --- | --- |
| `R-CI-01` | Remote CI | `.github/workflows/platform-matrix.yml` (7/9 hosted `real-test`), `ci.yml:285-293` (OHOS v3), remote GPU `asan-lsan`, `linux-portal`, Ubuntu `gtk-ffi`, `nightly-2026-10-15` Miri/ASan, Linux `forma-ts`/JS, `--variable-height` bench | `PENDING-CI-REMOTE` | All workflows pass local `actionlint`; awaiting push/PR runner execution |
| `R-GLD-01` | Multi-OS Goldens | 38 non-local OS golden baselines in `tests/goldens/manifest.json` (T3 `fa12e9b`, `703ae50`) | `PENDING-CI-REMOTE` | Fail-closed v2 manifest verifier active; platform entries stay pending until generated on matching OS runners |
| `R-HW-01` | macOS TCC / VoiceOver | Cross-process `AXUIElementCreateApplication` + live VoiceOver cursor attachment | `PENDING-HARDWARE-VOICEOVER-TCC` | In-process AppKit `NSAccessibility` verified (`live_ax_attach_e2e` `2/2`) |
| `R-HW-02` | Linux Orca | `org.a11y.atspi.Socket.Embed` registration with `org.a11y.atspi.Registry` | `PENDING-HARDWARE-ORCA-EMBED` | D-Bus `Accessible`/`Action`/`Component` verified on wire; `dbus-run-session` runs on GitHub Actions `ubuntu-latest` |
| `R-HW-03` | HarmonyOS Runners | 2/9 self-hosted runner jobs (`harmonyos-mobile:816`, `harmonyos-pc:917`, `exit 2`), `OhosNativeWindow` `wgpu` swapchain, `window.createWindow` / `SYSTEM_FLOAT_WINDOW`, `surface.rs:1424` test compile error, `hybrid.rs:16` warning, `test-ohos-hap.sh:1265,1270,1608`, `setAppearance` forwarding | `PENDING-HARDWARE-OHOS` | Honest fail-closed guards retained; zero fake greens |
| `R-HW-04` | Win32 / Desktop | Modal `DoDragDrop` cross-app drag (COM `IDataObject`/`IDropSource` verified via `probe_outbound_drag_object` + `x86_64-pc-windows-gnu --tests` `0` warnings), live Windows/X11/Wayland/iOS/Android hardware runs | `PENDING-HARDWARE-WIN32-DESKTOP` / `PENDING-HARDWARE-*` | GTK4 `linux/surface.rs` retains honest fail-closed `CapabilityDenied` (`UDMF_DRAG_DROP` unset) |
| `R-W46-01` | Deferred Safety Nits | Wave 46 deferred 3-line safety nits: `win32/ffi.rs:2659`, `win32/ffi.rs:3387`, `harmonyos/ffi.rs:2084` | `DEFERRED (Wave 46)` | Carried transparently; not modified in Wave 47 T4 |
| `R-OWN-01` | `CapabilityDenied` Ledger | `CAP_DENIED_UPPER=436` / `CAP_DENIED_LOWER=376` at Wave 46 `389364c` (`28` unconditional stubs eliminated: 13 desktop + 15 mobile/OHOS; runtime fail-closed guards retained vs `91798d6` `336` and `d2e3d83` `400`) | `PENDING-OWNER-RULING` | Escalated rather than deleting genuine fail-closed guards to chase grep counts |
| `R-WASM-01` | `full_demo` Headroom | `full_demo` gzip-9 = `1,257,867 / 1,258,291 B` (`+424 B`); `web_slim` = `412,820 / 1,192,755 B` (`+779,935 B`) | `PASS (dual budgets)` | `subpixel.rs` and `FrameEngine::apply_text_key` visual BiDi stop-builder are gated `#[cfg(not(target_arch = "wasm32"))]` (`wasm32` keeps UAX #29 grapheme stepping + native DOM `<input>` BiDi); `intl.rs` and `apply_bytes_rollback_safe` dead-code-eliminate cleanly on `wasm32`. Long-term `>= 64 KiB` headroom on `full_demo` requires ADR font/feature split if desired |
| `R-FONT-01` | In-Tree Assets | `crates/forma-text/assets/` contains `NotoSans-Regular.ttf` and `NotoSansSC-Regular.otf` only (no bundled Arabic/Emoji `.ttf`/`.otf`) | `HONEST LIMITATION` | Packable `FontPackKind` loader API verified with embedded Latin+CJK + invalid/TTC/oversize rejection; Arabic/Emoji glyph pixels rely on system or caller-supplied packs |

### Wave 47 Task 4 Local Verification Summary (Pre-Step-6)

- `cargo fmt --all --check`: **PASS**
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: **PASS**
- `cargo test -p forma-text --lib`: `42 passed; 0 failed`
- `cargo test -p forma-render --lib`: `31 passed; 0 failed` (incl. `subpixel::tests::*`)
- `cargo test -p forma-runtime --lib -- apply_text_key_arrow_left_right apply_bytes_rollback_safe`: `2 passed; 0 failed`
- `cargo test -p forma-platform --features linux-wayland,linux-x11 --lib`: `327 passed; 0 failed; 2 ignored` (incl. `wayland_outbound_drag_*` & `x11_xdnd_source_*`)
- `cargo test -p forma-platform --test macos_main_thread`: `16/16 passed`
- `cargo test -p forma-ax`: `170+2+11+3+4+62 = 252 passed; 0 failed` (incl. `dispatch_fuic_reload_rpc`)
- `cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1`: `3 passed; 0 failed; 3 ignored`
- `cargo check -p forma-platform --target x86_64-pc-windows-gnu --tests`: **PASS** (`0` warnings)
- `cargo check -p forma-platform --target wasm32-unknown-unknown`: **PASS** (`0` warnings)
- `cargo run -q -p forma-cli -- arch-lint`: `clean (11 crates checked, 0 violations)`
- `bash scripts/check-web-e2e.sh`: **PASS** (`web_slim=412,820 / 1,192,755 B`, `full_demo=1,257,867 / 1,258,291 B`, Chrome Pass 1 `webgpu@DPR=1`, Pass 1b COOP/COEP, Pass 2 `canvas2d@DPR=2`, `forma-ts` `20/20`)
- `FORMA_KERNEL_LOC`: `11693` (`< 15000`, untouched by Task 4)
- `AGENTS_MD_CHARS`: `2841` (`<= 3000`)
- Added prod `unsafe {` safety check (`macos/ffi.rs`, `win32/ffi.rs`): `added_prod_unsafe=42 missing_safety=0`

---

## 5. Dual-OS Wave 47 Exit Gate Verbatim Metrics Block

> Filled by the orchestrator during Step 6 after Task 4 merges. Do NOT fabricate numbers here prior to execution.

```text
COMMIT_SHA:               PENDING-STEP6-GATE
MACOS_FMT:                PENDING-STEP6-GATE
MACOS_CLIPPY:             PENDING-STEP6-GATE
MACOS_TEST_WORKSPACE:     PENDING-STEP6-GATE
MACOS_MAIN_THREAD:        PENDING-STEP6-GATE
PODMAN_LINUX_WORKSPACE:   PENDING-STEP6-GATE
PODMAN_LINUX_FEATURES:    PENDING-STEP6-GATE
KERNEL_NO_STD_BUILD:      PENDING-STEP6-GATE
GPU_FEATURES_CHECK:       PENDING-STEP6-GATE
WASM32_CHECK:             PENDING-STEP6-GATE
WINDOWS_GNU_TESTS_CHECK:  PENDING-STEP6-GATE
OHOS_TARGET_CHECK:        PENDING-STEP6-GATE
ARCH_LINT:                PENDING-STEP6-GATE
CODEGEN_IR_CHECK:         PENDING-STEP6-GATE
CODEGEN_WIDGET_CATALOG:   PENDING-STEP6-GATE
FORMA_KERNEL_LOC:         PENDING-STEP6-GATE  (T4 pre-gate verified: 11693 < 15000)
AGENTS_MD_CHARS:          PENDING-STEP6-GATE  (T4 pre-gate verified: 2841 <= 3000)
SAFETY_AUDIT:             PENDING-STEP6-GATE  (T4 added blocks: 42/42 annotated)
WASM_GZIP9_WEB_SLIM:      PENDING-STEP6-GATE  (T4 pre-gate verified: 412820 / 1192755 B)
WASM_GZIP9_FULL_DEMO:     PENDING-STEP6-GATE  (T4 pre-gate verified: 1257867 / 1258291 B)
GOLDEN_SSIM_REPORT:       PENDING-STEP6-GATE
```

---

## 6. Fresh 4-Stage Dual-Track Re-Audit Entry Checklist

1. `git log --oneline 91798d6..HEAD` (verify Waves 42–47 linear provenance and zero stray `.audit/`/`Cargo.lock` commits).
2. `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings`.
3. `cargo test --workspace && cargo test -p forma-platform --features linux-wayland,linux-x11 --lib && cargo test -p forma-platform --test macos_main_thread`.
4. `cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1 && cargo test -p forma-cli --test live_ax_attach_e2e`.
5. `podman run --rm -v "$PWD:/work" -w /work localhost/forma-wayland-vm:trixie cargo test --workspace --offline --locked -j 1`.
6. `cargo build -p forma-kernel --no-default-features && cargo check -p forma-render --features gpu && cargo check -p forma-platform --target wasm32-unknown-unknown && cargo check -p forma-platform --target x86_64-pc-windows-gnu --tests && cargo check -p forma-platform --target aarch64-unknown-linux-ohos`.
7. `cargo run -q -p forma-cli -- arch-lint && cargo run -q -p forma-cli -- codegen-ir --check && cargo run -q -p forma-cli -- codegen-ir --check-widget-catalog`.
8. `bash scripts/check-web-e2e.sh` (verify `target/wasm-size-report.json` `web_slim.pass == true && full_demo.pass == true`).
9. Confirm `find crates/forma-kernel -name '*.rs' | xargs wc -l | tail -n 1` `< 15000` and `wc -m < AGENTS.md` `<= 3000`.
10. Grade **Local/Dual-OS Code Status** separately from **Remote CI / Hardware Closure Status** (`R-CI-01`, `R-GLD-01`, `R-HW-01..04`, `R-W46-01`, `R-OWN-01`).
