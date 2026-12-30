# Wave 44: 8-Platform Real `HybridSurfaceHost::mount` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace all 5 unconditional `CapabilityDenied` `HybridSurfaceHost::mount` paths (Windows, macOS, Wayland, OHOS-PC, OHOS-Mobile) and 2 map-only stubs (Android, iOS) with real native view mounting, clipping, Z-ordering, and lifecycle cleanup, plus X11 `SHAPE` extension packets (`PC-01`, `FG-10..14`).

**Architecture:** Preserve the unified `HybridSurfaceHost` trait and geometry resolver across all 9 backends while wiring real platform carriers (Win32 child `HWND`/`IDCompositionVisual`/`ICoreWebView2`, macOS child `NSView`/`WKWebView`, Wayland `wl_subcompositor`/`wl_subsurface`, X11 `SHAPE`, OHOS ABI v3 `ArkUI_NodeContentHandle`, Android `SurfaceView`/`TextureView`, iOS `UIView`/`WKWebView`, Web DOM `div`).

**Tech Stack:** Rust 2024, `windows-sys 0.59`, `objc2` (macOS), `wayland-client`, XCB `SHAPE`, OHOS C-ABI v3, Android JNI, Swift 6 (`UIKit`/`WebKit`).

**Spec:** `docs/sdd/v5/SPEC-V5-03-HYBRID-SURFACE-HOST-8-PLATFORM.md` (with `docs/sdd/v5/TASK-CHARTER.md`)

## Global Constraints

- Depends on Wave 42 (`SPEC-V5-01`) and Wave 43 (`SPEC-V5-02` OHOS ABI v3).
- Every `unsafe {` block MUST carry a call-site `// SAFETY:` comment within 5 lines.
- Zero CPU readback on hybrid compositing paths; `CapabilityDenied` allowed solely if an optional OS runtime component is genuinely absent at runtime.
- Traces `FG-10..14`, `PC-01`.

## Review Focus

1. **Duplicate `mount(view_id)` or `unmount` on unknown ID**: must return structured `FormaError` without leaking native views or panicking (pinned in Task 4).
2. **macOS Y-axis flip and view removal ordering**: child `NSView` frame must flip relative to parent bounds height and detach cleanly before Rust slot release (pinned in Task 2).
3. **Wayland compositor without `wl_subcompositor` vs with `wl_subcompositor`**: must fail gracefully if compositor omits global, and create/destroy `wl_subsurface` when advertised (pinned in Task 2).
4. **Android/iOS detached-host lifecycle race**: mounting after activity/view detach must cleanly return error rather than dropping callbacks or inserting orphan entries into `self.views` (pinned in Task 3).
5. **OHOS-Mobile Z-order clamp (`<= 999`) & safe-inset clipping**: must remain enforced on ABI v3 `NodeContent` mount/sync while PC retains full `i32` Z-order (pinned in Task 3).

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `crates/forma-platform/src/win32/{hybrid,ffi}.rs` | Real child `HWND`/`IDCompositionVisual`/`ICoreWebView2` mount/sync/unmount |
| Modify | `crates/forma-platform/src/macos/{hybrid,ffi}.rs` | Real child `NSView`/`WKWebView` attachment on `FormaContentView` |
| Modify | `crates/forma-platform/src/linux/wayland/hybrid.rs` | `wl_subcompositor` child `wl_surface`/`wl_subsurface` + `wl_region` clip |
| Modify | `crates/forma-platform/src/linux/x11/hybrid.rs` | Emit `SHAPE` extension rectangles when `shape_ext_available == true` |
| Modify | `crates/forma-platform/src/harmonyos/{hybrid,ffi}.rs` | Route `ohos_node_content_mount/sync` through Wave 43 ABI v3 hooks (PC vs Mobile split preserved) |
| Modify | `crates/forma-platform/src/android/hybrid.rs`, `examples/android-e2e/` | Real JNI create/update/destroy callbacks for `SurfaceView`/`TextureView` |
| Modify | `crates/forma-platform/src/ios/hybrid.rs`, `examples/forma-ios-host/` | Real Swift `insertSubview(_:at:)`/`removeFromSuperview()` callbacks |
| Create | `crates/forma-platform/tests/hybrid_contract_suite.rs`, `docs/acceptance/wave-44-hybrid-embed-log.md` | Cross-backend mount/clip/Z-order/hit-passthrough/unmount contract tests & log |

---

### Task 1: Windows Real Hybrid Mounting (`SPEC-V5-03-R1`, `FG-10`)

**Files:** `crates/forma-platform/src/win32/{hybrid,ffi}.rs`

**Deliverables (产物):** Working `win32_hybrid_mount/sync/unmount` using child `HWND`/`IDCompositionVisual`/`ICoreWebView2Controller` with RAII release.

**Acceptance Criteria (验收标准):**
- `! rg -n 'PENDING-SDK-VERIFY-WIN32' crates/forma-platform/src/win32/` exits `0`
- Windows runner + GNU cross-check pass; child handle create/bounds/destroy test leaks zero handles

- [ ] **Step 1: Write failing Win32 hybrid lifecycle & duplicate-ID test**
- [ ] **Step 2: Replace unconditional `CapabilityDenied` in `win32/ffi.rs:3333-3346` with real host mount/sync/unmount**
- [ ] **Step 3: Verify `cargo check -p forma-platform --target x86_64-pc-windows-gnu` and unit tests**
- [ ] **Step 4: Commit** `feat(win32): implement real HybridSurfaceHost native view mounting`

### Task 2: macOS & Wayland Real Hybrid Mounting (`SPEC-V5-03-R2`, `FG-11`, `FG-13`)

**Files:** `crates/forma-platform/src/macos/{hybrid,ffi}.rs`, `crates/forma-platform/src/linux/wayland/hybrid.rs`

**Deliverables (产物):** Child `NSView`/`WKWebView` attachment on macOS; `wl_subcompositor` child `wl_surface`/`wl_subsurface` on Wayland.

**Acceptance Criteria (验收标准):**
- macOS `harness=false` test checks real `subviews.count` increment, Y-flipped frame, Z-order swap, and removal
- Wayland `weston` test creates/positions/destroys real `wl_subsurface` (and handles missing global cleanly)

- [ ] **Step 1: Write failing macOS `subviews.count` and Wayland `wl_subsurface` tests**
- [ ] **Step 2: Implement `mac_hybrid_mount` (`macos/ffi.rs:3294-3325`) and Wayland `wl_subcompositor` (`wayland/hybrid.rs:190-204`)**
- [ ] **Step 3: Verify on macOS + Podman `weston` runner**
- [ ] **Step 4: Commit** `feat(platform): implement real macOS NSView and Wayland subsurface hybrid mounting`

### Task 3: HarmonyOS ABI v3, Android & iOS Real Hybrid Mounting (`SPEC-V5-03-R3`, `FG-12`, `FG-14`)

**Files:** `crates/forma-platform/src/harmonyos/{hybrid,ffi}.rs`, `crates/forma-platform/src/android/hybrid.rs`, `examples/android-e2e/`, `crates/forma-platform/src/ios/hybrid.rs`, `examples/forma-ios-host/`

**Deliverables (产物):** ABI v3 `NodeContent` dispatch (PC vs Mobile split preserved); JNI `SurfaceView`/`TextureView` callbacks; Swift `UIView`/`WKWebView` callbacks (zero map-only stubs).

**Acceptance Criteria (验收标准):**
- Swift `swift test` and Android JNI contract tests verify real create/update/destroy callbacks and detached-host rejection
- OHOS contract test confirms `NodeContent` dispatch and `Mobile` `Z <= 999` clamp

- [ ] **Step 1: Write failing callback-verification tests (and detached-host rejection) for OHOS, Android, and iOS**
- [ ] **Step 2: Wire ABI v3 hooks, Android JNI callbacks, and iOS Swift callbacks**
- [ ] **Step 3: Verify `cargo test -p forma-platform` + `swift test` (in `examples/forma-ios-host`)**
- [ ] **Step 4: Commit** `feat(mobile,ohos): replace map-only/denied hybrid stubs with real native callbacks`

### Task 4: X11 `SHAPE` Packets & 9-Backend Hybrid Contract Suite (`SPEC-V5-03-R4`)

**Files:** `crates/forma-platform/src/linux/x11/hybrid.rs`, `crates/forma-platform/tests/hybrid_contract_suite.rs`, `docs/acceptance/wave-44-hybrid-embed-log.md`

**Deliverables (产物):** X11 `SHAPE` rectangle packets when `shape_ext_available == true`; unified `hybrid_contract_suite.rs` covering duplicate mount, unknown unmount, clip, Z-order, and hit passthrough; gate log.

**Acceptance Criteria (验收标准):**
- X11 `xvfb` test asserts non-zero `SHAPE` packets emitted
- `cargo test -p forma-platform --test hybrid_contract_suite` passes cleanly; dual-OS Wave Exit Gate green

- [ ] **Step 1: Write failing X11 `SHAPE` packet test and `hybrid_contract_suite.rs`**
- [ ] **Step 2: Implement X11 `SHAPE` emission and align hit-passthrough edge cases**
- [ ] **Step 3: Run dual-OS Wave Exit Gate and record `docs/acceptance/wave-44-hybrid-embed-log.md`**
- [ ] **Step 4: Commit** `feat(hybrid): add X11 SHAPE clipping and 9-backend contract suite`
