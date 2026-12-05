import AppKit
import CRAWmakaseFFI
import CoreGraphics
import ImageIO
import RawmakaseCore
import RawmakaseUI
import RawmakaseViewport
import UniformTypeIdentifiers
import XCTest

/// Deterministic visual & layout verification suite for Milestone 2A (`AGENTS.md`
/// "Interface changes"). Runs layout assertions on every `swift test`, and writes
/// all 7 composited Milestone 2A PNGs when `RAWMAKASE_MACOS_SHOTS` is set.
@MainActor
final class ScreenshotTests: XCTestCase {
    private let windowSize = NSSize(width: 1360, height: 840)

    private func ensureAppInitialized() {
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        app.appearance = DesignTokens.darkAppearance()
    }

    private func syntheticDngPath() -> String {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("tests/corpus/charts/synthetic-d65.dng")
            .path
    }

    private func shotsDir() -> URL? {
        guard let raw = ProcessInfo.processInfo.environment["RAWMAKASE_MACOS_SHOTS"],
              !raw.isEmpty
        else { return nil }
        let url = URL(fileURLWithPath: raw, isDirectory: true)
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func layoutWindow(_ window: NSWindow) {
        window.setContentSize(windowSize)
        window.contentView?.frame = NSRect(origin: .zero, size: windowSize)
        window.contentView?.needsLayout = true
        window.contentView?.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.08))
        window.contentView?.layoutSubtreeIfNeeded()
    }

    private func waitForRender(_ runtime: AppRuntime, minRev: UInt64 = 1, timeout: TimeInterval = 6.0) -> Bool {
        let deadline = Date(timeIntervalSinceNow: timeout)
        while Date() < deadline {
            runtime.tickNow()
            if let snap = runtime.latestSnapshot,
               snap.develop.hasImage,
               !snap.develop.loading,
               snap.develop.surfaceRevision >= minRev,
               snap.develop.status.contains("full quality")
            {
                return true
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        return false
    }

    private func captureComposite(
        window: NSWindow,
        runtime: AppRuntime,
        viewportView: DevelopViewportNSView? = nil,
        overlayView: DevelopOverlayView? = nil
    ) throws -> CGImage {
        let contentView = try XCTUnwrap(window.contentView)
        let captureRoot = contentView.superview ?? contentView
        captureRoot.layoutSubtreeIfNeeded()
        let scale: CGFloat = 2.0
        let widthPx = Int((captureRoot.bounds.width * scale).rounded())
        let heightPx = Int((captureRoot.bounds.height * scale).rounded())

        let colorSpace = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(
            data: nil,
            width: widthPx,
            height: heightPx,
            bitsPerComponent: 8,
            bytesPerRow: widthPx * 4,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw NSError(domain: "ScreenshotTests", code: 1)
        }

        if let baseImage = renderViewToCGImage(captureRoot, scale: scale) {
            ctx.draw(baseImage, in: CGRect(x: 0, y: 0, width: widthPx, height: heightPx))
        }

        if let vp = viewportView, !vp.isHidden, vp.superview != nil, vp.bounds.width > 1, vp.bounds.height > 1 {
            let rectInRoot = vp.convert(vp.bounds, to: captureRoot)
            let vpPxRect = CGRect(
                x: (rectInRoot.origin.x * scale).rounded(),
                y: (rectInRoot.origin.y * scale).rounded(),
                width: max(1, (rectInRoot.width * scale).rounded()),
                height: max(1, (rectInRoot.height * scale).rounded())
            )
            if let vpImage = runtime.snapshotViewportCGImage(
                widthPx: UInt32(vpPxRect.width),
                heightPx: UInt32(vpPxRect.height)
            ) {
                ctx.draw(vpImage, in: vpPxRect)
            }
            if let overlay = overlayView, let overlayImg = renderViewToCGImage(overlay, scale: scale) {
                ctx.draw(overlayImg, in: vpPxRect)
            }
        }

        guard let finalImg = ctx.makeImage() else {
            throw NSError(domain: "ScreenshotTests", code: 2)
        }
        return finalImg
    }

    private func renderViewToCGImage(_ view: NSView, scale: CGFloat) -> CGImage? {
        let bounds = view.bounds
        guard bounds.width > 0, bounds.height > 0 else { return nil }
        guard let rep = NSBitmapImageRep(
            bitmapDataPlanes: nil,
            pixelsWide: Int((bounds.width * scale).rounded()),
            pixelsHigh: Int((bounds.height * scale).rounded()),
            bitsPerSample: 8,
            samplesPerPixel: 4,
            hasAlpha: true,
            isPlanar: false,
            colorSpaceName: .calibratedRGB,
            bytesPerRow: 0,
            bitsPerPixel: 0
        ) else { return nil }
        rep.size = bounds.size
        view.cacheDisplay(in: bounds, to: rep)
        return rep.cgImage
    }

    private func writePNG(_ image: CGImage, named filename: String) throws {
        guard let dir = shotsDir() else { return }
        let outURL = dir.appendingPathComponent(filename)
        guard let dest = CGImageDestinationCreateWithURL(
            outURL as CFURL,
            UTType.png.identifier as CFString,
            1,
            nil
        ) else {
            throw NSError(domain: "ScreenshotTests", code: 3)
        }
        CGImageDestinationAddImage(dest, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(dest), "Failed to write \(outURL.path)")
    }

    // 1. library_grid_empty.png
    func testShot1LibraryGridEmpty() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-shot-empty-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)

        let catPath = tempDir.appendingPathComponent("EmptyStudio.rawmakase").path
        runtime.openCatalog(path: catPath, create: true)
        let deadline = Date(timeIntervalSinceNow: 4.0)
        while Date() < deadline {
            runtime.tickNow()
            if runtime.latestSnapshot?.hasCatalog == true { break }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        layoutWindow(window)
        XCTAssertEqual(runtime.libraryVisibleCount(), 0)

        let shot = try captureComposite(window: window, runtime: runtime)
        try writePNG(shot, named: "library_grid_empty.png")
    }

    // 2. library_grid_long_names_selection.png
    func testShot2LibraryGridLongNamesAndSelection() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-shot-rich-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)

        XCTAssertTrue(runtime.testSeedRichCatalog(directory: tempDir.path, dngSource: nil))
        runtime.tickNow()

        // Multi-select first 3 photos and edit title/caption on active photo (rows[2])
        let rows = runtime.fetchLibraryRange(offset: 0, limit: 3).items
        XCTAssertEqual(rows.count, 3)
        XCTAssertTrue(runtime.dispatchCommand(["type": "click_photo", "photo_id": rows[0].id]))
        XCTAssertTrue(runtime.dispatchCommand(["type": "click_photo", "photo_id": rows[2].id, "shift": true]))
        runtime.tickNow()
        let activeId = runtime.latestSnapshot?.selectedPhotoId ?? rows[2].id
        XCTAssertTrue(runtime.dispatchCommand([
            "type": "edit_photo_metadata",
            "photo_id": activeId,
            "title": "Alpine Sunrise Panorama",
            "caption": "High dynamic range master frame from the Dolomites crest.",
        ]))
        // Switch cell style to Expanded so details line shows cleanly
        XCTAssertTrue(runtime.dispatchCommand(["type": "cycle_grid_cell_style"]))
        runtime.tickNow()
        layoutWindow(window)

        let shot = try captureComposite(window: window, runtime: runtime)
        try writePNG(shot, named: "library_grid_long_names_selection.png")
    }

    // 3. library_loupe.png
    func testShot3LibraryLoupe() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-shot-loupe-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)

        XCTAssertTrue(runtime.testSeedRichCatalog(directory: tempDir.path, dngSource: nil))
        runtime.tickNow()
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_library_view", "view": "loupe"]))
        XCTAssertTrue(waitForRender(runtime))
        layoutWindow(window)

        let shot = try captureComposite(
            window: window,
            runtime: runtime,
            viewportView: controller.sharedViewportView
        )
        try writePNG(shot, named: "library_loupe.png")
    }

    // 4. develop_basic_full.png
    func testShot4DevelopBasicFull() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-shot-dev-basic-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)

        XCTAssertTrue(runtime.testSeedRichCatalog(directory: tempDir.path, dngSource: nil))
        runtime.tickNow()
        let firstId = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first?.id)
        runtime.openDevelopPhoto(firstId)
        XCTAssertTrue(waitForRender(runtime))

        runtime.setDevelopParam(name: "exposure", value: 0.45)
        runtime.setDevelopParam(name: "contrast", value: 18)
        runtime.setDevelopParam(name: "highlights", value: -24)
        runtime.setDevelopParam(name: "shadows", value: 32)
        runtime.setDevelopParam(name: "vibrance", value: 16)
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_develop_tab", "tab": "history"]))
        XCTAssertTrue(runtime.dispatchCommand(["type": "create_snapshot", "name": "Golden Hour"]))

        let nextRev = (runtime.latestSnapshot?.develop.surfaceRevision ?? 0) + 1
        _ = waitForRender(runtime, minRev: nextRev, timeout: 3.0)
        layoutWindow(window)

        let shot = try captureComposite(
            window: window,
            runtime: runtime,
            viewportView: controller.sharedViewportView,
            overlayView: controller.developController.overlayView
        )
        try writePNG(shot, named: "develop_basic_full.png")
    }

    // 5. develop_tone_curve.png
    func testShot5DevelopToneCurve() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-shot-dev-curve-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)

        XCTAssertTrue(runtime.testSeedRichCatalog(directory: tempDir.path, dngSource: nil))
        runtime.tickNow()
        let firstId = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first?.id)
        runtime.openDevelopPhoto(firstId)
        XCTAssertTrue(waitForRender(runtime))

        controller.developController.inspectorModel.basicExpanded = false
        controller.developController.inspectorModel.toneCurveExpanded = true
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_curve_histogram_shown", "shown": true]))
        XCTAssertTrue(runtime.dispatchCommand([
            "type": "set_tone_curve_points",
            "channel": "rgb",
            "points": [[Float(0.0), Float(0.02)], [Float(0.25), Float(0.18)], [Float(0.55), Float(0.58)], [Float(0.78), Float(0.86)], [Float(1.0), Float(0.98)]],
        ]))
        let nextRev = (runtime.latestSnapshot?.develop.surfaceRevision ?? 0) + 1
        _ = waitForRender(runtime, minRev: nextRev, timeout: 3.0)
        layoutWindow(window)

        let shot = try captureComposite(
            window: window,
            runtime: runtime,
            viewportView: controller.sharedViewportView,
            overlayView: controller.developController.overlayView
        )
        try writePNG(shot, named: "develop_tone_curve.png")
    }

    // 6. develop_hsl_mixer.png
    func testShot6DevelopHslMixer() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-shot-dev-hsl-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)

        XCTAssertTrue(runtime.testSeedRichCatalog(directory: tempDir.path, dngSource: nil))
        runtime.tickNow()
        let firstId = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first?.id)
        runtime.openDevelopPhoto(firstId)
        XCTAssertTrue(waitForRender(runtime))

        controller.developController.inspectorModel.basicExpanded = false
        controller.developController.inspectorModel.colorMixerExpanded = true
        runtime.setDevelopParam(name: "band1.hue", value: -14)
        runtime.setDevelopParam(name: "band2.hue", value: 18)
        runtime.setDevelopParam(name: "band6.hue", value: -22)
        runtime.setDevelopParam(name: "band1.sat", value: 24)
        runtime.setDevelopParam(name: "band6.sat", value: 30)
        let nextRev = (runtime.latestSnapshot?.develop.surfaceRevision ?? 0) + 1
        _ = waitForRender(runtime, minRev: nextRev, timeout: 3.0)
        layoutWindow(window)

        let shot = try captureComposite(
            window: window,
            runtime: runtime,
            viewportView: controller.sharedViewportView,
            overlayView: controller.developController.overlayView
        )
        try writePNG(shot, named: "develop_hsl_mixer.png")
    }

    // 7. develop_hdr_mode.png
    func testShot7DevelopHdrMode() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-shot-dev-hdr-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)

        // Simulate an XDR display with 4x EDR potential headroom (2.0 stops)
        runtime.hostState.displayHdrCurrent = 4.0
        runtime.hostState.displayHdrPotential = 4.0

        XCTAssertTrue(runtime.testSeedRichCatalog(directory: tempDir.path, dngSource: syntheticDngPath()))
        runtime.tickNow()

        let rows = runtime.fetchLibraryRange(offset: 0, limit: 20).items
        let dngRow = try XCTUnwrap(rows.first(where: { $0.fileName.hasSuffix(".dng") }) ?? rows.first)
        runtime.openDevelopPhoto(dngRow.id)
        XCTAssertTrue(waitForRender(runtime, timeout: 8.0))

        // Use camera matrix profile (ACR3 HDR tone curve) and HDR-supported
        // sliders so HDR master & extended-range histogram activate.
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_profile"]))
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_hdr_enabled", "enabled": true]))
        runtime.setDevelopParam(name: "exposure", value: 1.4)
        runtime.setDevelopParam(name: "whites", value: 35)
        // Simulate an XDR display with 4x EDR headroom (2.0 stops) after mountViewport
        runtime.hostState.displayHdrCurrent = 4.0
        runtime.hostState.displayHdrPotential = 4.0
        let nextRev = (runtime.latestSnapshot?.develop.surfaceRevision ?? 0) + 1
        _ = waitForRender(runtime, minRev: nextRev, timeout: 5.0)
        // Wait for HDR histogram worker to deliver extended-range bins
        let hdrDeadline = Date(timeIntervalSinceNow: 5.0)
        while Date() < hdrDeadline {
            runtime.hostState.displayHdrCurrent = 4.0
            runtime.hostState.displayHdrPotential = 4.0
            runtime.tickNow()
            if runtime.fetchHistogram().hdrActive {
                controller.developController.inspectorModel.histogram = runtime.fetchHistogram()
                break
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.04))
        }
        XCTAssertTrue(runtime.fetchHistogram().hdrActive, "HDR mode should populate extended-range HDR histogram")
        layoutWindow(window)

        let shot = try captureComposite(
            window: window,
            runtime: runtime,
            viewportView: controller.sharedViewportView,
            overlayView: controller.developController.overlayView
        )
        try writePNG(shot, named: "develop_hdr_mode.png")
    }
}
