import AppKit
import RawmakaseCore

private let filmstripItemIdentifier = NSUserInterfaceItemIdentifier("RAWmakase.FilmstripPhotoItem")

@MainActor
final class FilmstripPhotoItem: NSCollectionViewItem {
    private(set) var photoId: Int64 = 0

    private let frameView: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.cornerRadius = 5
        v.layer?.borderWidth = 1
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let thumbView: NSImageView = {
        let iv = NSImageView()
        iv.imageScaling = .scaleProportionallyUpOrDown
        iv.imageAlignment = .alignCenter
        iv.wantsLayer = true
        iv.layer?.backgroundColor = DesignTokens.Tone.deep.cgColor
        iv.layer?.cornerRadius = 3
        iv.layer?.masksToBounds = true
        iv.translatesAutoresizingMaskIntoConstraints = false
        return iv
    }()

    private let labelBar: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.cornerRadius = 1.5
        v.translatesAutoresizingMaskIntoConstraints = false
        v.isHidden = true
        return v
    }()

    private let starsLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = NSFont.systemFont(ofSize: 8, weight: .medium)
        l.textColor = DesignTokens.warning
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let flagDot: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.cornerRadius = 3
        v.translatesAutoresizingMaskIntoConstraints = false
        v.isHidden = true
        return v
    }()

    var onClick: ((Int64, Bool, Bool) -> Void)?
    var onDoubleClick: ((Int64) -> Void)?

    override func loadView() {
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 88, height: 68))
        root.wantsLayer = true
        self.view = root

        root.addSubview(frameView)
        frameView.addSubview(thumbView)
        frameView.addSubview(labelBar)
        frameView.addSubview(starsLabel)
        frameView.addSubview(flagDot)

        NSLayoutConstraint.activate([
            frameView.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 2),
            frameView.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -2),
            frameView.topAnchor.constraint(equalTo: root.topAnchor, constant: 2),
            frameView.bottomAnchor.constraint(equalTo: root.bottomAnchor, constant: -2),

            thumbView.leadingAnchor.constraint(equalTo: frameView.leadingAnchor, constant: 3),
            thumbView.trailingAnchor.constraint(equalTo: frameView.trailingAnchor, constant: -3),
            thumbView.topAnchor.constraint(equalTo: frameView.topAnchor, constant: 3),
            thumbView.bottomAnchor.constraint(equalTo: frameView.bottomAnchor, constant: -14),

            labelBar.leadingAnchor.constraint(equalTo: frameView.leadingAnchor, constant: 4),
            labelBar.trailingAnchor.constraint(equalTo: frameView.trailingAnchor, constant: -4),
            labelBar.bottomAnchor.constraint(equalTo: frameView.bottomAnchor, constant: -2),
            labelBar.heightAnchor.constraint(equalToConstant: 2.5),

            starsLabel.leadingAnchor.constraint(equalTo: frameView.leadingAnchor, constant: 4),
            starsLabel.bottomAnchor.constraint(equalTo: labelBar.topAnchor, constant: -1),

            flagDot.trailingAnchor.constraint(equalTo: frameView.trailingAnchor, constant: -5),
            flagDot.centerYAnchor.constraint(equalTo: starsLabel.centerYAnchor),
            flagDot.widthAnchor.constraint(equalToConstant: 6),
            flagDot.heightAnchor.constraint(equalToConstant: 6),
        ])
    }

    func configure(row: LibraryPhotoRow, thumbnail: CGImage?) {
        photoId = row.id
        if let cg = thumbnail {
            thumbView.image = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
        } else {
            thumbView.image = nil
        }
        starsLabel.stringValue = row.rating > 0 ? String(repeating: "★", count: Int(min(row.rating, 5))) : ""
        if row.flag > 0 {
            flagDot.isHidden = false
            flagDot.layer?.backgroundColor = DesignTokens.Tone.bright.cgColor
        } else if row.flag < 0 {
            flagDot.isHidden = false
            flagDot.layer?.backgroundColor = DesignTokens.danger.cgColor
        } else {
            flagDot.isHidden = true
        }
        if let col = DesignTokens.ColorLabel.nsColor(for: row.label) {
            labelBar.isHidden = false
            labelBar.layer?.backgroundColor = col.cgColor
        } else {
            labelBar.isHidden = true
        }

        if row.active {
            frameView.layer?.backgroundColor = DesignTokens.Tone.field.cgColor
            frameView.layer?.borderColor = DesignTokens.accentHover.cgColor
            frameView.layer?.borderWidth = 2
        } else if row.selected {
            frameView.layer?.backgroundColor = DesignTokens.Tone.raised.cgColor
            frameView.layer?.borderColor = DesignTokens.Tone.outlineStrong.cgColor
            frameView.layer?.borderWidth = 1.5
        } else {
            frameView.layer?.backgroundColor = DesignTokens.Tone.card.cgColor
            frameView.layer?.borderColor = DesignTokens.Tone.outline.cgColor
            frameView.layer?.borderWidth = 1
        }
        view.setAccessibilityLabel(row.fileName)
        view.setAccessibilityIdentifier("filmstrip.item.\(row.id)")
    }

    override func mouseDown(with event: NSEvent) {
        super.mouseDown(with: event)
        guard photoId > 0 else { return }
        if event.clickCount == 2 {
            onDoubleClick?(photoId)
        } else {
            let shift = event.modifierFlags.contains(.shift)
            let cmd = event.modifierFlags.contains(.command)
            onClick?(photoId, shift, cmd)
        }
    }
}

/// Shared bottom horizontal filmstrip backed by `PreviewSlot::Filmstrip`
/// (`rm_library_set_filmstrip_demand`). Used by both Library views and Develop.
@MainActor
public final class FilmstripViewController: NSViewController, NSCollectionViewDataSource {
    private let runtime: AppRuntime
    private static let pageSize = 96
    private static let demandOverscan = 16

    public let collectionView = NSCollectionView()
    private let scrollView = NSScrollView()
    private let topDivider = NSView()

    private var totalCount = 0
    private var loadedCatalogKey: String?
    private var cachedRows: [Int: LibraryPhotoRow] = [:]
    private var lastDemandedIds: [Int64] = []
    nonisolated(unsafe) private var scrollObserver: NSObjectProtocol?
    private var opensInDevelopOnClick: Bool

    public init(runtime: AppRuntime, opensInDevelopOnClick: Bool) {
        self.runtime = runtime
        self.opensInDevelopOnClick = opensInDevelopOnClick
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
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 900, height: 84))
        root.wantsLayer = true
        root.layer?.backgroundColor = DesignTokens.Tone.bar.cgColor
        root.translatesAutoresizingMaskIntoConstraints = false
        self.view = root

        topDivider.wantsLayer = true
        topDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        topDivider.translatesAutoresizingMaskIntoConstraints = false

        let layout = NSCollectionViewFlowLayout()
        layout.scrollDirection = .horizontal
        layout.itemSize = NSSize(width: 90, height: 70)
        layout.minimumInteritemSpacing = 4
        layout.minimumLineSpacing = 6
        layout.sectionInset = NSEdgeInsets(top: 6, left: 10, bottom: 6, right: 10)

        collectionView.collectionViewLayout = layout
        collectionView.register(FilmstripPhotoItem.self, forItemWithIdentifier: filmstripItemIdentifier)
        collectionView.dataSource = self
        collectionView.isSelectable = false
        collectionView.backgroundColors = [DesignTokens.Tone.bar]
        collectionView.setAccessibilityIdentifier("filmstrip.collection")

        scrollView.documentView = collectionView
        scrollView.drawsBackground = true
        scrollView.backgroundColor = DesignTokens.Tone.bar
        scrollView.hasHorizontalScroller = true
        scrollView.hasVerticalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.translatesAutoresizingMaskIntoConstraints = false
        scrollView.contentView.postsBoundsChangedNotifications = true
        scrollObserver = NotificationCenter.default.addObserver(
            forName: NSView.boundsDidChangeNotification,
            object: scrollView.contentView,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.updateDemand()
            }
        }

        root.addSubview(topDivider)
        root.addSubview(scrollView)

        NSLayoutConstraint.activate([
            topDivider.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            topDivider.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            topDivider.topAnchor.constraint(equalTo: root.topAnchor),
            topDivider.heightAnchor.constraint(equalToConstant: 1),

            scrollView.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            scrollView.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            scrollView.topAnchor.constraint(equalTo: topDivider.bottomAnchor),
            scrollView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
        ])
    }

    public func reload(snapshot: WorkspaceSnapshot, thumbsOnly: Bool = false) {
        guard !view.isHidden else {
            clearDemandIfNeeded()
            return
        }
        if thumbsOnly {
            refreshVisibleItems()
            return
        }
        let nextTotal = Int(runtime.libraryVisibleCount())
        let key = "\(snapshot.catalogPath ?? "")#\(snapshot.catalogGeneration)#\(nextTotal)#\(snapshot.selectedPhotoId ?? -1)#\(snapshot.selectedCount)"
        if key != loadedCatalogKey {
            loadedCatalogKey = key
            totalCount = nextTotal
            cachedRows.removeAll(keepingCapacity: true)
            collectionView.reloadData()
            collectionView.layoutSubtreeIfNeeded()
        } else {
            refreshVisibleItems()
        }
        updateDemand()
    }

    public func clearDemandIfNeeded() {
        guard !lastDemandedIds.isEmpty else { return }
        lastDemandedIds.removeAll(keepingCapacity: true)
        runtime.setFilmstripDemand(photoIds: [], targetEdgePx: 240)
    }

    private func ensureRow(at index: Int) -> LibraryPhotoRow? {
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

    private func refreshVisibleItems() {
        for item in collectionView.visibleItems() {
            guard let cell = item as? FilmstripPhotoItem,
                  let idxPath = collectionView.indexPath(for: cell),
                  let row = ensureRow(at: idxPath.item)
            else { continue }
            cell.configure(row: row, thumbnail: runtime.thumbnailImage(for: row.id))
        }
    }

    private func updateDemand() {
        guard totalCount > 0, !view.isHidden else {
            clearDemandIfNeeded()
            return
        }
        let indices = collectionView.indexPathsForVisibleItems().map(\.item)
        let lower: Int
        let upper: Int
        if let lo = indices.min(), let hi = indices.max() {
            lower = max(0, lo - Self.demandOverscan)
            upper = min(totalCount - 1, hi + Self.demandOverscan)
        } else {
            lower = 0
            upper = min(totalCount - 1, 24)
        }
        var ids: [Int64] = []
        ids.reserveCapacity(upper - lower + 1)
        for i in lower...upper {
            if let row = ensureRow(at: i) {
                ids.append(row.id)
            }
        }
        if ids != lastDemandedIds {
            lastDemandedIds = ids
            runtime.setFilmstripDemand(photoIds: ids, targetEdgePx: 240)
        }
    }

    public func collectionView(_ collectionView: NSCollectionView, numberOfItemsInSection section: Int) -> Int {
        totalCount
    }

    public func collectionView(
        _ collectionView: NSCollectionView,
        itemForRepresentedObjectAt indexPath: IndexPath
    ) -> NSCollectionViewItem {
        let item = collectionView.makeItem(withIdentifier: filmstripItemIdentifier, for: indexPath)
        guard let cell = item as? FilmstripPhotoItem,
              let row = ensureRow(at: indexPath.item)
        else { return item }
        cell.configure(row: row, thumbnail: runtime.thumbnailImage(for: row.id))
        cell.onClick = { [weak self] id, shift, cmd in
            guard let self else { return }
            if self.opensInDevelopOnClick {
                self.runtime.openDevelopPhoto(id)
            } else {
                self.runtime.dispatchCommand([
                    "type": "click_photo",
                    "photo_id": id,
                    "shift": shift,
                    "command": cmd,
                ])
            }
        }
        cell.onDoubleClick = { [weak self] id in
            self?.runtime.openDevelopPhoto(id)
        }
        return cell
    }
}
