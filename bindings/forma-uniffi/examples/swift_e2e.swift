import Foundation
import FormaUniFFI

final class SwiftTextMeasurer: ForeignTextMeasurer, @unchecked Sendable {
    var calls = 0

    func measureText(text: String, fontSize: Float, maxWidth: Float?) -> FfiSize {
        calls += 1
        let naturalW = Float(text.count) * fontSize * 0.5
        let lineH = fontSize * 1.4
        if let mw = maxWidth, naturalW > mw, mw > 0 {
            let lines = ceil(naturalW / mw)
            return FfiSize(width: mw, height: lines * lineH)
        }
        return FfiSize(width: naturalW, height: lineH)
    }
}

func defaultStyle(
    width: Float? = nil,
    height: Float? = nil,
    padding: FfiEdgeInsets = FfiEdgeInsets(top: 0, right: 0, bottom: 0, left: 0),
    gap: Float = 0
) -> FfiLayoutStyle {
    FfiLayoutStyle(
        display: .flex,
        flexDirection: .column,
        flexWrap: .noWrap,
        justifyContent: .start,
        alignItems: .stretch,
        overflow: .visible,
        width: width,
        height: height,
        minWidth: nil,
        minHeight: nil,
        maxWidth: nil,
        maxHeight: nil,
        padding: padding,
        margin: FfiEdgeInsets(top: 0, right: 0, bottom: 0, left: 0),
        gap: gap,
        flexGrow: 0,
        flexShrink: 1
    )
}

func check(_ cond: Bool, _ message: String) {
    if !cond {
        fputs("FAIL: \(message)\n", stderr)
        exit(1)
    }
}

do {
    let version = formaUniffiVersion()
    check(version.contains("+fuic-v1"), "unexpected version: \(version)")

    let ratio = contrastRatio(
        fg: FfiColor(r: 0, g: 0, b: 0, a: 255),
        bg: FfiColor(r: 255, g: 255, b: 255, a: 255)
    )
    check(ratio >= 20.9, "unexpected contrast ratio: \(ratio)")

    let iosInsets = safeAreaInsets(platform: .ios)
    check(iosInsets.top == 54 && iosInsets.bottom == 34, "unexpected iOS insets")

    let engine = FormaLayoutEngine()
    let measurer = SwiftTextMeasurer()
    try engine.setTextMeasurer(measurer: measurer)

    let root = try engine.createNode(
        style: defaultStyle(
            width: 320,
            height: 200,
            padding: FfiEdgeInsets(top: 12, right: 12, bottom: 12, left: 12)
        )
    )
    let leaf = try engine.createTextLeaf(
        text: "Hello from Swift 6!",
        fontSize: 16,
        style: defaultStyle()
    )
    try engine.insertChild(parentId: root, childId: leaf, index: nil)

    let layouts = try engine.computeAllLayouts(rootId: root, width: 320, height: 200)
    check(layouts.count == 2, "expected 2 layout nodes")
    check(measurer.calls >= 1, "expected Swift ForeignTextMeasurer callback")
    guard let leafLayout = layouts.first(where: { $0.nodeId == leaf }) else {
        check(false, "missing leaf layout")
        exit(1)
    }
    check(abs(leafLayout.worldRect.x - 12) < 0.01, "unexpected leaf world x")
    check(abs(leafLayout.worldRect.y - 12) < 0.01, "unexpected leaf world y")
    check(leafLayout.rect.height > 20, "unexpected leaf height")

    let session = try FormaSession(width: 400, height: 300, platform: .macOs)
    let dtcg = """
    {
      "id": "dlp-swift-theme",
      "name": "Swift Theme",
      "color": {
        "background": { "$type": "color", "$value": "#0F172A" },
        "surface":    { "$type": "color", "$value": "#1E293B" },
        "elevated":   { "$type": "color", "$value": "#334155" },
        "text":       { "$type": "color", "$value": "#F8FAFC" },
        "text_muted": { "$type": "color", "$value": "#94A3B8" },
        "accent":     { "$type": "color", "$value": "#38BDF8" },
        "on_accent":  { "$type": "color", "$value": "#0F172A" },
        "danger":     { "$type": "color", "$value": "#F43F5E" },
        "border":     { "$type": "color", "$value": "#475569" },
        "focus_ring": { "$type": "color", "$value": "#38BDF8" }
      }
    }
    """
    let loadedId = try session.loadDtcgThemeJson(json: dtcg)
    check(loadedId == "dlp-swift-theme", "unexpected DTCG id: \(loadedId)")
    let tokens = try session.resolveTokens()
    check(tokens.accent.r == 0x38 && tokens.accent.g == 0xBD && tokens.accent.b == 0xF8, "bad accent")

    let tree = FfiViewNode(
        kind: .view,
        key: "swift-root",
        text: nil,
        role: "generic",
        accessibleName: "",
        actionName: nil,
        style: defaultStyle(
            width: 400,
            height: 300,
            padding: FfiEdgeInsets(top: 16, right: 16, bottom: 16, left: 16),
            gap: 10
        ),
        background: tokens.background,
        foreground: nil,
        disabled: false,
        checked: false,
        selected: false,
        children: [
            FfiViewNode(
                kind: .button,
                key: "swift-btn",
                text: "Launch",
                role: "button",
                accessibleName: "Launch",
                actionName: "launch",
                style: defaultStyle(),
                background: tokens.accent,
                foreground: tokens.onAccent,
                disabled: false,
                checked: false,
                selected: false,
                children: []
            )
        ]
    )
    _ = try session.mountViewTree(root: tree)
    let r0 = try session.tick()
    check(r0.frameIndex == 0 && r0.layoutPasses >= 1, "unexpected tick 0")

    guard let center = try session.actionCenter(actionName: "launch") else {
        check(false, "missing launch action center")
        exit(1)
    }
    try session.dispatchPointer(phase: .down, x: center.x, y: center.y)
    try session.dispatchPointer(phase: .up, x: center.x, y: center.y)
    let r1 = try session.tick()
    check(r1.firedActions == ["launch"], "unexpected firedActions: \(r1.firedActions)")

    let png = try session.renderPng()
    let magic: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
    check(png.count > 8 && Array(png.prefix(8)) == magic, "invalid PNG magic bytes")

    let axJson = try session.exportAxTreeJson()
    check(axJson.contains("\"Launch\""), "AX JSON missing Launch")

    print("swift_e2e OK: version=\(version), contrast=\(ratio), measurer_calls=\(measurer.calls), png_bytes=\(png.count), fired=\(r1.firedActions)")
} catch {
    fputs("FAIL: thrown error: \(error)\n", stderr)
    exit(1)
}
