import AppKit
import RawmakaseCore

/// Calm, neutral dark empty-state workspace shown when no catalog is open yet.
@MainActor
public final class WelcomeView: NSView {
    public var onOpenCatalog: (() -> Void)?
    public var onNewCatalog: (() -> Void)?

    public let openCatalogButton: NSButton
    public let newCatalogButton: NSButton

    private let cardView: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.card.cgColor
        v.layer?.cornerRadius = DesignTokens.Radius.sheet
        v.layer?.borderWidth = 1
        v.layer?.borderColor = DesignTokens.Tone.outline.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let glyphView: NSImageView = {
        let iv = NSImageView()
        let config = NSImage.SymbolConfiguration(pointSize: 30, weight: .light)
        iv.image = NSImage(systemSymbolName: "camera.aperture", accessibilityDescription: "RAWmakase")?
            .withSymbolConfiguration(config)
        iv.contentTintColor = DesignTokens.Tone.soft
        iv.translatesAutoresizingMaskIntoConstraints = false
        return iv
    }()

    private let titleLabel: NSTextField = {
        let l = NSTextField(labelWithString: "RAWmakase")
        l.font = DesignTokens.Font.hero
        l.textColor = DesignTokens.Tone.bright
        l.alignment = .center
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let subtitleLabel: NSTextField = {
        let l = NSTextField(wrappingLabelWithString: "Open an existing catalog or create a new one to organize and develop your RAW photographs.")
        l.font = DesignTokens.Font.body
        l.textColor = DesignTokens.Tone.secondary
        l.alignment = .center
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let hintLabel: NSTextField = {
        let l = NSTextField(labelWithString: "⌘O Open Catalog   ·   ⇧⌘O Add Folder")
        l.font = DesignTokens.Font.caption
        l.textColor = DesignTokens.Tone.muted
        l.alignment = .center
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    public override init(frame frameRect: NSRect) {
        self.openCatalogButton = NSButton(title: "Open Catalog…", target: nil, action: nil)
        self.newCatalogButton = NSButton(title: "New Catalog…", target: nil, action: nil)
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        wantsLayer = true
        layer?.backgroundColor = DesignTokens.Tone.well.cgColor

        openCatalogButton.bezelStyle = .push
        openCatalogButton.controlSize = .large
        openCatalogButton.keyEquivalent = "\r"
        openCatalogButton.translatesAutoresizingMaskIntoConstraints = false
        openCatalogButton.target = self
        openCatalogButton.action = #selector(handleOpenCatalog)
        openCatalogButton.setAccessibilityIdentifier("welcome.openCatalog")

        newCatalogButton.bezelStyle = .push
        newCatalogButton.controlSize = .large
        newCatalogButton.translatesAutoresizingMaskIntoConstraints = false
        newCatalogButton.target = self
        newCatalogButton.action = #selector(handleNewCatalog)
        newCatalogButton.setAccessibilityIdentifier("welcome.newCatalog")

        let buttonRow = NSStackView(views: [openCatalogButton, newCatalogButton])
        buttonRow.orientation = .horizontal
        buttonRow.alignment = .centerY
        buttonRow.spacing = DesignTokens.Space.l
        buttonRow.translatesAutoresizingMaskIntoConstraints = false

        addSubview(cardView)
        cardView.addSubview(glyphView)
        cardView.addSubview(titleLabel)
        cardView.addSubview(subtitleLabel)
        cardView.addSubview(buttonRow)
        cardView.addSubview(hintLabel)

        NSLayoutConstraint.activate([
            cardView.centerXAnchor.constraint(equalTo: centerXAnchor),
            cardView.centerYAnchor.constraint(equalTo: centerYAnchor, constant: -12),
            cardView.widthAnchor.constraint(equalToConstant: 440),

            glyphView.topAnchor.constraint(equalTo: cardView.topAnchor, constant: 32),
            glyphView.centerXAnchor.constraint(equalTo: cardView.centerXAnchor),

            titleLabel.topAnchor.constraint(equalTo: glyphView.bottomAnchor, constant: DesignTokens.Space.l),
            titleLabel.leadingAnchor.constraint(equalTo: cardView.leadingAnchor, constant: DesignTokens.Space.xxl),
            titleLabel.trailingAnchor.constraint(equalTo: cardView.trailingAnchor, constant: -DesignTokens.Space.xxl),

            subtitleLabel.topAnchor.constraint(equalTo: titleLabel.bottomAnchor, constant: DesignTokens.Space.m),
            subtitleLabel.leadingAnchor.constraint(equalTo: cardView.leadingAnchor, constant: 32),
            subtitleLabel.trailingAnchor.constraint(equalTo: cardView.trailingAnchor, constant: -32),

            buttonRow.topAnchor.constraint(equalTo: subtitleLabel.bottomAnchor, constant: DesignTokens.Space.xxl),
            buttonRow.centerXAnchor.constraint(equalTo: cardView.centerXAnchor),

            openCatalogButton.heightAnchor.constraint(equalToConstant: 32),
            openCatalogButton.widthAnchor.constraint(equalToConstant: 148),
            newCatalogButton.heightAnchor.constraint(equalToConstant: 32),
            newCatalogButton.widthAnchor.constraint(equalToConstant: 148),

            hintLabel.topAnchor.constraint(equalTo: buttonRow.bottomAnchor, constant: DesignTokens.Space.xl),
            hintLabel.leadingAnchor.constraint(equalTo: cardView.leadingAnchor, constant: DesignTokens.Space.xxl),
            hintLabel.trailingAnchor.constraint(equalTo: cardView.trailingAnchor, constant: -DesignTokens.Space.xxl),
            hintLabel.bottomAnchor.constraint(equalTo: cardView.bottomAnchor, constant: -28),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    @objc private func handleOpenCatalog() {
        onOpenCatalog?()
    }

    @objc private func handleNewCatalog() {
        onNewCatalog?()
    }
}
