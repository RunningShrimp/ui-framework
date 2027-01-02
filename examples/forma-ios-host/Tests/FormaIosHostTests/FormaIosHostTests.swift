import FormaUniFFI
import Foundation
import Testing
@testable import FormaIosHost

private func appendU16(_ out: inout [UInt8], _ value: UInt16) {
    withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) }
}

private func appendU32(_ out: inout [UInt8], _ value: UInt32) {
    withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) }
}

private func appendF32(_ out: inout [UInt8], _ value: Float) {
    appendU32(&out, value.bitPattern)
}

private func appendStr(_ out: inout [UInt8], _ text: String) {
    let utf8 = Array(text.utf8)
    appendU32(&out, UInt32(utf8.count))
    out.append(contentsOf: utf8)
}

private func makeMinimalFuicTextInputBatch(text: String = "Hi", label: String = "Name") -> Data {
    var body: [UInt8] = []
    let commandCount: UInt32 = 7

    // 1. CreateNode(id=1, View, key="root")
    body.append(0x01); appendU32(&body, 1); body.append(0); body.append(1); appendStr(&body, "root")
    // 2. SetModifiers(id=1, Replace, 5 ops: Width, Height, Padding, Direction=Column, AxRole=Generic)
    body.append(0x02); appendU32(&body, 1); body.append(0); appendU32(&body, 5)
    body.append(0x01); body.append(0); appendF32(&body, 320)
    body.append(0x02); body.append(0); appendF32(&body, 160)
    body.append(0x06); appendF32(&body, 16); appendF32(&body, 16); appendF32(&body, 16); appendF32(&body, 16)
    body.append(0x09); body.append(1)
    body.append(contentsOf: [0x50, 0])

    // 3. CreateNode(id=2, Input, key="name-input")
    body.append(0x01); appendU32(&body, 2); body.append(3); body.append(1); appendStr(&body, "name-input")
    // 4. SetModifiers(id=2, Replace, 7 ops: Width, Height, Bg, Fg, AxRole=TextInput, AxName, Focusable)
    body.append(0x02); appendU32(&body, 2); body.append(0); appendU32(&body, 7)
    body.append(0x01); body.append(0); appendF32(&body, 240)
    body.append(0x02); body.append(0); appendF32(&body, 40)
    body.append(contentsOf: [0x10, 0, 255, 255, 255, 255])
    body.append(contentsOf: [0x11, 0, 17, 24, 39, 255])
    body.append(contentsOf: [0x50, 2])
    body.append(0x51); appendStr(&body, label)
    body.append(contentsOf: [0x55, 1])

    // 5. SetText(id=2, text, Body=3, multiline=false)
    body.append(0x03); appendU32(&body, 2); appendStr(&body, text); appendU16(&body, 3); body.append(0)
    // 6. InsertChild(parent=1, child=2, index=nil)
    body.append(0x04); appendU32(&body, 1); appendU32(&body, 2); body.append(0)
    // 7. Commit(root=1)
    body.append(0x0A); appendU32(&body, 1)

    var out: [UInt8] = Array("FUIC".utf8)
    out.append(contentsOf: [2, 0])
    appendU32(&out, commandCount)
    out.append(contentsOf: body)
    return Data(out)
}

@Suite("FormaIosHost core behavior")
struct FormaIosHostTests {
    @Test("Multi-scene iPadOS sessions remain isolated and clean up on disconnect")
    func multiSceneIsolationAndTeardown() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(
            id: "scene-left",
            size: FormaViewportSize(width: 640, height: 1024),
            scaleFactor: 2.0
        )
        try registry.createScene(
            id: "scene-right",
            size: FormaViewportSize(width: 726, height: 1024),
            scaleFactor: 2.0
        )

        try registry.resize(sceneId: "scene-left", width: 500, height: 1024)
        try registry.setSafeArea(
            sceneId: "scene-right",
            insets: FormaSafeInsets(top: 24, leading: 0, bottom: 20, trailing: 16)
        )
        try registry.withIme(sceneId: "scene-left") { ime in
            ime.commitText("Left window")
        }

        let left = try #require(registry.scene(id: "scene-left"))
        let right = try #require(registry.scene(id: "scene-right"))
        #expect(left.viewportSize == FormaViewportSize(width: 500, height: 1024))
        #expect(right.viewportSize == FormaViewportSize(width: 726, height: 1024))
        #expect(left.safeInsets == .zero)
        #expect(right.safeInsets.trailing == 16)
        #expect(left.ime.currentText == "Left window")
        #expect(right.ime.currentText.isEmpty)

        #expect(throws: FormaHostError.sceneAlreadyExists("scene-left")) {
            try registry.createScene(id: "scene-left")
        }

        let removed = registry.destroyScene(id: "scene-left")
        #expect(removed?.id == "scene-left")
        #expect(registry.scene(id: "scene-left") == nil)
        #expect(registry.sceneIds() == ["scene-right"])
        #expect(throws: FormaHostError.sceneNotFound("scene-left")) {
            try registry.resize(sceneId: "scene-left", width: 320, height: 480)
        }
    }

    @Test("Dirty-driven display-link pacer skips clean frames and counts renders")
    func displayLinkDirtyPacing() throws {
        var pacer = FormaDisplayLinkPacer(initiallyDirty: true, minFrameInterval: 1.0 / 120.0)

        let r1 = pacer.shouldRenderFrame(timestamp: 1.000)
        #expect(r1)
        pacer.didRenderFrame()
        #expect(pacer.renderedFrames == 1)
        #expect(pacer.skippedFrames == 0)

        let r2 = pacer.shouldRenderFrame(timestamp: 1.016)
        let r3 = pacer.shouldRenderFrame(timestamp: 1.032)
        #expect(!r2)
        #expect(!r3)
        #expect(pacer.skippedFrames == 2)

        pacer.markDirty()
        let rNan = pacer.shouldRenderFrame(timestamp: .nan)
        let rTooSoon = pacer.shouldRenderFrame(timestamp: 1.002)
        #expect(!rNan)
        #expect(!rTooSoon)
        #expect(pacer.skippedFrames == 4)

        let r4 = pacer.shouldRenderFrame(timestamp: 1.048)
        #expect(r4)
        pacer.didRenderFrame()
        #expect(pacer.renderedFrames == 2)
        #expect(pacer.skippedFrames == 4)
        #expect(pacer.lastFrameTimestamp == 1.048)
    }

    @Test("Scale factor and safe-area guards reject zero, negative, NaN, and infinite values")
    func scaleAndSafeAreaValidationGuards() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(id: "main", size: FormaViewportSize(width: 390, height: 844), scaleFactor: 3.0)

        for invalidScale in [0.0, -2.0, .infinity, -.infinity] {
            #expect(throws: FormaHostError.invalidScaleFactor(invalidScale)) {
                try registry.setScaleFactor(sceneId: "main", scaleFactor: invalidScale)
            }
        }
        do {
            try registry.setScaleFactor(sceneId: "main", scaleFactor: .nan)
            Issue.record("Expected invalidScaleFactor(nan) error")
        } catch let FormaHostError.invalidScaleFactor(value) {
            #expect(value.isNaN)
        }
        #expect(registry.scene(id: "main")?.scaleFactor == 3.0)

        let invalidInsetsList = [
            FormaSafeInsets(top: -1, leading: 0, bottom: 0, trailing: 0),
            FormaSafeInsets(top: 0, leading: 0, bottom: .infinity, trailing: 0),
            FormaSafeInsets(top: 0, leading: 0, bottom: 0, trailing: -.infinity),
        ]
        for bad in invalidInsetsList {
            #expect(throws: FormaHostError.invalidSafeInsets(bad)) {
                try registry.setSafeArea(sceneId: "main", insets: bad)
            }
        }
        do {
            let nanInsets = FormaSafeInsets(top: 0, leading: .nan, bottom: 0, trailing: 0)
            try registry.setSafeArea(sceneId: "main", insets: nanInsets)
            Issue.record("Expected invalidSafeInsets error for NaN leading inset")
        } catch let FormaHostError.invalidSafeInsets(rejected) {
            #expect(rejected.leading.isNaN)
        }

        let valid = FormaSafeInsets(top: 59, leading: 0, bottom: 34, trailing: 0)
        try registry.setSafeArea(sceneId: "main", insets: valid)
        #expect(registry.scene(id: "main")?.safeInsets == valid)
        #expect(throws: FormaHostError.invalidViewportSize(width: -10, height: 844)) {
            try registry.resize(sceneId: "main", width: -10, height: 844)
        }
    }

    @Test("Trait collection environment updates propagate dark mode, contrast, and reduce motion")
    func environmentStateUpdates() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(id: "main")
        #expect(registry.scene(id: "main")?.environment == .default)

        try registry.didRenderFrame(sceneId: "main")
        let next = FormaEnvironmentState(isDark: true, highContrast: true, reduceMotion: true)
        try registry.updateEnvironment(sceneId: "main", environment: next)

        let session = try #require(registry.scene(id: "main"))
        #expect(session.environment == next)
        #expect(session.pacer.isDirty)
        let revAfterChange = session.revision

        try registry.didRenderFrame(sceneId: "main")
        try registry.updateEnvironment(sceneId: "main", environment: next)
        #expect(registry.scene(id: "main")?.revision == revAfterChange)
        #expect(registry.scene(id: "main")?.pacer.isDirty == false)
    }

    @Test("IME state machine handles marked text, update, commit, cancel, and backspace")
    func imeMarkedTextStateMachine() {
        var ime = FormaImeState()
        #expect(ime.currentText.isEmpty)
        #expect(ime.markedText == nil)
        let deletedEmpty = ime.deleteBackward()
        #expect(!deletedEmpty)

        ime.beginComposition("n")
        #expect(ime.isComposing)
        #expect(ime.markedText == "n")
        #expect(ime.currentText == "n")

        ime.updateComposition("ni")
        #expect(ime.markedText == "ni")
        #expect(ime.currentText == "ni")

        let deletedMarked = ime.deleteBackward()
        #expect(deletedMarked)
        #expect(ime.markedText == "n")
        #expect(ime.currentText == "n")

        ime.commitText("你")
        #expect(!ime.isComposing)
        #expect(ime.markedText == nil)
        #expect(ime.currentText == "你")

        ime.beginComposition("hao")
        #expect(ime.currentText == "你hao")
        #expect(ime.markedUtf16Range == NSRange(location: 1, length: 3))
        ime.cancelComposition()
        #expect(!ime.isComposing)
        #expect(ime.currentText == "你")

        ime.commitText("好")
        #expect(ime.currentText == "你好")
        let deletedCommitted = ime.deleteBackward()
        #expect(deletedCommitted)
        #expect(ime.currentText == "你")
        ime.replaceUtf16Range(NSRange(location: 0, length: 1), with: "嗨")
        #expect(ime.currentText == "嗨")
    }

    @Test("IME UTF-16 range operations avoid integer overflow and preserve split surrogate pairs")
    func imeUtf16RangeOverflowAndSurrogateSafety() {
        var ime = FormaImeState()
        ime.commitText("a😀b")

        // Out-of-bounds and Int.max lengths must not trap or corrupt text.
        #expect(ime.substring(inUtf16Range: NSRange(location: 2, length: Int.max)) == nil)
        #expect(ime.substring(inUtf16Range: NSRange(location: 1, length: Int.max)) == "😀b")
        #expect(ime.substring(inUtf16Range: NSRange(location: 3, length: Int.max)) == "b")
        #expect(ime.substring(inUtf16Range: NSRange(location: Int.max, length: 1)) == nil)
        #expect(ime.substring(inUtf16Range: NSRange(location: NSNotFound, length: 0)) == nil)

        ime.replaceUtf16Range(NSRange(location: Int.max, length: 1), with: "X")
        #expect(ime.currentText == "a😀b")
        ime.replaceUtf16Range(NSRange(location: NSNotFound, length: 0), with: "X")
        #expect(ime.currentText == "a😀b")
        ime.replaceUtf16Range(NSRange(location: -1, length: 2), with: "X")
        #expect(ime.currentText == "a😀b")

        // Offsets splitting the emoji surrogate pair (UTF-16 offsets 1..<3) must not wipe text.
        ime.replaceUtf16Range(NSRange(location: 2, length: 1), with: "X")
        #expect(ime.currentText == "a😀b")
        ime.replaceUtf16Range(NSRange(location: 1, length: 1), with: "X")
        #expect(ime.currentText == "a😀b")
        ime.replaceUtf16Range(NSRange(location: 2, length: Int.max), with: "X")
        #expect(ime.currentText == "a😀b")

        // Valid clamped overflow length replaces only the suffix from a valid scalar boundary.
        ime.replaceUtf16Range(NSRange(location: 3, length: Int.max), with: "Z")
        #expect(ime.currentText == "a😀Z")

        // Replacing an entire surrogate pair works normally.
        ime.replaceUtf16Range(NSRange(location: 1, length: 2), with: "!")
        #expect(ime.currentText == "a!Z")
    }

    @Test("setCursorUtf16Offset ignores mid-surrogate offsets without altering cursor or marked text")
    func imeSetCursorUtf16OffsetIgnoresMidSurrogate() {
        var ime = FormaImeState()
        ime.commitText("a😀b")
        // Move to a valid non-end boundary first so a jump to full.endIndex would be caught.
        ime.setCursorUtf16Offset(1)
        #expect(ime.selectedUtf16Range == NSRange(location: 1, length: 0))

        // UTF-16 offset 2 splits the emoji surrogate pair (1..<3) and must be ignored.
        ime.setCursorUtf16Offset(2)
        #expect(ime.selectedUtf16Range == NSRange(location: 1, length: 0))
        #expect(ime.currentText == "a😀b")

        // Active marked text must also remain untouched when offset is mid-surrogate.
        ime.setCursorUtf16Offset(4)
        ime.beginComposition("!")
        ime.setCursorUtf16Offset(2)
        #expect(ime.markedText == "!")
        #expect(ime.markedUtf16Range == NSRange(location: 4, length: 1))
        #expect(ime.selectedUtf16Range == NSRange(location: 5, length: 0))

        // Valid boundaries and clamped out-of-range offsets continue to work normally.
        ime.setCursorUtf16Offset(3)
        #expect(ime.markedText == nil)
        #expect(ime.selectedUtf16Range == NSRange(location: 3, length: 0))
        #expect(ime.currentText == "a😀b!")
        ime.setCursorUtf16Offset(-5)
        #expect(ime.selectedUtf16Range == NSRange(location: 0, length: 0))
        ime.setCursorUtf16Offset(Int.max)
        #expect(ime.selectedUtf16Range == NSRange(location: 5, length: 0))
    }

    @Test("VoiceOver projection preserves parent chain, focus, values, disabled propagation, and cycles")
    func voiceOverNodeProjectionAndActivation() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(id: "main")
        let nodes = [
            FormaAxNode(id: 1, role: .container, label: "Settings", enabled: true),
            FormaAxNode(
                id: 2,
                role: .switchControl,
                label: "Dark Mode",
                value: "On",
                frame: FormaRect(x: 16, y: 120, width: 358, height: 48),
                enabled: true,
                focused: true,
                selected: true,
                parentId: 1
            ),
            FormaAxNode(id: 3, role: .container, label: "Locked Group", enabled: false, parentId: 1),
            FormaAxNode(id: 4, role: .button, label: "Delete", enabled: true, parentId: 3),
            FormaAxNode(id: 5, role: .header, label: "Cycle A", parentId: 6),
            FormaAxNode(id: 6, role: .staticText, label: "Cycle B", parentId: 5),
        ]

        try registry.updateAxTree(sceneId: "main", nodes: nodes)
        let projected = FormaAccessibilityProjection.project(nodes: nodes)
        #expect(projected.count == 6)

        let switchItem = try #require(projected.first(where: { $0.id == 2 }))
        #expect(switchItem.parentId == 1)
        #expect(switchItem.ancestorIds == [1])
        #expect(switchItem.focused)
        #expect(switchItem.value == "On")
        #expect(switchItem.effectiveEnabled)
        #expect(switchItem.traits.contains(.button))
        #expect(switchItem.traits.contains(.selected))
        #expect(!switchItem.traits.contains(.notEnabled))

        let deleteItem = try #require(projected.first(where: { $0.id == 4 }))
        #expect(deleteItem.ancestorIds == [3, 1])
        #expect(!deleteItem.effectiveEnabled)
        #expect(deleteItem.traits.contains(.notEnabled))

        let cycleItem = try #require(projected.first(where: { $0.id == 5 }))
        #expect(cycleItem.ancestorIds == [6])

        #expect(try registry.activateAxNode(sceneId: "main", nodeId: 2))
        #expect(try !registry.activateAxNode(sceneId: "main", nodeId: 4))
        #expect(registry.scene(id: "main")?.activatedAxIds == [2])
    }

    @Test("Text geometry pre-sync returns safe non-zero caret/firstRect defaults")
    func textGeometryPreSyncReturnsSafeNonZeroDefaults() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(id: "text-pre")

        let caret = registry.resolvedCaretRect(sceneId: "text-pre", utf16Offset: 0)
        let first = registry.resolvedFirstRect(sceneId: "text-pre", utf16Range: NSRange(location: 0, length: 4))
        let emptySel = registry.resolvedSelectionRects(sceneId: "text-pre", utf16Range: NSRange(location: 0, length: 0))
        let nonEmptySel = registry.resolvedSelectionRects(sceneId: "text-pre", utf16Range: NSRange(location: 0, length: 4))

        #expect(caret != .zero)
        #expect(caret.isNonEmptyValid)
        #expect(first != .zero)
        #expect(first.isNonEmptyValid)
        #expect(emptySel.isEmpty)
        #expect(nonEmptySel.count == 1)
        #expect(nonEmptySel[0].rect == FormaTextGeometrySnapshot.defaultCaretRect)
        #expect(registry.resolvedClosestUtf16Offset(sceneId: "text-pre", x: 10, y: 10) == nil)
        #expect(registry.resolvedClosestUtf16Offset(sceneId: "text-pre", x: .nan, y: 10) == nil)
    }

    @Test("Text geometry post-sync returns exact synced rects and closest UTF-16 offset")
    func textGeometryPostSyncReturnsExactSyncedRectsAndClosestOffset() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(id: "text-post")

        let line1 = FormaTextRectEntry(
            rect: FormaRect(x: 16, y: 40, width: 120, height: 22),
            utf16Start: 0,
            utf16End: 5,
            containsStart: true,
            containsEnd: false,
            isRightToLeft: false
        )
        let line2 = FormaTextRectEntry(
            rect: FormaRect(x: 16, y: 62, width: 80, height: 22),
            utf16Start: 5,
            utf16End: 11,
            containsStart: false,
            containsEnd: true,
            isRightToLeft: false
        )
        let snapshot = FormaTextGeometrySnapshot(
            nodeId: 42,
            text: "Hello\nworld",
            caretUtf16Offset: 3,
            caretRect: FormaRect(x: 48, y: 40, width: 2, height: 22),
            selectionUtf16Range: NSRange(location: 2, length: 7),
            selectionRects: [line1, line2],
            glyphRects: [
                FormaTextGlyphBounds(utf16Start: 0, utf16End: 1, rect: FormaRect(x: 16, y: 40, width: 10, height: 22)),
                FormaTextGlyphBounds(utf16Start: 1, utf16End: 2, rect: FormaRect(x: 26, y: 40, width: 10, height: 22)),
            ]
        )
        try registry.updateTextGeometry(sceneId: "text-post", snapshot: snapshot)

        #expect(registry.resolvedCaretRect(sceneId: "text-post", utf16Offset: 3) == FormaRect(x: 48, y: 40, width: 2, height: 22))
        #expect(registry.resolvedFirstRect(sceneId: "text-post", utf16Range: NSRange(location: 2, length: 7)) == line1.rect)
        let rects = registry.resolvedSelectionRects(sceneId: "text-post", utf16Range: NSRange(location: 2, length: 7))
        #expect(rects.count == 2)
        #expect(rects[0].containsStart)
        #expect(rects[1].containsEnd)
        #expect(registry.resolvedClosestUtf16Offset(sceneId: "text-post", x: 30, y: 50) == 1)
        #expect(registry.resolvedClosestUtf16Offset(sceneId: "text-post", x: .infinity, y: 50) == nil)
        #expect(snapshot.characterUtf16Range(x: 20, y: 50) == NSRange(location: 0, length: 1))
    }

    @Test("UTF-8 to UTF-16 byte offset mapping clamps mid-surrogate and CJK sequences")
    func textGeometryUtf8ToUtf16ClampsSurrogatePairs() {
        let sample = "a😀你b"
        // UTF-8 byte offsets: 'a'=0..1, '😀'=1..5, '你'=5..8, 'b'=8..9
        // UTF-16 offsets:     'a'=0..1, '😀'=1..3, '你'=3..4, 'b'=4..5
        #expect(FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: 0, in: sample) == 0)
        #expect(FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: 1, in: sample) == 1)
        #expect(FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: 3, in: sample) == 1)
        #expect(FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: 5, in: sample) == 3)
        #expect(FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: 7, in: sample) == 3)
        #expect(FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: 8, in: sample) == 4)
        #expect(FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: 99, in: sample) == 5)
    }

    @Test("Display link requests ProMotion 120Hz preferred frame rate range")
    func displayLinkRequestsProMotion120HzFrameRateRange() {
        let range = FormaDisplayLinkPacer.preferredFrameRateRange
        #expect(range.minimum == 60)
        #expect(range.maximum == 120)
        #expect(range.preferred == 120)
    }

    @Test("UniFFI bridge syncs AX tree roles, live text geometry, and honest IosSurface capabilities")
    func uniffiBridgeSyncsAxTreeAndTextGeometry() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(id: "bridge-scene")

        let bridge = try FormaUniffiBridge(width: 390, height: 844, platform: .ios)
        #expect(try bridge.iosSurface.platformSupported() == false)
        #expect(try bridge.iosSurface.capabilitiesBits() == 0)
        #expect(try bridge.iosSurface.isOpen(windowId: 1) == false)

        let axJson = """
        {
          "focus": 2,
          "nodes": [
            {"id": 1, "role": "heading", "name": "Title", "states": {"disabled": false, "focused": false, "selected": false}, "rect": {"x": 8, "y": 8, "width": 200, "height": 28}},
            {"id": 2, "role": "text_input", "name": "Email", "states": {"disabled": false, "focused": true, "selected": false}, "rect": {"x": 8, "y": 44, "width": 240, "height": 40}},
            {"id": 3, "role": "text", "name": "Hint", "states": {"disabled": true, "focused": false, "selected": false}, "rect": null},
            {"id": 4, "role": "switch", "name": "Sync", "states": {"disabled": false, "focused": false, "selected": true}, "rect": null},
            {"id": 5, "role": "generic", "name": "Box", "states": {"disabled": false, "focused": false, "selected": false}, "rect": null},
            {"id": 6, "role": "tooltip", "name": "Tip", "states": {"disabled": false, "focused": false, "selected": false}, "rect": null}
          ]
        }
        """
        let decoded = try FormaUniffiBridge.decodeAxTreeJson(axJson)
        #expect(decoded.count == 6)
        #expect(decoded[0].role == .header)
        #expect(decoded[1].role == .textField)
        #expect(decoded[1].focused == true)
        #expect(decoded[2].role == .staticText)
        #expect(decoded[2].enabled == false)
        #expect(decoded[3].role == .switchControl)
        #expect(decoded[3].selected == true)
        #expect(decoded[4].role == .container)
        #expect(decoded[5].role == .staticText)

        try bridge.syncInto(registry: registry, sceneId: "bridge-scene")
        let preMountSession = try #require(registry.scene(id: "bridge-scene"))
        #expect(preMountSession.textGeometry == nil)

        // Mount a real FUIC v2 TextInput batch, focus via Tab, tick, and sync live Rust output.
        let batch = makeMinimalFuicTextInputBatch(text: "Hi", label: "Name")
        _ = try bridge.applyFuic(batch)
        try bridge.tick()
        try bridge.session.dispatchKey(
            key: .tab,
            pressed: true,
            modifiers: FfiModifiers(shift: false, ctrl: false, alt: false, meta: false)
        )
        try bridge.tick()
        try bridge.syncInto(registry: registry, sceneId: "bridge-scene")

        let liveSession = try #require(registry.scene(id: "bridge-scene"))
        let inputAx = try #require(liveSession.axNodes.first(where: { $0.role == .textField }))
        #expect(inputAx.label == "Name")
        #expect(inputAx.focused)
        #expect(inputAx.frame.isNonEmptyValid)

        let liveGeom = try #require(liveSession.textGeometry)
        #expect(liveGeom.text == "Hi")
        let liveCaret = try #require(liveGeom.caretRect)
        #expect(liveCaret.isNonEmptyValid)

        let resolvedCaret = registry.resolvedCaretRect(sceneId: "bridge-scene", utf16Offset: 0)
        let resolvedFirst = registry.resolvedFirstRect(
            sceneId: "bridge-scene",
            utf16Range: NSRange(location: 0, length: 2)
        )
        #expect(resolvedCaret == liveCaret)
        #expect(resolvedCaret != .zero)
        #expect(resolvedFirst != .zero)
        #expect(resolvedFirst.isNonEmptyValid)

        // Live Rust closest_text_byte_offset roundtrip via FormaUniffiBridge.
        #expect(
            try bridge.closestUtf16Offset(
                nodeId: liveGeom.nodeId,
                text: liveGeom.text,
                x: .nan,
                y: Float(liveCaret.y)
            ) == nil
        )
        let hitOffset = try #require(
            try bridge.closestUtf16Offset(
                nodeId: liveGeom.nodeId,
                text: liveGeom.text,
                x: Float(liveCaret.x),
                y: Float(liveCaret.y + 4.0)
            )
        )
        #expect(hitOffset >= 0 && hitOffset <= liveGeom.text.utf16.count)
    }

    @Test("Bridge forwards physical safe area and fold posture to session")
    func bridgeForwardsPhysicalSafeAreaAndFoldPostureToSession() throws {
        let bridge = try FormaUniffiBridge(width: 390, height: 844, platform: .ios)
        try bridge.setSafeArea(top: 54, right: 8, bottom: 34, left: 12)
        let saved = try bridge.session.safeArea()
        #expect(saved.top == 54)
        #expect(saved.right == 8)
        #expect(saved.bottom == 34)
        #expect(saved.left == 12)

        try bridge.setFoldPosture(
            FfiFoldPosture(
                isFoldable: true,
                state: .halfOpened,
                hingeRect: FfiRect(x: 195, y: 0, width: 0, height: 844)
            )
        )
        let posture = try bridge.session.foldPosture()
        #expect(posture.isFoldable == true)
        #expect(posture.state == .halfOpened)
        #expect(posture.hingeRect == nil)
    }

    @Test("FormaUniffiBridge.mapRole maps all ios_ax_trait_name values without dropping header or adjustable")
    func bridgeMapRoleCoversAllIosAxTraitNames() {
        #expect(FormaUniffiBridge.mapRole("header") == .header)
        #expect(FormaUniffiBridge.mapRole("adjustable") == .adjustable)
        #expect(FormaUniffiBridge.mapRole("button") == .button)
        #expect(FormaUniffiBridge.mapRole("radio") == .button)
        #expect(FormaUniffiBridge.mapRole("tab") == .button)
        #expect(FormaUniffiBridge.mapRole("menuItem") == .button)
        #expect(FormaUniffiBridge.mapRole("textField") == .textField)
        #expect(FormaUniffiBridge.mapRole("comboBox") == .textField)
        #expect(FormaUniffiBridge.mapRole("switch") == .switchControl)
        #expect(FormaUniffiBridge.mapRole("checkbox") == .checkbox)
        #expect(FormaUniffiBridge.mapRole("link") == .link)
        #expect(FormaUniffiBridge.mapRole("image") == .image)
        #expect(FormaUniffiBridge.mapRole("staticText") == .staticText)
        #expect(FormaUniffiBridge.mapRole("updatesFrequently") == .staticText)
        #expect(FormaUniffiBridge.mapRole("tooltip") == .staticText)
        #expect(FormaUniffiBridge.mapRole("status") == .staticText)
        for containerTrait in [
            "list", "listItem", "tabBar", "tabPanel",
            "modal", "navigation", "alert", "menu", "tree", "grid",
        ] {
            #expect(FormaUniffiBridge.mapRole(containerTrait) == .container)
        }
        #expect(FormaUniffiBridge.mapRole("none") == .other)
        #expect(FormaUniffiBridge.mapRole("unknownTrait") == .other)
    }

    @Test("Hybrid surface host rejects detached hosts and invalid IDs or geometry")
    @MainActor
    func hybridHostRejectsDetachedAndInvalidInput() throws {
        let host = FormaHybridSurfaceHost()
        let validGeom = FormaHybridGeometry(
            visibleFrame: FormaRect(x: 8, y: 12, width: 180, height: 120),
            contentOffsetX: 0,
            contentOffsetY: 0,
            contentWidth: 180,
            contentHeight: 120,
            cornerRadius: 12,
            zPosition: 1,
            hidden: false
        )
        let id = (UInt64(1) << 32) | 1
        #expect(!host.isAttached)
        #expect(throws: FormaHybridHostError.hostDetached) {
            try host.mount(viewId: id, kind: .uiView, geometry: validGeom)
        }
        #expect(host.mountedViewIds().isEmpty)

        let backend = MockHybridBackend()
        host.attach(backend: backend)
        #expect(host.isAttached)

        #expect(throws: FormaHybridHostError.invalidViewId(0)) {
            try host.mount(viewId: 0, kind: .uiView, geometry: validGeom)
        }
        let genZero = UInt64(5) << 32
        #expect(throws: FormaHybridHostError.invalidViewId(genZero)) {
            try host.mount(viewId: genZero, kind: .wkWebView, geometry: validGeom)
        }
        let nanGeom = FormaHybridGeometry(
            visibleFrame: FormaRect(x: .nan, y: 0, width: 10, height: 10),
            contentOffsetX: 0,
            contentOffsetY: 0,
            contentWidth: 10,
            contentHeight: 10,
            cornerRadius: 0,
            zPosition: 0,
            hidden: false
        )
        #expect(throws: FormaHybridHostError.invalidGeometry) {
            try host.mount(viewId: id, kind: .uiView, geometry: nanGeom)
        }
        let negGeom = FormaHybridGeometry(
            visibleFrame: FormaRect(x: 0, y: 0, width: -1, height: 10),
            contentOffsetX: 0,
            contentOffsetY: 0,
            contentWidth: 10,
            contentHeight: 10,
            cornerRadius: 0,
            zPosition: 0,
            hidden: false
        )
        #expect(throws: FormaHybridHostError.invalidGeometry) {
            try host.mount(viewId: id, kind: .uiView, geometry: negGeom)
        }
        #expect(backend.events.isEmpty)
        #expect(host.mountedViewIds().isEmpty)
    }

    @Test("Hybrid surface host dispatches insert, reorder, remove callbacks and rolls back failures")
    @MainActor
    func hybridHostDispatchesInsertReorderRemoveCallbacksAndRollsBackFailures() throws {
        let host = FormaHybridSurfaceHost()
        let backend = MockHybridBackend()
        host.attach(backend: backend)

        let idA = (UInt64(1) << 32) | 1
        let idB = (UInt64(2) << 32) | 1
        let idC = (UInt64(3) << 32) | 1
        func geom(z: Double) -> FormaHybridGeometry {
            FormaHybridGeometry(
                visibleFrame: FormaRect(x: 0, y: 0, width: 100, height: 80),
                contentOffsetX: 0,
                contentOffsetY: 0,
                contentWidth: 100,
                contentHeight: 80,
                cornerRadius: 8,
                zPosition: z,
                hidden: false
            )
        }

        try host.mount(viewId: idA, kind: .uiView, geometry: geom(z: 10))
        try host.mount(viewId: idB, kind: .wkWebView, geometry: geom(z: 5))
        #expect(host.mountedViewIds() == [idB, idA])
        #expect(throws: FormaHybridHostError.viewAlreadyMounted(idA)) {
            try host.mount(viewId: idA, kind: .uiView, geometry: geom(z: 1))
        }

        // Failed insert rolls back mountedOrder.
        backend.nextError = MockHybridBackend.MockError.boom
        #expect(throws: MockHybridBackend.MockError.boom) {
            try host.mount(viewId: idC, kind: .uiView, geometry: geom(z: 7))
        }
        #expect(host.mountedViewIds() == [idB, idA])

        // Reorder B above A (z=20 -> index 1).
        try host.syncGeometry(viewId: idB, geometry: geom(z: 20))
        #expect(host.mountedViewIds() == [idA, idB])

        // Failed update preserves order.
        backend.nextError = MockHybridBackend.MockError.boom
        #expect(throws: MockHybridBackend.MockError.boom) {
            try host.syncGeometry(viewId: idB, geometry: geom(z: 0))
        }
        #expect(host.mountedViewIds() == [idA, idB])

        // Transient detach retains mountedOrder and rejects sync/unmount.
        host.detach()
        #expect(!host.isAttached)
        #expect(host.mountedViewIds() == [idA, idB])
        #expect(throws: FormaHybridHostError.hostDetached) {
            try host.syncGeometry(viewId: idA, geometry: geom(z: 3))
        }
        #expect(throws: FormaHybridHostError.hostDetached) {
            try host.unmount(viewId: idA)
        }

        host.attach(backend: backend)
        backend.nextError = MockHybridBackend.MockError.boom
        #expect(throws: MockHybridBackend.MockError.boom) {
            try host.unmount(viewId: idA)
        }
        #expect(host.mountedViewIds() == [idA, idB])

        try host.unmount(viewId: idA)
        #expect(host.mountedViewIds() == [idB])
        host.teardown()
        #expect(host.mountedViewIds().isEmpty)

        #expect(backend.events == [
            "insert:\(idA):0:at0",
            "insert:\(idB):1:at0",
            "update:\(idB):at1",
            "remove:\(idA)",
            "remove:\(idB)",
        ])
    }

    @Test("Keyboard inset merges with base safe area, guards floating keyboards, and restores on hide")
    func keyboardInsetMergesWithBaseSafeAreaAndRestoresOnHide() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(
            id: "kb-scene",
            size: FormaViewportSize(width: 390, height: 844),
            scaleFactor: 3.0,
            safeInsets: FormaSafeInsets(top: 59, leading: 0, bottom: 34, trailing: 0)
        )

        // Docked keyboard overlapping view bottom (same coordinate space).
        let overlap = FormaSceneRegistry.computeKeyboardOverlapBottom(
            viewFrame: CGRect(x: 0, y: 0, width: 390, height: 844),
            keyboardEndFrame: CGRect(x: 0, y: 508, width: 390, height: 336)
        )
        #expect(overlap == 336)

        try registry.setKeyboardInset(sceneId: "kb-scene", bottom: overlap)
        let active = try #require(registry.scene(id: "kb-scene"))
        #expect(active.keyboardInsetBottom == 336)
        #expect(active.effectiveSafeInsets.bottom == 336)
        #expect(active.effectiveSafeInsets.top == 59)

        // Hiding keyboard restores base Home Indicator safe area (34pt), never 0.
        try registry.setKeyboardInset(sceneId: "kb-scene", bottom: 0)
        let hidden = try #require(registry.scene(id: "kb-scene"))
        #expect(hidden.keyboardInsetBottom == 0)
        #expect(hidden.effectiveSafeInsets.bottom == 34)

        // Floating iPad keyboard does not touch bottom edge -> overlap is 0.
        let floating = FormaSceneRegistry.computeKeyboardOverlapBottom(
            viewFrame: CGRect(x: 0, y: 0, width: 1024, height: 768),
            keyboardEndFrame: CGRect(x: 300, y: 300, width: 320, height: 250)
        )
        #expect(floating == 0)

        // Non-overlapping, empty, and non-finite rects return 0.
        #expect(FormaSceneRegistry.computeKeyboardOverlapBottom(
            viewFrame: CGRect(x: 0, y: 0, width: 390, height: 400),
            keyboardEndFrame: CGRect(x: 0, y: 508, width: 390, height: 336)
        ) == 0)
        #expect(FormaSceneRegistry.computeKeyboardOverlapBottom(
            viewFrame: .zero,
            keyboardEndFrame: CGRect(x: 0, y: 508, width: 390, height: 336)
        ) == 0)
        #expect(FormaSceneRegistry.computeKeyboardOverlapBottom(
            viewFrame: CGRect(x: 0, y: 0, width: 390, height: 844),
            keyboardEndFrame: CGRect(x: 0, y: CGFloat.nan, width: 390, height: 336)
        ) == 0)

        // Invalid keyboard insets rejected cleanly.
        for bad in [-1.0, .infinity, -.infinity] {
            #expect(throws: FormaHostError.invalidSafeInsets(FormaSafeInsets(top: 0, leading: 0, bottom: bad, trailing: 0))) {
                try registry.setKeyboardInset(sceneId: "kb-scene", bottom: bad)
            }
        }
        do {
            try registry.setKeyboardInset(sceneId: "kb-scene", bottom: .nan)
            Issue.record("Expected invalidSafeInsets for NaN keyboard inset")
        } catch let FormaHostError.invalidSafeInsets(rejected) {
            #expect(rejected.bottom.isNaN)
        }
    }

    @Test("IME preserves non-empty selection, replaces on commit/backspace, and tracks marked selectedRange")
    func imeSelectionReplacementAndMarkedSelectedRange() {
        var ime = FormaImeState(text: "hello")
        ime.setSelectedUtf16Range(NSRange(location: 1, length: 3))
        #expect(ime.selectedUtf16Range == NSRange(location: 1, length: 3))
        #expect(ime.selectedText == "ell")

        ime.commitText("i")
        #expect(ime.currentText == "hio")
        #expect(ime.selectedUtf16Range == NSRange(location: 2, length: 0))
        #expect(ime.selectedText == nil)

        ime.setSelectedUtf16Range(NSRange(location: 0, length: 2))
        let deletedSelection = ime.deleteBackward()
        #expect(deletedSelection)
        #expect(ime.currentText == "o")
        #expect(ime.selectedUtf16Range == NSRange(location: 0, length: 0))

        // Marked text preserves intra-composition selectedRange and cleans up on cancel/replace.
        ime.updateComposition("nihao", selectedUtf16Range: NSRange(location: 2, length: 0))
        #expect(ime.markedText == "nihao")
        #expect(ime.markedUtf16Range == NSRange(location: 0, length: 5))
        #expect(ime.selectedUtf16Range == NSRange(location: 2, length: 0))
        ime.cancelComposition()
        #expect(ime.markedText == nil)
        #expect(ime.markedUtf16Range == nil)
        #expect(ime.currentText == "o")
        #expect(ime.selectedUtf16Range == NSRange(location: 0, length: 0))

        // Mid-surrogate & overflow ranges ignored.
        var sur = FormaImeState(text: "a😀b")
        sur.setSelectedUtf16Range(NSRange(location: 1, length: 1))
        #expect(sur.selectedUtf16Range == NSRange(location: 4, length: 0))
        sur.setSelectedUtf16Range(NSRange(location: Int.max, length: 1))
        #expect(sur.selectedUtf16Range == NSRange(location: 4, length: 0))
    }

    @Test("Apple Pencil touch samples sanitize pressure, tilt, azimuth, and preserve coalesced order")
    func pencilTouchSanitizesPressureTiltAzimuthAndCoalescing() throws {
        let vertical = FormaTouchEvent.tiltDegrees(altitudeAngle: .pi / 2, azimuthAngle: 0)
        #expect(abs(vertical.tiltX) < 1e-6)
        #expect(abs(vertical.tiltY) < 1e-6)

        let flatX = FormaTouchEvent.tiltDegrees(altitudeAngle: 0, azimuthAngle: 0)
        #expect(abs(flatX.tiltX - 90) < 1e-6)
        #expect(abs(flatX.tiltY) < 1e-6)

        let flatY = FormaTouchEvent.tiltDegrees(altitudeAngle: 0, azimuthAngle: .pi / 2)
        #expect(abs(flatY.tiltX) < 1e-6)
        #expect(abs(flatY.tiltY - 90) < 1e-6)

        let registry = FormaSceneRegistry()
        try registry.createScene(id: "pencil")
        let s1 = FormaTouchEvent(
            pointerId: 7,
            phase: .moved,
            x: 10,
            y: 20,
            timestamp: 1.0,
            kind: .pencil,
            pressure: 1.5,
            altitudeAngle: .pi / 2,
            azimuthAngle: .nan,
            tiltX: 120,
            tiltY: -120,
            isCoalesced: true
        )
        let s2 = FormaTouchEvent(
            pointerId: 7,
            phase: .moved,
            x: 12,
            y: 22,
            timestamp: 1.004,
            kind: .pencil,
            pressure: .nan,
            altitudeAngle: .infinity,
            azimuthAngle: -.infinity,
            tiltX: .nan,
            tiltY: .infinity,
            isCoalesced: false
        )
        try registry.recordTouch(sceneId: "pencil", event: s1)
        try registry.recordTouch(sceneId: "pencil", event: s2)
        let touches = try #require(registry.scene(id: "pencil")?.recentTouches)
        #expect(touches.count == 2)
        #expect(touches[0].kind == .pencil)
        #expect(touches[0].pressure == 1.0)
        #expect(touches[0].azimuthAngle == 0.0)
        #expect(touches[0].tiltX == 90.0)
        #expect(touches[0].tiltY == -90.0)
        #expect(touches[0].isCoalesced == true)
        #expect(touches[1].pressure == 0.0)
        #expect(touches[1].altitudeAngle == .pi / 2)
        #expect(touches[1].azimuthAngle == 0.0)
        #expect(touches[1].tiltX == 0.0)
        #expect(touches[1].tiltY == 0.0)
        #expect(touches[1].isCoalesced == false)
    }

    @Test("Pasteboard bridge enforces SSOT 4 MiB / 512 URL limits, rejects NUL, and drives copy/cut/paste")
    @MainActor
    func pasteboardBridgeRoundTripsRichPayloadAndRejectsInvalid() throws {
        #expect(FormaClipboardPayload.maxBytes == 4 * 1024 * 1024)
        #expect(FormaClipboardPayload.maxFileUrls == 512)

        let backend = MockPasteboardBackend()
        let bridge = FormaPasteboardBridge(backend: backend)
        let rich = FormaClipboardPayload(
            plainText: "hi",
            html: "<b>hi</b>",
            fileUrls: [URL(fileURLWithPath: "/tmp/a.txt")]
        )
        try bridge.write(rich)
        #expect(bridge.read() == rich)

        let oversized = FormaClipboardPayload(plainText: String(repeating: "x", count: FormaClipboardPayload.maxBytes + 1))
        #expect(throws: FormaHostError.self) {
            try bridge.write(oversized)
        }
        let nulPayload = FormaClipboardPayload(plainText: "bad\0text")
        #expect(throws: FormaHostError.self) {
            try bridge.write(nulPayload)
        }
        let tooManyUrls = FormaClipboardPayload(
            fileUrls: (0..<(FormaClipboardPayload.maxFileUrls + 1)).map { URL(fileURLWithPath: "/tmp/\($0)") }
        )
        #expect(throws: FormaHostError.self) {
            try bridge.write(tooManyUrls)
        }

        var ime = FormaImeState(text: "abcdef")
        ime.setSelectedUtf16Range(NSRange(location: 1, length: 3))
        #expect(bridge.copy(from: ime))
        #expect(bridge.read().plainText == "bcd")
        #expect(bridge.cut(from: &ime))
        #expect(ime.currentText == "aef")
        #expect(bridge.paste(into: &ime))
        #expect(ime.currentText == "abcdef")
    }

    @Test("syncEnvironment invokes setAppearance for all 4 polarity/contrast modes and reduceMotion")
    func testSyncEnvironmentCallsSetAppearance() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(id: "env-sync")
        let bridge = try FormaUniffiBridge(width: 390, height: 844, platform: .ios)

        var recorded: [FormaEnvironmentState] = []
        let envs = [
            FormaEnvironmentState(isDark: false, highContrast: false, reduceMotion: false),
            FormaEnvironmentState(isDark: false, highContrast: true, reduceMotion: true),
            FormaEnvironmentState(isDark: true, highContrast: false, reduceMotion: true),
            FormaEnvironmentState(isDark: true, highContrast: true, reduceMotion: true),
        ]

        var lightBg: FfiColor?
        var darkHcBg: FfiColor?
        for env in envs {
            try registry.syncEnvironment(sceneId: "env-sync", environment: env) { next in
                recorded.append(next)
                try bridge.setAppearance(environment: next)
            }
            #expect(registry.scene(id: "env-sync")?.environment == env)
            let tokens = try bridge.session.resolveTokens()
            if !env.isDark && !env.highContrast {
                lightBg = tokens.background
            }
            if env.isDark && env.highContrast {
                darkHcBg = tokens.background
            }
        }

        #expect(recorded == envs)
        #expect(lightBg != nil)
        #expect(darkHcBg != nil)
        #expect(lightBg != darkHcBg)
    }

    @Test("Accessibility custom actions dispatch enabled non-destructive actions and block disabled or destructive")
    func testAccessibilityCustomActionDispatches() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(id: "ax-custom")
        let nodes = [
            FormaAxNode(
                id: 10,
                role: .button,
                label: "Card",
                enabled: true,
                agentActions: [
                    FormaAxAgentAction(name: "pin", description: "Pin card", risk: 0),
                    FormaAxAgentAction(name: "delete", description: "Delete card", risk: 2),
                ]
            ),
            FormaAxNode(id: 20, role: .container, label: "Disabled Parent", enabled: false),
            FormaAxNode(
                id: 21,
                role: .button,
                label: "Child",
                enabled: true,
                parentId: 20,
                agentActions: [
                    FormaAxAgentAction(name: "pin", description: "Pin child", risk: 0),
                ]
            ),
        ]
        try registry.updateAxTree(sceneId: "ax-custom", nodes: nodes)
        try registry.didRenderFrame(sceneId: "ax-custom")

        // Enabled non-destructive action returns true, records event, and marks scene dirty.
        let dispatched = try registry.performAxCustomAction(
            sceneId: "ax-custom",
            nodeId: 10,
            actionName: "pin"
        )
        #expect(dispatched == true)
        let session = try #require(registry.scene(id: "ax-custom"))
        #expect(session.activatedAxCustomActions == [
            FormaAxCustomActionEvent(nodeId: 10, actionName: "pin"),
        ])
        #expect(session.pacer.isDirty)

        // Destructive (risk == 2), unknown action, unknown node, and disabled ancestor all return false.
        #expect(try registry.performAxCustomAction(sceneId: "ax-custom", nodeId: 10, actionName: "delete") == false)
        #expect(try registry.performAxCustomAction(sceneId: "ax-custom", nodeId: 10, actionName: "missing") == false)
        #expect(try registry.performAxCustomAction(sceneId: "ax-custom", nodeId: 999, actionName: "pin") == false)
        #expect(try registry.performAxCustomAction(sceneId: "ax-custom", nodeId: 21, actionName: "pin") == false)
        #expect(registry.scene(id: "ax-custom")?.activatedAxCustomActions.count == 1)

        // Override hook must also be gated by eligibility before invocation.
        var overrideCalls: [(UInt64, String)] = []
        #expect(try registry.dispatchAxCustomActionOverride(
            sceneId: "ax-custom",
            nodeId: 10,
            actionName: "delete"
        ) { id, name in
            overrideCalls.append((id, name))
            return true
        } == false)
        #expect(try registry.dispatchAxCustomActionOverride(
            sceneId: "ax-custom",
            nodeId: 21,
            actionName: "pin"
        ) { id, name in
            overrideCalls.append((id, name))
            return true
        } == false)
        #expect(try registry.dispatchAxCustomActionOverride(
            sceneId: "ax-custom",
            nodeId: 999,
            actionName: "pin"
        ) { id, name in
            overrideCalls.append((id, name))
            return true
        } == false)
        #expect(overrideCalls.isEmpty)
        #expect(try registry.dispatchAxCustomActionOverride(
            sceneId: "ax-custom",
            nodeId: 10,
            actionName: "pin"
        ) { id, name in
            overrideCalls.append((id, name))
            return true
        } == true)
        #expect(overrideCalls.count == 1)
        #expect(overrideCalls[0].0 == 10 && overrideCalls[0].1 == "pin")

        // Live UniFFI bridge dispatch: only mapped actions accepted by Rust return true and record.
        let bridge = try FormaUniffiBridge(width: 320, height: 160, platform: .ios)
        _ = try bridge.applyFuic(makeMinimalFuicTextInputBatch(text: "Hi", label: "Name"))
        try bridge.tick()
        try bridge.syncInto(registry: registry, sceneId: "ax-custom")
        let liveInput = try #require(registry.scene(id: "ax-custom")?.axNodes.first(where: { $0.role == .textField }))
        let staleNodeId: UInt64 = (UInt64(99) << 32) | 999
        let liveNodes = [
            FormaAxNode(
                id: liveInput.id,
                role: .textField,
                label: liveInput.label,
                enabled: true,
                agentActions: [
                    FormaAxAgentAction(name: "focus", description: "Focus input", risk: 0),
                    FormaAxAgentAction(name: "press", description: "Press input", risk: 0),
                    FormaAxAgentAction(name: "pin", description: "Unmapped action", risk: 0),
                ]
            ),
            FormaAxNode(
                id: staleNodeId,
                role: .button,
                label: "Stale",
                enabled: true,
                agentActions: [
                    FormaAxAgentAction(name: "press", description: "Press stale", risk: 0),
                ]
            ),
        ]
        try registry.updateAxTree(sceneId: "ax-custom", nodes: liveNodes)
        try registry.didRenderFrame(sceneId: "ax-custom")

        // Unmapped action name and unknown Rust node return false without recording or dirtying.
        #expect(try registry.performAxCustomAction(
            sceneId: "ax-custom",
            nodeId: liveInput.id,
            actionName: "pin"
        ) { id, name in
            (try? bridge.dispatchCustomAction(nodeId: id, actionName: name)) ?? false
        } == false)
        #expect(try registry.performAxCustomAction(
            sceneId: "ax-custom",
            nodeId: staleNodeId,
            actionName: "press"
        ) { id, name in
            (try? bridge.dispatchCustomAction(nodeId: id, actionName: name)) ?? false
        } == false)
        let afterRejected = try #require(registry.scene(id: "ax-custom"))
        #expect(afterRejected.activatedAxCustomActions.count == 1)
        #expect(afterRejected.pacer.isDirty == false)

        // Actionable Rust node succeeds for mapped semantic actions ("focus" and "press").
        #expect(try registry.performAxCustomAction(
            sceneId: "ax-custom",
            nodeId: liveInput.id,
            actionName: "focus"
        ) { id, name in
            (try? bridge.dispatchCustomAction(nodeId: id, actionName: name)) ?? false
        } == true)
        #expect(try registry.performAxCustomAction(
            sceneId: "ax-custom",
            nodeId: liveInput.id,
            actionName: "press"
        ) { id, name in
            (try? bridge.dispatchCustomAction(nodeId: id, actionName: name)) ?? false
        } == true)
        let afterAccepted = try #require(registry.scene(id: "ax-custom"))
        #expect(afterAccepted.activatedAxCustomActions == [
            FormaAxCustomActionEvent(nodeId: 10, actionName: "pin"),
            FormaAxCustomActionEvent(nodeId: liveInput.id, actionName: "focus"),
            FormaAxCustomActionEvent(nodeId: liveInput.id, actionName: "press"),
        ])
        #expect(afterAccepted.pacer.isDirty)
    }

    @Test("Writing direction resolves explicit override, selection rects, and RTL/LTR text scalars")
    func testWritingDirectionResolution() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(id: "bidi")

        let rtlSnap = FormaTextGeometrySnapshot(
            nodeId: 1,
            text: "مرحبا",
            selectionRects: [
                FormaTextRectEntry(
                    rect: FormaRect(x: 10, y: 10, width: 60, height: 20),
                    utf16Start: 0,
                    utf16End: 5,
                    containsStart: true,
                    containsEnd: true,
                    isRightToLeft: true
                ),
            ]
        )
        try registry.updateTextGeometry(sceneId: "bidi", snapshot: rtlSnap)
        #expect(registry.resolvedWritingDirection(sceneId: "bidi", utf16Offset: 2, fallbackIsRtl: false) == .rightToLeft)

        let ltrTextOnly = FormaTextGeometrySnapshot(nodeId: 2, text: "Hello")
        try registry.updateTextGeometry(sceneId: "bidi", snapshot: ltrTextOnly)
        #expect(registry.resolvedWritingDirection(sceneId: "bidi", utf16Offset: 0, fallbackIsRtl: true) == .leftToRight)

        let arabicTextOnly = FormaTextGeometrySnapshot(nodeId: 3, text: "سلام")
        try registry.updateTextGeometry(sceneId: "bidi", snapshot: arabicTextOnly)
        #expect(registry.resolvedWritingDirection(sceneId: "bidi", utf16Offset: 0, fallbackIsRtl: false) == .rightToLeft)

        try registry.setBaseWritingDirection(sceneId: "bidi", direction: .leftToRight)
        #expect(registry.resolvedWritingDirection(sceneId: "bidi", utf16Offset: 0, fallbackIsRtl: true) == .leftToRight)

        // Updating geometry for the same node preserves explicit override.
        try registry.updateTextGeometry(
            sceneId: "bidi",
            snapshot: FormaTextGeometrySnapshot(nodeId: 3, text: "سلام!")
        )
        #expect(registry.resolvedWritingDirection(sceneId: "bidi", utf16Offset: 0, fallbackIsRtl: false) == .leftToRight)

        // Switching focus to a different node clears the previous node's explicit override.
        try registry.updateTextGeometry(
            sceneId: "bidi",
            snapshot: FormaTextGeometrySnapshot(nodeId: 4, text: "مرحبا")
        )
        #expect(registry.scene(id: "bidi")?.baseWritingDirection == nil)
        #expect(registry.resolvedWritingDirection(sceneId: "bidi", utf16Offset: 0, fallbackIsRtl: false) == .rightToLeft)

        // Explicit bidi marks (RLM/LRM) and Indic/Thai/Latin Extended Additional strong scalars.
        try registry.updateTextGeometry(
            sceneId: "bidi",
            snapshot: FormaTextGeometrySnapshot(nodeId: 5, text: "\u{200F}123")
        )
        #expect(registry.resolvedWritingDirection(sceneId: "bidi", utf16Offset: 0, fallbackIsRtl: false) == .rightToLeft)

        try registry.updateTextGeometry(
            sceneId: "bidi",
            snapshot: FormaTextGeometrySnapshot(nodeId: 6, text: "\u{200E}123")
        )
        #expect(registry.resolvedWritingDirection(sceneId: "bidi", utf16Offset: 0, fallbackIsRtl: true) == .leftToRight)

        for (idx, sample) in ["नमस्ते", "สวัสดี", "\u{1EA0}\u{1EBF}"].enumerated() {
            try registry.updateTextGeometry(
                sceneId: "bidi",
                snapshot: FormaTextGeometrySnapshot(nodeId: UInt64(10 + idx), text: sample)
            )
            #expect(registry.resolvedWritingDirection(sceneId: "bidi", utf16Offset: 0, fallbackIsRtl: true) == .leftToRight)
        }
    }

    @Test("Live characterRange queries Rust hit-testing and maps UTF-16 grapheme bounds")
    func testLiveCharacterRangeViaBridge() throws {
        let registry = FormaSceneRegistry()
        try registry.createScene(id: "char-range")
        let bridge = try FormaUniffiBridge(width: 390, height: 844, platform: .ios)
        _ = try bridge.applyFuic(makeMinimalFuicTextInputBatch(text: "a😀b", label: "Name"))
        try bridge.tick()
        try bridge.session.dispatchKey(
            key: .tab,
            pressed: true,
            modifiers: FfiModifiers(shift: false, ctrl: false, alt: false, meta: false)
        )
        try bridge.tick()
        try bridge.syncInto(registry: registry, sceneId: "char-range")

        let liveGeom = try #require(registry.scene(id: "char-range")?.textGeometry)
        let caret = try #require(liveGeom.caretRect)
        let hitRange = try #require(
            try bridge.characterUtf16Range(
                nodeId: liveGeom.nodeId,
                text: liveGeom.text,
                x: Float(caret.x),
                y: Float(caret.y + 4.0)
            )
        )
        #expect(hitRange.location >= 0 && hitRange.location < liveGeom.text.utf16.count)
        #expect(hitRange.length >= 1)

        // Point far outside the text node bounds returns nil instead of clamping.
        #expect(
            try bridge.characterUtf16Range(
                nodeId: liveGeom.nodeId,
                text: liveGeom.text,
                x: 9000,
                y: 9000
            ) == nil
        )
        // Missing/unknown node ID fails closed instead of falling through.
        #expect(
            try bridge.characterUtf16Range(
                nodeId: 0xDEAD_BEEF,
                text: liveGeom.text,
                x: Float(caret.x),
                y: Float(caret.y + 4.0)
            ) == nil
        )
    }
}

@MainActor
private final class MockPasteboardBackend: FormaPasteboardBackend {
    var payload = FormaClipboardPayload()

    func readPayload() -> FormaClipboardPayload {
        payload
    }

    func writePayload(_ payload: FormaClipboardPayload) {
        self.payload = payload
    }
}

@MainActor
private final class MockHybridBackend: FormaHybridViewBackend {
    enum MockError: Error, Equatable {
        case boom
    }

    var events: [String] = []
    var nextError: Error?

    func insertNativeView(
        viewId: UInt64,
        kind: FormaHybridViewKind,
        geometry: FormaHybridGeometry,
        at index: Int
    ) throws {
        if let err = nextError {
            nextError = nil
            throw err
        }
        events.append("insert:\(viewId):\(kind.rawValue):at\(index)")
    }

    func updateNativeView(
        viewId: UInt64,
        geometry: FormaHybridGeometry,
        at index: Int
    ) throws {
        if let err = nextError {
            nextError = nil
            throw err
        }
        events.append("update:\(viewId):at\(index)")
    }

    func removeNativeView(viewId: UInt64) throws {
        if let err = nextError {
            nextError = nil
            throw err
        }
        events.append("remove:\(viewId)")
    }
}
