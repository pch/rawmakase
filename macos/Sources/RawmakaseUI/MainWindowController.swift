import AppKit
import CRAWmakaseFFI
import RawmakaseCore
import RawmakaseViewport

/// Primary native macOS application window controller owning the unified dark
/// top bar, Welcome / Library / Develop content switcher, shared
/// `DevelopViewportNSView` (mounted into Library Loupe or Develop with zero
/// layer contention), dynamic `NSMenu` synchronized to `AppCore::keymap`,
/// global keyboard shortcut routing with strict `textFocused` guarding, and
/// sheet-safe close-guard coordination.
@MainActor
public final class MainWindowController: NSWindowController,
    NSWindowDelegate,
    AppRuntimeObserver
{
    public let runtime: AppRuntime
    public let sharedViewportView: DevelopViewportNSView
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
    private var viewportMountTarget: String = ""
    nonisolated(unsafe) private var keyEventMonitor: Any?

    /// Optional hook for tests to observe `NSApp.reply(toApplicationShouldTerminate:)`
    /// without terminating the `xctest` host process.
    public var onTerminateReply: ((Bool) -> Void)?
    /// Optional hook for tests to intercept exit/termination instead of calling
    /// `NSApp.terminate(nil)`.
    public var onWindowExit: (() -> Void)?

    public init(runtime: AppRuntime, frame: NSRect = NSRect(x: 0, y: 0, width: 1360, height: 840)) {
        self.runtime = runtime
        self.sharedViewportView = DevelopViewportNSView(runtime: runtime)
        self.libraryController = LibraryGridViewController(runtime: runtime)
        self.developController = DevelopViewController(runtime: runtime, viewportView: sharedViewportView)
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
        window.minSize = NSSize(width: 960, height: 640)
        window.isReleasedWhenClosed = false

        super.init(window: window)
        window.delegate = self
        runtime.mainWindow = window
        runtime.observer = self

        setupLayout(in: window)
        setupActions()
        installMainMenu()
        installKeyboardMonitor()
        runtime.tickNow()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    deinit {
        if let keyEventMonitor {
            NSEvent.removeMonitor(keyEventMonitor)
        }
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
        contentContainer.frame = NSRect(
            x: 0,
            y: 0,
            width: max(root.bounds.width, 960),
            height: max(root.bounds.height - 44, 600)
        )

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

    /// Mounts the single shared `DevelopViewportNSView` into either Develop or
    /// Library Loupe so only one `CAMetalLayer` is ever bound to `ViewportPresenter`.
    private func mountViewport(target: String) {
        guard viewportMountTarget != target else { return }
        viewportMountTarget = target
        sharedViewportView.removeFromSuperview()
        let hostContainer: NSView? = switch target {
        case "develop": developController.stageContainer
        case "loupe": libraryController.loupeContainer
        default: nil
        }
        if let container = hostContainer {
            sharedViewportView.translatesAutoresizingMaskIntoConstraints = false
            container.addSubview(sharedViewportView)
            NSLayoutConstraint.activate([
                sharedViewportView.leadingAnchor.constraint(equalTo: container.leadingAnchor),
                sharedViewportView.trailingAnchor.constraint(equalTo: container.trailingAnchor),
                sharedViewportView.topAnchor.constraint(equalTo: container.topAnchor),
                sharedViewportView.bottomAnchor.constraint(equalTo: container.bottomAnchor),
            ])
            sharedViewportView.setActiveForDevelop(true)
            sharedViewportView.attachIfNeeded()
            sharedViewportView.presentNow()
        } else {
            sharedViewportView.setActiveForDevelop(false)
        }
    }

    // MARK: - Authoritative Keyboard Shortcut Routing (via AppCore::keymap)

    private func installKeyboardMonitor() {
        keyEventMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            let eventWindowNumber = event.windowNumber
            let keyName = Self.mapKeyName(event)
            let mods = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            let handled = MainActor.assumeIsolated { () -> Bool in
                guard let self,
                      let window = self.window,
                      window.windowNumber == eventWindowNumber,
                      self.activeCloseGuardSheet == nil,
                      let keyName
                else {
                    return false
                }
                self.runtime.syncTextFocus(from: window)
                return self.runtime.dispatchKey(
                    name: keyName,
                    cmd: mods.contains(.command),
                    ctrl: mods.contains(.control),
                    alt: mods.contains(.option),
                    shift: mods.contains(.shift)
                )
            }
            return handled ? nil : event
        }
    }

    public nonisolated static func mapKeyName(_ event: NSEvent) -> String? {
        switch event.keyCode {
        case 36, 76: return "enter"
        case 48: return "tab"
        case 49: return "space"
        case 51: return "backspace"
        case 53: return "escape"
        case 117: return "delete"
        case 123: return "left"
        case 124: return "right"
        case 125: return "down"
        case 126: return "up"
        case 115: return "home"
        case 119: return "end"
        case 116: return "page_up"
        case 121: return "page_down"
        case 122: return "f1"
        case 120: return "f2"
        case 99: return "f3"
        case 118: return "f4"
        case 96: return "f5"
        case 97: return "f6"
        case 98: return "f7"
        case 100: return "f8"
        case 101: return "f9"
        case 109: return "f10"
        case 103: return "f11"
        case 111: return "f12"
        default:
            guard let chars = event.charactersIgnoringModifiers, !chars.isEmpty else { return nil }
            return String(chars.prefix(1))
        }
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
        viewMenu.addItem(.separator())
        viewMenu.addItem(makeActionItem("Show Left Panel", actionId: "sidebar", defaultKey: ""))
        viewMenu.addItem(makeActionItem("Show Right Panel", actionId: "inspector", defaultKey: ""))
        viewMenu.addItem(makeActionItem("Show Filmstrip", actionId: "filmstrip", defaultKey: ""))
        viewMenu.addItem(.separator())
        viewMenu.addItem(makeActionItem("Show Vectorscope", actionId: "vectorscope", defaultKey: ""))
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

        let desiredViewportTarget: String
        if nextScreen == "develop" {
            desiredViewportTarget = "develop"
        } else if nextScreen == "library" && snapshot.libraryView == "loupe" {
            desiredViewportTarget = "loupe"
        } else {
            desiredViewportTarget = ""
        }

        if nextScreen != activeScreenMode {
            activeScreenMode = nextScreen
            welcomeView.isHidden = (nextScreen != "welcome")
            libraryController.view.isHidden = (nextScreen != "library")
            developController.view.isHidden = (nextScreen != "develop")
        }

        mountViewport(target: desiredViewportTarget)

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

        if nextScreen == "library",
           dirty.contains(.library) || dirty.contains(.libraryThumbs) || dirty.contains(.librarySidebar) || dirty.contains(.workspace)
        {
            libraryController.reload(
                snapshot: snapshot,
                thumbsOnly: dirty.contains(.libraryThumbs) && !dirty.contains(.library) && !dirty.contains(.librarySidebar) && !dirty.contains(.workspace),
                sidebarChanged: dirty.contains(.librarySidebar) || dirty.contains(.library) || dirty.contains(.workspace)
            )
            if desiredViewportTarget == "loupe" && dirty.contains(.developSurface) {
                sharedViewportView.presentNow()
            }
        }

        if nextScreen == "develop",
           dirty.contains(.developParams) || dirty.contains(.developPanels) || dirty.contains(.developSurface) || dirty.contains(.scopes) || dirty.contains(.workspace) || dirty.contains(.libraryThumbs)
        {
            developController.update(
                snapshot: snapshot,
                dirty: dirty,
                surfaceChanged: dirty.contains(.developSurface)
            )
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
                finishExit()
                return true
            } else if fromTerminate {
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
        if !viewportMountTarget.isEmpty {
            sharedViewportView.attachIfNeeded()
            sharedViewportView.presentNow()
        }
    }

    // MARK: - NSWindowDelegate

    public func windowShouldClose(_ sender: NSWindow) -> Bool {
        attemptClose(fromTerminate: false)
    }

    public func windowDidBecomeKey(_ notification: Notification) {
        runtime.hostState.focused = true
        if !viewportMountTarget.isEmpty,
           let window,
           window.isVisible
        {
            sharedViewportView.attachIfNeeded()
            sharedViewportView.presentNow()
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
        if !viewportMountTarget.isEmpty, window.isVisible, visible {
            sharedViewportView.attachIfNeeded()
            sharedViewportView.presentNow()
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
