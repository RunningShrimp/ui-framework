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

private func appendU16(_ out: inout [UInt8], _ value: UInt16) {
    let le = value.littleEndian
    withUnsafeBytes(of: le) { out.append(contentsOf: $0) }
}

private func appendU32(_ out: inout [UInt8], _ value: UInt32) {
    let le = value.littleEndian
    withUnsafeBytes(of: le) { out.append(contentsOf: $0) }
}

private func appendU64(_ out: inout [UInt8], _ value: UInt64) {
    let le = value.littleEndian
    withUnsafeBytes(of: le) { out.append(contentsOf: $0) }
}

private func appendF32(_ out: inout [UInt8], _ value: Float) {
    appendU32(&out, value.bitPattern)
}

private func appendStr(_ out: inout [UInt8], _ text: String) {
    let utf8 = Array(text.utf8)
    appendU32(&out, UInt32(utf8.count))
    out.append(contentsOf: utf8)
}

private func encodeSampleFuic(bg: FfiColor, accent: FfiColor, fg: FfiColor) -> Data {
    var body: [UInt8] = []
    let commandCount: UInt32 = 8

    // 1. CreateNode(id=1, View, key="swift-root")
    body.append(0x01); appendU32(&body, 1); body.append(0); body.append(1); appendStr(&body, "swift-root")
    // 2. SetModifiers(id=1, Replace, 6 ops)
    body.append(0x02); appendU32(&body, 1); body.append(0); appendU32(&body, 6)
    body.append(0x01); body.append(0); appendF32(&body, 400)
    body.append(0x02); body.append(0); appendF32(&body, 300)
    body.append(0x06); appendF32(&body, 16); appendF32(&body, 16); appendF32(&body, 16); appendF32(&body, 16)
    body.append(0x09); body.append(1)
    body.append(contentsOf: [0x10, 0, bg.r, bg.g, bg.b, bg.a])
    body.append(contentsOf: [0x50, 0])

    // 3. CreateNode(id=2, Button, key="swift-btn")
    body.append(0x01); appendU32(&body, 2); body.append(2); body.append(1); appendStr(&body, "swift-btn")
    // 4. SetModifiers(id=2, Replace, 6 ops)
    body.append(0x02); appendU32(&body, 2); body.append(0); appendU32(&body, 6)
    body.append(0x01); body.append(0); appendF32(&body, 180)
    body.append(0x02); body.append(0); appendF32(&body, 48)
    body.append(contentsOf: [0x10, 0, accent.r, accent.g, accent.b, accent.a])
    body.append(contentsOf: [0x11, 0, fg.r, fg.g, fg.b, fg.a])
    body.append(contentsOf: [0x50, 1])
    body.append(0x51); appendStr(&body, "Launch")

    // 5. SetText(id=2, "Launch", Body=3, multiline=false)
    body.append(0x03); appendU32(&body, 2); appendStr(&body, "Launch"); appendU16(&body, 3); body.append(0)
    // 6. BindCommand(id=2, cmd=42, Click=0)
    body.append(0x09); appendU32(&body, 2); appendU64(&body, 42); body.append(0)
    // 7. InsertChild(parent=1, child=2, index=nil)
    body.append(0x04); appendU32(&body, 1); appendU32(&body, 2); body.append(0)
    // 8. Commit(root=1)
    body.append(0x0A); appendU32(&body, 1)

    var out: [UInt8] = Array("FUIC".utf8)
    out.append(contentsOf: [2, 0])
    appendU32(&out, commandCount)
    out.append(contentsOf: body)
    return Data(out)
}

private func decodeCommandEvents(_ data: Data) -> [UInt64] {
    let bytes = Array(data)
    check(bytes.count >= 10 && Array(bytes[0..<4]) == Array("FUEV".utf8), "invalid FUEV header")
    let count = Int(UInt32(bytes[6]) | (UInt32(bytes[7]) << 8) | (UInt32(bytes[8]) << 16) | (UInt32(bytes[9]) << 24))
    var offset = 10
    var cmds: [UInt64] = []
    for _ in 0..<count {
        let tag = bytes[offset]
        offset += 1
        if tag == 0x01 {
            var val: UInt64 = 0
            for shift in 0..<8 {
                val |= UInt64(bytes[offset + shift]) << (UInt64(shift) * 8)
            }
            cmds.append(val)
            offset += 8
        } else {
            break
        }
    }
    return cmds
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
    check(version.contains("+fuic-v2"), "unexpected version: \(version)")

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

    _ = try session.applyFuic(bytes: encodeSampleFuic(bg: tokens.background, accent: tokens.accent, fg: tokens.onAccent))
    let r0 = try session.tick()
    check(r0.frameIndex == 0 && r0.layoutPasses >= 1, "unexpected tick 0")

    try session.dispatchPointer(phase: .down, x: 60, y: 40)
    try session.dispatchPointer(phase: .up, x: 60, y: 40)
    try session.dispatchKey(
        key: .tab,
        pressed: true,
        modifiers: FfiModifiers(shift: false, ctrl: false, alt: false, meta: false)
    )
    _ = try session.tick()
    let commands = decodeCommandEvents(try session.drainEvents())
    check(commands == [42], "unexpected commands: \(commands)")

    let png = try session.renderPng()
    let magic: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
    check(png.count > 8 && Array(png.prefix(8)) == magic, "invalid PNG magic bytes")

    let axJson = try session.exportAxTreeJson()
    check(axJson.contains("\"Launch\""), "AX JSON missing Launch")

    print("swift_e2e OK: version=\(version), contrast=\(ratio), measurer_calls=\(measurer.calls), png_bytes=\(png.count), commands=\(commands)")
} catch {
    fputs("FAIL: thrown error: \(error)\n", stderr)
    exit(1)
}
