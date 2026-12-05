import AppKit
import CRAWmakaseFFI
import QuartzCore
import RawmakaseCore

/// Layer-hosting `CAMetalLayer` view for the Develop stage.
///
/// Tracks backing scale, display color space / EDR headroom (event-driven via
/// screen/occlusion notifications, plus a 2 s ambient EDR recheck ONLY while
/// Develop is visible and an HDR master is due), live resize, and occlusion.
/// `DevelopOverlayView` is hosted as a sibling above this view in
/// `DevelopViewController` rather than as a subview of the layer-hosting view.
@MainActor
public final class DevelopViewportNSView: NSView {
    public let metalLayer = CAMetalLayer()

    private weak var runtime: AppRuntime?
    private var attached = false
    private var isDevelopActive = false
    private var isHdrMasterDue = false
    private var edrTimer: Timer?
    private var windowObservers: [NSObjectProtocol] = []
    private var lastHdrCurrent: Float = 1.0
    private var lastHdrPotential: Float = 1.0
    private var dragOrigin: NSPoint?
    private var lastDragPoint: NSPoint?
    private var didDrag: Bool = false

    public var hasActiveEdrTimer: Bool {
        edrTimer != nil
    }

    public var isAttached: Bool {
        attached
    }

    public private(set) var lastPresentSucceeded: Bool = false

    public override var wantsUpdateLayer: Bool {
        true
    }

    public override func makeBackingLayer() -> CALayer {
        metalLayer
    }

    public init(runtime: AppRuntime) {
        self.runtime = runtime
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false
        metalLayer.contentsScale = NSScreen.main?.backingScaleFactor ?? 2.0
        metalLayer.backgroundColor = DesignTokens.Tone.deep.cgColor
        metalLayer.framebufferOnly = true
        metalLayer.autoresizingMask = [.layerWidthSizable, .layerHeightSizable]
        metalLayer.frame = bounds
        wantsLayer = true
        layerContentsRedrawPolicy = .duringViewResize
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public func setActiveForDevelop(_ active: Bool) {
        guard isDevelopActive != active else { return }
        isDevelopActive = active
        if active {
            syncScreenMetrics()
            attachIfNeeded()
            presentNow()
        }
        updateEdrPolling()
    }

    public func setHdrMasterDue(_ due: Bool) {
        guard isHdrMasterDue != due else { return }
        isHdrMasterDue = due
        updateEdrPolling()
    }

    public override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        removeWindowObservers()
        if let window {
            installWindowObservers(for: window)
            attachIfNeeded()
            syncScreenMetrics()
            updateEdrPolling()
            presentNow()
        } else {
            stopEdrPolling()
            detachIfNeeded()
        }
    }

    public override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        syncScreenMetrics()
        presentNow()
    }

    public override func layout() {
        super.layout()
        syncDrawableSize()
        presentNow()
    }

    public override func viewWillStartLiveResize() {
        super.viewWillStartLiveResize()
        metalLayer.presentsWithTransaction = true
    }

    public override func viewDidEndLiveResize() {
        super.viewDidEndLiveResize()
        metalLayer.presentsWithTransaction = false
        presentNow()
    }

    public override func mouseDown(with event: NSEvent) {
        runtime?.hostState.pointerDown = true
        let pt = convert(event.locationInWindow, from: nil)
        dragOrigin = pt
        lastDragPoint = pt
        didDrag = false
        super.mouseDown(with: event)
    }

    public override func mouseDragged(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        if let origin = dragOrigin, hypot(pt.x - origin.x, pt.y - origin.y) > 3 {
            didDrag = true
        }
        if didDrag, let prev = lastDragPoint, let runtime, runtime.latestSnapshot?.develop.zoomOn == true {
            let scale = window?.backingScaleFactor ?? 2.0
            let dx = Float((pt.x - prev.x) * scale)
            let dy = Float(-(pt.y - prev.y) * scale)
            runtime.dispatchCommand(["type": "pan_zoom", "dx_px": dx, "dy_px": dy])
        }
        lastDragPoint = pt
        super.mouseDragged(with: event)
    }

    public override func mouseUp(with event: NSEvent) {
        runtime?.hostState.pointerDown = false
        if !didDrag, event.clickCount == 1, let runtime, bounds.width > 0, bounds.height > 0 {
            let pt = convert(event.locationInWindow, from: nil)
            let nx = Float(max(0, min(1, pt.x / bounds.width)))
            let ny = Float(max(0, min(1, 1.0 - pt.y / bounds.height)))
            runtime.dispatchCommand(["type": "toggle_zoom", "x": nx, "y": ny])
        }
        dragOrigin = nil
        lastDragPoint = nil
        didDrag = false
        super.mouseUp(with: event)
    }

    public override func magnify(with event: NSEvent) {
        guard let runtime else { return }
        let current = runtime.latestSnapshot?.develop.zoomLevel ?? 1.0
        let zoomed = runtime.latestSnapshot?.develop.zoomOn ?? false
        let base: Float = zoomed ? current : 0.5
        let next = base * Float(1.0 + event.magnification)
        if next <= 0.25 {
            runtime.dispatchCommand(["type": "set_zoom", "level": Float(0.0)])
        } else {
            runtime.dispatchCommand(["type": "set_zoom", "level": min(max(next, 0.25), 8.0)])
        }
    }

    public override func scrollWheel(with event: NSEvent) {
        guard let runtime else {
            super.scrollWheel(with: event)
            return
        }
        if event.modifierFlags.contains(.option) || event.modifierFlags.contains(.command) {
            if abs(event.scrollingDeltaY) > 0.5 {
                runtime.dispatchCommand(["type": "step_zoom", "up": event.scrollingDeltaY > 0])
            }
        } else if runtime.latestSnapshot?.develop.zoomOn == true {
            let scale = window?.backingScaleFactor ?? 2.0
            let dx = Float(event.scrollingDeltaX * scale)
            let dy = Float(event.scrollingDeltaY * scale)
            runtime.dispatchCommand(["type": "pan_zoom", "dx_px": dx, "dy_px": dy])
        } else {
            super.scrollWheel(with: event)
        }
    }

    public func attachIfNeeded() {
        guard !attached, let runtime, let window, window.isVisible else { return }
        if runtime.attachMetalLayer(metalLayer) {
            attached = true
        }
    }

    public func detachIfNeeded() {
        guard attached else { return }
        attached = false
        runtime?.detachMetalLayer()
    }

    public func presentNow() {
        guard let runtime,
              let window,
              window.isVisible,
              bounds.width >= 1,
              bounds.height >= 1
        else { return }
        attachIfNeeded()
        guard attached else { return }
        let scale = Float(window.backingScaleFactor)
        let wPx = UInt32(max(1, Int((bounds.width * CGFloat(scale)).rounded())))
        let hPx = UInt32(max(1, Int((bounds.height * CGFloat(scale)).rounded())))
        syncDrawableSize()
        let cfg = RmViewportConfig(
            width_px: wPx,
            height_px: hPx,
            backing_scale: scale,
            hdr_current: lastHdrCurrent,
            hdr_potential: lastHdrPotential,
            in_live_resize: inLiveResize,
            _pad0: (0, 0, 0)
        )
        lastPresentSucceeded = runtime.presentViewport(config: cfg)
    }

    private func syncDrawableSize() {
        let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
        if metalLayer.contentsScale != scale {
            metalLayer.contentsScale = scale
        }
        let w = max(1, (bounds.width * scale).rounded())
        let h = max(1, (bounds.height * scale).rounded())
        let target = CGSize(width: w, height: h)
        if metalLayer.drawableSize != target {
            metalLayer.drawableSize = target
        }
    }

    private func syncScreenMetrics() {
        let screen = window?.screen ?? NSScreen.main
        let scale = Float(window?.backingScaleFactor ?? screen?.backingScaleFactor ?? 2.0)
        let current = Float(screen?.maximumExtendedDynamicRangeColorComponentValue ?? 1.0)
        let potential = Float(screen?.maximumPotentialExtendedDynamicRangeColorComponentValue ?? 1.0)
        let changed = abs(current - lastHdrCurrent) > 0.05 || abs(potential - lastHdrPotential) > 0.05
        lastHdrCurrent = max(1.0, current)
        lastHdrPotential = max(1.0, potential)
        runtime?.hostState.backingScale = scale
        runtime?.hostState.displayHdrCurrent = lastHdrCurrent
        runtime?.hostState.displayHdrPotential = lastHdrPotential
        if changed {
            runtime?.scheduleImmediateTick()
        }
    }

    private func installWindowObservers(for window: NSWindow) {
        let center = NotificationCenter.default
        let names: [Notification.Name] = [
            NSWindow.didBecomeKeyNotification,
            NSWindow.didChangeScreenNotification,
            NSWindow.didChangeScreenProfileNotification,
            NSWindow.didChangeOcclusionStateNotification,
        ]
        for name in names {
            let token = center.addObserver(forName: name, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.syncScreenMetrics()
                    self.updateEdrPolling()
                    if self.isDevelopActive {
                        self.attachIfNeeded()
                        self.presentNow()
                    }
                }
            }
            windowObservers.append(token)
        }
    }

    private func removeWindowObservers() {
        let center = NotificationCenter.default
        for token in windowObservers {
            center.removeObserver(token)
        }
        windowObservers.removeAll()
    }

    private func updateEdrPolling() {
        let shouldPoll = isDevelopActive
            && isHdrMasterDue
            && window != nil
            && (window?.isVisible ?? false)
            && (window?.occlusionState.contains(.visible) ?? false)
        if shouldPoll {
            startEdrPolling()
        } else {
            stopEdrPolling()
        }
    }

    private func startEdrPolling() {
        guard edrTimer == nil else { return }
        edrTimer = Timer.scheduledTimer(withTimeInterval: 2.0, repeats: true) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, let window = self.window else { return }
                if self.isDevelopActive && self.isHdrMasterDue && window.occlusionState.contains(.visible) {
                    self.syncScreenMetrics()
                } else {
                    self.stopEdrPolling()
                }
            }
        }
    }

    private func stopEdrPolling() {
        edrTimer?.invalidate()
        edrTimer = nil
    }
}
