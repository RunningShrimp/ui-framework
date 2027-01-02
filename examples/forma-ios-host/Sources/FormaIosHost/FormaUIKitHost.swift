#if canImport(UIKit)
import QuartzCore
import UIKit
import UniformTypeIdentifiers
#if canImport(WebKit)
import WebKit
#endif

/// `UIPasteboard.general` implementation keeping plain text, HTML, and file URLs co-resident.
@MainActor
final class FormaUIKitPasteboardBackend: FormaPasteboardBackend {
    func readPayload() -> FormaClipboardPayload {
        let pb = UIPasteboard.general
        let plain = pb.string
        let html: String?
        if let data = pb.data(forPasteboardType: UTType.html.identifier) {
            html = String(data: data, encoding: .utf8)
        } else {
            html = pb.value(forPasteboardType: UTType.html.identifier) as? String
        }
        let urls = Array((pb.urls ?? []).prefix(FormaClipboardPayload.maxFileUrls))
        return FormaClipboardPayload(plainText: plain, html: html, fileUrls: urls)
    }

    func writePayload(_ payload: FormaClipboardPayload) {
        let pb = UIPasteboard.general
        if payload.isEmpty {
            pb.items = []
            return
        }
        var item: [String: Any] = [:]
        if let plain = payload.plainText {
            item[UTType.utf8PlainText.identifier] = plain
        }
        if let html = payload.html {
            item[UTType.html.identifier] = Data(html.utf8)
        }
        if let firstUrl = payload.fileUrls.first {
            item[UTType.fileURL.identifier] = firstUrl
        }
        var items: [[String: Any]] = item.isEmpty ? [] : [item]
        if payload.fileUrls.count > 1 {
            for url in payload.fileUrls.dropFirst() {
                items.append([UTType.fileURL.identifier: url])
            }
        }
        pb.items = items
    }
}

/// UIKit `UIView` / `WKWebView` implementation of `FormaHybridViewBackend` using two-view
/// nested clipping so rounded content stays clipped cleanly inside scrolled clip frames.
@MainActor
final class FormaUIKitHybridBackend: FormaHybridViewBackend {
    private weak var containerView: UIView?
    private var views: [UInt64: (container: UIView, content: UIView)] = [:]

    init(containerView: UIView) {
        self.containerView = containerView
    }

    func insertNativeView(
        viewId: UInt64,
        kind: FormaHybridViewKind,
        geometry: FormaHybridGeometry,
        at index: Int
    ) throws {
        guard let host = containerView else {
            throw FormaHybridHostError.hostDetached
        }
        if let stale = views.removeValue(forKey: viewId) {
            stale.container.removeFromSuperview()
        }
        let outer = UIView(frame: Self.cgRect(geometry.visibleFrame))
        outer.clipsToBounds = true
        outer.layer.zPosition = CGFloat(geometry.zPosition)
        outer.isHidden = geometry.hidden

        let contentFrame = CGRect(
            x: geometry.contentOffsetX,
            y: geometry.contentOffsetY,
            width: geometry.contentWidth,
            height: geometry.contentHeight
        )
        let content: UIView
        switch kind {
        case .uiView:
            content = UIView(frame: contentFrame)
        case .wkWebView:
            #if canImport(WebKit)
            content = WKWebView(frame: contentFrame)
            #else
            content = UIView(frame: contentFrame)
            #endif
        }
        content.layer.cornerRadius = CGFloat(geometry.cornerRadius)
        content.clipsToBounds = true
        outer.addSubview(content)

        let clampedIndex = min(max(index, 0), host.subviews.count)
        host.insertSubview(outer, at: clampedIndex)
        views[viewId] = (container: outer, content: content)
    }

    func updateNativeView(
        viewId: UInt64,
        geometry: FormaHybridGeometry,
        at index: Int
    ) throws {
        guard let host = containerView else {
            throw FormaHybridHostError.hostDetached
        }
        guard let pair = views[viewId] else {
            throw FormaHybridHostError.viewNotFound(viewId)
        }
        pair.container.frame = Self.cgRect(geometry.visibleFrame)
        pair.container.layer.zPosition = CGFloat(geometry.zPosition)
        pair.container.isHidden = geometry.hidden
        pair.content.frame = CGRect(
            x: geometry.contentOffsetX,
            y: geometry.contentOffsetY,
            width: geometry.contentWidth,
            height: geometry.contentHeight
        )
        pair.content.layer.cornerRadius = CGFloat(geometry.cornerRadius)
        pair.content.clipsToBounds = true

        let maxReorderIndex = max(0, host.subviews.count - 1)
        let clampedIndex = min(max(index, 0), maxReorderIndex)
        host.insertSubview(pair.container, at: clampedIndex)
    }

    func removeNativeView(viewId: UInt64) throws {
        guard containerView != nil else {
            throw FormaHybridHostError.hostDetached
        }
        guard let pair = views.removeValue(forKey: viewId) else {
            throw FormaHybridHostError.viewNotFound(viewId)
        }
        pair.container.removeFromSuperview()
    }

    /// Removes every tracked subview even if `FormaHybridSurfaceHost` was already detached.
    func removeAll() {
        let pairs = Array(views.values)
        views.removeAll()
        for pair in pairs {
            pair.container.removeFromSuperview()
        }
    }

    private static func cgRect(_ rect: FormaRect) -> CGRect {
        CGRect(x: rect.x, y: rect.y, width: rect.width, height: rect.height)
    }
}

/// Weak proxy preventing a `CADisplayLink` retain cycle with `FormaMetalView`.
@MainActor
private final class FormaDisplayLinkProxy: NSObject {
    weak var owner: FormaMetalView?

    init(owner: FormaMetalView) {
        self.owner = owner
    }

    @objc func handleDisplayLink(_ link: CADisplayLink) {
        owner?.onDisplayLinkTick(link)
    }
}

/// Safe `UITextPosition` wrapper backed by a UTF-16 offset.
public final class FormaTextPosition: UITextPosition {
    public let offset: Int

    public init(offset: Int) {
        self.offset = max(offset, 0)
        super.init()
    }
}

/// Safe `UITextRange` wrapper backed by UTF-16 offsets.
public final class FormaTextRange: UITextRange {
    public let startOffset: Int
    public let endOffset: Int

    public init(startOffset: Int, endOffset: Int) {
        let clampedStart = max(startOffset, 0)
        let clampedEnd = max(endOffset, clampedStart)
        self.startOffset = clampedStart
        self.endOffset = clampedEnd
        super.init()
    }

    public convenience init?(nsRange: NSRange) {
        guard nsRange.location != NSNotFound,
              nsRange.location >= 0,
              nsRange.length >= 0 else {
            return nil
        }
        let (end, overflow) = nsRange.location.addingReportingOverflow(nsRange.length)
        guard !overflow else { return nil }
        self.init(startOffset: nsRange.location, endOffset: end)
    }

    public override var start: UITextPosition {
        FormaTextPosition(offset: startOffset)
    }

    public override var end: UITextPosition {
        FormaTextPosition(offset: endOffset)
    }

    public override var isEmpty: Bool {
        startOffset == endOffset
    }

    public var nsRange: NSRange {
        NSRange(location: startOffset, length: endOffset - startOffset)
    }
}

/// Concrete `UITextSelectionRect` backed by a synced `FormaTextRectEntry`.
public final class FormaTextSelectionRect: UITextSelectionRect {
    private let entryRect: CGRect
    private let entryDirection: NSWritingDirection
    private let entryContainsStart: Bool
    private let entryContainsEnd: Bool

    public init(entry: FormaTextRectEntry) {
        self.entryRect = CGRect(
            x: entry.rect.x,
            y: entry.rect.y,
            width: entry.rect.width,
            height: entry.rect.height
        )
        self.entryDirection = entry.isRightToLeft ? .rightToLeft : .leftToRight
        self.entryContainsStart = entry.containsStart
        self.entryContainsEnd = entry.containsEnd
        super.init()
    }

    public override var rect: CGRect { entryRect }
    public override var writingDirection: NSWritingDirection { entryDirection }
    public override var containsStart: Bool { entryContainsStart }
    public override var containsEnd: Bool { entryContainsEnd }
    public override var isVertical: Bool { false }
}

/// VoiceOver element bound to a `FormaAxNode` identifier and activation closure.
public final class FormaAccessibilityElement: UIAccessibilityElement {
    public let nodeId: UInt64
    private let activateHandler: (() -> Bool)?

    public init(
        accessibilityContainer container: Any,
        nodeId: UInt64,
        activateHandler: (() -> Bool)?
    ) {
        self.nodeId = nodeId
        self.activateHandler = activateHandler
        super.init(accessibilityContainer: container)
    }

    public override func accessibilityActivate() -> Bool {
        activateHandler?() ?? false
    }
}

/// `CAMetalLayer`-backed UIKit view hosting one isolated FormaUI scene.
///
/// Wires dirty-driven `CADisplayLink` pacing, iOS 17 trait changes, safe-area updates,
/// multi-touch forwarding, `UITextInput` IME composition, and VoiceOver elements without
/// force-unwraps or retain cycles.
public final class FormaMetalView: UIView, UITextInput {
    public override class var layerClass: AnyClass {
        CAMetalLayer.self
    }

    /// Typed access to the backing `CAMetalLayer` without force-unwrapping.
    public var metalLayer: CAMetalLayer? {
        layer as? CAMetalLayer
    }

    /// Callback invoked only when the scene pacer approves rendering a dirty frame.
    public var onFrameRequested: ((Double, CAMetalLayer) -> Void)?

    /// Optional override hook called when VoiceOver activates a projected node.
    public var onAccessibilityActivate: ((UInt64) -> Bool)?

    /// Optional override hook called when VoiceOver invokes a custom action `(nodeId, actionName)`.
    public var onAccessibilityCustomAction: ((UInt64, String) -> Bool)?

    /// Optional UniFFI bridge used for live `closestPosition(to:)` hit-testing, safe-area sync, and snapshots.
    public var uniffiBridge: FormaUniffiBridge? {
        didSet {
            syncSafeArea()
            syncEnvironment()
        }
    }

    /// Read-only view of the configured `CADisplayLink` frame-rate range.
    public var displayLinkPreferredFrameRateRange: CAFrameRateRange? {
        displayLink?.preferredFrameRateRange
    }

    public let sceneId: String
    public let registry: FormaSceneRegistry
    /// Hybrid native view coordinator retaining `mountedOrder` across transient window reparents.
    public let hybridHost = FormaHybridSurfaceHost()

    /// Pasteboard bridge wired to `UIPasteboard.general` (injectable for UIKit tests).
    public var pasteboardBridge: FormaPasteboardBridge = FormaPasteboardBridge(
        backend: FormaUIKitPasteboardBackend()
    )

    private lazy var hybridBackend = FormaUIKitHybridBackend(containerView: self)
    private var displayLink: CADisplayLink?
    private var traitChangeRegistration: (any UITraitChangeRegistration)?
    private var reduceMotionObserver: NSObjectProtocol?
    private var keyboardWillChangeFrameObserver: NSObjectProtocol?
    private var keyboardWillHideObserver: NSObjectProtocol?
    private var didEnterBackgroundObserver: NSObjectProtocol?
    private var pointerIds: [ObjectIdentifier: UInt64] = [:]
    private var nextPointerId: UInt64 = 1
    private var lastLiveLabels: [UInt64: String] = [:]

    public var markedTextStyle: [NSAttributedString.Key: Any]?
    public weak var inputDelegate: (any UITextInputDelegate)?

    public init(sceneId: String, registry: FormaSceneRegistry, frame: CGRect = .zero) {
        self.sceneId = sceneId
        self.registry = registry
        super.init(frame: frame)
        isMultipleTouchEnabled = true
        isAccessibilityElement = false
        metalLayer?.pixelFormat = .bgra8Unorm
        registerAppearanceTraits()
    }

    @available(*, unavailable)
    public required init?(coder: NSCoder) {
        fatalError("FormaMetalView does not support Interface Builder decoding")
    }

    public override var canBecomeFirstResponder: Bool {
        true
    }

    public override func didMoveToWindow() {
        super.didMoveToWindow()
        guard let window else {
            hybridHost.detach()
            stopDisplayLink()
            removeReduceMotionObserver()
            removeKeyboardObservers()
            resetKeyboardInset()
            return
        }
        hybridHost.attach(backend: hybridBackend)
        let scale = Double(window.screen.scale)
        contentScaleFactor = window.screen.scale
        metalLayer?.contentsScale = window.screen.scale
        try? registry.setScaleFactor(sceneId: sceneId, scaleFactor: scale)
        syncViewportAndDrawable()
        syncSafeArea()
        syncEnvironment()
        installReduceMotionObserver()
        installKeyboardObservers()
        startDisplayLink()
    }

    public override func willMove(toWindow newWindow: UIWindow?) {
        if newWindow == nil {
            hybridHost.detach()
            stopDisplayLink()
            removeReduceMotionObserver()
            removeKeyboardObservers()
            resetKeyboardInset()
        }
        super.willMove(toWindow: newWindow)
    }

    public override func layoutSubviews() {
        super.layoutSubviews()
        syncViewportAndDrawable()
    }

    public override func safeAreaInsetsDidChange() {
        super.safeAreaInsetsDidChange()
        syncSafeArea()
    }

    /// Explicitly stops display-link callbacks and removes observers on scene teardown.
    public func teardown() {
        hybridHost.teardown()
        // Clear any subviews left behind if `willMove(toWindow: nil)` detached `hybridHost` first.
        hybridBackend.removeAll()
        hybridHost.detach()
        stopDisplayLink()
        removeReduceMotionObserver()
        removeKeyboardObservers()
        resetKeyboardInset()
        if let registration = traitChangeRegistration {
            unregisterForTraitChanges(registration)
            traitChangeRegistration = nil
        }
        pointerIds.removeAll()
    }

    private func registerAppearanceTraits() {
        traitChangeRegistration = registerForTraitChanges(
            [UITraitUserInterfaceStyle.self, UITraitAccessibilityContrast.self]
        ) { [weak self] (_: FormaMetalView, _: UITraitCollection) in
            self?.syncEnvironment()
        }
    }

    private func installReduceMotionObserver() {
        guard reduceMotionObserver == nil else { return }
        reduceMotionObserver = NotificationCenter.default.addObserver(
            forName: UIAccessibility.reduceMotionStatusDidChangeNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.syncEnvironment()
            }
        }
    }

    private func removeReduceMotionObserver() {
        if let observer = reduceMotionObserver {
            NotificationCenter.default.removeObserver(observer)
            reduceMotionObserver = nil
        }
    }

    private func installKeyboardObservers() {
        if keyboardWillChangeFrameObserver == nil {
            keyboardWillChangeFrameObserver = NotificationCenter.default.addObserver(
                forName: UIResponder.keyboardWillChangeFrameNotification,
                object: nil,
                queue: .main
            ) { [weak self] note in
                MainActor.assumeIsolated {
                    self?.handleKeyboardWillChangeFrame(note)
                }
            }
        }
        if keyboardWillHideObserver == nil {
            keyboardWillHideObserver = NotificationCenter.default.addObserver(
                forName: UIResponder.keyboardWillHideNotification,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.resetKeyboardInset()
                }
            }
        }
        if didEnterBackgroundObserver == nil {
            didEnterBackgroundObserver = NotificationCenter.default.addObserver(
                forName: UIApplication.didEnterBackgroundNotification,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.resetKeyboardInset()
                }
            }
        }
    }

    private func removeKeyboardObservers() {
        if let obs = keyboardWillChangeFrameObserver {
            NotificationCenter.default.removeObserver(obs)
            keyboardWillChangeFrameObserver = nil
        }
        if let obs = keyboardWillHideObserver {
            NotificationCenter.default.removeObserver(obs)
            keyboardWillHideObserver = nil
        }
        if let obs = didEnterBackgroundObserver {
            NotificationCenter.default.removeObserver(obs)
            didEnterBackgroundObserver = nil
        }
    }

    private func handleKeyboardWillChangeFrame(_ notification: Notification) {
        guard let window,
              let rawValue = notification.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? NSValue else {
            resetKeyboardInset()
            return
        }
        // Convert both rects into `self` coordinate space so comparison stays exact across rotations/Split View.
        let kbFrameInView = convert(rawValue.cgRectValue, from: window.screen.coordinateSpace)
        let overlap = FormaSceneRegistry.computeKeyboardOverlapBottom(
            viewFrame: bounds,
            keyboardEndFrame: kbFrameInView
        )
        try? registry.setKeyboardInset(sceneId: sceneId, bottom: overlap)
        syncSafeArea()
    }

    private func resetKeyboardInset() {
        try? registry.setKeyboardInset(sceneId: sceneId, bottom: 0.0)
        syncSafeArea()
    }

    private func startDisplayLink() {
        guard displayLink == nil else { return }
        let proxy = FormaDisplayLinkProxy(owner: self)
        let link = CADisplayLink(target: proxy, selector: #selector(FormaDisplayLinkProxy.handleDisplayLink(_:)))
        Self.applyPreferredFrameRateRange(to: link)
        link.add(to: .main, forMode: .common)
        displayLink = link
    }

    /// Applies the ProMotion 60..=120Hz preferred range from `FormaDisplayLinkPacer`.
    public static func applyPreferredFrameRateRange(to link: CADisplayLink) {
        let range = FormaDisplayLinkPacer.preferredFrameRateRange
        link.preferredFrameRateRange = CAFrameRateRange(
            minimum: range.minimum,
            maximum: range.maximum,
            preferred: range.preferred
        )
    }

    private func stopDisplayLink() {
        displayLink?.invalidate()
        displayLink = nil
    }

    fileprivate func onDisplayLinkTick(_ link: CADisplayLink) {
        guard let metalLayer else { return }
        let shouldRender = (try? registry.shouldRenderFrame(sceneId: sceneId, timestamp: link.timestamp)) ?? false
        guard shouldRender else { return }
        onFrameRequested?(link.timestamp, metalLayer)
        try? registry.didRenderFrame(sceneId: sceneId)
    }

    private func syncViewportAndDrawable() {
        let width = Double(bounds.width)
        let height = Double(bounds.height)
        try? registry.resize(sceneId: sceneId, width: width, height: height)
        let scale = max(Double(contentScaleFactor), 1.0)
        metalLayer?.contentsScale = CGFloat(scale)
        metalLayer?.drawableSize = CGSize(width: bounds.width * CGFloat(scale), height: bounds.height * CGFloat(scale))
    }

    private func syncSafeArea() {
        let raw = safeAreaInsets
        let isRtl = effectiveUserInterfaceLayoutDirection == .rightToLeft
        let insets = FormaSafeInsets(
            top: Double(raw.top),
            leading: Double(isRtl ? raw.right : raw.left),
            bottom: Double(raw.bottom),
            trailing: Double(isRtl ? raw.left : raw.right)
        )
        try? registry.setSafeArea(sceneId: sceneId, insets: insets)
        let kbBottom = registry.scene(id: sceneId)?.keyboardInsetBottom ?? 0.0
        // Forward unswapped physical edges to avoid double-swapping under RTL layout,
        // merging docked keyboard overlap into the physical bottom inset.
        try? uniffiBridge?.setSafeArea(
            top: Double(raw.top),
            right: Double(raw.right),
            bottom: max(Double(raw.bottom), kbBottom),
            left: Double(raw.left)
        )
    }

    private func syncEnvironment() {
        let env = FormaEnvironmentState.from(
            traitCollection: traitCollection,
            reduceMotion: UIAccessibility.isReduceMotionEnabled
        )
        try? registry.syncEnvironment(sceneId: sceneId, environment: env) { next in
            try self.uniffiBridge?.setAppearance(environment: next)
        }
    }

    // MARK: - Multi-Touch Forwarding

    public override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: .began, event: event)
    }

    public override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: .moved, event: event)
    }

    public override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: .ended, event: event)
    }

    public override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: .cancelled, event: event)
    }

    private func forwardTouches(_ touches: Set<UITouch>, phase: FormaTouchPhase, event: UIEvent?) {
        for touch in touches {
            let key = ObjectIdentifier(touch)
            let pointerId: UInt64
            if let existing = pointerIds[key] {
                pointerId = existing
            } else {
                pointerId = nextPointerId
                nextPointerId += 1
                pointerIds[key] = pointerId
            }
            let coalesced = (phase == .moved ? event?.coalescedTouches(for: touch) : nil) ?? []
            let samples = coalesced.isEmpty ? [touch] : coalesced
            for (idx, t) in samples.enumerated() {
                let location = t.location(in: self)
                let kind: FormaPointerKind
                switch t.type {
                case .pencil:
                    kind = .pencil
                case .indirectPointer:
                    kind = .indirect
                default:
                    kind = .touch
                }
                let pressure: Double
                if t.maximumPossibleForce.isFinite, t.maximumPossibleForce > 0, t.force.isFinite {
                    pressure = Double(t.force / t.maximumPossibleForce)
                } else {
                    pressure = 0.0
                }
                let alt = kind == .pencil ? Double(t.altitudeAngle) : (.pi / 2.0)
                let az = kind == .pencil ? Double(t.azimuthAngle(in: self)) : 0.0
                let tilt = kind == .pencil
                    ? FormaTouchEvent.tiltDegrees(altitudeAngle: alt, azimuthAngle: az)
                    : (tiltX: 0.0, tiltY: 0.0)
                let sample = FormaTouchEvent(
                    pointerId: pointerId,
                    phase: phase,
                    x: Double(location.x),
                    y: Double(location.y),
                    timestamp: t.timestamp,
                    kind: kind,
                    pressure: pressure,
                    altitudeAngle: alt,
                    azimuthAngle: az,
                    tiltX: tilt.tiltX,
                    tiltY: tilt.tiltY,
                    isCoalesced: idx < samples.count - 1
                )
                try? registry.recordTouch(sceneId: sceneId, event: sample)
            }
            if phase == .ended || phase == .cancelled {
                pointerIds.removeValue(forKey: key)
            }
        }
    }

    // MARK: - VoiceOver Accessibility Tree

    public override var accessibilityElements: [Any]? {
        get { buildAccessibilityElements() }
        set {}
    }

    /// Projects the session's `FormaAxNode` list into `UIAccessibilityElement` instances.
    public func buildAccessibilityElements() -> [FormaAccessibilityElement] {
        guard let session = registry.scene(id: sceneId) else { return [] }
        let projected = FormaAccessibilityProjection.project(nodes: session.axNodes)

        return projected.map { item in
            let element = FormaAccessibilityElement(
                accessibilityContainer: self,
                nodeId: item.id,
                activateHandler: { [weak self] in
                    guard let self else { return false }
                    if let custom = self.onAccessibilityActivate {
                        return custom(item.id)
                    }
                    if let bridge = self.uniffiBridge {
                        if (try? bridge.iosSurface.platformSupported()) == true {
                            return (try? bridge.iosSurface.pushSemanticAction(
                                nodeId: item.id,
                                action: .press
                            )) != nil
                        }
                        return (try? bridge.session.dispatchAxAction(
                            nodeId: item.id,
                            action: .press
                        )) ?? false
                    }
                    return (try? self.registry.activateAxNode(sceneId: self.sceneId, nodeId: item.id)) ?? false
                }
            )
            element.isAccessibilityElement = true
            element.accessibilityIdentifier = item.identifier
            element.accessibilityLabel = item.label
            element.accessibilityValue = item.value
            element.accessibilityFrameInContainerSpace = CGRect(
                x: item.frame.x,
                y: item.frame.y,
                width: item.frame.width,
                height: item.frame.height
            )
            element.accessibilityTraits = Self.uiTraits(from: item.traits)
            // Advertise non-destructive agent actions as VoiceOver custom actions with real dispatch.
            let safeActions = item.agentActions.filter { $0.risk != 2 }
            if !safeActions.isEmpty {
                element.accessibilityCustomActions = safeActions.map { act in
                    UIAccessibilityCustomAction(name: act.name) { [weak self] _ in
                        guard let self else { return false }
                        return self.dispatchAccessibilityCustomAction(nodeId: item.id, actionName: act.name)
                    }
                }
            }
            if item.liveRegion != 0 && !item.label.isEmpty && lastLiveLabels[item.id] != item.label {
                lastLiveLabels[item.id] = item.label
                UIAccessibility.post(notification: .announcement, argument: item.label)
            } else if item.liveRegion == 0 {
                lastLiveLabels.removeValue(forKey: item.id)
            }
            return element
        }
    }

    private func dispatchAccessibilityCustomAction(nodeId: UInt64, actionName: String) -> Bool {
        if let custom = onAccessibilityCustomAction {
            return custom(nodeId, actionName)
        }
        guard (try? registry.performAxCustomAction(
            sceneId: sceneId,
            nodeId: nodeId,
            actionName: actionName
        )) == true else {
            return false
        }
        if let bridge = uniffiBridge {
            let lowered = actionName.lowercased()
            let semanticAction: FfiAxAction?
            if lowered == "focus" {
                semanticAction = .focus
            } else if lowered == "press" || lowered == "activate" {
                semanticAction = .press
            } else {
                semanticAction = nil
            }
            if let semanticAction {
                if (try? bridge.iosSurface.platformSupported()) == true {
                    return (try? bridge.iosSurface.pushSemanticAction(
                        nodeId: nodeId,
                        action: semanticAction
                    )) != nil
                }
                return (try? bridge.session.dispatchAxAction(
                    nodeId: nodeId,
                    action: semanticAction
                )) ?? false
            }
        }
        return true
    }

    private static func uiTraits(from traits: FormaAxTraits) -> UIAccessibilityTraits {
        var result: UIAccessibilityTraits = []
        if traits.contains(.button) { result.insert(.button) }
        if traits.contains(.link) { result.insert(.link) }
        if traits.contains(.header) { result.insert(.header) }
        if traits.contains(.staticText) { result.insert(.staticText) }
        if traits.contains(.image) { result.insert(.image) }
        if traits.contains(.adjustable) { result.insert(.adjustable) }
        if traits.contains(.selected) { result.insert(.selected) }
        if traits.contains(.notEnabled) { result.insert(.notEnabled) }
        return result
    }

    // MARK: - UIKeyInput

    public var hasText: Bool {
        guard let session = registry.scene(id: sceneId) else { return false }
        return !session.ime.currentText.isEmpty
    }

    public func insertText(_ text: String) {
        inputDelegate?.textWillChange(self)
        try? registry.withIme(sceneId: sceneId) { ime in
            ime.commitText(text)
        }
        inputDelegate?.textDidChange(self)
    }

    public func deleteBackward() {
        inputDelegate?.textWillChange(self)
        _ = try? registry.withIme(sceneId: sceneId) { ime in
            ime.deleteBackward()
        }
        inputDelegate?.textDidChange(self)
    }

    public override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(copy(_:)) || action == #selector(cut(_:)) {
            return (registry.scene(id: sceneId)?.ime.selectedUtf16Range.length ?? 0) > 0
        }
        if action == #selector(paste(_:)) {
            return pasteboardBridge.read().plainText.map { !$0.isEmpty } ?? false
        }
        return super.canPerformAction(action, withSender: sender)
    }

    public override func copy(_ sender: Any?) {
        guard let ime = registry.scene(id: sceneId)?.ime else { return }
        _ = pasteboardBridge.copy(from: ime)
    }

    public override func cut(_ sender: Any?) {
        inputDelegate?.textWillChange(self)
        _ = try? registry.withIme(sceneId: sceneId) { ime in
            pasteboardBridge.cut(from: &ime)
        }
        inputDelegate?.textDidChange(self)
    }

    public override func paste(_ sender: Any?) {
        inputDelegate?.textWillChange(self)
        _ = try? registry.withIme(sceneId: sceneId) { ime in
            pasteboardBridge.paste(into: &ime)
        }
        inputDelegate?.textDidChange(self)
    }

    // MARK: - UITextInput

    public func text(in range: UITextRange) -> String? {
        guard let formaRange = range as? FormaTextRange,
              let session = registry.scene(id: sceneId) else {
            return nil
        }
        return session.ime.substring(inUtf16Range: formaRange.nsRange)
    }

    public func replace(_ range: UITextRange, withText text: String) {
        guard let formaRange = range as? FormaTextRange else { return }
        inputDelegate?.textWillChange(self)
        try? registry.withIme(sceneId: sceneId) { ime in
            ime.replaceUtf16Range(formaRange.nsRange, with: text)
        }
        inputDelegate?.textDidChange(self)
    }

    public var selectedTextRange: UITextRange? {
        get {
            guard let session = registry.scene(id: sceneId) else { return nil }
            return FormaTextRange(nsRange: session.ime.selectedUtf16Range)
        }
        set {
            guard let formaRange = newValue as? FormaTextRange else { return }
            inputDelegate?.selectionWillChange(self)
            try? registry.withIme(sceneId: sceneId) { ime in
                ime.setSelectedUtf16Range(formaRange.nsRange)
            }
            inputDelegate?.selectionDidChange(self)
        }
    }

    public var markedTextRange: UITextRange? {
        guard let session = registry.scene(id: sceneId),
              let marked = session.ime.markedUtf16Range else {
            return nil
        }
        return FormaTextRange(nsRange: marked)
    }

    public func setMarkedText(_ markedText: String?, selectedRange: NSRange) {
        inputDelegate?.textWillChange(self)
        try? registry.withIme(sceneId: sceneId) { ime in
            if let markedText, !markedText.isEmpty {
                ime.updateComposition(markedText, selectedUtf16Range: selectedRange)
            } else {
                ime.cancelComposition()
            }
        }
        inputDelegate?.textDidChange(self)
    }

    public func unmarkText() {
        inputDelegate?.textWillChange(self)
        try? registry.withIme(sceneId: sceneId) { ime in
            if let marked = ime.markedText {
                ime.commitText(marked)
            }
        }
        inputDelegate?.textDidChange(self)
    }

    public var beginningOfDocument: UITextPosition {
        FormaTextPosition(offset: 0)
    }

    public var endOfDocument: UITextPosition {
        let len = registry.scene(id: sceneId)?.ime.currentText.utf16.count ?? 0
        return FormaTextPosition(offset: len)
    }

    public func textRange(from fromPosition: UITextPosition, to toPosition: UITextPosition) -> UITextRange? {
        guard let from = fromPosition as? FormaTextPosition,
              let to = toPosition as? FormaTextPosition else {
            return nil
        }
        let low = min(from.offset, to.offset)
        let high = max(from.offset, to.offset)
        return FormaTextRange(startOffset: low, endOffset: high)
    }

    public func position(from position: UITextPosition, offset: Int) -> UITextPosition? {
        guard let pos = position as? FormaTextPosition else { return nil }
        let len = registry.scene(id: sceneId)?.ime.currentText.utf16.count ?? 0
        let (next, overflow) = pos.offset.addingReportingOverflow(offset)
        guard !overflow, next >= 0, next <= len else { return nil }
        return FormaTextPosition(offset: next)
    }

    public func position(
        from position: UITextPosition,
        in direction: UITextLayoutDirection,
        offset: Int
    ) -> UITextPosition? {
        switch direction {
        case .left, .up:
            guard offset != Int.min else { return nil }
            return self.position(from: position, offset: -offset)
        case .right, .down:
            return self.position(from: position, offset: offset)
        @unknown default:
            return self.position(from: position, offset: offset)
        }
    }

    public func compare(_ position: UITextPosition, to other: UITextPosition) -> ComparisonResult {
        guard let lhs = position as? FormaTextPosition,
              let rhs = other as? FormaTextPosition else {
            return .orderedSame
        }
        if lhs.offset < rhs.offset { return .orderedAscending }
        if lhs.offset > rhs.offset { return .orderedDescending }
        return .orderedSame
    }

    public func offset(from: UITextPosition, to toPosition: UITextPosition) -> Int {
        guard let lhs = from as? FormaTextPosition,
              let rhs = toPosition as? FormaTextPosition else {
            return 0
        }
        return rhs.offset - lhs.offset
    }

    public var tokenizer: any UITextInputTokenizer {
        UITextInputStringTokenizer(textInput: self)
    }

    public func position(within range: UITextRange, farthestIn direction: UITextLayoutDirection) -> UITextPosition? {
        guard let formaRange = range as? FormaTextRange else { return nil }
        switch direction {
        case .left, .up:
            return FormaTextPosition(offset: formaRange.startOffset)
        case .right, .down:
            return FormaTextPosition(offset: formaRange.endOffset)
        @unknown default:
            return FormaTextPosition(offset: formaRange.endOffset)
        }
    }

    public func characterRange(
        byExtending position: UITextPosition,
        in direction: UITextLayoutDirection
    ) -> UITextRange? {
        guard let pos = position as? FormaTextPosition else { return nil }
        let len = registry.scene(id: sceneId)?.ime.currentText.utf16.count ?? 0
        switch direction {
        case .left, .up:
            return FormaTextRange(startOffset: 0, endOffset: min(pos.offset, len))
        case .right, .down:
            return FormaTextRange(startOffset: min(pos.offset, len), endOffset: len)
        @unknown default:
            return FormaTextRange(startOffset: min(pos.offset, len), endOffset: len)
        }
    }

    public func baseWritingDirection(
        for position: UITextPosition,
        in direction: UITextStorageDirection
    ) -> NSWritingDirection {
        let offset = (position as? FormaTextPosition)?.offset ?? 0
        let fallbackIsRtl = effectiveUserInterfaceLayoutDirection == .rightToLeft
        switch registry.resolvedWritingDirection(
            sceneId: sceneId,
            utf16Offset: offset,
            fallbackIsRtl: fallbackIsRtl
        ) {
        case .leftToRight:
            return .leftToRight
        case .rightToLeft:
            return .rightToLeft
        case .natural:
            return fallbackIsRtl ? .rightToLeft : .leftToRight
        }
    }

    public func setBaseWritingDirection(_ writingDirection: NSWritingDirection, for range: UITextRange) {
        let mapped: FormaWritingDirection?
        switch writingDirection {
        case .leftToRight:
            mapped = .leftToRight
        case .rightToLeft:
            mapped = .rightToLeft
        case .natural:
            mapped = nil
        @unknown default:
            mapped = nil
        }
        try? registry.setBaseWritingDirection(sceneId: sceneId, direction: mapped)
    }

    public func firstRect(for range: UITextRange) -> CGRect {
        let nsRange = (range as? FormaTextRange)?.nsRange ?? NSRange(location: 0, length: 0)
        let rect = registry.resolvedFirstRect(sceneId: sceneId, utf16Range: nsRange)
        return CGRect(x: rect.x, y: rect.y, width: rect.width, height: rect.height)
    }

    public func caretRect(for position: UITextPosition) -> CGRect {
        let offset = (position as? FormaTextPosition)?.offset ?? 0
        let rect = registry.resolvedCaretRect(sceneId: sceneId, utf16Offset: offset)
        return CGRect(x: rect.x, y: rect.y, width: rect.width, height: rect.height)
    }

    public func selectionRects(for range: UITextRange) -> [UITextSelectionRect] {
        guard let formaRange = range as? FormaTextRange, !formaRange.isEmpty else {
            return []
        }
        return registry
            .resolvedSelectionRects(sceneId: sceneId, utf16Range: formaRange.nsRange)
            .map(FormaTextSelectionRect.init(entry:))
    }

    public func closestPosition(to point: CGPoint) -> UITextPosition? {
        guard point.x.isFinite, point.y.isFinite else { return nil }
        guard let snap = registry.scene(id: sceneId)?.textGeometry else {
            return endOfDocument
        }
        if let bridge = uniffiBridge {
            guard let offset = try? bridge.closestUtf16Offset(
                nodeId: snap.nodeId,
                text: snap.text,
                x: Float(point.x),
                y: Float(point.y)
            ) else {
                return nil
            }
            return FormaTextPosition(offset: offset)
        }
        if let offset = registry.resolvedClosestUtf16Offset(
            sceneId: sceneId,
            x: Double(point.x),
            y: Double(point.y)
        ) {
            return FormaTextPosition(offset: offset)
        }
        return endOfDocument
    }

    public func closestPosition(to point: CGPoint, within range: UITextRange) -> UITextPosition? {
        guard let formaRange = range as? FormaTextRange else {
            return nil
        }
        guard let pos = closestPosition(to: point) as? FormaTextPosition else {
            return nil
        }
        let clamped = min(max(pos.offset, formaRange.startOffset), formaRange.endOffset)
        return FormaTextPosition(offset: clamped)
    }

    public func characterRange(at point: CGPoint) -> UITextRange? {
        guard point.x.isFinite, point.y.isFinite,
              let snap = registry.scene(id: sceneId)?.textGeometry else {
            return nil
        }
        if let range = snap.characterUtf16Range(x: Double(point.x), y: Double(point.y)) {
            return FormaTextRange(nsRange: range)
        }
        if let bridge = uniffiBridge,
           let liveRange = try? bridge.characterUtf16Range(
               nodeId: snap.nodeId,
               text: snap.text,
               x: Float(point.x),
               y: Float(point.y)
           ) {
            return FormaTextRange(nsRange: liveRange)
        }
        return nil
    }
}

public extension FormaEnvironmentState {
    /// Constructs host environment flags from a `UITraitCollection` and motion setting.
    static func from(traitCollection: UITraitCollection, reduceMotion: Bool) -> FormaEnvironmentState {
        FormaEnvironmentState(
            isDark: traitCollection.userInterfaceStyle == .dark,
            highContrast: traitCollection.accessibilityContrast == .high,
            reduceMotion: reduceMotion
        )
    }
}

/// Multi-window `UIWindowSceneDelegate` allocating one isolated `FormaHostSession` per scene.
public final class FormaSceneDelegate: UIResponder, UIWindowSceneDelegate {
    public var window: UIWindow?
    public let sceneRegistry: FormaSceneRegistry
    public private(set) var activeSceneId: String?
    public private(set) var metalView: FormaMetalView?

    public override init() {
        self.sceneRegistry = .shared
        super.init()
    }

    public init(registry: FormaSceneRegistry) {
        self.sceneRegistry = registry
        super.init()
    }

    public func scene(
        _ scene: UIScene,
        willConnectTo session: UISceneSession,
        options connectionOptions: UIScene.ConnectionOptions
    ) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let sceneId = session.persistentIdentifier
        let bounds = windowScene.coordinateSpace.bounds
        let size = FormaViewportSize(width: Double(bounds.width), height: Double(bounds.height))
        let scale = Double(windowScene.screen.scale)
        let environment = FormaEnvironmentState.from(
            traitCollection: windowScene.traitCollection,
            reduceMotion: UIAccessibility.isReduceMotionEnabled
        )

        if sceneRegistry.scene(id: sceneId) == nil {
            _ = try? sceneRegistry.createScene(
                id: sceneId,
                size: size,
                scaleFactor: scale,
                safeInsets: .zero,
                environment: environment
            )
        }

        let hostView = FormaMetalView(sceneId: sceneId, registry: sceneRegistry, frame: bounds)
        let rootController = UIViewController()
        rootController.view = hostView

        let window = UIWindow(windowScene: windowScene)
        window.rootViewController = rootController
        window.makeKeyAndVisible()

        self.activeSceneId = sceneId
        self.metalView = hostView
        self.window = window
    }

    public func sceneDidDisconnect(_ scene: UIScene) {
        metalView?.teardown()
        metalView = nil
        window = nil
        if let sceneId = activeSceneId {
            sceneRegistry.destroyScene(id: sceneId)
            activeSceneId = nil
        }
    }
}
#endif
