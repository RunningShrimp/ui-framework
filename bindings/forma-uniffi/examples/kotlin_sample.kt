package dev.formaui.sample

import dev.formaui.uniffi.FfiAlign
import dev.formaui.uniffi.FfiColor
import dev.formaui.uniffi.FfiDisplay
import dev.formaui.uniffi.FfiEdgeInsets
import dev.formaui.uniffi.FfiFlexDirection
import dev.formaui.uniffi.FfiFlexWrap
import dev.formaui.uniffi.FfiJustify
import dev.formaui.uniffi.FfiKey
import dev.formaui.uniffi.FfiLayoutStyle
import dev.formaui.uniffi.FfiModifiers
import dev.formaui.uniffi.FfiOverflow
import dev.formaui.uniffi.FfiPlatform
import dev.formaui.uniffi.FfiPointerPhase
import dev.formaui.uniffi.FfiSize
import dev.formaui.uniffi.ForeignTextMeasurer
import dev.formaui.uniffi.FormaFfiError
import dev.formaui.uniffi.FormaLayoutEngine
import dev.formaui.uniffi.FormaSession
import dev.formaui.uniffi.contrastRatio
import dev.formaui.uniffi.formaUniffiVersion
import dev.formaui.uniffi.safeAreaInsets
import java.nio.ByteBuffer
import java.nio.ByteOrder

class SampleTextMeasurer : ForeignTextMeasurer {
    override fun measureText(text: String, fontSize: Float, maxWidth: Float?): FfiSize {
        val naturalW = text.length * fontSize * 0.5f
        val lineH = fontSize * 1.4f
        return if (maxWidth != null && naturalW > maxWidth && maxWidth > 0f) {
            FfiSize(width = maxWidth, height = kotlin.math.ceil(naturalW / maxWidth) * lineH)
        } else {
            FfiSize(width = naturalW, height = lineH)
        }
    }
}

private fun encodeSampleFuic(accent: FfiColor, fg: FfiColor): ByteArray {
    val label = "Continue".encodeToByteArray()
    val buf = ByteBuffer.allocate(10 + 256).order(ByteOrder.LITTLE_ENDIAN)
    buf.put("FUIC".encodeToByteArray())
    buf.put(2).put(0).putInt(4)

    // 1. CreateNode(id=1, Button, key=None)
    buf.put(0x01).putInt(1).put(2).put(0)
    // 2. SetModifiers(id=1, Replace, 6 ops)
    buf.put(0x02).putInt(1).put(0).putInt(6)
    buf.put(0x01).put(0).putFloat(412f)
    buf.put(0x02).put(0).putFloat(64f)
    buf.put(0x10).put(0).put(accent.r.toByte()).put(accent.g.toByte()).put(accent.b.toByte()).put(accent.a.toByte())
    buf.put(0x11).put(0).put(fg.r.toByte()).put(fg.g.toByte()).put(fg.b.toByte()).put(fg.a.toByte())
    buf.put(0x50).put(1)
    buf.put(0x51).putInt(label.size).put(label)
    // 3. SetText(id=1, "Continue", Body=3, multiline=false)
    buf.put(0x03).putInt(1).putInt(label.size).put(label).putShort(3).put(0)
    // 4. Commit(root=1)
    buf.put(0x0A).putInt(1)

    return buf.array().copyOf(buf.position())
}

fun main() {
    val version = formaUniffiVersion()
    val insets = safeAreaInsets(FfiPlatform.ANDROID)
    val ratio = contrastRatio(FfiColor(0u, 0u, 0u, 255u), FfiColor(255u, 255u, 255u, 255u))

    val baseStyle = FfiLayoutStyle(
        display = FfiDisplay.FLEX,
        flexDirection = FfiFlexDirection.COLUMN,
        flexWrap = FfiFlexWrap.NO_WRAP,
        justifyContent = FfiJustify.START,
        alignItems = FfiAlign.STRETCH,
        overflow = FfiOverflow.VISIBLE,
        width = 412f,
        height = 915f,
        minWidth = null,
        minHeight = null,
        maxWidth = null,
        maxHeight = null,
        padding = FfiEdgeInsets(insets.top, 16f, insets.bottom, 16f),
        margin = FfiEdgeInsets(0f, 0f, 0f, 0f),
        gap = 12f,
        flexGrow = 0f,
        flexShrink = 1f,
    )

    val engine = FormaLayoutEngine()
    engine.setTextMeasurer(SampleTextMeasurer())
    val root = engine.createNode(baseStyle)
    val layouts = engine.computeAllLayouts(root, 412f, 915f)

    val session = FormaSession(412u, 915u, FfiPlatform.ANDROID)
    try {
        val tokens = session.resolveTokens()
        val batchRoot = session.applyFuic(encodeSampleFuic(tokens.accent, tokens.onAccent))
        val report = session.tick()
        val png = session.renderPng()
        val ax = session.exportAxTreeJson()
        session.dispatchPointer(FfiPointerPhase.DOWN, 40f, 40f)
        session.dispatchPointer(FfiPointerPhase.UP, 40f, 40f)
        session.dispatchKey(FfiKey.TAB, true, FfiModifiers(shift = false, ctrl = false, alt = false, meta = false))
        val events = session.drainEvents()
        val themeId = session.loadDtcgThemeJson("{}")
        println("version=$version ratio=$ratio layouts=${layouts.size} root=$batchRoot frame=${report.frameIndex} png=${png.size} ax=${ax.length} events=${events.size} theme=$themeId")
    } catch (err: FormaFfiError) {
        println("FormaFfiError: $err")
    }
}
