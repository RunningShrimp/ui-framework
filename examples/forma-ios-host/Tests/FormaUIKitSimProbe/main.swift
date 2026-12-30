#if canImport(UIKit)
import Foundation
import QuartzCore
import UIKit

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

    // 6. Teardown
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
