import AppKit
import RawmakaseCore
import SwiftUI

@MainActor
@Observable
public final class LibrarySidebarModel {
    public var snapshot: LibrarySidebarSnapshot?
    public var currentModule: String = "library"
    public var syncTargetCount: Int = 0
    public var presets: [PresetItemSnapshot] = []
    /// Flushes any unsaved Copy Name / Title / Caption draft in
    /// `LibraryMetadataPanelView`. Returns `true` if clean or saved
    /// successfully, `false` if a save failed (keeping the draft intact).
    public var commitPendingMetadataDrafts: (() -> Bool)?
    public init() {}
}

/// Real AppKit `NSButton` wrapper so sidebar footer actions keep native dark
/// `.push` chrome inside `NSSplitViewItem(sidebarWithViewController:)`.
private struct NativePushButton: NSViewRepresentable {
    let title: String
    let symbolName: String?
    let help: String
    let accessibilityId: String
    let action: () -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(action: action)
    }

    func makeNSView(context: Context) -> NSButton {
        let btn = NSButton(title: title, target: context.coordinator, action: #selector(Coordinator.invoke))
        btn.bezelStyle = .push
        btn.controlSize = .small
        btn.appearance = DesignTokens.darkAppearance()
        if let symbolName {
            btn.image = NSImage(systemSymbolName: symbolName, accessibilityDescription: title)
            btn.imagePosition = .imageLeading
        }
        btn.toolTip = help
        btn.setAccessibilityIdentifier(accessibilityId)
        return btn
    }

    func updateNSView(_ nsView: NSButton, context: Context) {
        nsView.title = title
        context.coordinator.action = action
    }

    @MainActor
    final class Coordinator: NSObject {
        var action: () -> Void
        init(action: @escaping () -> Void) { self.action = action }
        @objc func invoke() { action() }
    }
}

/// Real AppKit `NSSearchField` wrapper for authentic macOS search bars with
/// native loupe icon, clear button, focus ring, and `hostState.textFocused` sync.
struct NativeSearchField: NSViewRepresentable {
    let placeholder: String
    @Binding var text: String
    let runtime: AppRuntime
    var accessibilityId: String? = nil

    func makeCoordinator() -> Coordinator {
        Coordinator(self)
    }

    func makeNSView(context: Context) -> NSSearchField {
        let field = NSSearchField()
        field.placeholderString = placeholder
        field.controlSize = .small
        field.font = NSFont.systemFont(ofSize: 12)
        field.delegate = context.coordinator
        field.sendsSearchStringImmediately = true
        field.sendsWholeSearchString = false
        if let accessibilityId {
            field.setAccessibilityIdentifier(accessibilityId)
        }
        return field
    }

    func updateNSView(_ nsView: NSSearchField, context: Context) {
        if nsView.stringValue != text {
            nsView.stringValue = text
        }
        nsView.placeholderString = placeholder
        context.coordinator.parent = self
    }

    @MainActor
    final class Coordinator: NSObject, NSSearchFieldDelegate {
        var parent: NativeSearchField
        init(_ parent: NativeSearchField) {
            self.parent = parent
        }

        func controlTextDidBeginEditing(_ obj: Notification) {
            parent.runtime.hostState.textFocused = true
        }

        func controlTextDidEndEditing(_ obj: Notification) {
            parent.runtime.hostState.textFocused = false
        }

        func controlTextDidChange(_ obj: Notification) {
            guard let field = obj.object as? NSSearchField else { return }
            if parent.text != field.stringValue {
                parent.text = field.stringValue
            }
        }
    }
}

/// Shared full-height Left Sidebar (`library-sidebar`, `WorkspacePanel::Left`)
/// shown identically in BOTH Library and Develop, matching `src/app/shell/workspace.rs`:
/// - Catalog switcher pull-down menu (`<Catalog Name>` + `"Catalog"` caption)
/// - Catalog / Folders / Collections trees
/// - Bottom footer with Preferences (gear), Keyboard Shortcuts, Report an Issue,
///   and Library's `Export…` button.
struct LibrarySidebarView: View {
    let runtime: AppRuntime
    var model: LibrarySidebarModel

    @State private var catalogExpanded = true
    @State private var foldersExpanded = true
    @State private var collectionsExpanded = true
    @State private var creatingCollection = false
    @State private var newCollectionName = ""
    @FocusState private var nameFieldFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            // Catalog switcher pull-down menu (matching `workspace.rs:1185-1265`)
            catalogSwitcher
                .padding(.horizontal, 10)
                .padding(.top, 6)
                .padding(.bottom, 6)

            Divider()

            ScrollView(.vertical, showsIndicators: true) {
                VStack(alignment: .leading, spacing: 12) {
                    catalogSection
                    foldersSection
                    collectionsSection
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 10)
            }

            Divider()

            // Sidebar footer (`workspace.rs:1648-1684`)
            HStack(spacing: 4) {
                Button {
                    runtime.invokeMenuAction("preferences")
                } label: {
                    Image(systemName: "gearshape")
                }
                .buttonStyle(.borderless)
                .controlSize(.small)
                .help("Preferences · ⌘,")
                .accessibilityIdentifier("sidebar.preferences")

                Button {
                    runtime.dispatchCommand(["type": "dispatch_key", "key": "/", "command": true])
                } label: {
                    Image(systemName: "keyboard")
                }
                .buttonStyle(.borderless)
                .controlSize(.small)
                .help("Keyboard Shortcuts · ⌘/")
                .accessibilityIdentifier("sidebar.shortcuts")

                Button {
                    if let url = URL(string: "https://github.com/rawmakase/rawmakase/issues/new") {
                        NSWorkspace.shared.open(url)
                    }
                } label: {
                    Image(systemName: "ladybug")
                }
                .buttonStyle(.borderless)
                .controlSize(.small)
                .help("Report an Issue")
                .accessibilityIdentifier("sidebar.reportIssue")

                Spacer()

                if model.currentModule == "library" {
                    NativePushButton(
                        title: "Export…",
                        symbolName: "square.and.arrow.up",
                        help: "Export the selected photos · ⇧⌘E",
                        accessibilityId: "library.export"
                    ) {
                        runtime.invokeMenuAction("export")
                    }
                    .fixedSize()
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
        }
        .background(DesignTokens.color(DesignTokens.Tone.window))
        .environment(\.colorScheme, .dark)
        .preferredColorScheme(.dark)
        .onChange(of: nameFieldFocused) { _, focused in
            runtime.hostState.textFocused = focused
        }
    }

    private var catalogSwitcher: some View {
        let catalogTitle = model.snapshot?.catalogName.isEmpty == false
            ? (model.snapshot?.catalogName ?? "Catalog")
            : "No catalog"
        return Menu {
            Button {
                runtime.promptAddFolder()
            } label: {
                Label("Add Folder…", systemImage: "folder.badge.plus")
            }

            Button {
                creatingCollection = true
                newCollectionName = ""
                nameFieldFocused = true
            } label: {
                Label("New Collection…", systemImage: "rectangle.stack.badge.plus")
            }

            Divider()

            Button {
                runtime.promptOpenCatalog()
            } label: {
                Label("Open Catalog…", systemImage: "folder")
            }

            Button {
                runtime.promptCreateCatalog()
            } label: {
                Label("New Catalog…", systemImage: "plus")
            }
        } label: {
            HStack(spacing: 6) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(catalogTitle)
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                        .lineLimit(1)
                        .truncationMode(.tail)
                    Text("Catalog")
                        .font(.system(size: 10))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))
                }
                Spacer(minLength: 4)
                Image(systemName: "chevron.down")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .background(
                RoundedRectangle(cornerRadius: 6)
                    .fill(DesignTokens.color(DesignTokens.Tone.card).opacity(0.65))
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .help("Catalog: open, create, or add folder")
        .accessibilityIdentifier("sidebar.catalogSwitcher")
    }

    @ViewBuilder
    private var catalogSection: some View {
        let snap = model.snapshot
        sectionHeader("Catalog", expanded: $catalogExpanded)
        if catalogExpanded {
            VStack(spacing: 2) {
                sourceRow(
                    icon: "photo.on.rectangle.angled",
                    title: "All Photographs",
                    count: snap?.allCount ?? 0,
                    selected: snap?.activeSource == "all",
                    accessibilityId: "library.source.all"
                ) {
                    runtime.dispatchCommand(["type": "select_all_photographs"])
                }

                sourceRow(
                    icon: "bolt.circle",
                    title: "Quick Collection",
                    count: snap?.quickCount ?? 0,
                    selected: snap?.activeSource == "quick",
                    accessibilityId: "library.source.quick"
                ) {
                    runtime.dispatchCommand(["type": "select_quick_collection"])
                }

                if let prev = snap?.previousImportCount, prev > 0 {
                    sourceRow(
                        icon: "clock.arrow.circlepath",
                        title: "Previous Import",
                        count: prev,
                        selected: snap?.activeSource == "previous_import",
                        accessibilityId: "library.source.previousImport"
                    ) {
                        runtime.dispatchCommand(["type": "select_previous_import"])
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var foldersSection: some View {
        let folders = model.snapshot?.folders ?? []
        let allKeys = folders.map(\.key)
        HStack {
            sectionHeader("Folders", expanded: $foldersExpanded)
            Spacer()
            Button {
                runtime.promptAddFolder()
            } label: {
                Image(systemName: "plus")
            }
            .buttonStyle(.borderless)
            .controlSize(.small)
            .help("Add Folder…")
            .accessibilityIdentifier("library.folders.add")
        }

        if foldersExpanded {
            if folders.isEmpty {
                Text("No folders added")
                    .font(.system(size: 11))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                    .padding(.leading, 8)
                    .padding(.vertical, 4)
            } else {
                VStack(spacing: 1) {
                    ForEach(folders) { folder in
                        HStack(spacing: 4) {
                            if folder.hasChildren {
                                Button {
                                    runtime.dispatchCommand([
                                        "type": "toggle_folder_expanded",
                                        "key": folder.key,
                                    ])
                                } label: {
                                    Image(systemName: folder.expanded ? "chevron.down" : "chevron.right")
                                        .font(.system(size: 9, weight: .semibold))
                                        .foregroundStyle(.secondary)
                                        .frame(width: 12, height: 16)
                                }
                                .buttonStyle(.plain)
                            } else {
                                Color.clear.frame(width: 12, height: 16)
                            }

                            Image(systemName: folder.missing ? "folder.badge.questionmark" : "folder.fill")
                                .font(.system(size: 11))
                                .foregroundStyle(
                                    folder.missing
                                        ? DesignTokens.color(DesignTokens.warning)
                                        : Color.secondary
                                )

                            Text(folder.name)
                                .font(.system(size: 12, weight: folder.selected ? .medium : .regular))
                                .foregroundStyle(folder.selected ? Color.white : DesignTokens.color(DesignTokens.Tone.text))
                                .lineLimit(1)
                                .truncationMode(.middle)

                            Spacer(minLength: 4)

                            Text("\(folder.count)")
                                .font(.system(size: 11).monospacedDigit())
                                .foregroundStyle(folder.selected ? Color.white.opacity(0.85) : DesignTokens.color(DesignTokens.Tone.secondary))
                        }
                        .padding(.leading, CGFloat(folder.depth * 12 + 4))
                        .padding(.trailing, 8)
                        .frame(height: 24)
                        .background(
                            RoundedRectangle(cornerRadius: 6)
                                .fill(folder.selected ? Color.accentColor : Color.clear)
                        )
                        .contentShape(Rectangle())
                        .onTapGesture {
                            let mods = NSEvent.modifierFlags
                            runtime.dispatchCommand([
                                "type": "select_folder",
                                "key": folder.key,
                                "toggle": mods.contains(.command),
                                "range": mods.contains(.shift),
                                "rows": allKeys,
                            ])
                        }
                        .accessibilityIdentifier("library.folder.\(folder.name)")
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var collectionsSection: some View {
        let collections = model.snapshot?.collections ?? []
        HStack {
            sectionHeader("Collections", expanded: $collectionsExpanded)
            Spacer()
            Button {
                creatingCollection.toggle()
                if creatingCollection {
                    newCollectionName = ""
                    nameFieldFocused = true
                }
            } label: {
                Image(systemName: "plus")
            }
            .buttonStyle(.borderless)
            .controlSize(.small)
            .help("Create Collection")
            .accessibilityIdentifier("library.collections.add")
        }

        if collectionsExpanded {
            if creatingCollection {
                HStack(spacing: 6) {
                    TextField("Collection name", text: $newCollectionName)
                        .textFieldStyle(.roundedBorder)
                        .controlSize(.small)
                        .focused($nameFieldFocused)
                        .onSubmit { commitNewCollection() }
                        .accessibilityIdentifier("library.collections.newName")

                    Button("Add") { commitNewCollection() }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                        .disabled(newCollectionName.trimmingCharacters(in: .whitespaces).isEmpty)
                }
                .padding(.vertical, 2)
            }

            if collections.isEmpty {
                Text("No collections")
                    .font(.system(size: 11))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                    .padding(.leading, 8)
                    .padding(.vertical, 4)
            } else {
                VStack(spacing: 1) {
                    ForEach(collections) { col in
                        HStack(spacing: 6) {
                            Image(systemName: iconForCollection(col.kind))
                                .font(.system(size: 11))
                                .foregroundStyle(col.selected ? Color.white : DesignTokens.color(DesignTokens.Tone.soft))

                            Text(col.name)
                                .font(.system(size: 12, weight: col.selected ? .medium : .regular))
                                .foregroundStyle(col.selected ? Color.white : DesignTokens.color(DesignTokens.Tone.text))
                                .lineLimit(1)
                                .truncationMode(.tail)

                            Spacer(minLength: 4)

                            Text("\(col.count)")
                                .font(.system(size: 11).monospacedDigit())
                                .foregroundStyle(col.selected ? Color.white.opacity(0.85) : DesignTokens.color(DesignTokens.Tone.secondary))
                        }
                        .padding(.leading, CGFloat(col.depth * 12 + 8))
                        .padding(.trailing, 8)
                        .frame(height: 24)
                        .background(
                            RoundedRectangle(cornerRadius: 6)
                                .fill(col.selected ? Color.accentColor : Color.clear)
                        )
                        .contentShape(Rectangle())
                        .onTapGesture {
                            runtime.dispatchCommand([
                                "type": "select_collection",
                                "id": col.id,
                            ])
                        }
                        .contextMenu {
                            if col.kind == "collection" {
                                Button("Delete Collection", role: .destructive) {
                                    runtime.dispatchCommand([
                                        "type": "delete_collection",
                                        "id": col.id,
                                    ])
                                }
                            }
                        }
                        .accessibilityIdentifier("library.collection.\(col.name)")
                    }
                }
            }
        }
    }

    private func commitNewCollection() {
        let trimmed = newCollectionName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        runtime.dispatchCommand([
            "type": "create_collection",
            "name": trimmed,
            "is_set": false,
        ])
        newCollectionName = ""
        creatingCollection = false
        nameFieldFocused = false
    }

    private func iconForCollection(_ kind: String) -> String {
        switch kind {
        case "smart": return "gearshape.2"
        case "set": return "folder"
        default: return "rectangle.stack"
        }
    }

    private func sectionHeader(_ title: String, expanded: Binding<Bool>) -> some View {
        Button {
            expanded.wrappedValue.toggle()
        } label: {
            HStack(spacing: 4) {
                Image(systemName: expanded.wrappedValue ? "chevron.down" : "chevron.right")
                    .font(.system(size: 9, weight: .bold))
                    .frame(width: 10)
                Text(title.uppercased())
                    .font(.system(size: 10, weight: .semibold))
            }
            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))
        }
        .buttonStyle(.plain)
    }

    private func sourceRow(
        icon: String,
        title: String,
        count: Int,
        selected: Bool,
        accessibilityId: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 7) {
                Image(systemName: icon)
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(selected ? Color.white : DesignTokens.color(DesignTokens.Tone.soft))
                    .frame(width: 14)

                Text(title)
                    .font(.system(size: 12, weight: selected ? .medium : .regular))
                    .foregroundStyle(selected ? Color.white : DesignTokens.color(DesignTokens.Tone.text))
                    .lineLimit(1)

                Spacer(minLength: 4)

                Text("\(count)")
                    .font(.system(size: 11).monospacedDigit())
                    .foregroundStyle(selected ? Color.white.opacity(0.85) : DesignTokens.color(DesignTokens.Tone.secondary))
            }
            .padding(.horizontal, 8)
            .frame(height: 24)
            .background(
                RoundedRectangle(cornerRadius: 6)
                    .fill(selected ? Color.accentColor : Color.clear)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(accessibilityId)
    }
}
