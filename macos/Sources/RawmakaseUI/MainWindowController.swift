import AppKit
import CRAWmakaseFFI
import RawmakaseCore
import RawmakaseViewport
import SwiftUI

private extension NSToolbarItem.Identifier {
    static let status = NSToolbarItem.Identifier("RAWmakase.Toolbar.Status")
    static let modeSwitcher = NSToolbarItem.Identifier("RAWmakase.Toolbar.ModeSwitcher")
    static let filmstripToggle = NSToolbarItem.Identifier("RAWmakase.Toolbar.FilmstripToggle")
    static let rightPanelToggle = NSToolbarItem.Identifier("RAWmakase.Toolbar.RightPanelToggle")
}

@MainActor
@Observable
private final class ToolbarModeModel {
    var selectedModule: String = "library"
    var disabled: Bool = false
    var canDevelop: Bool = false
    var onSelect: ((String) -> Void)?
}

private struct ToolbarModePickerView: View {
    var model: ToolbarModeModel

    var body: some View {
        HStack(spacing: 4) {
            Toggle(isOn: Binding(
                get: { model.selectedModule == "library" },
                set: { on in
                    if on && model.selectedModule != "library" {
                        model.selectedModule = "library"
                        model.onSelect?("library")
                    }
                }
            )) {
                Text("Library")
                    .frame(minWidth: 54)
            }
            .toggleStyle(.button)
            .controlSize(.small)
            .accessibilityIdentifier("topbar.library")

            Toggle(isOn: Binding(
                get: { model.selectedModule == "develop" },
                set: { on in
                    if on && model.selectedModule != "develop" && model.canDevelop {
                        model.selectedModule = "develop"
                        model.onSelect?("develop")
                    }
                }
            )) {
                Text("Develop")
                    .frame(minWidth: 54)
            }
            .toggleStyle(.button)
            .controlSize(.small)
            .disabled(!model.canDevelop)
            .accessibilityIdentifier("topbar.develop")
        }
        .disabled(model.disabled)
        .environment(\.colorScheme, .dark)
        .accessibilityIdentifier("topbar.modeSwitcher")
    }
}

/// Primary native macOS application window controller implementing RAWmakase's
/// 1:1 `egui` workspace layout with authentic AppKit chrome:
///
/// - **Real `NSToolbar` (`.unified`)**: native macOS traffic-light positioning,
///   native double-click titlebar zoom/minimize, native window drag, built-in
///   `.toggleSidebar` + `.sidebarTrackingSeparator`, activity indicator & status
///   line, native `NSSegmentedControl` (`Library | Develop`), and Filmstrip (`F6`)
///   / Right Panel (`F8`) toggles.
/// - **Real `NSSplitViewController`**: full-height shared Left Sidebar
///   (`library-sidebar`, 200–500 pt resizable, `WorkspacePanel::Left`) identical
///   in BOTH Library and Develop.
/// - **Shared Filmstrip + Shared Status Bar**: running full width right of the
///   Left Sidebar (including under the right panels, matching `workspace.rs`).
/// - **Dynamic `NSMenu`** synced to `AppCore::keymap`, authoritative keyboard
///   dispatch via `rm_dispatch_key_event`, and sheet-safe close guard.
@MainActor
public final class MainWindowController: NSWindowController,
    NSWindowDelegate,
    NSToolbarDelegate,
    AppRuntimeObserver
{
    public let runtime: AppRuntime
    public let sharedSidebarModel = LibrarySidebarModel()
    public let sharedViewportView: DevelopViewportNSView
    public let welcomeView = WelcomeView(frame: .zero)
    public let libraryController: LibraryGridViewController
    public let developController: DevelopViewController
    public let sharedFilmstripController: FilmstripViewController

    private let splitViewController = NSSplitViewController()
    private let sidebarVC = NSViewController()
    private let workspaceContentVC = NSViewController()
    private var sidebarSplitItem: NSSplitViewItem!
    private var contentSplitItem: NSSplitViewItem!

    private let activeWorkspaceContainer = NSView()
    private let moduleStageContainer = NSView()
    private var filmstripHeightConstraint: NSLayoutConstraint?
    private var statusBarHeightConstraint: NSLayoutConstraint?

    // Shared bottom status bar (`STATUS_HEIGHT = 26`, visible with filmstrip)
    private let statusBarView: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.bar.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let statusBarLeftLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.caption
        l.textColor = DesignTokens.Tone.secondary
        l.lineBreakMode = .byTruncatingTail
        l.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let autoAdvanceCheckbox: NSButton = {
        let b = NSButton(checkboxWithTitle: "Auto Advance", target: nil, action: nil)
        b.controlSize = .small
        b.translatesAutoresizingMaskIntoConstraints = false
        return b
    }()

    private let statusBarRightLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.caption
        l.textColor = DesignTokens.Tone.secondary
        l.alignment = .right
        l.setContentHuggingPriority(.required, for: .horizontal)
        l.setContentCompressionResistancePriority(.required, for: .horizontal)
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    // Real native NSToolbar controls
    private let modeModel = ToolbarModeModel()
    private var modeHostingView: NSHostingView<ToolbarModePickerView>?
    private let toolbarSpinner: NSProgressIndicator
    private let toolbarStatusLabel: NSTextField
    private let filmstripToggleButton: NSButton
    private let rightPanelToggleButton: NSButton

    public private(set) var activeCloseGuardSheet: CloseGuardSheetController?
    private var menuItemsByAction: [String: NSMenuItem] = [:]
    private var terminationPendingReply = false
    private var activeScreenMode: String = ""
    private var viewportMountTarget: String = ""
    private var syncingSidebarCollapse = false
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
        self.libraryController = LibraryGridViewController(runtime: runtime, sidebarModel: sharedSidebarModel)
        self.developController = DevelopViewController(runtime: runtime, viewportView: sharedViewportView)
        self.sharedFilmstripController = FilmstripViewController(runtime: runtime, opensInDevelopOnClick: false)

        self.toolbarSpinner = NSProgressIndicator()
        self.toolbarStatusLabel = NSTextField(labelWithString: "")
        self.filmstripToggleButton = NSButton()
        self.rightPanelToggleButton = NSButton()

        let window = NSWindow(
            contentRect: frame,
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        window.title = "RAWmakase"
        window.titleVisibility = .hidden
        window.toolbarStyle = .unified
        window.appearance = DesignTokens.darkAppearance()
        NSApp.appearance = DesignTokens.darkAppearance()
        window.backgroundColor = DesignTokens.Tone.window
        window.minSize = NSSize(width: 960, height: 640)
        window.isReleasedWhenClosed = false

        super.init(window: window)
        window.delegate = self
        runtime.mainWindow = window
        runtime.observer = self

        configureToolbarControls()
        setupSplitViewHierarchy()
        window.contentViewController = splitViewController
        window.setContentSize(frame.size)

        let toolbar = NSToolbar(identifier: "RAWmakase.MainToolbar")
        toolbar.delegate = self
        toolbar.displayMode = .iconOnly
        toolbar.allowsUserCustomization = false
        toolbar.autosavesConfiguration = false
        window.toolbar = toolbar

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

    private func configureToolbarControls() {
        modeModel.onSelect = { [weak self] module in
            self?.handleModeSelection(module)
        }
        let host = NSHostingView(rootView: ToolbarModePickerView(model: modeModel))
        host.appearance = DesignTokens.darkAppearance()
        host.frame = NSRect(x: 0, y: 0, width: 148, height: 24)
        self.modeHostingView = host

        toolbarSpinner.style = .spinning
        toolbarSpinner.controlSize = .small
        toolbarSpinner.isDisplayedWhenStopped = false
        toolbarSpinner.translatesAutoresizingMaskIntoConstraints = false

        toolbarStatusLabel.font = DesignTokens.Font.caption
        toolbarStatusLabel.textColor = DesignTokens.Tone.secondary
        toolbarStatusLabel.lineBreakMode = .byTruncatingTail
        toolbarStatusLabel.translatesAutoresizingMaskIntoConstraints = false

        filmstripToggleButton.appearance = DesignTokens.darkAppearance()
        filmstripToggleButton.bezelStyle = .toolbar
        filmstripToggleButton.image = NSImage(
            systemSymbolName: "rectangle.bottomthird.inset.filled",
            accessibilityDescription: "Toggle Filmstrip"
        )
        filmstripToggleButton.target = self
        filmstripToggleButton.action = #selector(handleToggleFilmstrip)
        filmstripToggleButton.toolTip = "Show or Hide Filmstrip · F6"
        filmstripToggleButton.setAccessibilityIdentifier("topbar.toggleFilmstrip")

        rightPanelToggleButton.appearance = DesignTokens.darkAppearance()
        rightPanelToggleButton.bezelStyle = .toolbar
        rightPanelToggleButton.image = NSImage(
            systemSymbolName: "sidebar.right",
            accessibilityDescription: "Toggle Right Panel"
        )
        rightPanelToggleButton.target = self
        rightPanelToggleButton.action = #selector(handleToggleRightPanel)
        rightPanelToggleButton.toolTip = "Show or Hide Right Panel · F8"
        rightPanelToggleButton.setAccessibilityIdentifier("topbar.toggleRightPanel")
    }

    private func setupSplitViewHierarchy() {
        // 1. Shared Full-Height Left Sidebar (`library-sidebar`, 260 pt, 200..500 resizable)
        let sidebarRoot = NSView(frame: NSRect(x: 0, y: 0, width: 260, height: 840))
        sidebarRoot.appearance = DesignTokens.darkAppearance()
        sidebarRoot.wantsLayer = true
        sidebarRoot.layer?.backgroundColor = DesignTokens.Tone.window.cgColor
        sidebarVC.view = sidebarRoot

        let sidebarHost = NSHostingView(rootView: LibrarySidebarView(runtime: runtime, model: sharedSidebarModel))
        sidebarHost.appearance = DesignTokens.darkAppearance()
        sidebarHost.translatesAutoresizingMaskIntoConstraints = false
        sidebarRoot.addSubview(sidebarHost)
        NSLayoutConstraint.activate([
            sidebarHost.leadingAnchor.constraint(equalTo: sidebarRoot.leadingAnchor),
            sidebarHost.trailingAnchor.constraint(equalTo: sidebarRoot.trailingAnchor),
            sidebarHost.topAnchor.constraint(equalTo: sidebarRoot.safeAreaLayoutGuide.topAnchor),
            sidebarHost.bottomAnchor.constraint(equalTo: sidebarRoot.bottomAnchor),
        ])

        // 2. Main Workspace Content (Welcome OR Active Workspace [Module Stage + Shared Filmstrip + Status Bar])
        let contentRoot = NSView(frame: NSRect(x: 0, y: 0, width: 1100, height: 840))
        contentRoot.appearance = DesignTokens.darkAppearance()
        contentRoot.wantsLayer = true
        contentRoot.layer?.backgroundColor = DesignTokens.Tone.well.cgColor
        workspaceContentVC.view = contentRoot

        activeWorkspaceContainer.translatesAutoresizingMaskIntoConstraints = false
        moduleStageContainer.translatesAutoresizingMaskIntoConstraints = false

        let libView = libraryController.view
        libView.translatesAutoresizingMaskIntoConstraints = false
        let devView = developController.view
        devView.translatesAutoresizingMaskIntoConstraints = false

        moduleStageContainer.addSubview(libView)
        moduleStageContainer.addSubview(devView)
        pinEdges(libView, to: moduleStageContainer)
        pinEdges(devView, to: moduleStageContainer)

        let filmstripView = sharedFilmstripController.view
        filmstripView.translatesAutoresizingMaskIntoConstraints = false

        let statusDivider = NSView()
        statusDivider.wantsLayer = true
        statusDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        statusDivider.translatesAutoresizingMaskIntoConstraints = false

        statusBarView.addSubview(statusDivider)
        statusBarView.addSubview(statusBarLeftLabel)
        statusBarView.addSubview(autoAdvanceCheckbox)
        statusBarView.addSubview(statusBarRightLabel)

        activeWorkspaceContainer.addSubview(moduleStageContainer)
        activeWorkspaceContainer.addSubview(filmstripView)
        activeWorkspaceContainer.addSubview(statusBarView)

        contentRoot.addSubview(welcomeView)
        contentRoot.addSubview(activeWorkspaceContainer)

        let filmH = filmstripView.heightAnchor.constraint(equalToConstant: 84)
        filmH.priority = .init(999)
        let statusH = statusBarView.heightAnchor.constraint(equalToConstant: 26)
        statusH.priority = .init(999)
        self.filmstripHeightConstraint = filmH
        self.statusBarHeightConstraint = statusH

        NSLayoutConstraint.activate([
            welcomeView.leadingAnchor.constraint(equalTo: contentRoot.leadingAnchor),
            welcomeView.trailingAnchor.constraint(equalTo: contentRoot.trailingAnchor),
            welcomeView.topAnchor.constraint(equalTo: contentRoot.safeAreaLayoutGuide.topAnchor),
            welcomeView.bottomAnchor.constraint(equalTo: contentRoot.bottomAnchor),

            activeWorkspaceContainer.leadingAnchor.constraint(equalTo: contentRoot.leadingAnchor),
            activeWorkspaceContainer.trailingAnchor.constraint(equalTo: contentRoot.trailingAnchor),
            activeWorkspaceContainer.topAnchor.constraint(equalTo: contentRoot.safeAreaLayoutGuide.topAnchor),
            activeWorkspaceContainer.bottomAnchor.constraint(equalTo: contentRoot.bottomAnchor),

            moduleStageContainer.leadingAnchor.constraint(equalTo: activeWorkspaceContainer.leadingAnchor),
            moduleStageContainer.trailingAnchor.constraint(equalTo: activeWorkspaceContainer.trailingAnchor),
            moduleStageContainer.topAnchor.constraint(equalTo: activeWorkspaceContainer.topAnchor),
            moduleStageContainer.bottomAnchor.constraint(equalTo: filmstripView.topAnchor),

            filmstripView.leadingAnchor.constraint(equalTo: activeWorkspaceContainer.leadingAnchor),
            filmstripView.trailingAnchor.constraint(equalTo: activeWorkspaceContainer.trailingAnchor),
            filmstripView.bottomAnchor.constraint(equalTo: statusBarView.topAnchor),
            filmH,

            statusBarView.leadingAnchor.constraint(equalTo: activeWorkspaceContainer.leadingAnchor),
            statusBarView.trailingAnchor.constraint(equalTo: activeWorkspaceContainer.trailingAnchor),
            statusBarView.bottomAnchor.constraint(equalTo: activeWorkspaceContainer.bottomAnchor),
            statusH,

            statusDivider.leadingAnchor.constraint(equalTo: statusBarView.leadingAnchor),
            statusDivider.trailingAnchor.constraint(equalTo: statusBarView.trailingAnchor),
            statusDivider.topAnchor.constraint(equalTo: statusBarView.topAnchor),
            statusDivider.heightAnchor.constraint(equalToConstant: 1),

            statusBarLeftLabel.leadingAnchor.constraint(equalTo: statusBarView.leadingAnchor, constant: 12),
            statusBarLeftLabel.trailingAnchor.constraint(lessThanOrEqualTo: autoAdvanceCheckbox.leadingAnchor, constant: -12),
            statusBarLeftLabel.centerYAnchor.constraint(equalTo: statusBarView.centerYAnchor),

            autoAdvanceCheckbox.trailingAnchor.constraint(equalTo: statusBarRightLabel.leadingAnchor, constant: -12),
            autoAdvanceCheckbox.centerYAnchor.constraint(equalTo: statusBarView.centerYAnchor),

            statusBarRightLabel.trailingAnchor.constraint(equalTo: statusBarView.trailingAnchor, constant: -12),
            statusBarRightLabel.centerYAnchor.constraint(equalTo: statusBarView.centerYAnchor),
        ])

        sidebarSplitItem = NSSplitViewItem(sidebarWithViewController: sidebarVC)
        sidebarSplitItem.canCollapse = true
        sidebarSplitItem.minimumThickness = 200
        sidebarSplitItem.maximumThickness = 500
        sidebarSplitItem.holdingPriority = .init(260)

        contentSplitItem = NSSplitViewItem(viewController: workspaceContentVC)
        contentSplitItem.minimumThickness = 600
        contentSplitItem.holdingPriority = .init(200)

        splitViewController.view.appearance = DesignTokens.darkAppearance()
        splitViewController.addSplitViewItem(sidebarSplitItem)
        splitViewController.addSplitViewItem(contentSplitItem)
        splitViewController.splitView.setPosition(260, ofDividerAt: 0)
    }

    private func pinEdges(_ child: NSView, to parent: NSView) {
        NSLayoutConstraint.activate([
            child.leadingAnchor.constraint(equalTo: parent.leadingAnchor),
            child.trailingAnchor.constraint(equalTo: parent.trailingAnchor),
            child.topAnchor.constraint(equalTo: parent.topAnchor),
            child.bottomAnchor.constraint(equalTo: parent.bottomAnchor),
        ])
    }

    private func setupActions() {
        welcomeView.onOpenCatalog = { [weak self] in
            self?.runtime.promptOpenCatalog()
        }
        welcomeView.onNewCatalog = { [weak self] in
            self?.runtime.promptCreateCatalog()
        }
        autoAdvanceCheckbox.target = self
        autoAdvanceCheckbox.action = #selector(handleAutoAdvanceToggled)
        autoAdvanceCheckbox.setAccessibilityIdentifier("statusBar.autoAdvance")

        sharedFilmstripController.onBeforeNavigate = { [weak self] in
            self?.libraryController.commitPendingMetadataDrafts() ?? true
        }
    }

    // MARK: - NSToolbarDelegate

    public func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        [
            .toggleSidebar,
            .sidebarTrackingSeparator,
            .status,
            .flexibleSpace,
            .modeSwitcher,
            .filmstripToggle,
            .rightPanelToggle,
        ]
    }

    public func toolbarAllowedItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
        toolbarDefaultItemIdentifiers(toolbar)
    }

    public func toolbar(
        _ toolbar: NSToolbar,
        itemForItemIdentifier itemIdentifier: NSToolbarItem.Identifier,
        willBeInsertedIntoToolbar flag: Bool
    ) -> NSToolbarItem? {
        switch itemIdentifier {
        case .toggleSidebar:
            let item = NSToolbarItem(itemIdentifier: .toggleSidebar)
            item.label = "Sidebar"
            item.toolTip = "Show or Hide Left Panel · F7"
            item.image = NSImage(systemSymbolName: "sidebar.left", accessibilityDescription: "Toggle Sidebar")
            item.target = self
            item.action = #selector(handleToggleLeftPanel)
            return item

        case .status:
            let item = NSToolbarItem(itemIdentifier: .status)
            item.label = "Status"
            item.isBordered = false
            let stack = NSStackView(views: [toolbarSpinner, toolbarStatusLabel])
            stack.orientation = .horizontal
            stack.alignment = .centerY
            stack.spacing = 6
            stack.translatesAutoresizingMaskIntoConstraints = false
            item.view = stack
            return item

        case .modeSwitcher:
            let item = NSToolbarItem(itemIdentifier: .modeSwitcher)
            item.label = "Module"
            item.isBordered = false
            item.view = modeHostingView
            return item

        case .filmstripToggle:
            let item = NSToolbarItem(itemIdentifier: .filmstripToggle)
            item.label = "Filmstrip"
            item.toolTip = "Show or Hide Filmstrip · F6"
            item.view = filmstripToggleButton
            return item

        case .rightPanelToggle:
            let item = NSToolbarItem(itemIdentifier: .rightPanelToggle)
            item.label = "Inspector"
            item.toolTip = "Show or Hide Right Panel · F8"
            item.view = rightPanelToggleButton
            return item

        default:
            return nil
        }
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
            let physicalName = Self.mapPhysicalKeyName(event.keyCode)
            let mods = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            let isRepeat = event.isARepeat
            let handled = MainActor.assumeIsolated { () -> Bool in
                guard let self,
                      let window = self.window,
                      window.windowNumber == eventWindowNumber,
                      self.activeCloseGuardSheet == nil,
                      (keyName != nil || physicalName != nil)
                else {
                    return false
                }
                self.runtime.syncTextFocus(from: window)
                if !self.runtime.hostState.textFocused {
                    _ = self.libraryController.commitPendingMetadataDrafts()
                }
                return self.runtime.dispatchKey(
                    name: keyName ?? "",
                    physical: physicalName,
                    cmd: mods.contains(.command),
                    ctrl: mods.contains(.control),
                    alt: mods.contains(.option),
                    shift: mods.contains(.shift),
                    isRepeat: isRepeat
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

    /// Maps macOS virtual key codes (`Carbon` / `HIToolbox` ANSI layout) to
    /// physical key names so shifted number-row shortcuts (`Shift+1..9` -> `!..(`)
    /// and non-US keyboard layouts match `AppCore::keymap` physical bindings.
    public nonisolated static func mapPhysicalKeyName(_ keyCode: UInt16) -> String? {
        switch keyCode {
        case 0: return "a"
        case 1: return "s"
        case 2: return "d"
        case 3: return "f"
        case 4: return "h"
        case 5: return "g"
        case 6: return "z"
        case 7: return "x"
        case 8: return "c"
        case 9: return "v"
        case 11: return "b"
        case 12: return "q"
        case 13: return "w"
        case 14: return "e"
        case 15: return "r"
        case 16: return "y"
        case 17: return "t"
        case 18: return "1"
        case 19: return "2"
        case 20: return "3"
        case 21: return "4"
        case 22: return "6"
        case 23: return "5"
        case 24: return "="
        case 25: return "9"
        case 26: return "7"
        case 27: return "-"
        case 28: return "8"
        case 29: return "0"
        case 30: return "]"
        case 31: return "o"
        case 32: return "u"
        case 33: return "["
        case 34: return "i"
        case 35: return "p"
        case 37: return "l"
        case 38: return "j"
        case 40: return "k"
        case 42: return "\\"
        case 43: return ","
        case 44: return "/"
        case 45: return "n"
        case 46: return "m"
        case 47: return "."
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
        default: return nil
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
            activeWorkspaceContainer.isHidden = (nextScreen == "welcome")
            libraryController.view.isHidden = (nextScreen != "library")
            developController.view.isHidden = (nextScreen != "develop")
        }

        mountViewport(target: desiredViewportTarget)

        // Sync shared Left Sidebar collapse state (`NSSplitViewItem`)
        let wantSidebarCollapsed = !snapshot.hasCatalog || !snapshot.panelsLeft
        if sidebarSplitItem.isCollapsed != wantSidebarCollapsed && !syncingSidebarCollapse {
            syncingSidebarCollapse = true
            sidebarSplitItem.isCollapsed = wantSidebarCollapsed
            syncingSidebarCollapse = false
        }

        // Update native NSToolbar controls
        if snapshot.busy {
            toolbarSpinner.startAnimation(nil)
        } else {
            toolbarSpinner.stopAnimation(nil)
        }
        toolbarStatusLabel.stringValue = snapshot.hasCatalog ? snapshot.statusLine : ""

        modeHostingView?.isHidden = !snapshot.hasCatalog
        modeModel.selectedModule = (nextScreen == "develop") ? "develop" : "library"
        modeModel.disabled = !snapshot.hasCatalog || snapshot.busy
        modeModel.canDevelop = snapshot.selectedPhotoId != nil || snapshot.develop.photoId != nil
        filmstripToggleButton.isEnabled = snapshot.hasCatalog && !snapshot.busy
        rightPanelToggleButton.isEnabled = snapshot.hasCatalog && !snapshot.busy

        // Keep shared Left Sidebar data fresh in BOTH Library and Develop!
        sharedSidebarModel.currentModule = snapshot.module
        if snapshot.hasCatalog && (dirty.contains(.librarySidebar) || dirty.contains(.library) || dirty.contains(.workspace) || sharedSidebarModel.snapshot == nil) {
            if let side = runtime.fetchLibrarySidebar() {
                sharedSidebarModel.snapshot = side
            }
        }

        // Shared Filmstrip + Status Bar (full width right of Left Sidebar, matching `workspace.rs`)
        let showFilmstrip = snapshot.hasCatalog && snapshot.panelsFilmstrip
        let filmH = showFilmstrip ? sharedFilmstripController.preferredHeight(for: snapshot) : 0
        filmstripHeightConstraint?.constant = filmH
        sharedFilmstripController.view.isHidden = !showFilmstrip
        statusBarHeightConstraint?.constant = showFilmstrip ? 26 : 0
        statusBarView.isHidden = !showFilmstrip

        if snapshot.hasCatalog {
            sharedFilmstripController.reload(
                snapshot: snapshot,
                thumbsOnly: dirty.contains(.libraryThumbs) && !dirty.contains(.library) && !dirty.contains(.workspace)
            )
            updateStatusBar(snapshot: snapshot)
        }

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

    private func updateStatusBar(snapshot: WorkspaceSnapshot) {
        if snapshot.module == "develop" {
            autoAdvanceCheckbox.isHidden = true
            let dev = snapshot.develop
            let statusPart = dev.status.isEmpty ? (dev.loading ? "Loading RAW…" : "Ready") : dev.status
            statusBarLeftLabel.stringValue = "Display: \(snapshot.displayDescription)   ·   \(statusPart)"
            statusBarRightLabel.stringValue = dev.fileName.isEmpty ? "" : "\(dev.fileName)   ·   \(dev.zoomLabel)"
        } else {
            autoAdvanceCheckbox.isHidden = false
            autoAdvanceCheckbox.state = snapshot.autoAdvance ? .on : .off
            let sourceText = sharedSidebarModel.snapshot?.activeSourceName ?? "All Photographs"
            let selText = snapshot.selectedCount > 0 ? "  ·  \(snapshot.selectedCount) selected" : ""
            statusBarLeftLabel.stringValue = "\(sourceText)  ·  \(snapshot.visibleCount) of \(snapshot.totalCount) photographs\(selText)"
            statusBarRightLabel.stringValue = snapshot.statusLine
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
        toolbarStatusLabel.stringValue = "Internal error — please restart RAWmakase"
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

    /// Coordinates window close (`windowShouldClose`) and application quit
    /// (`applicationShouldTerminate`) with `AppCore`'s close guard.
    @discardableResult
    public func attemptClose(fromTerminate: Bool) -> Bool {
        if runtime.lifecycle != .running {
            if terminationPendingReply {
                sendTerminateReply(true)
            }
            return true
        }
        if !libraryController.commitPendingMetadataDrafts() {
            return false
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

    // MARK: - Toolbar & Control Actions

    @objc private func handleQuitMenuItem() {
        _ = attemptClose(fromTerminate: false)
    }

    private func handleModeSelection(_ module: String) {
        if module == "library" {
            runtime.backToLibrary()
        } else {
            guard libraryController.commitPendingMetadataDrafts() else {
                modeModel.selectedModule = "library"
                return
            }
            if let id = runtime.latestSnapshot?.selectedPhotoId ?? runtime.latestSnapshot?.develop.photoId {
                runtime.openDevelopPhoto(id)
            } else {
                modeModel.selectedModule = "library"
            }
        }
    }

    @objc private func handleToggleLeftPanel() {
        runtime.dispatchCommand(["type": "change_panels", "change": "left"])
    }

    @objc private func handleToggleFilmstrip() {
        runtime.dispatchCommand(["type": "change_panels", "change": "filmstrip"])
    }

    @objc private func handleToggleRightPanel() {
        runtime.dispatchCommand(["type": "change_panels", "change": "right"])
    }

    @objc private func handleAutoAdvanceToggled() {
        runtime.dispatchCommand([
            "type": "set_auto_advance",
            "enabled": autoAdvanceCheckbox.state == .on,
        ])
    }
}
