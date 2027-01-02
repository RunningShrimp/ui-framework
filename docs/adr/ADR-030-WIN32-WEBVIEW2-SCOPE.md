# ADR-030: Win32 Hybrid Host WebView2 Scope (`HWND + DirectComposition` vs `ICoreWebView2Controller`)

- **Status**: Accepted (Wave 51 Task 5, `SPEC-V6-04-R5`, `P1-3`, `FG-04`)
- **Date**: 2027-01-02
- **Related**: [ADR-008](./ADR-008-native-window-backend-and-unsafe-boundary.md) · [ADR-017](./ADR-017-CODE-IS-A-LIABILITY.md) · [ADR-018](./ADR-018-RADICAL-REFACTOR-AND-BOUNDARY-CONSOLIDATION.md) · [ADR-025](./ADR-025-V1-API-STABILITY-CONTRACT.md) · [SPEC-V6-04](../sdd/v6/SPEC-V6-04-DESKTOP-MOBILE-SHELL-THEMES-AND-LIVE-A11Y.md)
- **Enforcement**: [`crates/forma-platform/src/win32/ffi.rs`](../../crates/forma-platform/src/win32/ffi.rs) (`ensure_win32_hybrid_libs`, `win32_hybrid_runtime_available`), [`crates/forma-platform/src/win32/hybrid.rs`](../../crates/forma-platform/src/win32/hybrid.rs) (`Win32HybridSurfaceHost`)

## Context (`FG-04`)

Wave 44 added `Win32HybridSurfaceHost` backed by nested child `HWND`s, GDI region clipping (`CreateRoundRectRgn` / `CombineRgn`), and lazy runtime loading of `dcomp.dll` (`DCompositionCreateDevice2`, `IDCompositionDesktopDevice`, `IDCompositionTarget`). However, `crates/forma-platform/src/win32/ffi.rs` (`ensure_win32_hybrid_libs`) also performed a bare `LoadLibraryW("WebView2Loader.dll")` → `GetProcAddress("CreateCoreWebView2EnvironmentWithOptions")` → immediate `FreeLibrary` probe without retaining any function pointer or implementing any `ICoreWebView2Environment` / `ICoreWebView2Controller` COM lifecycle.

Audit item `FG-04` flagged this as misleading fake-green: `Win32HybridSurfaceHost::runtime_available()` could report `false` solely because `WebView2Loader.dll` was absent even when `dcomp.dll` was usable, or report `true` while never embedding WebView2.

`SPEC-V6-04-R5` requires locking one of two explicit branches before editing `win32/ffi.rs`:

1. **Branch A — Full `ICoreWebView2Controller` COM wrapper**: Introduce `ICoreWebView2Environment`, `ICoreWebView2Controller`, completion handler COM objects, async STA message-pump lifecycle, runtime download/missing-DLL fallback, and child `HWND` resize/visibility synchronization.
2. **Branch B — Honest scope convergence to nested child `HWND` + `DirectComposition` (`dcomp.dll`)**: Remove the bare `LoadLibraryW("WebView2Loader.dll")` + `FreeLibrary` probe and update `Win32HybridSurfaceHost` documentation and `runtime_available()` to reflect `dcomp.dll` availability exclusively.

## Decision

**Accept Branch B**: Converge Win32 hybrid host scope in `forma-platform` to **nested child `HWND` + `DirectComposition` (`dcomp.dll`)**, and remove the misleading `WebView2Loader.dll` probe completely.

Specifically:

1. Remove `WebView2Loader.dll` `LoadLibraryW` / `GetProcAddress("CreateCoreWebView2EnvironmentWithOptions")` / `FreeLibrary` and the `webview2_available` field from `Win32HybridLibs` in `crates/forma-platform/src/win32/ffi.rs`.
2. `win32_hybrid_runtime_available()` returns `ensure_win32_hybrid_libs().dcomp_create_device2.is_some()`, truthfully reporting whether DirectComposition (`dcomp.dll`) is available to accompany nested child `HWND`s.
3. Update `crates/forma-platform/src/win32/hybrid.rs` doc comments so no comment or public doc claims WebView2 embedding or probes `WebView2Loader.dll`.
4. Do **not** add WebView2 crates, NuGet loaders, or hand-authored `ICoreWebView2*` IDL/COM vtables to `forma-platform`.

## Rationale

- **Honesty over fake-green (`FG-04`)**: Removing the probe-then-unload call guarantees `runtime_available()` matches the exact capability actually implemented (`HWND` + `dcomp.dll`).
- **Zero dependency bloat & `ADR-017` ("Code is a liability")**: Shipping full WebView2 embedding requires either an external `webview2-com` crate (plus `windows` crate duplication in `Cargo.lock`) or hundreds of lines of brittle hand-transcribed COM completion-handler vtables, plus Evergreen Runtime distribution assumptions outside `forma-platform`'s zero-extra-dep contract.
- **Clean extension seam**: `Win32HybridSurfaceHost` still manages arbitrary native child `HWND`s (`set_parent`, `mount`, clip regions, z-order stacking, `DirectComposition` visuals). An application or future optional extension crate that actually wants WebView2 can host a WebView2 controller inside its own child `HWND` without forcing `WebView2Loader.dll` onto `forma-platform`.

## Consequences

- `grep -rn "WebView2Loader" crates/forma-platform/src/win32/` returns `0` hits.
- On Windows runners without WebView2 Evergreen / `WebView2Loader.dll`, `Win32HybridSurfaceHost::runtime_available()` now truthfully reports `dcomp.dll` availability rather than falsely returning `false`.
- Applications requiring embedded Chromium/Edge WebView2 must opt into a dedicated host-level adapter or revisit this decision with a new ADR that registers its dependencies in `docs/design/DEPENDENCY-REGISTRY.md`.
- Windows runtime verification of child `HWND` + `dcomp.dll` remains tracked under `PENDING-CI-WINDOWS` when developed on non-Windows hosts.
