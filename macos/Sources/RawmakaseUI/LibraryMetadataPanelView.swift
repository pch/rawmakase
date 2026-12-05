import AppKit
import RawmakaseCore
import SwiftUI

/// Collapsible Library Right Panel (`library-info`, ~270 pt, `WorkspacePanel::Right`)
/// matching `src/app/library/info.rs` & `src/app/shell/workspace.rs:1835-1894`:
/// - `Quick Develop` (`Open in Develop`, `Saved Preset`, `Auto Settings`)
/// - `Metadata` (Rating, Flag, Label, File Name, Copy Name, Title, Caption, EXIF)
/// - `Keywording`
/// - Pinned bottom `Sync Settings…` button.
struct LibraryMetadataPanelView: View {
    let runtime: AppRuntime
    var model: LibrarySidebarModel

    @State private var quickDevelopExpanded = true
    @State private var metadataExpanded = true
    @State private var keywordingExpanded = false

    @State private var copyNameDraft = ""
    @State private var titleDraft = ""
    @State private var captionDraft = ""
    @State private var savedCopyName = ""
    @State private var savedTitle = ""
    @State private var savedCaption = ""
    @State private var loadedIsVirtualCopy = false
    @State private var loadedPhotoId: Int64 = -1
    @State private var saveFailedMessage: String? = nil
    @FocusState private var focusedField: Field?

    private enum Field: Hashable {
        case copyName
        case title
        case caption
    }

    private static let colorLabels: [(key: String, title: String)] = [
        ("red", "Red"),
        ("yellow", "Yellow"),
        ("green", "Green"),
        ("blue", "Blue"),
        ("purple", "Purple"),
    ]

    var body: some View {
        let info = model.snapshot?.activeInfo

        VStack(spacing: 0) {
            ScrollView(.vertical, showsIndicators: true) {
                VStack(alignment: .leading, spacing: 10) {
                    // 1. Quick Develop
                    sectionBlock("Quick Develop", expanded: $quickDevelopExpanded) {
                        VStack(alignment: .leading, spacing: 8) {
                            Button {
                                if let id = info?.id {
                                    if commitIfDirty() {
                                        runtime.openDevelopPhoto(id)
                                    }
                                }
                            } label: {
                                Text("Open in Develop")
                                    .frame(maxWidth: .infinity)
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                            .disabled(info == nil || (info?.missing ?? false))
                            .help("Develop · D")
                            .accessibilityIdentifier("library.quickDevelop.open")

                            if info?.missing == true {
                                Text("Offline: relink its folder to edit")
                                    .font(.system(size: 11))
                                    .foregroundStyle(DesignTokens.color(DesignTokens.warning))
                            }

                            HStack(spacing: 6) {
                                Text("Saved Preset")
                                    .font(.system(size: 11))
                                    .foregroundStyle(.secondary)
                                Spacer()
                                Menu("Default") {
                                    if model.presets.isEmpty {
                                        Text("No presets available")
                                    } else {
                                        ForEach(model.presets.prefix(20)) { preset in
                                            Button(preset.name) {
                                                runtime.dispatchCommand(["type": "apply_preset", "id": preset.id])
                                            }
                                        }
                                    }
                                }
                                .controlSize(.small)
                                .disabled(info == nil || model.presets.isEmpty)
                            }

                            Button {
                                runtime.dispatchCommand(["type": "auto_tone"])
                            } label: {
                                Text("Auto Settings")
                                    .frame(maxWidth: .infinity)
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            .disabled(info == nil)
                            .accessibilityIdentifier("library.quickDevelop.auto")
                        }
                    }

                    // 2. Metadata
                    sectionBlock("Metadata", expanded: $metadataExpanded) {
                        if let info {
                            VStack(alignment: .leading, spacing: 10) {
                                // Rating, Flag, Color Label controls
                                HStack {
                                    Text("Rating")
                                        .font(.system(size: 11))
                                        .foregroundStyle(.secondary)
                                    Spacer()
                                    HStack(spacing: 3) {
                                        ForEach(1...5, id: \.self) { star in
                                            Button {
                                                let target = (Int(info.rating) == star) ? 0 : star
                                                runtime.dispatchCommand([
                                                    "type": "set_rating",
                                                    "rating": target,
                                                ])
                                            } label: {
                                                Image(systemName: star <= Int(info.rating) ? "star.fill" : "star")
                                                    .font(.system(size: 12))
                                                    .foregroundStyle(
                                                        star <= Int(info.rating)
                                                            ? DesignTokens.color(DesignTokens.warning)
                                                            : Color.secondary
                                                    )
                                            }
                                            .buttonStyle(.borderless)
                                            .accessibilityIdentifier("metadata.rating.\(star)")
                                        }
                                    }
                                }

                                HStack {
                                    Text("Flag")
                                        .font(.system(size: 11))
                                        .foregroundStyle(.secondary)
                                    Spacer()
                                    Picker("Flag", selection: Binding(
                                        get: { Int(info.flag) },
                                        set: { next in
                                            runtime.dispatchCommand(["type": "set_flag", "flag": next])
                                        }
                                    )) {
                                        Text("Pick").tag(1)
                                        Text("None").tag(0)
                                        Text("Reject").tag(-1)
                                    }
                                    .pickerStyle(.segmented)
                                    .labelsHidden()
                                    .controlSize(.small)
                                    .frame(width: 146)
                                }

                                HStack {
                                    Text("Label")
                                        .font(.system(size: 11))
                                        .foregroundStyle(.secondary)
                                    Spacer()
                                    HStack(spacing: 6) {
                                        ForEach(Self.colorLabels, id: \.key) { item in
                                            let active = info.label.lowercased() == item.key
                                            let swatch = DesignTokens.ColorLabel.swiftUIColor(for: item.key) ?? .gray
                                            Button {
                                                runtime.dispatchCommand([
                                                    "type": "set_color_label",
                                                    "label": item.key,
                                                    "toggle": true,
                                                ])
                                            } label: {
                                                Circle()
                                                    .fill(swatch)
                                                    .frame(width: 12, height: 12)
                                                    .overlay(
                                                        Circle()
                                                            .stroke(active ? Color.white : Color.clear, lineWidth: 2)
                                                    )
                                            }
                                            .buttonStyle(.plain)
                                            .help(item.title)
                                            .accessibilityIdentifier("metadata.label.\(item.key)")
                                        }
                                    }
                                }

                                Divider()

                                // File details & editable descriptive metadata
                                metaRow("File Name", info.fileName)

                                if info.isVirtualCopy {
                                    labeledField("Copy Name", text: $copyNameDraft, field: .copyName, id: "metadata.copyName") {
                                        _ = commitMetadata(photoId: info.id, copyName: copyNameDraft)
                                    }
                                } else {
                                    metaRow("Copy Name", "—")
                                }

                                labeledField("Title", text: $titleDraft, field: .title, id: "metadata.title") {
                                    _ = commitMetadata(photoId: info.id, title: titleDraft)
                                }

                                VStack(alignment: .leading, spacing: 3) {
                                    Text("Caption")
                                        .font(.system(size: 11))
                                        .foregroundStyle(.secondary)
                                    TextField("Add caption…", text: $captionDraft, axis: .vertical)
                                        .lineLimit(2...4)
                                        .textFieldStyle(.roundedBorder)
                                        .controlSize(.small)
                                        .focused($focusedField, equals: .caption)
                                        .onSubmit {
                                            _ = commitMetadata(photoId: info.id, caption: captionDraft)
                                        }
                                        .accessibilityIdentifier("metadata.caption")
                                }

                                if let saveFailedMessage {
                                    Label(saveFailedMessage, systemImage: "exclamationmark.triangle.fill")
                                        .font(.system(size: 11))
                                        .foregroundStyle(DesignTokens.color(DesignTokens.danger))
                                        .accessibilityIdentifier("metadata.saveError")
                                }

                                if hasUnsavedDraft {
                                    HStack {
                                        Spacer()
                                        Button("Save Metadata") {
                                            if commitIfDirty() {
                                                focusedField = nil
                                            }
                                        }
                                        .buttonStyle(.borderedProminent)
                                        .controlSize(.small)
                                        .accessibilityIdentifier("metadata.save")
                                    }
                                }

                                Divider()

                                metaRow("Capture Time", info.date.isEmpty ? "—" : info.date)
                                metaRow("Dimensions", info.dimensions.isEmpty ? "—" : info.dimensions)
                                metaRow("Exposure", info.exposureLine.isEmpty ? "—" : info.exposureLine)
                                metaRow("Camera", info.camera.isEmpty ? "—" : info.camera)
                                metaRow("Lens", info.lens.isEmpty ? "—" : info.lens)
                            }
                            .onAppear {
                                model.commitPendingMetadataDrafts = { commitIfDirty() }
                                syncDrafts(from: info)
                            }
                            .onChange(of: info) { _, next in
                                model.commitPendingMetadataDrafts = { commitIfDirty() }
                                syncDrafts(from: next)
                            }
                        } else {
                            Text("No photograph selected")
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.vertical, 6)
                                .onAppear {
                                    _ = commitIfDirty()
                                    loadedPhotoId = -1
                                    saveFailedMessage = nil
                                }
                        }
                    }

                    // 3. Keywording
                    sectionBlock("Keywording", expanded: $keywordingExpanded) {
                        Text("Select photographs to view or assign keywords.")
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(10)
            }

            Divider()

            // Pinned Sync Settings footer (`workspace.rs:1854-1870`)
            HStack {
                Spacer()
                Button("Sync Settings…") {
                    runtime.dispatchCommand(["type": "copy_settings"])
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .disabled(model.syncTargetCount == 0)
                .help(
                    model.syncTargetCount == 0
                        ? "Select additional photos to sync with the active photo · ⇧⌘S"
                        : "Sync the active photo's settings to \(model.syncTargetCount) selected photos · ⇧⌘S"
                )
                .accessibilityIdentifier("library.syncSettings")
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
        }
        .background(DesignTokens.color(DesignTokens.Tone.window))
        .onChange(of: focusedField) { prev, next in
            runtime.hostState.textFocused = (next != nil)
            if prev != nil && prev != next {
                _ = commitIfDirty()
            }
        }
    }

    private var hasUnsavedDraft: Bool {
        loadedPhotoId > 0
            && ((loadedIsVirtualCopy && copyNameDraft != savedCopyName)
                || titleDraft != savedTitle
                || captionDraft != savedCaption)
    }

    private func syncDrafts(from info: ActivePhotoInfo) {
        if loadedPhotoId > 0 && loadedPhotoId != info.id {
            if !commitIfDirty() {
                return
            }
        }
        if loadedPhotoId != info.id || (focusedField == nil && saveFailedMessage == nil && !hasUnsavedDraft) {
            loadedPhotoId = info.id
            loadedIsVirtualCopy = info.isVirtualCopy
            copyNameDraft = info.copyName
            titleDraft = info.title
            captionDraft = info.caption
            savedCopyName = info.copyName
            savedTitle = info.title
            savedCaption = info.caption
            saveFailedMessage = nil
        }
    }

    @discardableResult
    private func commitIfDirty() -> Bool {
        guard loadedPhotoId > 0 else { return true }
        let cn: String? = (loadedIsVirtualCopy && copyNameDraft != savedCopyName) ? copyNameDraft : nil
        let t: String? = (titleDraft != savedTitle) ? titleDraft : nil
        let c: String? = (captionDraft != savedCaption) ? captionDraft : nil
        guard cn != nil || t != nil || c != nil else { return true }
        return commitMetadata(photoId: loadedPhotoId, copyName: cn, title: t, caption: c)
    }

    @discardableResult
    private func commitMetadata(
        photoId: Int64,
        copyName: String? = nil,
        title: String? = nil,
        caption: String? = nil
    ) -> Bool {
        var payload: [String: Any] = [
            "type": "edit_photo_metadata",
            "photo_id": photoId,
        ]
        if let copyName { payload["copy_name"] = copyName }
        if let title { payload["title"] = title }
        if let caption { payload["caption"] = caption }
        let ok = runtime.dispatchCommand(payload)
        if ok {
            if let copyName { savedCopyName = copyName }
            if let title { savedTitle = title }
            if let caption { savedCaption = caption }
            saveFailedMessage = nil
        } else {
            saveFailedMessage = runtime.lastError() ?? "Metadata could not be saved."
        }
        return ok
    }

    private func sectionBlock<Content: View>(
        _ title: String,
        expanded: Binding<Bool>,
        @ViewBuilder content: () -> Content
    ) -> some View {
        VStack(spacing: 0) {
            Button {
                expanded.wrappedValue.toggle()
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: expanded.wrappedValue ? "chevron.down" : "chevron.right")
                        .font(.system(size: 9, weight: .bold))
                        .foregroundStyle(.secondary)
                        .frame(width: 10)
                    Text(title)
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(.primary)
                    Spacer()
                }
                .padding(.horizontal, 10)
                .frame(height: 30)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if expanded.wrappedValue {
                Divider()
                content()
                    .padding(10)
            }
        }
        .background(DesignTokens.color(DesignTokens.Tone.card))
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.card))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.card)
                .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
        )
    }

    private func metaRow(_ key: String, _ value: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(key)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .frame(width: 82, alignment: .leading)
            Text(value)
                .font(.system(size: 11).monospacedDigit())
                .foregroundStyle(.primary)
                .lineLimit(2)
                .truncationMode(.middle)
            Spacer(minLength: 0)
        }
    }

    private func labeledField(
        _ label: String,
        text: Binding<String>,
        field: Field,
        id: String,
        onCommit: @escaping () -> Void
    ) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(label)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
            TextField(label, text: text)
                .textFieldStyle(.roundedBorder)
                .controlSize(.small)
                .focused($focusedField, equals: field)
                .onSubmit(onCommit)
                .accessibilityIdentifier(id)
        }
    }
}
