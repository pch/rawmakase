import AppKit
import RawmakaseCore
import SwiftUI

@MainActor
@Observable
public final class LibrarySidebarModel {
    public var snapshot: LibrarySidebarSnapshot?
    public init() {}
}

/// Native collapsible Library Left Sidebar: Catalog sources (All Photographs,
/// Quick Collection, Previous Import), hierarchical Folders tree with counts
/// and missing-folder indicators, and Collections / Smart Collections.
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
            // Catalog title header
            HStack(spacing: 6) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("CATALOG")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))
                    Text(model.snapshot?.catalogName.isEmpty == false ? (model.snapshot?.catalogName ?? "Catalog") : "Catalog")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                Spacer()
            }
            .padding(.horizontal, 14)
            .padding(.top, 12)
            .padding(.bottom, 10)

            Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))

            ScrollView(.vertical, showsIndicators: true) {
                VStack(alignment: .leading, spacing: 10) {
                    catalogSection
                    foldersSection
                    collectionsSection
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 10)
            }

            Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))

            VStack(spacing: 6) {
                Button {
                    runtime.promptAddFolder()
                } label: {
                    Text("Add Folder…")
                        .font(.system(size: 12, weight: .medium))
                        .frame(maxWidth: .infinity)
                        .frame(height: 26)
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: true))
                .accessibilityIdentifier("library.addFolder")

                Button {
                    runtime.promptOpenCatalog()
                } label: {
                    Text("Open Catalog…")
                        .font(.system(size: 12, weight: .medium))
                        .frame(maxWidth: .infinity)
                        .frame(height: 26)
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: false))
                .accessibilityIdentifier("library.openCatalog")
            }
            .padding(10)
        }
        .background(DesignTokens.color(DesignTokens.Tone.window))
        .onChange(of: nameFieldFocused) { _, focused in
            runtime.hostState.textFocused = focused
        }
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
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
            }
            .buttonStyle(.plain)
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
                                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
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
                                        : DesignTokens.color(DesignTokens.Tone.soft)
                                )

                            Text(folder.name)
                                .font(.system(size: 12, weight: folder.selected ? .medium : .regular))
                                .foregroundStyle(
                                    folder.selected
                                        ? DesignTokens.color(DesignTokens.Tone.bright)
                                        : DesignTokens.color(DesignTokens.Tone.text)
                                )
                                .lineLimit(1)
                                .truncationMode(.middle)

                            Spacer(minLength: 4)

                            Text("\(folder.count)")
                                .font(.system(size: 11).monospacedDigit())
                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
                        }
                        .padding(.leading, CGFloat(folder.depth * 12 + 4))
                        .padding(.trailing, 8)
                        .frame(height: 24)
                        .background(
                            RoundedRectangle(cornerRadius: 5)
                                .fill(
                                    folder.selected
                                        ? DesignTokens.color(DesignTokens.accent)
                                        : Color.clear
                                )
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
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
            }
            .buttonStyle(.plain)
            .help("Create Collection")
            .accessibilityIdentifier("library.collections.add")
        }

        if collectionsExpanded {
            if creatingCollection {
                HStack(spacing: 4) {
                    TextField("Collection name", text: $newCollectionName)
                        .textFieldStyle(.plain)
                        .font(.system(size: 12))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                        .padding(.horizontal, 6)
                        .frame(height: 24)
                        .background(
                            RoundedRectangle(cornerRadius: 4)
                                .fill(DesignTokens.color(DesignTokens.Tone.field))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 4)
                                        .stroke(DesignTokens.color(DesignTokens.accentHover), lineWidth: 1)
                                )
                        )
                        .focused($nameFieldFocused)
                        .onSubmit { commitNewCollection() }
                        .accessibilityIdentifier("library.collections.newName")

                    Button("Add") { commitNewCollection() }
                        .buttonStyle(StudioSwiftUIButtonStyle(primary: true))
                        .frame(width: 40, height: 24)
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
                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.soft))

                            Text(col.name)
                                .font(.system(size: 12, weight: col.selected ? .medium : .regular))
                                .foregroundStyle(
                                    col.selected
                                        ? DesignTokens.color(DesignTokens.Tone.bright)
                                        : DesignTokens.color(DesignTokens.Tone.text)
                                )
                                .lineLimit(1)
                                .truncationMode(.tail)

                            Spacer(minLength: 4)

                            Text("\(col.count)")
                                .font(.system(size: 11).monospacedDigit())
                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
                        }
                        .padding(.leading, CGFloat(col.depth * 12 + 8))
                        .padding(.trailing, 8)
                        .frame(height: 24)
                        .background(
                            RoundedRectangle(cornerRadius: 5)
                                .fill(
                                    col.selected
                                        ? DesignTokens.color(DesignTokens.accent)
                                        : Color.clear
                                )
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
                    .foregroundStyle(
                        selected
                            ? DesignTokens.color(DesignTokens.Tone.bright)
                            : DesignTokens.color(DesignTokens.Tone.soft)
                    )
                Text(title)
                    .font(.system(size: 12, weight: selected ? .medium : .regular))
                    .foregroundStyle(
                        selected
                            ? DesignTokens.color(DesignTokens.Tone.bright)
                            : DesignTokens.color(DesignTokens.Tone.text)
                    )
                    .lineLimit(1)
                Spacer(minLength: 4)
                Text("\(count)")
                    .font(.system(size: 11).monospacedDigit())
                    .foregroundStyle(
                        selected
                            ? DesignTokens.color(DesignTokens.Tone.bright)
                            : DesignTokens.color(DesignTokens.Tone.secondary)
                    )
            }
            .padding(.horizontal, 8)
            .frame(height: 26)
            .background(
                RoundedRectangle(cornerRadius: 5)
                    .fill(selected ? DesignTokens.color(DesignTokens.accent) : Color.clear)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(accessibilityId)
    }
}

/// Shared flat dark studio SwiftUI button style matching `StudioButton`.
struct StudioSwiftUIButtonStyle: ButtonStyle {
    let primary: Bool
    var compact: Bool = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(
                primary
                    ? DesignTokens.color(DesignTokens.Tone.bright)
                    : DesignTokens.color(DesignTokens.Tone.strong)
            )
            .background(
                RoundedRectangle(cornerRadius: compact ? 4 : DesignTokens.Radius.control)
                    .fill(
                        primary
                            ? (configuration.isPressed
                                ? DesignTokens.color(DesignTokens.accentHover)
                                : DesignTokens.color(DesignTokens.accent))
                            : (configuration.isPressed
                                ? DesignTokens.color(DesignTokens.Tone.pressed)
                                : DesignTokens.color(DesignTokens.Tone.raised))
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: compact ? 4 : DesignTokens.Radius.control)
                            .stroke(
                                primary
                                    ? DesignTokens.color(DesignTokens.accentHover)
                                    : DesignTokens.color(DesignTokens.Tone.outline),
                                lineWidth: 1
                            )
                    )
            )
    }
}
