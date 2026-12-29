# Forma-HMI-Twin (`apps/forma-hmi-twin/`)

Standalone dual-target reference app implementing `SPEC-V3-05` `R2` (`AC2`) across a single shared Rust domain layer (`src/domain/`), keeping core `crates/` locked at `11` (`ADR-018`).

## Verified Today (Software / Headless)

- **Shared domain (`src/domain/`)**: zero-UI/zero-OS telemetry sliding window, 4-tier SCADA alarm register with interlock derivation, `SafetyBounds` hard clamping (`is_finite()`), `TwinDeltaFrame`, and `FHMC` route-whitelisted `ContinuityEnvelope` projection (`<= 128 KiB`).
- **Non-bypassable 5-step calibration pipeline (`src/domain/calibration.rs`)**:
  1. `DeviceMode` interlock check (`InterlockLocked` / `EmergencyStop` rejected)
  2. `SafetyBounds` finiteness & range check (`NaN` / `Inf` / out-of-range rejected)
  3. Proposal-bound, single-use, TTL-enforced `HitlLedger::redeem` check (missing, wrong-proposal TOCTOU, expired, or replayed proofs burned & rejected)
  4. `TransactionLog` rollback checkpoint (snapshot ring capped at `256`)
  5. FIPS 180-4 SHA-256 hash-chained `AuditJournal` sealing (in-memory chain + optional persistent JSONL directory)
- **Device target (`--no-default-features --features device`)**: headless `800×480` 3-page layout (`1:Overview`, `2:Alarms`, `3:HITL`), `embedded_hmi_pack()` theme (`|APCA Lc| >= 75` on `Text`/`Background` and `Text`/`Surface`), `>= 48×48 dp` touch targets on all 3 pages, triple encoding (color + icon + text), non-blocking `Local Autonomous` badge, kernel approval shield blocking `InputSource::Agent` synthetic clicks, disabled Approve action when blocked, and `forma-render-embedded::StripRenderer` budget check (`128×64` Mono1bpp = `128 B`, `320×240` RGB565 10-row strip = `6400 B <= 8192 B`).
- **Console target (`--features console`)**: headless `1280×800` 4-zone companion desktop / HarmonyOS PC `2in1` workspace reusing `recipes/{dashboard-kpi,charts,ai-chat-stream}`, kernel approval shield blocking `InputSource::Agent` synthetic clicks, disabled Approve action under interlock, and `TransactionLog` rollback history.
- **Python HIL suite (`hil/test_hmi_twin.py`)**: drives the compiled Rust binary (`--hil-scenario all`) for fault/interlock, out-of-bounds/NaN, HITL TOCTOU/expiry/replay/rollback, `FHMC` whitelist, and offline autonomous queue assertions.

## Pending Hardware / Native Build

- **`pending-hardware`**: physical Raspberry Pi DRM/KMS (`ATOMIC` -> `PAGE_FLIP` -> `FbdevSurface`) live presentation, `< 100 ms` cold boot measurement, `evdev` hotplug `ENODEV` recovery, offline `forma bake-font` `HMI_CJK_16` CJK bitmap font rendering, and live HarmonyOS `onContinue` runtime delivery have not been executed on physical hardware in this macOS workspace.
- **`pending-native-build`**: `test_uniffi_native_harness_smoke` skips gracefully when the compiled `bindings/forma-uniffi` Python cdylib is not installed in the host environment.

## Commands

```bash
cargo fmt --manifest-path apps/forma-hmi-twin/Cargo.toml --check
cargo clippy --manifest-path apps/forma-hmi-twin/Cargo.toml --all-targets --offline --no-default-features --features device -- -D warnings
cargo clippy --manifest-path apps/forma-hmi-twin/Cargo.toml --all-targets --offline --features console -- -D warnings
cargo test --manifest-path apps/forma-hmi-twin/Cargo.toml --offline --no-default-features --features device
cargo test --manifest-path apps/forma-hmi-twin/Cargo.toml --offline --features console
PYTHONDONTWRITEBYTECODE=1 python3 -B -m unittest discover -s apps/forma-hmi-twin/hil -v
cargo run -q -p forma-cli -- arch-lint
```
