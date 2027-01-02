#if canImport(UIKit)
import CoreGraphics
import FormaUniFFI
import Foundation
import ImageIO
import QuartzCore
import UIKit
import UniformTypeIdentifiers

private func simAppendU16(_ out: inout [UInt8], _ value: UInt16) {
    withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) }
}

private func simAppendU32(_ out: inout [UInt8], _ value: UInt32) {
    withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) }
}

private func simAppendF32(_ out: inout [UInt8], _ value: Float) {
    simAppendU32(&out, value.bitPattern)
}

private func simAppendStr(_ out: inout [UInt8], _ text: String) {
    let utf8 = Array(text.utf8)
    simAppendU32(&out, UInt32(utf8.count))
    out.append(contentsOf: utf8)
}

private func makeSimFuicTextInputBatch(text: String = "Hi", label: String = "Name") -> Data {
    var body: [UInt8] = []
    let commandCount: UInt32 = 7

    // 1. CreateNode(id=1, View, key="root")
    body.append(0x01); simAppendU32(&body, 1); body.append(0); body.append(1); simAppendStr(&body, "root")
    // 2. SetModifiers(id=1, Replace, 5 ops: Width, Height, Padding, Direction=Column, AxRole=Generic)
    body.append(0x02); simAppendU32(&body, 1); body.append(0); simAppendU32(&body, 5)
    body.append(0x01); body.append(0); simAppendF32(&body, 320)
    body.append(0x02); body.append(0); simAppendF32(&body, 160)
    body.append(0x06); simAppendF32(&body, 16); simAppendF32(&body, 16); simAppendF32(&body, 16); simAppendF32(&body, 16)
    body.append(0x09); body.append(1)
    body.append(contentsOf: [0x50, 0])

    // 3. CreateNode(id=2, Input, key="name-input")
    body.append(0x01); simAppendU32(&body, 2); body.append(3); body.append(1); simAppendStr(&body, "name-input")
    // 4. SetModifiers(id=2, Replace, 7 ops: Width, Height, Bg, Fg, AxRole=TextInput, AxName, Focusable)
    body.append(0x02); simAppendU32(&body, 2); body.append(0); simAppendU32(&body, 7)
    body.append(0x01); body.append(0); simAppendF32(&body, 240)
    body.append(0x02); body.append(0); simAppendF32(&body, 40)
    body.append(contentsOf: [0x10, 0, 255, 255, 255, 255])
    body.append(contentsOf: [0x11, 0, 17, 24, 39, 255])
    body.append(contentsOf: [0x50, 2])
    body.append(0x51); simAppendStr(&body, label)
    body.append(contentsOf: [0x55, 1])

    // 5. SetText(id=2, text, Body=3, multiline=false)
    body.append(0x03); simAppendU32(&body, 2); simAppendStr(&body, text); simAppendU16(&body, 3); body.append(0)
    // 6. InsertChild(parent=1, child=2, index=nil)
    body.append(0x04); simAppendU32(&body, 1); simAppendU32(&body, 2); body.append(0)
    // 7. Commit(root=1)
    body.append(0x0A); simAppendU32(&body, 1)

    var out: [UInt8] = Array("FUIC".utf8)
    out.append(contentsOf: [2, 0])
    simAppendU32(&out, commandCount)
    out.append(contentsOf: body)
    return Data(out)
}

private enum SimCaptureError: Error {
    case invalidDimensions(UInt32, UInt32)
    case rgbaLengthMismatch(Int, Int)
    case blankFrame
    case imageCreateFailed
    case destinationCreateFailed
    case finalizeFailed
}

private func writeDeterministicSimCapturePng(to outPath: String) throws -> (width: Int, height: Int) {
    let captureBridge = try FormaUniffiBridge(width: 320, height: 240, platform: .ios)
    _ = try captureBridge.applyFuic(makeSimFuicTextInputBatch(text: "Hi", label: "Name"))
    _ = try captureBridge.tick()
    let frame = try captureBridge.session.renderRgba()
    let width = Int(frame.width)
    let height = Int(frame.height)
    guard width > 0, height > 0 else {
        throw SimCaptureError.invalidDimensions(frame.width, frame.height)
    }
    let expectedBytes = width * height * 4
    let rawBytes = [UInt8](frame.rgba)
    guard rawBytes.count == expectedBytes else {
        throw SimCaptureError.rgbaLengthMismatch(rawBytes.count, expectedBytes)
    }
    let firstPixel = rawBytes[0..<4]
    var hasVariation = false
    var idx = 4
    while idx < rawBytes.count {
        if rawBytes[idx..<(idx + 4)] != firstPixel {
            hasVariation = true
            break
        }
        idx += 4
    }
    guard hasVariation else {
        throw SimCaptureError.blankFrame
    }

    let outUrl = URL(fileURLWithPath: outPath)
    let parentDir = outUrl.deletingLastPathComponent()
    try FileManager.default.createDirectory(at: parentDir, withIntermediateDirectories: true)

    let cfData = Data(rawBytes) as CFData
    guard let provider = CGDataProvider(data: cfData),
          let cgImage = CGImage(
              width: width,
              height: height,
              bitsPerComponent: 8,
              bitsPerPixel: 32,
              bytesPerRow: width * 4,
              space: CGColorSpaceCreateDeviceRGB(),
              bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
              provider: provider,
              decode: nil,
              shouldInterpolate: false,
              intent: .defaultIntent
          ) else {
        throw SimCaptureError.imageCreateFailed
    }
    guard let destination = CGImageDestinationCreateWithURL(
        outUrl as CFURL,
        UTType.png.identifier as CFString,
        1,
        nil
    ) else {
        throw SimCaptureError.destinationCreateFailed
    }
    CGImageDestinationAddImage(destination, cgImage, nil)
    guard CGImageDestinationFinalize(destination) else {
        throw SimCaptureError.finalizeFailed
    }
    return (width, height)
}

@MainActor
private func runProbe() {
    var passedChecks = 0

    func expect(_ condition: Bool, _ message: String) {
        if condition {
            passedChecks += 1
            return
        }
        let line = "FORMA_IOS_UIKIT_SIM_PROBE FAIL: \(message)\n"
        if let data = line.data(using: .utf8) {
            FileHandle.standardError.write(data)
        }
        exit(1)
    }

    // 1. FormaTextPosition & FormaTextRange invariants
    expect(FormaTextPosition(offset: -5).offset == 0, "negative FormaTextPosition offset clamps to 0")
    expect(FormaTextPosition(offset: 7).offset == 7, "positive FormaTextPosition offset preserved")

    let clampedRange = FormaTextRange(startOffset: -3, endOffset: -1)
    expect(
        clampedRange.startOffset == 0 && clampedRange.endOffset == 0 && clampedRange.isEmpty,
        "negative FormaTextRange clamps to empty 0..0"
    )
    let invertedRange = FormaTextRange(startOffset: 5, endOffset: 2)
    expect(
        invertedRange.startOffset == 5 && invertedRange.endOffset == 5 && invertedRange.isEmpty,
        "inverted FormaTextRange clamps end to start"
    )

    if let validRange = FormaTextRange(nsRange: NSRange(location: 2, length: 4)) {
        expect(
            validRange.startOffset == 2
                && validRange.endOffset == 6
                && !validRange.isEmpty
                && validRange.nsRange == NSRange(location: 2, length: 4),
            "valid NSRange converts to FormaTextRange"
        )
    } else {
        expect(false, "valid NSRange must succeed")
    }

    if let emptyRange = FormaTextRange(nsRange: NSRange(location: 3, length: 0)) {
        expect(emptyRange.isEmpty, "zero-length FormaTextRange reports isEmpty == true")
    } else {
        expect(false, "zero-length NSRange must succeed")
    }

    expect(
        FormaTextRange(nsRange: NSRange(location: NSNotFound, length: 1)) == nil,
        "FormaTextRange rejects NSNotFound"
    )
    expect(
        FormaTextRange(nsRange: NSRange(location: -1, length: 2)) == nil,
        "FormaTextRange rejects negative location"
    )
    expect(
        FormaTextRange(nsRange: NSRange(location: 2, length: -1)) == nil,
        "FormaTextRange rejects negative length"
    )
    expect(
        FormaTextRange(nsRange: NSRange(location: Int.max, length: 1)) == nil,
        "FormaTextRange rejects location + length overflow"
    )

    // 2. FormaEnvironmentState mapping from UITraitCollection + reduceMotion
    let darkHighContrast = UITraitCollection { traits in
        traits.userInterfaceStyle = .dark
        traits.accessibilityContrast = .high
    }
    let darkEnv = FormaEnvironmentState.from(traitCollection: darkHighContrast, reduceMotion: true)
    expect(
        darkEnv.isDark && darkEnv.highContrast && darkEnv.reduceMotion,
        "dark + high-contrast traits with reduceMotion map to all true flags"
    )

    let lightNormal = UITraitCollection { traits in
        traits.userInterfaceStyle = .light
        traits.accessibilityContrast = .normal
    }
    let lightEnv = FormaEnvironmentState.from(traitCollection: lightNormal, reduceMotion: false)
    expect(
        !lightEnv.isDark && !lightEnv.highContrast && !lightEnv.reduceMotion,
        "light + normal-contrast traits without reduceMotion map to all false flags"
    )

    // 3. FormaMetalView backing layer and responder configuration
    let sceneId = "uikit-sim-probe-scene"
    let registry = FormaSceneRegistry()
    do {
        try registry.createScene(
            id: sceneId,
            size: FormaViewportSize(width: 390, height: 844),
            scaleFactor: 3.0,
            safeInsets: .zero,
            environment: darkEnv
        )
        passedChecks += 1
    } catch {
        expect(false, "createScene failed: \(error)")
        return
    }

    let view = FormaMetalView(
        sceneId: sceneId,
        registry: registry,
        frame: CGRect(x: 0, y: 0, width: 390, height: 844)
    )
    expect(FormaMetalView.layerClass == CAMetalLayer.self, "FormaMetalView uses CAMetalLayer")
    expect(view.metalLayer?.pixelFormat == .bgra8Unorm, "metalLayer pixelFormat is bgra8Unorm")
    expect(view.canBecomeFirstResponder, "FormaMetalView canBecomeFirstResponder")
    expect(view.isMultipleTouchEnabled, "FormaMetalView enables multi-touch")

    // 4. UITextInput IME roundtrip
    expect(!view.hasText, "initial IME buffer hasText == false")
    view.setMarkedText("ok", selectedRange: NSRange(location: 2, length: 0))
    if let pending = view.markedTextRange as? FormaTextRange {
        expect(
            pending.startOffset == 0 && pending.endOffset == 2 && !pending.isEmpty,
            "setMarkedText before unmarkText produces active markedTextRange 0..2"
        )
    } else {
        expect(false, "markedTextRange must be non-nil before unmarkText")
    }
    view.unmarkText()
    expect(view.markedTextRange == nil, "unmarkText clears active markedTextRange")
    if let unmarkedFullRange = view.textRange(from: view.beginningOfDocument, to: view.endOfDocument) {
        expect(view.text(in: unmarkedFullRange) == "ok", "unmarkText commits active marked text")
    } else {
        expect(false, "textRange(from:to:) returned nil after unmarkText")
    }
    view.deleteBackward()
    view.deleteBackward()
    expect(!view.hasText, "deleteBackward empties text committed by unmarkText")

    view.setMarkedText("ni", selectedRange: NSRange(location: 2, length: 0))
    if let marked = view.markedTextRange as? FormaTextRange {
        expect(
            marked.startOffset == 0 && marked.endOffset == 2 && !marked.isEmpty,
            "setMarkedText produces active markedTextRange 0..2"
        )
    } else {
        expect(false, "markedTextRange must be non-nil during composition")
    }

    view.insertText("你")
    expect(view.markedTextRange == nil, "insertText clears markedTextRange")
    expect(view.hasText, "hasText == true after commit")

    if let fullRange = view.textRange(from: view.beginningOfDocument, to: view.endOfDocument) {
        expect(view.text(in: fullRange) == "你", "text(in:) returns committed text")
    } else {
        expect(false, "textRange(from:to:) returned nil for full document")
    }

    if let initialSelection = view.selectedTextRange as? FormaTextRange {
        expect(
            initialSelection.startOffset == 1 && initialSelection.endOffset == 1 && initialSelection.isEmpty,
            "selectedTextRange sits at end of committed text"
        )
    } else {
        expect(false, "selectedTextRange getter returned nil or unexpected type")
    }

    view.selectedTextRange = FormaTextRange(startOffset: 0, endOffset: 0)
    if let movedStart = view.selectedTextRange as? FormaTextRange {
        expect(
            movedStart.startOffset == 0 && movedStart.endOffset == 0,
            "selectedTextRange setter moves caret to 0"
        )
    } else {
        expect(false, "selectedTextRange getter after moving to 0 failed")
    }

    view.selectedTextRange = FormaTextRange(startOffset: 1, endOffset: 1)
    if let movedEnd = view.selectedTextRange as? FormaTextRange {
        expect(
            movedEnd.startOffset == 1 && movedEnd.endOffset == 1,
            "selectedTextRange setter moves caret back to 1"
        )
    } else {
        expect(false, "selectedTextRange getter after moving to 1 failed")
    }

    view.deleteBackward()
    expect(!view.hasText, "deleteBackward empties committed text")

    // 5. VoiceOver accessibility element projection and activation
    let axNodes = [
        FormaAxNode(
            id: 101,
            role: .button,
            label: "Submit",
            value: "Ready",
            frame: FormaRect(x: 10, y: 20, width: 120, height: 44),
            enabled: true
        ),
        FormaAxNode(
            id: 102,
            role: .staticText,
            label: "Status",
            value: "Idle",
            frame: FormaRect(x: 10, y: 80, width: 200, height: 24),
            enabled: true
        ),
    ]
    do {
        try registry.updateAxTree(sceneId: sceneId, nodes: axNodes)
        passedChecks += 1
    } catch {
        expect(false, "updateAxTree failed: \(error)")
        return
    }

    let elements = view.buildAccessibilityElements()
    expect(elements.count == 2, "buildAccessibilityElements returns 2 elements")
    if elements.count == 2 {
        let button = elements[0]
        expect(button.accessibilityIdentifier == "forma-node-101", "button identifier matches node id")
        expect(button.accessibilityLabel == "Submit", "button label matches")
        expect(button.accessibilityValue == "Ready", "button value matches")
        expect(button.accessibilityTraits.contains(.button), "button has .button trait")

        let label = elements[1]
        expect(label.accessibilityIdentifier == "forma-node-102", "staticText identifier matches node id")
        expect(label.accessibilityLabel == "Status", "staticText label matches")
        expect(label.accessibilityTraits.contains(.staticText), "staticText has .staticText trait")
        expect(!label.accessibilityTraits.contains(.button), "staticText omits .button trait")

        expect(button.accessibilityActivate(), "default accessibilityActivate records in registry")
        expect(
            registry.scene(id: sceneId)?.activatedAxIds == [101],
            "registry recorded activated node 101"
        )

        var callbackNodeId: UInt64?
        view.onAccessibilityActivate = { nodeId in
            callbackNodeId = nodeId
            return true
        }
        expect(button.accessibilityActivate(), "custom onAccessibilityActivate returns true")
        expect(callbackNodeId == 101, "custom onAccessibilityActivate receives node 101")
    }

    // 5b. UITextInput geometry pre-sync, post-sync, multi-line selection, NaN closestPosition, ProMotion 120Hz, IosSurface bridge
    let preCaret = view.caretRect(for: view.beginningOfDocument)
    let preFirst = view.firstRect(for: FormaTextRange(startOffset: 0, endOffset: 2))
    expect(preCaret != .zero && preCaret.width > 0 && preCaret.height > 0, "pre-sync caretRect is non-zero")
    expect(preFirst != .zero && preFirst.width > 0 && preFirst.height > 0, "pre-sync firstRect is non-zero")
    expect(
        view.selectionRects(for: FormaTextRange(startOffset: 0, endOffset: 0)).isEmpty,
        "pre-sync empty selectionRects returns []"
    )
    expect(
        view.selectionRects(for: FormaTextRange(startOffset: 0, endOffset: 2)).count == 1,
        "pre-sync non-empty selectionRects returns safe default rect"
    )

    let line1 = FormaTextRectEntry(
        rect: FormaRect(x: 12, y: 24, width: 100, height: 22),
        utf16Start: 0,
        utf16End: 5,
        containsStart: true,
        containsEnd: false,
        isRightToLeft: false
    )
    let line2 = FormaTextRectEntry(
        rect: FormaRect(x: 12, y: 46, width: 64, height: 22),
        utf16Start: 5,
        utf16End: 10,
        containsStart: false,
        containsEnd: true,
        isRightToLeft: false
    )
    let syncedSnap = FormaTextGeometrySnapshot(
        nodeId: 77,
        text: "Hello\ntest",
        caretUtf16Offset: 2,
        caretRect: FormaRect(x: 34, y: 24, width: 2, height: 22),
        selectionUtf16Range: NSRange(location: 1, length: 7),
        selectionRects: [line1, line2],
        glyphRects: [
            FormaTextGlyphBounds(utf16Start: 0, utf16End: 1, rect: FormaRect(x: 12, y: 24, width: 10, height: 22)),
            FormaTextGlyphBounds(utf16Start: 1, utf16End: 2, rect: FormaRect(x: 22, y: 24, width: 10, height: 22)),
        ]
    )
    do {
        try registry.updateTextGeometry(sceneId: sceneId, snapshot: syncedSnap)
        passedChecks += 1
    } catch {
        expect(false, "updateTextGeometry failed: \(error)")
        return
    }
    let postCaret = view.caretRect(for: FormaTextPosition(offset: 2))
    expect(postCaret == CGRect(x: 34, y: 24, width: 2, height: 22), "post-sync caretRect matches synced geometry")
    let postRange = FormaTextRange(startOffset: 1, endOffset: 8)
    let postFirst = view.firstRect(for: postRange)
    expect(postFirst == CGRect(x: 12, y: 24, width: 100, height: 22), "post-sync firstRect matches line 1")
    let postSel = view.selectionRects(for: postRange)
    expect(postSel.count == 2, "multi-line selectionRects returns both lines")
    expect(
        postSel.first?.containsStart == true && postSel.last?.containsEnd == true,
        "multi-line selectionRects preserves start/end markers"
    )
    expect(view.closestPosition(to: CGPoint(x: CGFloat.nan, y: 24)) == nil, "closestPosition returns nil for NaN")
    if let hitPos = view.closestPosition(to: CGPoint(x: 25, y: 30)) as? FormaTextPosition {
        expect(hitPos.offset == 1, "closestPosition resolves finite glyph hit offset")
    } else {
        expect(false, "closestPosition returned nil for finite glyph hit")
    }
    if let clampedPos = view.closestPosition(
        to: CGPoint(x: 25, y: 30),
        within: FormaTextRange(startOffset: 3, endOffset: 6)
    ) as? FormaTextPosition {
        expect(clampedPos.offset == 3, "closestPosition(to:within:) clamps offset into range")
    } else {
        expect(false, "closestPosition(to:within:) returned nil")
    }

    let range = FormaDisplayLinkPacer.preferredFrameRateRange
    expect(range.minimum == 60 && range.maximum == 120 && range.preferred == 120, "ProMotion range is 60..=120/120")
    let dummyLink = CADisplayLink(target: view, selector: #selector(UIView.setNeedsDisplay as (UIView) -> () -> Void))
    FormaMetalView.applyPreferredFrameRateRange(to: dummyLink)
    expect(
        dummyLink.preferredFrameRateRange.maximum == 120 && dummyLink.preferredFrameRateRange.preferred == 120,
        "CADisplayLink applies 120Hz preferredFrameRateRange"
    )
    dummyLink.invalidate()

    do {
        let bridge = try FormaUniffiBridge(width: 390, height: 844, platform: .ios)
        expect(try bridge.iosSurface.platformSupported(), "FormaIosSurfaceBridge reports platformSupported == true on iOS Simulator")
        expect(try bridge.iosSurface.capabilitiesBits() != 0, "FormaIosSurfaceBridge reports non-zero capabilities on iOS Simulator")
        _ = try bridge.applyFuic(makeSimFuicTextInputBatch(text: "Hi", label: "Name"))
        _ = try bridge.tick()
        try bridge.session.dispatchKey(
            key: .tab,
            pressed: true,
            modifiers: FfiModifiers(shift: false, ctrl: false, alt: false, meta: false)
        )
        _ = try bridge.tick()
        try bridge.syncInto(registry: registry, sceneId: sceneId)
        view.uniffiBridge = bridge

        if let liveSession = registry.scene(id: sceneId),
           let liveAx = liveSession.axNodes.first(where: { $0.role == .textField }),
           let liveGeom = liveSession.textGeometry {
            expect(liveAx.label == "Name" && liveAx.focused, "live Rust AX JSON decodes focused TextInput")
            expect(liveGeom.text == "Hi", "live Rust text geometry preserves text content")
            let liveCaret = view.caretRect(for: view.beginningOfDocument)
            let liveFirst = view.firstRect(for: FormaTextRange(startOffset: 0, endOffset: 2))
            expect(liveCaret != .zero && liveCaret.width > 0 && liveCaret.height > 0, "live synced caretRect is non-zero")
            expect(liveFirst != .zero && liveFirst.width > 0 && liveFirst.height > 0, "live synced firstRect is non-zero")
            expect(
                view.closestPosition(to: CGPoint(x: CGFloat.nan, y: liveCaret.midY)) == nil,
                "live uniffiBridge closestPosition returns nil for NaN"
            )
            if let liveHit = view.closestPosition(to: CGPoint(x: liveCaret.minX, y: liveCaret.midY)) as? FormaTextPosition {
                expect(
                    liveHit.offset >= 0 && liveHit.offset <= liveGeom.text.utf16.count,
                    "live uniffiBridge closestPosition resolves valid finite UTF-16 offset"
                )
            } else {
                expect(false, "live uniffiBridge closestPosition returned nil for finite caret point")
            }
        } else {
            expect(false, "live syncInto missing focused textField AX node or textGeometry")
        }
        view.uniffiBridge = nil
        passedChecks += 1
    } catch {
        expect(false, "FormaUniffiBridge simulator check failed: \(error)")
        return
    }

    // 6. Optional deterministic sim golden frame capture (zero status-bar clock drift)
    if let captureOut = ProcessInfo.processInfo.environment["FORMA_IOS_SIM_CAPTURE_OUT"],
       !captureOut.isEmpty {
        do {
            let size = try writeDeterministicSimCapturePng(to: captureOut)
            print("FORMA_IOS_SIM_CAPTURE_WRITTEN path=\(captureOut) size=\(size.width)x\(size.height)")
            passedChecks += 1
        } catch {
            expect(false, "writeDeterministicSimCapturePng failed: \(error)")
            return
        }
    }

    // 7. Teardown
    view.teardown()
    registry.destroyScene(id: sceneId)
    expect(registry.scene(id: sceneId) == nil, "destroyScene removes probe session")

    print("FORMA_IOS_UIKIT_SIM_PROBE PASS checks=\(passedChecks)")
}

MainActor.assumeIsolated {
    runProbe()
}
#else
import Foundation

print("FORMA_IOS_UIKIT_SIM_PROBE SKIP (UIKit unavailable)")
#endif
