# FormaUI HarmonyOS NEXT Stage Host (`examples/forma-ohos-host`)

Stage-model ArkTS + `XComponent` host project for HarmonyOS NEXT (`phone`, `tablet`, and `2in1` PC targets), backed by `bindings/forma-ohos-napi` (`#![deny(unsafe_code)]`).

## Architecture

- `entry/src/main/ets/entryability/EntryAbility.ets`: Stage `UIAbility` wiring `AvoidArea`, `windowSizeChange` (`2in1` resize), `onConfigurationUpdate` (dark mode), and `onContinue` / `onCreate` (`FHMC` continuity stub).
- `entry/src/main/ets/pages/Index.ets`: Full-bleed `<XComponent({ id: 'forma_surface', type: XComponentType.SURFACE, libraryname: 'forma_ohos_host' })>` mounting the native surface.
- `entry/src/main/cpp/forma_xcomponent_napi.cpp`: `OH_NativeXComponent` + NAPI glue library (`libforma_ohos_host.so`). Handles `OnSurfaceCreated`, `OnSurfaceChanged`, `OnSurfaceDestroyed`, and `DispatchTouchEvent`; presents RGBA8 frames via `OH_NativeWindow` with `fence_fd` polling, `BufferHandle` stride/size bounds checking, `mmap`/`munmap` fallback, and `AbortBuffer` on every failure path. Emits `hilog` markers under domain `0xF026` / tag `FORMA_OHOS`:
  - `FORMA_OHOS_HOST_READY`
  - `FORMA_OHOS_SURFACE_CREATED`
  - `FORMA_OHOS_FRAME_PRESENTED`
- `libs/arm64-v8a/libforma_ohos_napi.so`: Safe Rust `forma-ohos-napi` cdylib (`FUIC v2`, `FUEV v2`, `FHMC`, `CpuBackend` RGBA rendering, IME, dark mode, and accessibility summary).

## Build & Verify

Unsigned `.hap` build (default output `/tmp/forma-ohos-host-build`):

```bash
bash scripts/build-ohos-host.sh --out /tmp/forma-ohos-host-build
```

Sign with ephemeral external dev certificates and verify live on a DevEco emulator (requires no Parallels VM running concurrently):

```bash
bash scripts/build-ohos-host.sh --sign-and-test --emulator "Mate 90 Pro" --hdc-port 10002
```

For DevEco Studio / `hvigorw`, open `examples/forma-ohos-host` directly and configure signing strictly through local IDE/CI secrets — zero keys, certificates, or passwords are checked into the repository (`SPEC-V3-03-R4`).
