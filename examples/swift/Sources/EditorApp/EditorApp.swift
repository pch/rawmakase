// The app: `swift run EditorApp [--photo=<path>]` on macOS after
// scripts/build.sh, and the iPad and iPhone app App/RAWmakase.xcodeproj
// builds from this same file, which bundles a synthetic chart DNG and opens it.
import Editor
import SwiftUI

#if os(macOS)
    import AppKit
#endif

@main
struct EditorApp: App {
    @State private var model: Result<EditorModel, Error>
    /// Whether the photo given at launch was opened: once, though the system
    /// may open the scene's window again.
    @State private var launched = false

    init() {
        model = Result { try MainActor.assumeIsolated { try EditorModel() } }
        #if os(macOS)
            // Run from the command line, the process starts as a background one.
            NSApplication.shared.setActivationPolicy(.regular)
            NSApplication.shared.activate()
        #endif
    }

    /// The photo opened at once: the one named on the command line
    /// (`--photo=<path>`), or else the sample the app bundle carries, which
    /// `swift run` has none of. `--photo=` with no path opens nothing.
    private static let photo: URL? = {
        if let argument = CommandLine.arguments.first(where: { $0.hasPrefix("--photo=") }) {
            let path = String(argument.dropFirst("--photo=".count))
            return path.isEmpty ? nil : URL(fileURLWithPath: path)
        }
        return Bundle.main.url(forResource: "synthetic-d65", withExtension: "dng")
    }()

    var body: some Scene {
        WindowGroup("RAWmakase on Swift") {
            switch model {
            case .success(let model):
                EditorView(model: model)
                    #if os(macOS)
                        .frame(minWidth: 900, minHeight: 560)
                    #endif
                    .task {
                        guard !launched, let photo = Self.photo else { return }
                        launched = true
                        await model.open(photo)
                    }
            case .failure(let error):
                Text(verbatim: "The editor could not start: \(error)").padding()
            }
        }
        .defaultSize(width: 1100, height: 900)
    }
}
