package dev.formaui.sample

import dev.formaui.uniffi.FfiAlign
import dev.formaui.uniffi.FfiColor
import dev.formaui.uniffi.FfiDisplay
import dev.formaui.uniffi.FfiEdgeInsets
import dev.formaui.uniffi.FfiFlexDirection
import dev.formaui.uniffi.FfiFlexWrap
import dev.formaui.uniffi.FfiJustify
import dev.formaui.uniffi.FfiLayoutStyle
import dev.formaui.uniffi.FfiOverflow
import dev.formaui.uniffi.FfiPlatform
import dev.formaui.uniffi.FfiPointerPhase
import dev.formaui.uniffi.FfiSize
import dev.formaui.uniffi.FfiViewNode
import dev.formaui.uniffi.FfiViewNodeKind
import dev.formaui.uniffi.ForeignTextMeasurer
import dev.formaui.uniffi.FormaFfiError
import dev.formaui.uniffi.FormaLayoutEngine
import dev.formaui.uniffi.FormaSession
import dev.formaui.uniffi.contrastRatio
import dev.formaui.uniffi.formaUniffiVersion
import dev.formaui.uniffi.safeAreaInsets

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
        session.mountViewTree(
            FfiViewNode(
                kind = FfiViewNodeKind.BUTTON,
                key = "kt-btn",
                text = "Continue",
                role = "button",
                accessibleName = "Continue",
                actionName = "continue",
                style = baseStyle,
                background = null,
                foreground = null,
                disabled = false,
                checked = false,
                selected = false,
                children = emptyList(),
            )
        )
        val report = session.tick()
        val png = session.renderPng()
        val ax = session.exportAxTreeJson()
        session.dispatchPointer(FfiPointerPhase.DOWN, 40f, 40f)
        session.dispatchPointer(FfiPointerPhase.UP, 40f, 40f)
        val batchRoot = session.applyCommandBatch(byteArrayOf())
        val themeId = session.loadDtcgThemeJson("{}")
        println("version=$version ratio=$ratio layouts=${layouts.size} frame=${report.frameIndex} png=${png.size} ax=${ax.length} batch=$batchRoot theme=$themeId")
    } catch (err: FormaFfiError) {
        println("FormaFfiError: $err")
    }
}
