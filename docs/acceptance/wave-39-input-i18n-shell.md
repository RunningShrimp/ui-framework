# Wave 39 Multimodal Input, Text Editing, i18n/RTL & OS Shell Evidence Log (`SPEC-V4-04`)

- **Spec:** `docs/sdd/v4/SPEC-V4-04-MULTIMODAL-INPUT-TEXT-I18N-AND-OS-SHELL.md`
- **Branch:** `feat/wave39-multimodal-input-text-i18n-and-os-shell`
- **Merge-Base:** `df0015e` (Wave 38 HEAD)
- **Prior Baseline (Task 5 HEAD):** `b269e88`
- **Wave 39 Task Range:** `df0015e..HEAD` (Task 6 `b269e88..HEAD`, merged on `feat/wave39-multimodal-input-text-i18n-and-os-shell`; Final Review Fix Wave applied on top of `7a0e539`).
- **Host OS / Toolchain (Task 6 local run):** macOS (arm64), `cargo test` + `swift test` + `scripts/check-web-e2e.sh` + unsigned `scripts/build-ohos-host.sh` + Linux Podman `localhost/forma-wayland-vm:trixie` (`--offline --locked -j 1`).
- **Repository Invariants (`df0015e..HEAD`):**
  - Core crate count locked at `11` (`arch-lint: clean (11 crates checked, 0 violations)`).
  - Zero new external crates and zero AndroidX / Gradle dependencies.
  - `forma-kernel`: `KERNEL_LOC=10078` (`< 15,000 LOC`, baseline `9,022`), zero deps, `no_std + alloc` builds cleanly.
  - `forma-design` & `forma-layout`: `no_std + alloc` (`forma-design --no-default-features` builds cleanly).
  - `AGENTS.md` untouched: `AGENTS_MD_CHARS=2841` (`<= 3000`).
  - `unsafe` strictly isolated inside platform FFI modules and `capi.rs` / `host.rs` JNI boundaries with `// SAFETY:`.
  - Zero `unwrap`/`expect` in library code; flat owned Rust API (no `<'a>` borrowed returns); `forma-uniffi` keeps unwinding (no `panic = "abort"`).
  - `bindings/forma-ohos-napi/Cargo.lock` not retained (`OHOS_LOCK_CLEAN=1`).

## Key Rulings

- **Zero new external dependencies:** Pure-Rust X11 (`linux/x11/`), `no_std + alloc` `I18nCatalog` (`crates/forma-design/src/i18n.rs`), pure-Rust D-Bus 1.0 portal hooks (`linux/portal.rs`), and bare-SDK Android `WindowInsets` + pure-SDK JNI fold-posture hook (zero AndroidX/Gradle).
- **Ruling 5 — WASM gzip budget (`<= 1,258,291 B`) `-Oz -> -O1` trigger:** Wave 39 Task 2 pushed `wasm-opt -Oz` to `1,261,972 B` (`> 1,258,291 B`), triggering the approved switch of `scripts/check-web-e2e.sh` to `wasm-opt -O1` (with the exact 6 `--enable-*` flags). Final Task 6 `-O1` measurement: **`total_gz9=1,237,063 B`** (`headroom=21,228 B`, limit `1,258,291 B`).
- **Ruling 6 — OHOS C-ABI `1 -> 2` bump:** Adding `forma_ohos_session_on_fold_posture` keeps integer `2` (`FORMA_OHOS_ABI_VERSION` and `kExpectedRustAbiVersion`) strictly in `bindings/forma-ohos-napi/src/capi.rs` and `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`, while `EntryAbility.ets`, `scripts/build-ohos-host.sh` inline `EntryAbility.js`, and `examples/forma-ohos-host/entry/src/main/cpp/types/libforma_ohos_host/index.d.ts` wire/declare `onFoldPosture`.
- **Optional font packs off slim builds:** Optional CJK/Emoji packs are never compiled into default `forma-shell-web-demo` or `bindings/forma-ohos-napi`; `clipboard-png` stays opt-out via `default-features = false` on slim consumers (`png` and `forma-syntax` remain excluded from the `134` reachable `wasm32` crates).

## Task Summary (`df0015e..HEAD`)

| Task | Commit Range | Key Changes & Exact Verified Evidence | Status / Pending Items |
| --- | --- | --- | --- |
| **Task 1 (Multimodal pointer, scroll, modifiers & cursor)** | `df0015e..e2e2951` | `PointerSample`/`ScrollDelta`/`Modifiers`/`CursorIcon` across kernel/runtime/platform; Fix Round 1 clean (5/5); kernel `137/137` (`9,376` LOC `no_std`), runtime `345/345`, platform `209/209` + `macos_main_thread` `8/8`, Podman Wayland `14/14` & X11 `11/11`; Web E2E `-Oz` `1,257,563 B` (`728 B` headroom) at `ce79066` | **PASS** |
| **Task 2 (Rich clipboard & drag-drop)** | `e2e2951..e2540f6` | `ClipboardPayload`/`DragDropEvent`; `clipboard-png` gated off slim builds; Fix Round 1 clean (3/3); kernel `138/138` (`9,680` LOC `no_std`), render `24/24`, platform `228/228` PNG on/off, Wayland/X11 `29/29`; Ruling 5 triggered (`-Oz` was **`1,261,972 B`** -> `-O1` `1,217,478 B`, `+40,813 B` headroom) | **PASS** |
| **Task 3 (Rich text editing, undo & IME anchor)** | `e2540f6..7aeb82a` | `set_fallbacks`, ellipsis, word-deletion + undo, `UnifiedHostLoop` OS clipboard sync; Fix Round 1 clean (2/2); layout `17/17`, text `37/37`, runtime `349/349`, rust-dsl `113/113`, platform `217/217` + `macos_ime` `4/4`; Web E2E `<input>` `left=161.5px`, `-O1` `1,231,187 B` | **PASS** |
| **Task 4 (i18n catalog, RTL layout & complex scripts)** | `7aeb82a..2775a7b` | `I18nCatalog`, CLDR plural categories, `LayoutDirection::Rtl`, deterministic in-memory CJK/Arabic/Hebrew/COLR-CPAL emoji fixtures (`tests/parity/tests/i18n_rtl_shaping.rs`); macOS+Podman `i18n_rtl_shaping` `4/4`, design `110`, layout `18`, text `38`, render `24`, locale `3`; WASM `-O1` `1,235,471 B`, OHOS `.so` `2,334,032 B` | **PASS** |
| **Task 5 (OS shell chrome, tray, hotkeys, dialogs & router)** | `2775a7b..b269e88` | Desktop `WindowChromeSpec`, tray/hotkey/dialog/notification, pure-Rust XDG Portal, `forma-runtime::router`; Fix Round 1 clean (9/9); macOS runtime `351`, platform `229`, `macos_main_thread` `11/11`, `linux-x11` `243/1 ignored`, `linux-portal` `2`, `linux-atspi` `9`, Podman platform `192`, runtime `351`, `linux-wayland` `45/45`; WASM `-O1` `1,235,383 B`, OHOS `.so` `2,334,032 B`, `KERNEL_LOC=9849` | **PASS**; `PENDING-WIN32-HOST`, `PENDING-LIVE-DESKTOP` |
| **Task 6 (Live `SafeAreaInsets` & `FoldPosture` root layout)** | `b269e88..HEAD` (merged on `feat/wave39-multimodal-input-text-i18n-and-os-shell`) | `FoldState`+`FoldPosture` (`forma-kernel::extension`), `SafeAreaInsets::validate`/`validated_normalized` (`forma-design`), `add_root_inset_padding` (`forma-layout`), `resolve_effective_root_insets` + ephemeral root-padding overlay (`forma-runtime`), OHOS ABI v2 + `on_fold_posture` + non-remounting flexible `build_demo_fuic_commands`, `WorkbenchApp` unclamped IME + pane-capped tablet/desktop shells, Android pure-SDK JNI fold hook, iOS UniFFI `FfiFoldPosture` + unswapped physical `syncSafeArea()` | **PASS**; `PENDING-CI-OHOS-SDK`, `PENDING-HARDWARE-OHOS`, `PENDING-HARDWARE-ANDROID`, `PENDING-HARDWARE-IOS` |

## Task 6 Verbatim Verification Evidence

### 1. Static Gates, `no_std`, GPU, WASM, `arch-lint`, `codegen-ir`, `LOC`

```text
cargo fmt --all --check -> exit 0
cargo clippy --workspace --all-targets --all-features -- -D warnings -> exit 0
cargo build -p forma-kernel --no-default-features -> Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.62s
cargo build -p forma-design --no-default-features -> Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.83s
cargo check -p forma-render --features gpu -> Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.89s
cargo build -p forma-platform --target wasm32-unknown-unknown -> Finished `dev` profile [unoptimized + debuginfo] target(s) in 6.43s
arch-lint: clean (11 crates checked, 0 violations)
codegen-ir --check OK: forma-design parity and Forma-TS IR v2 artifacts match.
AGENTS_MD_CHARS=2841
KERNEL_LOC=10078
```

### 2. Core, `i18n_rtl_shaping`, `platform_capabilities_never_fake_ok`, Host Bindings & Swift Tests

```text
macOS cargo test -p forma-kernel -p forma-design -p forma-layout -p forma-runtime -p forma-platform:
  forma-design (unit):     test result: ok. 111 passed; 0 failed; 0 ignored
  forma-design (spec03):   test result: ok. 3 passed; 0 failed; 0 ignored
  forma-kernel:            test result: ok. 139 passed; 0 failed; 0 ignored
  forma-layout:            test result: ok. 19 passed; 0 failed; 0 ignored
  forma-platform:          test result: ok. 232 passed; 0 failed; 0 ignored
  forma-runtime:           test result: ok. 353 passed; 0 failed; 0 ignored

platform_capabilities_never_fake_ok (all 8 platforms / 9 suites):
  test android::tests::platform_capabilities_never_fake_ok ... ok
  test harmonyos::tests::platform_capabilities_never_fake_ok ... ok
  test ios::tests::platform_capabilities_never_fake_ok ... ok
  test linux::tests::platform_capabilities_never_fake_ok ... ok
  test linux::wayland::tests::platform_capabilities_never_fake_ok ... ok
  test linux::x11::stub_tests::platform_capabilities_never_fake_ok ... ok
  test macos::tests::platform_capabilities_never_fake_ok ... ok
  test web::tests::platform_capabilities_never_fake_ok ... ok
  test win32::tests::platform_capabilities_never_fake_ok ... ok

macOS i18n_rtl_shaping (cargo test -p forma-parity --test i18n_rtl_shaping):
  test i18n_catalog_arabic_cldr_plural_categories_and_fallback ... ok
  test rtl_layout_mirrors_flex_grid_block_and_nested_dirty_rerun ... ok
  test system_locale_all_platforms_return_valid_bcp47 ... ok
  test complex_scripts_zero_tofu_rtl_bidi_and_color_emoji_pixels ... ok
  test result: ok. 4 passed; 0 failed; 0 ignored

Podman Linux (localhost/forma-wayland-vm:trixie, --offline --locked -j 1):
  forma-parity (i18n_rtl_shaping): test result: ok. 4 passed; 0 failed; 0 ignored
  forma-design:                    test result: ok. 111 passed; 0 failed; 0 ignored
  forma-kernel:                    test result: ok. 139 passed; 0 failed; 0 ignored
  forma-layout:                    test result: ok. 19 passed; 0 failed; 0 ignored
  forma-runtime:                   test result: ok. 353 passed; 0 failed; 0 ignored

Task 6 targeted & standalone host tests:
  forma-runtime:   root_layout_applies_live_safe_area_and_keyboard_insets ... ok
                   fold_posture_zero_hinge_rect_matches_none ... ok
  forma-ohos-napi: test result: ok. 12 passed; 0 failed; 0 ignored (incl. capi_exports_abi_version_two, capi_on_fold_posture_validates_args, on_avoid_area_and_fold_posture_drive_root_layout_and_trigger_tick)
  forma-workbench: lib 6 passed; bin 5 passed; spec04_workbench 22 passed (incl. mobile_shell_preserves_full_ime_keyboard_inset_without_clamping, tablet_shell_respects_live_safe_area_and_fold_hinge)
  forma-android-e2e: fold_posture_from_jni_validates_bounds_and_zero_area ... ok
  forma-uniffi:    lib 16 passed; ir_parity 9 passed; uniffi_e2e 8 passed (incl. session_safe_area_and_fold_posture_roundtrip_and_zero_hinge)
  forma-ios-host:  swift test -> Test run with 14 tests in 1 suite passed after 0.141 seconds (incl. "Bridge forwards physical safe area and fold posture to session")
```

*(Note: standalone `bindings/forma-uniffi/src/layout.rs:322,362` had pre-existing Wave 39 Task 3 `LeafText` field drift missing 6 defaulted fields; populated minimally to restore standalone compilation and `build-ios-xcframework.sh` staging.)*

### 3. WASM `-O1` Footprint & Real Chrome CDP Verification (`scripts/check-web-e2e.sh`)

```text
[web-e2e] graph check PASS: png and forma-syntax excluded (134 reachable wasm32 crates)
[web-e2e] 2/5 wasm-bindgen + wasm-opt -O1 + gzip -9 budget (<= 1258291 bytes / 1.2 MiB)
[web-e2e] wasm sizes: raw_in=4665385 B (gz9=1489274 B); bindgen=3498068 B (gz9=1237678 B); opt=3295197 B (gz9=1226384 B); js=62090 B (gz9=10679 B); total_gz9=1237063 B; concat_gz9=1237063 B; headroom=21228 B (limit=1258291 B)
Pass 1 (webgpu @ DPR=1):
  PASS 隐藏 IME <input> 动态定位 left=161.5px
  PASS PNG 合成校验 backend=webgpu png=1280x900 distinct=16->18 theme_rgb_delta_px=160/160
  E2E PASS
Pass 2 (canvas2d @ DPR=2):
  PASS 隐藏 IME <input> 动态定位 left=161.5px
  PASS PNG 合成校验 backend=canvas2d png=2560x1800 distinct=16->12 theme_rgb_delta_px=160/160
  E2E PASS
forma-ts: tests 7, pass 7, fail 0
[web-e2e] PASS
```

### 4. Unsigned OHOS Build & Stripped `.so` Footprint (`scripts/build-ohos-host.sh`)

```text
libforma_ohos_napi.so stripped: 2338096 / 2500000 B  (headroom: 161904 B)
Built unsigned HAP: /tmp/forma-ohos-host-build/entry-unsigned.hap
OHOS_SLIM_SIZE so_bytes=2338096 host_so_bytes=30736 hap_bytes=2386435 hap_headroom_3mib=759293
OHOS_LOCK_CLEAN=1
```

## Task 6 RTL & Unit-Scale Verification Notes

- **`SizeSpec::Percent` scale:** Verified `crates/forma-runtime/src/ir.rs:2065` maps `SizeSpec::Percent(v)` directly to `taffy::Dimension::percent(v)` (`0.0..=1.0`, matching `ir.rs:3886` `ModifierOp::Height(SizeSpec::Percent(0.5))`). `build_demo_fuic_commands` uses `1.0`, `0.65`, `0.6`, and `0.45`.
- **`LayoutDirection::Rtl` physical edge contract:** `crates/forma-layout/src/world.rs:196` swaps `layout.padding.left`/`right` in `mirror_written_rtl` when `LayoutDirection::Rtl` is passed. `FrameEngine::run_layout_phase` currently calls `run_layout_with_text` (always `LayoutDirection::Ltr`), so hardware insets injected by `FrameEngine` remain physical screen edges and are never mirrored; `add_root_inset_padding` documents that future RTL callers invoking `run_layout_with_text_dpr_dir(..., LayoutDirection::Rtl)` must swap physical `(left, right)` into `(top, left, bottom, right)`. `resolve_effective_root_insets` tie-breaking always uses physical left/top coordinates.

## Honest Pending Items & Carry-Over Disclosures

### Wave 39 Pending Items
- `PENDING-WIN32-HOST`: Native Windows host validation pending for Win32 chrome, `WM_NCHITTEST`, tray icon, hotkey registration, and dialogs.
- `PENDING-LIVE-DESKTOP`: Live desktop compositor / window-manager testing pending for interactive Wayland/X11/macOS chrome, tray, global hotkeys, and XDG Portal dialogs.
- `PENDING-CI-OHOS-SDK`: Full CI OHOS SDK build verification pending (`@kit.ArkUI` `display` / `@ohos:display` + `hvigor` signing pipeline). Local macOS unsigned `build-ohos-host.sh` compiled `libforma_ohos_napi.so`, `libforma_ohos_host.so`, `es2abc` bytecode, and packed `entry-unsigned.hap` cleanly.
- `PENDING-HARDWARE-OHOS`: Physical HarmonyOS device validation pending for `dlopen` ABI v2 handshake, live `avoidAreaChange`/`foldStatusChange` layout resizing, `discard-eh.lds`, triple-buffered `BufferQueue` buffer-age, and deferred `OhosNativeWindow` `wgpu` swapchain. Also carries pre-existing single-slot `pending_avoid_area` last-write-wins buffering in `forma_xcomponent_napi.cpp` (only the last pre-session avoid-area type replays before `OnSurfaceCreatedCB`).
- `PENDING-HARDWARE-ANDROID`: Physical Android foldable / IME keyboard testing pending (`FoldingFeature` forwarded via `FormaSurfaceView.dispatchFoldPosture`, live `WindowInsets` IME height). `cargo check -p forma-platform --target aarch64-linux-android` passed cleanly; local shell lacks `platforms/android-35/android.jar` and `ANDROID_NDK_HOME`, so `javac`/`d8` and `examples/android-e2e` `cdylib` cross-compile were not executed locally.
- `PENDING-HARDWARE-IOS`: Physical iOS / Simulator testing pending for `FormaMetalView` (`#if canImport(UIKit)`) `safeAreaInsets` / `uniffiBridge` `didSet` sync and **explicitly deferred UIKit software keyboard inset** (`keyboardLayoutGuide` / `UIResponder.keyboardWillChangeFrameNotification`). macOS `swift test` validates `FormaUniffiBridge` only.

### Carry-Over Wave 38 Tags (Referenced)
- `PENDING-LOCAL-ICD`, `PENDING-LOCAL-XVFB`, `PENDING-FULL-XIM`, `PENDING-LOCAL-MIRI`, `PENDING-LOCAL-ASAN`, `PENDING-CI-MIRI`, `PENDING-CI-ASAN-LSAN`, `PENDING-CI-BENCH` (see `docs/acceptance/wave-38-zerocopy-footprint.md`).
