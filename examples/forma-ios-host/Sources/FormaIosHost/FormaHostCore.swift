import CoreGraphics
import Foundation

/// Errors produced when validating or mutating iOS host scene state.
public enum FormaHostError: Error, Equatable, Sendable {
    case invalidScaleFactor(Double)
    case invalidSafeInsets(FormaSafeInsets)
    case invalidViewportSize(width: Double, height: Double)
    case invalidClipboardPayload(String)
    case sceneAlreadyExists(String)
    case sceneNotFound(String)
}

/// Safe-area insets in logical points (layout-direction aware: leading/trailing).
public struct FormaSafeInsets: Equatable, Sendable {
    public var top: Double
    public var leading: Double
    public var bottom: Double
    public var trailing: Double

    public static let zero = FormaSafeInsets(top: 0, leading: 0, bottom: 0, trailing: 0)

    public init(top: Double, leading: Double, bottom: Double, trailing: Double) {
        self.top = top
        self.leading = leading
        self.bottom = bottom
        self.trailing = trailing
    }

    /// Returns `true` when every edge is finite and non-negative.
    public var isValid: Bool {
        top.isFinite && top >= 0
            && leading.isFinite && leading >= 0
            && bottom.isFinite && bottom >= 0
            && trailing.isFinite && trailing >= 0
    }
}

/// Viewport dimensions in logical points.
public struct FormaViewportSize: Equatable, Sendable {
    public var width: Double
    public var height: Double

    public static let zero = FormaViewportSize(width: 0, height: 0)

    public init(width: Double, height: Double) {
        self.width = width
        self.height = height
    }

    /// Returns `true` when both dimensions are finite and non-negative.
    public var isValid: Bool {
        width.isFinite && width >= 0 && height.isFinite && height >= 0
    }
}

/// Host accessibility and appearance environment propagated from `UITraitCollection`
/// and `UIAccessibility`.
public struct FormaEnvironmentState: Equatable, Sendable {
    public var isDark: Bool
    public var highContrast: Bool
    public var reduceMotion: Bool

    public static let `default` = FormaEnvironmentState(
        isDark: false,
        highContrast: false,
        reduceMotion: false
    )

    public init(isDark: Bool, highContrast: Bool, reduceMotion: Bool) {
        self.isDark = isDark
        self.highContrast = highContrast
        self.reduceMotion = reduceMotion
    }
}

/// Semantic role for an accessibility node exposed to VoiceOver.
public enum FormaAxRole: String, Equatable, Sendable {
    case button
    case link
    case header
    case staticText
    case textField
    case image
    case checkbox
    case switchControl
    case slider
    case adjustable
    case container
    case other
}

/// Axis-aligned rectangle in container logical points.
public struct FormaRect: Equatable, Sendable {
    public var x: Double
    public var y: Double
    public var width: Double
    public var height: Double

    public static let zero = FormaRect(x: 0, y: 0, width: 0, height: 0)

    public init(x: Double, y: Double, width: Double, height: Double) {
        self.x = x
        self.y = y
        self.width = width
        self.height = height
    }

    /// Returns `true` when all components are finite and width/height are strictly positive.
    public var isNonEmptyValid: Bool {
        x.isFinite && y.isFinite && width.isFinite && height.isFinite && width > 0 && height > 0
    }
}

/// Platform-neutral display frame-rate range matching `CAFrameRateRange`.
public struct FormaFrameRateRange: Equatable, Sendable {
    public let minimum: Float
    public let maximum: Float
    public let preferred: Float

    public init(minimum: Float, maximum: Float, preferred: Float) {
        self.minimum = minimum
        self.maximum = maximum
        self.preferred = preferred
    }
}

/// Single line/selection rectangle entry in world/container logical points.
public struct FormaTextRectEntry: Equatable, Sendable {
    public var rect: FormaRect
    public var utf16Start: Int
    public var utf16End: Int
    public var containsStart: Bool
    public var containsEnd: Bool
    public var isRightToLeft: Bool

    public init(
        rect: FormaRect,
        utf16Start: Int,
        utf16End: Int,
        containsStart: Bool,
        containsEnd: Bool,
        isRightToLeft: Bool
    ) {
        self.rect = rect
        self.utf16Start = max(utf16Start, 0)
        self.utf16End = max(utf16End, self.utf16Start)
        self.containsStart = containsStart
        self.containsEnd = containsEnd
        self.isRightToLeft = isRightToLeft
    }
}

/// Optional per-glyph bounds used for `UITextInput.characterRange(at:)` and local hit-testing.
public struct FormaTextGlyphBounds: Equatable, Sendable {
    public var utf16Start: Int
    public var utf16End: Int
    public var rect: FormaRect

    public init(utf16Start: Int, utf16End: Int, rect: FormaRect) {
        self.utf16Start = max(utf16Start, 0)
        self.utf16End = max(utf16End, self.utf16Start)
        self.rect = rect
    }
}

/// Base text writing direction aligned with `NSWritingDirection`.
public enum FormaWritingDirection: Int, Equatable, Sendable {
    case natural = -1
    case leftToRight = 0
    case rightToLeft = 1
}

/// Synced text geometry snapshot for the currently focused editable node.
///
/// Live UniFFI snapshots populate caret and selection rects from `FormaSession`; when
/// `glyphRects` is empty, `FormaUniffiBridge.characterUtf16Range(nodeId:text:x:y:)` queries
/// Rust's live `closestTextByteOffset` inside the node world bounds.
public struct FormaTextGeometrySnapshot: Equatable, Sendable {
    public static let defaultCaretRect = FormaRect(x: 0, y: 0, width: 2, height: 20)

    public var nodeId: UInt64
    public var text: String
    public var caretUtf16Offset: Int?
    public var caretRect: FormaRect?
    public var selectionUtf16Range: NSRange?
    public var selectionRects: [FormaTextRectEntry]
    public var glyphRects: [FormaTextGlyphBounds]

    public init(
        nodeId: UInt64,
        text: String,
        caretUtf16Offset: Int? = nil,
        caretRect: FormaRect? = nil,
        selectionUtf16Range: NSRange? = nil,
        selectionRects: [FormaTextRectEntry] = [],
        glyphRects: [FormaTextGlyphBounds] = []
    ) {
        self.nodeId = nodeId
        self.text = text
        self.caretUtf16Offset = caretUtf16Offset
        self.caretRect = caretRect
        self.selectionUtf16Range = selectionUtf16Range
        self.selectionRects = selectionRects
        self.glyphRects = glyphRects
    }

    /// Converts a UTF-8 byte offset in `text` to a UTF-16 offset, walking backward to the
    /// nearest valid scalar boundary when the byte offset lands mid-codepoint.
    public static func utf16Offset(fromUtf8Byte byteOffset: Int, in text: String) -> Int {
        let utf8 = text.utf8
        let total = utf8.count
        if byteOffset <= 0 { return 0 }
        if byteOffset >= total { return text.utf16.count }
        var clamped = byteOffset
        while clamped > 0 {
            let candidate = utf8.index(utf8.startIndex, offsetBy: clamped)
            if let scalarIndex = String.Index(candidate, within: text) {
                return text.utf16.distance(from: text.utf16.startIndex, to: scalarIndex)
            }
            clamped -= 1
        }
        return 0
    }

    public func resolvedCaretRect() -> FormaRect {
        if let caretRect, caretRect.isNonEmptyValid {
            return caretRect
        }
        return Self.defaultCaretRect
    }

    public func resolvedFirstRect(forUtf16Range range: NSRange) -> FormaRect {
        let overlapping = matchingSelectionRects(forUtf16Range: range)
        if let first = overlapping.first {
            return first.rect
        }
        return resolvedCaretRect()
    }

    public func resolvedSelectionRects(forUtf16Range range: NSRange) -> [FormaTextRectEntry] {
        guard range.location != NSNotFound, range.location >= 0, range.length > 0 else {
            return []
        }
        let overlapping = matchingSelectionRects(forUtf16Range: range)
        if !overlapping.isEmpty {
            return overlapping
        }
        let (end, overflow) = range.location.addingReportingOverflow(range.length)
        let safeEnd = overflow ? range.location : end
        return [
            FormaTextRectEntry(
                rect: resolvedCaretRect(),
                utf16Start: range.location,
                utf16End: safeEnd,
                containsStart: true,
                containsEnd: true,
                isRightToLeft: false
            ),
        ]
    }

    public func closestUtf16Offset(x: Double, y: Double) -> Int? {
        guard x.isFinite, y.isFinite else { return nil }
        let validGlyphs = glyphRects.filter { $0.rect.isNonEmptyValid }
        if !validGlyphs.isEmpty {
            var best: (dist: Double, offset: Int)?
            for glyph in validGlyphs {
                let r = glyph.rect
                let dx = x < r.x ? (r.x - x) : (x > r.x + r.width ? (x - (r.x + r.width)) : 0)
                let dy = y < r.y ? (r.y - y) : (y > r.y + r.height ? (y - (r.y + r.height)) : 0)
                let dist = dx * dx + dy * dy
                let midpoint = r.x + r.width * 0.5
                let offset = x <= midpoint ? glyph.utf16Start : glyph.utf16End
                if let current = best {
                    if dist < current.dist {
                        best = (dist, offset)
                    }
                } else {
                    best = (dist, offset)
                }
            }
            return best?.offset
        }
        return nil
    }

    public func characterUtf16Range(x: Double, y: Double) -> NSRange? {
        guard x.isFinite, y.isFinite else { return nil }
        for glyph in glyphRects where glyph.rect.isNonEmptyValid {
            let r = glyph.rect
            if x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height {
                return NSRange(location: glyph.utf16Start, length: glyph.utf16End - glyph.utf16Start)
            }
        }
        return nil
    }

    /// Maps a UTF-16 offset in `text` to the enclosing composed character's UTF-16 `NSRange`.
    public static func characterUtf16Range(atUtf16Offset utf16Offset: Int, in text: String) -> NSRange? {
        guard !text.isEmpty, utf16Offset >= 0, utf16Offset <= text.utf16.count else {
            return nil
        }
        let targetIndex: String.Index
        if utf16Offset == text.utf16.count {
            targetIndex = text.index(before: text.endIndex)
        } else {
            let utf16 = text.utf16
            var clamped = utf16Offset
            var resolved: String.Index?
            while clamped >= 0 {
                let raw = utf16.index(utf16.startIndex, offsetBy: clamped)
                if let idx = String.Index(raw, within: text) {
                    resolved = idx
                    break
                }
                clamped -= 1
            }
            guard let found = resolved else { return nil }
            targetIndex = found < text.endIndex ? found : text.index(before: text.endIndex)
        }
        var cursor = text.startIndex
        while cursor < text.endIndex {
            let next = text.index(after: cursor)
            if targetIndex < next {
                let start = text.utf16.distance(from: text.utf16.startIndex, to: cursor)
                let end = text.utf16.distance(from: text.utf16.startIndex, to: next)
                return NSRange(location: start, length: end - start)
            }
            cursor = next
        }
        return nil
    }

    /// Resolves paragraph directionality at `offset` from valid selection rects or strong bidi scalars.
    public func isRightToLeft(atUtf16Offset offset: Int) -> Bool? {
        if let entry = selectionRects.first(where: {
            $0.rect.isNonEmptyValid && offset >= $0.utf16Start && offset <= $0.utf16End
        }) {
            return entry.isRightToLeft
        }
        return Self.detectStrongDirection(in: text, aroundUtf16Offset: offset)
    }

    private static func detectStrongDirection(in text: String, aroundUtf16Offset offset: Int) -> Bool? {
        guard !text.isEmpty else { return nil }
        let utf16 = text.utf16
        let clamped = min(max(offset, 0), utf16.count)
        var pos = clamped
        var anchor = text.startIndex
        while pos > 0 {
            let raw = utf16.index(utf16.startIndex, offsetBy: pos)
            if let idx = String.Index(raw, within: text) {
                anchor = idx
                break
            }
            pos -= 1
        }
        var lineStart = anchor
        while lineStart > text.startIndex {
            let prev = text.index(before: lineStart)
            if text[prev] == "\n" || text[prev] == "\r" {
                break
            }
            lineStart = prev
        }
        var lineEnd = anchor
        while lineEnd < text.endIndex && text[lineEnd] != "\n" && text[lineEnd] != "\r" {
            lineEnd = text.index(after: lineEnd)
        }
        for scalar in text[lineStart..<lineEnd].unicodeScalars {
            let v = scalar.value
            if v == 0x200F
                || (0x0590...0x05FF).contains(v)
                || (0x0600...0x065F).contains(v)
                || (0x066E...0x06EF).contains(v)
                || (0x06FA...0x08FF).contains(v)
                || (0xFB1D...0xFDFF).contains(v)
                || (0xFE70...0xFEFC).contains(v) {
                return true
            }
            if v == 0x200E
                || (0x0041...0x005A).contains(v)
                || (0x0061...0x007A).contains(v)
                || (0x00C0...0x02AF).contains(v)
                || (0x0370...0x052F).contains(v)
                || (0x0900...0x097F).contains(v)
                || (0x0E00...0x0E7F).contains(v)
                || (0x1E00...0x1EFF).contains(v)
                || (0x3040...0x30FF).contains(v)
                || (0x4E00...0x9FFF).contains(v)
                || (0xAC00...0xD7AF).contains(v) {
                return false
            }
        }
        return nil
    }

    private func matchingSelectionRects(forUtf16Range range: NSRange) -> [FormaTextRectEntry] {
        guard range.location != NSNotFound, range.location >= 0, range.length >= 0 else {
            return []
        }
        let (end, overflow) = range.location.addingReportingOverflow(range.length)
        let queryStart = range.location
        let queryEnd = overflow ? Int.max : end
        return selectionRects.filter { entry in
            guard entry.rect.isNonEmptyValid else { return false }
            if range.length == 0 {
                return queryStart >= entry.utf16Start && queryStart <= entry.utf16End
            }
            return entry.utf16Start < queryEnd && entry.utf16End > queryStart
        }
    }
}

/// Semantic relation attached to a `FormaAxNode` (`SPEC-V4-06-R4`).
public struct FormaAxRelation: Equatable, Sendable {
    public var kind: UInt8
    public var target: UInt64

    public init(kind: UInt8, target: UInt64) {
        self.kind = kind
        self.target = target
    }
}

/// Agent tool-action metadata attached to a `FormaAxNode` (never executes bypassing HITL).
public struct FormaAxAgentAction: Equatable, Sendable {
    public var name: String
    public var description: String
    public var risk: UInt8

    public init(name: String, description: String, risk: UInt8) {
        self.name = name
        self.description = description
        self.risk = risk
    }
}

/// Accessibility node snapshot supplied by the FormaUI runtime.
public struct FormaAxNode: Equatable, Identifiable, Sendable {
    public var id: UInt64
    public var role: FormaAxRole
    public var label: String
    public var value: String?
    public var frame: FormaRect
    public var enabled: Bool
    public var focused: Bool
    public var selected: Bool
    public var parentId: UInt64?
    public var liveRegion: UInt8
    public var relations: [FormaAxRelation]
    public var agentActions: [FormaAxAgentAction]

    public init(
        id: UInt64,
        role: FormaAxRole,
        label: String,
        value: String? = nil,
        frame: FormaRect = .zero,
        enabled: Bool = true,
        focused: Bool = false,
        selected: Bool = false,
        parentId: UInt64? = nil,
        liveRegion: UInt8 = 0,
        relations: [FormaAxRelation] = [],
        agentActions: [FormaAxAgentAction] = []
    ) {
        self.id = id
        self.role = role
        self.label = label
        self.value = value
        self.frame = frame
        self.enabled = enabled
        self.focused = focused
        self.selected = selected
        self.parentId = parentId
        self.liveRegion = liveRegion
        self.relations = relations
        self.agentActions = agentActions
    }
}

/// Platform-neutral trait flags mapped directly to `UIAccessibilityTraits`.
public struct FormaAxTraits: OptionSet, Equatable, Sendable {
    public let rawValue: UInt64

    public init(rawValue: UInt64) {
        self.rawValue = rawValue
    }

    public static let button = FormaAxTraits(rawValue: 1 << 0)
    public static let link = FormaAxTraits(rawValue: 1 << 1)
    public static let header = FormaAxTraits(rawValue: 1 << 2)
    public static let staticText = FormaAxTraits(rawValue: 1 << 3)
    public static let image = FormaAxTraits(rawValue: 1 << 4)
    public static let adjustable = FormaAxTraits(rawValue: 1 << 5)
    public static let selected = FormaAxTraits(rawValue: 1 << 6)
    public static let notEnabled = FormaAxTraits(rawValue: 1 << 7)
}

/// Projected VoiceOver metadata derived from a `FormaAxNode` and its ancestor chain.
public struct FormaAccessibilityProjection: Equatable, Identifiable, Sendable {
    public var id: UInt64
    public var identifier: String
    public var label: String
    public var value: String?
    public var frame: FormaRect
    public var traits: FormaAxTraits
    public var focused: Bool
    public var effectiveEnabled: Bool
    public var parentId: UInt64?
    public var ancestorIds: [UInt64]
    public var liveRegion: UInt8
    public var relations: [FormaAxRelation]
    public var agentActions: [FormaAxAgentAction]

    /// Projects raw accessibility nodes into VoiceOver elements while preserving
    /// ancestor chains and propagating disabled state safely even on malformed cycles.
    public static func project(nodes: [FormaAxNode]) -> [FormaAccessibilityProjection] {
        var byId: [UInt64: FormaAxNode] = [:]
        byId.reserveCapacity(nodes.count)
        for node in nodes {
            byId[node.id] = node
        }

        return nodes.map { node in
            var ancestors: [UInt64] = []
            var visited: Set<UInt64> = [node.id]
            var effectiveEnabled = node.enabled
            var currentParent = node.parentId

            while let parentId = currentParent,
                  !visited.contains(parentId),
                  let parent = byId[parentId] {
                ancestors.append(parentId)
                visited.insert(parentId)
                if !parent.enabled {
                    effectiveEnabled = false
                }
                currentParent = parent.parentId
            }

            var traits = baseTraits(for: node.role)
            if node.selected {
                traits.insert(.selected)
            }
            if !effectiveEnabled {
                traits.insert(.notEnabled)
            }

            return FormaAccessibilityProjection(
                id: node.id,
                identifier: "forma-node-\(node.id)",
                label: node.label,
                value: node.value,
                frame: node.frame,
                traits: traits,
                focused: node.focused,
                effectiveEnabled: effectiveEnabled,
                parentId: node.parentId.flatMap { byId[$0] != nil ? $0 : nil },
                ancestorIds: ancestors,
                liveRegion: node.liveRegion,
                relations: node.relations,
                agentActions: node.agentActions
            )
        }
    }

    private static func baseTraits(for role: FormaAxRole) -> FormaAxTraits {
        switch role {
        case .button:
            return [.button]
        case .link:
            return [.link]
        case .header:
            return [.header]
        case .staticText:
            return [.staticText]
        case .image:
            return [.image]
        case .slider, .adjustable:
            return [.adjustable]
        case .checkbox, .switchControl:
            return [.button]
        case .textField, .container, .other:
            return []
        }
    }
}

/// Touch lifecycle phase forwarded from UIKit.
public enum FormaTouchPhase: Equatable, Sendable {
    case began
    case moved
    case ended
    case cancelled
}

/// Pointer device class forwarded from `UITouch.type`.
public enum FormaPointerKind: String, Equatable, Sendable {
    case touch
    case pencil
    case indirect
}

/// Single pointer event in view-local logical points, including optional Apple Pencil telemetry.
public struct FormaTouchEvent: Equatable, Sendable {
    public var pointerId: UInt64
    public var phase: FormaTouchPhase
    public var x: Double
    public var y: Double
    public var timestamp: Double
    public var kind: FormaPointerKind
    public var pressure: Double
    public var altitudeAngle: Double
    public var azimuthAngle: Double
    public var tiltX: Double
    public var tiltY: Double
    public var isCoalesced: Bool

    public init(
        pointerId: UInt64,
        phase: FormaTouchPhase,
        x: Double,
        y: Double,
        timestamp: Double,
        kind: FormaPointerKind = .touch,
        pressure: Double = 0.0,
        altitudeAngle: Double = .pi / 2.0,
        azimuthAngle: Double = 0.0,
        tiltX: Double = 0.0,
        tiltY: Double = 0.0,
        isCoalesced: Bool = false
    ) {
        self.pointerId = pointerId
        self.phase = phase
        self.x = x
        self.y = y
        self.timestamp = timestamp
        self.kind = kind
        self.pressure = pressure
        self.altitudeAngle = altitudeAngle
        self.azimuthAngle = azimuthAngle
        self.tiltX = tiltX
        self.tiltY = tiltY
        self.isCoalesced = isCoalesced
    }

    /// Converts spherical UIKit altitude/azimuth angles (radians) into singularity-free tilt degrees.
    public static func tiltDegrees(altitudeAngle: Double, azimuthAngle: Double) -> (tiltX: Double, tiltY: Double) {
        guard altitudeAngle.isFinite, azimuthAngle.isFinite else {
            return (0.0, 0.0)
        }
        let alt = min(max(altitudeAngle, 0.0), .pi / 2.0)
        let horiz = cos(alt)
        let vert = sin(alt)
        let eps = 1e-12
        let rawDx = horiz * cos(azimuthAngle)
        let rawDy = horiz * sin(azimuthAngle)
        let dx = abs(rawDx) < eps ? 0.0 : rawDx
        let dy = abs(rawDy) < eps ? 0.0 : rawDy
        let dz = abs(vert) < eps ? 0.0 : vert
        let rawX = atan2(dx, dz) * 180.0 / .pi
        let rawY = atan2(dy, dz) * 180.0 / .pi
        return (
            tiltX: min(max(rawX, -90.0), 90.0),
            tiltY: min(max(rawY, -90.0), 90.0)
        )
    }

    /// Clamps and sanitizes non-finite scalars to match `forma_kernel::PointerSample::sanitized()`.
    public func sanitized() -> FormaTouchEvent {
        let safeX = x.isFinite ? x : 0.0
        let safeY = y.isFinite ? y : 0.0
        let safeTs = timestamp.isFinite ? timestamp : 0.0
        let safePressure = pressure.isFinite ? min(max(pressure, 0.0), 1.0) : 0.0
        let safeAlt = altitudeAngle.isFinite ? min(max(altitudeAngle, 0.0), .pi / 2.0) : (.pi / 2.0)
        let twoPi = 2.0 * Double.pi
        let safeAz: Double
        if azimuthAngle.isFinite {
            let rem = azimuthAngle.truncatingRemainder(dividingBy: twoPi)
            safeAz = rem < 0.0 ? rem + twoPi : rem
        } else {
            safeAz = 0.0
        }
        let safeTiltX = tiltX.isFinite ? min(max(tiltX, -90.0), 90.0) : 0.0
        let safeTiltY = tiltY.isFinite ? min(max(tiltY, -90.0), 90.0) : 0.0
        return FormaTouchEvent(
            pointerId: pointerId,
            phase: phase,
            x: safeX,
            y: safeY,
            timestamp: safeTs,
            kind: kind,
            pressure: safePressure,
            altitudeAngle: safeAlt,
            azimuthAngle: safeAz,
            tiltX: safeTiltX,
            tiltY: safeTiltY,
            isCoalesced: isCoalesced
        )
    }
}

/// `UITextInput` marked-text, selection, replacement, and commit state machine.
///
/// Tracks absolute UTF-16 `selectionRange` and optional `markedStartUtf16` / `markedSelectionOffset`
/// so non-empty selections and intra-composition carets stay total and force-unwrap-free.
public struct FormaImeState: Equatable, Sendable {
    private var text: String
    private var selectionRange: NSRange
    public private(set) var markedText: String?
    private var markedStartUtf16: Int?
    private var markedSelectionOffset: Int

    public init(text: String = "") {
        self.text = text
        self.selectionRange = NSRange(location: text.utf16.count, length: 0)
        self.markedText = nil
        self.markedStartUtf16 = nil
        self.markedSelectionOffset = 0
    }

    /// Full visible text including any active marked composition string.
    public var currentText: String {
        text
    }

    /// Whether an IME composition session is currently active.
    public var isComposing: Bool {
        markedText != nil
    }

    /// UTF-16 range of the marked composition substring, if any.
    public var markedUtf16Range: NSRange? {
        guard let markedText, let start = markedStartUtf16 else { return nil }
        return NSRange(location: start, length: markedText.utf16.count)
    }

    /// Current UTF-16 selection (or collapsed caret) range.
    public var selectedUtf16Range: NSRange {
        selectionRange
    }

    /// Selected substring when `selectedUtf16Range` is non-empty.
    public var selectedText: String? {
        guard selectionRange.length > 0 else { return nil }
        return substring(inUtf16Range: selectionRange)
    }

    /// Begins a composition session replacing the active marked text or selection.
    public mutating func beginComposition(_ marked: String) {
        updateComposition(marked, selectedUtf16Range: nil)
    }

    /// Updates marked composition text while preserving optional intra-marked `selectedUtf16Range`.
    public mutating func updateComposition(_ marked: String, selectedUtf16Range: NSRange? = nil) {
        if marked.isEmpty {
            cancelComposition()
            return
        }
        let targetRange = markedUtf16Range ?? selectionRange
        guard let bounds = resolveScalarBounds(in: text, range: targetRange, clampLength: true) else {
            return
        }
        let startUtf16 = targetRange.location
        text.replaceSubrange(bounds.start..<bounds.end, with: marked)
        markedText = marked
        markedStartUtf16 = startUtf16

        let markedLen = marked.utf16.count
        var relLoc = markedLen
        var relLen = 0
        if let sel = selectedUtf16Range, sel.location != NSNotFound, sel.location >= 0 {
            let clampedLoc = min(sel.location, markedLen)
            relLoc = snapBackwardUtf16(in: marked, offset: clampedLoc)
            let safeLen = min(max(sel.length, 0), markedLen - relLoc)
            let rawEnd = relLoc + safeLen
            let snappedEnd = snapBackwardUtf16(in: marked, offset: rawEnd)
            relLen = max(0, snappedEnd - relLoc)
        }
        markedSelectionOffset = relLoc
        selectionRange = NSRange(location: startUtf16 + relLoc, length: relLen)
    }

    /// Commits final text replacing active marked text or selection, clearing marked state.
    public mutating func commitText(_ incoming: String) {
        let targetRange = markedUtf16Range ?? selectionRange
        guard let bounds = resolveScalarBounds(in: text, range: targetRange, clampLength: true) else {
            return
        }
        let startUtf16 = targetRange.location
        text.replaceSubrange(bounds.start..<bounds.end, with: incoming)
        markedText = nil
        markedStartUtf16 = nil
        markedSelectionOffset = 0
        selectionRange = NSRange(location: startUtf16 + incoming.utf16.count, length: 0)
    }

    /// Cancels active marked composition, restoring committed text and clearing marked offsets.
    public mutating func cancelComposition() {
        if let range = markedUtf16Range,
           let bounds = resolveScalarBounds(in: text, range: range, clampLength: true) {
            text.removeSubrange(bounds.start..<bounds.end)
            selectionRange = NSRange(location: range.location, length: 0)
        }
        markedText = nil
        markedStartUtf16 = nil
        markedSelectionOffset = 0
    }

    /// Deletes one grapheme from marked text first, otherwise deletes active selection or char before caret.
    @discardableResult
    public mutating func deleteBackward() -> Bool {
        if var marked = markedText, let start = markedStartUtf16 {
            guard let bounds = resolveScalarBounds(
                in: text,
                range: NSRange(location: start, length: marked.utf16.count),
                clampLength: true
            ) else {
                markedText = nil
                markedStartUtf16 = nil
                markedSelectionOffset = 0
                return false
            }
            if marked.isEmpty {
                markedText = nil
                markedStartUtf16 = nil
                markedSelectionOffset = 0
                return true
            }
            marked.removeLast()
            text.replaceSubrange(bounds.start..<bounds.end, with: marked)
            if marked.isEmpty {
                markedText = nil
                markedStartUtf16 = nil
                markedSelectionOffset = 0
                selectionRange = NSRange(location: start, length: 0)
            } else {
                markedText = marked
                markedSelectionOffset = marked.utf16.count
                selectionRange = NSRange(location: start + marked.utf16.count, length: 0)
            }
            return true
        }
        if selectionRange.length > 0,
           let bounds = resolveScalarBounds(in: text, range: selectionRange, clampLength: true) {
            text.removeSubrange(bounds.start..<bounds.end)
            selectionRange = NSRange(location: selectionRange.location, length: 0)
            return true
        }
        guard selectionRange.location > 0,
              let caret = scalarIndex(in: text, utf16Offset: selectionRange.location),
              caret > text.startIndex else {
            return false
        }
        let prev = text.index(before: caret)
        let deletedUtf16 = text[prev..<caret].utf16.count
        text.removeSubrange(prev..<caret)
        selectionRange = NSRange(location: max(0, selectionRange.location - deletedUtf16), length: 0)
        return true
    }

    /// Replaces a UTF-16 range safely, ignoring out-of-bounds or mid-surrogate ranges.
    public mutating func replaceUtf16Range(_ range: NSRange, with replacement: String) {
        guard let bounds = resolveScalarBounds(in: text, range: range, clampLength: true) else {
            return
        }
        text.replaceSubrange(bounds.start..<bounds.end, with: replacement)
        markedText = nil
        markedStartUtf16 = nil
        markedSelectionOffset = 0
        selectionRange = NSRange(location: range.location + replacement.utf16.count, length: 0)
    }

    /// Sets a non-empty or collapsed UTF-16 selection range, ignoring out-of-bounds, overflow,
    /// or mid-surrogate endpoints without disturbing active state.
    public mutating func setSelectedUtf16Range(_ range: NSRange) {
        guard let _ = resolveScalarBounds(in: text, range: range, clampLength: false) else {
            return
        }
        selectionRange = range
        markedText = nil
        markedStartUtf16 = nil
        markedSelectionOffset = 0
    }

    /// Moves the caret to a UTF-16 offset clamped to the current text length,
    /// ignoring mid-surrogate offsets without altering cursor or marked text.
    public mutating func setCursorUtf16Offset(_ offset: Int) {
        let clamped = min(max(offset, 0), text.utf16.count)
        guard scalarIndex(in: text, utf16Offset: clamped) != nil else { return }
        selectionRange = NSRange(location: clamped, length: 0)
        markedText = nil
        markedStartUtf16 = nil
        markedSelectionOffset = 0
    }

    private func scalarIndex(in value: String, utf16Offset: Int) -> String.Index? {
        let utf16 = value.utf16
        guard utf16Offset >= 0, utf16Offset <= utf16.count else { return nil }
        let raw = utf16.index(utf16.startIndex, offsetBy: utf16Offset)
        return String.Index(raw, within: value)
    }

    private func snapBackwardUtf16(in value: String, offset: Int) -> Int {
        var cur = min(max(offset, 0), value.utf16.count)
        while cur > 0 && scalarIndex(in: value, utf16Offset: cur) == nil {
            cur -= 1
        }
        return cur
    }

    private func resolveScalarBounds(
        in value: String,
        range: NSRange,
        clampLength: Bool
    ) -> (start: String.Index, end: String.Index)? {
        guard range.location != NSNotFound, range.location >= 0, range.length >= 0 else {
            return nil
        }
        let utf16 = value.utf16
        let total = utf16.count
        guard range.location <= total else { return nil }
        let endOffset: Int
        if clampLength {
            let safeLen = min(range.length, total - range.location)
            endOffset = range.location + safeLen
        } else {
            let (rawEnd, overflow) = range.location.addingReportingOverflow(range.length)
            guard !overflow, rawEnd <= total else { return nil }
            endOffset = rawEnd
        }
        let rawStart = utf16.index(utf16.startIndex, offsetBy: range.location)
        let rawEnd = utf16.index(utf16.startIndex, offsetBy: endOffset)
        guard let start = String.Index(rawStart, within: value),
              let end = String.Index(rawEnd, within: value),
              start <= end else {
            return nil
        }
        return (start, end)
    }

    /// Returns the substring covering a UTF-16 range, or `nil` if empty/invalid.
    public func substring(inUtf16Range range: NSRange) -> String? {
        guard range.location >= 0, range.length >= 0 else { return nil }
        let full = currentText
        let utf16 = full.utf16
        let total = utf16.count
        guard range.location <= total else { return nil }
        let safeLen = min(range.length, total - range.location)
        let endOffset = range.location + safeLen

        let rawStart = utf16.index(utf16.startIndex, offsetBy: range.location)
        let rawEnd = utf16.index(utf16.startIndex, offsetBy: endOffset)
        guard let start = String.Index(rawStart, within: full),
              let end = String.Index(rawEnd, within: full),
              start <= end else {
            return nil
        }
        return String(full[start..<end])
    }
}

/// Dirty-driven `CADisplayLink` frame pacer that skips idle vsync callbacks.
public struct FormaDisplayLinkPacer: Equatable, Sendable {
    /// Preferred ProMotion range requested on 120Hz-capable iOS devices.
    public static let preferredFrameRateRange = FormaFrameRateRange(
        minimum: 60,
        maximum: 120,
        preferred: 120
    )

    public private(set) var isDirty: Bool
    public private(set) var renderedFrames: UInt64 = 0
    public private(set) var skippedFrames: UInt64 = 0
    public private(set) var lastFrameTimestamp: Double?
    private var pendingTimestamp: Double?
    private let minFrameInterval: Double

    /// Creates a pacer; `initiallyDirty` defaults to `true` so the first paint runs.
    public init(initiallyDirty: Bool = true, minFrameInterval: Double = 0.0) {
        self.isDirty = initiallyDirty
        self.minFrameInterval = minFrameInterval.isFinite && minFrameInterval > 0
            ? minFrameInterval
            : 0.0
    }

    /// Marks the scene dirty so the next eligible vsync renders a frame.
    public mutating func markDirty() {
        isDirty = true
    }

    /// Returns `true` when the scene is dirty and `timestamp` satisfies pacing checks.
    /// Otherwise increments `skippedFrames` and returns `false`.
    public mutating func shouldRenderFrame(timestamp: Double) -> Bool {
        guard isDirty, timestamp.isFinite else {
            skippedFrames += 1
            return false
        }
        if let last = lastFrameTimestamp, minFrameInterval > 0, (timestamp - last) < minFrameInterval {
            skippedFrames += 1
            return false
        }
        pendingTimestamp = timestamp
        return true
    }

    /// Marks the pending frame completed and clears the dirty flag.
    public mutating func didRenderFrame() {
        isDirty = false
        renderedFrames += 1
        if let pendingTimestamp {
            lastFrameTimestamp = pendingTimestamp
            self.pendingTimestamp = nil
        }
    }
}

/// Recorded non-destructive custom accessibility action invocation.
public struct FormaAxCustomActionEvent: Equatable, Sendable {
    public let nodeId: UInt64
    public let actionName: String

    public init(nodeId: UInt64, actionName: String) {
        self.nodeId = nodeId
        self.actionName = actionName
    }
}

/// Isolated state belonging to one iPadOS / iOS `UIWindowScene`.
public struct FormaHostSession: Equatable, Identifiable, Sendable {
    public static let maxBufferedTouches = 64
    public static let maxBufferedActivations = 32

    public let id: String
    public private(set) var viewportSize: FormaViewportSize
    public private(set) var scaleFactor: Double
    public private(set) var safeInsets: FormaSafeInsets
    public private(set) var keyboardInsetBottom: Double = 0.0
    public private(set) var environment: FormaEnvironmentState
    public private(set) var axNodes: [FormaAxNode] = []
    public private(set) var textGeometry: FormaTextGeometrySnapshot?
    public private(set) var baseWritingDirection: FormaWritingDirection?
    public var ime: FormaImeState = FormaImeState()
    public var pacer: FormaDisplayLinkPacer = FormaDisplayLinkPacer()
    public private(set) var recentTouches: [FormaTouchEvent] = []
    public private(set) var activatedAxIds: [UInt64] = []
    public private(set) var activatedAxCustomActions: [FormaAxCustomActionEvent] = []
    public private(set) var revision: UInt64 = 0

    /// Base safe-area insets merged with the active docked keyboard bottom inset.
    /// Hiding the keyboard (`keyboardInsetBottom == 0`) restores `safeInsets.bottom`.
    public var effectiveSafeInsets: FormaSafeInsets {
        FormaSafeInsets(
            top: safeInsets.top,
            leading: safeInsets.leading,
            bottom: max(safeInsets.bottom, keyboardInsetBottom),
            trailing: safeInsets.trailing
        )
    }

    public init(
        id: String,
        viewportSize: FormaViewportSize = .zero,
        scaleFactor: Double = 1.0,
        safeInsets: FormaSafeInsets = .zero,
        environment: FormaEnvironmentState = .default
    ) throws {
        guard viewportSize.isValid else {
            throw FormaHostError.invalidViewportSize(width: viewportSize.width, height: viewportSize.height)
        }
        guard scaleFactor.isFinite, scaleFactor > 0 else {
            throw FormaHostError.invalidScaleFactor(scaleFactor)
        }
        guard safeInsets.isValid else {
            throw FormaHostError.invalidSafeInsets(safeInsets)
        }
        self.id = id
        self.viewportSize = viewportSize
        self.scaleFactor = scaleFactor
        self.safeInsets = safeInsets
        self.environment = environment
    }

    fileprivate mutating func setViewportSize(_ size: FormaViewportSize) throws {
        guard size.isValid else {
            throw FormaHostError.invalidViewportSize(width: size.width, height: size.height)
        }
        if viewportSize != size {
            viewportSize = size
            bumpDirty()
        }
    }

    fileprivate mutating func setScaleFactor(_ value: Double) throws {
        guard value.isFinite, value > 0 else {
            throw FormaHostError.invalidScaleFactor(value)
        }
        if scaleFactor != value {
            scaleFactor = value
            bumpDirty()
        }
    }

    fileprivate mutating func setSafeInsets(_ insets: FormaSafeInsets) throws {
        guard insets.isValid else {
            throw FormaHostError.invalidSafeInsets(insets)
        }
        if safeInsets != insets {
            safeInsets = insets
            bumpDirty()
        }
    }

    fileprivate mutating func setKeyboardInsetBottom(_ bottom: Double) throws {
        guard bottom.isFinite, bottom >= 0.0 else {
            throw FormaHostError.invalidSafeInsets(
                FormaSafeInsets(top: 0, leading: 0, bottom: bottom, trailing: 0)
            )
        }
        if keyboardInsetBottom != bottom {
            keyboardInsetBottom = bottom
            bumpDirty()
        }
    }

    fileprivate mutating func setEnvironment(_ next: FormaEnvironmentState) {
        if environment != next {
            environment = next
            bumpDirty()
        }
    }

    fileprivate mutating func setAxNodes(_ nodes: [FormaAxNode]) {
        if axNodes != nodes {
            axNodes = nodes
            bumpDirty()
        }
    }

    fileprivate mutating func setTextGeometry(_ snapshot: FormaTextGeometrySnapshot?) {
        if textGeometry?.nodeId != snapshot?.nodeId {
            baseWritingDirection = nil
        }
        if textGeometry != snapshot {
            textGeometry = snapshot
            bumpDirty()
        }
    }

    fileprivate mutating func setBaseWritingDirection(_ direction: FormaWritingDirection?) {
        if baseWritingDirection != direction {
            baseWritingDirection = direction
            bumpDirty()
        }
    }

    fileprivate mutating func appendTouch(_ event: FormaTouchEvent) {
        recentTouches.append(event.sanitized())
        if recentTouches.count > Self.maxBufferedTouches {
            recentTouches.removeFirst(recentTouches.count - Self.maxBufferedTouches)
        }
        bumpDirty()
    }

    fileprivate mutating func recordActivation(nodeId: UInt64) -> Bool {
        let projected = FormaAccessibilityProjection.project(nodes: axNodes)
        guard let node = projected.first(where: { $0.id == nodeId }), node.effectiveEnabled else {
            return false
        }
        activatedAxIds.append(nodeId)
        if activatedAxIds.count > Self.maxBufferedActivations {
            activatedAxIds.removeFirst(activatedAxIds.count - Self.maxBufferedActivations)
        }
        bumpDirty()
        return true
    }

    fileprivate func isEligibleCustomAction(nodeId: UInt64, actionName: String) -> Bool {
        let projected = FormaAccessibilityProjection.project(nodes: axNodes)
        guard let node = projected.first(where: { $0.id == nodeId }),
              node.effectiveEnabled,
              let action = node.agentActions.first(where: { $0.name == actionName }),
              action.risk != 2 else {
            return false
        }
        return true
    }

    fileprivate mutating func recordCustomAction(nodeId: UInt64, actionName: String) -> Bool {
        guard isEligibleCustomAction(nodeId: nodeId, actionName: actionName) else {
            return false
        }
        activatedAxCustomActions.append(FormaAxCustomActionEvent(nodeId: nodeId, actionName: actionName))
        if activatedAxCustomActions.count > Self.maxBufferedActivations {
            activatedAxCustomActions.removeFirst(activatedAxCustomActions.count - Self.maxBufferedActivations)
        }
        bumpDirty()
        return true
    }

    fileprivate mutating func bumpDirty() {
        revision += 1
        pacer.markDirty()
    }
}

/// Thread-safe multi-scene registry isolating sessions across iPadOS `UIWindowScene` windows.
public final class FormaSceneRegistry: @unchecked Sendable {
    public static let shared = FormaSceneRegistry()

    private let lock = NSLock()
    private var sessions: [String: FormaHostSession] = [:]

    public init() {}

    /// Registers a new isolated scene session.
    @discardableResult
    public func createScene(
        id: String,
        size: FormaViewportSize = .zero,
        scaleFactor: Double = 1.0,
        safeInsets: FormaSafeInsets = .zero,
        environment: FormaEnvironmentState = .default
    ) throws -> FormaHostSession {
        let session = try FormaHostSession(
            id: id,
            viewportSize: size,
            scaleFactor: scaleFactor,
            safeInsets: safeInsets,
            environment: environment
        )
        lock.lock()
        defer { lock.unlock() }
        guard sessions[id] == nil else {
            throw FormaHostError.sceneAlreadyExists(id)
        }
        sessions[id] = session
        return session
    }

    /// Returns a snapshot of the session for `id`, or `nil` if absent.
    public func scene(id: String) -> FormaHostSession? {
        lock.lock()
        defer { lock.unlock() }
        return sessions[id]
    }

    /// Sorted list of active scene identifiers.
    public func sceneIds() -> [String] {
        lock.lock()
        defer { lock.unlock() }
        return sessions.keys.sorted()
    }

    /// Updates a scene viewport size in logical points.
    public func resize(sceneId: String, width: Double, height: Double) throws {
        try mutate(sceneId: sceneId) { session in
            try session.setViewportSize(FormaViewportSize(width: width, height: height))
        }
    }

    /// Updates a scene backing scale factor; rejects zero, negative, NaN, and infinite values.
    public func setScaleFactor(sceneId: String, scaleFactor: Double) throws {
        try mutate(sceneId: sceneId) { session in
            try session.setScaleFactor(scaleFactor)
        }
    }

    /// Updates safe-area insets; rejects negative, NaN, and infinite edges.
    public func setSafeArea(sceneId: String, insets: FormaSafeInsets) throws {
        try mutate(sceneId: sceneId) { session in
            try session.setSafeInsets(insets)
        }
    }

    /// Updates the docked software-keyboard bottom overlap inset (points); rejects negative/non-finite.
    public func setKeyboardInset(sceneId: String, bottom: Double) throws {
        try mutate(sceneId: sceneId) { session in
            try session.setKeyboardInsetBottom(bottom)
        }
    }

    /// Computes bottom overlap between `viewFrame` and `keyboardEndFrame` expressed in the **same**
    /// coordinate space (e.g., both in `self.bounds` or both in `window.coordinateSpace`).
    ///
    /// Returns `0` for empty/null/non-finite rects, non-overlapping rects, or floating iPad
    /// keyboards that do not dock near the bottom edge of `viewFrame`.
    public static func computeKeyboardOverlapBottom(
        viewFrame: CGRect,
        keyboardEndFrame: CGRect
    ) -> Double {
        guard !viewFrame.isNull, !viewFrame.isInfinite,
              !keyboardEndFrame.isNull, !keyboardEndFrame.isInfinite,
              viewFrame.origin.x.isFinite, viewFrame.origin.y.isFinite,
              viewFrame.size.width.isFinite, viewFrame.size.height.isFinite,
              keyboardEndFrame.origin.x.isFinite, keyboardEndFrame.origin.y.isFinite,
              keyboardEndFrame.size.width.isFinite, keyboardEndFrame.size.height.isFinite,
              viewFrame.width > 0, viewFrame.height > 0,
              keyboardEndFrame.width > 0, keyboardEndFrame.height > 0 else {
            return 0.0
        }
        // Floating/undocked iPad keyboards do not reserve a contiguous bottom edge inset.
        let dockTolerance: CGFloat = 1.0
        guard keyboardEndFrame.maxY >= viewFrame.maxY - dockTolerance else {
            return 0.0
        }
        let overlapRect = viewFrame.intersection(keyboardEndFrame)
        guard !overlapRect.isNull, !overlapRect.isEmpty,
              overlapRect.minY.isFinite, overlapRect.maxY.isFinite,
              overlapRect.maxY >= viewFrame.maxY - dockTolerance else {
            return 0.0
        }
        let overlap = viewFrame.maxY - overlapRect.minY
        return overlap.isFinite && overlap > 0 ? Double(overlap) : 0.0
    }

    /// Propagates dark mode, high contrast, and reduce-motion environment flags.
    public func updateEnvironment(sceneId: String, environment: FormaEnvironmentState) throws {
        try mutate(sceneId: sceneId) { session in
            session.setEnvironment(environment)
        }
    }

    /// Updates scene environment and forwards it through the appearance callback (e.g. `setAppearance`).
    public func syncEnvironment(
        sceneId: String,
        environment: FormaEnvironmentState,
        onAppearance: ((FormaEnvironmentState) throws -> Void)? = nil
    ) throws {
        try updateEnvironment(sceneId: sceneId, environment: environment)
        try onAppearance?(environment)
    }

    /// Replaces the VoiceOver accessibility node snapshot for a scene.
    public func updateAxTree(sceneId: String, nodes: [FormaAxNode]) throws {
        try mutate(sceneId: sceneId) { session in
            session.setAxNodes(nodes)
        }
    }

    /// Replaces the synced focused-input text geometry snapshot for a scene.
    public func updateTextGeometry(sceneId: String, snapshot: FormaTextGeometrySnapshot?) throws {
        try mutate(sceneId: sceneId) { session in
            session.setTextGeometry(snapshot)
        }
    }

    /// Records an explicit base writing direction override from `UITextInput.setBaseWritingDirection`.
    public func setBaseWritingDirection(sceneId: String, direction: FormaWritingDirection?) throws {
        try mutate(sceneId: sceneId) { session in
            session.setBaseWritingDirection(direction)
        }
    }

    /// Resolves base writing direction from explicit override, selection rects, text scalars, or layout fallback.
    public func resolvedWritingDirection(
        sceneId: String,
        utf16Offset: Int,
        fallbackIsRtl: Bool
    ) -> FormaWritingDirection {
        if let session = scene(id: sceneId) {
            if let override = session.baseWritingDirection, override != .natural {
                return override
            }
            if let isRtl = session.textGeometry?.isRightToLeft(atUtf16Offset: utf16Offset) {
                return isRtl ? .rightToLeft : .leftToRight
            }
        }
        return fallbackIsRtl ? .rightToLeft : .leftToRight
    }

    /// Returns the synced caret rect or a safe non-zero pre-sync default rect.
    public func resolvedCaretRect(sceneId: String, utf16Offset: Int) -> FormaRect {
        guard let snap = scene(id: sceneId)?.textGeometry else {
            return FormaTextGeometrySnapshot.defaultCaretRect
        }
        let _ = utf16Offset
        return snap.resolvedCaretRect()
    }

    /// Returns the first synced selection rect overlapping `utf16Range`, falling back safely.
    public func resolvedFirstRect(sceneId: String, utf16Range: NSRange) -> FormaRect {
        guard let snap = scene(id: sceneId)?.textGeometry else {
            return FormaTextGeometrySnapshot.defaultCaretRect
        }
        return snap.resolvedFirstRect(forUtf16Range: utf16Range)
    }

    /// Returns synced selection rects overlapping `utf16Range` (empty for empty ranges).
    public func resolvedSelectionRects(sceneId: String, utf16Range: NSRange) -> [FormaTextRectEntry] {
        guard utf16Range.location != NSNotFound, utf16Range.location >= 0, utf16Range.length > 0 else {
            return []
        }
        guard let snap = scene(id: sceneId)?.textGeometry else {
            let (end, overflow) = utf16Range.location.addingReportingOverflow(utf16Range.length)
            return [
                FormaTextRectEntry(
                    rect: FormaTextGeometrySnapshot.defaultCaretRect,
                    utf16Start: utf16Range.location,
                    utf16End: overflow ? utf16Range.location : end,
                    containsStart: true,
                    containsEnd: true,
                    isRightToLeft: false
                ),
            ]
        }
        return snap.resolvedSelectionRects(forUtf16Range: utf16Range)
    }

    /// Returns the closest UTF-16 offset for a finite point using synced glyph bounds, or `nil`.
    public func resolvedClosestUtf16Offset(sceneId: String, x: Double, y: Double) -> Int? {
        guard x.isFinite, y.isFinite, let snap = scene(id: sceneId)?.textGeometry else {
            return nil
        }
        return snap.closestUtf16Offset(x: x, y: y)
    }

    /// Records a forwarded touch event for a scene and marks it dirty.
    public func recordTouch(sceneId: String, event: FormaTouchEvent) throws {
        try mutate(sceneId: sceneId) { session in
            session.appendTouch(event)
        }
    }

    /// Attempts to activate an enabled accessibility node, returning whether it succeeded.
    @discardableResult
    public func activateAxNode(sceneId: String, nodeId: UInt64) throws -> Bool {
        try mutate(sceneId: sceneId) { session in
            session.recordActivation(nodeId: nodeId)
        }
    }

    /// Read-only eligibility check for a non-destructive custom accessibility action.
    public func canPerformAxCustomAction(
        sceneId: String,
        nodeId: UInt64,
        actionName: String
    ) throws -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard let session = sessions[sceneId] else {
            throw FormaHostError.sceneNotFound(sceneId)
        }
        return session.isEligibleCustomAction(nodeId: nodeId, actionName: actionName)
    }

    /// Gates a host `onAccessibilityCustomAction` override behind `canPerformAxCustomAction`.
    @discardableResult
    public func dispatchAxCustomActionOverride(
        sceneId: String,
        nodeId: UInt64,
        actionName: String,
        overrideHandler: (UInt64, String) -> Bool
    ) throws -> Bool {
        guard try canPerformAxCustomAction(
            sceneId: sceneId,
            nodeId: nodeId,
            actionName: actionName
        ) else {
            return false
        }
        return overrideHandler(nodeId, actionName)
    }

    /// Validates eligibility first, optionally runs `dispatch` outside the registry lock,
    /// and records/dirties only when `dispatch` (if provided) returns `true`.
    @discardableResult
    public func performAxCustomAction(
        sceneId: String,
        nodeId: UInt64,
        actionName: String,
        dispatch: ((UInt64, String) -> Bool)? = nil
    ) throws -> Bool {
        guard try canPerformAxCustomAction(
            sceneId: sceneId,
            nodeId: nodeId,
            actionName: actionName
        ) else {
            return false
        }
        if let dispatch {
            guard dispatch(nodeId, actionName) else {
                return false
            }
        }
        return try mutate(sceneId: sceneId) { session in
            session.recordCustomAction(nodeId: nodeId, actionName: actionName)
        }
    }

    /// Mutates a scene's IME state atomically and marks the scene dirty on change.
    @discardableResult
    public func withIme<T>(sceneId: String, _ body: (inout FormaImeState) -> T) throws -> T {
        try mutate(sceneId: sceneId) { session in
            let before = session.ime
            let result = body(&session.ime)
            if session.ime != before {
                session.bumpDirty()
            }
            return result
        }
    }

    /// Marks the scene dirty so the next eligible display-link tick renders.
    public func markDirty(sceneId: String) throws {
        try mutate(sceneId: sceneId) { session in
            session.bumpDirty()
        }
    }

    /// Evaluates dirty-driven pacing for a display-link callback timestamp.
    public func shouldRenderFrame(sceneId: String, timestamp: Double) throws -> Bool {
        try mutate(sceneId: sceneId) { session in
            session.pacer.shouldRenderFrame(timestamp: timestamp)
        }
    }

    /// Records completion of a rendered frame for the scene.
    public func didRenderFrame(sceneId: String) throws {
        try mutate(sceneId: sceneId) { session in
            session.pacer.didRenderFrame()
        }
    }

    /// Removes and returns the isolated session for a disconnected scene.
    @discardableResult
    public func destroyScene(id: String) -> FormaHostSession? {
        lock.lock()
        defer { lock.unlock() }
        return sessions.removeValue(forKey: id)
    }

    private func mutate<T>(sceneId: String, _ body: (inout FormaHostSession) throws -> T) throws -> T {
        lock.lock()
        defer { lock.unlock() }
        guard var session = sessions[sceneId] else {
            throw FormaHostError.sceneNotFound(sceneId)
        }
        let result = try body(&session)
        sessions[sceneId] = session
        return result
    }
}

/// Native UIKit view backing class mounted inside `FormaMetalView`.
public enum FormaHybridViewKind: UInt8, Equatable, Sendable {
    case uiView = 0
    case wkWebView = 1
}

/// Resolved container + rounded content geometry forwarded to the UIKit hybrid backend.
public struct FormaHybridGeometry: Equatable, Sendable {
    public var visibleFrame: FormaRect
    public var contentOffsetX: Double
    public var contentOffsetY: Double
    public var contentWidth: Double
    public var contentHeight: Double
    public var cornerRadius: Double
    public var zPosition: Double
    public var hidden: Bool

    public init(
        visibleFrame: FormaRect,
        contentOffsetX: Double,
        contentOffsetY: Double,
        contentWidth: Double,
        contentHeight: Double,
        cornerRadius: Double,
        zPosition: Double,
        hidden: Bool
    ) {
        self.visibleFrame = visibleFrame
        self.contentOffsetX = contentOffsetX
        self.contentOffsetY = contentOffsetY
        self.contentWidth = contentWidth
        self.contentHeight = contentHeight
        self.cornerRadius = cornerRadius
        self.zPosition = zPosition
        self.hidden = hidden
    }

    /// Returns `true` when every scalar is finite and dimensions/radius are non-negative.
    public var isValid: Bool {
        visibleFrame.x.isFinite && visibleFrame.y.isFinite
            && visibleFrame.width.isFinite && visibleFrame.height.isFinite
            && visibleFrame.width >= 0 && visibleFrame.height >= 0
            && contentOffsetX.isFinite && contentOffsetY.isFinite
            && contentWidth.isFinite && contentHeight.isFinite
            && contentWidth >= 0 && contentHeight >= 0
            && cornerRadius.isFinite && cornerRadius >= 0
            && zPosition.isFinite
    }
}

/// Errors thrown by `FormaHybridSurfaceHost` before or during backend callbacks.
public enum FormaHybridHostError: Error, Equatable, Sendable {
    case hostDetached
    case invalidViewId(UInt64)
    case invalidGeometry
    case viewAlreadyMounted(UInt64)
    case viewNotFound(UInt64)
}

/// Main-actor UIKit view mounting backend wired to `FormaHybridSurfaceHost`.
@MainActor
public protocol FormaHybridViewBackend: AnyObject {
    func insertNativeView(
        viewId: UInt64,
        kind: FormaHybridViewKind,
        geometry: FormaHybridGeometry,
        at index: Int
    ) throws

    func updateNativeView(
        viewId: UInt64,
        geometry: FormaHybridGeometry,
        at index: Int
    ) throws

    func removeNativeView(viewId: UInt64) throws
}

/// Callback-first hybrid native view coordinator managing Z-order and detach honesty.
@MainActor
public final class FormaHybridSurfaceHost {
    private struct MountedEntry: Equatable {
        let viewId: UInt64
        var geometry: FormaHybridGeometry
        let seq: UInt64
    }

    private weak var backend: (any FormaHybridViewBackend)?
    private var mountedOrder: [MountedEntry] = []
    private var nextSeq: UInt64 = 1

    public init() {}

    /// Whether a live UIKit backend is currently attached.
    public var isAttached: Bool {
        backend != nil
    }

    /// Attach a weak reference to the active `FormaHybridViewBackend`.
    public func attach(backend: any FormaHybridViewBackend) {
        self.backend = backend
    }

    /// Detach the backend while retaining `mountedOrder` across transient window reparents.
    public func detach() {
        backend = nil
    }

    /// Mount a native view using Z-order `(zPosition, insertionSeq)` ascending placement.
    public func mount(
        viewId: UInt64,
        kind: FormaHybridViewKind,
        geometry: FormaHybridGeometry
    ) throws {
        guard Self.isValidViewId(viewId) else {
            throw FormaHybridHostError.invalidViewId(viewId)
        }
        guard geometry.isValid else {
            throw FormaHybridHostError.invalidGeometry
        }
        guard !mountedOrder.contains(where: { $0.viewId == viewId }) else {
            throw FormaHybridHostError.viewAlreadyMounted(viewId)
        }
        guard let backend else {
            throw FormaHybridHostError.hostDetached
        }
        let seq = nextSeq
        let index = Self.sortedInsertIndex(in: mountedOrder, zPosition: geometry.zPosition, seq: seq)
        try backend.insertNativeView(viewId: viewId, kind: kind, geometry: geometry, at: index)
        mountedOrder.insert(MountedEntry(viewId: viewId, geometry: geometry, seq: seq), at: index)
        nextSeq += 1
    }

    /// Sync updated geometry and Z-order index for a previously mounted native view.
    public func syncGeometry(viewId: UInt64, geometry: FormaHybridGeometry) throws {
        guard Self.isValidViewId(viewId) else {
            throw FormaHybridHostError.invalidViewId(viewId)
        }
        guard geometry.isValid else {
            throw FormaHybridHostError.invalidGeometry
        }
        guard let existingIndex = mountedOrder.firstIndex(where: { $0.viewId == viewId }) else {
            throw FormaHybridHostError.viewNotFound(viewId)
        }
        guard let backend else {
            throw FormaHybridHostError.hostDetached
        }
        var updated = mountedOrder[existingIndex]
        updated.geometry = geometry
        var remaining = mountedOrder
        remaining.remove(at: existingIndex)
        let targetIndex = Self.sortedInsertIndex(in: remaining, zPosition: geometry.zPosition, seq: updated.seq)
        try backend.updateNativeView(viewId: viewId, geometry: geometry, at: targetIndex)
        remaining.insert(updated, at: targetIndex)
        mountedOrder = remaining
    }

    /// Unmount a native view after its backend removal callback succeeds.
    public func unmount(viewId: UInt64) throws {
        guard Self.isValidViewId(viewId) else {
            throw FormaHybridHostError.invalidViewId(viewId)
        }
        guard let existingIndex = mountedOrder.firstIndex(where: { $0.viewId == viewId }) else {
            throw FormaHybridHostError.viewNotFound(viewId)
        }
        guard let backend else {
            throw FormaHybridHostError.hostDetached
        }
        try backend.removeNativeView(viewId: viewId)
        mountedOrder.remove(at: existingIndex)
    }

    /// Owned snapshot of mounted view IDs in ascending Z-order.
    public func mountedViewIds() -> [UInt64] {
        mountedOrder.map(\.viewId)
    }

    /// Best-effort removal of all mounted views on permanent host teardown.
    public func teardown() {
        if let backend {
            for entry in mountedOrder {
                try? backend.removeNativeView(viewId: entry.viewId)
            }
        }
        mountedOrder.removeAll()
    }

    private static func isValidViewId(_ viewId: UInt64) -> Bool {
        viewId != 0 && (viewId & 0xFFFF_FFFF) != 0
    }

    private static func sortedInsertIndex(
        in entries: [MountedEntry],
        zPosition: Double,
        seq: UInt64
    ) -> Int {
        for (idx, entry) in entries.enumerated() {
            if entry.geometry.zPosition > zPosition
                || (entry.geometry.zPosition == zPosition && entry.seq > seq) {
                return idx
            }
        }
        return entries.count
    }
}

/// Rich clipboard payload aligned with `forma-kernel` SSOT bounds (4 MiB text/HTML, 512 URLs).
public struct FormaClipboardPayload: Equatable, Sendable {
    public static let maxBytes = 4 * 1024 * 1024
    public static let maxFileUrls = 512
    public static let maxUriBytes = 4096

    public var plainText: String?
    public var html: String?
    public var fileUrls: [URL]

    public init(plainText: String? = nil, html: String? = nil, fileUrls: [URL] = []) {
        self.plainText = plainText
        self.html = html
        self.fileUrls = fileUrls
    }

    public var isEmpty: Bool {
        plainText == nil && html == nil && fileUrls.isEmpty
    }

    /// Validates byte/count limits, rejects interior NUL bytes in text/HTML, and rejects control
    /// characters in file URLs.
    public func validated() -> Result<FormaClipboardPayload, FormaHostError> {
        if let plainText {
            if plainText.utf8.count > Self.maxBytes {
                return .failure(.invalidClipboardPayload("plainText exceeds 4 MiB SSOT limit"))
            }
            if plainText.unicodeScalars.contains(where: { $0.value == 0 }) {
                return .failure(.invalidClipboardPayload("plainText contains NUL byte"))
            }
        }
        if let html {
            if html.utf8.count > Self.maxBytes {
                return .failure(.invalidClipboardPayload("html exceeds 4 MiB SSOT limit"))
            }
            if html.unicodeScalars.contains(where: { $0.value == 0 }) {
                return .failure(.invalidClipboardPayload("html contains NUL byte"))
            }
        }
        if fileUrls.count > Self.maxFileUrls {
            return .failure(.invalidClipboardPayload("fileUrls exceeds 512 SSOT limit"))
        }
        for url in fileUrls {
            let s = url.absoluteString
            if s.isEmpty || s.utf8.count > Self.maxUriBytes {
                return .failure(.invalidClipboardPayload("invalid fileUrl length"))
            }
            if s.unicodeScalars.contains(where: { $0.value <= 0x1F || (0x7F...0x9F).contains($0.value) }) {
                return .failure(.invalidClipboardPayload("fileUrl contains control character"))
            }
        }
        return .success(self)
    }
}

/// Main-actor backend abstraction over `UIPasteboard.general`.
@MainActor
public protocol FormaPasteboardBackend: AnyObject {
    func readPayload() -> FormaClipboardPayload
    func writePayload(_ payload: FormaClipboardPayload)
}

/// Validating clipboard coordinator bridging `FormaImeState` copy/cut/paste to a backend.
@MainActor
public final class FormaPasteboardBridge {
    private let backend: any FormaPasteboardBackend

    public init(backend: any FormaPasteboardBackend) {
        self.backend = backend
    }

    public func read() -> FormaClipboardPayload {
        backend.readPayload()
    }

    public func write(_ payload: FormaClipboardPayload) throws {
        switch payload.validated() {
        case .success(let valid):
            backend.writePayload(valid)
        case .failure(let error):
            throw error
        }
    }

    @discardableResult
    public func copy(from ime: FormaImeState) -> Bool {
        guard let selected = ime.selectedText, !selected.isEmpty else { return false }
        let payload = FormaClipboardPayload(plainText: selected)
        guard case .success(let valid) = payload.validated() else { return false }
        backend.writePayload(valid)
        return true
    }

    @discardableResult
    public func cut(from ime: inout FormaImeState) -> Bool {
        guard copy(from: ime) else { return false }
        return ime.deleteBackward()
    }

    @discardableResult
    public func paste(into ime: inout FormaImeState) -> Bool {
        let payload = backend.readPayload()
        guard case .success(let valid) = payload.validated(),
              let text = valid.plainText, !text.isEmpty else {
            return false
        }
        ime.commitText(text)
        return true
    }
}
