import AppKit
import RawmakaseCore
import SwiftUI

@MainActor
@Observable
public final class DevelopSidebarModel {
    public var sidebar: DevelopSidebarSnapshot?
    public var workspace: WorkspaceSnapshot?
    public var tabPanelOpen: Bool = true
    public var adjustmentsShown: Bool = true
    public var activeTab: String = "presets"
    public var onSelectRailTab: ((String) -> Void)?
    public var onToggleEditRail: (() -> Void)?
    public init() {}
}

/// Develop's right-hand Tab Panel (`presets`, ~245 pt, docked immediately LEFT
/// of Adjustments — between the photo and Adjustments), matching
/// `src/app/develop/panels/side_tabs.rs`.
///
/// Shows ONLY the active `DevelopTab` (Presets, Looks, or History with Snapshots
/// over History). There is NO Navigator panel and NO duplicate tab bar here;
/// tabs are switched and folded from the far-right 36 pt icon rail.
struct DevelopTabPanelView: View {
    let runtime: AppRuntime
    var model: DevelopSidebarModel

    @State private var presetSearch = ""
    @State private var lookSearch = ""
    @State private var snapshotsExpanded = true
    @State private var creatingSnapshot = false
    @State private var newSnapshotName = ""
    @State private var renamingSnapshotId: Int64? = nil
    @State private var renameSnapshotDraft = ""
    @FocusState private var activeFocus: FocusField?

    private enum FocusField: Hashable {
        case newSnapshot
        case renameSnapshot
    }

    var body: some View {
        let activeTab = model.sidebar?.activeTab ?? model.activeTab

        VStack(spacing: 0) {
            // Subtle header showing active tab title
            HStack {
                Text(tabTitle(activeTab))
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(.primary)
                Spacer()
            }
            .padding(.horizontal, 12)
            .frame(height: 32)

            Divider()

            Group {
                if activeTab == "looks" {
                    looksTab
                        .onAppear {
                            runtime.dispatchCommand(["type": "set_look_thumbnails_shown", "shown": true])
                        }
                        .onDisappear {
                            runtime.dispatchCommand(["type": "set_look_thumbnails_shown", "shown": false])
                        }
                } else if activeTab == "history" {
                    historyAndSnapshotsTab
                } else {
                    presetsTab
                        .onAppear {
                            runtime.dispatchCommand(["type": "set_preset_thumbnails_shown", "shown": true])
                        }
                        .onDisappear {
                            runtime.dispatchCommand(["type": "set_preset_thumbnails_shown", "shown": false])
                        }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(DesignTokens.color(DesignTokens.Tone.window))
        .onChange(of: activeFocus) { _, field in
            runtime.hostState.textFocused = (field != nil)
        }
    }

    private func tabTitle(_ tab: String) -> String {
        switch tab {
        case "looks": return "Looks"
        case "history": return "History"
        default: return "Presets"
        }
    }

    private var presetsTab: some View {
        let presets = model.sidebar?.presets ?? []
        let grouped = Dictionary(grouping: presets, by: { $0.group.isEmpty ? "User Presets" : $0.group })
        let groupKeys = grouped.keys.sorted()

        return VStack(spacing: 0) {
            NativeSearchField(
                placeholder: "Filter presets…",
                text: $presetSearch,
                runtime: runtime,
                accessibilityId: "develop.presets.search"
            )
            .frame(height: 22)
            .padding(8)
            .onChange(of: presetSearch) { _, q in
                runtime.dispatchCommand(["type": "set_preset_filter", "query": q])
            }

            Divider()

            ScrollView(.vertical, showsIndicators: true) {
                if presets.isEmpty {
                    Text("No presets found")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .padding(.top, 24)
                } else {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(groupKeys, id: \.self) { grp in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(grp.uppercased())
                                    .font(.system(size: 9, weight: .semibold))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 6)
                                    .padding(.bottom, 2)

                                ForEach(grouped[grp] ?? []) { preset in
                                    HStack(spacing: 6) {
                                        Button {
                                            runtime.dispatchCommand(["type": "apply_preset", "id": preset.id])
                                        } label: {
                                            HStack(spacing: 6) {
                                                Text(preset.name)
                                                    .font(.system(size: 12, weight: preset.selected ? .medium : .regular))
                                                    .foregroundStyle(preset.selected ? Color.white : Color.primary)
                                                    .lineLimit(1)
                                                    .truncationMode(.tail)
                                                Spacer(minLength: 4)
                                            }
                                            .contentShape(Rectangle())
                                        }
                                        .buttonStyle(.plain)

                                        Button {
                                            runtime.dispatchCommand(["type": "toggle_preset_favorite", "id": preset.id])
                                        } label: {
                                            Image(systemName: preset.favorite ? "star.fill" : "star")
                                                .font(.system(size: 10))
                                                .foregroundStyle(
                                                    preset.favorite
                                                        ? DesignTokens.color(DesignTokens.warning)
                                                        : Color.secondary
                                                )
                                        }
                                        .buttonStyle(.borderless)
                                    }
                                    .padding(.horizontal, 8)
                                    .frame(height: 24)
                                    .background(
                                        RoundedRectangle(cornerRadius: 5)
                                            .fill(preset.selected ? Color.accentColor : Color.clear)
                                    )
                                }
                            }
                        }
                    }
                    .padding(8)
                }
            }
        }
    }

    private var looksTab: some View {
        let looks = model.sidebar?.looks ?? []
        let grouped = Dictionary(grouping: looks, by: { $0.group.isEmpty ? "Camera Profiles" : $0.group })
        let groupKeys = grouped.keys.sorted()

        return VStack(spacing: 0) {
            NativeSearchField(
                placeholder: "Filter looks…",
                text: $lookSearch,
                runtime: runtime,
                accessibilityId: "develop.looks.search"
            )
            .frame(height: 22)
            .padding(8)
            .onChange(of: lookSearch) { _, q in
                runtime.dispatchCommand(["type": "set_look_filter", "query": q])
            }

            Divider()

            ScrollView(.vertical, showsIndicators: true) {
                if looks.isEmpty {
                    Text("No profiles available")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .padding(.top, 24)
                } else {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(groupKeys, id: \.self) { grp in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(grp.uppercased())
                                    .font(.system(size: 9, weight: .semibold))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 6)
                                    .padding(.bottom, 2)

                                ForEach(grouped[grp] ?? []) { look in
                                    Button {
                                        var payload: [String: Any] = ["type": "set_profile"]
                                        if let idx = look.profileIndex {
                                            payload["index"] = idx
                                        }
                                        runtime.dispatchCommand(payload)
                                    } label: {
                                        HStack(spacing: 6) {
                                            Text(look.name)
                                                .font(.system(size: 12, weight: look.selected ? .medium : .regular))
                                                .foregroundStyle(look.selected ? Color.white : Color.primary)
                                                .lineLimit(1)
                                            Spacer(minLength: 4)
                                        }
                                        .padding(.horizontal, 8)
                                        .frame(height: 24)
                                        .background(
                                            RoundedRectangle(cornerRadius: 5)
                                                .fill(look.selected ? Color.accentColor : Color.clear)
                                        )
                                        .contentShape(Rectangle())
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                        }
                    }
                    .padding(8)
                }
            }
        }
    }

    private var historyAndSnapshotsTab: some View {
        let snapshots = model.sidebar?.snapshots ?? []
        let history = model.sidebar?.history ?? []

        return ScrollView(.vertical, showsIndicators: true) {
            VStack(alignment: .leading, spacing: 12) {
                // Snapshots over History (`side_tabs.rs:356-374`)
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Button {
                            snapshotsExpanded.toggle()
                        } label: {
                            HStack(spacing: 4) {
                                Image(systemName: snapshotsExpanded ? "chevron.down" : "chevron.right")
                                    .font(.system(size: 9, weight: .bold))
                                Text("SNAPSHOTS")
                                    .font(.system(size: 10, weight: .semibold))
                            }
                            .foregroundStyle(.secondary)
                        }
                        .buttonStyle(.plain)

                        Spacer()

                        Button {
                            creatingSnapshot.toggle()
                            if creatingSnapshot {
                                newSnapshotName = ""
                                activeFocus = .newSnapshot
                            }
                        } label: {
                            Image(systemName: "plus")
                        }
                        .buttonStyle(.borderless)
                        .controlSize(.small)
                        .help("Create Snapshot · ⌘N")
                        .accessibilityIdentifier("develop.snapshots.add")
                    }

                    if snapshotsExpanded {
                        if creatingSnapshot {
                            HStack(spacing: 6) {
                                TextField("Snapshot name", text: $newSnapshotName)
                                    .textFieldStyle(.roundedBorder)
                                    .controlSize(.small)
                                    .focused($activeFocus, equals: .newSnapshot)
                                    .onSubmit { commitNewSnapshot() }
                                    .accessibilityIdentifier("develop.snapshots.newName")

                                Button("Save") { commitNewSnapshot() }
                                    .buttonStyle(.borderedProminent)
                                    .controlSize(.small)
                            }
                        }

                        if snapshots.isEmpty {
                            Text("No snapshots saved")
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                                .padding(.leading, 4)
                        } else {
                            ForEach(snapshots) { snap in
                                if renamingSnapshotId == snap.id {
                                    HStack(spacing: 6) {
                                        TextField("Rename", text: $renameSnapshotDraft)
                                            .textFieldStyle(.roundedBorder)
                                            .controlSize(.small)
                                            .focused($activeFocus, equals: .renameSnapshot)
                                            .onSubmit { commitRenameSnapshot(id: snap.id) }
                                        Button("OK") { commitRenameSnapshot(id: snap.id) }
                                            .buttonStyle(.borderedProminent)
                                            .controlSize(.small)
                                    }
                                } else {
                                    HStack(spacing: 6) {
                                        Image(systemName: "camera.aperture")
                                            .font(.system(size: 10))
                                            .foregroundStyle(.secondary)
                                        Text(snap.name)
                                            .font(.system(size: 12))
                                            .foregroundStyle(.primary)
                                            .lineLimit(1)
                                        Spacer()
                                    }
                                    .padding(.horizontal, 8)
                                    .frame(height: 24)
                                    .background(
                                        RoundedRectangle(cornerRadius: 5)
                                            .fill(DesignTokens.color(DesignTokens.Tone.card))
                                    )
                                    .contentShape(Rectangle())
                                    .onTapGesture {
                                        runtime.dispatchCommand(["type": "apply_snapshot", "id": snap.id])
                                    }
                                    .contextMenu {
                                        Button("Apply Snapshot") {
                                            runtime.dispatchCommand(["type": "apply_snapshot", "id": snap.id])
                                        }
                                        Button("Rename…") {
                                            renamingSnapshotId = snap.id
                                            renameSnapshotDraft = snap.name
                                            activeFocus = .renameSnapshot
                                        }
                                        Divider()
                                        Button("Delete Snapshot", role: .destructive) {
                                            runtime.dispatchCommand(["type": "delete_snapshot", "id": snap.id])
                                        }
                                    }
                                    .accessibilityIdentifier("develop.snapshot.\(snap.name)")
                                }
                            }
                        }
                    }
                }

                Divider()

                // History section
                VStack(alignment: .leading, spacing: 4) {
                    Text("HISTORY")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(.secondary)

                    if history.isEmpty {
                        Text("Import")
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                            .padding(.leading, 4)
                    } else {
                        ForEach(history) { item in
                            Button {
                                runtime.dispatchCommand(["type": "jump_history", "index": item.index])
                            } label: {
                                HStack(spacing: 6) {
                                    Text(item.name)
                                        .font(.system(size: 12, weight: item.current ? .semibold : .regular))
                                        .foregroundStyle(item.current ? Color.white : Color.primary)
                                        .lineLimit(1)
                                    Spacer(minLength: 4)
                                    if !item.value.isEmpty {
                                        Text(item.value)
                                            .font(.system(size: 11).monospacedDigit())
                                            .foregroundStyle(item.current ? Color.white.opacity(0.85) : Color.secondary)
                                            .lineLimit(1)
                                    }
                                }
                                .padding(.horizontal, 8)
                                .frame(height: 24)
                                .background(
                                    RoundedRectangle(cornerRadius: 5)
                                        .fill(item.current ? Color.accentColor : Color.clear)
                                )
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("develop.history.\(item.index)")
                        }
                    }
                }
            }
            .padding(10)
        }
    }

    private func commitNewSnapshot() {
        let name = newSnapshotName.trimmingCharacters(in: .whitespacesAndNewlines)
        var payload: [String: Any] = ["type": "create_snapshot"]
        if !name.isEmpty { payload["name"] = name }
        runtime.dispatchCommand(payload)
        creatingSnapshot = false
        newSnapshotName = ""
        activeFocus = nil
    }

    private func commitRenameSnapshot(id: Int64) {
        let name = renameSnapshotDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        if !name.isEmpty {
            runtime.dispatchCommand(["type": "rename_snapshot", "id": id, "name": name])
        }
        renamingSnapshotId = nil
        renameSnapshotDraft = ""
        activeFocus = nil
    }
}

/// Far-right slim 36 pt icon rail (`develop-rail`) matching
/// `src/app/develop/panels/side_tabs.rs:206-354`:
/// - Top group: Edit (toggles Adjustments), Crop, Remove, Red Eye, Masking
/// - Divider
/// - Bottom group: Presets, Looks, History (with 2 pt right-edge accent bar).
struct DevelopRightRailView: View {
    var model: DevelopSidebarModel

    private static let drawerTools: [(id: String, icon: String, tip: String)] = [
        ("crop", "crop", "Crop & Straighten · R"),
        ("remove", "bandage", "Spot Removal · Q"),
        ("red_eye", "eye", "Red Eye"),
        ("masking", "circle.lefthalf.filled", "Masking · Shift+W"),
    ]

    private static let tabs: [(id: String, icon: String, name: String)] = [
        ("presets", "square.grid.2x2", "Presets"),
        ("looks", "swatchpalette", "Looks"),
        ("history", "clock.arrow.circlepath", "History"),
    ]

    var body: some View {
        let activeTab = model.sidebar?.activeTab ?? model.activeTab
        VStack(spacing: 6) {
            // Top group: Edit + drawer tools in exact `DRAWER_TOOLS` order
            railButton(
                icon: "slider.horizontal.3",
                active: model.adjustmentsShown,
                enabled: true,
                tip: model.adjustmentsShown ? "Hide Edit" : "Show Edit",
                id: "develop.rail.edit"
            ) {
                model.onToggleEditRail?()
            }

            ForEach(Self.drawerTools, id: \.id) { tool in
                railButton(
                    icon: tool.icon,
                    active: false,
                    enabled: false,
                    tip: tool.tip,
                    id: "develop.rail.\(tool.id)"
                ) {}
            }

            Divider()
                .padding(.horizontal, 6)
                .padding(.vertical, 8)

            // Bottom group: Presets, Looks, History
            ForEach(Self.tabs, id: \.id) { tab in
                let isActive = model.tabPanelOpen && activeTab == tab.id
                railButton(
                    icon: tab.icon,
                    active: isActive,
                    enabled: true,
                    tip: isActive ? "Hide \(tab.name)" : "Show \(tab.name)",
                    id: "develop.rail.\(tab.id)"
                ) {
                    model.onSelectRailTab?(tab.id)
                }
            }

            Spacer()
        }
        .padding(.top, 10)
        .frame(width: 36)
        .frame(maxHeight: .infinity)
        .background(DesignTokens.color(DesignTokens.Tone.window))
    }

    private func railButton(
        icon: String,
        active: Bool,
        enabled: Bool,
        tip: String,
        id: String,
        action: @escaping () -> Void
    ) -> some View {
        ZStack(alignment: .trailing) {
            Button(action: action) {
                Image(systemName: icon)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(
                        !enabled
                            ? DesignTokens.color(DesignTokens.Tone.outlineStrong)
                            : (active ? Color.white : Color.secondary)
                    )
                    .frame(width: 28, height: 28)
                    .background(
                        RoundedRectangle(cornerRadius: 6)
                            .fill(active ? DesignTokens.color(DesignTokens.Tone.outline) : Color.clear)
                    )
            }
            .buttonStyle(.plain)
            .disabled(!enabled)
            .frame(maxWidth: .infinity)
            .help(tip)
            .accessibilityIdentifier(id)

            // 2 pt right-edge accent indicator bar (`side_tabs.rs:258-267`)
            if active {
                RoundedRectangle(cornerRadius: 1)
                    .fill(Color.accentColor)
                    .frame(width: 2, height: 14)
            }
        }
        .frame(width: 36, height: 30)
    }
}

/// Develop Photo Toolbar sitting directly below the Metal viewport (above the
/// filmstrip), matching `src/app/develop/toolbar.rs:12-244`:
/// Left: Undo, Redo, divider, Before (`\`), Clipping (`J`);
/// Right: Magnifier (`Z`), Zoom slider (`Fit` / `100%` / %), Photo Settings menu (`•••`).
struct DevelopPhotoToolbarView: View {
    let runtime: AppRuntime
    var model: DevelopSidebarModel

    var body: some View {
        let ws = model.workspace
        let dev = ws?.develop
        let canUndo = dev?.canUndo ?? false
        let canRedo = dev?.canRedo ?? false
        let beforeOn = dev?.beforeOn ?? false
        let clippingOn = dev?.clippingOn ?? false
        let zoomOn = dev?.zoomOn ?? false
        let zoomLevel = dev?.zoomLevel ?? 1.0
        let zoomLabel = dev?.zoomLabel ?? "Fit"

        HStack(spacing: 6) {
            // Left group: Undo, Redo, divider, Before, Clipping
            Button {
                runtime.undo()
            } label: {
                Image(systemName: "arrow.uturn.backward")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .disabled(!canUndo)
            .help("Undo · ⌘Z")
            .accessibilityIdentifier("develop.toolbar.undo")

            Button {
                runtime.redo()
            } label: {
                Image(systemName: "arrow.uturn.forward")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .disabled(!canRedo)
            .help("Redo · ⇧⌘Z")
            .accessibilityIdentifier("develop.toolbar.redo")

            Divider().frame(height: 16)

            Toggle(isOn: Binding(
                get: { beforeOn },
                set: { _ in runtime.dispatchCommand(["type": "toggle_before"]) }
            )) {
                Text("Before")
            }
            .toggleStyle(.button)
            .controlSize(.small)
            .fixedSize()
            .help("Show Before · \\")
            .accessibilityIdentifier("develop.toolbar.before")

            Toggle(isOn: Binding(
                get: { clippingOn },
                set: { _ in runtime.dispatchCommand(["type": "toggle_clipping"]) }
            )) {
                Text("Clipping")
            }
            .toggleStyle(.button)
            .controlSize(.small)
            .fixedSize()
            .help("Show clipped shadows and highlights · J")
            .accessibilityIdentifier("develop.toolbar.clipping")

            Spacer(minLength: 4)

            // Right group: Magnifier, Zoom Slider, Zoom Readout, Photo Menu (•••)
            Button {
                runtime.dispatchCommand(["type": "toggle_zoom"])
            } label: {
                Image(systemName: zoomOn ? "minus.magnifyingglass" : "plus.magnifyingglass")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .help("Toggle Zoom · Z")
            .accessibilityIdentifier("develop.toolbar.magnifier")

            Slider(
                value: Binding(
                    get: { zoomOn ? Double(min(max(zoomLevel, 0.25), 4.0)) : 0.0 },
                    set: { v in
                        runtime.dispatchCommand(["type": "set_zoom", "level": Float(v < 0.20 ? 0.0 : v)])
                    }
                ),
                in: 0.0...4.0
            )
            .controlSize(.small)
            .frame(width: 82)
            .accessibilityIdentifier("develop.toolbar.zoomSlider")

            Button(zoomLabel) {
                runtime.dispatchCommand(["type": "toggle_zoom"])
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .font(.system(size: 11).monospacedDigit())
            .fixedSize()
            .frame(minWidth: 42)
            .accessibilityIdentifier("develop.toolbar.zoomLabel")

            Menu {
                Button("Copy Settings") {
                    runtime.dispatchCommand(["type": "copy_settings"])
                }
                Button("Paste Settings") {
                    runtime.dispatchCommand(["type": "paste_settings"])
                }
                .disabled(!(ws?.canPasteSettings ?? false))

                Button("Paste Settings from Previous") {
                    runtime.dispatchCommand(["type": "paste_previous"])
                }
                .disabled(!(ws?.canPastePrevious ?? false))

                Toggle("Auto Sync", isOn: Binding(
                    get: { ws?.autoSync ?? false },
                    set: { _ in runtime.dispatchCommand(["type": "toggle_auto_sync"]) }
                ))

                Divider()

                Button("Reset All Settings") {
                    runtime.dispatchCommand(["type": "reset_all"])
                }

                Divider()

                Button("Export…") {
                    runtime.invokeMenuAction("export")
                }
            } label: {
                Image(systemName: "ellipsis")
            }
            .controlSize(.small)
            .menuIndicator(.hidden)
            .frame(width: 28)
            .help("Photo Settings")
            .accessibilityIdentifier("develop.toolbar.settingsMenu")
        }
        .padding(.horizontal, 12)
        .frame(height: 36)
        .background(DesignTokens.color(DesignTokens.Tone.deep))
    }
}
