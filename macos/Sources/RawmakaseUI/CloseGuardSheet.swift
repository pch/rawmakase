import AppKit
import RawmakaseCore

/// Native macOS modal sheet for the close guard (`ConfirmQuit` and `PendingWork`),
/// always attached via `topmostSheet(of: window)` so nested sheets stack cleanly.
@MainActor
public final class CloseGuardSheetController: NSWindowController {
    public enum Action {
        case keepEditing
        case confirmQuit
        case closeAnyway
        case closeWithoutSaving
    }

    public private(set) var mode: QuitDecision
    public private(set) var snapshot: WorkspaceSnapshot
    public var onAction: ((Action) -> Void)?

    public let titleField: NSTextField
    public let bodyField: NSTextField
    public let destructiveButton: NSButton
    public let primaryButton: NSButton
    private let buttonRow: NSStackView

    public init(mode: QuitDecision, snapshot: WorkspaceSnapshot) {
        self.mode = mode
        self.snapshot = snapshot

        self.titleField = NSTextField(labelWithString: "")
        self.bodyField = NSTextField(wrappingLabelWithString: "")
        self.destructiveButton = NSButton(title: "Close Anyway", target: nil, action: nil)
        self.destructiveButton.bezelStyle = .push
        self.destructiveButton.controlSize = .regular
        self.destructiveButton.translatesAutoresizingMaskIntoConstraints = false
        self.primaryButton = NSButton(title: "Keep Editing", target: nil, action: nil)
        self.primaryButton.bezelStyle = .push
        self.primaryButton.controlSize = .regular
        self.primaryButton.translatesAutoresizingMaskIntoConstraints = false
        self.buttonRow = NSStackView(views: [destructiveButton, primaryButton])

        let sheetWindow = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 432, height: 164),
            styleMask: [.titled],
            backing: .buffered,
            defer: false
        )
        sheetWindow.appearance = DesignTokens.darkAppearance()
        sheetWindow.backgroundColor = DesignTokens.Tone.panel
        sheetWindow.isReleasedWhenClosed = false
        super.init(window: sheetWindow)

        setupLayout(in: sheetWindow)
        update(mode: mode, snapshot: snapshot)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func setupLayout(in sheetWindow: NSWindow) {
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 432, height: 164))
        root.wantsLayer = true
        root.layer?.backgroundColor = DesignTokens.Tone.panel.cgColor

        let icon = NSImageView()
        let config = NSImage.SymbolConfiguration(pointSize: 22, weight: .medium)
        icon.image = NSImage(systemSymbolName: "exclamationmark.triangle", accessibilityDescription: "Warning")?
            .withSymbolConfiguration(config)
        icon.contentTintColor = DesignTokens.warning
        icon.translatesAutoresizingMaskIntoConstraints = false

        titleField.font = DesignTokens.Font.section
        titleField.textColor = DesignTokens.Tone.bright
        titleField.translatesAutoresizingMaskIntoConstraints = false
        titleField.setAccessibilityIdentifier("closeGuard.title")

        bodyField.font = DesignTokens.Font.body
        bodyField.textColor = DesignTokens.Tone.soft
        bodyField.translatesAutoresizingMaskIntoConstraints = false
        bodyField.setAccessibilityIdentifier("closeGuard.body")

        destructiveButton.target = self
        destructiveButton.action = #selector(handleDestructive)
        destructiveButton.setAccessibilityIdentifier("closeGuard.destructive")

        primaryButton.target = self
        primaryButton.action = #selector(handlePrimary)
        primaryButton.keyEquivalent = "\r"
        primaryButton.setAccessibilityIdentifier("closeGuard.primary")

        buttonRow.orientation = .horizontal
        buttonRow.alignment = .centerY
        buttonRow.spacing = DesignTokens.Space.m
        buttonRow.translatesAutoresizingMaskIntoConstraints = false

        let divider = NSView()
        divider.wantsLayer = true
        divider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        divider.translatesAutoresizingMaskIntoConstraints = false

        root.addSubview(icon)
        root.addSubview(titleField)
        root.addSubview(bodyField)
        root.addSubview(divider)
        root.addSubview(buttonRow)

        NSLayoutConstraint.activate([
            icon.leadingAnchor.constraint(equalTo: root.leadingAnchor, constant: 20),
            icon.topAnchor.constraint(equalTo: root.topAnchor, constant: 22),
            icon.widthAnchor.constraint(equalToConstant: 28),
            icon.heightAnchor.constraint(equalToConstant: 28),

            titleField.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: DesignTokens.Space.l),
            titleField.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -20),
            titleField.topAnchor.constraint(equalTo: root.topAnchor, constant: 20),

            bodyField.leadingAnchor.constraint(equalTo: titleField.leadingAnchor),
            bodyField.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -20),
            bodyField.topAnchor.constraint(equalTo: titleField.bottomAnchor, constant: DesignTokens.Space.s),

            divider.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            divider.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            divider.bottomAnchor.constraint(equalTo: buttonRow.topAnchor, constant: -14),
            divider.heightAnchor.constraint(equalToConstant: 1),

            buttonRow.trailingAnchor.constraint(equalTo: root.trailingAnchor, constant: -20),
            buttonRow.bottomAnchor.constraint(equalTo: root.bottomAnchor, constant: -14),

            destructiveButton.heightAnchor.constraint(equalToConstant: 28),
            primaryButton.heightAnchor.constraint(equalToConstant: 28),
        ])

        sheetWindow.contentView = root
    }

    public func update(mode: QuitDecision, snapshot: WorkspaceSnapshot) {
        self.mode = mode
        self.snapshot = snapshot
        switch mode {
        case .deferConfirmQuit:
            titleField.stringValue = "Quit RAWmakase?"
            bodyField.stringValue = "RAWmakase will save your current place and close all background workers cleanly."
            destructiveButton.title = "Cancel"
            destructiveButton.hasDestructiveAction = false
            primaryButton.title = "Quit"
        default:
            let guardState = snapshot.closeGuard
            destructiveButton.hasDestructiveAction = true
            if guardState.saveFailed {
                titleField.stringValue = "Edits could not be saved"
                bodyField.stringValue = "The catalog rejected saving your latest edit. You can keep editing or close without saving."
                destructiveButton.title = "Close Without Saving"
                primaryButton.title = "Keep Editing"
            } else if let work = guardState.waitsFor, !work.isEmpty {
                titleField.stringValue = "Work is still running"
                bodyField.stringValue = "Closing now would cut off \(work). RAWmakase will close automatically once it finishes."
                destructiveButton.title = "Close Anyway"
                primaryButton.title = "Keep Editing"
            } else if guardState.saveLate {
                titleField.stringValue = "Still saving edits…"
                bodyField.stringValue = "The catalog has not finished saving yet. RAWmakase will close once saving completes."
                destructiveButton.title = "Close Without Saving"
                primaryButton.title = "Keep Editing"
            } else {
                titleField.stringValue = "Work is still running"
                bodyField.stringValue = "RAWmakase is finishing background work and will close once it completes."
                destructiveButton.title = "Close Anyway"
                primaryButton.title = "Keep Editing"
            }
        }
    }

    /// Presents this sheet anchored on `topmostSheet(of: parentWindow)` so nested
    /// sheets always stack cleanly without replacing an active sheet.
    public func present(over parentWindow: NSWindow) {
        guard let sheetWindow = window else { return }
        let anchor = topmostSheet(of: parentWindow)
        anchor.beginSheet(sheetWindow, completionHandler: nil)
    }

    public func dismiss() {
        guard let sheetWindow = window, let parent = sheetWindow.sheetParent else { return }
        parent.endSheet(sheetWindow)
    }

    @objc private func handleDestructive() {
        switch mode {
        case .deferConfirmQuit:
            onAction?(.keepEditing)
        default:
            if snapshot.closeGuard.saveFailed || snapshot.closeGuard.saveLate {
                onAction?(.closeWithoutSaving)
            } else {
                onAction?(.closeAnyway)
            }
        }
    }

    @objc private func handlePrimary() {
        switch mode {
        case .deferConfirmQuit:
            onAction?(.confirmQuit)
        default:
            onAction?(.keepEditing)
        }
    }
}
