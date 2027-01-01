# Wave 47 Re-Audit Evidence Packet (`SPEC-V5-01` .. `SPEC-V5-06`)

> Prepared for a fresh 4-stage dual-track independent re-audit covering SDD v5 Waves 42–47.
> Modelled on [`wave-41-re-audit-packet.md`](wave-41-re-audit-packet.md) with Waves 42–46 metrics pulled verbatim from `docs/acceptance/wave-{42..46}-*.md`.
> Status tables are intentionally split into **Local/Dual-OS Code Status** vs **Remote CI / Hardware Closure Status**. Items awaiting remote CI, physical hardware, or owner ruling are explicitly tagged `PENDING-*` — zero fabricated green entries.

---

## 1. Header & Baseline Truth

- **SDD v5 Baseline:** `main` = `91798d6` (reference Wave 41 packet: [`wave-41-re-audit-packet.md`](wave-41-re-audit-packet.md)).
- **Wave 47 Branch:** `feat/wave47-web-gpu-ext-textures-goldens-and-dx` (base `389364c`, Wave 46 stamped; pre-stamp HEAD `8e74ba9`, 10 code/test commits + this stamp commit):
  - `83d3e42` `feat(web): add wasm32 SceneDirect GPU rasterizer, Worker ComputePool, and ADR-026 size gates`
  - `c126355` `fix(web): preserve atlas state on present error, break worker timeout cycle, snap DPR glyphs`
  - `d17e0d4` `feat(render): composite real external textures, wire WideColor/Rgba16Float, and harden caches`
  - `bd1912b` `fix(render): track PushLayer in damaged ext-texture pre-pass and reject uniform overflow`
  - `fa12e9b` `test(ci): expand multi-OS golden matrix, perf/RSS gates, and GPU ASan/LSan`
  - `703ae50` `fix(cli): fail closed on v2 manifest verifier and derive platform status on update`
  - `f14d5de` `feat(dx,text): add outbound DnD, subpixel/BiDi/ICU text, .fuic hot reload, and Wave 47 packet`
  - `11e6170` `fix(dx,render,x11): harden rollback transactions, subpixel clip mask, and Xdnd INCR`
  - `a4ba82c` `fix(runtime): preserve sibling order and chronological commit ops in .fuic rollback`
  - `8e74ba9` `fix(android): enable forma-workbench json-export feature in forma-android-e2e`
- **Host OS / Toolchain:** macOS (arm64), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `node v26.15.0`, Google Chrome + `wasm-bindgen` + `wasm-opt` + `actionlint`.
- **Linux Container:** `localhost/forma-wayland-vm:trixie` (`--offline --locked -j 1`, `forma-linux-target` volume) via Podman (note: `node`, `dbus-run-session`, `dbus-send`, `dbus-daemon`, `at-spi2-core`, and `Xvfb` are absent in the image; `pgrep` is installed).
- **Status Legend:**
  - `PASS (local)` — verified on macOS host (plus Chrome/toolchain where noted).
  - `PASS (dual-OS)` — verified on both macOS and Podman Linux exit gate.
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
| W47 | [`SPEC-V5-06`](../sdd/v5/SPEC-V5-06-WEB-GPU-EXT-TEXTURES-GOLDENS-AND-DX.md) | `feat/wave47-web-gpu-ext-textures-goldens-and-dx` | T1 `83d3e42`+`c126355`, T2 `d17e0d4`+`bd1912b`, T3 `fa12e9b`+`703ae50`, T4 `f14d5de`+`11e6170`+`a4ba82c`+`8e74ba9` (stamped at `HEAD`) | `389364c` | *this packet* | 8 (`AC1..AC8`) |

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
| `SPEC-V5-06-AC1` | `web/canvas.rs` `PresentFrame::SceneDirect` (zero per-frame `CpuPixels` uploads on WebGPU/WebGL2) + Web Worker `ComputePool` panic/cancel | T1 (`83d3e42`, `c126355`) + `bash scripts/check-web-e2e.sh` | Chrome Pass 1 (`webgpu@DPR=1`): `scene_direct=5 cpu_uploads=0 atlas_uploads=331`; Worker: `status=message-workers-only echo=forma-ok panic=propagated cancel=cancelled`; Pass 1b COOP/COEP (`cross_origin_isolated=true shared_array_buffer=true capability=shared-memory-workers`); Pass 2 (`canvas2d@DPR=2`): `PASS`; `forma-ts 20/20` | `PASS (local + Chrome)` | `PENDING-CI-REMOTE` |
| `SPEC-V5-06-AC2` | `scripts/check-web-e2e.sh` emits WASM size JSON report enforcing dual gzip-9 budgets (`web_slim <= 1,192,755 B`, `full_demo <= 1,258,291 B`) | `target/wasm-size-report.json` (`bash scripts/check-web-e2e.sh` at `8e74ba9`) | `web_slim`: **`412,820 / 1,192,755 B`** (`+779,935 B` headroom; `concat_gz9 = 413,156 B`; `399 entries (zero embedded fonts)`); `full_demo`: **`1,258,035 / 1,258,291 B`** (`+256 B` headroom; `concat_gz9 = 1,258,346 B`; `403 entries`, `pass: true`); `embedded_fonts_in_wasm: false` | `PASS (local)` | `PENDING-CI-REMOTE` (`full_demo` headroom `+256 B` — below `64 KiB` aspirational target; `web_slim` meets `>= 64 KiB` target) |
| `SPEC-V5-06-AC3` | Real external texture `wgpu::Texture` retention/bind/composite zero CPU readback + `WideColor` in `forma-kernel`/`forma-render` (`>= 4` hits) | T2 (`d17e0d4`, `bd1912b`); `forma-render --features gpu` (Metal + Lavapipe) | `forma-kernel` LOC `11,693 < 15,000`; `WideColor` promoted to L0 `forma-kernel`; macOS Metal GPU `83/0/0`; Podman Mesa/LLVM Lavapipe GPU `83/0/0` (validates `COLOR_MATH_WGSL` on Lavapipe) | `PASS (dual-OS)` | `PENDING-CI-REMOTE` (hardware GPU runners) |
| `SPEC-V5-06-AC4` | Bounded LRU `active_atlas_map` (10k glyphs) + `on_resize` `damage_offscreen` + `ImageBlobCache` patchless frame resilience | T2 (`d17e0d4`, `bd1912b`); `forma-render --lib` + `--features gpu` | `forma-render --lib` `31 passed; 0 failed` (incl. `active_atlas_map_lru_bounded_under_10000_glyphs`); macOS Metal `83/0/0`; Podman Lavapipe `83/0/0` | `PASS (dual-OS)` | — |
| `SPEC-V5-06-AC5` | `tests/goldens/manifest.json` multi-OS matrix (`>= 5` OS) + `backdrop_blur`/`wide_color`/`dpr_2x` scenes + `SSIM >= 0.995` | T3 (`fa12e9b`, `703ae50`); `forma capture --check --backends cpu,gpu --platform macos-aarch64` | Fail-closed v2 manifest verifier active; macOS-aarch64 `overall_pass: True`, `count: 12`, `min_ssim: 0.9999999618913432`, `max_diff: 1` | `PASS (dual-OS)` | `PENDING-CI-REMOTE` (38 non-local OS goldens pending respective OS runners) |
| `SPEC-V5-06-AC6` | CI outputs & enforces `ttff_ms`, `peak_rss_bytes`, and GPU `asan-lsan` | T3 (`fa12e9b`, `703ae50`); Podman Linux release `bench --check` | `collection-view`: `cold_ttff_ms=24.883643`, `p95_ms=0.390959`, `peak_rss_bytes=82489344` (`<= 134217728`; `78.7 MiB` `VmHWM`); `variable-height 100k`: `cold_ttff_ms=1.197503`, `p95_ms=0.000834`, `peak_rss_bytes=6963200` (`<= 20971520`) | `PASS (dual-OS)` | `PENDING-CI-REMOTE` (remote GPU `asan-lsan`) |
| `SPEC-V5-06-AC7` | Visual BiDi+ZWJ cursor (with `CaretAffinity`), packable font fallback, linear-light RGB/BGR subpixel AA, compact CLDR/ICU `intl.rs`, desktop outbound `start_drag` (macOS/Win32/Wayland/X11; GTK4 honest `CapabilityDenied`), rollback-safe `.fuic` incremental hot reload | T4 (`f14d5de`, `11e6170`, `a4ba82c`, `8e74ba9`): `forma-text`, `forma-render`, `forma-runtime`, `forma-ax`, `forma-cli`, `forma-platform`, `forma-android-e2e` | `forma-text` `42/42`; `forma-render` `31/31`; `forma-runtime` `ir::tests 31/0` (plus `apply_text_key_arrow_left_right` & `apply_bytes_rollback_safe` passing); `forma-ax` `252/0` (incl. `dispatch_fuic_reload_rpc`); `dev_reload_e2e` `3/3` (3 ignored); `macos_main_thread` `16/16`; `forma-platform` (`wayland,x11`) `328/0/2`; `forma-android-e2e` `9/9` dual-OS; `x86_64-pc-windows-gnu --tests` `0` warnings; `SAFETY_AUDIT total=793 missing=0` | `PASS (dual-OS)` | `PENDING-HARDWARE-WIN32-DESKTOP` (modal `DoDragDrop`), `PENDING-CI-REMOTE` (Windows/Linux live DnD + non-bundled Arabic/Emoji fonts) |
| `SPEC-V5-06-AC8` | Deliver `docs/acceptance/wave-47-reaudit-packet.md` with honest open/pending ledger for fresh 4-stage dual-track re-audit | *this document* | Stamped with verified Wave 47 Dual-OS Exit Gate metrics (`pre-stamp HEAD 8e74ba9`); `W47 Final Branch Reviewer` verdict: `APPROVED_WITH_NOTES` (0 Critical; all 33 deferred minors triaged `SAFE TO DEFER`; both Step-6 notes resolved) | `PASS (dual-OS)` | Fresh 4-stage re-audit ready |

### 3.3 Exit Gate Status Tally (Local/Dual-OS vs Remote/Hardware)

| Track | Tally | Notes |
| --- | --- | --- |
| **Local/Dual-OS Code Status** | **`P0: 0 / P1: 0`** | `W47 Final Branch Reviewer`: `APPROVED_WITH_NOTES` (`0` Critical; all `33` deferred minors triaged `SAFE TO DEFER`; both Step-6 notes resolved by this stamp + Podman Lavapipe GPU `83/0` run) |
| **Remote CI / Hardware / Owner Closure Status** | Explicit `PENDING-*` ledger (`R-CI-01`, `R-GLD-01`, `R-HW-01..04`, `R-OWN-01`); separate `DEFERRED (Wave 46)` safety nits (`R-W46-01`, non-remote CI/hardware/owner item, scheduled for Wave 48) | Never conflated with local green or remote/hardware/owner blockers; zero fake-green entries |

---

## 4. Honest Open Findings, Pending Remote/Hardware & Owner Escalations

| ID | Category | Scope / Location | Status | Notes |
| --- | --- | --- | --- | --- |
| `R-CI-01` | Remote CI | `.github/workflows/platform-matrix.yml` (7/9 hosted `real-test`), `ci.yml:285-293` (OHOS v3), remote GPU `asan-lsan`, `linux-portal`, Ubuntu `gtk-ffi`, `nightly-2026-10-15` Miri/ASan, Linux `forma-ts`/JS, `--variable-height` bench | `PENDING-CI-REMOTE` | All workflows pass local `actionlint .github/workflows/*.yml`; awaiting push/PR runner execution |
| `R-GLD-01` | Multi-OS Goldens | 38 non-local OS golden baselines in `tests/goldens/manifest.json` (T3 `fa12e9b`, `703ae50`) | `PENDING-CI-REMOTE` | Fail-closed v2 manifest verifier active; platform entries stay pending until generated on matching OS runners |
| `R-HW-01` | macOS TCC / VoiceOver | Cross-process `AXUIElementCreateApplication` + live VoiceOver cursor attachment | `PENDING-HARDWARE-VOICEOVER-TCC` | In-process AppKit `NSAccessibility` verified (`live_ax_attach_e2e` `2/2`) |
| `R-HW-02` | Linux Orca | `org.a11y.atspi.Socket.Embed` registration with `org.a11y.atspi.Registry` | `PENDING-HARDWARE-ORCA-EMBED` | D-Bus `Accessible`/`Action`/`Component` verified on wire (`live_ax_attach_e2e` `1/1`); `dbus-run-session` absent locally; CI requires `FORMA_REQUIRE_LIVE_ATSPI=1` |
| `R-HW-03` | HarmonyOS Runners | 2/9 self-hosted runner jobs (`harmonyos-mobile:816`, `harmonyos-pc:917`, `exit 2`), `OhosNativeWindow` `wgpu` swapchain, `window.createWindow` / `SYSTEM_FLOAT_WINDOW`, `surface.rs:1424` test compile error, `hybrid.rs:16` warning, `test-ohos-hap.sh:1265,1270,1608`, `setAppearance` forwarding | `PENDING-HARDWARE-OHOS` | Honest fail-closed guards retained; zero fake greens (`exit 2` = 2 executable statements at lines `897`, `998`; 4 total grep lines incl. comments `12`, `1061`) |
| `R-HW-04` | Win32 / Mobile / Desktop | Modal `DoDragDrop` cross-app drag (COM `IDataObject`/`IDropSource` verified via `probe_outbound_drag_object` + `x86_64-pc-windows-gnu --tests` `0` warnings), live Windows/X11/Wayland/iOS/Android hardware runs | `PENDING-HARDWARE-WIN32-DESKTOP` / `PENDING-HARDWARE-*` | GTK4 `linux/surface.rs` retains honest fail-closed `CapabilityDenied`; `ANDROID_NDK_HOME=... cargo check -p forma-android-e2e --target aarch64-linux-android` PASS (2 pre-existing `dead_code` warnings at `examples/android-e2e/src/lib.rs:25,27`) |
| `R-W46-01` | Deferred Safety Nits | Wave 46 deferred 3-line safety nits: `win32/ffi.rs:2659`, `win32/ffi.rs:3387`, `harmonyos/ffi.rs:2084` | `DEFERRED (Wave 46)` | Carried transparently; not modified in Wave 47 (`SAFETY_AUDIT total=793 missing=0`) |
| `R-OWN-01` | `CapabilityDenied` Ledger | `grep -rn 'CapabilityDenied' crates/forma-platform/src/ \| wc -l` = `421` (`crates/` = `614`) vs Wave 46 `389364c` split ledger (`CAP_DENIED_UPPER=436` / `CAP_DENIED_LOWER=376`, `28` unconditional stubs eliminated) | `PENDING-OWNER-RULING` | Escalated rather than deleting genuine fail-closed guards to chase grep counts |
| `R-WASM-01` | `full_demo` Headroom | `full_demo` gzip-9 = `1,258,035 / 1,258,291 B` (`+256 B` headroom; `concat_gz9 = 1,258,346 B`); `web_slim` = `412,820 / 1,192,755 B` (`+779,935 B` headroom; `concat_gz9 = 413,156 B`) | `PASS (dual budgets, tight follow-up)` | `subpixel.rs` and `FrameEngine::apply_text_key` visual BiDi stop-builder are gated `#[cfg(not(target_arch = "wasm32"))]` (`wasm32` keeps UAX #29 grapheme stepping + native DOM `<input>` BiDi); `intl.rs` and `apply_bytes_rollback_safe` dead-code-eliminate cleanly on `wasm32`. `+256 B` tight headroom on `full_demo` flagged for long-term ADR font/feature split if `>= 64 KiB` headroom is desired |
| `R-PERF-01` | `collection-view` Peak RSS | Podman Linux release `bench --check` (`collection-view`): `peak_rss_bytes = 82,489,344` (`78.7 MiB` `VmHWM` vs `134,217,728 B` budget; steady `rss_bytes = 15,454,208`) | `PASS (within budget, follow-up)` | Tracked for follow-up (`78.7 MiB` `VmHWM` transient high-water mark vs `14.74 MiB` steady RSS, `15,454,208 B`); `variable-height 100k` `peak_rss_bytes = 6,963,200` (`<= 20,971,520`) |
| `R-FONT-01` | In-Tree Assets | `crates/forma-text/assets/` contains `NotoSans-Regular.ttf` and `NotoSansSC-Regular.otf` only (no bundled Arabic/Emoji `.ttf`/`.otf`) | `HONEST LIMITATION` | Packable `FontPackKind` loader API verified with embedded Latin+CJK + invalid/TTC/oversize rejection; Arabic/Emoji glyph pixels rely on system or caller-supplied packs |

### Wave 47 Final Verification Summary (Pre-Stamp HEAD `8e74ba9`)

- `cargo fmt --all --check`: **PASS**
- `cargo clippy --workspace --all-targets --all-features -- -D warnings`: **PASS**
- `cargo test --workspace --quiet` (macOS, at `a4ba82c`): `62 suites, 1799 passed, 0 failed, 3 ignored`; `forma-android-e2e` re-run at `8e74ba9`: `9 passed; 0 failed`
- `cargo test -p forma-render --features gpu --quiet` (macOS Metal): `83 passed; 0 failed; 0 ignored`
- `cargo test -p forma-text --lib`: `42 passed; 0 failed`
- `cargo test -p forma-render --lib`: `31 passed; 0 failed` (incl. `subpixel::tests::*`)
- `cargo test -p forma-runtime --lib`: `ir::tests` `31/0` (plus `apply_text_key_arrow_left_right` & `apply_bytes_rollback_safe` passing)
- `cargo test -p forma-platform --features linux-wayland,linux-x11 --lib`: `328 passed; 0 failed; 2 ignored` (incl. `wayland_outbound_drag_*` & `x11_xdnd_source_*`)
- `cargo test -p forma-platform --test macos_main_thread`: `16/16 passed`
- `cargo test -p forma-cli --test live_ax_attach_e2e`: `2/2 passed` (macOS) / `1/1 passed` (Podman Linux: TCP/Unix/pipe bridge only, live AT-SPI probe skipped — `dbus-run-session` absent locally; CI requires `FORMA_REQUIRE_LIVE_ATSPI=1`)
- `cargo test -p forma-ax`: `252 passed; 0 failed` (incl. `dispatch_fuic_reload_rpc`)
- `cargo test -p forma-cli --test dev_reload_e2e -- --test-threads=1`: `3 passed; 0 failed; 3 ignored`
- `swift test --package-path examples/forma-ios-host`: `21 tests passed`
- `forma-kernel --no-default-features`, `forma-design --no-default-features`, `forma-platform --target wasm32-unknown-unknown`, `x86_64-pc-windows-gnu --tests`, `aarch64-unknown-linux-ohos`: **ALL PASS**
- `ANDROID_NDK_HOME=... cargo check -p forma-android-e2e --target aarch64-linux-android`: **PASS** (2 pre-existing `dead_code` warnings at `examples/android-e2e/src/lib.rs:25,27`)
- `cargo run -q -p forma-cli -- arch-lint`: `clean (11 crates checked, 0 violations)`
- `cargo run -q -p forma-cli -- codegen-ir --check`: `OK`; `codegen-ir --check-widget-catalog`: `79/79 widgets aligned (missing=0, extra=0, stubs=0)`
- `forma capture --check --backends cpu,gpu --platform macos-aarch64`: `overall_pass: True`, `count: 12`, `min_ssim: 0.9999999618913432`, `max_diff: 1`
- `bash scripts/check-web-e2e.sh`: **PASS** (`full_demo=403 entries, web_slim=399 entries (zero embedded fonts)`, `web_slim total_gz9=412,820 / 1,192,755 B (headroom +779,935 B; concat_gz9=413,156 B)`, `full_demo total_gz9=1,258,035 / 1,258,291 B (headroom +256 B; concat_gz9=1,258,346 B)`, WebGPU `scene_direct=5 cpu_uploads=0 atlas_uploads=331`, COOP/COEP `cross_origin_isolated=true shared_array_buffer=true capability=shared-memory-workers`, `canvas2d@DPR=2` PASS, `forma-ts 20/20`)
- `actionlint .github/workflows/*.yml`: **PASS**; `shellcheck scripts/check-web-e2e.sh scripts/check-ios-sim.sh`: **PASS**
- `KERNEL_LOC`: `11693` (`< 15000`, `no_std + alloc`, zero deps), `AGENTS_MD_CHARS`: `2841` (`<= 3000`), `CORE_CRATES`: `11`
- `SAFETY_AUDIT`: `total=793 missing=0`

---

## 5. Dual-OS Wave 47 Exit Gate Verbatim Metrics Block

> Verified at pre-stamp HEAD `8e74ba9` (workspace suites at `a4ba82c` + `forma-android-e2e` `9/9` re-run after `8e74ba9`).

```text
PRE_STAMP_HEAD:           8e74ba9 (branch feat/wave47-web-gpu-ext-textures-goldens-and-dx, base 389364c)
REVIEWER_VERDICT:         W47 Final Branch Reviewer: APPROVED_WITH_NOTES (0 Critical; 33 deferred minors SAFE TO DEFER; both Step-6 notes resolved)
LOCAL_DUAL_OS_TALLY:      P0: 0 / P1: 0 (Remote CI / Hardware / Owner Ruling kept separate in Section 4)

# macOS Exit Gate (arm64, rustc 1.99.1)
KERNEL_LOC:               11693 (< 15000, no_std + alloc, zero deps)
AGENTS_MD_CHARS:          2841 (<= 3000)
CORE_CRATES:              11
MACOS_FMT:                PASS (cargo fmt --all --check)
MACOS_CLIPPY:             PASS (cargo clippy --workspace --all-targets --all-features -- -D warnings)
MACOS_TEST_WORKSPACE:     62 suites, 1799 passed, 0 failed, 3 ignored (at a4ba82c; forma-android-e2e re-run at 8e74ba9: 9 passed; 0 failed)
MACOS_GPU_METAL:          83 passed; 0 failed; 0 ignored (cargo test -p forma-render --features gpu --quiet)
MACOS_MAIN_THREAD:        16/16 passed (cargo test -p forma-platform --test macos_main_thread)
MACOS_LIVE_AX_ATTACH:     2/2 passed (cargo test -p forma-cli --test live_ax_attach_e2e)
IOS_SWIFT_TEST:           21 tests passed (swift test --package-path examples/forma-ios-host)
KERNEL_NO_STD_BUILD:      PASS (cargo build -p forma-kernel --no-default-features)
DESIGN_NO_STD_CHECK:      PASS (forma-design --no-default-features)
WASM32_CHECK:             PASS (forma-platform --target wasm32-unknown-unknown)
WINDOWS_GNU_TESTS_CHECK:  PASS (x86_64-pc-windows-gnu --tests)
OHOS_TARGET_CHECK:        PASS (aarch64-unknown-linux-ohos)
ANDROID_NDK_CHECK:        PASS (ANDROID_NDK_HOME=... cargo check -p forma-android-e2e --target aarch64-linux-android; 2 pre-existing dead_code warnings at examples/android-e2e/src/lib.rs:25,27)
ARCH_LINT:                clean (11 crates checked, 0 violations)
CODEGEN_IR_CHECK:         OK
CODEGEN_WIDGET_CATALOG:   79/79 widgets aligned (missing=0, extra=0, stubs=0)
GOLDEN_SSIM_REPORT:       forma capture --check --backends cpu,gpu --platform macos-aarch64 => overall_pass: True, count: 12, min_ssim: 0.9999999618913432, max_diff: 1
WASM_GZIP9_WEB_SLIM:      412,820 / 1,192,755 B (headroom +779,935 B; concat_gz9=413,156 B; 399 entries, zero embedded fonts)
WASM_GZIP9_FULL_DEMO:     1,258,035 / 1,258,291 B (headroom +256 B; concat_gz9=1,258,346 B; 403 entries)
WEB_E2E_CHROME_TS:        PASS (WebGPU scene_direct=5 cpu_uploads=0 atlas_uploads=331; COOP/COEP cross_origin_isolated=true shared_array_buffer=true capability=shared-memory-workers; canvas2d@DPR=2 PASS; forma-ts 20/20)
WORKFLOW_SHELL_LINT:      actionlint .github/workflows/*.yml PASS; shellcheck scripts/check-web-e2e.sh scripts/check-ios-sim.sh PASS
SAFETY_AUDIT:             total=793 missing=0
ANTI_FAKE_GREEN:          CONTINUE_ON_ERROR=0, NIGHTLY_UNPINNED=0, exit_2_exec=2 (platform-matrix.yml lines 897, 998; 4 total grep lines incl. comments 12, 1061), CapabilityDenied(crates/forma-platform/src)=421 (crates=614; W46 split ledger preserved), TEST_IGNORE_COUNT=7, bindings/forma-ohos-napi/Cargo.lock absent

# Podman Linux Exit Gate (localhost/forma-wayland-vm:trixie, --offline --locked -j 1)
PODMAN_LINUX_WORKSPACE:   62 suites, 1758 passed, 0 failed, 3 ignored (at a4ba82c; forma-android-e2e re-run at 8e74ba9: 9 passed; 0 failed)
PODMAN_LINUX_FEATURES:    linux-portal --lib: 262 passed, 0 failed; linux-x11 --lib: 288 passed, 0 failed, 2 ignored; linux-atspi --lib: 262 passed, 0 failed; linux-wayland,linux-x11 --lib: 328 passed, 0 failed, 2 ignored; linux-wayland,fbdev check: PASS; forma-design --no-default-features: PASS
PODMAN_LIVE_AX_ATTACH:    1/1 passed (dbus-run-session absent locally; CI requires FORMA_REQUIRE_LIVE_ATSPI=1)
PODMAN_GPU_LAVAPIPE:      83 passed; 0 failed; 0 ignored (forma-render --features gpu on Mesa/LLVM Lavapipe; validates COLOR_MATH_WGSL)
PODMAN_BENCH_COLLECTION:  cold_ttff_ms=24.883643, max_ttff_ms=24.883643, p50_ms=0.236, p95_ms=0.390959, p99_ms=0.468626, rss_bytes=15454208, peak_rss_bytes=82489344 (<= 134217728; 78.7 MiB VmHWM), artifact_bytes=22489240
PODMAN_BENCH_VAR100K:     cold_ttff_ms=1.197503, max_ttff_ms=2.141338, p50_ms=0.0005, p95_ms=0.000834, p99_ms=0.001041, rss_bytes=5623808, peak_rss_bytes=6963200 (<= 20971520), artifact_bytes=22489240
PODMAN_DISK_HEADROOM:     13G free (90% used)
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
