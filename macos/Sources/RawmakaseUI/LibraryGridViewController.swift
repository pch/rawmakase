import AppKit
import RawmakaseCore
import RawmakaseViewport
import SwiftUI

private let photoItemIdentifier = NSUserInterfaceItemIdentifier("RAWmakase.LibraryPhotoItem")

@MainActor
public final class LibraryPhotoItem: NSCollectionViewItem {
    public private(set) var photoId: Int64 = 0

    private let cardView: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.cornerRadius = DesignTokens.Radius.card
        v.layer?.borderWidth = 1
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let thumbWell: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.deep.cgColor
        v.layer?.cornerRadius = 5
        v.layer?.masksToBounds = true
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let thumbImageView: NSImageView = {
        let iv = NSImageView()
        iv.imageScaling = .scaleProportionallyUpOrDown
        iv.imageAlignment = .alignCenter
        iv.setContentHuggingPriority(.defaultLow, for: .horizontal)
        iv.setContentHuggingPriority(.defaultLow, for: .vertical)
        iv.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        iv.setContentCompressionResistancePriority(.defaultLow, for: .vertical)
        iv.translatesAutoresizingMaskIntoConstraints = false
        return iv
    }()

    private let flagBadge: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.cornerRadius = 4
        v.translatesAutoresizingMaskIntoConstraints = false
        v.isHidden = true
        return v
    }()

    private let stackBadge: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.smallReadout
        l.textColor = DesignTokens.Tone.bright
        l.backgroundColor = DesignTokens.Tone.deep.withAlphaComponent(0.82)
        l.drawsBackground = true
        l.alignment = .center
        l.wantsLayer = true
        l.layer?.cornerRadius = 4
        l.layer?.masksToBounds = true
        l.translatesAutoresizingMaskIntoConstraints = false
        l.isHidden = true
        return l
    }()

    private let copyBadge: NSTextField = {
        let l = NSTextField(labelWithString: "VC")
        l.font = NSFont.systemFont(ofSize: 9, weight: .semibold)
        l.textColor = DesignTokens.Tone.bright
        l.backgroundColor = DesignTokens.accent.withAlphaComponent(0.92)
        l.drawsBackground = true
        l.alignment = .center
        l.wantsLayer = true
        l.layer?.cornerRadius = 3
        l.layer?.masksToBounds = true
        l.translatesAutoresizingMaskIntoConstraints = false
        l.isHidden = true
        return l
    }()

    private let colorLabelBar: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.cornerRadius = 1.5
        v.translatesAutoresizingMaskIntoConstraints = false
        v.isHidden = true
        return v
    }()

    private let nameLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.caption
        l.textColor = DesignTokens.Tone.text
        l.lineBreakMode = .byTruncatingMiddle
        l.setContentCompressionResistancePriority(.required, for: .vertical)
        l.setContentHuggingPriority(.required, for: .vertical)
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let detailsLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.micro
        l.textColor = DesignTokens.Tone.muted
        l.lineBreakMode = .byTruncatingTail
        l.translatesAutoresizingMaskIntoConstraints = false
        l.isHidden = true
        return l
    }()

    private let metaLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.micro
        l.textColor = DesignTokens.warning
        l.alignment = .right
        l.setContentHuggingPriority(.required, for: .horizontal)
        l.setContentCompressionResistancePriority(.required, for: .horizontal)
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private var thumbBottomConstraint: NSLayoutConstraint?
    private var rowSelected = false
    private var rowActive = false
    public var onSelectClick: ((Int64, Bool, Bool) -> Void)?
    public var onDoubleClick: ((Int64) -> Void)?
    public var onContextMenuAction: ((Int64, ContextAction) -> Void)?

    public enum ContextAction {
        case openDevelop
        case rating(Int)
        case flag(Int)
        case label(String)
        case stack(String)
        case revealInFinder
        case removeFromCatalog
    }

    public override func loadView() {
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 220, height: 196))
        root.wantsLayer = true
        self.view = root

        root.addSubview(cardView)
        cardView.addSubview(thumbWell)
        thumbWell.addSubview(thumbImageView)
        thumbWell.addSubview(flagBadge)
        thumbWell.addSubview(stackBadge)
        thumbWell.addSubview(copyBadge)
        cardView.addSubview(colorLabelBar)
        cardView.addSubview(nameLabel)
        cardView.addSubview(detailsLabel)
        cardView.addSubview(metaLabel)

        let thumbBottom = thumbWell.bottomAnchor.constraint(equalTo: nameLabel.topAnchor, constant: -6)
        self.thumbBottomConstraint = thumbBottom

        NSLayoutConstraint.activate([
            cardView.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            cardView.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            cardView.topAnchor.constraint(equalTo: root.topAnchor),
            cardView.bottomAnchor.constraint(equalTo: root.bottomAnchor),

            thumbWell.leadingAnchor.constraint(equalTo: cardView.leadingAnchor, constant: 6),
            thumbWell.trailingAnchor.constraint(equalTo: cardView.trailingAnchor, constant: -6),
            thumbWell.topAnchor.constraint(equalTo: cardView.topAnchor, constant: 6),
            thumbBottom,

            thumbImageView.leadingAnchor.constraint(equalTo: thumbWell.leadingAnchor),
            thumbImageView.trailingAnchor.constraint(equalTo: thumbWell.trailingAnchor),
            thumbImageView.topAnchor.constraint(equalTo: thumbWell.topAnchor),
            thumbImageView.bottomAnchor.constraint(equalTo: thumbWell.bottomAnchor),

            flagBadge.leadingAnchor.constraint(equalTo: thumbWell.leadingAnchor, constant: 6),
            flagBadge.topAnchor.constraint(equalTo: thumbWell.topAnchor, constant: 6),
            flagBadge.widthAnchor.constraint(equalToConstant: 8),
            flagBadge.heightAnchor.constraint(equalToConstant: 8),

            stackBadge.trailingAnchor.constraint(equalTo: thumbWell.trailingAnchor, constant: -6),
            stackBadge.topAnchor.constraint(equalTo: thumbWell.topAnchor, constant: 6),
            stackBadge.widthAnchor.constraint(greaterThanOrEqualToConstant: 20),
            stackBadge.heightAnchor.constraint(equalToConstant: 16),

            copyBadge.leadingAnchor.constraint(equalTo: thumbWell.leadingAnchor, constant: 6),
            copyBadge.bottomAnchor.constraint(equalTo: thumbWell.bottomAnchor, constant: -6),
            copyBadge.widthAnchor.constraint(equalToConstant: 22),
            copyBadge.heightAnchor.constraint(equalToConstant: 14),

            nameLabel.leadingAnchor.constraint(equalTo: cardView.leadingAnchor, constant: 8),
            nameLabel.trailingAnchor.constraint(lessThanOrEqualTo: metaLabel.leadingAnchor, constant: -6),
            nameLabel.bottomAnchor.constraint(equalTo: detailsLabel.topAnchor, constant: -1),
            nameLabel.heightAnchor.constraint(equalToConstant: 15),

            metaLabel.trailingAnchor.constraint(equalTo: cardView.trailingAnchor, constant: -8),
            metaLabel.centerYAnchor.constraint(equalTo: nameLabel.centerYAnchor),

            detailsLabel.leadingAnchor.constraint(equalTo: cardView.leadingAnchor, constant: 8),
            detailsLabel.trailingAnchor.constraint(equalTo: cardView.trailingAnchor, constant: -8),
            detailsLabel.bottomAnchor.constraint(equalTo: colorLabelBar.topAnchor, constant: -3),

            colorLabelBar.leadingAnchor.constraint(equalTo: cardView.leadingAnchor, constant: 8),
            colorLabelBar.trailingAnchor.constraint(equalTo: cardView.trailingAnchor, constant: -8),
            colorLabelBar.bottomAnchor.constraint(equalTo: cardView.bottomAnchor, constant: -4),
            colorLabelBar.heightAnchor.constraint(equalToConstant: 3),
        ])

        updateHighlight()
    }

    public override var isSelected: Bool {
        didSet { updateHighlight() }
    }

    public var isShowingSelectedHighlight: Bool {
        isSelected || rowSelected || rowActive
    }

    public private(set) var displayedThumbnailCGImage: CGImage?

    public func configure(
        row: LibraryPhotoRow,
        thumbnail: CGImage?,
        selected: Bool,
        active: Bool = false,
        cellStyle: UInt8 = 0
    ) {
        photoId = row.id
        rowSelected = selected || row.selected
        rowActive = active || row.active
        displayedThumbnailCGImage = thumbnail

        let isMinimal = (cellStyle == 2)
        let isExpanded = (cellStyle == 1)

        nameLabel.isHidden = isMinimal
        metaLabel.isHidden = isMinimal
        detailsLabel.isHidden = !isExpanded || row.cellDetails.isEmpty
        detailsLabel.stringValue = row.cellDetails

        if !row.copyName.isEmpty {
            nameLabel.stringValue = "\(row.fileName) (\(row.copyName))"
        } else {
            nameLabel.stringValue = row.fileName
        }

        if row.rating > 0 {
            metaLabel.stringValue = String(repeating: "★", count: Int(min(row.rating, 5)))
            metaLabel.textColor = DesignTokens.warning
        } else {
            metaLabel.stringValue = ""
        }

        if row.flag > 0 {
            flagBadge.isHidden = false
            flagBadge.layer?.backgroundColor = DesignTokens.Tone.bright.withAlphaComponent(0.95).cgColor
        } else if row.flag < 0 {
            flagBadge.isHidden = false
            flagBadge.layer?.backgroundColor = DesignTokens.danger.withAlphaComponent(0.95).cgColor
        } else {
            flagBadge.isHidden = true
        }

        if row.stackCount > 1 {
            stackBadge.isHidden = false
            stackBadge.stringValue = row.stackCollapsed ? " \(row.stackCount) " : " \(row.stackCount) ▾ "
        } else {
            stackBadge.isHidden = true
        }

        copyBadge.isHidden = !row.isVirtualCopy

        if let labelColor = DesignTokens.ColorLabel.nsColor(for: row.label) {
            colorLabelBar.isHidden = false
            colorLabelBar.layer?.backgroundColor = labelColor.cgColor
        } else {
            colorLabelBar.isHidden = true
        }

        thumbWell.alphaValue = row.flag < 0 ? 0.45 : (row.missing ? 0.65 : 1.0)
        if let cg = thumbnail {
            thumbImageView.image = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
        } else {
            thumbImageView.image = nil
        }

        view.setAccessibilityLabel(row.fileName)
        view.setAccessibilityIdentifier("library.cell.\(row.id)")
        updateHighlight()
    }

    public func updateSelection(selectedId: Int64?, selectedIds: Set<Int64> = []) {
        rowActive = (selectedId != nil && photoId == selectedId)
        rowSelected = rowActive || selectedIds.contains(photoId)
        updateHighlight()
    }

    public override func mouseDown(with event: NSEvent) {
        guard photoId > 0 else {
            super.mouseDown(with: event)
            return
        }
        if event.clickCount == 2 {
            onDoubleClick?(photoId)
            return
        }
        let shift = event.modifierFlags.contains(.shift)
        let cmd = event.modifierFlags.contains(.command)
        onSelectClick?(photoId, shift, cmd)
    }

    public override func rightMouseDown(with event: NSEvent) {
        guard photoId > 0 else {
            super.rightMouseDown(with: event)
            return
        }
        if !rowSelected {
            onSelectClick?(photoId, false, false)
        }
        let menu = NSMenu(title: "Photo")
        menu.addItem(makeItem("Open in Develop", action: #selector(ctxOpenDevelop)))
        menu.addItem(.separator())

        let ratingMenu = NSMenu(title: "Set Rating")
        for stars in 0...5 {
            let title = stars == 0 ? "None" : String(repeating: "★", count: stars)
            let it = NSMenuItem(title: title, action: #selector(ctxSetRating(_:)), keyEquivalent: "")
            it.target = self
            it.tag = stars
            ratingMenu.addItem(it)
        }
        let ratingParent = NSMenuItem(title: "Set Rating", action: nil, keyEquivalent: "")
        ratingParent.submenu = ratingMenu
        menu.addItem(ratingParent)

        let flagMenu = NSMenu(title: "Set Flag")
        for (title, val) in [("Pick", 1), ("Unflagged", 0), ("Reject", -1)] {
            let it = NSMenuItem(title: title, action: #selector(ctxSetFlag(_:)), keyEquivalent: "")
            it.target = self
            it.tag = val
            flagMenu.addItem(it)
        }
        let flagParent = NSMenuItem(title: "Set Flag", action: nil, keyEquivalent: "")
        flagParent.submenu = flagMenu
        menu.addItem(flagParent)

        let labelMenu = NSMenu(title: "Set Color Label")
        for (title, key) in [("Red", "red"), ("Yellow", "yellow"), ("Green", "green"), ("Blue", "blue"), ("Purple", "purple"), ("None", "none")] {
            let it = NSMenuItem(title: title, action: #selector(ctxSetLabel(_:)), keyEquivalent: "")
            it.target = self
            it.representedObject = key
            labelMenu.addItem(it)
        }
        let labelParent = NSMenuItem(title: "Set Color Label", action: nil, keyEquivalent: "")
        labelParent.submenu = labelMenu
        menu.addItem(labelParent)

        menu.addItem(.separator())
        let stackMenu = NSMenu(title: "Stacking")
        for (title, act) in [("Group into Stack", "group"), ("Unstack", "unstack"), ("Toggle Stack", "toggle")] {
            let it = NSMenuItem(title: title, action: #selector(ctxStack(_:)), keyEquivalent: "")
            it.target = self
            it.representedObject = act
            stackMenu.addItem(it)
        }
        let stackParent = NSMenuItem(title: "Stacking", action: nil, keyEquivalent: "")
        stackParent.submenu = stackMenu
        menu.addItem(stackParent)

        menu.addItem(.separator())
        menu.addItem(makeItem("Show in Finder", action: #selector(ctxReveal)))
        menu.addItem(makeItem("Remove from Catalog", action: #selector(ctxRemove)))

        NSMenu.popUpContextMenu(menu, with: event, for: view)
    }

    private func makeItem(_ title: String, action: Selector) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
        item.target = self
        return item
    }

    @objc private func ctxOpenDevelop() { onContextMenuAction?(photoId, .openDevelop) }
    @objc private func ctxSetRating(_ sender: NSMenuItem) { onContextMenuAction?(photoId, .rating(sender.tag)) }
    @objc private func ctxSetFlag(_ sender: NSMenuItem) { onContextMenuAction?(photoId, .flag(sender.tag)) }
    @objc private func ctxSetLabel(_ sender: NSMenuItem) {
        if let key = sender.representedObject as? String {
            onContextMenuAction?(photoId, .label(key))
        }
    }
    @objc private func ctxStack(_ sender: NSMenuItem) {
        if let act = sender.representedObject as? String {
            onContextMenuAction?(photoId, .stack(act))
        }
    }
    @objc private func ctxReveal() { onContextMenuAction?(photoId, .revealInFinder) }
    @objc private func ctxRemove() { onContextMenuAction?(photoId, .removeFromCatalog) }

    private func updateHighlight() {
        let active = rowActive
        let selected = isSelected || rowSelected
        if active {
            cardView.layer?.backgroundColor = DesignTokens.Tone.field.cgColor
            cardView.layer?.borderColor = DesignTokens.accentHover.cgColor
            cardView.layer?.borderWidth = 2
        } else if selected {
            cardView.layer?.backgroundColor = DesignTokens.Tone.raised.cgColor
            cardView.layer?.borderColor = DesignTokens.Tone.outlineStrong.cgColor
            cardView.layer?.borderWidth = 1.5
        } else {
            cardView.layer?.backgroundColor = DesignTokens.Tone.card.cgColor
            cardView.layer?.borderColor = DesignTokens.Tone.outline.cgColor
            cardView.layer?.borderWidth = 1
        }
    }
}

/// Complete native macOS Library workspace: collapsible Left Sidebar
/// (Catalog/Folders/Collections), Top Filter Bar + Metadata Facets, Multi-View
/// Stage (Grid `G`, Loupe `E` sharing `DevelopViewportNSView`, Compare `C`,
/// Survey `N`), collapsible Bottom Filmstrip (`F6`), and collapsible Right
/// Metadata & Photo Info inspector (`F8`).
@MainActor
public final class LibraryGridViewController: NSViewController,
    NSCollectionViewDataSource,
    NSCollectionViewDelegate
{
    private let runtime: AppRuntime
    private static let pageSize = 128
    private static let demandOverscan = 32

    public let sidebarModel = LibrarySidebarModel()
    private var totalCount: Int = 0
    private var loadedCatalogKey: String?
    private var loadedVisibleCount: Int = -1
    private var loadedCellStyle: UInt8 = 0
    private var currentSelectedId: Int64?
    private var currentSelectedIds: Set<Int64> = []
    private var cachedRows: [Int: LibraryPhotoRow] = [:]
    private var lastDemandedIds: [Int64] = []
    nonisolated(unsafe) private var scrollObserver: NSObjectProtocol?
    private var stageRevision: UInt64 = 0
    private var activeLibraryView: String = "grid"

    public var demandedPhotoIds: [Int64] {
        lastDemandedIds
    }

    public let sidebarView = NSView()
    public let metadataPanelView = NSView()
    private let leftDivider = NSView()
    private let rightDivider = NSView()
    private var leftWidthConstraint: NSLayoutConstraint?
    private var rightWidthConstraint: NSLayoutConstraint?
    private var filmstripHeightConstraint: NSLayoutConstraint?

    private var sidebarHosting: NSHostingView<LibrarySidebarView>?
    private var filterBarHosting: NSHostingView<LibraryFilterBarView>?
    private var metadataHosting: NSHostingView<LibraryMetadataPanelView>?
    private var compareHosting: NSHostingView<LibraryCompareStageView>?
    private var surveyHosting: NSHostingView<LibrarySurveyStageView>?

    public let collectionView = NSCollectionView()
    private let scrollView = NSScrollView()
    public let loupeContainer = NSView()
    private let emptyStateView = NSView()
    private let emptyTitleLabel = NSTextField(labelWithString: "No photographs in this catalog yet")
    private let emptySubtitleLabel = NSTextField(labelWithString: "Add a folder of RAW or image files to begin organizing and developing.")
    private let emptyActionButton = StudioButton(title: "Add Folder…", style: .primary)
    private var emptyIsFilterState = false

    public let filmstripController: FilmstripViewController

    private let statusBar: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.bar.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let statusLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.caption
        l.textColor = DesignTokens.Tone.secondary
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    public init(runtime: AppRuntime) {
        self.runtime = runtime
        self.filmstripController = FilmstripViewController(runtime: runtime, opensInDevelopOnClick: false)
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    deinit {
        if let scrollObserver {
            NotificationCenter.default.removeObserver(scrollObserver)
        }
    }

    public override func loadView() {
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 1280, height: 760))
        root.wantsLayer = true
        root.layer?.backgroundColor = DesignTokens.Tone.well.cgColor
        self.view = root

        // Left collapsible sidebar
        sidebarView.wantsLayer = true
        sidebarView.layer?.backgroundColor = DesignTokens.Tone.window.cgColor
        sidebarView.translatesAutoresizingMaskIntoConstraints = false
        let sidebarHost = NSHostingView(rootView: LibrarySidebarView(runtime: runtime, model: sidebarModel))
        sidebarHost.translatesAutoresizingMaskIntoConstraints = false
        sidebarView.addSubview(sidebarHost)
        pinEdges(sidebarHost, to: sidebarView)
        sidebarHosting = sidebarHost

        leftDivider.wantsLayer = true
        leftDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        leftDivider.translatesAutoresizingMaskIntoConstraints = false

        // Right collapsible metadata inspector
        metadataPanelView.wantsLayer = true
        metadataPanelView.layer?.backgroundColor = DesignTokens.Tone.panel.cgColor
        metadataPanelView.translatesAutoresizingMaskIntoConstraints = false
        let metaHost = NSHostingView(rootView: LibraryMetadataPanelView(runtime: runtime, model: sidebarModel))
        metaHost.translatesAutoresizingMaskIntoConstraints = false
        metadataPanelView.addSubview(metaHost)
        pinEdges(metaHost, to: metadataPanelView)
        metadataHosting = metaHost

        rightDivider.wantsLayer = true
        rightDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        rightDivider.translatesAutoresizingMaskIntoConstraints = false

        // Center column
        let centerColumn = NSView()
        centerColumn.translatesAutoresizingMaskIntoConstraints = false

        let filterHost = NSHostingView(rootView: LibraryFilterBarView(runtime: runtime, model: sidebarModel))
        filterHost.translatesAutoresizingMaskIntoConstraints = false
        filterHost.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        filterBarHosting = filterHost

        // Stage container holding Grid, Empty State, Loupe, Compare, and Survey
        let stageContainer = NSView()
        stageContainer.wantsLayer = true
        stageContainer.layer?.backgroundColor = DesignTokens.Tone.well.cgColor
        stageContainer.translatesAutoresizingMaskIntoConstraints = false

        // Grid NSCollectionView
        collectionView.collectionViewLayout = makeGridLayout()
        collectionView.register(LibraryPhotoItem.self, forItemWithIdentifier: photoItemIdentifier)
        collectionView.dataSource = self
        collectionView.delegate = self
        collectionView.isSelectable = false
        collectionView.backgroundColors = [DesignTokens.Tone.well]
        collectionView.setAccessibilityIdentifier("library.grid")

        scrollView.documentView = collectionView
        scrollView.drawsBackground = true
        scrollView.backgroundColor = DesignTokens.Tone.well
        scrollView.hasVerticalScroller = true
        scrollView.autohidesScrollers = true
        scrollView.translatesAutoresizingMaskIntoConstraints = false
        scrollView.contentView.postsBoundsChangedNotifications = true
        scrollObserver = NotificationCenter.default.addObserver(
            forName: NSView.boundsDidChangeNotification,
            object: scrollView.contentView,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.updateVisibleDemand()
            }
        }

        // Empty state placeholder
        setupEmptyState()

        // Loupe container (hosts shared DevelopViewportNSView when Library Loupe is active)
        loupeContainer.wantsLayer = true
        loupeContainer.layer?.backgroundColor = DesignTokens.Tone.deep.cgColor
        loupeContainer.translatesAutoresizingMaskIntoConstraints = false
        loupeContainer.isHidden = true

        let cmpHost = NSHostingView(rootView: LibraryCompareStageView(runtime: runtime, model: sidebarModel, revision: 0))
        cmpHost.translatesAutoresizingMaskIntoConstraints = false
        cmpHost.isHidden = true
        compareHosting = cmpHost

        let survHost = NSHostingView(rootView: LibrarySurveyStageView(runtime: runtime, model: sidebarModel, revision: 0))
        survHost.translatesAutoresizingMaskIntoConstraints = false
        survHost.isHidden = true
        surveyHosting = survHost

        for sub in [scrollView, emptyStateView, loupeContainer, cmpHost, survHost] {
            stageContainer.addSubview(sub)
            pinEdges(sub, to: stageContainer)
        }

        // Filmstrip
        let filmstripView = filmstripController.view
        filmstripView.translatesAutoresizingMaskIntoConstraints = false

        // Status bar
        let statusDivider = NSView()
        statusDivider.wantsLayer = true
        statusDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        statusDivider.translatesAutoresizingMaskIntoConstraints = false
        statusBar.addSubview(statusDivider)
        statusBar.addSubview(statusLabel)

        centerColumn.addSubview(filterHost)
        centerColumn.addSubview(stageContainer)
        centerColumn.addSubview(filmstripView)
        centerColumn.addSubview(statusBar)

        root.addSubview(sidebarView)
        root.addSubview(leftDivider)
        root.addSubview(centerColumn)
        root.addSubview(rightDivider)
        root.addSubview(metadataPanelView)

        let leftW = sidebarView.widthAnchor.constraint(equalToConstant: 232)
        leftW.priority = .init(999)
        let rightW = metadataPanelView.widthAnchor.constraint(equalToConstant: 268)
        rightW.priority = .init(999)
        let filmH = filmstripView.heightAnchor.constraint(equalToConstant: 0)
        filmH.priority = .init(999)
        self.leftWidthConstraint = leftW
        self.rightWidthConstraint = rightW
        self.filmstripHeightConstraint = filmH

        NSLayoutConstraint.activate([
            sidebarView.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            sidebarView.topAnchor.constraint(equalTo: root.topAnchor),
            sidebarView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            leftW,

            leftDivider.leadingAnchor.constraint(equalTo: sidebarView.trailingAnchor),
            leftDivider.topAnchor.constraint(equalTo: root.topAnchor),
            leftDivider.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            leftDivider.widthAnchor.constraint(equalToConstant: 1),

            centerColumn.leadingAnchor.constraint(equalTo: leftDivider.trailingAnchor),
            centerColumn.trailingAnchor.constraint(equalTo: rightDivider.leadingAnchor),
            centerColumn.topAnchor.constraint(equalTo: root.topAnchor),
            centerColumn.bottomAnchor.constraint(equalTo: root.bottomAnchor),

            rightDivider.trailingAnchor.constraint(equalTo: metadataPanelView.leadingAnchor),
            rightDivider.topAnchor.constraint(equalTo: root.topAnchor),
            rightDivider.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            rightDivider.widthAnchor.constraint(equalToConstant: 1),

            metadataPanelView.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            metadataPanelView.topAnchor.constraint(equalTo: root.topAnchor),
            metadataPanelView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            rightW,

            filterHost.leadingAnchor.constraint(equalTo: centerColumn.leadingAnchor),
            filterHost.trailingAnchor.constraint(equalTo: centerColumn.trailingAnchor),
            filterHost.topAnchor.constraint(equalTo: centerColumn.topAnchor),

            stageContainer.leadingAnchor.constraint(equalTo: centerColumn.leadingAnchor),
            stageContainer.trailingAnchor.constraint(equalTo: centerColumn.trailingAnchor),
            stageContainer.topAnchor.constraint(equalTo: filterHost.bottomAnchor),
            stageContainer.bottomAnchor.constraint(equalTo: filmstripView.topAnchor),

            filmstripView.leadingAnchor.constraint(equalTo: centerColumn.leadingAnchor),
            filmstripView.trailingAnchor.constraint(equalTo: centerColumn.trailingAnchor),
            filmstripView.bottomAnchor.constraint(equalTo: statusBar.topAnchor),
            filmH,

            statusBar.leadingAnchor.constraint(equalTo: centerColumn.leadingAnchor),
            statusBar.trailingAnchor.constraint(equalTo: centerColumn.trailingAnchor),
            statusBar.bottomAnchor.constraint(equalTo: centerColumn.bottomAnchor),
            statusBar.heightAnchor.constraint(equalToConstant: 26),

            statusDivider.leadingAnchor.constraint(equalTo: statusBar.leadingAnchor),
            statusDivider.trailingAnchor.constraint(equalTo: statusBar.trailingAnchor),
            statusDivider.topAnchor.constraint(equalTo: statusBar.topAnchor),
            statusDivider.heightAnchor.constraint(equalToConstant: 1),

            statusLabel.leadingAnchor.constraint(equalTo: statusBar.leadingAnchor, constant: 12),
            statusLabel.trailingAnchor.constraint(equalTo: statusBar.trailingAnchor, constant: -12),
            statusLabel.centerYAnchor.constraint(equalTo: statusBar.centerYAnchor),
        ])
    }

    private func setupEmptyState() {
        emptyStateView.wantsLayer = true
        emptyStateView.layer?.backgroundColor = DesignTokens.Tone.well.cgColor
        emptyStateView.translatesAutoresizingMaskIntoConstraints = false
        emptyStateView.isHidden = true

        let icon = NSImageView()
        let symCfg = NSImage.SymbolConfiguration(pointSize: 32, weight: .light)
        icon.image = NSImage(systemSymbolName: "photo.stack", accessibilityDescription: nil)?
            .withSymbolConfiguration(symCfg)
        icon.contentTintColor = DesignTokens.Tone.muted
        icon.translatesAutoresizingMaskIntoConstraints = false

        emptyTitleLabel.font = DesignTokens.Font.title
        emptyTitleLabel.textColor = DesignTokens.Tone.strong
        emptyTitleLabel.alignment = .center
        emptyTitleLabel.translatesAutoresizingMaskIntoConstraints = false

        emptySubtitleLabel.font = DesignTokens.Font.body
        emptySubtitleLabel.textColor = DesignTokens.Tone.secondary
        emptySubtitleLabel.alignment = .center
        emptySubtitleLabel.translatesAutoresizingMaskIntoConstraints = false

        emptyActionButton.target = self
        emptyActionButton.action = #selector(handleEmptyAction)
        emptyActionButton.setAccessibilityIdentifier("library.empty.action")

        let stack = NSStackView(views: [icon, emptyTitleLabel, emptySubtitleLabel, emptyActionButton])
        stack.orientation = .vertical
        stack.alignment = .centerX
        stack.spacing = 10
        stack.setCustomSpacing(16, after: emptySubtitleLabel)
        stack.translatesAutoresizingMaskIntoConstraints = false

        emptyStateView.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: emptyStateView.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: emptyStateView.centerYAnchor, constant: -16),
            emptyActionButton.heightAnchor.constraint(equalToConstant: 30),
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

    private func makeGridLayout() -> NSCollectionViewLayout {
        NSCollectionViewCompositionalLayout { _, env in
            let width = max(env.container.effectiveContentSize.width, 320)
            let cols = max(2, min(6, Int((width - 24) / 210)))
            let itemSize = NSCollectionLayoutSize(
                widthDimension: .fractionalWidth(1.0 / CGFloat(cols)),
                heightDimension: .fractionalHeight(1.0)
            )
            let item = NSCollectionLayoutItem(layoutSize: itemSize)
            item.contentInsets = NSDirectionalEdgeInsets(top: 5, leading: 5, bottom: 5, trailing: 5)

            let groupSize = NSCollectionLayoutSize(
                widthDimension: .fractionalWidth(1.0),
                heightDimension: .absolute(192)
            )
            let group = NSCollectionLayoutGroup.horizontal(
                layoutSize: groupSize,
                subitem: item,
                count: cols
            )
            let section = NSCollectionLayoutSection(group: group)
            section.contentInsets = NSDirectionalEdgeInsets(top: 10, leading: 10, bottom: 10, trailing: 10)
            return section
        }
    }

    public func reload(
        snapshot: WorkspaceSnapshot,
        thumbsOnly: Bool = false,
        sidebarChanged: Bool = true
    ) {
        currentSelectedId = snapshot.selectedPhotoId
        activeLibraryView = snapshot.libraryView

        // Update collapsible panels from AppCore WorkspacePanels (`Tab`, `F6`–`F8`).
        leftWidthConstraint?.constant = snapshot.panelsLeft ? 232 : 0
        sidebarView.isHidden = !snapshot.panelsLeft
        leftDivider.isHidden = !snapshot.panelsLeft

        rightWidthConstraint?.constant = snapshot.panelsRight ? 268 : 0
        metadataPanelView.isHidden = !snapshot.panelsRight
        rightDivider.isHidden = !snapshot.panelsRight

        let showFilmstrip = snapshot.panelsFilmstrip && (snapshot.libraryView != "grid")
        filmstripHeightConstraint?.constant = showFilmstrip ? 84 : 0
        filmstripController.view.isHidden = !showFilmstrip
        filmstripController.reload(snapshot: snapshot, thumbsOnly: thumbsOnly)

        if sidebarChanged || sidebarModel.snapshot == nil {
            if let side = runtime.fetchLibrarySidebar() {
                sidebarModel.snapshot = side
                currentSelectedIds = Set(side.selectedIds)
            }
        }

        let selCount = snapshot.selectedCount
        let selectedText = selCount > 0 ? "  ·  \(selCount) selected  ·  Double-click or press Return to Develop" : ""
        let sourceText = sidebarModel.snapshot?.activeSourceName ?? "All Photographs"
        statusLabel.stringValue = "\(sourceText)  ·  \(snapshot.visibleCount) of \(snapshot.totalCount) photographs\(selectedText)"

        // Switch active stage view
        let isGrid = (snapshot.libraryView == "grid")
        let isLoupe = (snapshot.libraryView == "loupe")
        let isCompare = (snapshot.libraryView == "compare")
        let isSurvey = (snapshot.libraryView == "survey")

        loupeContainer.isHidden = !isLoupe
        compareHosting?.isHidden = !isCompare
        surveyHosting?.isHidden = !isSurvey

        if isCompare || isSurvey {
            stageRevision &+= 1
            compareHosting?.rootView = LibraryCompareStageView(runtime: runtime, model: sidebarModel, revision: stageRevision)
            surveyHosting?.rootView = LibrarySurveyStageView(runtime: runtime, model: sidebarModel, revision: stageRevision)
        }

        if thumbsOnly {
            if isGrid {
                refreshVisibleThumbnails()
            }
            return
        }

        let nextCatalogKey = "\(snapshot.catalogPath ?? "")#\(snapshot.catalogGeneration)#\(sidebarModel.snapshot?.activeSource ?? "")#\(sidebarModel.snapshot?.filters.activeCount ?? 0)#\(sidebarModel.snapshot?.filters.sort ?? "")#\(sidebarModel.snapshot?.filters.reverse ?? false)"
        let nextTotal = Int(runtime.libraryVisibleCount())

        if isGrid {
            let showEmpty = (nextTotal == 0)
            scrollView.isHidden = showEmpty
            emptyStateView.isHidden = !showEmpty
            if showEmpty {
                let hasFilters = (sidebarModel.snapshot?.filters.activeCount ?? 0) > 0 || snapshot.totalCount > 0
                emptyIsFilterState = hasFilters
                emptyTitleLabel.stringValue = hasFilters
                    ? "No photographs match the current filter"
                    : "No photographs in this catalog yet"
                emptySubtitleLabel.stringValue = hasFilters
                    ? "Adjust or clear the filter bar to view all photographs in this source."
                    : "Add a folder of RAW or image files to begin organizing and developing."
                emptyActionButton.title = hasFilters ? "Clear Filters" : "Add Folder…"
            }
        } else {
            scrollView.isHidden = true
            emptyStateView.isHidden = true
        }

        if loadedCatalogKey == nextCatalogKey,
           loadedVisibleCount == nextTotal,
           totalCount == nextTotal,
           loadedCellStyle == snapshot.cellStyle
        {
            syncSelection(selectedId: snapshot.selectedPhotoId, selectedIds: currentSelectedIds)
            refreshVisibleThumbnails()
            if isGrid {
                updateVisibleDemand()
            }
            return
        }

        loadedCatalogKey = nextCatalogKey
        loadedVisibleCount = nextTotal
        loadedCellStyle = snapshot.cellStyle
        totalCount = nextTotal
        cachedRows.removeAll(keepingCapacity: true)
        lastDemandedIds.removeAll(keepingCapacity: true)

        collectionView.reloadData()
        if isViewLoaded {
            view.layoutSubtreeIfNeeded()
        }
        collectionView.layoutSubtreeIfNeeded()
        if isGrid {
            updateVisibleDemand()
        }
        syncSelection(selectedId: snapshot.selectedPhotoId, selectedIds: currentSelectedIds)
    }

    private func syncSelection(selectedId: Int64?, selectedIds: Set<Int64>) {
        currentSelectedId = selectedId
        currentSelectedIds = selectedIds
        for item in collectionView.visibleItems() {
            if let photoItem = item as? LibraryPhotoItem {
                photoItem.updateSelection(selectedId: selectedId, selectedIds: selectedIds)
            }
        }
    }

    private func ensureRowLoaded(at index: Int) -> LibraryPhotoRow? {
        guard index >= 0 && index < totalCount else { return nil }
        if let cached = cachedRows[index] {
            return cached
        }
        let pageStart = (index / Self.pageSize) * Self.pageSize
        let count = min(Self.pageSize, totalCount - pageStart)
        guard count > 0 else { return nil }
        let range = runtime.fetchLibraryRange(offset: UInt64(pageStart), limit: UInt64(count))
        for (i, row) in range.items.enumerated() {
            cachedRows[pageStart + i] = row
        }
        return cachedRows[index]
    }

    private func refreshVisibleThumbnails() {
        for item in collectionView.visibleItems() {
            guard let photoItem = item as? LibraryPhotoItem,
                  let indexPath = collectionView.indexPath(for: photoItem),
                  let row = ensureRowLoaded(at: indexPath.item)
            else { continue }
            let thumb = runtime.thumbnailImage(for: row.id)
            photoItem.configure(
                row: row,
                thumbnail: thumb,
                selected: currentSelectedIds.contains(row.id) || row.selected,
                active: row.id == currentSelectedId,
                cellStyle: loadedCellStyle
            )
        }
    }

    private func visibleItemIndices() -> [Int] {
        let realized = collectionView.indexPathsForVisibleItems().map(\.item)
        if !realized.isEmpty {
            return realized
        }
        let visible = collectionView.visibleRect
        guard !visible.isEmpty,
              let layout = collectionView.collectionViewLayout
        else {
            return []
        }
        return layout
            .layoutAttributesForElements(in: visible)
            .compactMap { $0.indexPath?.item }
            .filter { $0 >= 0 && $0 < totalCount }
    }

    private func updateVisibleDemand() {
        guard totalCount > 0 else { return }
        let visibleIndices = visibleItemIndices()
        let lower: Int
        let upper: Int
        if let minIdx = visibleIndices.min(), let maxIdx = visibleIndices.max() {
            lower = max(0, minIdx - Self.demandOverscan)
            upper = min(totalCount - 1, maxIdx + Self.demandOverscan)
        } else {
            lower = 0
            upper = min(totalCount - 1, Self.demandOverscan * 2 - 1)
        }
        var ids: [Int64] = []
        ids.reserveCapacity(upper - lower + 1)
        for idx in lower...upper {
            if let row = ensureRowLoaded(at: idx) {
                ids.append(row.id)
            }
        }
        if ids != lastDemandedIds {
            lastDemandedIds = ids
            runtime.setGridDemand(photoIds: ids, targetEdgePx: 384)
        }
    }

    // MARK: - NSCollectionViewDataSource & Delegate

    public func collectionView(_ collectionView: NSCollectionView, numberOfItemsInSection section: Int) -> Int {
        totalCount
    }

    public func collectionView(
        _ collectionView: NSCollectionView,
        itemForRepresentedObjectAt indexPath: IndexPath
    ) -> NSCollectionViewItem {
        let item = collectionView.makeItem(withIdentifier: photoItemIdentifier, for: indexPath)
        guard let photoItem = item as? LibraryPhotoItem,
              let row = ensureRowLoaded(at: indexPath.item)
        else {
            return item
        }
        let thumb = runtime.thumbnailImage(for: row.id)
        photoItem.configure(
            row: row,
            thumbnail: thumb,
            selected: currentSelectedIds.contains(row.id) || row.selected,
            active: row.id == currentSelectedId,
            cellStyle: loadedCellStyle
        )
        photoItem.onSelectClick = { [weak self] id, shift, cmd in
            self?.runtime.dispatchCommand([
                "type": "click_photo",
                "photo_id": id,
                "shift": shift,
                "command": cmd,
            ])
        }
        photoItem.onDoubleClick = { [weak self] id in
            self?.runtime.openDevelopPhoto(id)
        }
        photoItem.onContextMenuAction = { [weak self] id, action in
            self?.handleContextMenu(photoId: id, action: action)
        }
        return photoItem
    }

    private func handleContextMenu(photoId: Int64, action: LibraryPhotoItem.ContextAction) {
        switch action {
        case .openDevelop:
            runtime.openDevelopPhoto(photoId)
        case .rating(let r):
            runtime.dispatchCommand(["type": "set_rating", "rating": r])
        case .flag(let f):
            runtime.dispatchCommand(["type": "set_flag", "flag": f])
        case .label(let key):
            runtime.dispatchCommand(["type": "set_color_label", "label": key, "toggle": false])
        case .stack(let act):
            runtime.dispatchCommand(["type": "stack_action", "action": act])
        case .revealInFinder:
            runtime.dispatchCommand(["type": "reveal_in_finder", "photo_id": photoId])
        case .removeFromCatalog:
            let targets = currentSelectedIds.contains(photoId) ? Array(currentSelectedIds) : [photoId]
            runtime.dispatchCommand(["type": "remove_from_catalog", "photo_ids": targets])
        }
    }

    @objc private func handleEmptyAction() {
        if emptyIsFilterState {
            runtime.dispatchCommand(["type": "clear_filters"])
        } else {
            runtime.promptAddFolder()
        }
    }
}
