import AppKit
import RawmakaseCore

/// Flipped-coordinate overlay placed over `DevelopViewportNSView` for crisp
/// status badges, floating zoomed Minimap (replacing any Navigator panel,
/// matching `egui`), and future Develop tool overlays (Crop, Masks, Pins).
@MainActor
public final class DevelopOverlayView: NSView {
    private let badgeContainer: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.bar.withAlphaComponent(0.86).cgColor
        v.layer?.cornerRadius = DesignTokens.Radius.control
        v.layer?.borderWidth = 1
        v.layer?.borderColor = DesignTokens.Tone.outline.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        v.isHidden = true
        return v
    }()

    private let badgeLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.caption
        l.textColor = DesignTokens.Tone.soft
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let minimapContainer: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.deep.withAlphaComponent(0.90).cgColor
        v.layer?.cornerRadius = 6
        v.layer?.borderWidth = 1
        v.layer?.borderColor = DesignTokens.Tone.outlineStrong.cgColor
        v.layer?.masksToBounds = true
        v.translatesAutoresizingMaskIntoConstraints = false
        v.isHidden = true
        return v
    }()

    private let minimapImageView: NSImageView = {
        let iv = NSImageView()
        iv.imageScaling = .scaleProportionallyUpOrDown
        iv.imageAlignment = .alignCenter
        iv.translatesAutoresizingMaskIntoConstraints = false
        return iv
    }()

    private let minimapViewportBox: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.borderColor = NSColor.white.withAlphaComponent(0.92).cgColor
        v.layer?.borderWidth = 1.5
        v.layer?.backgroundColor = NSColor.white.withAlphaComponent(0.10).cgColor
        return v
    }()

    public override var isFlipped: Bool { true }

    public override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        addSubview(badgeContainer)
        badgeContainer.addSubview(badgeLabel)

        addSubview(minimapContainer)
        minimapContainer.addSubview(minimapImageView)
        minimapContainer.addSubview(minimapViewportBox)

        NSLayoutConstraint.activate([
            badgeContainer.leadingAnchor.constraint(equalTo: leadingAnchor, constant: DesignTokens.Space.l),
            badgeContainer.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -DesignTokens.Space.l),
            badgeLabel.leadingAnchor.constraint(equalTo: badgeContainer.leadingAnchor, constant: DesignTokens.Space.m),
            badgeLabel.trailingAnchor.constraint(equalTo: badgeContainer.trailingAnchor, constant: -DesignTokens.Space.m),
            badgeLabel.topAnchor.constraint(equalTo: badgeContainer.topAnchor, constant: DesignTokens.Space.xs),
            badgeLabel.bottomAnchor.constraint(equalTo: badgeContainer.bottomAnchor, constant: -DesignTokens.Space.xs),

            minimapContainer.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -14),
            minimapContainer.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -14),
            minimapContainer.widthAnchor.constraint(equalToConstant: 144),
            minimapContainer.heightAnchor.constraint(equalToConstant: 96),

            minimapImageView.leadingAnchor.constraint(equalTo: minimapContainer.leadingAnchor, constant: 2),
            minimapImageView.trailingAnchor.constraint(equalTo: minimapContainer.trailingAnchor, constant: -2),
            minimapImageView.topAnchor.constraint(equalTo: minimapContainer.topAnchor, constant: 2),
            minimapImageView.bottomAnchor.constraint(equalTo: minimapContainer.bottomAnchor, constant: -2),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public override func hitTest(_ point: NSPoint) -> NSView? {
        nil
    }

    public var badgeText: String? {
        badgeContainer.isHidden ? nil : badgeLabel.stringValue
    }

    public func setStatusBadge(_ text: String?) {
        if let text, !text.isEmpty {
            badgeLabel.stringValue = text
            badgeContainer.isHidden = false
        } else {
            badgeContainer.isHidden = true
        }
    }

    /// Shows the floating zoomed Minimap over the photo when zoomed in, matching
    /// `egui`'s minimap (which replaces any Navigator panel).
    public func setMinimap(visible: Bool, thumbnail: CGImage?, zoomLevel: Float, panX: Float, panY: Float) {
        guard visible, let thumbnail else {
            minimapContainer.isHidden = true
            return
        }
        minimapContainer.isHidden = false
        minimapImageView.image = NSImage(
            cgImage: thumbnail,
            size: NSSize(width: thumbnail.width, height: thumbnail.height)
        )
        let boxW = max(16.0, min(136.0, 136.0 / CGFloat(max(zoomLevel, 1.0))))
        let boxH = max(12.0, min(88.0, 88.0 / CGFloat(max(zoomLevel, 1.0))))
        let cx = 4.0 + CGFloat(min(max(panX, 0), 1)) * (136.0 - boxW)
        let cy = 4.0 + CGFloat(min(max(panY, 0), 1)) * (88.0 - boxH)
        minimapViewportBox.frame = NSRect(x: cx, y: cy, width: boxW, height: boxH)
    }
}
