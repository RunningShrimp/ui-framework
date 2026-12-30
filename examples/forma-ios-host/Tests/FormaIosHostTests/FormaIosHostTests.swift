import Foundation
import Testing
@testable import FormaIosHost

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
}
