import AppKit
import CRAWmakaseFFI
import Foundation
import RawmakaseCore
import RawmakaseUI

// Top-level entry point (NO `@main`): run desktop CLI / updater intercept /
// thumbnail fast-path BEFORE `NSApplication.shared` touches AppKit or WindowServer.
var cliExitCode: Int32 = 0
if rm_cli_try_run(0, nil, &cliExitCode) != 0 {
    exit(cliExitCode)
}

@MainActor
final class RawmakaseAppDelegate: NSObject, NSApplicationDelegate {
    private var runtime: AppRuntime?
    private var mainController: MainWindowController?

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.appearance = DesignTokens.darkAppearance()
        NSApp.setActivationPolicy(.regular)
        do {
            let rt = try AppRuntime(sessionFile: nil, isolatedTest: false)
            let controller = MainWindowController(runtime: rt)
            self.runtime = rt
            self.mainController = controller
            controller.window?.center()
            controller.showWindow(nil)
            NSApp.activate(ignoringOtherApps: true)
        } catch {
            let alert = NSAlert()
            alert.alertStyle = .critical
            alert.messageText = "RAWmakase could not start"
            alert.informativeText = error.localizedDescription
            alert.runModal()
            NSApp.terminate(nil)
        }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let runtime, runtime.lifecycle == .running else {
            return .terminateNow
        }
        guard let mainController else {
            runtime.terminateCleanly()
            return .terminateNow
        }
        return mainController.attemptClose(fromTerminate: true) ? .terminateNow : .terminateLater
    }

    func applicationWillTerminate(_ notification: Notification) {
        runtime?.terminateCleanly()
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        true
    }
}

let app = NSApplication.shared
let delegate = RawmakaseAppDelegate()
app.delegate = delegate
app.run()
