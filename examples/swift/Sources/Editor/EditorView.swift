// The window: the photo, the Basic sliders, the point curve, Open, Save and
// Export, and Undo and Redo. One view for a Mac window, an iPad and an iPhone:
// the panel sits beside the photo when the window is wider than tall, and
// below it otherwise, so a phone held upright keeps the whole photo in view.
// On a touch screen the curve is never inside the panel's scroll view, where a
// swipe meant to scroll would move a point; where both don't fit, a switch
// shows one.
import RawmakaseBinding
import SwiftUI
import UniformTypeIdentifiers

public struct EditorView: View {
    @State private var model: EditorModel
    @State private var opening = false
    /// What a panel too short for the sliders and the curve shows.
    @State private var page = Page.basic
    @Environment(\.displayScale) private var displayScale

    private enum Page: Hashable {
        case basic, curve
    }

    public init(model: EditorModel) {
        _model = State(initialValue: model)
    }

    public var body: some View {
        GeometryReader { window in
            let size = window.size
            if size.width > size.height && size.width >= 600 {
                HStack(spacing: 0) {
                    photo
                    Divider()
                    // At least the width the five actions take at a size a
                    // finger can hit, which a phone held sideways is near.
                    panel(columns: false).frame(width: min(400, max(372, size.width * 0.34)))
                }
            } else if model.state.photo == nil {
                // Nothing to edit yet: the photo's place takes the window.
                VStack(spacing: 0) {
                    photo
                    Divider()
                    actions.padding(.horizontal).padding(.vertical, 10)
                }
            } else {
                // An iPad upright has room for the curve beside the sliders;
                // a phone stacks them.
                let columns = size.width >= 700
                VStack(spacing: 0) {
                    photo.frame(height: size.height * (columns ? 0.5 : 0.42))
                    Divider()
                    panel(columns: columns)
                }
            }
        }
        .fileImporter(isPresented: $opening, allowedContentTypes: [.image, .rawImage]) {
            result in
            guard case .success(let url) = result else { return }
            Task { await model.open(url) }
        }
    }

    private var photo: some View {
        GeometryReader { geometry in
            ZStack {
                Color.black.ignoresSafeArea()
                if let shown = model.shown {
                    Image(decorative: shown.image, scale: displayScale)
                        .resizable()
                        .aspectRatio(contentMode: .fit)
                } else if model.opening || (model.state.photo != nil && model.message == nil) {
                    // Opening, or the first frame on its way: the first one
                    // after a cold launch waits for Metal's pipelines. A frame
                    // that failed shows its message, not a spinner.
                    ProgressView().controlSize(.large).tint(.white)
                } else if model.state.photo == nil {
                    VStack(spacing: 12) {
                        Text("No photo is open").foregroundStyle(.white.opacity(0.7))
                        Button("Open a Photo…") { opening = true }.buttonStyle(.borderedProminent)
                    }
                }
            }
            .overlay(alignment: .bottom) { notice }
            .overlay(alignment: .topTrailing) {
                // Another photo opening over the one shown.
                if model.opening && model.shown != nil {
                    ProgressView().tint(.white).padding(12)
                }
            }
            .onChange(of: geometry.size, initial: true) { _, size in
                // The view's long edge in pixels: the library fits the photo to it.
                let edge = max(size.width, size.height) * displayScale
                if edge > 0 { model.setView(edge: UInt32(edge.rounded())) }
            }
        }
    }

    /// The last failure or what Save and Export did, over the photo's foot,
    /// where a phone's panel can't scroll it out of sight. A tap dismisses it.
    @ViewBuilder private var notice: some View {
        if let message = model.message {
            Text(message)
                .font(.callout)
                .padding(.horizontal, 12).padding(.vertical, 8)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                .padding(12)
                .onTapGesture { model.dismissMessage() }
                .accessibilityAddTraits(.isButton)
                .accessibilityHint("Dismisses the message")
                .accessibilityIdentifier("message")
                // What was done goes by itself; a failure stays until read.
                .task(id: model.said) {
                    guard model.done else { return }
                    let said = model.said
                    // Cancelled when the view is rebuilt (the window turned):
                    // the message stays, and the new view's task waits again.
                    do { try await Task.sleep(for: .seconds(4)) } catch { return }
                    if model.said == said { model.dismissMessage() }
                }
        }
    }

    /// The actions and the photo's facts, then the sliders and the curve:
    /// side by side in `columns`; on a Mac in one scroll view, which its wheel
    /// scrolls wherever it points; on a touch screen one above the other where
    /// the panel is tall enough for both, and one at a time where it isn't.
    private func panel(columns: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            actions.padding(.horizontal).padding(.vertical, 10)
            Divider()
            if let photo = model.state.photo {
                about(photo).padding([.horizontal, .top])
            }
            GeometryReader { space in
                if model.state.photo == nil {
                    // Nothing to edit: no sliders, no curve, no switch.
                    Color.clear
                } else if columns {
                    HStack(alignment: .top, spacing: 24) {
                        ScrollView { sliders.padding(.vertical) }
                        curve().frame(width: 320).padding(.vertical)
                    }
                    .padding(.horizontal)
                } else if Self.wheel {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 14) {
                            sliders
                            curve()
                        }
                        .padding()
                    }
                } else if space.size.height >= 800 {
                    VStack(spacing: 0) {
                        ScrollView { sliders.padding() }
                        curve().padding()
                    }
                } else {
                    VStack(spacing: 0) {
                        Picker("Panel", selection: $page) {
                            Text("Basic").tag(Page.basic)
                            Text("Tone Curve").tag(Page.curve)
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .padding([.horizontal, .top])
                        switch page {
                        case .basic: ScrollView { sliders.padding() }
                        case .curve: curve(titled: false).padding()
                        }
                        Spacer(minLength: 0)
                    }
                }
            }
        }
    }

    /// Whether the panel scrolls by a wheel or a trackpad, which leave a drag
    /// on the curve alone, rather than by a finger, which a drag would take.
    private static var wheel: Bool {
        #if os(macOS)
            true
        #else
            false
        #endif
    }

    private var sliders: some View {
        VStack(alignment: .leading, spacing: 14) {
            ForEach(model.state.controls, id: \.id) { control in
                ControlSlider(control: control, model: model)
            }
        }
    }

    /// The curve and its Reset, under its name unless the switch above already
    /// shows it.
    @ViewBuilder private func curve(titled: Bool = true) -> some View {
        if let curve = model.state.curve {
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    if titled { Text("Tone Curve").font(.headline) }
                    Spacer()
                    Button("Reset Curve", systemImage: "arrow.counterclockwise") {
                        model.curveReset()
                    }
                    .labelStyle(.iconOnly)
                    .disabled(curve.points.count <= 2)
                    .help("Reset the curve")
                }
                CurveView(curve: curve, model: model)
                    .aspectRatio(1, contentMode: .fit)
                    .frame(maxWidth: 320)
                    .accessibilityIdentifier("curve")
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

    /// Open, Undo, Redo, Save and Export, as buttons large enough to touch.
    /// The keyboard's shortcuts work on a Mac and on an iPad with a keyboard.
    /// Save and Export ask where only on macOS, so only there do their names
    /// end in an ellipsis.
    private var actions: some View {
        // Large enough to touch, or smaller where the window is narrow (an
        // iPad app in Slide Over) rather than running past its edge.
        ViewThatFits(in: .horizontal) {
            #if os(iOS)
                actionRow.controlSize(.large)
            #endif
            actionRow
        }
    }

    private var actionRow: some View {
        HStack(spacing: 8) {
            Button("Open…", systemImage: "folder") { opening = true }
                .keyboardShortcut("o")
                .help("Open a photo (⌘O)")
                .accessibilityIdentifier("open")
            Button("Undo", systemImage: "arrow.uturn.backward") { model.undo() }
                .keyboardShortcut("z")
                .disabled(model.state.history?.canUndo != true)
                .help("Undo (⌘Z)")
                .accessibilityIdentifier("undo")
            Button("Redo", systemImage: "arrow.uturn.forward") { model.redo() }
                .keyboardShortcut("z", modifiers: [.command, .shift])
                .disabled(model.state.history?.canRedo != true)
                .help("Redo (⇧⌘Z)")
                .accessibilityIdentifier("redo")
            Spacer(minLength: 0)
            Button(Self.asks("Save"), systemImage: "square.and.arrow.down") {
                Task { await save() }
            }
            .keyboardShortcut("s")
            .disabled(model.state.photo == nil)
            .help("Save the edit as a recipe (⌘S)")
            .accessibilityIdentifier("save")
            Button(Self.asks("Export"), systemImage: "square.and.arrow.up") {
                Task { await export() }
            }
            .keyboardShortcut("e")
            .disabled(model.state.photo == nil)
            .help("Export the photo (⌘E)")
            .accessibilityIdentifier("export")
        }
        .labelStyle(.iconOnly)
        .buttonStyle(.bordered)
    }

    /// An action's name, with the ellipsis of one that asks something first.
    private static func asks(_ name: String) -> String {
        #if os(macOS)
            name + "…"
        #else
            name
        #endif
    }

    private func about(_ photo: PhotoInfo) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline) {
                Text(photo.name).font(.headline).lineLimit(1).truncationMode(.middle)
                Spacer()
                if model.state.history?.unsaved == true {
                    Text("Edited").font(.caption).foregroundStyle(.secondary)
                }
            }
            Text("\(photo.camera) · \(photo.width) × \(photo.height)")
                .font(.caption).foregroundStyle(.secondary).lineLimit(1)
            if let shown = model.shown {
                Text(
                    String(
                        format: "%@ on the %@ in %.0f ms",
                        shown.draft ? "Draft" : "Frame", shown.gpu ? "GPU" : "CPU",
                        shown.renderMs))
                    .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    .accessibilityIdentifier("frame")
            }
        }
    }

    private func save() async {
        guard let photo = model.state.photo, let target = model.saveTarget() else { return }
        let name = (photo.name as NSString).deletingPathExtension
        // Saving again replaces the photo's recipe.
        guard let url = destination(name, "json", types: [.json], replacing: true) else { return }
        await model.save(target, to: url)
    }

    private func export() async {
        guard let photo = model.state.photo, let capture = model.capture() else { return }
        let name = (photo.name as NSString).deletingPathExtension
        // Each export is a file of its own.
        guard let url = destination(name, "jpg", types: [.jpeg, .tiff, .png], replacing: false)
        else { return }
        await model.export(capture, to: url)
    }

    /// Where to write `name`.`ext`: chosen in a save panel on macOS; on iPadOS
    /// and iOS the app's Documents folder, which the Files app shows as the
    /// app's, under a name no file there has unless `replacing`.
    private func destination(_ name: String, _ ext: String, types: [UTType], replacing: Bool)
        -> URL?
    {
        #if os(macOS)
            let panel = NSSavePanel()
            panel.nameFieldStringValue = "\(name).\(ext)"
            panel.allowedContentTypes = types
            guard panel.runModal() == .OK else { return nil }
            return panel.url
        #else
            guard
                let documents = try? FileManager.default.url(
                    for: .documentDirectory, in: .userDomainMask, appropriateFor: nil,
                    create: true)
            else { return nil }
            var url = documents.appending(path: "\(name).\(ext)")
            var number = 2
            while !replacing && FileManager.default.fileExists(atPath: url.path) {
                url = documents.appending(path: "\(name) \(number).\(ext)")
                number += 1
            }
            return url
        #endif
    }
}

/// A control's name, value and slider. A double-click (or double-tap) on the
/// name or value resets it, and a long press or a secondary click there
/// offers the same; both stay off the slider, where a quick double-click or a
/// finger resting on the thumb is the start of a drag.
private struct ControlSlider: View {
    let control: Control
    let model: EditorModel
    /// Where the drag under way put the slider. The model's position, mapped
    /// back from the value the library rounded to its step, is shown only
    /// between drags: given back to the slider while it is dragged, it
    /// stopped SwiftUI from ever saying the drag ended (Temp's and Contrast's
    /// were seen; any control whose value rounds can), and the next drag
    /// joined its History step. Kept only between the drag's start and end,
    /// so a change without them (VoiceOver's, the keyboard's) leaves none.
    @State private var dragged: Double?
    @State private var dragging = false

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                Text(control.label)
                Spacer()
                Text(control.text).monospacedDigit()
            }
            .contentShape(Rectangle())
            .onTapGesture(count: 2) { model.reset(control) }
            .contextMenu {
                Button("Reset \(control.label)", systemImage: "arrow.counterclockwise") {
                    model.reset(control)
                }
            }
            // A drag is one History step once the slider is let go.
            Slider(
                value: Binding(
                    get: { dragged ?? model.position(control) },
                    set: {
                        if dragging { dragged = $0 }
                        model.move(control, to: $0)
                    }),
                in: 0...1,
                onEditingChanged: { editing in
                    dragging = editing
                    if !editing {
                        dragged = nil
                        model.release()
                    }
                }
            )
            .accessibilityLabel(control.label)
            .accessibilityValue(control.text)
            .accessibilityIdentifier(control.id)
        }
        // A slider taken away mid-drag (the window turned, the panel switched
        // to the curve) never says its drag ended: it ends here.
        .onDisappear {
            if dragging {
                dragging = false
                dragged = nil
                model.release()
            }
        }
    }
}
