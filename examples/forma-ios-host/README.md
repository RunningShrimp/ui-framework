# FormaUI iOS Native Host (`examples/forma-ios-host`)

Swift 6 SwiftPM package providing:

- **Platform-neutral core** (`Sources/FormaIosHost/FormaHostCore.swift`):
  - `FormaSafeInsets`, `FormaViewportSize`, `FormaEnvironmentState`, `FormaAxNode`, `FormaAccessibilityProjection`
  - `FormaImeState` (`UITextInput` marked-text / commit / cancel / backspace state machine)
  - `FormaDisplayLinkPacer` (dirty-driven frame pacing with rendered/skipped counters)
  - `FormaHostSession` and `FormaSceneRegistry` (thread-safe multi-scene isolation for iPadOS `UIWindowScene`)
- **UIKit / Metal shell** (`Sources/FormaIosHost/FormaUIKitHost.swift`, guarded by `#if canImport(UIKit)`):
  - `FormaSceneDelegate` allocating and cleaning up an isolated `FormaHostSession` per `UIWindowScene`
  - `FormaMetalView` backed by `CAMetalLayer`, weak-proxy `CADisplayLink` loop, iOS 17 `registerForTraitChanges`, `safeAreaInsetsDidChange`, multi-touch forwarding, `UITextInput` conformance, and `UIAccessibilityElement` VoiceOver projection.

## Verification

Run the platform-neutral core unit tests on macOS:

```bash
swift test --package-path examples/forma-ios-host
```

Typecheck all sources against the iOS Simulator SDK with Swift 6 strict concurrency:

```bash
xcrun --sdk iphonesimulator swiftc -swift-version 6 -target arm64-apple-ios17.0-simulator -typecheck \
  examples/forma-ios-host/Sources/FormaIosHost/*.swift
```

## UniFFI XCFramework Packaging

Build `FormaUniffi.xcframework` into `/tmp/forma-ios-xcframework` (no binary artifacts are written into git):

```bash
# Simulator slice only
bash scripts/build-ios-xcframework.sh --sim-only

# Device + Simulator slices into a custom directory
bash scripts/build-ios-xcframework.sh --out /tmp/my-forma-xcframework
```

## QuickJS-NG (`rquickjs`) iOS Simulator Check

Check `forma-runtime-ts` C compilation and bindgen against the iOS Simulator SDK:

```bash
bash scripts/check-ios-rquickjs.sh
```
