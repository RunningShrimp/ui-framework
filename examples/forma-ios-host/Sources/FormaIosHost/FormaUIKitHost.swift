#if canImport(UIKit)
import QuartzCore
import UIKit
#if canImport(WebKit)
import WebKit
#endif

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

    /// Optional UniFFI bridge used for live `closestPosition(to:)` hit-testing, safe-area sync, and snapshots.
    public var uniffiBridge: FormaUniffiBridge? {
        didSet {
            syncSafeArea()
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

    private lazy var hybridBackend = FormaUIKitHybridBackend(containerView: self)
    private var displayLink: CADisplayLink?
    private var traitChangeRegistration: (any UITraitChangeRegistration)?
    private var reduceMotionObserver: NSObjectProtocol?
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
        startDisplayLink()
    }

    public override func willMove(toWindow newWindow: UIWindow?) {
        if newWindow == nil {
            hybridHost.detach()
            stopDisplayLink()
            removeReduceMotionObserver()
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
        // Forward unswapped physical edges to avoid double-swapping under RTL layout.
        try? uniffiBridge?.setSafeArea(
            top: Double(raw.top),
            right: Double(raw.right),
            bottom: Double(raw.bottom),
            left: Double(raw.left)
        )
    }

    private func syncEnvironment() {
        let env = FormaEnvironmentState.from(
            traitCollection: traitCollection,
            reduceMotion: UIAccessibility.isReduceMotionEnabled
        )
        try? registry.updateEnvironment(sceneId: sceneId, environment: env)
    }

    // MARK: - Multi-Touch Forwarding

    public override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: .began)
    }

    public override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: .moved)
    }

    public override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: .ended)
    }

    public override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        forwardTouches(touches, phase: .cancelled)
    }

    private func forwardTouches(_ touches: Set<UITouch>, phase: FormaTouchPhase) {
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
            let location = touch.location(in: self)
            let sample = FormaTouchEvent(
                pointerId: pointerId,
                phase: phase,
                x: Double(location.x),
                y: Double(location.y),
                timestamp: touch.timestamp
            )
            try? registry.recordTouch(sceneId: sceneId, event: sample)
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
            // Advertise non-destructive agent actions as VoiceOver custom actions (metadata only).
            let safeActions = item.agentActions.filter { $0.risk != 2 }
            if !safeActions.isEmpty {
                element.accessibilityCustomActions = safeActions.map { act in
                    UIAccessibilityCustomAction(name: act.name) { _ in false }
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
                ime.setCursorUtf16Offset(formaRange.endOffset)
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
                ime.updateComposition(markedText)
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
        .natural
    }

    public func setBaseWritingDirection(_ writingDirection: NSWritingDirection, for range: UITextRange) {}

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
              let snap = registry.scene(id: sceneId)?.textGeometry,
              let range = snap.characterUtf16Range(x: Double(point.x), y: Double(point.y)) else {
            return nil
        }
        return FormaTextRange(nsRange: range)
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
