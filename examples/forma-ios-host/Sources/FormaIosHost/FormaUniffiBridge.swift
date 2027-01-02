import FormaUniFFI
import Foundation

/// Host-side bridge wrapping live `FormaSession` and `FormaIosSurfaceBridge` UniFFI objects.
///
/// All conversions stay owned, total, and free of force-unwraps or raw pointers. Live text
/// geometry snapshots populate caret and selection rectangles from Rust; when `glyphRects` is
/// empty, `characterUtf16Range(nodeId:text:x:y:)` queries Rust's live `closestTextByteOffset`
/// guarded by the node's world rect.
public final class FormaUniffiBridge: Sendable {
    public let session: FormaSession
    public let iosSurface: FormaIosSurfaceBridge

    public init(width: UInt32, height: UInt32, platform: FfiPlatform = .ios) throws {
        self.session = try FormaSession(width: width, height: height, platform: platform)
        self.iosSurface = try FormaIosSurfaceBridge()
    }

    /// Applies a `FUIC` binary batch and returns the packed root node ID.
    @discardableResult
    public func applyFuic(_ data: Data) throws -> UInt64 {
        try session.applyFuic(bytes: data)
    }

    /// Advances the deterministic P0-P7 frame loop.
    @discardableResult
    public func tick() throws -> FfiFrameReport {
        try session.tick()
    }

    /// Forwards unswapped physical safe-area insets (dp) into the live Rust session
    /// and best-effort into `iosSurface` (`FormaMetalView` merges `keyboardInsetBottom`
    /// from UIKit keyboard frame notifications into the physical bottom inset).
    public func setSafeArea(top: Double, right: Double, bottom: Double, left: Double) throws {
        let insets = FfiEdgeInsets(
            top: Float(top),
            right: Float(right),
            bottom: Float(bottom),
            left: Float(left)
        )
        try session.setSafeArea(insets: insets)
        try? iosSurface.setSafeArea(insets: insets)
    }

    /// Forwards foldable posture and optional physical hinge rectangle into the live Rust session.
    public func setFoldPosture(_ posture: FfiFoldPosture) throws {
        try session.setFoldPosture(posture: posture)
    }

    /// Forwards dark mode, high contrast, and reduced-motion flags into the live Rust session.
    public func setAppearance(environment: FormaEnvironmentState) throws {
        try session.setAppearance(
            colorScheme: environment.isDark ? .dark : .light,
            contrastMode: environment.highContrast ? .high : .standard,
            reducedMotion: environment.reduceMotion
        )
    }

    /// Queries the nearest UTF-16 offset in `text` for a world-space point `(x, y)`.
    public func closestUtf16Offset(
        nodeId: UInt64,
        text: String,
        x: Float,
        y: Float
    ) throws -> Int? {
        guard x.isFinite, y.isFinite else { return nil }
        guard let rawByte = try session.closestTextByteOffset(nodeId: nodeId, x: x, y: y),
              let byteOffset = Int(exactly: rawByte) else {
            return nil
        }
        return FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: byteOffset, in: text)
    }

    /// Queries the live character UTF-16 range at `(x, y)` guarded by the node's world bounds.
    public func characterUtf16Range(
        nodeId: UInt64,
        text: String,
        x: Float,
        y: Float
    ) throws -> NSRange? {
        guard x.isFinite, y.isFinite, !text.isEmpty else { return nil }
        guard let rect = try session.nodeWorldRect(nodeId: nodeId), rect.width > 0, rect.height > 0 else {
            return nil
        }
        guard x >= rect.x && x <= rect.x + rect.width && y >= rect.y && y <= rect.y + rect.height else {
            return nil
        }
        guard let offset = try closestUtf16Offset(nodeId: nodeId, text: text, x: x, y: y) else {
            return nil
        }
        return FormaTextGeometrySnapshot.characterUtf16Range(atUtf16Offset: offset, in: text)
    }

    /// Pulls the latest AX tree and focused text geometry snapshot into `registry`.
    /// On real iOS targets, forwards incremental wire v4 bytes through `iosSurface`;
    /// on non-iOS host tests (where `iosSurface.platformSupported() == false`), decodes
    /// the enriched `session.exportAxTreeJson()` document without faking `Ok`.
    public func syncInto(registry: FormaSceneRegistry, sceneId: String) throws {
        let nodes: [FormaAxNode]
        if (try? iosSurface.platformSupported()) == true {
            if let delta = try session.takeEncodedAxUpdate() {
                try iosSurface.applyAccesskit(bytes: delta)
            }
            let focus = try iosSurface.accessibilityFocus()
            let els = try iosSurface.accessibilityElements()
            nodes = els.map { el in
                let rect = el.rect.map { r in
                    FormaRect(x: Double(r.x), y: Double(r.y), width: Double(r.width), height: Double(r.height))
                } ?? .zero
                return FormaAxNode(
                    id: el.id,
                    role: Self.mapRole(el.traitName),
                    label: el.label,
                    value: nil,
                    frame: rect,
                    enabled: el.enabled,
                    focused: el.focused || focus == el.id,
                    selected: el.checked,
                    parentId: nil,
                    liveRegion: el.liveRegion,
                    relations: el.relations.map { FormaAxRelation(kind: $0.kind, target: $0.target) },
                    agentActions: el.agentActions.map {
                        FormaAxAgentAction(name: $0.name, description: $0.description, risk: $0.risk)
                    }
                )
            }
        } else {
            let axJson = try session.exportAxTreeJson()
            nodes = try Self.decodeAxTreeJson(axJson)
        }
        try registry.updateAxTree(sceneId: sceneId, nodes: nodes)

        let rawGeom = try session.focusedTextGeometry()
        let mappedGeom = rawGeom.map(Self.mapTextGeometry)
        try registry.updateTextGeometry(sceneId: sceneId, snapshot: mappedGeom)
    }

    /// Drains validated reverse semantic actions from `iosSurface` into the live `FormaSession`.
    @discardableResult
    public func drainSemanticActions() throws -> Int {
        guard (try? iosSurface.platformSupported()) == true else { return 0 }
        let actions = try iosSurface.takeSemanticActions()
        for item in actions {
            _ = try session.dispatchAxAction(nodeId: item.nodeId, action: item.action)
        }
        return actions.count
    }

    /// Maps a VoiceOver custom action name to a Rust `FfiAxAction` and dispatches it via
    /// `iosSurface` (on iOS) or `session` (on host). Returns `false` for unmapped action names
    /// or when Rust rejects the action.
    @discardableResult
    public func dispatchCustomAction(nodeId: UInt64, actionName: String) throws -> Bool {
        let semanticAction: FfiAxAction
        switch actionName.lowercased() {
        case "focus":
            semanticAction = .focus
        case "press", "activate":
            semanticAction = .press
        default:
            return false
        }
        if (try? iosSurface.platformSupported()) == true {
            return (try? iosSurface.pushSemanticAction(
                nodeId: nodeId,
                action: semanticAction
            )) != nil
        }
        return try session.dispatchAxAction(nodeId: nodeId, action: semanticAction)
    }

    /// Converts an `FfiTextGeometrySnapshot` into the host-neutral snapshot type.
    public static func mapTextGeometry(_ snap: FfiTextGeometrySnapshot) -> FormaTextGeometrySnapshot {
        let caretUtf16 = snap.caretByteOffset.flatMap { raw in
            Int(exactly: raw).map {
                FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: $0, in: snap.text)
            }
        }
        let caretRect = snap.caretRect.map { r in
            FormaRect(x: Double(r.x), y: Double(r.y), width: Double(r.width), height: Double(r.height))
        }
        let selectionUtf16Range: NSRange?
        if let rawStart = snap.selectionStartByte,
           let rawEnd = snap.selectionEndByte,
           let startByte = Int(exactly: rawStart),
           let endByte = Int(exactly: rawEnd) {
            let startUtf16 = FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: startByte, in: snap.text)
            let endUtf16 = FormaTextGeometrySnapshot.utf16Offset(fromUtf8Byte: endByte, in: snap.text)
            let low = min(startUtf16, endUtf16)
            let high = max(startUtf16, endUtf16)
            selectionUtf16Range = NSRange(location: low, length: high - low)
        } else {
            selectionUtf16Range = nil
        }

        let range = selectionUtf16Range ?? NSRange(location: 0, length: 0)
        let total = snap.selectionRects.count
        let selectionEntries: [FormaTextRectEntry] = snap.selectionRects.enumerated().map { idx, r in
            FormaTextRectEntry(
                rect: FormaRect(x: Double(r.x), y: Double(r.y), width: Double(r.width), height: Double(r.height)),
                utf16Start: range.location,
                utf16End: range.location + range.length,
                containsStart: idx == 0,
                containsEnd: idx == total - 1,
                isRightToLeft: false
            )
        }

        return FormaTextGeometrySnapshot(
            nodeId: snap.nodeId,
            text: snap.text,
            caretUtf16Offset: caretUtf16,
            caretRect: caretRect,
            selectionUtf16Range: selectionUtf16Range,
            selectionRects: selectionEntries,
            glyphRects: []
        )
    }

    /// Decodes the JSON document emitted by `FormaSession.export_ax_tree_json()`.
    public static func decodeAxTreeJson(_ json: String) throws -> [FormaAxNode] {
        let data = Data(json.utf8)
        let doc = try JSONDecoder().decode(WireAxDocument.self, from: data)
        return doc.nodes.map { node in
            let states = node.states
            let rect = node.rect.map { r in
                FormaRect(x: r.x, y: r.y, width: r.width, height: r.height)
            } ?? .zero
            return FormaAxNode(
                id: node.id,
                role: mapRole(node.role),
                label: node.name,
                value: nil,
                frame: rect,
                enabled: !(states?.disabled ?? false),
                focused: (states?.focused ?? false) || (doc.focus == node.id),
                selected: states?.selected ?? false,
                parentId: nil,
                liveRegion: node.liveRegion ?? 0,
                relations: (node.relations ?? []).map { FormaAxRelation(kind: $0.kind, target: $0.target) },
                agentActions: (node.agentActions ?? []).map {
                    FormaAxAgentAction(name: $0.name, description: $0.description, risk: $0.risk)
                }
            )
        }
    }

    static func mapRole(_ role: String) -> FormaAxRole {
        switch role {
        case "button", "radio", "tab", "menuItem", "menu_item":
            return .button
        case "text_input", "textField", "comboBox", "combo_box":
            return .textField
        case "heading", "header":
            return .header
        case "text", "staticText", "updatesFrequently", "progress_bar", "tooltip", "status":
            return .staticText
        case "switch":
            return .switchControl
        case "generic", "container", "list", "listItem", "list_item",
             "tabBar", "tab_list", "tabPanel", "tab_panel",
             "modal", "dialog", "navigation", "alert", "menu", "tree", "grid":
            return .container
        case "link":
            return .link
        case "image":
            return .image
        case "checkbox":
            return .checkbox
        case "slider":
            return .slider
        case "adjustable":
            return .adjustable
        default:
            return .other
        }
    }
}

private struct WireAxDocument: Decodable {
    let focus: UInt64?
    let nodes: [WireAxNode]
}

private struct WireAxNode: Decodable {
    let id: UInt64
    let role: String
    let name: String
    let states: WireAxStates?
    let rect: WireAxRect?
    let liveRegion: UInt8?
    let relations: [WireAxRelation]?
    let agentActions: [WireAxAgentAction]?

    enum CodingKeys: String, CodingKey {
        case id, role, name, states, rect, relations
        case liveRegion = "live_region"
        case agentActions = "agent_actions"
    }
}

private struct WireAxRelation: Decodable {
    let kind: UInt8
    let target: UInt64
}

private struct WireAxAgentAction: Decodable {
    let name: String
    let description: String
    let risk: UInt8
}

private struct WireAxStates: Decodable {
    let disabled: Bool?
    let focused: Bool?
    let selected: Bool?
}

private struct WireAxRect: Decodable {
    let x: Double
    let y: Double
    let width: Double
    let height: Double
}
