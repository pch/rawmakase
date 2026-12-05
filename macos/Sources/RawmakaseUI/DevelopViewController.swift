import AppKit
import CRAWmakaseFFI
import RawmakaseCore
import RawmakaseViewport
import SwiftUI

/// Complete native Develop workspace: collapsible Left Sidebar (Navigator +
/// Presets/Looks/Snapshots/History), Center `CAMetalLayer` Stage + Sibling
/// Overlay + Shared Filmstrip, and Scrollable Right Inspector (Histogram,
/// Vectorscope, and all 11 adjustment panels).
@MainActor
public final class DevelopViewController: NSViewController {
    private let runtime: AppRuntime
    public let viewportView: DevelopViewportNSView
    public let overlayView = DevelopOverlayView(frame: .zero)
    public let stageContainer = NSView()

    public let sidebarModel = DevelopSidebarModel()
    public let inspectorModel = DevelopInspectorModel()
    public let filmstripController: FilmstripViewController

    public let leftSidebarView = NSView()
    public let inspectorView = NSView()
    private let leftDivider = NSView()
    private let rightDivider = NSView()
    private var leftWidthConstraint: NSLayoutConstraint?
    private var rightWidthConstraint: NSLayoutConstraint?
    private var filmstripHeightConstraint: NSLayoutConstraint?

    private var leftHosting: NSHostingView<DevelopLeftSidebarView>?
    private var inspectorHosting: NSHostingView<DevelopInspectorView>?

    private let stageStatusBar: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.bar.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let fileNameLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.labelMedium
        l.textColor = DesignTokens.Tone.strong
        l.lineBreakMode = .byTruncatingMiddle
        l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let zoomBadgeLabel: NSTextField = {
        let l = NSTextField(labelWithString: "Fit")
        l.font = DesignTokens.Font.smallReadout
        l.textColor = DesignTokens.Tone.soft
        l.alignment = .center
        l.setContentHuggingPriority(.required, for: .horizontal)
        l.setContentCompressionResistancePriority(.required, for: .horizontal)
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let stageStatusLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.caption
        l.textColor = DesignTokens.Tone.secondary
        l.alignment = .right
        l.setContentHuggingPriority(.required, for: .horizontal)
        l.setContentCompressionResistancePriority(.required, for: .horizontal)
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    public init(runtime: AppRuntime, viewportView: DevelopViewportNSView) {
        self.runtime = runtime
        self.viewportView = viewportView
        self.filmstripController = FilmstripViewController(runtime: runtime, opensInDevelopOnClick: true)
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public override func loadView() {
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 1280, height: 760))
        root.wantsLayer = true
        root.layer?.backgroundColor = DesignTokens.Tone.deep.cgColor
        self.view = root

        // Left collapsible sidebar
        leftSidebarView.wantsLayer = true
        leftSidebarView.layer?.backgroundColor = DesignTokens.Tone.window.cgColor
        leftSidebarView.translatesAutoresizingMaskIntoConstraints = false
        let leftHost = NSHostingView(rootView: DevelopLeftSidebarView(runtime: runtime, model: sidebarModel))
        leftHost.translatesAutoresizingMaskIntoConstraints = false
        leftSidebarView.addSubview(leftHost)
        pinEdges(leftHost, to: leftSidebarView)
        leftHosting = leftHost

        leftDivider.wantsLayer = true
        leftDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        leftDivider.translatesAutoresizingMaskIntoConstraints = false

        // Right collapsible inspector
        inspectorView.wantsLayer = true
        inspectorView.layer?.backgroundColor = DesignTokens.Tone.panel.cgColor
        inspectorView.translatesAutoresizingMaskIntoConstraints = false
        let inspHost = NSHostingView(rootView: DevelopInspectorView(runtime: runtime, model: inspectorModel))
        inspHost.translatesAutoresizingMaskIntoConstraints = false
        inspectorView.addSubview(inspHost)
        pinEdges(inspHost, to: inspectorView)
        inspectorHosting = inspHost

        rightDivider.wantsLayer = true
        rightDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        rightDivider.translatesAutoresizingMaskIntoConstraints = false

        // Center column
        let centerColumn = NSView()
        centerColumn.translatesAutoresizingMaskIntoConstraints = false

        stageContainer.wantsLayer = true
        stageContainer.layer?.backgroundColor = DesignTokens.Tone.deep.cgColor
        stageContainer.translatesAutoresizingMaskIntoConstraints = false

        let filmstripView = filmstripController.view
        filmstripView.translatesAutoresizingMaskIntoConstraints = false

        let statusDivider = NSView()
        statusDivider.wantsLayer = true
        statusDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        statusDivider.translatesAutoresizingMaskIntoConstraints = false

        stageStatusBar.addSubview(statusDivider)
        stageStatusBar.addSubview(fileNameLabel)
        stageStatusBar.addSubview(zoomBadgeLabel)
        stageStatusBar.addSubview(stageStatusLabel)

        centerColumn.addSubview(stageContainer)
        centerColumn.addSubview(overlayView)
        centerColumn.addSubview(filmstripView)
        centerColumn.addSubview(stageStatusBar)

        root.addSubview(leftSidebarView)
        root.addSubview(leftDivider)
        root.addSubview(centerColumn)
        root.addSubview(rightDivider)
        root.addSubview(inspectorView)

        let leftW = leftSidebarView.widthAnchor.constraint(equalToConstant: 232)
        leftW.priority = .init(999)
        let rightW = inspectorView.widthAnchor.constraint(equalToConstant: 300)
        rightW.priority = .init(999)
        let filmH = filmstripView.heightAnchor.constraint(equalToConstant: 84)
        filmH.priority = .init(999)
        self.leftWidthConstraint = leftW
        self.rightWidthConstraint = rightW
        self.filmstripHeightConstraint = filmH

        NSLayoutConstraint.activate([
            leftSidebarView.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            leftSidebarView.topAnchor.constraint(equalTo: root.topAnchor),
            leftSidebarView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            leftW,

            leftDivider.leadingAnchor.constraint(equalTo: leftSidebarView.trailingAnchor),
            leftDivider.topAnchor.constraint(equalTo: root.topAnchor),
            leftDivider.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            leftDivider.widthAnchor.constraint(equalToConstant: 1),

            centerColumn.leadingAnchor.constraint(equalTo: leftDivider.trailingAnchor),
            centerColumn.trailingAnchor.constraint(equalTo: rightDivider.leadingAnchor),
            centerColumn.topAnchor.constraint(equalTo: root.topAnchor),
            centerColumn.bottomAnchor.constraint(equalTo: root.bottomAnchor),

            rightDivider.trailingAnchor.constraint(equalTo: inspectorView.leadingAnchor),
            rightDivider.topAnchor.constraint(equalTo: root.topAnchor),
            rightDivider.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            rightDivider.widthAnchor.constraint(equalToConstant: 1),

            inspectorView.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            inspectorView.topAnchor.constraint(equalTo: root.topAnchor),
            inspectorView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            rightW,

            stageContainer.leadingAnchor.constraint(equalTo: centerColumn.leadingAnchor),
            stageContainer.trailingAnchor.constraint(equalTo: centerColumn.trailingAnchor),
            stageContainer.topAnchor.constraint(equalTo: centerColumn.topAnchor),
            stageContainer.bottomAnchor.constraint(equalTo: filmstripView.topAnchor),

            overlayView.leadingAnchor.constraint(equalTo: stageContainer.leadingAnchor),
            overlayView.trailingAnchor.constraint(equalTo: stageContainer.trailingAnchor),
            overlayView.topAnchor.constraint(equalTo: stageContainer.topAnchor),
            overlayView.bottomAnchor.constraint(equalTo: stageContainer.bottomAnchor),

            filmstripView.leadingAnchor.constraint(equalTo: centerColumn.leadingAnchor),
            filmstripView.trailingAnchor.constraint(equalTo: centerColumn.trailingAnchor),
            filmstripView.bottomAnchor.constraint(equalTo: stageStatusBar.topAnchor),
            filmH,

            stageStatusBar.leadingAnchor.constraint(equalTo: centerColumn.leadingAnchor),
            stageStatusBar.trailingAnchor.constraint(equalTo: centerColumn.trailingAnchor),
            stageStatusBar.bottomAnchor.constraint(equalTo: centerColumn.bottomAnchor),
            stageStatusBar.heightAnchor.constraint(equalToConstant: 26),

            statusDivider.leadingAnchor.constraint(equalTo: stageStatusBar.leadingAnchor),
            statusDivider.trailingAnchor.constraint(equalTo: stageStatusBar.trailingAnchor),
            statusDivider.topAnchor.constraint(equalTo: stageStatusBar.topAnchor),
            statusDivider.heightAnchor.constraint(equalToConstant: 1),

            fileNameLabel.leadingAnchor.constraint(equalTo: stageStatusBar.leadingAnchor, constant: 12),
            fileNameLabel.trailingAnchor.constraint(lessThanOrEqualTo: zoomBadgeLabel.leadingAnchor, constant: -14),
            fileNameLabel.centerYAnchor.constraint(equalTo: stageStatusBar.centerYAnchor),

            zoomBadgeLabel.centerXAnchor.constraint(equalTo: stageStatusBar.centerXAnchor),
            zoomBadgeLabel.trailingAnchor.constraint(lessThanOrEqualTo: stageStatusLabel.leadingAnchor, constant: -14),
            zoomBadgeLabel.centerYAnchor.constraint(equalTo: stageStatusBar.centerYAnchor),

            stageStatusLabel.trailingAnchor.constraint(equalTo: stageStatusBar.trailingAnchor, constant: -12),
            stageStatusLabel.centerYAnchor.constraint(equalTo: stageStatusBar.centerYAnchor),
        ])
    }

    private func pinEdges(_ child: NSView, to parent: NSView) {
        NSLayoutConstraint.activate([
            child.leadingAnchor.constraint(equalTo: parent.leadingAnchor),
            child.trailingAnchor.constraint(equalTo: parent.trailingAnchor),
            child.topAnchor.constraint(equalTo: parent.topAnchor),
            child.bottomAnchor.constraint(equalTo: parent.bottomAnchor),
        ])
    }

    public func update(
        snapshot: WorkspaceSnapshot,
        dirty: DirtyFlags,
        surfaceChanged: Bool
    ) {
        // Collapsible panels (`Tab`, `Shift+Tab`, `F6`–`F8`)
        leftWidthConstraint?.constant = snapshot.panelsLeft ? 232 : 0
        leftSidebarView.isHidden = !snapshot.panelsLeft
        leftDivider.isHidden = !snapshot.panelsLeft

        rightWidthConstraint?.constant = snapshot.panelsRight ? 300 : 0
        inspectorView.isHidden = !snapshot.panelsRight
        rightDivider.isHidden = !snapshot.panelsRight

        let showFilmstrip = snapshot.panelsFilmstrip && snapshot.hasCatalog
        filmstripHeightConstraint?.constant = showFilmstrip ? 84 : 0
        filmstripController.view.isHidden = !showFilmstrip
        filmstripController.reload(
            snapshot: snapshot,
            thumbsOnly: dirty.contains(.libraryThumbs) && !dirty.contains(.library) && !dirty.contains(.workspace)
        )

        let dev = snapshot.develop
        fileNameLabel.stringValue = dev.fileName.isEmpty ? "No photo selected" : dev.fileName
        zoomBadgeLabel.stringValue = dev.hdrEnabled
            ? "\(dev.zoomLabel)  ·  \(dev.sdrPreview ? "HDR (SDR Preview)" : "HDR")"
            : dev.zoomLabel

        if let err = dev.error, !err.isEmpty {
            let status = dev.status.isEmpty ? err : dev.status
            stageStatusLabel.stringValue = status
            overlayView.setStatusBadge("Could not open photo: \(err)")
        } else if dev.renderFailed && !dev.loading {
            let status = dev.status.isEmpty ? "Preview render failed" : dev.status
            stageStatusLabel.stringValue = status
            overlayView.setStatusBadge("Preview render failed")
        } else {
            let status = dev.status.isEmpty ? (dev.loading ? "Loading RAW…" : "Ready") : dev.status
            stageStatusLabel.stringValue = status
            overlayView.setStatusBadge(dev.loading ? "Loading…" : nil)
        }
        viewportView.setHdrMasterDue(dev.hdrMasterDue)

        sidebarModel.zoomOn = dev.zoomOn
        sidebarModel.zoomLabel = dev.zoomLabel
        sidebarModel.activePhotoId = dev.photoId

        if dirty.contains(.developParams) || dirty.contains(.developPanels) || dirty.contains(.workspace) || inspectorModel.inspector == nil {
            if let insp = runtime.fetchDevelopInspector() {
                inspectorModel.inspector = insp
                if inspectorModel.vectorscopeExpanded != insp.vectorscopeShown {
                    inspectorModel.vectorscopeExpanded = insp.vectorscopeShown
                }
            }
            if let side = runtime.fetchDevelopSidebar() {
                sidebarModel.sidebar = side
            }
        }

        if dirty.contains(.scopes) || dirty.contains(.developSurface) || dirty.contains(.workspace) {
            inspectorModel.histogram = runtime.fetchHistogram()
            if inspectorModel.toneCurveExpanded {
                inspectorModel.curveHistogram = runtime.fetchCurveHistogram()
            }
            if inspectorModel.vectorscopeExpanded {
                inspectorModel.vectorscopeImage = runtime.vectorscopeImage()
            }
        }

        if surfaceChanged {
            viewportView.presentNow()
        }
    }
}
