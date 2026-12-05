import AppKit
import CRAWmakaseFFI
import RawmakaseCore
import RawmakaseViewport

/// Primary native macOS application window controller owning the unified dark
/// top bar, Welcome / Library / Develop content switcher, dynamic `NSMenu`
/// synchronized to `AppCore::keymap`, and sheet-safe close-guard coordination.
@MainActor
public final class MainWindowController: NSWindowController,
    NSWindowDelegate,
    AppRuntimeObserver
{
    public let runtime: AppRuntime
    public let welcomeView = WelcomeView(frame: .zero)
    public let libraryController: LibraryGridViewController
    public let developController: DevelopViewController

    private let topBar: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.bar.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let topBarDivider: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let titleLabel: NSTextField = {
        let l = NSTextField(labelWithString: "RAWmakase")
        l.font = DesignTokens.Font.section
        l.textColor = DesignTokens.Tone.strong
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let statusPillLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.caption
        l.textColor = DesignTokens.Tone.secondary
        l.lineBreakMode = .byTruncatingTail
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    public let libraryModeButton: StudioButton
    public let developModeButton: StudioButton
    private let contentContainer: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.well.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    public private(set) var activeCloseGuardSheet: CloseGuardSheetController?
    private var menuItemsByAction: [String: NSMenuItem] = [:]
    private var terminationPendingReply = false
    private var activeScreenMode: String = ""
    /// Optional hook for tests to observe `NSApp.reply(toApplicationShouldTerminate:)`
    /// without terminating the `xctest` host process.
    public var onTerminateReply: ((Bool) -> Void)?
    /// Optional hook for tests to intercept exit/termination instead of calling
    /// `NSApp.terminate(nil)`.
    public var onWindowExit: (() -> Void)?

    public init(runtime: AppRuntime, frame: NSRect = NSRect(x: 0, y: 0, width: 1280, height: 820)) {
        self.runtime = runtime
        self.libraryController = LibraryGridViewController(runtime: runtime)
        self.developController = DevelopViewController(runtime: runtime)
        self.libraryModeButton = StudioButton(title: "Library", style: .primary)
        self.developModeButton = StudioButton(title: "Develop", style: .secondary)

        let window = NSWindow(
            contentRect: frame,
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "RAWmakase"
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.isMovableByWindowBackground = false
        window.appearance = DesignTokens.darkAppearance()
        window.backgroundColor = DesignTokens.Tone.window
        window.minSize = NSSize(width: 900, height: 600)
        window.isReleasedWhenClosed = false

        super.init(window: window)
        window.delegate = self
        runtime.mainWindow = window
        runtime.observer = self

        setupLayout(in: window)
        setupActions()
        installMainMenu()
        runtime.tickNow()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    private func setupLayout(in window: NSWindow) {
        let root = NSView(frame: window.contentLayoutRect)
        root.wantsLayer = true
        root.layer?.backgroundColor = DesignTokens.Tone.window.cgColor
        window.contentView = root

        let modeStack = NSStackView(views: [libraryModeButton, developModeButton])
        modeStack.orientation = .horizontal
        modeStack.alignment = .centerY
        modeStack.spacing = DesignTokens.Space.s
        modeStack.translatesAutoresizingMaskIntoConstraints = false

        topBar.addSubview(titleLabel)
        topBar.addSubview(statusPillLabel)
        topBar.addSubview(modeStack)
        topBar.addSubview(topBarDivider)

        root.addSubview(topBar)
        root.addSubview(contentContainer)

        let libView = libraryController.view
        libView.translatesAutoresizingMaskIntoConstraints = false
        let devView = developController.view
        devView.translatesAutoresizingMaskIntoConstraints = false

        for sub in [welcomeView, libView, devView] {
            contentContainer.addSubview(sub)
            NSLayoutConstraint.activate([
                sub.leadingAnchor.constraint(equalTo: contentContainer.leadingAnchor),
                sub.trailingAnchor.constraint(equalTo: contentContainer.trailingAnchor),
                sub.topAnchor.constraint(equalTo: contentContainer.topAnchor),
                sub.bottomAnchor.constraint(equalTo: contentContainer.bottomAnchor),
            ])
        }

        NSLayoutConstraint.activate([
            topBar.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            topBar.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            topBar.topAnchor.constraint(equalTo: root.topAnchor),
            topBar.heightAnchor.constraint(equalToConstant: 44),

            topBarDivider.leadingAnchor.constraint(equalTo: topBar.leadingAnchor),
            topBarDivider.trailingAnchor.constraint(equalTo: topBar.trailingAnchor),
            topBarDivider.bottomAnchor.constraint(equalTo: topBar.bottomAnchor),
            topBarDivider.heightAnchor.constraint(equalToConstant: 1),

            titleLabel.leadingAnchor.constraint(equalTo: topBar.leadingAnchor, constant: 82),
            titleLabel.centerYAnchor.constraint(equalTo: topBar.centerYAnchor),

            statusPillLabel.leadingAnchor.constraint(equalTo: titleLabel.trailingAnchor, constant: 12),
            statusPillLabel.trailingAnchor.constraint(lessThanOrEqualTo: modeStack.leadingAnchor, constant: -16),
            statusPillLabel.centerYAnchor.constraint(equalTo: topBar.centerYAnchor),

            modeStack.trailingAnchor.constraint(equalTo: topBar.trailingAnchor, constant: -14),
            modeStack.centerYAnchor.constraint(equalTo: topBar.centerYAnchor),

            libraryModeButton.heightAnchor.constraint(equalToConstant: 26),
            libraryModeButton.widthAnchor.constraint(equalToConstant: 78),
            developModeButton.heightAnchor.constraint(equalToConstant: 26),
            developModeButton.widthAnchor.constraint(equalToConstant: 78),

            contentContainer.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            contentContainer.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            contentContainer.topAnchor.constraint(equalTo: topBar.bottomAnchor),
            contentContainer.bottomAnchor.constraint(equalTo: root.bottomAnchor),
        ])
    }

    private func setupActions() {
        welcomeView.onOpenCatalog = { [weak self] in
            self?.runtime.promptOpenCatalog()
        }
        welcomeView.onNewCatalog = { [weak self] in
            self?.runtime.promptCreateCatalog()
        }
        libraryModeButton.target = self
        libraryModeButton.action = #selector(switchToLibrary)
        libraryModeButton.setAccessibilityIdentifier("topbar.library")

        developModeButton.target = self
        developModeButton.action = #selector(switchToDevelop)
        developModeButton.setAccessibilityIdentifier("topbar.develop")
    }

    // MARK: - Dynamic NSMenu synced to AppCore::keymap

    public func installMainMenu() {
        let mainMenu = NSMenu()
        menuItemsByAction.removeAll()

        let appItem = NSMenuItem()
        let appMenu = NSMenu(title: "RAWmakase")
        appMenu.addItem(withTitle: "About RAWmakase", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        appMenu.addItem(.separator())
        appMenu.addItem(makeActionItem("Preferences…", actionId: "preferences", defaultKey: ","))
        appMenu.addItem(.separator())
        let quitItem = NSMenuItem(
            title: "Quit RAWmakase",
            action: #selector(handleQuitMenuItem),
            keyEquivalent: "q"
        )
        quitItem.target = self
        appMenu.addItem(quitItem)
        appItem.submenu = appMenu
        mainMenu.addItem(appItem)

        let fileItem = NSMenuItem()
        let fileMenu = NSMenu(title: "File")
        fileMenu.addItem(makeActionItem("New Catalog…", actionId: "new_catalog", defaultKey: ""))
        fileMenu.addItem(makeActionItem("Open Catalog…", actionId: "open_catalog", defaultKey: "o"))
        fileMenu.addItem(makeActionItem("Add Folder…", actionId: "add_folder", defaultKey: "O"))
        fileMenu.addItem(.separator())
        fileMenu.addItem(makeActionItem("Close Window", actionId: "close", defaultKey: "w"))
        fileItem.submenu = fileMenu
        mainMenu.addItem(fileItem)

        let editItem = NSMenuItem()
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(makeActionItem("Undo", actionId: "undo", defaultKey: "z"))
        editMenu.addItem(makeActionItem("Redo", actionId: "redo", defaultKey: "Z"))
        editItem.submenu = editMenu
        mainMenu.addItem(editItem)

        let viewItem = NSMenuItem()
        let viewMenu = NSMenu(title: "View")
        viewMenu.addItem(makeActionItem("Library", actionId: "library", defaultKey: ""))
        viewMenu.addItem(makeActionItem("Develop", actionId: "develop", defaultKey: ""))
        viewItem.submenu = viewMenu
        mainMenu.addItem(viewItem)

        NSApp.mainMenu = mainMenu
    }

    private func makeActionItem(_ title: String, actionId: String, defaultKey: String) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: #selector(handleMenuItem(_:)), keyEquivalent: defaultKey)
        item.target = self
        item.representedObject = actionId
        menuItemsByAction[actionId] = item
        return item
    }

    private func syncMenus() {
        let modal = activeCloseGuardSheet != nil
        let states = runtime.fetchMenuState(workspaceModal: modal)
        for state in states {
            guard let item = menuItemsByAction[state.action] else { continue }
            item.isEnabled = state.enabled
            item.state = state.checked ? .on : .off
            if let key = state.key {
                item.keyEquivalent = key.key
                var mods: NSEvent.ModifierFlags = []
                if key.command { mods.insert(.command) }
                if key.shift { mods.insert(.shift) }
                if key.option { mods.insert(.option) }
                if key.control { mods.insert(.control) }
                item.keyEquivalentModifierMask = mods
            }
        }
    }

    @objc private func handleMenuItem(_ sender: NSMenuItem) {
        guard let actionId = sender.representedObject as? String else { return }
        if actionId == "close" {
            _ = attemptClose(fromTerminate: false)
        } else {
            runtime.invokeMenuAction(actionId)
        }
    }

    // MARK: - AppRuntimeObserver

    public func runtimeDidUpdate(dirty: DirtyFlags, snapshot: WorkspaceSnapshot) {
        let nextScreen: String
        if !snapshot.hasCatalog && snapshot.module == "library" {
            nextScreen = "welcome"
        } else if snapshot.module == "develop" {
            nextScreen = "develop"
        } else {
            nextScreen = "library"
        }

        if nextScreen != activeScreenMode {
            activeScreenMode = nextScreen
            welcomeView.isHidden = (nextScreen != "welcome")
            libraryController.view.isHidden = (nextScreen != "library")
            developController.view.isHidden = (nextScreen != "develop")
            developController.viewportView.setActiveForDevelop(nextScreen == "develop")
            if nextScreen == "develop" {
                developController.viewportView.attachIfNeeded()
                developController.viewportView.presentNow()
            }
        }

        titleLabel.stringValue = snapshot.hasCatalog && !snapshot.catalogName.isEmpty
            ? snapshot.catalogName
            : "RAWmakase"
        statusPillLabel.stringValue = snapshot.hasCatalog ? snapshot.statusLine : ""

        libraryModeButton.isHidden = !snapshot.hasCatalog
        developModeButton.isHidden = !snapshot.hasCatalog
        libraryModeButton.style = (nextScreen == "library") ? .primary : .secondary
        developModeButton.style = (nextScreen == "develop") ? .primary : .secondary
        libraryModeButton.isEnabled = snapshot.hasCatalog && !snapshot.busy
        developModeButton.isEnabled = snapshot.hasCatalog && !snapshot.busy && (snapshot.selectedPhotoId != nil || snapshot.develop.photoId != nil)

        if nextScreen == "library", dirty.contains(.library) || dirty.contains(.libraryThumbs) || dirty.contains(.workspace) {
            libraryController.reload(
                snapshot: snapshot,
                thumbsOnly: dirty.contains(.libraryThumbs) && !dirty.contains(.library) && !dirty.contains(.workspace)
            )
        }

        if nextScreen == "develop", dirty.contains(.developParams) || dirty.contains(.developSurface) || dirty.contains(.workspace) {
            developController.update(snapshot: snapshot, surfaceChanged: dirty.contains(.developSurface))
        }

        if dirty.contains(.closeGuard), let sheet = activeCloseGuardSheet {
            if !snapshot.closeGuard.askingToQuit && !snapshot.closeGuard.confirmingWork {
                dismissCloseGuardSheet()
            } else {
                sheet.update(mode: sheet.mode, snapshot: snapshot)
            }
        }

        if dirty.contains(.menus) {
            syncMenus()
        }
    }

    public func runtimeDidRequestCloseGuard(modal: QuitDecision, snapshot: WorkspaceSnapshot) {
        presentCloseGuardSheet(mode: modal, snapshot: snapshot)
    }

    public func runtimeDidRequestExitNow() {
        dismissCloseGuardSheet()
        // Always re-enter `attemptClose` so a late save failure still presents
        // the save-failed close guard rather than discarding dirty edits.
        _ = attemptClose(fromTerminate: terminationPendingReply)
    }

    public func runtimeDidBecomePoisoned() {
        dismissCloseGuardSheet()
        let detail = runtime.lastError() ?? "An internal error occurred."
        statusPillLabel.stringValue = "Internal error — please restart RAWmakase"
        runtime.emergencyCleanupAndDestroy()
        if ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] == nil {
            let alert = NSAlert()
            alert.alertStyle = .critical
            alert.messageText = "RAWmakase encountered an internal error"
            alert.informativeText = "\(detail)\n\nRAWmakase will now quit safely without overwriting your edits."
            alert.runModal()
            exit(1)
        }
    }

    // MARK: - Sheet-safe close guard & termination

    /// Unified close/quit entry point used by window close button, `Cmd+W`,
    /// `Cmd+Q`, Dock quit, and macOS logout (`applicationShouldTerminate`).
    /// Returns `true` when closing may proceed immediately, `false` when deferred.
    @discardableResult
    public func attemptClose(fromTerminate: Bool) -> Bool {
        if runtime.lifecycle != .running {
            if terminationPendingReply {
                sendTerminateReply(true)
            }
            return true
        }
        runtime.cancelActiveHostPanels()
        let decision = runtime.requestClose()
        switch decision {
        case .allow, .exitNow:
            dismissCloseGuardSheet()
            if terminationPendingReply {
                // Resolving a previously deferred `.terminateLater`: reply to AppKit.
                finishExit()
                return true
            } else if fromTerminate {
                // Synchronous `.terminateNow` path inside `applicationShouldTerminate`.
                runtime.terminateCleanly()
                return true
            } else {
                finishExit()
                return true
            }
        case .deferConfirmQuit, .deferPendingWork:
            if fromTerminate {
                terminationPendingReply = true
            }
            if let snap = runtime.fetchSnapshot() ?? runtime.latestSnapshot {
                presentCloseGuardSheet(mode: decision, snapshot: snap)
            }
            return false
        case .none:
            return false
        }
    }

    public func presentCloseGuardSheet(mode: QuitDecision, snapshot: WorkspaceSnapshot) {
        guard let window else { return }
        if let existing = activeCloseGuardSheet {
            existing.update(mode: mode, snapshot: snapshot)
            return
        }
        let sheet = CloseGuardSheetController(mode: mode, snapshot: snapshot)
        sheet.onAction = { [weak self] action in
            self?.handleCloseGuardAction(action)
        }
        activeCloseGuardSheet = sheet
        sheet.present(over: window)
        syncMenus()
    }

    public func dismissCloseGuardSheet() {
        guard let sheet = activeCloseGuardSheet else { return }
        sheet.dismiss()
        activeCloseGuardSheet = nil
        syncMenus()
    }

    public func handleCloseGuardAction(_ action: CloseGuardSheetController.Action) {
        switch action {
        case .keepEditing:
            _ = runtime.answerQuit(quit: false)
            runtime.keepEditing()
            dismissCloseGuardSheet()
            if terminationPendingReply {
                sendTerminateReply(false)
            }
        case .confirmQuit:
            let decision = runtime.answerQuit(quit: true)
            dismissCloseGuardSheet()
            if decision == .exitNow {
                _ = attemptClose(fromTerminate: terminationPendingReply)
            }
        case .closeAnyway:
            let decision = runtime.closeAnyway()
            dismissCloseGuardSheet()
            if decision == .exitNow || decision == .allow {
                _ = attemptClose(fromTerminate: terminationPendingReply)
            }
        case .closeWithoutSaving:
            let decision = runtime.closeWithoutSaving()
            dismissCloseGuardSheet()
            if decision == .exitNow || decision == .allow {
                _ = attemptClose(fromTerminate: terminationPendingReply)
            }
        }
    }

    private func sendTerminateReply(_ shouldTerminate: Bool) {
        terminationPendingReply = false
        if let onTerminateReply {
            onTerminateReply(shouldTerminate)
        } else {
            NSApp.reply(toApplicationShouldTerminate: shouldTerminate)
        }
    }

    private func finishExit() {
        runtime.terminateCleanly()
        if terminationPendingReply {
            sendTerminateReply(true)
        } else if let onWindowExit {
            onWindowExit()
        } else {
            window?.orderOut(nil)
            NSApp.terminate(nil)
        }
    }

    public override func showWindow(_ sender: Any?) {
        super.showWindow(sender)
        window?.contentView?.layoutSubtreeIfNeeded()
        if activeScreenMode == "develop" {
            developController.viewportView.attachIfNeeded()
            developController.viewportView.presentNow()
        }
    }

    // MARK: - NSWindowDelegate

    public func windowShouldClose(_ sender: NSWindow) -> Bool {
        attemptClose(fromTerminate: false)
    }

    public func windowDidBecomeKey(_ notification: Notification) {
        runtime.hostState.focused = true
        if activeScreenMode == "develop",
           let window,
           window.isVisible
        {
            developController.viewportView.attachIfNeeded()
            developController.viewportView.presentNow()
        }
        runtime.scheduleImmediateTick()
    }

    public func windowDidResignKey(_ notification: Notification) {
        runtime.hostState.focused = false
        runtime.scheduleImmediateTick()
    }

    public func windowDidChangeOcclusionState(_ notification: Notification) {
        guard let window else { return }
        let visible = window.occlusionState.contains(.visible)
        runtime.hostState.visible = visible
        if activeScreenMode == "develop", window.isVisible, visible {
            developController.viewportView.attachIfNeeded()
            developController.viewportView.presentNow()
        }
        runtime.scheduleImmediateTick()
    }

    public func windowDidEnterFullScreen(_ notification: Notification) {
        runtime.hostState.fullscreen = true
        runtime.scheduleImmediateTick()
    }

    public func windowDidExitFullScreen(_ notification: Notification) {
        runtime.hostState.fullscreen = false
        runtime.scheduleImmediateTick()
    }

    @objc private func handleQuitMenuItem() {
        _ = attemptClose(fromTerminate: false)
    }

    @objc private func switchToLibrary() {
        runtime.backToLibrary()
    }

    @objc private func switchToDevelop() {
        if let id = runtime.latestSnapshot?.selectedPhotoId {
            runtime.openDevelopPhoto(id)
        }
    }
}
