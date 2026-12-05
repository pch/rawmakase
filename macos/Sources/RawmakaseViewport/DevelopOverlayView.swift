import AppKit
import RawmakaseCore

/// Flipped-coordinate overlay placed over `DevelopViewportNSView` for crisp
/// status badges and future Develop tool overlays (Crop, Masks, Pins).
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

    public override var isFlipped: Bool { true }

    public override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        translatesAutoresizingMaskIntoConstraints = false
        addSubview(badgeContainer)
        badgeContainer.addSubview(badgeLabel)
        NSLayoutConstraint.activate([
            badgeContainer.leadingAnchor.constraint(equalTo: leadingAnchor, constant: DesignTokens.Space.l),
            badgeContainer.bottomAnchor.constraint(equalTo: bottomAnchor, constant: -DesignTokens.Space.l),
            badgeLabel.leadingAnchor.constraint(equalTo: badgeContainer.leadingAnchor, constant: DesignTokens.Space.m),
            badgeLabel.trailingAnchor.constraint(equalTo: badgeContainer.trailingAnchor, constant: -DesignTokens.Space.m),
            badgeLabel.topAnchor.constraint(equalTo: badgeContainer.topAnchor, constant: DesignTokens.Space.xs),
            badgeLabel.bottomAnchor.constraint(equalTo: badgeContainer.bottomAnchor, constant: -DesignTokens.Space.xs),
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
}
