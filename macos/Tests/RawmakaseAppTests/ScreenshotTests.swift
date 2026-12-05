import AppKit
import CRAWmakaseFFI
import CoreGraphics
import ImageIO
import RawmakaseCore
import RawmakaseUI
import RawmakaseViewport
import UniformTypeIdentifiers
import XCTest

/// Deterministic visual & layout verification tests for Milestone 1 (`AGENTS.md`
/// "Interface changes"). Runs programmatic layout/alignment assertions in every
/// `swift test` run, and writes all 4 composited PNGs when `RAWMAKASE_MACOS_SHOTS`
/// is set to an output directory.
@MainActor
final class ScreenshotTests: XCTestCase {
    private let windowSize = NSSize(width: 1280, height: 820)

    private func ensureAppInitialized() {
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        app.appearance = DesignTokens.darkAppearance()
    }

    private func shotsDir() -> URL? {
        guard let raw = ProcessInfo.processInfo.environment["RAWMAKASE_MACOS_SHOTS"],
              !raw.isEmpty
        else {
            return nil
        }
        let url = URL(fileURLWithPath: raw, isDirectory: true)
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func layoutWindow(_ window: NSWindow) {
        window.setContentSize(windowSize)
        window.contentView?.frame = NSRect(origin: .zero, size: windowSize)
        window.contentView?.needsLayout = true
        window.contentView?.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.04))
        window.contentView?.layoutSubtreeIfNeeded()
    }

    /// 3-layer compositing capture:
    /// 1. AppKit content view rendered into an RGBA8 sRGB bitmap at 2x scale.
    /// 2. If `viewportView` is visible, composites `rm_viewport_snapshot_rgba8`
    ///    pixels into `viewportView`'s exact frame in the window.
    /// 3. If `sheetWindow` is provided, dims the background with a subtle modal
    ///    scrim and composites the rendered sheet window with drop shadow at the
    ///    top-center sheet drop position.
    private func captureComposite(
        window: NSWindow,
        runtime: AppRuntime,
        viewportView: DevelopViewportNSView? = nil,
        overlayView: DevelopOverlayView? = nil,
        sheetWindow: NSWindow? = nil
    ) throws -> CGImage {
        let contentView = try XCTUnwrap(window.contentView)
        contentView.layoutSubtreeIfNeeded()
        let scale: CGFloat = 2.0
        let widthPx = Int((contentView.bounds.width * scale).rounded())
        let heightPx = Int((contentView.bounds.height * scale).rounded())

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

        // Layer 1: AppKit view hierarchy
        if let baseImage = renderViewToCGImage(contentView, scale: scale) {
            ctx.draw(baseImage, in: CGRect(x: 0, y: 0, width: widthPx, height: heightPx))
        }

        // Layer 2: Develop Metal viewport offscreen snapshot composited into exact viewport frame
        if let vp = viewportView, !vp.isHidden, vp.window != nil {
            let rectInWindow = vp.convert(vp.bounds, to: contentView)
            let vpPxRect = CGRect(
                x: (rectInWindow.origin.x * scale).rounded(),
                y: (rectInWindow.origin.y * scale).rounded(),
                width: max(1, (rectInWindow.width * scale).rounded()),
                height: max(1, (rectInWindow.height * scale).rounded())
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

        // Layer 3: Modal sheet composited over subtle scrim at macOS top-center drop anchor
        if let sheet = sheetWindow, let sheetContent = sheet.contentView {
            sheetContent.layoutSubtreeIfNeeded()
            ctx.setFillColor(CGColor(red: 0, green: 0, blue: 0, alpha: 0.42))
            ctx.fill(CGRect(x: 0, y: 0, width: widthPx, height: heightPx))

            if let sheetImg = renderViewToCGImage(sheetContent, scale: scale) {
                let sw = sheetContent.bounds.width * scale
                let sh = sheetContent.bounds.height * scale
                let topBarPx: CGFloat = 44.0 * scale
                let sheetRect = CGRect(
                    x: ((CGFloat(widthPx) - sw) / 2.0).rounded(),
                    y: (CGFloat(heightPx) - topBarPx - sh).rounded(),
                    width: sw,
                    height: sh
                )
                ctx.saveGState()
                ctx.setShadow(
                    offset: CGSize(width: 0, height: -10),
                    blur: 28,
                    color: CGColor(red: 0, green: 0, blue: 0, alpha: 0.65)
                )
                let path = CGPath(
                    roundedRect: sheetRect,
                    cornerWidth: 10 * scale,
                    cornerHeight: 10 * scale,
                    transform: nil
                )
                ctx.addPath(path)
                ctx.setFillColor(DesignTokens.Tone.panel.cgColor)
                ctx.fillPath()
                ctx.restoreGState()

                ctx.saveGState()
                ctx.addPath(path)
                ctx.clip()
                ctx.draw(sheetImg, in: sheetRect)
                ctx.restoreGState()

                ctx.addPath(path)
                ctx.setStrokeColor(DesignTokens.Tone.outlineStrong.cgColor)
                ctx.setLineWidth(scale)
                ctx.strokePath()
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
        ) else {
            return nil
        }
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

    func testWelcomeEmptyStateAndLayout() throws {
        ensureAppInitialized()
        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)
        layoutWindow(window)

        // Pin alignment invariants: Open Catalog & New Catalog share height & vertical center.
        let openFrame = controller.welcomeView.openCatalogButton.convert(
            controller.welcomeView.openCatalogButton.bounds,
            to: controller.welcomeView
        )
        let newFrame = controller.welcomeView.newCatalogButton.convert(
            controller.welcomeView.newCatalogButton.bounds,
            to: controller.welcomeView
        )
        XCTAssertEqual(openFrame.height, newFrame.height, accuracy: 0.5)
        XCTAssertEqual(openFrame.midY, newFrame.midY, accuracy: 0.5)
        XCTAssertGreaterThan(newFrame.minX, openFrame.maxX)

        // Top bar mode switcher buttons share exact height & vertical middle.
        let libBtn = controller.libraryModeButton.frame
        let devBtn = controller.developModeButton.frame
        XCTAssertEqual(libBtn.height, devBtn.height, accuracy: 0.5)
        XCTAssertEqual(libBtn.midY, devBtn.midY, accuracy: 0.5)

        let shot = try captureComposite(window: window, runtime: runtime)
        try writePNG(shot, named: "welcome_empty.png")
    }

    func testLibraryGridTypicalAndLayout() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-shot-lib-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)
        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 12))
        runtime.tickNow()
        layoutWindow(window)

        XCTAssertEqual(controller.libraryController.collectionView.numberOfItems(inSection: 0), 12)
        // Sidebar buttons align on left and right edges with equal height.
        let addF = controller.libraryController.addFolderButton.frame
        let openF = controller.libraryController.openCatalogButton.frame
        XCTAssertEqual(addF.minX, openF.minX, accuracy: 0.5)
        XCTAssertEqual(addF.width, openF.width, accuracy: 0.5)
        XCTAssertEqual(addF.height, openF.height, accuracy: 0.5)

        let shot = try captureComposite(window: window, runtime: runtime)
        try writePNG(shot, named: "library_grid_typical.png")
    }

    func testDevelopBasicAndLayout() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-shot-dev-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)
        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 4))
        runtime.tickNow()

        let firstId = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first?.id)
        runtime.openDevelopPhoto(firstId)

        // Wait up to 4 seconds for background decode & render to finish deterministically.
        let deadline = Date(timeIntervalSinceNow: 4.0)
        var rendered = false
        while Date() < deadline {
            runtime.tickNow()
            if let snap = runtime.latestSnapshot,
               snap.module == "develop",
               snap.develop.hasImage,
               !snap.develop.loading,
               snap.develop.surfaceRevision > 0
            {
                rendered = true
                break
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.03))
        }
        XCTAssertTrue(rendered, "Expected synthetic Develop photo to finish rendering")

        // Apply visible Basic adjustments so readouts and Undo button are active.
        runtime.setDevelopParam(RM_PARAM_EXPOSURE, value: 0.45)
        runtime.setDevelopParam(RM_PARAM_CONTRAST, value: 18.0)
        let adjustDeadline = Date(timeIntervalSinceNow: 2.0)
        let prevRev = runtime.latestSnapshot?.develop.surfaceRevision ?? 0
        while Date() < adjustDeadline {
            runtime.tickNow()
            if (runtime.latestSnapshot?.develop.surfaceRevision ?? 0) > prevRev {
                break
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        layoutWindow(window)

        // Pin alignment invariants: slider label & readout share vertical middle;
        // Undo & Redo buttons share exact width, height, and vertical center.
        let dev = controller.developController
        for row in [dev.temperatureRow, dev.tintRow, dev.exposureRow, dev.contrastRow] {
            XCTAssertEqual(row.titleLabel.frame.midY, row.valueLabel.frame.midY, accuracy: 1.0)
        }
        XCTAssertEqual(dev.undoButton.frame.height, dev.redoButton.frame.height, accuracy: 0.5)
        XCTAssertEqual(dev.undoButton.frame.width, dev.redoButton.frame.width, accuracy: 1.0)
        XCTAssertEqual(dev.undoButton.frame.midY, dev.redoButton.frame.midY, accuracy: 0.5)
        XCTAssertTrue(dev.undoButton.isEnabled)

        let shot = try captureComposite(
            window: window,
            runtime: runtime,
            viewportView: dev.viewportView,
            overlayView: dev.overlayView
        )
        try writePNG(shot, named: "develop_basic.png")
    }

    func testSheetCloseGuardPendingAndLayout() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-shot-close-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        let controller = MainWindowController(runtime: runtime, frame: NSRect(origin: .zero, size: windowSize))
        let window = try XCTUnwrap(controller.window)
        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 8))
        runtime.tickNow()

        // Trigger pending blocking work and close-guard sheet.
        XCTAssertTrue(runtime.testBeginBlockingFolderChange())
        XCTAssertFalse(controller.attemptClose(fromTerminate: false))
        layoutWindow(window)

        let sheetController = try XCTUnwrap(controller.activeCloseGuardSheet)
        let sheetWindow = try XCTUnwrap(sheetController.window)
        sheetWindow.contentView?.layoutSubtreeIfNeeded()

        // Pin sheet button alignment: both action buttons share exact height & vertical center.
        let destFrame = sheetController.destructiveButton.frame
        let primFrame = sheetController.primaryButton.frame
        XCTAssertEqual(destFrame.height, primFrame.height, accuracy: 0.5)
        XCTAssertEqual(destFrame.midY, primFrame.midY, accuracy: 0.5)
        XCTAssertGreaterThan(primFrame.minX, destFrame.maxX)

        let shot = try captureComposite(
            window: window,
            runtime: runtime,
            sheetWindow: sheetWindow
        )
        try writePNG(shot, named: "sheet_close_guard_pending.png")

        runtime.keepEditing()
        controller.dismissCloseGuardSheet()
        runtime.testFinishBlockingWork()
    }
}
