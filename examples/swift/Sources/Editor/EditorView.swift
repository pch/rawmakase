// The window: the photo, the Basic sliders, the point curve, Open, Save and
// Export, and Undo and Redo.
import RawmakaseBinding
import SwiftUI
import UniformTypeIdentifiers

public struct EditorView: View {
    @State private var model: EditorModel
    @State private var opening = false
    @Environment(\.displayScale) private var displayScale

    public init(model: EditorModel) {
        _model = State(initialValue: model)
    }

    public var body: some View {
        HStack(spacing: 0) {
            photo
            Divider()
            panel.frame(width: 300)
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
                Color.black
                if let shown = model.shown {
                    Image(decorative: shown.image, scale: displayScale)
                        .resizable()
                        .aspectRatio(contentMode: .fit)
                } else if model.state.photo == nil {
                    Text("Open a photo").foregroundStyle(.secondary)
                }
            }
            .onChange(of: geometry.size, initial: true) { _, size in
                // The view's long edge in pixels: the library fits the photo to it.
                let edge = max(size.width, size.height) * displayScale
                if edge > 0 { model.setView(edge: UInt32(edge.rounded())) }
            }
        }
    }

    private var panel: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Button("Open…") { opening = true }
                    Button("Save…") { Task { await save() } }
                        .keyboardShortcut("s")
                        .disabled(model.state.photo == nil)
                    Button("Export") { Task { await export() } }
                        .disabled(model.state.photo == nil)
                }
                HStack {
                    Button("Undo") { model.undo() }
                        .keyboardShortcut("z")
                        .disabled(model.state.history?.canUndo != true)
                    Button("Redo") { model.redo() }
                        .keyboardShortcut("z", modifiers: [.command, .shift])
                        .disabled(model.state.history?.canRedo != true)
                    Spacer()
                    if model.state.history?.unsaved == true {
                        Text("Edited").font(.caption).foregroundStyle(.secondary)
                    }
                }
                if let photo = model.state.photo {
                    VStack(alignment: .leading) {
                        Text(photo.name).font(.headline)
                        Text("\(photo.camera) · \(photo.width) × \(photo.height)")
                            .font(.caption).foregroundStyle(.secondary)
                        if let shown = model.shown {
                            Text(
                                String(
                                    format: "%@ on the %@ in %.0f ms",
                                    shown.draft ? "Draft" : "Frame", shown.gpu ? "GPU" : "CPU",
                                    shown.renderMs))
                                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    }
                }
                ForEach(model.state.controls, id: \.id) { control in
                    slider(control)
                }
                if let curve = model.state.curve {
                    CurveView(curve: curve, model: model).frame(height: 240)
                }
                if let message = model.message {
                    Text(message).font(.caption).foregroundStyle(.secondary)
                }
            }
            .padding()
        }
    }

    private func slider(_ control: Control) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack {
                // Double-click (or double-tap) the label to reset the control.
                Text(control.label).onTapGesture(count: 2) { model.reset(control) }
                Spacer()
                Text(control.text).monospacedDigit()
            }
            // A drag is one History step once the slider is let go.
            Slider(
                value: Binding(
                    get: { model.position(control) },
                    set: { model.move(control, to: $0) }),
                in: 0...1,
                onEditingChanged: { editing in if !editing { model.release() } })
        }
    }

    private func save() async {
        guard let photo = model.state.photo, let target = model.saveTarget() else { return }
        let name = (photo.name as NSString).deletingPathExtension + ".json"
        #if os(macOS)
            let panel = NSSavePanel()
            panel.nameFieldStringValue = name
            panel.allowedContentTypes = [.json]
            guard panel.runModal() == .OK, let url = panel.url else { return }
        #else
            guard
                let documents = try? FileManager.default.url(
                    for: .documentDirectory, in: .userDomainMask, appropriateFor: nil,
                    create: true)
            else { return }
            let url = documents.appending(path: name)
        #endif
        await model.save(target, to: url)
    }

    private func export() async {
        guard let photo = model.state.photo, let capture = model.capture() else { return }
        let name = (photo.name as NSString).deletingPathExtension + ".jpg"
        #if os(macOS)
            let panel = NSSavePanel()
            panel.nameFieldStringValue = name
            panel.allowedContentTypes = [.jpeg, .tiff, .png]
            guard panel.runModal() == .OK, let url = panel.url else { return }
        #else
            // The app's Documents folder, which the Files app shows.
            guard
                let documents = try? FileManager.default.url(
                    for: .documentDirectory, in: .userDomainMask, appropriateFor: nil,
                    create: true)
            else { return }
            let url = documents.appending(path: name)
        #endif
        await model.export(capture, to: url)
    }
}
