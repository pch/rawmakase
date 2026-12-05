import AppKit
import CRAWmakaseFFI
import RawmakaseCore
import SwiftUI

/// Compare View (`C`): side-by-side Select vs Candidate stage rendered via
/// `ScreenSlot::Compare` (`rm_library_set_screen_demand` + `rm_library_screen_rgba8`)
/// with bounded screen cache demand and native macOS toolbar buttons.
struct LibraryCompareStageView: View {
    let runtime: AppRuntime
    var model: LibrarySidebarModel
    var revision: UInt64

    var body: some View {
        let snap = model.snapshot
        let selectId = snap?.compareSelectId ?? snap?.activePhotoId
        let candidateId = snap?.compareCandidateId
        let activeCandidate = snap?.compareActiveCandidate ?? false
        let demanded: [Int64] = [selectId, candidateId].compactMap { $0 }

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

            Divider()

            // Native Compare action strip
            HStack(spacing: 8) {
                Button("Swap") {
                    runtime.dispatchCommand(["type": "compare_swap"])
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .accessibilityIdentifier("library.compare.swap")

                Button("Make Select") {
                    runtime.dispatchCommand(["type": "compare_make_select"])
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .accessibilityIdentifier("library.compare.makeSelect")

                Spacer()

                Button {
                    runtime.dispatchCommand(["type": "compare_step_candidate", "delta": -1])
                } label: {
                    Image(systemName: "chevron.left")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .help("Previous Candidate")

                Button {
                    runtime.dispatchCommand(["type": "compare_step_candidate", "delta": 1])
                } label: {
                    Image(systemName: "chevron.right")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .help("Next Candidate")

                Button("Done") {
                    runtime.dispatchCommand(["type": "set_library_view", "view": "grid"])
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
            }
            .padding(.horizontal, 14)
            .frame(height: 36)
            .background(DesignTokens.color(DesignTokens.Tone.bar))
        }
        .onAppear {
            runtime.setScreenDemand(slot: RM_SCREEN_SLOT_COMPARE, photoIds: demanded, edgePx: 1280)
        }
        .onChange(of: demanded) { _, next in
            runtime.setScreenDemand(slot: RM_SCREEN_SLOT_COMPARE, photoIds: next, edgePx: 1280)
        }
        .onDisappear {
            runtime.setScreenDemand(slot: RM_SCREEN_SLOT_COMPARE, photoIds: [], edgePx: 1280)
        }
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
                    .foregroundStyle(isActive ? .primary : .secondary)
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
                        .foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.card))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.card)
                .stroke(
                    isActive ? Color.accentColor : DesignTokens.color(DesignTokens.Tone.outline),
                    lineWidth: isActive ? 2 : 1
                )
        )
        .contentShape(Rectangle())
        .onTapGesture(perform: onTap)
    }
}

/// Survey View (`N`): adaptive multi-selected photo grid rendered via
/// `ScreenSlot::Survey` with bounded screen demand.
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
                        .foregroundStyle(.secondary)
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
                                            isActive ? Color.accentColor : DesignTokens.color(DesignTokens.Tone.outline),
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
                                            .foregroundStyle(.secondary)
                                            .padding(6)
                                    }
                                    .buttonStyle(.borderless)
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
        .onAppear {
            runtime.setScreenDemand(slot: RM_SCREEN_SLOT_SURVEY, photoIds: selected, edgePx: 960)
        }
        .onChange(of: selected) { _, next in
            runtime.setScreenDemand(slot: RM_SCREEN_SLOT_SURVEY, photoIds: next, edgePx: 960)
        }
        .onDisappear {
            runtime.setScreenDemand(slot: RM_SCREEN_SLOT_SURVEY, photoIds: [], edgePx: 960)
        }
    }
}

/// Library Loupe Toolbar directly under the Loupe viewport (`workspace.rs:1797-1814`):
/// Left: view buttons; Right: Magnifier + Zoom slider (`Fit` / `100%` / zoom %).
struct LibraryLoupeToolbarView: View {
    let runtime: AppRuntime
    var model: LibrarySidebarModel
    var zoomOn: Bool
    var zoomLevel: Float
    var zoomLabel: String

    var body: some View {
        let currentView = model.snapshot?.view ?? "loupe"
        HStack(spacing: 10) {
            Picker("View", selection: Binding(
                get: { currentView },
                set: { next in
                    runtime.dispatchCommand(["type": "set_library_view", "view": next])
                }
            )) {
                Image(systemName: "square.grid.2x2").tag("grid")
                Image(systemName: "photo").tag("loupe")
                Image(systemName: "rectangle.split.2x1").tag("compare")
                Image(systemName: "rectangle.grid.2x2").tag("survey")
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .controlSize(.small)
            .frame(width: 132)

            Spacer()

            Button {
                runtime.dispatchCommand(["type": "toggle_zoom"])
            } label: {
                Image(systemName: zoomOn ? "minus.magnifyingglass" : "plus.magnifyingglass")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .help("Toggle Zoom · Z")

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
            .frame(width: 110)

            Button(zoomLabel) {
                runtime.dispatchCommand(["type": "toggle_zoom"])
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .font(.system(size: 11).monospacedDigit())
            .frame(minWidth: 46)
            .accessibilityIdentifier("library.loupe.zoomLabel")
        }
        .padding(.horizontal, 12)
        .frame(height: 36)
        .background(DesignTokens.color(DesignTokens.Tone.deep))
    }
}
