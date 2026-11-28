// The app: `swift run EditorApp [--photo=<path>]` on macOS after
// scripts/build.sh. The same scene is an iPad or iPhone app's, in an app
// bundle an Xcode project makes.
import Editor
import SwiftUI

#if os(macOS)
    import AppKit
#endif

@main
struct EditorApp: App {
    @State private var model: Result<EditorModel, Error>

    init() {
        model = Result { try MainActor.assumeIsolated { try EditorModel() } }
        #if os(macOS)
            // Run from the command line, the process starts as a background one.
            NSApplication.shared.setActivationPolicy(.regular)
            NSApplication.shared.activate()
        #endif
    }

    /// The photo named on the command line (`--photo=<path>`), opened at once.
    private static let photo = CommandLine.arguments
        .first { $0.hasPrefix("--photo=") }
        .map { URL(fileURLWithPath: String($0.dropFirst("--photo=".count))) }

    var body: some Scene {
        WindowGroup("RAWmakase on Swift") {
            switch model {
            case .success(let model):
                EditorView(model: model).frame(minWidth: 900, minHeight: 560)
                    .task { if let photo = Self.photo { await model.open(photo) } }
            case .failure(let error):
                Text(verbatim: "The editor could not start: \(error)").padding()
            }
        }
        .defaultSize(width: 1100, height: 820)
    }
}
