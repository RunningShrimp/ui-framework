# Wave 43 Acceptance Gate Log (`SPEC-V5-02`)

- **Spec:** `docs/sdd/v5/SPEC-V5-02-HARMONYOS-ABI-V3-AND-SCENEDIRECT.md`
- **Branch:** `feat/wave43-harmonyos-abi-v3-and-scenedirect`
- **Base Commit (`git rev-parse --short HEAD` at branch start):** `4564007` (`docs(acceptance): stamp Wave 42 dual-OS exit gate metrics`)
  - Task 1: `429598c` (`feat(ohos): bump C-ABI to v3 with appearance, rich a11y/IME, and NodeContent hooks`)
  - Task 2: `d70349c` (`feat(ohos): route SceneDirect through OH_Vulkan probe with honest CPU fallback`)
  - Task 3: `eacf362` (`fix(ohos): establish real FFI panic boundary within 2.5 MB stripped size budget`)
  - Task 4: `c1f9608` (`feat(ohos-pc): add multi-window createWindow contract and Wave 43 gate log`)
- **Host OS / Toolchain:** macOS (arm64), `rustc 1.99.1 (58cf8f9c3 2026-10-13)`
- **Linux Container:** `localhost/forma-wayland-vm:trixie` (`--offline --locked -j 1`) via Podman
- **Search Tool Note:** `rg` (ripgrep) is not installed on the local macOS host; `git grep -n` / `grep -rnE` were used as local equivalents.

## `SPEC-V5-02` AC1–AC6 Tracking Table

| AC | Criterion | Evidence / Commit | Task 4 Local Status | Final Dual-OS / Hardware Status |
| --- | --- | --- | --- | --- |
| **AC1** | `forma_ohos_abi_version() == 3`, version `2` rejected with `FORMA_OHOS_ERR_ABI_MISMATCH = -10`, zero `NEEDS-ABI-V3` hits | Task 1 (`429598c`): `capi_exports_abi_version_three_and_rejects_v2` PASS (`17/17` in `forma-ohos-napi`); `! git grep -n 'NEEDS-ABI-V3' crates/forma-platform/src/harmonyos/ bindings/forma-ohos-napi/` -> `NEEDS_ABI_V3_CLEAN` | **PASS** (verified locally) | **PASS** (Dual-OS: macOS `1,707 passed`, `forma-ohos-napi` `18/18`, `NEEDS-ABI-V3` 0 hits; Podman Linux `1,666 passed`) |
| **AC2** | `forma_ohos_session_get_ax_snapshot_v3` round-trip (`live_region`, `relations`, `agent_actions`, `states` bits `0..=13`) and IME v3 validation | Task 1 (`429598c`): `capi_get_ax_snapshot_v3_handles_null_short_buf_and_roundtrips_rich_fields`, `capi_ime_commit_v3_validates_utf8_sentinels_and_updates_caret_selection`, `ime_commit_v3_validates_byte_boundaries_and_sentinels` PASS | **PASS** (from `429598c`) | **PASS** (Dual-OS: macOS `1,707 passed`, `forma-ohos-napi` `18/18`; Podman Linux `1,666 passed`) |
| **AC3** | `SceneDirect` probe-driven dispatch accepted when Vulkan probe succeeds; honest CPU fallback when unavailable | Task 2 (`d70349c`): `stage.rs` 5 cross-platform TDD tests verified in the macOS `32/32` `forma-platform --lib harmonyos` run; the 3 `#[cfg(all(test, target_os = "linux", target_env = "ohos"))]` `surface.rs` tests are **written but uncompiled/unrun on OHOS** until pre-existing `surface.rs:1424` (`OhosFormFactor -> HarmonyFormFactor`) is fixed. Spec updated honestly: `OhosNativeWindow` `wgpu` swapchain is not yet implemented (`crates/forma-render/src/gpu_window.rs:1070-1076`, `bindings/forma-ohos-napi` uses `features = ["cpu"]`). | **PASS** (dispatch contract) | **PASS** (Dual-OS `stage.rs` dispatch contract: macOS `32/32`, `1,707 passed`; Podman Linux `1,666 passed`); `PENDING-HARDWARE-OHOS` (swapchain & 3 `surface.rs` OHOS tests blocked on `surface.rs:1424`) |
| **AC4** | Panic boundary decision (`unwind` vs `abort`) with stripped `libforma_ohos_napi.so <= 2,500,000 B` | Task 3 (`eacf362`): **Branch B (`abort`)** selected empirically — `unwind` was `2,961,960 B` (`+461,960 B` OVER budget); `abort` is `2,376,664 B` (`123,336 B` headroom). Zero `catch_unwind`/`AssertUnwindSafe`/`ERR_PANIC` in `bindings/forma-ohos-napi/src/`; `clippy::panic = "deny"`; `18/18` `forma-ohos-napi` tests PASS; `25` exported symbols (`-6` retired). | **PASS** (from `eacf362`) | **PASS** (Dual-OS: `forma-ohos-napi` `18 passed; 0 failed` + clippy `-D warnings` PASS; macOS `1,707 passed`; Podman Linux `1,666 passed`) |
| **AC5** | `EntryAbility.ets` (and synced `scripts/build-ohos-host.sh` `EntryAbility.js`) contain `window.createWindow`; `harmonyos::desktop_2in1` verifies PC multi-window create/close and `Mobile` rejection | Task 4 (`c1f9608`): `cargo test -p forma-platform harmonyos::desktop_2in1` -> `5 passed; 0 failed` (preserving both `scripts/test-ohos-hap.sh:1037-1038` test names verbatim); `grep -q 'window.createWindow' EntryAbility.ets` PASS; `scripts/build-ohos-host.sh` `EntryAbility.js` contains `window.createWindow` and compiles with `es2abc --module --target-api-version 12` (`446` lines, `16,304 B` `.abc`). | **PASS** (local) | **PASS** (Dual-OS contract & `window.createWindow` present: macOS `1,707 passed`; Podman Linux `1,666 passed`); `PENDING-HARDWARE-OHOS` (runtime `createWindow`) |
| **AC6** | Dual-OS Wave Exit Gate + `aarch64-unknown-linux-ohos` cross-compile + `arch-lint` + `codegen-ir --check` + `AGENTS.md <= 3000` chars + `forma-kernel < 15000` LOC | Local metrics measured in Task 4 (`c1f9608`) and verified in Dual-OS Exit Gate: `AGENTS.md` = `2,841 <= 3,000` chars; `forma-kernel` = `11,143 < 15,000` LOC; `aarch64-unknown-linux-ohos`, `x86_64-pc-windows-gnu`, `wasm32` checks PASS; `forma-kernel --no-default-features` build PASS; `arch-lint` `clean (11 crates checked, 0 violations)`; `codegen-ir --check` `OK`; `SAFETY_AUDIT` `total_prod_unsafe=523 missing=0`. | **PASS** (Dual-OS Exit Gate stamped) | **PASS** (Dual-OS Exit Gate stamped below); `PENDING-CI-REMOTE` |

## Task 3 Empirical `.so` Size Comparison (`HEAD` `d70349c` -> `eacf362`)

Prior pre-ABI-v3 baseline on disk: `2,368,400 B`.

| Metric | Branch A (`panic = "unwind"`, rejected) | Branch B (`panic = "abort"`, retained) | Delta (A − B) |
| --- | ---: | ---: | ---: |
| Stripped `libforma_ohos_napi.so` | `2,961,960 B` (`+461,960 B` OVER `2,500,000 B`) | **`2,376,664 B`** (`123,336 B` headroom) | `+585,296 B` |
| `.eh_frame` | `364,268 B` (`0x58eec`) | absent (`0 B`) | `+364,268 B` |
| `.eh_frame_hdr` | `97,388 B` (`0x17c6c`) | absent (`0 B`) | `+97,388 B` |
| `.gcc_except_table` | `55,180 B` (`0xd78c`) | absent (`0 B`) | `+55,180 B` |
| `.text` | `1,859,884 B` (`0x1c612c`) | `1,793,032 B` (`0x1b5c08`) | `+66,852 B` |
| `DT_NEEDED` | `[libc.so]` (`BIND_NOW`) | `[libc.so]` (`BIND_NOW`) | unchanged |
| Exported symbols | `25` | `25` | `0` |

*Honest runtime guarantee:* `bindings/forma-ohos-napi` enforces `clippy::{unwrap_used,expect_used,panic} = "deny"` and removed all 24 dead `catch_unwind` wrappers (`ERR_PANIC = -6` retired). Transitive dependencies (`std`/OOM, `parley`, `vello_cpu`, etc.) are not proven panic-free and abort cleanly under `panic = "abort"`. Unsigned HAP output from Task 3: `ohos_so=2,376,664 B`, `host_so=35,376 B`, `hap=2,431,235 B` (`hap_headroom_3mib=714,493 B`).

## `PENDING-HARDWARE-OHOS` & Carry-Over Caveats

1. **`ohos.permission.SYSTEM_FLOAT_WINDOW` / `BusinessError 201` (`PENDING-HARDWARE-OHOS`):** Both `window.createWindow` overloads in the HarmonyOS SDK (`@ohos.window.d.ts:1921-1925,1954-1958`) declare `@permission ohos.permission.SYSTEM_FLOAT_WINDOW [since 12]` and `@throws { BusinessError } 201`, not only `TYPE_FLOAT`. Neither `module.json5` nor `scripts/build-ohos-host.sh` `module.json` declares `SYSTEM_FLOAT_WINDOW`; verify on a 2in1 device/emulator whether `TYPE_DIALOG` (`16`) succeeds without that permission or returns `BusinessError 201`.
2. **Single global `HostState g_state` (`PENDING-HARDWARE-OHOS`):** `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp:156` holds a single global `HostState g_state`. Secondary child windows invoking `child.setUIContent('pages/Index')` do not yet have per-window XComponent C++ surface routing; this is marked in both `EntryAbility.ets` and `scripts/build-ohos-host.sh`.
3. **`OhosNativeWindow` `wgpu` swapchain (`PENDING-HARDWARE-OHOS`, from Task 2):** Production `ffi::vulkan_scene_direct_ready()` returns `false` and `ffi::present_vulkan_scene_direct` returns `FormaError::CapabilityDenied` until `crates/forma-render/src/gpu_window.rs:1070-1076` implements `GpuSurfaceSource::OhosNativeWindow` and `bindings/forma-ohos-napi` enables GPU.
4. **Pre-existing OHOS test compile error (from Task 2, out of scope):** `crates/forma-platform/src/harmonyos/surface.rs:1424` (`harmonyos_mobile_and_pc_deny_cursor_honestly`) references undeclared `OhosFormFactor::Pc2In1` instead of `HarmonyFormFactor::Pc2In1`, blocking `cargo check -p forma-platform --target aarch64-unknown-linux-ohos --tests --no-default-features --features cpu`.
5. **Pre-existing OHOS lib warning (Tasks 1–4, out of scope):** `crates/forma-platform/src/harmonyos/hybrid.rs:16` emits `warning: unused import: forma_runtime::capability_denied` on `aarch64-unknown-linux-ohos`.
6. **`EntryAbility.ets` `setAppearance` forwarding status (hand-off from Task 1):** `forma_xcomponent_napi.cpp:1917` and `types/libforma_ohos_host/index.d.ts:4` expose `formaHost.setAppearance(isPc, dark, contrastMode, reducedMotion)`, whereas `EntryAbility.ets` / `EntryAbility.js` currently still forward `setFormFactor` and `setDarkMode` only (`ContrastMode::High` and `reducedMotion` forwarding pending).
7. **Contract nuances documented in Task 4:**
   - `OhosCreateWindowConfig::title` is ignored by HarmonyOS when `decor_enabled == false` (`@ohos.window.d.ts:1466-1472`).
   - `UdmfDropPayload::into_unified_drop_for` delegates to `into_unified_drop`, validating finite coordinates and `forma_kernel::ClipboardPayload::validate()` rather than `UdmfDropPayload::validate()` (does not cap `MAX_UDMF_MIMES` or reject MIME-only payloads lacking `text`/`uri_list`).
8. **Wave 42 carry-over caveats retained:** `scripts/test-ohos-hap.sh:1265,1270` hardcoded `26` in embedded C probe; `scripts/test-ohos-hap.sh:1608` `echo "$HILOG_OUT" | grep -q` SIGPIPE risk under `pipefail`; `EntryAbility.js` runtime execution pending `--sign-and-test`.

## Task 4 Local Verification Evidence

```text
rustc 1.99.1 (58cf8f9c3 2026-10-13)
wc -m < AGENTS.md -> 2841 (<= 3000)
find crates/forma-kernel -name '*.rs' | xargs wc -l -> 11143 total (< 15000)
! git grep -n 'NEEDS-ABI-V3' crates/forma-platform/src/harmonyos/ bindings/forma-ohos-napi/ -> NEEDS_ABI_V3_CLEAN
grep -n 'window\.createWindow' EntryAbility.ets scripts/build-ohos-host.sh -> hits in both files
es2abc EntryAbility.js --module --target-api-version 12 -> ES2ABC_ENTRY_ABILITY_OK lines=446 bytes=16304
bash -n scripts/build-ohos-host.sh -> exit 0
cargo check -p forma-platform --target aarch64-unknown-linux-ohos -> exit 0 (1 pre-existing warning: hybrid.rs:16)
```

*(Exact final `desktop_2in1` test, `clippy`, and `fmt` outputs recorded in Wave 43 Task 4 report after rustfmt.)*

## Dual-OS Wave Exit Gate (Stamped)

- **W43 FinalBranchReviewer (`4564007..c1f9608`):** `APPROVE` (0 Critical, 1 tracked non-blocking Important: `EntryAbility` `setAppearance` forwarding for Wave 44).
- **macOS (`rustc 1.99.1`, `task-2969`, exit `0`):**
  - `cargo fmt --all --check`: PASS
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`: PASS
  - `cargo test --workspace`: **`1,707 passed; 0 failed; 2 ignored`** (62 suites)
  - `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml`: **`18 passed; 0 failed`** + clippy `-D warnings` PASS
  - Cross-target checks (`aarch64-unknown-linux-ohos`, `x86_64-pc-windows-gnu`, `wasm32`): PASS
  - `cargo build -p forma-kernel --no-default-features`: PASS
  - `cargo run -q -p forma-cli -- arch-lint`: `clean (11 crates checked, 0 violations)`
  - `cargo run -q -p forma-cli -- codegen-ir --check`: `OK`
  - `AGENTS.md`: `2,841 <= 3,000` chars; `forma-kernel`: `11,143 < 15,000` LOC
  - `NEEDS-ABI-V3`: 0 hits; `window.createWindow` present
  - `SAFETY_AUDIT`: **`total_prod_unsafe=523 missing=0`**
- **Podman Linux (`localhost/forma-wayland-vm:trixie`, `--offline --locked -j 1`, `task-2970`, exit `0`):**
  - `cargo test --workspace`: **`1,666 passed; 0 failed; 2 ignored`** (62 suites)
  - Feature checks (`linux-x11`, `linux-wayland,fbdev`, `linux-atspi`, `linux-portal`): ALL PASS
- **Pending Remote / Hardware Gates (Explicitly Retained):**
  - `PENDING-HARDWARE-OHOS`: `OhosNativeWindow` `wgpu` swapchain, runtime `window.createWindow` / `SYSTEM_FLOAT_WINDOW` / multi-window `HostState`, 3 `surface.rs` OHOS tests (blocked on pre-existing `surface.rs:1424`), and emulator `--sign-and-test`.
  - `PENDING-CI-REMOTE`: remote CI runners (e.g., Ubuntu `gtk-ffi` and nightly Miri/ASan).
