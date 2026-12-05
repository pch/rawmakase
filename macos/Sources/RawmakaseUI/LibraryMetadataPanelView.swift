import AppKit
import RawmakaseCore
import SwiftUI

/// Collapsible right Library Metadata & Photo Info inspector: EXIF summary,
/// interactive Rating / Flag / Color Label controls, and Copy Name / Title /
/// Caption editing with strict `hostState.textFocused` guarding.
struct LibraryMetadataPanelView: View {
    let runtime: AppRuntime
    var model: LibrarySidebarModel

    @State private var copyNameDraft = ""
    @State private var titleDraft = ""
    @State private var captionDraft = ""
    @State private var loadedPhotoId: Int64 = -1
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
        VStack(spacing: 0) {
            HStack {
                Text("Metadata")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                Spacer()
                if let count = model.snapshot?.selectedIds.count, count > 1 {
                    Text("\(count) selected")
                        .font(.system(size: 11).monospacedDigit())
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
                }
            }
            .padding(.horizontal, 14)
            .frame(height: 36)
            .background(DesignTokens.color(DesignTokens.Tone.bar))

            Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))

            ScrollView(.vertical, showsIndicators: true) {
                if let info = model.snapshot?.activeInfo {
                    VStack(alignment: .leading, spacing: 12) {
                        // File identity card
                        infoCard {
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(spacing: 6) {
                                    Text(info.fileName)
                                        .font(.system(size: 12, weight: .semibold))
                                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                                        .lineLimit(2)
                                        .truncationMode(.middle)
                                    Spacer(minLength: 0)
                                }
                                if info.missing {
                                    Label("File offline or missing", systemImage: "exclamationmark.triangle.fill")
                                        .font(.system(size: 11))
                                        .foregroundStyle(DesignTokens.color(DesignTokens.warning))
                                }
                                if info.isVirtualCopy {
                                    Label("Virtual Copy", systemImage: "doc.on.doc")
                                        .font(.system(size: 11))
                                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.soft))
                                }
                                if !info.dimensions.isEmpty {
                                    metaRow("Dimensions", info.dimensions)
                                }
                                if !info.camera.isEmpty {
                                    metaRow("Camera", info.camera)
                                }
                                if !info.lens.isEmpty {
                                    metaRow("Lens", info.lens)
                                }
                                if !info.exposureLine.isEmpty {
                                    metaRow("Exposure", info.exposureLine)
                                }
                                if !info.date.isEmpty {
                                    metaRow("Captured", info.date)
                                }
                            }
                        }

                        // Rating, Flag, Color Label controls
                        infoCard {
                            VStack(alignment: .leading, spacing: 10) {
                                Text("ATTRIBUTES")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))

                                HStack {
                                    Text("Rating")
                                        .font(.system(size: 11))
                                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.label))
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
                                                            : DesignTokens.color(DesignTokens.Tone.faint)
                                                    )
                                            }
                                            .buttonStyle(.plain)
                                            .accessibilityIdentifier("metadata.rating.\(star)")
                                        }
                                    }
                                }

                                HStack {
                                    Text("Flag")
                                        .font(.system(size: 11))
                                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.label))
                                    Spacer()
                                    HStack(spacing: 4) {
                                        flagButton("Pick", flag: 1, active: info.flag == 1)
                                        flagButton("None", flag: 0, active: info.flag == 0)
                                        flagButton("Reject", flag: -1, active: info.flag == -1)
                                    }
                                }

                                HStack {
                                    Text("Label")
                                        .font(.system(size: 11))
                                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.label))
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
                                                            .stroke(
                                                                active ? DesignTokens.color(DesignTokens.Tone.bright) : Color.clear,
                                                                lineWidth: 2
                                                            )
                                                    )
                                            }
                                            .buttonStyle(.plain)
                                            .help(item.title)
                                            .accessibilityIdentifier("metadata.label.\(item.key)")
                                        }
                                    }
                                }
                            }
                        }

                        // Editable descriptive fields: Copy Name, Title, Caption
                        infoCard {
                            VStack(alignment: .leading, spacing: 8) {
                                Text("DESCRIPTIVE")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))

                                if info.isVirtualCopy {
                                    labeledField("Copy Name", text: $copyNameDraft, field: .copyName, id: "metadata.copyName") {
                                        commitMetadata(photoId: info.id, copyName: copyNameDraft)
                                    }
                                }

                                labeledField("Title", text: $titleDraft, field: .title, id: "metadata.title") {
                                    commitMetadata(photoId: info.id, title: titleDraft)
                                }

                                VStack(alignment: .leading, spacing: 4) {
                                    Text("Caption")
                                        .font(.system(size: 11))
                                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.label))
                                    TextField("Add caption…", text: $captionDraft, axis: .vertical)
                                        .lineLimit(2...4)
                                        .textFieldStyle(.plain)
                                        .font(.system(size: 12))
                                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                                        .padding(6)
                                        .background(
                                            RoundedRectangle(cornerRadius: 5)
                                                .fill(DesignTokens.color(DesignTokens.Tone.field))
                                                .overlay(
                                                    RoundedRectangle(cornerRadius: 5)
                                                        .stroke(
                                                            focusedField == .caption
                                                                ? DesignTokens.color(DesignTokens.accentHover)
                                                                : DesignTokens.color(DesignTokens.Tone.outline),
                                                            lineWidth: 1
                                                        )
                                                )
                                        )
                                        .focused($focusedField, equals: .caption)
                                        .onSubmit {
                                            commitMetadata(photoId: info.id, caption: captionDraft)
                                        }
                                        .accessibilityIdentifier("metadata.caption")
                                }

                                HStack {
                                    Spacer()
                                    Button("Save Metadata") {
                                        commitMetadata(
                                            photoId: info.id,
                                            copyName: info.isVirtualCopy ? copyNameDraft : nil,
                                            title: titleDraft,
                                            caption: captionDraft
                                        )
                                        focusedField = nil
                                    }
                                    .buttonStyle(StudioSwiftUIButtonStyle(primary: false, compact: true))
                                    .font(.system(size: 11, weight: .medium))
                                    .padding(.horizontal, 10)
                                    .frame(height: 24)
                                    .accessibilityIdentifier("metadata.save")
                                }
                            }
                        }
                    }
                    .padding(10)
                    .onAppear { syncDrafts(from: info) }
                    .onChange(of: info) { _, next in syncDrafts(from: next) }
                } else {
                    VStack(spacing: 6) {
                        Image(systemName: "info.circle")
                            .font(.system(size: 20))
                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                        Text("No Photo Selected")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.top, 48)
                }
            }
        }
        .background(DesignTokens.color(DesignTokens.Tone.panel))
        .onChange(of: focusedField) { _, field in
            runtime.hostState.textFocused = (field != nil)
        }
    }

    private func syncDrafts(from info: ActivePhotoInfo) {
        if loadedPhotoId != info.id || focusedField == nil {
            loadedPhotoId = info.id
            copyNameDraft = info.copyName
            titleDraft = info.title
            captionDraft = info.caption
        }
    }

    private func commitMetadata(
        photoId: Int64,
        copyName: String? = nil,
        title: String? = nil,
        caption: String? = nil
    ) {
        var payload: [String: Any] = [
            "type": "edit_photo_metadata",
            "photo_id": photoId,
        ]
        if let copyName { payload["copy_name"] = copyName }
        if let title { payload["title"] = title }
        if let caption { payload["caption"] = caption }
        runtime.dispatchCommand(payload)
    }

    private func labeledField(
        _ label: String,
        text: Binding<String>,
        field: Field,
        id: String,
        onCommit: @escaping () -> Void
    ) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label)
                .font(.system(size: 11))
                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.label))
            TextField(label, text: text)
                .textFieldStyle(.plain)
                .font(.system(size: 12))
                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                .padding(.horizontal, 6)
                .frame(height: 24)
                .background(
                    RoundedRectangle(cornerRadius: 5)
                        .fill(DesignTokens.color(DesignTokens.Tone.field))
                        .overlay(
                            RoundedRectangle(cornerRadius: 5)
                                .stroke(
                                    focusedField == field
                                        ? DesignTokens.color(DesignTokens.accentHover)
                                        : DesignTokens.color(DesignTokens.Tone.outline),
                                    lineWidth: 1
                                )
                        )
                )
                .focused($focusedField, equals: field)
                .onSubmit(onCommit)
                .accessibilityIdentifier(id)
        }
    }

    private func flagButton(_ title: String, flag: Int, active: Bool) -> some View {
        Button {
            runtime.dispatchCommand(["type": "set_flag", "flag": flag])
        } label: {
            Text(title)
                .font(.system(size: 10, weight: .medium))
                .padding(.horizontal, 6)
                .frame(height: 20)
                .background(
                    RoundedRectangle(cornerRadius: 4)
                        .fill(active ? DesignTokens.color(DesignTokens.accent) : DesignTokens.color(DesignTokens.Tone.field))
                )
                .foregroundStyle(
                    active ? DesignTokens.color(DesignTokens.Tone.bright) : DesignTokens.color(DesignTokens.Tone.secondary)
                )
        }
        .buttonStyle(.plain)
    }

    private func metaRow(_ label: String, _ value: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
                .font(.system(size: 11))
                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                .frame(width: 68, alignment: .leading)
            Text(value)
                .font(.system(size: 11).monospacedDigit())
                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))
                .lineLimit(2)
            Spacer(minLength: 0)
        }
    }

    private func infoCard<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        content()
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: DesignTokens.Radius.card)
                    .fill(DesignTokens.color(DesignTokens.Tone.card))
                    .overlay(
                        RoundedRectangle(cornerRadius: DesignTokens.Radius.card)
                            .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
                    )
            )
    }
}
