# Wave 50 Acceptance Gate Log (`SPEC-V6-03`)

- **Spec:** `docs/sdd/v6/SPEC-V6-03-HARMONYOS-PARITY-SCENEDIRECT-AND-MULTIWINDOW.md`
- **Plan:** `docs/superpowers/plans/2026-12-31-wave-50-harmonyos-parity-scenedirect-and-multiwindow.md`
- **Branch:** `feat/wave50-harmonyos-parity-scenedirect-and-multiwindow`
- **Base Commit:** `cef3d97` (`docs(acceptance): stamp Wave 49 Dual-OS exit gate metrics`)
- **Pre-Stamp HEAD:** `6e10dc1` (14 commits from Tasks 1–7 + Final Review Fix Wave)
  - Task 1 (`R1`, `AC1`, partial `AC2`/`AC3`): `b2d7e71`, `fb910e6` (`ControlSkinSpec::HarmonyDesktop` vs `HarmonyCapsule`, appearance capability probe + `apiLevel`, multi-crease JSON, multi-display `densityPixels` DPI, `onBackPress`; fix round guarded multi-display matching, retry latch, destroy race)
  - Task 2 (`R2`, `AC2`): `ccfb45e`, `4f54de9` (removed unwired `Pc2In1` `UDMF_DRAG_DROP`, added `SAFE_AREA`, wired Axis/Hover/multi-touch/full keymap/`image_rgba` clipboard/UDMF C-API; fix round enforced UDMF NUL/empty validation, output alignment, multi-touch `UNKNOWN` fallback)
  - Task 3 (`R2`, `AC2`/`AC3`): `56da876`, `3f730a7`, `de885d9` (`i18n.System.getSystemLocale()`, `IMEKit`, `OH_ArkUI_AccessibilityProvider`, optional font/CJK feature matrix; fix rounds queued A11y IPC to UI thread, attached IMEKit, scaled cursor px, validated pending locale, marked `NotifyImeCursorRectNative` `[[maybe_unused]]` for `-Werror`)
  - Task 4 (`R3`, `AC2`/`AC3`): `6c2ee57` (replaced global `HostState g_state;` with mutex-protected per-window table, wired `api.node_content_register(&kNodeContentHooks)`, wired native PC window hooks)
  - Task 5 (`R4`, `AC4`, `FG-16`): `3f79361`, `ec2f2bb` (`GpuSurfaceSource::OhosNativeWindow` `wgpu` surface bridge, optional `gpu` feature, renamed mock Vulkan test to `*_dispatch_contract_with_mock_hook`; fix round eagerly validated deferred Vulkan fonts via `forma_render::is_valid_font_bytes` and reset `PresentPlanner` on transient skip)
  - Task 6 (`R5`, `AC5`, `PG-13`): `d2332c9` (registered `harmonyos-pc` & `harmonyos-mobile` in `KNOWN_PLATFORMS` and `tests/goldens/manifest.json` with 24 `PENDING-CI-REMOTE` entries; added conditional `OHOS_NDK_HOME` `.so` build & `<= 2,500,000 B` gate in `.github/workflows/ci.yml`)
  - Task 7 (`R6`, `AC6`/`AC7`, `P2-5`): `425ee10`, `760479b` (`ADR-029-OHOS-PANIC-CONTAINMENT-STRATEGY.md` + fresh local DevEco OHOS SDK unsigned HAP & `.so` matrix measurements + clarified inline `EntryAbility.js` vs `EntryAbility.ets`)
  - Final Review Fix Wave: `6e10dc1` (leaf `g_tsfn_mutex` + `napi_add_env_cleanup_hook` `@since 11` + ABA-safe finalize for `g_a11y_tsfn`, `pending_fold_order_seq` replay ordering, `JsOnDisplayScale` double→float underflow guard, `JsPerformAxAction` UTF-8 length pre-probe, stale `EntryAbility.ets` comment & `Cargo.toml` empirical byte comments)
- **Host OS / Toolchain:** macOS arm64, `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1 (5f94df478 2026-08-27)`
- **Local OHOS SDK (Task 7 + Final):** `/Applications/DevEco-Studio.app/Contents/sdk/default/openharmony/` (`OHOS (dev) clang 15.0.4`, `sysroot`, `llvm-strip`, `es2abc`, `restool`, `app_packing_tool.jar`)
- **Linux Container / Web E2E:** Verified at `6e10dc1` (`localhost/forma-wayland-vm:trixie`, `62 suites, 1805 passed, 0 failed, 3 ignored`; `scripts/check-web-e2e.sh` PASS, `full_demo.total_gz9 = 1,225,791 B`, `web_slim.total_gz9 = 428,089 B`)

## `SPEC-V6-03` AC1–AC7 Tracking Table

| AC | Audit IDs | Criterion | Exact Command | Task / Local Evidence | Closure Status |
| --- | --- | --- | --- | --- | --- |
| **AC1** | `P0-3`, `FG-08`, `PG-01` | `ControlSkinSpec::HarmonyPc != HarmonyMobile` (Standard) and `HighContrast` overrides both | `cargo test -p forma-design -- control_skin harmony` | Final gate (`760479b` / `6e10dc1`): `2 passed; 0 failed` (`forma-design` full `117/0`) | `PASS_LOCAL` |
| **AC2** | `P0-3`, `PG-01` | `Pc2In1` removes unwired `UDMF_DRAG_DROP` (adds `SAFE_AREA`); Axis/Hover/multi-touch/keymap/`image_rgba`/multi-crease/`PcMultiWindowManager` tests pass | `cargo test -p forma-platform -- harmonyos` | Final gate (`760479b` / `6e10dc1`): `52 passed; 0 failed; 0 ignored` | `PASS_LOCAL` |
| **AC3** | `P0-3`, `PG-02` | `node_content_register(` `>= 1` call site, `HostState g_state;` `0` hits, all 6 ArkTS/C++ wiring symbols present | `grep -n "node_content_register(" ...`, `grep -n "HostState g_state;" ...`, `grep -rn "onBackPress\|getAllDisplays\|densityPixels\|getSystemLocale\|IMEKit\|AccessibilityProvider" ...` | Verified on `760479b` / `6e10dc1`: `api.node_content_register(&kNodeContentHooks)` real call site, `HostState g_state;` `ZERO_HITS`, all 6 symbols hit across `EntryAbility.ets` and `forma_xcomponent_napi.cpp`; **`forma_xcomponent_napi.cpp` compiled & linked cleanly under real OHOS NDK `-std=c++17 -nostdlib++ -Wall -Wextra -Werror` (`6e10dc1` `host_so_bytes=167608`, `hap_bytes=2540167`), whereas `es2abc` compiled `scripts/build-ohos-host.sh`'s inline `$WORK_DIR/EntryAbility.js` and `$WORK_DIR/Index.js` stubs (it did NOT typecheck or compile `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets`, which stays `PENDING-CI-OHOS-SDK` / `hvigor` ArkTS compilation)** | `PASS_LOCAL` (`PENDING-CI-OHOS-SDK` for `EntryAbility.ets` `hvigor` compile; `PENDING-HARDWARE-OHOS` for runtime) |
| **AC4** | `P0-3`, `FG-16`, `IC-03`, `PG-03` | `bindings/forma-ohos-napi` tests pass (`-6` retired, `-7`/`-10` frozen); `aarch64-unknown-linux-ohos` checks pass; zero `scene_direct_ok_with_injected_vulkan_hook` hits | `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml`, `cargo check -p forma-platform --target aarch64-unknown-linux-ohos`, `cargo check -p forma-render --features gpu --target aarch64-unknown-linux-ohos`, `grep -rn "scene_direct_ok_with_injected_vulkan_hook" crates/forma-platform/` | Final gate: `forma-ohos-napi` `23/0` + clippy `-D warnings` + fmt clean; both `aarch64-unknown-linux-ohos` checks exit `0`; `scene_direct_ok_with_injected_vulkan_hook` `ZERO_HITS` in `crates/forma-platform/` (`! test -e bindings/forma-ohos-napi/Cargo.lock` cleaned after `cargo test`) | `PASS_LOCAL` |
| **AC5** | `P0-3`, `PG-13` | `manifest.json` registers `harmonyos-pc` & `harmonyos-mobile` + `>= 1` entry each (`PENDING-CI-REMOTE`); `platform-matrix.yml` stays honest `exit 2` without runners | `jq -e ... tests/goldens/manifest.json && actionlint .github/workflows/ci.yml .github/workflows/platform-matrix.yml` | Task 6 (`d2332c9`): `KNOWN_PLATFORMS` + 24 `PENDING-CI-REMOTE` entries (`12` pc + `12` mobile), `actionlint` 0 errors; final gate `jq -e` exited `0` (`true`); `platform-matrix.yml:918,1019` retain honest `exit 2` | `PASS_LOCAL` / `PENDING-CI-REMOTE` / `PENDING-CI-OHOS-SDK` |
| **AC6** | `P2-5`, `ADR-029` | `ADR-029` compares `panic = "unwind"` vs `B-abort` empirical stripped `.so` bytes and enforces `<= 2,500,000 B` | `bash scripts/build-ohos-host.sh --out /tmp/forma-ohos-wave50-final` + SDK `clang`/`llvm-strip` matrix | Task 7 (`d2332c9`) + post-`6e10dc1`: `B-abort = 2,345,232 B` (`-154,768 B` headroom, **PASS**), `panic = "unwind" = 2,908,256 B` (`+408,256 B` OVER), final `host_so_bytes=167608`, `hap_bytes=2540167`, `hap_headroom_3mib=605561` (`exit 0`); `ADR-029` written; `! test -e bindings/forma-ohos-napi/Cargo.lock` | `CLOSED_LOCAL` / `PENDING-CI-OHOS-SDK` (`ubuntu-latest`) |
| **AC7** | Exit Gate | Full workspace gate (`fmt`, `clippy`, `test`, `arch-lint`, `AGENTS.md <= 3,000`, `forma-kernel < 15,000` LOC) + Dual-OS Podman + Web E2E | `cargo fmt --all --check && cargo clippy --workspace --all-targets --all-features -- -D warnings && cargo test --workspace && cargo run -q -p forma-cli -- arch-lint && test $(wc -m < AGENTS.md) -le 3000` | macOS (`760479b` Rust unchanged in `6e10dc1`): `fmt`/`clippy`/`test` (`62 suites, 1846 passed, 0 failed, 3 ignored`), `forma-kernel --no-default-features` OK, `arch-lint` clean (`11` crates, `0` violations, re-run post-`6e10dc1`), `codegen-ir --check` OK, `AGENTS_CHARS=2841`, `KERNEL_LOC=11693`; Podman Linux (`62 suites, 1805 passed, 0 failed, 3 ignored`, `no_std` OK, `arch-lint` clean, default + `linux-wayland,fbdev,gpu` check OK); Web E2E (`6e10dc1`, `full_demo.total_gz9=1,225,791 B <= 1,228,800 B`, `web_slim.total_gz9=428,089 B`, `forma-ts` `20/20`) | `PASS_LOCAL` |

## Empirical DevEco OHOS SDK Build & `.so` Size Matrix (Task 7, `d2332c9`)

> Host has full local DevEco Studio OpenHarmony SDK (`OHOS (dev) clang 15.0.4`, `rustc 1.99.1`, `cargo 1.99.1`). Earlier Task 1–3 notes mentioning missing SDK/headers were superseded by Task 4's discovery and Task 7's real build below. All `/tmp/forma-ohos-*` artifacts and generated `bindings/forma-ohos-napi/Cargo.lock` were cleaned up after measurement.

### Unsigned HAP Build (`bash scripts/build-ohos-host.sh --out /tmp/forma-ohos-wave50-build`, exit `0`)

Note: `libforma_ohos_host.so` compiles `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp` directly with the real OHOS NDK (`-std=c++17 -nostdlib++ -Wall -Wextra -Werror`), whereas `es2abc` compiles `scripts/build-ohos-host.sh`'s inline `$WORK_DIR/EntryAbility.js` and `$WORK_DIR/Index.js` stubs — it does **not** typecheck or compile `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets` (`PENDING-CI-OHOS-SDK` / `hvigor`).

```text
# Task 7 (d2332c9)
OHOS_SLIM_SIZE so_bytes=2345232 host_so_bytes=166560 hap_bytes=2539119 hap_headroom_3mib=606609
libforma_ohos_napi.so stripped: 2345232 / 2500000 B
Built unsigned HAP: /tmp/forma-ohos-wave50-build/entry-unsigned.hap

# Post-final-fix-wave (6e10dc1)
OHOS_SLIM_SIZE so_bytes=2345232 host_so_bytes=167608 hap_bytes=2540167 hap_headroom_3mib=605561
libforma_ohos_napi.so stripped: 2345232 / 2500000 B
Built unsigned HAP: /tmp/forma-ohos-wave50-final/entry-unsigned.hap
```

### Stripped `libforma_ohos_napi.so` Comparison (`aarch64-unknown-linux-ohos`, `--profile release-small`)

| Variant / Feature | Stripped Bytes | vs `2,500,000 B` | vs `default` | `.text` | `DT_NEEDED` / Exports | Result |
| --- | ---: | ---: | ---: | ---: | --- | --- |
| Wave 43 `B-abort` (`ADR-018:60`) | `2,376,664 B` | `-123,336 B` | — | `1,793,032 B` | `[libc.so]` / `25` | Baseline PASS |
| Wave 43 `unwind` (`ADR-018:60`) | `2,961,960 B` | `+461,960 B` | — | `1,859,884 B` | `[libc.so]` / `25` | Baseline OVER |
| **Wave 50 `B-abort` (`default = []`)** | **`2,345,232 B`** | **`-154,768 B`** | `0 B` | `1,755,248 B` | `[libc.so]` (`BIND_NOW`) / `39` | **PASS (retained)** |
| Wave 50 `panic = "unwind"` (`default = []`) | `2,908,256 B` | `+408,256 B` | `+563,024 B` | `1,817,604 B` | `[libc.so]` (`BIND_NOW`) / `39` | **OVER (rejected)** |
| Wave 50 `B-abort` + `--features system-fonts` | `2,348,520 B` | `-151,480 B` | `+3,288 B` | `1,758,184 B` | `[libc.so]` (`BIND_NOW`) / `39` | PASS (opt-in) |
| Wave 50 `B-abort` + `--features latin-only` | `2,976,936 B` | `+476,936 B` | `+631,704 B` | `1,764,796 B` | `[libc.so]` (`BIND_NOW`) / `39` | OVER (external font pack) |
| Wave 50 `B-abort` + `--features cjk-lite` | `6,028,616 B` | `+3,528,616 B` | `+3,683,384 B` | `1,772,316 B` | `[libc.so]` (`BIND_NOW`) / `39` | OVER (external font pack) |
| Wave 50 `B-abort` + `--features full-cjk` | `7,853,400 B` | `+5,353,400 B` | `+5,508,168 B` | `1,774,420 B` | `[libc.so]` (`BIND_NOW`) / `39` | OVER (never in `default`) |
| Wave 50 `B-abort` + `--features gpu` | `2,345,088 B` | `-154,912 B` | `-144 B` | `1,755,068 B` | `[libc.so]` (`BIND_NOW`) / `39` | Compiles; **fat LTO strips `wgpu`** (not wired in `lib.rs`/`capi.rs` yet) |

Note on `panic = "unwind"` ELF sections: `.eh_frame = 351,724 B` (`0x055dec`), `.eh_frame_hdr = 93,900 B` (`0x016ecc`); `.gcc_except_table` row name was not captured by the awk filter after scratch cleanup (see `ADR-029` section-parsing note).

## Final Whole-Branch Gate Stamp (`6e10dc1`)

- `MACOS_FMT`: `PASS` (`cargo fmt --all --check` and `cargo fmt --manifest-path bindings/forma-ohos-napi/Cargo.toml --all --check`)
- `MACOS_CLIPPY`: `PASS` (`cargo clippy --workspace --all-targets --all-features -- -D warnings` and `bindings/forma-ohos-napi --all-targets -- -D warnings`)
- `MACOS_TEST_WORKSPACE`: `PASS` (`MACOS_TEST_SUMMARY: suites=62 passed=1846 failed=0 ignored=3`, plus `forma-ohos-napi` `23 passed; 0 failed`, `forma-kernel --no-default-features` OK)
- `MACOS_ARCH_LINT`: `PASS` (`arch-lint: clean (11 crates checked, 0 violations)`, re-run post-`6e10dc1`)
- `MACOS_CODEGEN_IR`: `PASS` (`codegen-ir --check OK: forma-design parity and Forma-TS IR v2 artifacts match.`)
- `PODMAN_LINUX`: `PASS` (`localhost/forma-wayland-vm:trixie`, `LINUX_TEST_SUMMARY: suites=62 passed=1805 failed=0 ignored=3`, `forma-kernel --no-default-features` OK, `arch-lint: clean (11 crates checked, 0 violations)`, `cargo check` default + `--features "linux-wayland,fbdev,gpu"` OK)
- `WEB_E2E`: `PASS` (`6e10dc1`, `full_demo.total_gz9=1225791` / internal target `1228800` / ceiling `1258291`, headroom `32500 B`; `web_slim.total_gz9=428089` / ceiling `1192755`, headroom `764666 B`; Pass 1/A2/A3/1b/2 + `forma-ts` `20/20` PASS)
- `FINAL_BRANCH_REVIEW`: `PASS` (whole-branch `cef3d97..760479b` -> fix wave `6e10dc1` -> scoped re-review: all 6 findings addressed, 0 Critical/Important open)
- `CORE_CRATES`: `11`
- `KERNEL_LOC`: `11693` (`< 15000`)
- `AGENTS_MD_CHARS`: `2841` (`<= 3000`)
- `NAPI_CARGO_LOCK`: absent (`! test -e bindings/forma-ohos-napi/Cargo.lock`)

## Explicit Pending Remote / Hardware / Deferred Ledger

- **`PENDING-CI-OHOS-SDK` (GitHub-hosted `ubuntu-latest`)**: `.github/workflows/ci.yml:321,375-435` lacks `OHOS_NDK_HOME` on GitHub-hosted runners and skips the `libforma_ohos_napi.so <= 2,500,000 B` cdylib build explicitly (local DevEco SDK build passed in Task 7). Also note Task 6 deferred minor: `ci.yml:376` reads `${OHOS_NDK_HOME:-}` without mapping `vars.OHOS_NDK_HOME`, and `ci.yml:370-372` invokes `rustup target add` imperatively.
- **`PENDING-HARDWARE-OHOS`**: Physical Mate 90 Pro (port `10002`, `com.forma.ohoshost.mobile`) and MateBook Pro `2in1` (port `10003`, `com.forma.ohoshost.pc`) execution, live `VK_OHOS_surface` `wgpu` swapchain presentation (and post-wiring `.so` size re-measurement once `lib.rs`/`capi.rs` invoke `HarmonyosSurface` / `present_vulkan_scene_direct`), `SYSTEM_FLOAT_WINDOW` / `TYPE_DIALOG` behavior, runtime `IMEKit`/`AccessibilityProvider` IPC, `onBackPress` page hook placement, and emulator `--sign-and-test`.
- **`PENDING-CI-REMOTE`**: Self-hosted OHOS runner golden baselines (`24` entries across `harmonyos-pc` and `harmonyos-mobile` in `tests/goldens/manifest.json` remain `PENDING-CI-REMOTE`, tracked independently from Wave 52's 5 non-OHOS remote platforms), `platform-matrix.yml:918,1019` honest `exit 2`, and remote CI uploads/jobs from prior waves.
- **Deferred minor review items from Tasks 1–6**: Tracked verbatim in `.superpowers/sdd/2026-12-31-wave-50-harmonyos-parity-scenedirect-and-multiwindow/progress.md` (no Critical or unaddressed Important findings open across Tasks 1–6).
