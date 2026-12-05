import AppKit
import CRAWmakaseFFI
import RawmakaseCore
import SwiftUI

/// Compare View (`C`): side-by-side Select vs Candidate stage rendered via
/// `ScreenSlot::Compare` (`rm_library_screen_rgba8`).
struct LibraryCompareStageView: View {
    let runtime: AppRuntime
    var model: LibrarySidebarModel
    var revision: UInt64

    var body: some View {
        let snap = model.snapshot
        let selectId = snap?.compareSelectId ?? snap?.activePhotoId
        let candidateId = snap?.compareCandidateId
        let activeCandidate = snap?.compareActiveCandidate ?? false

        VStack(spacing: 0) {
            HStack(spacing: 12) {
                comparePane(
                    title: "SELECT",
                    photoId: selectId,
                    isActive: !activeCandidate
                ) {
                    runtime.dispatchCommand(["type": "compare_set_active", "candidate": false])
                }

                comparePane(
                    title: "CANDIDATE",
                    photoId: candidateId,
                    isActive: activeCandidate
                ) {
                    runtime.dispatchCommand(["type": "compare_set_active", "candidate": true])
                }
            }
            .padding(14)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(DesignTokens.color(DesignTokens.Tone.deep))

            // Compare action strip
            HStack(spacing: 8) {
                Button("Swap") {
                    runtime.dispatchCommand(["type": "compare_swap"])
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: false, compact: true))
                .frame(width: 64, height: 24)
                .accessibilityIdentifier("library.compare.swap")

                Button("Make Select") {
                    runtime.dispatchCommand(["type": "compare_make_select"])
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: false, compact: true))
                .frame(width: 96, height: 24)
                .accessibilityIdentifier("library.compare.makeSelect")

                Spacer()

                Button {
                    runtime.dispatchCommand(["type": "compare_step_candidate", "delta": -1])
                } label: {
                    Image(systemName: "chevron.left")
                        .frame(width: 24, height: 24)
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: false, compact: true))

                Button {
                    runtime.dispatchCommand(["type": "compare_step_candidate", "delta": 1])
                } label: {
                    Image(systemName: "chevron.right")
                        .frame(width: 24, height: 24)
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: false, compact: true))

                Button("Done") {
                    runtime.dispatchCommand(["type": "set_library_view", "view": "grid"])
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: true, compact: true))
                .frame(width: 60, height: 24)
            }
            .padding(.horizontal, 14)
            .frame(height: 36)
            .background(DesignTokens.color(DesignTokens.Tone.bar))
        }
        .id(revision)
    }

    @ViewBuilder
    private func comparePane(
        title: String,
        photoId: Int64?,
        isActive: Bool,
        onTap: @escaping () -> Void
    ) -> some View {
        VStack(spacing: 0) {
            HStack {
                Text(title)
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(
                        isActive
                            ? DesignTokens.color(DesignTokens.Tone.bright)
                            : DesignTokens.color(DesignTokens.Tone.muted)
                    )
                Spacer()
            }
            .padding(.horizontal, 10)
            .frame(height: 24)
            .background(DesignTokens.color(DesignTokens.Tone.card))

            ZStack {
                DesignTokens.color(DesignTokens.Tone.deep)
                if let photoId,
                   let cg = runtime.screenPreviewImage(slot: RM_SCREEN_SLOT_COMPARE, photoId: photoId, edgePx: 1280)
                {
                    Image(decorative: cg, scale: 1.0)
                        .resizable()
                        .aspectRatio(contentMode: .fit)
                        .padding(8)
                } else {
                    Text(photoId == nil ? "No candidate" : "Loading…")
                        .font(.system(size: 12))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.card))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.card)
                .stroke(
                    isActive
                        ? DesignTokens.color(DesignTokens.accentHover)
                        : DesignTokens.color(DesignTokens.Tone.outline),
                    lineWidth: isActive ? 2 : 1
                )
        )
        .contentShape(Rectangle())
        .onTapGesture(perform: onTap)
    }
}

/// Survey View (`N`): adaptive multi-selected photo grid rendered via
/// `ScreenSlot::Survey` (`rm_library_screen_rgba8`).
struct LibrarySurveyStageView: View {
    let runtime: AppRuntime
    var model: LibrarySidebarModel
    var revision: UInt64

    var body: some View {
        let selected = model.snapshot?.selectedIds ?? []
        let activeId = model.snapshot?.activePhotoId
        let cols = selected.count <= 1 ? 1 : (selected.count <= 4 ? 2 : 3)
        let gridCols = Array(repeating: GridItem(.flexible(), spacing: 12), count: cols)

        VStack(spacing: 0) {
            ScrollView {
                if selected.isEmpty {
                    Text("Select two or more photos to compare in Survey view")
                        .font(.system(size: 13))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                        .padding(.top, 80)
                } else {
                    LazyVGrid(columns: gridCols, spacing: 12) {
                        ForEach(selected, id: \.self) { pid in
                            let isActive = pid == activeId
                            ZStack(alignment: .topTrailing) {
                                ZStack {
                                    DesignTokens.color(DesignTokens.Tone.card)
                                    if let cg = runtime.screenPreviewImage(slot: RM_SCREEN_SLOT_SURVEY, photoId: pid, edgePx: 960) {
                                        Image(decorative: cg, scale: 1.0)
                                            .resizable()
                                            .aspectRatio(contentMode: .fit)
                                            .padding(6)
                                    } else {
                                        ProgressView()
                                            .controlSize(.small)
                                    }
                                }
                                .frame(minHeight: 220, maxHeight: 340)
                                .clipShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.card))
                                .overlay(
                                    RoundedRectangle(cornerRadius: DesignTokens.Radius.card)
                                        .stroke(
                                            isActive
                                                ? DesignTokens.color(DesignTokens.accentHover)
                                                : DesignTokens.color(DesignTokens.Tone.outline),
                                            lineWidth: isActive ? 2 : 1
                                        )
                                )
                                .onTapGesture {
                                    runtime.selectLibraryPhoto(pid)
                                }

                                if selected.count > 1 {
                                    Button {
                                        runtime.dispatchCommand([
                                            "type": "click_photo",
                                            "photo_id": pid,
                                            "command": true,
                                        ])
                                    } label: {
                                        Image(systemName: "xmark.circle.fill")
                                            .font(.system(size: 15))
                                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.strong))
                                            .padding(6)
                                    }
                                    .buttonStyle(.plain)
                                    .help("Remove from Survey")
                                }
                            }
                        }
                    }
                    .padding(14)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(DesignTokens.color(DesignTokens.Tone.deep))
        }
        .id(revision)
    }
}
