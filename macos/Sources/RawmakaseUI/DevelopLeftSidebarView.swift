import AppKit
import RawmakaseCore
import SwiftUI

@MainActor
@Observable
public final class DevelopSidebarModel {
    public var sidebar: DevelopSidebarSnapshot?
    public var zoomOn: Bool = false
    public var zoomLabel: String = "Fit"
    public var activePhotoId: Int64? = nil
    public init() {}
}

/// Collapsible Develop Left Sidebar: Navigator thumbnail + Zoom presets
/// (`Fit`, `100%`, `200%`), Presets & Looks browsers (with collapse-aware
/// thumbnail lifecycle), Snapshots (create/apply/rename/delete), and History.
struct DevelopLeftSidebarView: View {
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
        case presetSearch
        case lookSearch
        case newSnapshot
        case renameSnapshot
    }

    var body: some View {
        let activeTab = model.sidebar?.activeTab ?? "presets"

        VStack(spacing: 0) {
            // Navigator preview + zoom presets
            navigatorSection

            Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))

            // Tab switcher: Presets | Looks | History
            HStack(spacing: 4) {
                tabButton("Presets", id: "presets", active: activeTab == "presets")
                tabButton("Looks", id: "looks", active: activeTab == "looks")
                tabButton("History", id: "history", active: activeTab == "history")
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(DesignTokens.color(DesignTokens.Tone.bar))

            Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))

            // Active tab content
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

    private var navigatorSection: some View {
        VStack(spacing: 8) {
            HStack {
                Text("NAVIGATOR")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))
                Spacer()
                Text(model.zoomLabel)
                    .font(.system(size: 10, weight: .medium).monospacedDigit())
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
            }

            ZStack {
                RoundedRectangle(cornerRadius: 6)
                    .fill(DesignTokens.color(DesignTokens.Tone.deep))
                if let pid = model.activePhotoId,
                   let cg = runtime.thumbnailImage(for: pid) ?? runtime.snapshotViewportCGImage(widthPx: 220, heightPx: 140)
                {
                    Image(decorative: cg, scale: 1.0)
                        .resizable()
                        .aspectRatio(contentMode: .fit)
                        .padding(4)
                }
            }
            .frame(height: 108)
            .overlay(
                RoundedRectangle(cornerRadius: 6)
                    .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
            )

            HStack(spacing: 4) {
                zoomPresetButton("Fit", level: 0.0, active: !model.zoomOn)
                zoomPresetButton("100%", level: 1.0, active: model.zoomOn && model.zoomLabel == "100%")
                zoomPresetButton("200%", level: 2.0, active: model.zoomOn && model.zoomLabel == "200%")
            }
        }
        .padding(10)
    }

    private func zoomPresetButton(_ title: String, level: Float, active: Bool) -> some View {
        Button {
            runtime.dispatchCommand(["type": "set_zoom", "level": level])
        } label: {
            Text(title)
                .font(.system(size: 11, weight: .medium).monospacedDigit())
                .frame(maxWidth: .infinity)
                .frame(height: 22)
        }
        .buttonStyle(StudioSwiftUIButtonStyle(primary: active, compact: true))
        .accessibilityIdentifier("develop.zoom.\(title.lowercased())")
    }

    private func tabButton(_ title: String, id: String, active: Bool) -> some View {
        Button {
            runtime.dispatchCommand(["type": "set_develop_tab", "tab": id])
        } label: {
            Text(title)
                .font(.system(size: 11, weight: .medium))
                .frame(maxWidth: .infinity)
                .frame(height: 24)
        }
        .buttonStyle(StudioSwiftUIButtonStyle(primary: active, compact: true))
        .accessibilityIdentifier("develop.sidebar.tab.\(id)")
    }

    private var presetsTab: some View {
        let presets = model.sidebar?.presets ?? []
        let grouped = Dictionary(grouping: presets, by: { $0.group.isEmpty ? "User Presets" : $0.group })
        let groupKeys = grouped.keys.sorted()

        return VStack(spacing: 0) {
            searchBar(
                placeholder: "Filter presets…",
                text: $presetSearch,
                focus: .presetSearch,
                id: "develop.presets.search"
            ) { q in
                runtime.dispatchCommand(["type": "set_preset_filter", "query": q])
            }

            ScrollView(.vertical, showsIndicators: true) {
                if presets.isEmpty {
                    Text("No presets found")
                        .font(.system(size: 11))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                        .padding(.top, 24)
                } else {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(groupKeys, id: \.self) { grp in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(grp.uppercased())
                                    .font(.system(size: 9, weight: .semibold))
                                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))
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
                                                    .foregroundStyle(
                                                        preset.selected
                                                            ? DesignTokens.color(DesignTokens.Tone.bright)
                                                            : DesignTokens.color(DesignTokens.Tone.text)
                                                    )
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
                                                        : DesignTokens.color(DesignTokens.Tone.faint)
                                                )
                                        }
                                        .buttonStyle(.plain)
                                    }
                                    .padding(.horizontal, 8)
                                    .frame(height: 24)
                                    .background(
                                        RoundedRectangle(cornerRadius: 4)
                                            .fill(preset.selected ? DesignTokens.color(DesignTokens.accent) : Color.clear)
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
            searchBar(
                placeholder: "Filter looks…",
                text: $lookSearch,
                focus: .lookSearch,
                id: "develop.looks.search"
            ) { q in
                runtime.dispatchCommand(["type": "set_look_filter", "query": q])
            }

            ScrollView(.vertical, showsIndicators: true) {
                if looks.isEmpty {
                    Text("No profiles available")
                        .font(.system(size: 11))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                        .padding(.top, 24)
                } else {
                    VStack(alignment: .leading, spacing: 10) {
                        ForEach(groupKeys, id: \.self) { grp in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(grp.uppercased())
                                    .font(.system(size: 9, weight: .semibold))
                                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))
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
                                                .foregroundStyle(
                                                    look.selected
                                                        ? DesignTokens.color(DesignTokens.Tone.bright)
                                                        : DesignTokens.color(DesignTokens.Tone.text)
                                                )
                                                .lineLimit(1)
                                            Spacer(minLength: 4)
                                        }
                                        .padding(.horizontal, 8)
                                        .frame(height: 24)
                                        .background(
                                            RoundedRectangle(cornerRadius: 4)
                                                .fill(look.selected ? DesignTokens.color(DesignTokens.accent) : Color.clear)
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
                // Snapshots section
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
                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))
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
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
                        }
                        .buttonStyle(.plain)
                        .help("Create Snapshot")
                        .accessibilityIdentifier("develop.snapshots.add")
                    }

                    if snapshotsExpanded {
                        if creatingSnapshot {
                            HStack(spacing: 4) {
                                TextField("Snapshot name", text: $newSnapshotName)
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
                                    .focused($activeFocus, equals: .newSnapshot)
                                    .onSubmit { commitNewSnapshot() }
                                    .accessibilityIdentifier("develop.snapshots.newName")

                                Button("Save") { commitNewSnapshot() }
                                    .buttonStyle(StudioSwiftUIButtonStyle(primary: true, compact: true))
                                    .frame(width: 44, height: 24)
                            }
                        }

                        if snapshots.isEmpty {
                            Text("No snapshots saved")
                                .font(.system(size: 11))
                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                                .padding(.leading, 4)
                        } else {
                            ForEach(snapshots) { snap in
                                if renamingSnapshotId == snap.id {
                                    HStack(spacing: 4) {
                                        TextField("Rename", text: $renameSnapshotDraft)
                                            .textFieldStyle(.plain)
                                            .font(.system(size: 12))
                                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                                            .padding(.horizontal, 6)
                                            .frame(height: 24)
                                            .background(
                                                RoundedRectangle(cornerRadius: 4)
                                                    .fill(DesignTokens.color(DesignTokens.Tone.field))
                                            )
                                            .focused($activeFocus, equals: .renameSnapshot)
                                            .onSubmit { commitRenameSnapshot(id: snap.id) }
                                        Button("OK") { commitRenameSnapshot(id: snap.id) }
                                            .buttonStyle(StudioSwiftUIButtonStyle(primary: true, compact: true))
                                            .frame(width: 34, height: 24)
                                    }
                                } else {
                                    HStack(spacing: 6) {
                                        Image(systemName: "camera.aperture")
                                            .font(.system(size: 10))
                                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.soft))
                                        Text(snap.name)
                                            .font(.system(size: 12))
                                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))
                                            .lineLimit(1)
                                        Spacer()
                                    }
                                    .padding(.horizontal, 8)
                                    .frame(height: 24)
                                    .background(
                                        RoundedRectangle(cornerRadius: 4)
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
                                        Button("Delete", role: .destructive) {
                                            runtime.dispatchCommand(["type": "delete_snapshot", "id": snap.id])
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))

                // History step list (newest first, Lightroom convention)
                VStack(alignment: .leading, spacing: 4) {
                    Text("HISTORY")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))

                    ForEach(history.reversed()) { step in
                        Button {
                            runtime.dispatchCommand(["type": "jump_history", "index": step.index])
                        } label: {
                            HStack(spacing: 6) {
                                Text(step.name)
                                    .font(.system(size: 12, weight: step.current ? .semibold : .regular))
                                    .foregroundStyle(
                                        step.current
                                            ? DesignTokens.color(DesignTokens.Tone.bright)
                                            : DesignTokens.color(DesignTokens.Tone.text)
                                    )
                                    .lineLimit(1)
                                Spacer(minLength: 4)
                                if !step.value.isEmpty {
                                    Text(step.value)
                                        .font(.system(size: 11).monospacedDigit())
                                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
                                        .lineLimit(1)
                                }
                            }
                            .padding(.horizontal, 8)
                            .frame(height: 24)
                            .background(
                                RoundedRectangle(cornerRadius: 4)
                                    .fill(step.current ? DesignTokens.color(DesignTokens.accent) : Color.clear)
                            )
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("develop.history.\(step.index)")
                    }
                }
            }
            .padding(10)
        }
    }

    private func commitNewSnapshot() {
        let trimmed = newSnapshotName.trimmingCharacters(in: .whitespacesAndNewlines)
        var payload: [String: Any] = ["type": "create_snapshot"]
        if !trimmed.isEmpty {
            payload["name"] = trimmed
        }
        runtime.dispatchCommand(payload)
        creatingSnapshot = false
        newSnapshotName = ""
        activeFocus = nil
    }

    private func commitRenameSnapshot(id: Int64) {
        let trimmed = renameSnapshotDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            runtime.dispatchCommand(["type": "rename_snapshot", "id": id, "name": trimmed])
        }
        renamingSnapshotId = nil
        activeFocus = nil
    }

    private func searchBar(
        placeholder: String,
        text: Binding<String>,
        focus: FocusField,
        id: String,
        onChange: @escaping (String) -> Void
    ) -> some View {
        HStack(spacing: 5) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 10))
                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
            TextField(placeholder, text: text)
                .textFieldStyle(.plain)
                .font(.system(size: 11))
                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                .focused($activeFocus, equals: focus)
                .onChange(of: text.wrappedValue) { _, next in onChange(next) }
                .accessibilityIdentifier(id)
        }
        .padding(.horizontal, 7)
        .frame(height: 24)
        .background(
            RoundedRectangle(cornerRadius: 5)
                .fill(DesignTokens.color(DesignTokens.Tone.field))
                .overlay(
                    RoundedRectangle(cornerRadius: 5)
                        .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
                )
        )
        .padding(8)
    }
}
