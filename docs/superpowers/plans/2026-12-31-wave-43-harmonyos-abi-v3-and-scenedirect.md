# Wave 43: HarmonyOS C-ABI v3, `OH_Vulkan` `SceneDirect` & PC Multi-Window Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Unfreeze HarmonyOS ABI v2 → v3 (`NEEDS-ABI-V3`), wire `OH_Vulkan` into `HarmonyosSurface::present_frame` (`SceneDirect`, closing baseline `FG-10`), eliminate `panic=abort` neutralizing `catch_unwind` (`T4-RISK-04`), and expose `window.createWindow` multi-window support on `HarmonyOS-PC` while preserving strict `Mobile` isolation.

**Architecture:** `bindings/forma-ohos-napi/src/capi.rs` bumps `FORMA_OHOS_ABI_VERSION` to `3` and exports appearance (`Pc2In1`/`ContrastMode::High`), rich accessibility snapshot v3 (`live_region`/`relations`/`agent_actions`/states bits `0..=13`), IME preedit/selection v3, and `NodeContent` callback slots consumed by Wave 44. `HarmonyosSurface` queries `probe_vulkan_ohos_surface` dynamically instead of unconditionally rejecting `SceneDirect`.

**Tech Stack:** Rust 2024 (`aarch64-unknown-linux-ohos`), C/C++ NAPI, ArkTS (`EntryAbility.ets`), `OH_NativeWindow`/`VK_OHOS_SURFACE`.

**Spec:** `docs/sdd/v5/SPEC-V5-02-HARMONYOS-ABI-V3-AND-SCENEDIRECT.md` (with `docs/sdd/v5/TASK-CHARTER.md`)

## Global Constraints

- Depends on Wave 42 (`SPEC-V5-01`).
- Stripped `libforma_ohos_napi.so` MUST remain `<= 2,500,000 B`.
- `HarmonyOS-PC` and `HarmonyOS-Mobile` MUST stay strictly split (`Mobile` rejects PC-only multi-window & UDMF).
- Traces `FG-12`, `FG-22`, `IC-11`, `IC-12` (OHOS slice), `T4-RISK-04`, baseline `FG-10`.

## Review Focus

1. **Old ArkTS host loading ABI v3 `.so`**: version handshake MUST reject `abi_version != 3` with explicit `FORMA_OHOS_ERR_ABI_MISMATCH = -10` instead of struct-layout UB (pinned in Task 1).
2. **`VK_OHOS_SURFACE` unavailable on emulator/driver**: `HarmonyosSurface::present_frame(SceneDirect)` MUST fall back cleanly to `NativeWindowCpu` with logged reason when probe returns unavailable (pinned in Task 2).
3. **Enabling `panic = "unwind"` inflating `.so` past 2.5 MB**: verify stripped `.so` size immediately after removing `panic="abort"`/`discard-eh.lds`; if budget overflows, switch to documented error-code-only non-panicking boundary and remove dead `catch_unwind` (pinned in Task 3).
4. **Null/truncated output buffer in `forma_ohos_session_get_ax_snapshot_v3`**: passing `out_ptr == null` or insufficient `out_len` MUST return required byte count or error code without UB/buffer overrun (pinned in Task 1).
5. **`window.createWindow` invoked on `HarmonyOS-Mobile`**: Mobile form factor MUST reject multi-window creation cleanly without crashing (pinned in Task 4).

---

## File Map

| Action | Path | Responsibility |
| --- | --- | --- |
| Modify | `bindings/forma-ohos-napi/src/{capi,lib}.rs`, `bindings/forma-ohos-napi/Cargo.toml` | ABI v3 structs/exports, version handshake, `panic=unwind` or dead `catch_unwind` cleanup |
| Modify | `crates/forma-platform/src/harmonyos/{ffi,surface,ime_a11y,desktop_2in1}.rs` | `NodeContent` hooks, `SceneDirect` Vulkan wiring, rich a11y/IME v3, PC multi-window |
| Modify | `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`, `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets` | Host ABI v3 handshake, `ContrastMode::High`, `window.createWindow` |
| Create | `docs/acceptance/wave-43-ohos-abi-v3-log.md` | ABI v3 size, handshake & contract test evidence |

---

### Task 1: Bump `FORMA_OHOS_ABI_VERSION` to `3` & Export Rich Fields (`SPEC-V5-02-R1`, `IC-11`, `IC-12`, `FG-12`)

**Files:**
- Modify: `bindings/forma-ohos-napi/src/capi.rs:20-500`
- Modify: `bindings/forma-ohos-napi/src/lib.rs:340-365`
- Modify: `crates/forma-platform/src/harmonyos/ime_a11y.rs:340-380`
- Modify: `examples/forma-ohos-host/entry/src/main/cpp/forma_xcomponent_napi.cpp`

**Deliverables (产物):**
- `FORMA_OHOS_ABI_VERSION == 3`, `FORMA_OHOS_ERR_ABI_MISMATCH == -10`
- Exports `forma_ohos_session_set_appearance`, `forma_ohos_session_get_ax_snapshot_v3`, `forma_ohos_session_ime_commit_v3`, `forma_ohos_node_content_{mount,sync,unmount}` registration hooks

**Acceptance Criteria (验收标准):**
- ABI v3 unit tests verify version `3`, rejection of version `2`, null/short buffer guard on `get_ax_snapshot_v3`, and round-trip of `live_region`/`relations`/`agent_actions`/states bits `0..=13`
- `! rg -n 'NEEDS-ABI-V3' crates/forma-platform/src/harmonyos/ bindings/forma-ohos-napi/` exits `0`

- [ ] **Step 1: Write failing ABI v3 handshake, truncated-buffer, and rich a11y/IME round-trip tests**
- [ ] **Step 2: Implement ABI v3 types, C exports, and C++ NAPI handshake**
- [ ] **Step 3: Run `cargo test --manifest-path bindings/forma-ohos-napi/Cargo.toml && cargo test -p forma-platform harmonyos`**
- [ ] **Step 4: Commit** `feat(ohos): bump C-ABI to v3 with appearance, rich a11y/IME, and NodeContent hooks`

### Task 2: Wire `OH_Vulkan` Probe to `HarmonyosSurface::present_frame(SceneDirect)` (`SPEC-V5-02-R2`, `FG-22`, Baseline `FG-10`)

**Files:**
- Modify: `crates/forma-platform/src/harmonyos/surface.rs:685-755`
- Modify: `crates/forma-platform/src/harmonyos/ffi.rs`

**Deliverables (产物):**
- Conditional `SceneDirect` dispatch gated on real `probe_vulkan_ohos_surface` with honest CPU fallback on unavailability/context loss

**Acceptance Criteria (验收标准):**
- Mocked/injected Vulkan-available test returns `Ok` for `PresentFrame::SceneDirect` (zero CPU readback)
- Unavailable-probe test falls back to `NativeWindowCpu` with logged reason

- [ ] **Step 1: Write failing `SceneDirect` accepted and fallback tests**
- [ ] **Step 2: Replace unconditional rejection at `harmonyos/surface.rs:694-699,735-741` with probe-driven dispatch**
- [ ] **Step 3: Verify `cargo test -p forma-platform harmonyos`**
- [ ] **Step 4: Commit** `feat(ohos): route SceneDirect through OH_Vulkan probe with honest CPU fallback`

### Task 3: Resolve `panic=abort` / `discard-eh.lds` Dead `catch_unwind` (`SPEC-V5-02-R3`, `T4-RISK-04`)

**Files:**
- Modify: `bindings/forma-ohos-napi/Cargo.toml`, `bindings/forma-ohos-napi/src/capi.rs` (and linker script if unwinding enabled)

**Deliverables (产物):**
- Real working panic boundary (`unwind` verified `<= 2,500,000 B` stripped `.so`, or non-panicking `Result -> i32` contract removing dead `catch_unwind`)

**Acceptance Criteria (验收标准):**
- Panic-injection boundary test returns error code without aborting (or zero dead `catch_unwind` remains with ADR note)
- Stripped `libforma_ohos_napi.so <= 2,500,000 B`

- [ ] **Step 1: Measure current stripped `.so` size and test panic behavior**
- [ ] **Step 2: Switch profile/linker config (or remove dead `catch_unwind` if size exceeds budget) and add boundary test**
- [ ] **Step 3: Rebuild OHOS `.so` via `bash scripts/build-ohos-host.sh` and check size budget**
- [ ] **Step 4: Commit** `fix(ohos): establish real FFI panic boundary within 2.5 MB stripped size budget`

### Task 4: Add `HarmonyOS-PC` `window.createWindow` Multi-Window Contract & Gate Log (`SPEC-V5-02-R4`)

**Files:**
- Modify: `crates/forma-platform/src/harmonyos/desktop_2in1.rs`
- Modify: `examples/forma-ohos-host/entry/src/main/ets/entryability/EntryAbility.ets`
- Create: `docs/acceptance/wave-43-ohos-abi-v3-log.md`

**Deliverables (产物):**
- `window.createWindow` PC multi-window creation/close API with explicit `Mobile` rejection
- `docs/acceptance/wave-43-ohos-abi-v3-log.md`

**Acceptance Criteria (验收标准):**
- `EntryAbility.ets` contains `window.createWindow`
- `cargo test -p forma-platform harmonyos::desktop_2in1` verifies PC multi-window create/close and Mobile rejection
- Full dual-OS Wave Exit Gate green

- [ ] **Step 1: Write failing PC multi-window and Mobile rejection tests**
- [ ] **Step 2: Implement `desktop_2in1.rs` and `EntryAbility.ets` multi-window hooks**
- [ ] **Step 3: Run dual-OS Wave Exit Gate + cross-compile check; save `docs/acceptance/wave-43-ohos-abi-v3-log.md`**
- [ ] **Step 4: Commit** `feat(ohos-pc): add multi-window createWindow contract and Wave 43 gate log`
