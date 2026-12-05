import AppKit
import CRAWmakaseFFI
import RawmakaseCore
import RawmakaseViewport
import SwiftUI

/// Develop module body (right of the shared Left Sidebar and above the shared
/// Filmstrip + Status Bar), matching `src/app/shell/workspace.rs:2441-2599` &
/// `src/app/develop/panels/side_tabs.rs:1-375` 1:1:
///
/// Left-to-right docking order:
/// 1. Center Stage: `CAMetalLayer` viewport + sibling `DevelopOverlayView`
///    (status badge + floating zoomed Minimap) + Develop Photo Toolbar directly
///    underneath (Undo/Redo, Before, Clipping, Magnifier, Zoom slider, Settings `•••`).
/// 2. Develop Tab Panel (`presets`, ~245 pt, between photo and Adjustments):
///    Presets | Looks | History (Snapshots over History). Auto-folds when photo
///    width would drop below 400 pt, and peeks open when clicked on the rail.
/// 3. Adjustments Panel (`adjustments`, ~330 pt, immediately left of rail):
///    Pinned Scope Card (Histogram + optional Vectorscope) + scrollable 11
///    adjustment sections (NO Undo/Redo/Reset footer).
/// 4. Far-right 36 pt Slim Icon Rail (`develop-rail`):
///    Edit + Crop/Remove/Red Eye/Masking | Presets/Looks/History.
@MainActor
public final class DevelopViewController: NSViewController {
    private static let railWidth: CGFloat = 36
    private static let adjustmentsWidth: CGFloat = 330
    private static let tabPanelWidth: CGFloat = 245
    private static let photoMinWidth: CGFloat = 400

    private let runtime: AppRuntime
    public let viewportView: DevelopViewportNSView
    public let overlayView = DevelopOverlayView(frame: .zero)
    public let stageContainer = NSView()

    public let sidebarModel = DevelopSidebarModel()
    public let inspectorModel = DevelopInspectorModel()

    public let tabPanelView = NSView()
    public let inspectorView = NSView()
    public let railView = NSView()
    private let tabPanelDivider = NSView()
    private let inspectorDivider = NSView()
    private let railDivider = NSView()

    private var tabPanelWidthConstraint: NSLayoutConstraint?
    private var inspectorWidthConstraint: NSLayoutConstraint?
    private var railWidthConstraint: NSLayoutConstraint?

    private var tabPanelHosting: NSHostingView<DevelopTabPanelView>?
    private var inspectorHosting: NSHostingView<DevelopInspectorView>?
    private var railHosting: NSHostingView<DevelopRightRailView>?
    private var toolbarHosting: NSHostingView<DevelopPhotoToolbarView>?

    /// Matches `egui`'s `develop_tabs_peek`: allows opening the tab panel on
    /// click even in a narrow window where it auto-folded.
    private var tabPanelPeek: Bool = false
    private var lastSnapshot: WorkspaceSnapshot?

    public init(runtime: AppRuntime, viewportView: DevelopViewportNSView) {
        self.runtime = runtime
        self.viewportView = viewportView
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public override func loadView() {
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 1020, height: 700))
        root.wantsLayer = true
        root.layer?.backgroundColor = DesignTokens.Tone.deep.cgColor
        self.view = root

        // Wire rail callbacks (`side_tabs.rs:88-160`)
        sidebarModel.onToggleEditRail = { [weak self] in
            self?.runtime.dispatchCommand(["type": "change_panels", "change": "adjustments"])
        }
        sidebarModel.onSelectRailTab = { [weak self] tab in
            guard let self else { return }
            let currentTab = self.sidebarModel.sidebar?.activeTab ?? self.sidebarModel.activeTab
            let currentlyOpen = self.isTabPanelEffectivelyOpen(for: self.lastSnapshot)
            if currentlyOpen && currentTab == tab {
                // Fold tab panel
                if self.tabPanelPeek && !self.hasRoomForTabPanel(for: self.lastSnapshot) {
                    self.tabPanelPeek = false
                    if let snap = self.lastSnapshot {
                        self.applyPanelLayout(snapshot: snap)
                    }
                } else {
                    self.runtime.dispatchCommand(["type": "change_panels", "change": "presets"])
                }
            } else {
                // Switch tab & open panel (peeking if narrow)
                self.runtime.dispatchCommand(["type": "set_develop_tab", "tab": tab])
                if self.lastSnapshot?.panelsPresets != true {
                    self.runtime.dispatchCommand(["type": "change_panels", "change": "presets"])
                }
                self.tabPanelPeek = !self.hasRoomForTabPanel(for: self.lastSnapshot)
                if let snap = self.lastSnapshot {
                    self.applyPanelLayout(snapshot: snap)
                }
            }
        }

        // Center column: Metal viewport stage + Develop Photo Toolbar directly beneath
        let centerColumn = NSView()
        centerColumn.wantsLayer = true
        centerColumn.layer?.backgroundColor = DesignTokens.Tone.deep.cgColor
        centerColumn.translatesAutoresizingMaskIntoConstraints = false

        stageContainer.wantsLayer = true
        stageContainer.layer?.backgroundColor = DesignTokens.Tone.deep.cgColor
        stageContainer.translatesAutoresizingMaskIntoConstraints = false

        let toolbarHost = NSHostingView(rootView: DevelopPhotoToolbarView(runtime: runtime, model: sidebarModel))
        toolbarHost.translatesAutoresizingMaskIntoConstraints = false
        toolbarHosting = toolbarHost

        centerColumn.addSubview(stageContainer)
        centerColumn.addSubview(overlayView)
        centerColumn.addSubview(toolbarHost)

        // Develop Tab Panel (`presets`, ~245 pt, between photo and Adjustments)
        tabPanelView.wantsLayer = true
        tabPanelView.layer?.backgroundColor = DesignTokens.Tone.window.cgColor
        tabPanelView.translatesAutoresizingMaskIntoConstraints = false
        let tabHost = NSHostingView(rootView: DevelopTabPanelView(runtime: runtime, model: sidebarModel))
        tabHost.translatesAutoresizingMaskIntoConstraints = false
        tabPanelView.addSubview(tabHost)
        pinEdges(tabHost, to: tabPanelView)
        tabPanelHosting = tabHost

        tabPanelDivider.wantsLayer = true
        tabPanelDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        tabPanelDivider.translatesAutoresizingMaskIntoConstraints = false

        // Adjustments Panel (`adjustments`, ~330 pt, immediately left of the rail)
        inspectorView.wantsLayer = true
        inspectorView.layer?.backgroundColor = DesignTokens.Tone.window.cgColor
        inspectorView.translatesAutoresizingMaskIntoConstraints = false
        let inspHost = NSHostingView(rootView: DevelopInspectorView(runtime: runtime, model: inspectorModel))
        inspHost.translatesAutoresizingMaskIntoConstraints = false
        inspectorView.addSubview(inspHost)
        pinEdges(inspHost, to: inspectorView)
        inspectorHosting = inspHost

        inspectorDivider.wantsLayer = true
        inspectorDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        inspectorDivider.translatesAutoresizingMaskIntoConstraints = false

        // Far-right 36 pt slim icon rail (`develop-rail`)
        railView.wantsLayer = true
        railView.layer?.backgroundColor = DesignTokens.Tone.window.cgColor
        railView.translatesAutoresizingMaskIntoConstraints = false
        let railHost = NSHostingView(rootView: DevelopRightRailView(model: sidebarModel))
        railHost.translatesAutoresizingMaskIntoConstraints = false
        railView.addSubview(railHost)
        pinEdges(railHost, to: railView)
        railHosting = railHost

        railDivider.wantsLayer = true
        railDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        railDivider.translatesAutoresizingMaskIntoConstraints = false

        root.addSubview(centerColumn)
        root.addSubview(tabPanelDivider)
        root.addSubview(tabPanelView)
        root.addSubview(inspectorDivider)
        root.addSubview(inspectorView)
        root.addSubview(railDivider)
        root.addSubview(railView)

        let tabW = tabPanelView.widthAnchor.constraint(equalToConstant: Self.tabPanelWidth)
        tabW.priority = .init(999)
        let inspW = inspectorView.widthAnchor.constraint(equalToConstant: Self.adjustmentsWidth)
        inspW.priority = .init(999)
        let railW = railView.widthAnchor.constraint(equalToConstant: Self.railWidth)
        railW.priority = .init(999)
        self.tabPanelWidthConstraint = tabW
        self.inspectorWidthConstraint = inspW
        self.railWidthConstraint = railW

        NSLayoutConstraint.activate([
            centerColumn.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            centerColumn.trailingAnchor.constraint(equalTo: tabPanelDivider.leadingAnchor),
            centerColumn.topAnchor.constraint(equalTo: root.topAnchor),
            centerColumn.bottomAnchor.constraint(equalTo: root.bottomAnchor),

            stageContainer.leadingAnchor.constraint(equalTo: centerColumn.leadingAnchor),
            stageContainer.trailingAnchor.constraint(equalTo: centerColumn.trailingAnchor),
            stageContainer.topAnchor.constraint(equalTo: centerColumn.topAnchor),
            stageContainer.bottomAnchor.constraint(equalTo: toolbarHost.topAnchor),

            overlayView.leadingAnchor.constraint(equalTo: stageContainer.leadingAnchor),
            overlayView.trailingAnchor.constraint(equalTo: stageContainer.trailingAnchor),
            overlayView.topAnchor.constraint(equalTo: stageContainer.topAnchor),
            overlayView.bottomAnchor.constraint(equalTo: stageContainer.bottomAnchor),

            toolbarHost.leadingAnchor.constraint(equalTo: centerColumn.leadingAnchor),
            toolbarHost.trailingAnchor.constraint(equalTo: centerColumn.trailingAnchor),
            toolbarHost.bottomAnchor.constraint(equalTo: centerColumn.bottomAnchor),
            toolbarHost.heightAnchor.constraint(equalToConstant: 36),

            tabPanelDivider.trailingAnchor.constraint(equalTo: tabPanelView.leadingAnchor),
            tabPanelDivider.topAnchor.constraint(equalTo: root.topAnchor),
            tabPanelDivider.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            tabPanelDivider.widthAnchor.constraint(equalToConstant: 1),

            tabPanelView.trailingAnchor.constraint(equalTo: inspectorDivider.leadingAnchor),
            tabPanelView.topAnchor.constraint(equalTo: root.topAnchor),
            tabPanelView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            tabW,

            inspectorDivider.trailingAnchor.constraint(equalTo: inspectorView.leadingAnchor),
            inspectorDivider.topAnchor.constraint(equalTo: root.topAnchor),
            inspectorDivider.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            inspectorDivider.widthAnchor.constraint(equalToConstant: 1),

            inspectorView.trailingAnchor.constraint(equalTo: railDivider.leadingAnchor),
            inspectorView.topAnchor.constraint(equalTo: root.topAnchor),
            inspectorView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            inspW,

            railDivider.trailingAnchor.constraint(equalTo: railView.leadingAnchor),
            railDivider.topAnchor.constraint(equalTo: root.topAnchor),
            railDivider.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            railDivider.widthAnchor.constraint(equalToConstant: 1),

            railView.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            railView.topAnchor.constraint(equalTo: root.topAnchor),
            railView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            railW,
        ])
    }

    public override func viewDidLayout() {
        super.viewDidLayout()
        if let snap = lastSnapshot {
            applyPanelLayout(snapshot: snap)
        }
    }

    private func pinEdges(_ child: NSView, to parent: NSView) {
        NSLayoutConstraint.activate([
            child.leadingAnchor.constraint(equalTo: parent.leadingAnchor),
            child.trailingAnchor.constraint(equalTo: parent.trailingAnchor),
            child.topAnchor.constraint(equalTo: parent.topAnchor),
            child.bottomAnchor.constraint(equalTo: parent.bottomAnchor),
        ])
    }

    private func hasRoomForTabPanel(for snapshot: WorkspaceSnapshot?) -> Bool {
        let totalW = view.bounds.width
        guard totalW > 0 else { return true }
        let adjW: CGFloat = (snapshot?.panelsAdjustments ?? true) ? Self.adjustmentsWidth : 0
        return (totalW - Self.railWidth - adjW - Self.tabPanelWidth) >= Self.photoMinWidth
    }

    private func isTabPanelEffectivelyOpen(for snapshot: WorkspaceSnapshot?) -> Bool {
        guard let snapshot, snapshot.panelsRight, snapshot.panelsPresets else { return false }
        return hasRoomForTabPanel(for: snapshot) || tabPanelPeek
    }

    private func applyPanelLayout(snapshot: WorkspaceSnapshot) {
        let rightVisible = snapshot.panelsRight
        let adjVisible = rightVisible && snapshot.panelsAdjustments
        let tabVisible = isTabPanelEffectivelyOpen(for: snapshot)

        railWidthConstraint?.constant = rightVisible ? Self.railWidth : 0
        railView.isHidden = !rightVisible
        railDivider.isHidden = !rightVisible

        inspectorWidthConstraint?.constant = adjVisible ? Self.adjustmentsWidth : 0
        inspectorView.isHidden = !adjVisible
        inspectorDivider.isHidden = !adjVisible

        tabPanelWidthConstraint?.constant = tabVisible ? Self.tabPanelWidth : 0
        tabPanelView.isHidden = !tabVisible
        tabPanelDivider.isHidden = !tabVisible

        sidebarModel.adjustmentsShown = adjVisible
        sidebarModel.tabPanelOpen = tabVisible
        sidebarModel.activeTab = snapshot.developTab
    }

    public func update(
        snapshot: WorkspaceSnapshot,
        dirty: DirtyFlags,
        surfaceChanged: Bool
    ) {
        lastSnapshot = snapshot
        sidebarModel.workspace = snapshot
        applyPanelLayout(snapshot: snapshot)

        let dev = snapshot.develop
        if let err = dev.error, !err.isEmpty {
            overlayView.setStatusBadge("Could not open photo: \(err)")
        } else if dev.renderFailed && !dev.loading {
            overlayView.setStatusBadge("Preview render failed")
        } else {
            overlayView.setStatusBadge(dev.loading ? "Loading…" : nil)
        }
        viewportView.setHdrMasterDue(dev.hdrMasterDue)

        // Floating Minimap overlay when zoomed in (`egui` has no Navigator panel)
        let thumb = dev.photoId.flatMap { runtime.thumbnailImage(for: $0) }
        overlayView.setMinimap(
            visible: dev.zoomOn,
            thumbnail: thumb,
            zoomLevel: dev.zoomLevel,
            panX: dev.panX,
            panY: dev.panY
        )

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
