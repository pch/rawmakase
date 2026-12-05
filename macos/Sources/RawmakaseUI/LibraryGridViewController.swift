import AppKit
import RawmakaseCore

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

    private let flagBadge: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.bright.withAlphaComponent(0.9).cgColor
        v.layer?.cornerRadius = 4
        v.translatesAutoresizingMaskIntoConstraints = false
        v.isHidden = true
        return v
    }()

    private var rowSelected = false
    public var onDoubleClick: ((Int64) -> Void)?

    public override func loadView() {
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 220, height: 184))
        root.wantsLayer = true
        self.view = root

        root.addSubview(cardView)
        cardView.addSubview(thumbWell)
        thumbWell.addSubview(thumbImageView)
        thumbWell.addSubview(flagBadge)
        cardView.addSubview(nameLabel)
        cardView.addSubview(metaLabel)

        NSLayoutConstraint.activate([
            cardView.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            cardView.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            cardView.topAnchor.constraint(equalTo: root.topAnchor),
            cardView.bottomAnchor.constraint(equalTo: root.bottomAnchor),

            thumbWell.leadingAnchor.constraint(equalTo: cardView.leadingAnchor, constant: 6),
            thumbWell.trailingAnchor.constraint(equalTo: cardView.trailingAnchor, constant: -6),
            thumbWell.topAnchor.constraint(equalTo: cardView.topAnchor, constant: 6),
            thumbWell.bottomAnchor.constraint(equalTo: nameLabel.topAnchor, constant: -8),

            thumbImageView.leadingAnchor.constraint(equalTo: thumbWell.leadingAnchor),
            thumbImageView.trailingAnchor.constraint(equalTo: thumbWell.trailingAnchor),
            thumbImageView.topAnchor.constraint(equalTo: thumbWell.topAnchor),
            thumbImageView.bottomAnchor.constraint(equalTo: thumbWell.bottomAnchor),

            flagBadge.leadingAnchor.constraint(equalTo: thumbWell.leadingAnchor, constant: 6),
            flagBadge.topAnchor.constraint(equalTo: thumbWell.topAnchor, constant: 6),
            flagBadge.widthAnchor.constraint(equalToConstant: 8),
            flagBadge.heightAnchor.constraint(equalToConstant: 8),

            nameLabel.leadingAnchor.constraint(equalTo: cardView.leadingAnchor, constant: 8),
            nameLabel.trailingAnchor.constraint(lessThanOrEqualTo: metaLabel.leadingAnchor, constant: -6),
            nameLabel.bottomAnchor.constraint(equalTo: cardView.bottomAnchor, constant: -8),
            nameLabel.heightAnchor.constraint(equalToConstant: 15),

            metaLabel.trailingAnchor.constraint(equalTo: cardView.trailingAnchor, constant: -8),
            metaLabel.centerYAnchor.constraint(equalTo: nameLabel.centerYAnchor),
        ])

        updateHighlight()
    }

    public override var isSelected: Bool {
        didSet { updateHighlight() }
    }

    public var isShowingSelectedHighlight: Bool {
        isSelected || rowSelected
    }

    public private(set) var displayedThumbnailCGImage: CGImage?

    public func configure(row: LibraryPhotoRow, thumbnail: CGImage?, selected: Bool) {
        photoId = row.id
        rowSelected = selected
        displayedThumbnailCGImage = thumbnail
        nameLabel.stringValue = row.fileName
        if row.rating > 0 {
            metaLabel.stringValue = String(repeating: "★", count: Int(min(row.rating, 5)))
            metaLabel.textColor = DesignTokens.warning
        } else {
            metaLabel.stringValue = ""
        }
        flagBadge.isHidden = row.flag <= 0
        if let cg = thumbnail {
            thumbImageView.image = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
        } else {
            thumbImageView.image = nil
        }
        updateHighlight()
    }

    public func updateSelection(selectedId: Int64?) {
        rowSelected = (selectedId != nil && photoId == selectedId)
        updateHighlight()
    }

    public override func mouseDown(with event: NSEvent) {
        super.mouseDown(with: event)
        if event.clickCount == 2 && photoId > 0 {
            onDoubleClick?(photoId)
        }
    }

    private func updateHighlight() {
        let active = isSelected || rowSelected
        cardView.layer?.backgroundColor = (active ? DesignTokens.Tone.field : DesignTokens.Tone.card).cgColor
        cardView.layer?.borderColor = (active ? DesignTokens.accentHover : DesignTokens.Tone.outline).cgColor
        cardView.layer?.borderWidth = active ? 2 : 1
    }
}

/// Native Library workspace: dark catalog sidebar + windowed `NSCollectionView`
/// grid backed by `rm_library_fetch_range_json` and `PreviewSlot::Grid` demand.
@MainActor
public final class LibraryGridViewController: NSViewController,
    NSCollectionViewDataSource,
    NSCollectionViewDelegate
{
    private let runtime: AppRuntime
    private static let pageSize = 128
    private static let demandOverscan = 32
    private var totalCount: Int = 0
    private var loadedCatalogKey: String?
    private var loadedVisibleCount: Int = -1
    private var currentSelectedId: Int64?
    private var cachedRows: [Int: LibraryPhotoRow] = [:]
    private var lastDemandedIds: [Int64] = []
    private var scrollObserver: NSObjectProtocol?

    public var demandedPhotoIds: [Int64] {
        lastDemandedIds
    }

    public let sidebarView: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.window.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let catalogCaption: NSTextField = {
        let l = NSTextField(labelWithString: "CATALOG")
        l.font = DesignTokens.Font.micro
        l.textColor = DesignTokens.Tone.faint
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let catalogTitleLabel: NSTextField = {
        let l = NSTextField(labelWithString: "No Catalog")
        l.font = DesignTokens.Font.section
        l.textColor = DesignTokens.Tone.bright
        l.lineBreakMode = .byTruncatingTail
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let allPhotosRow: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.card.cgColor
        v.layer?.cornerRadius = DesignTokens.Radius.control
        v.layer?.borderWidth = 1
        v.layer?.borderColor = DesignTokens.Tone.outline.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let allPhotosLabel: NSTextField = {
        let l = NSTextField(labelWithString: "All Photographs")
        l.font = DesignTokens.Font.labelMedium
        l.textColor = DesignTokens.Tone.strong
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let allPhotosCountLabel: NSTextField = {
        let l = NSTextField(labelWithString: "0")
        l.font = DesignTokens.Font.smallReadout
        l.textColor = DesignTokens.Tone.secondary
        l.alignment = .right
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    public let addFolderButton: StudioButton
    public let openCatalogButton: StudioButton

    public let collectionView: NSCollectionView
    private let scrollView: NSScrollView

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
        self.addFolderButton = StudioButton(title: "Add Folder…", style: .primary)
        self.openCatalogButton = StudioButton(title: "Open Catalog…", style: .secondary)
        self.collectionView = NSCollectionView()
        self.scrollView = NSScrollView()
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public override func loadView() {
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 1200, height: 760))
        root.wantsLayer = true
        root.layer?.backgroundColor = DesignTokens.Tone.well.cgColor
        self.view = root

        let sidebarDivider = NSView()
        sidebarDivider.wantsLayer = true
        sidebarDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        sidebarDivider.translatesAutoresizingMaskIntoConstraints = false

        let statusDivider = NSView()
        statusDivider.wantsLayer = true
        statusDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        statusDivider.translatesAutoresizingMaskIntoConstraints = false

        addFolderButton.target = self
        addFolderButton.action = #selector(handleAddFolder)
        addFolderButton.setAccessibilityIdentifier("library.addFolder")

        openCatalogButton.target = self
        openCatalogButton.action = #selector(handleOpenCatalog)
        openCatalogButton.setAccessibilityIdentifier("library.openCatalog")

        let gridIcon = NSImageView()
        let iconCfg = NSImage.SymbolConfiguration(pointSize: 12, weight: .medium)
        gridIcon.image = NSImage(systemSymbolName: "photo.on.rectangle.angled", accessibilityDescription: nil)?
            .withSymbolConfiguration(iconCfg)
        gridIcon.contentTintColor = DesignTokens.Tone.soft
        gridIcon.translatesAutoresizingMaskIntoConstraints = false

        allPhotosRow.addSubview(gridIcon)
        allPhotosRow.addSubview(allPhotosLabel)
        allPhotosRow.addSubview(allPhotosCountLabel)

        sidebarView.addSubview(catalogCaption)
        sidebarView.addSubview(catalogTitleLabel)
        sidebarView.addSubview(allPhotosRow)
        sidebarView.addSubview(addFolderButton)
        sidebarView.addSubview(openCatalogButton)

        collectionView.collectionViewLayout = makeGridLayout()
        collectionView.register(LibraryPhotoItem.self, forItemWithIdentifier: photoItemIdentifier)
        collectionView.dataSource = self
        collectionView.delegate = self
        collectionView.isSelectable = true
        collectionView.allowsEmptySelection = false
        collectionView.allowsMultipleSelection = false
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

        statusBar.addSubview(statusDivider)
        statusBar.addSubview(statusLabel)

        root.addSubview(sidebarView)
        root.addSubview(sidebarDivider)
        root.addSubview(scrollView)
        root.addSubview(statusBar)

        NSLayoutConstraint.activate([
            sidebarView.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            sidebarView.topAnchor.constraint(equalTo: root.topAnchor),
            sidebarView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            sidebarView.widthAnchor.constraint(equalToConstant: 224),

            sidebarDivider.leadingAnchor.constraint(equalTo: sidebarView.trailingAnchor),
            sidebarDivider.topAnchor.constraint(equalTo: root.topAnchor),
            sidebarDivider.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            sidebarDivider.widthAnchor.constraint(equalToConstant: 1),

            catalogCaption.leadingAnchor.constraint(equalTo: sidebarView.leadingAnchor, constant: 16),
            catalogCaption.topAnchor.constraint(equalTo: sidebarView.topAnchor, constant: 16),

            catalogTitleLabel.leadingAnchor.constraint(equalTo: sidebarView.leadingAnchor, constant: 16),
            catalogTitleLabel.trailingAnchor.constraint(equalTo: sidebarView.trailingAnchor, constant: -16),
            catalogTitleLabel.topAnchor.constraint(equalTo: catalogCaption.bottomAnchor, constant: 4),

            allPhotosRow.leadingAnchor.constraint(equalTo: sidebarView.leadingAnchor, constant: 12),
            allPhotosRow.trailingAnchor.constraint(equalTo: sidebarView.trailingAnchor, constant: -12),
            allPhotosRow.topAnchor.constraint(equalTo: catalogTitleLabel.bottomAnchor, constant: 16),
            allPhotosRow.heightAnchor.constraint(equalToConstant: 32),

            gridIcon.leadingAnchor.constraint(equalTo: allPhotosRow.leadingAnchor, constant: 10),
            gridIcon.centerYAnchor.constraint(equalTo: allPhotosRow.centerYAnchor),

            allPhotosLabel.leadingAnchor.constraint(equalTo: gridIcon.trailingAnchor, constant: 8),
            allPhotosLabel.centerYAnchor.constraint(equalTo: allPhotosRow.centerYAnchor),

            allPhotosCountLabel.trailingAnchor.constraint(equalTo: allPhotosRow.trailingAnchor, constant: -10),
            allPhotosCountLabel.centerYAnchor.constraint(equalTo: allPhotosRow.centerYAnchor),

            openCatalogButton.leadingAnchor.constraint(equalTo: sidebarView.leadingAnchor, constant: 12),
            openCatalogButton.trailingAnchor.constraint(equalTo: sidebarView.trailingAnchor, constant: -12),
            openCatalogButton.bottomAnchor.constraint(equalTo: sidebarView.bottomAnchor, constant: -14),
            openCatalogButton.heightAnchor.constraint(equalToConstant: 28),

            addFolderButton.leadingAnchor.constraint(equalTo: sidebarView.leadingAnchor, constant: 12),
            addFolderButton.trailingAnchor.constraint(equalTo: sidebarView.trailingAnchor, constant: -12),
            addFolderButton.bottomAnchor.constraint(equalTo: openCatalogButton.topAnchor, constant: -8),
            addFolderButton.heightAnchor.constraint(equalToConstant: 28),

            scrollView.leadingAnchor.constraint(equalTo: sidebarDivider.trailingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            scrollView.topAnchor.constraint(equalTo: root.topAnchor),
            scrollView.bottomAnchor.constraint(equalTo: statusBar.topAnchor),

            statusBar.leadingAnchor.constraint(equalTo: sidebarDivider.trailingAnchor),
            statusBar.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            statusBar.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            statusBar.heightAnchor.constraint(equalToConstant: 28),

            statusDivider.leadingAnchor.constraint(equalTo: statusBar.leadingAnchor),
            statusDivider.trailingAnchor.constraint(equalTo: statusBar.trailingAnchor),
            statusDivider.topAnchor.constraint(equalTo: statusBar.topAnchor),
            statusDivider.heightAnchor.constraint(equalToConstant: 1),

            statusLabel.leadingAnchor.constraint(equalTo: statusBar.leadingAnchor, constant: 14),
            statusLabel.trailingAnchor.constraint(equalTo: statusBar.trailingAnchor, constant: -14),
            statusLabel.centerYAnchor.constraint(equalTo: statusBar.centerYAnchor),
        ])
    }

    private func makeGridLayout() -> NSCollectionViewLayout {
        NSCollectionViewCompositionalLayout { _, env in
            let width = max(env.container.effectiveContentSize.width, 320)
            let cols = max(2, min(6, Int((width - 24) / 236)))
            let itemSize = NSCollectionLayoutSize(
                widthDimension: .fractionalWidth(1.0 / CGFloat(cols)),
                heightDimension: .fractionalHeight(1.0)
            )
            let item = NSCollectionLayoutItem(layoutSize: itemSize)
            item.contentInsets = NSDirectionalEdgeInsets(top: 6, leading: 6, bottom: 6, trailing: 6)

            let groupSize = NSCollectionLayoutSize(
                widthDimension: .fractionalWidth(1.0),
                heightDimension: .absolute(188)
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

    public func reload(snapshot: WorkspaceSnapshot, thumbsOnly: Bool = false) {
        currentSelectedId = snapshot.selectedPhotoId
        catalogTitleLabel.stringValue = snapshot.catalogName.isEmpty ? "Catalog" : snapshot.catalogName
        allPhotosCountLabel.stringValue = "\(snapshot.visibleCount)"
        let selectedText = snapshot.selectedPhotoId != nil ? "  ·  1 selected  ·  Double-click or press Return to Develop" : ""
        statusLabel.stringValue = "\(snapshot.visibleCount) photographs\(selectedText)"

        if thumbsOnly {
            refreshVisibleThumbnails()
            return
        }

        let nextCatalogKey = "\(snapshot.catalogPath ?? "")#\(snapshot.catalogGeneration)"
        let nextTotal = Int(runtime.libraryVisibleCount())

        // Skip full collection-view reload and row cache eviction when only
        // selection, active screen, or thumbnails changed within the same
        // catalog and visible count.
        if loadedCatalogKey == nextCatalogKey,
           loadedVisibleCount == nextTotal,
           totalCount == nextTotal
        {
            syncSelection(selectedId: snapshot.selectedPhotoId)
            refreshVisibleThumbnails()
            updateVisibleDemand()
            return
        }

        loadedCatalogKey = nextCatalogKey
        loadedVisibleCount = nextTotal
        totalCount = nextTotal
        cachedRows.removeAll(keepingCapacity: true)
        lastDemandedIds.removeAll(keepingCapacity: true)

        collectionView.reloadData()
        if isViewLoaded {
            view.layoutSubtreeIfNeeded()
        }
        collectionView.layoutSubtreeIfNeeded()
        updateVisibleDemand()
        syncSelection(selectedId: snapshot.selectedPhotoId)
    }

    private func syncSelection(selectedId: Int64?) {
        currentSelectedId = selectedId
        for item in collectionView.visibleItems() {
            if let photoItem = item as? LibraryPhotoItem {
                photoItem.updateSelection(selectedId: selectedId)
            }
        }
        if let selectedId,
           let (idx, _) = cachedRows.first(where: { $0.value.id == selectedId })
        {
            let target: Set<IndexPath> = [IndexPath(item: idx, section: 0)]
            if collectionView.selectionIndexPaths != target {
                collectionView.selectionIndexPaths = target
            }
        } else if !collectionView.selectionIndexPaths.isEmpty {
            collectionView.selectionIndexPaths = []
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
            photoItem.configure(row: row, thumbnail: thumb, selected: row.id == currentSelectedId)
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

    public override func keyDown(with event: NSEvent) {
        if event.keyCode == 36 || event.keyCode == 76 { // Return / Enter
            if let selectedId = runtime.latestSnapshot?.selectedPhotoId {
                runtime.openDevelopPhoto(selectedId)
                return
            }
            if let first = ensureRowLoaded(at: 0) {
                runtime.openDevelopPhoto(first.id)
                return
            }
        }
        super.keyDown(with: event)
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
        photoItem.configure(row: row, thumbnail: thumb, selected: row.id == currentSelectedId)
        photoItem.onDoubleClick = { [weak self] id in
            self?.runtime.openDevelopPhoto(id)
        }
        return photoItem
    }

    public func collectionView(_ collectionView: NSCollectionView, didSelectItemsAt indexPaths: Set<IndexPath>) {
        guard let first = indexPaths.first, let row = ensureRowLoaded(at: first.item) else { return }
        runtime.selectLibraryPhoto(row.id)
    }

    @objc private func handleAddFolder() {
        runtime.promptAddFolder()
    }

    @objc private func handleOpenCatalog() {
        runtime.promptOpenCatalog()
    }
}
