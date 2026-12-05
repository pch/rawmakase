import AppKit
import CRAWmakaseFFI
import RawmakaseCore
import RawmakaseUI
import XCTest

@MainActor
final class RuntimeLifecycleTests: XCTestCase {
    private func ensureAppInitialized() {
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        app.appearance = DesignTokens.darkAppearance()
    }

    private func waitForDevelopReady(_ runtime: AppRuntime, timeout: TimeInterval = 6.0) -> Bool {
        let deadline = Date(timeIntervalSinceNow: timeout)
        while Date() < deadline {
            runtime.tickNow()
            if let snap = runtime.latestSnapshot,
               snap.module == "develop",
               snap.develop.hasImage,
               !snap.develop.loading,
               snap.develop.surfaceRevision > 0,
               snap.develop.status.contains("full quality")
            {
                return true
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        return false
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

    func testLifecycleTickAndCleanShutdownRemovesSessionLock() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-lifecycle-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let sessionFile = tempDir.appendingPathComponent("session.json")
        let lockFile = tempDir.appendingPathComponent("session.lock")

        let runtime = try AppRuntime(sessionFile: sessionFile.path, isolatedTest: true)
        XCTAssertEqual(runtime.lifecycle, .running)
        let activeLock = try String(contentsOf: lockFile, encoding: .utf8)
        XCTAssertEqual(activeLock, "running\n", "LaunchGuard must write active marker on launch")

        let outcome = runtime.tickNow(nowNs: 1_000_000_000)
        XCTAssertNotNil(outcome)
        XCTAssertFalse(outcome?.schedule_immediate ?? true)

        runtime.terminateCleanly(deadlineMs: 2000)
        XCTAssertEqual(runtime.lifecycle, .exited)
        let cleanLock = try String(contentsOf: lockFile, encoding: .utf8)
        XCTAssertEqual(cleanLock, "", "Clean shutdown must truncate session.lock to empty")
    }

    func testPanicPoisonsHandleWithoutMarkingCleanExitOrFlushingDirtyEdit() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-panic-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let sessionFile = tempDir.appendingPathComponent("session.json")
        let lockFile = tempDir.appendingPathComponent("session.lock")

        let runtime = try AppRuntime(sessionFile: sessionFile.path, isolatedTest: true)
        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 2))
        XCTAssertTrue(runtime.testMarkDirtyEdit(exposure: 1.5))
        XCTAssertTrue(runtime.hasPendingQuitWork())

        let status = runtime.testTriggerPanic()
        XCTAssertEqual(status, RM_STATUS_PANIC)
        XCTAssertEqual(runtime.lifecycle, .poisoned)

        let followUp = runtime.withLiveHandle { _ in RM_STATUS_OK }
        XCTAssertEqual(followUp, RM_STATUS_POISONED)

        XCTAssertEqual(try String(contentsOf: lockFile, encoding: .utf8), "running\n")
        runtime.emergencyCleanupAndDestroy()
        XCTAssertEqual(runtime.lifecycle, .exited)
        XCTAssertEqual(try String(contentsOf: lockFile, encoding: .utf8), "running\n")
    }

    func testReentrancyReturnsStatusReentrantAndReenqueuesSafely() throws {
        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        XCTAssertEqual(runtime.reentrantRescheduleCount, 0)
        let status = runtime.testTriggerReentrancyProbe()
        XCTAssertEqual(status, RM_STATUS_OK)
        XCTAssertEqual(runtime.reentrantRescheduleCount, 1)
    }

    func testTopmostSheetWalksAttachedSheetChainAndCloseGuardDefersWhileBusy() throws {
        ensureAppInitialized()
        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        let controller = MainWindowController(runtime: runtime)
        let window = try XCTUnwrap(controller.window)

        XCTAssertTrue(topmostSheet(of: window) === window)
        XCTAssertTrue(runtime.testBeginBlockingFolderChange())
        XCTAssertTrue(runtime.hasPendingQuitWork())
        XCTAssertFalse(controller.attemptClose(fromTerminate: false))

        let firstSheet = try XCTUnwrap(controller.activeCloseGuardSheet?.window)
        if window.attachedSheet != nil {
            XCTAssertTrue(topmostSheet(of: window) === firstSheet)
        }

        runtime.keepEditing()
        controller.dismissCloseGuardSheet()
        runtime.testFinishBlockingWork()
        XCTAssertEqual(runtime.lifecycle, .running)
        runtime.terminateCleanly(deadlineMs: 1000)
    }

    func testConfirmQuitUnderTerminateLaterSendsTerminateReplyAndCleansUp() throws {
        ensureAppInitialized()
        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        let controller = MainWindowController(runtime: runtime)
        XCTAssertTrue(runtime.testSetConfirmQuit(true))

        var terminateReplies: [Bool] = []
        controller.onTerminateReply = { reply in terminateReplies.append(reply) }

        XCTAssertFalse(controller.attemptClose(fromTerminate: true))
        XCTAssertNotNil(controller.activeCloseGuardSheet)
        XCTAssertEqual(terminateReplies, [])

        controller.handleCloseGuardAction(.keepEditing)
        XCTAssertEqual(terminateReplies, [false])
        XCTAssertEqual(runtime.lifecycle, .running)

        XCTAssertFalse(controller.attemptClose(fromTerminate: true))
        controller.handleCloseGuardAction(.confirmQuit)
        XCTAssertEqual(terminateReplies, [false, true])
        XCTAssertEqual(runtime.lifecycle, .exited)
        XCTAssertEqual(runtime.requestClose(), .none)
    }

    func testIdleRuntimeHasZeroActiveTimersInWelcomeAndSdrDevelop() throws {
        ensureAppInitialized()
        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        let controller = MainWindowController(runtime: runtime)
        runtime.tickNow()

        XCTAssertFalse(runtime.hasActiveDeadlineTimer)
        XCTAssertFalse(controller.developController.viewportView.hasActiveEdrTimer)
    }

    func testTextFocusGuardBlocksSingleKeyShortcutsAndAllowsWhenUnfocused() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-keys-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        _ = MainWindowController(runtime: runtime)
        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 3))
        runtime.tickNow()

        // While a text field has focus, plain rating/flag/module keys MUST NOT fire.
        runtime.hostState.textFocused = true
        XCTAssertFalse(runtime.dispatchKey(name: "5"))
        XCTAssertFalse(runtime.dispatchKey(name: "p"))
        XCTAssertFalse(runtime.dispatchKey(name: "d"))
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.module, "library")

        // When text focus clears, plain keys route through AppCore::keymap cleanly.
        runtime.hostState.textFocused = false
        XCTAssertTrue(runtime.dispatchKey(name: "4"))
        runtime.tickNow()
        let info = try XCTUnwrap(runtime.fetchLibrarySidebar()?.activeInfo)
        XCTAssertEqual(info.rating, 4)

        // Panel collapse shortcut F7 toggles left panel visibility.
        let beforeLeft = runtime.latestSnapshot?.panelsLeft ?? true
        XCTAssertTrue(runtime.dispatchKey(name: "f7"))
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.panelsLeft, !beforeLeft)
    }

    func testLibraryFoldersCollectionsFilteringMultiSelectionAndMutations() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-rich-lib-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        _ = MainWindowController(runtime: runtime)

        XCTAssertTrue(runtime.testSeedRichCatalog(directory: tempDir.path, dngSource: nil))
        runtime.tickNow()

        let sidebar = try XCTUnwrap(runtime.fetchLibrarySidebar())
        XCTAssertEqual(sidebar.allCount, 12)
        XCTAssertGreaterThanOrEqual(sidebar.folders.count, 4, "Root + 3 subfolders must appear")
        XCTAssertGreaterThanOrEqual(sidebar.collections.count, 2, "Seeded collections must appear")

        // Filter by folder
        let alpine = try XCTUnwrap(sidebar.folders.first(where: { $0.name.contains("Alpine") }))
        XCTAssertTrue(runtime.dispatchCommand([
            "type": "select_folder",
            "key": alpine.key,
            "toggle": false,
            "range": false,
            "rows": sidebar.folders.map(\.key),
        ]))
        runtime.tickNow()
        XCTAssertEqual(runtime.libraryVisibleCount(), 4)

        // Back to All Photographs
        XCTAssertTrue(runtime.dispatchCommand(["type": "select_all_photographs"]))
        runtime.tickNow()
        XCTAssertEqual(runtime.libraryVisibleCount(), 12)

        // Filter by min rating >= 5
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_filter_min_rating", "rating": 5]))
        runtime.tickNow()
        let fiveStarCount = runtime.libraryVisibleCount()
        XCTAssertGreaterThan(fiveStarCount, 0)
        XCTAssertLessThan(fiveStarCount, 12)

        // Clear filters
        XCTAssertTrue(runtime.dispatchCommand(["type": "clear_filters"]))
        runtime.tickNow()
        XCTAssertEqual(runtime.libraryVisibleCount(), 12)

        // Multi-selection + rating/flag/label mutation + title/caption edit
        let firstThree = runtime.fetchLibraryRange(offset: 0, limit: 3).items
        XCTAssertEqual(firstThree.count, 3)
        XCTAssertTrue(runtime.dispatchCommand([
            "type": "click_photo",
            "photo_id": firstThree[0].id,
            "shift": false,
            "command": false,
        ]))
        XCTAssertTrue(runtime.dispatchCommand([
            "type": "click_photo",
            "photo_id": firstThree[2].id,
            "shift": true,
            "command": false,
        ]))
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.selectedCount, 3)

        // Create a new collection & select it
        XCTAssertTrue(runtime.dispatchCommand([
            "type": "create_collection",
            "name": "M2A Test Picks",
            "is_set": false,
        ]))
        runtime.tickNow()
        let updatedSidebar = try XCTUnwrap(runtime.fetchLibrarySidebar())
        XCTAssertTrue(updatedSidebar.collections.contains(where: { $0.name == "M2A Test Picks" }))

        // Edit Title & Caption on active photo (firstThree[2] after Shift-clicking 0..2)
        let activeId = try XCTUnwrap(runtime.latestSnapshot?.selectedPhotoId)
        XCTAssertTrue(runtime.dispatchCommand([
            "type": "edit_photo_metadata",
            "photo_id": activeId,
            "title": "Alpine Dawn",
            "caption": "Shot on synthetic sensor",
        ]))
        runtime.tickNow()
        let metaSidebar = try XCTUnwrap(runtime.fetchLibrarySidebar())
        XCTAssertEqual(metaSidebar.activeInfo?.title, "Alpine Dawn")
        XCTAssertEqual(metaSidebar.activeInfo?.caption, "Shot on synthetic sensor")

        // Switch to Compare & Survey views
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_library_view", "view": "compare"]))
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.libraryView, "compare")

        XCTAssertTrue(runtime.dispatchCommand(["type": "set_library_view", "view": "survey"]))
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.libraryView, "survey")
    }

    func testDevelopToneCurveColorGradingHslAndHistorySnapshotRoundTrip() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-dev-full-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        _ = MainWindowController(runtime: runtime)

        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 2))
        runtime.tickNow()
        let firstId = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first?.id)
        runtime.openDevelopPhoto(firstId)
        XCTAssertTrue(waitForDevelopReady(runtime))

        // Verify full Develop inspector payload and rendered WB relative range
        let insp0 = try XCTUnwrap(runtime.fetchDevelopInspector())
        XCTAssertTrue(insp0.isRendered)
        XCTAssertGreaterThanOrEqual(insp0.basic.count, 10)
        XCTAssertEqual(insp0.hslBands.count, 8)
        let tempSlider = try XCTUnwrap(insp0.basic.first(where: { $0.id == "temperature" }))
        XCTAssertEqual(tempSlider.min, -100, accuracy: 0.01)
        XCTAssertEqual(tempSlider.max, 100, accuracy: 0.01)

        // Tone Curve point add + Undo round-trip
        let sCurve: [[Float]] = [[0.0, 0.0], [0.25, 0.20], [0.75, 0.82], [1.0, 1.0]]
        XCTAssertTrue(runtime.dispatchCommand([
            "type": "set_tone_curve_points",
            "channel": "rgb",
            "points": sCurve,
        ]))
        runtime.tickNow()
        let inspCurve = try XCTUnwrap(runtime.fetchDevelopInspector())
        let rgbPts = try XCTUnwrap(inspCurve.toneCurve.channels.first(where: { $0.channel == "rgb" })?.points)
        XCTAssertEqual(rgbPts.count, 4)

        runtime.undo()
        runtime.tickNow()
        let inspUndone = try XCTUnwrap(runtime.fetchDevelopInspector())
        let rgbAfterUndo = try XCTUnwrap(inspUndone.toneCurve.channels.first(where: { $0.channel == "rgb" })?.points)
        XCTAssertEqual(rgbAfterUndo.count, 2, "Undo must revert Tone Curve edit back to identity")

        // Color Grading wheel edit
        XCTAssertTrue(runtime.dispatchCommand([
            "type": "set_color_grading",
            "region": "shadows",
            "hue_deg": Float(215.0),
            "sat_pct": Float(32.0),
            "lum_pct": Float(-12.0),
        ]))
        runtime.tickNow()
        let inspGrade = try XCTUnwrap(runtime.fetchDevelopInspector())
        XCTAssertEqual(inspGrade.colorGrading.shadows.hueDegrees, 215.0, accuracy: 2.0)
        XCTAssertEqual(inspGrade.colorGrading.shadows.saturation, 32.0, accuracy: 2.0)
        XCTAssertEqual(inspGrade.colorGrading.shadows.luminance, -12.0, accuracy: 2.0)

        // HSL band edit via generic parameter name
        runtime.setDevelopParam(name: "band1.sat", value: 28.0)
        runtime.tickNow()
        let inspHsl = try XCTUnwrap(runtime.fetchDevelopInspector())
        XCTAssertEqual(inspHsl.hslBands[0].saturation, 28.0, accuracy: 0.5)

        // Snapshot create -> reset -> apply -> rename -> delete round-trip
        XCTAssertTrue(runtime.dispatchCommand(["type": "create_snapshot", "name": "Warm Grade"]))
        runtime.tickNow()
        let side1 = try XCTUnwrap(runtime.fetchDevelopSidebar())
        let createdSnap = try XCTUnwrap(side1.snapshots.first(where: { $0.name == "Warm Grade" }))

        XCTAssertTrue(runtime.dispatchCommand(["type": "reset_all"]))
        runtime.tickNow()
        XCTAssertEqual(runtime.fetchDevelopInspector()?.hslBands[0].saturation ?? 99, 0.0, accuracy: 0.5)

        XCTAssertTrue(runtime.dispatchCommand(["type": "apply_snapshot", "id": createdSnap.id]))
        runtime.tickNow()
        XCTAssertEqual(runtime.fetchDevelopInspector()?.hslBands[0].saturation ?? 0, 28.0, accuracy: 0.5)

        XCTAssertTrue(runtime.dispatchCommand(["type": "rename_snapshot", "id": createdSnap.id, "name": "Final Grade"]))
        runtime.tickNow()
        XCTAssertTrue(runtime.fetchDevelopSidebar()?.snapshots.contains(where: { $0.name == "Final Grade" }) ?? false)

        // Jump History back to Original (index 0)
        XCTAssertTrue(runtime.dispatchCommand(["type": "jump_history", "index": 0]))
        runtime.tickNow()
        XCTAssertEqual(runtime.fetchDevelopInspector()?.hslBands[0].saturation ?? 99, 0.0, accuracy: 0.5)

        XCTAssertTrue(runtime.dispatchCommand(["type": "delete_snapshot", "id": createdSnap.id]))
        runtime.tickNow()
        XCTAssertTrue(runtime.fetchDevelopSidebar()?.snapshots.isEmpty ?? false)

        // Histogram has real non-zero bins
        let hist = runtime.fetchHistogram()
        XCTAssertGreaterThan(hist.luma.reduce(0, +), 0, "Develop histogram must contain non-zero pixel bins")
    }

    func testSliderGestureCoalescesIntoSingleUndoStep() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-gesture-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        _ = MainWindowController(runtime: runtime)
        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 1))
        runtime.tickNow()

        let firstId = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first?.id)
        runtime.openDevelopPhoto(firstId)
        XCTAssertTrue(waitForDevelopReady(runtime))

        runtime.hostState.focused = true
        runtime.hostState.pointerDown = true
        runtime.updateDevelopGesture(id: 99, name: "exposure", value: 0.25)
        runtime.tickNow()
        runtime.updateDevelopGesture(id: 99, name: "exposure", value: 0.65)
        runtime.tickNow()
        runtime.updateDevelopGesture(id: 99, name: "exposure", value: 1.10)
        runtime.hostState.pointerDown = false
        runtime.endDevelopGesture(id: 99)
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.develop.exposure ?? 0, 1.10, accuracy: 0.01)

        runtime.undo()
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.develop.exposure ?? 99, 0.0, accuracy: 0.01)
    }

    func testTenThousandPhotoCatalogGridScrollsWithBoundedWindowedDemand() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-grid-10k-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 2000) }
        let controller = MainWindowController(runtime: runtime)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1280, height: 780))

        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 10_000))
        runtime.tickNow()
        XCTAssertEqual(runtime.libraryVisibleCount(), 10_000)

        let gridVC = controller.libraryController
        gridVC.view.layoutSubtreeIfNeeded()
        gridVC.collectionView.layoutSubtreeIfNeeded()

        let firstRow = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first)
        let deepRow = try XCTUnwrap(runtime.fetchLibraryRange(offset: 7500, limit: 1).items.first)

        gridVC.collectionView.scrollToItems(
            at: [IndexPath(item: 7500, section: 0)],
            scrollPosition: .centeredVertically
        )
        gridVC.view.layoutSubtreeIfNeeded()
        gridVC.collectionView.layoutSubtreeIfNeeded()

        runtime.selectLibraryPhoto(deepRow.id)
        runtime.tickNow()

        XCTAssertTrue(gridVC.demandedPhotoIds.contains(deepRow.id))
        XCTAssertFalse(gridVC.demandedPhotoIds.contains(firstRow.id))
        XCTAssertLessThan(
            gridVC.demandedPhotoIds.count,
            200,
            "10,000-photo grid must keep preview demand strictly bounded to the visible window + overscan"
        )
    }

    func testDevelopViewportIsTrueLayerHostingMetalLayer() throws {
        ensureAppInitialized()
        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime)
        let viewport = controller.sharedViewportView

        XCTAssertTrue(viewport.wantsLayer)
        XCTAssertEqual(viewport.layerContentsRedrawPolicy, .duringViewResize)
        XCTAssertTrue(viewport.layer === viewport.metalLayer)
    }

    func testRealOnscreenWindowPresentsSyntheticDngWith100PercentZoomWithoutErrors() throws {
        ensureAppInitialized()
        let dngSrc = URL(fileURLWithPath: syntheticDngPath())
        XCTAssertTrue(FileManager.default.fileExists(atPath: dngSrc.path))

        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-live-dng-\(UUID().uuidString)", isDirectory: true)
        let photosDir = tempDir.appendingPathComponent("photos", isDirectory: true)
        try FileManager.default.createDirectory(at: photosDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        try FileManager.default.copyItem(at: dngSrc, to: photosDir.appendingPathComponent("synthetic-d65.dng"))
        let catalogPath = tempDir.appendingPathComponent("LiveDng.rawmakase").path

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 2000) }
        let controller = MainWindowController(runtime: runtime)
        let window = try XCTUnwrap(controller.window)
        defer { window.orderOut(nil) }

        runtime.openCatalog(path: catalogPath, create: true)
        let catDeadline = Date(timeIntervalSinceNow: 5.0)
        while Date() < catDeadline {
            runtime.tickNow()
            if runtime.latestSnapshot?.hasCatalog == true { break }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        XCTAssertEqual(runtime.latestSnapshot?.hasCatalog, true)

        runtime.addFolder(path: photosDir.path)
        let addDeadline = Date(timeIntervalSinceNow: 5.0)
        while Date() < addDeadline {
            runtime.tickNow()
            if (runtime.latestSnapshot?.visibleCount ?? 0) >= 1 { break }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        let dngRow = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first)

        runtime.openDevelopPhoto(dngRow.id)
        runtime.tickNow()
        let viewport = controller.sharedViewportView
        XCTAssertFalse(viewport.isAttached)

        controller.showWindow(nil)
        window.orderFrontRegardless()
        window.displayIfNeeded()

        XCTAssertTrue(waitForDevelopReady(runtime, timeout: 10.0))
        XCTAssertTrue(viewport.isAttached)
        XCTAssertTrue(viewport.lastPresentSucceeded)
        XCTAssertNil(runtime.lastError())

        // Zoom to 100% and pan, ensuring Metal present succeeds cleanly.
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_zoom", "level": Float(1.0)]))
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.develop.zoomOn, true)
        XCTAssertEqual(runtime.latestSnapshot?.develop.zoomLabel, "100%")
        XCTAssertTrue(runtime.dispatchCommand(["type": "pan_zoom", "dx_px": Float(24), "dy_px": Float(-16)]))
        runtime.tickNow()
        viewport.presentNow()
        XCTAssertTrue(viewport.lastPresentSucceeded)
        XCTAssertNil(runtime.lastError())

        let snapCG = try XCTUnwrap(runtime.snapshotViewportCGImage(widthPx: 320, heightPx: 200))
        let dataProvider = try XCTUnwrap(snapCG.dataProvider)
        let cfData = try XCTUnwrap(dataProvider.data)
        let ptr = CFDataGetBytePtr(cfData)!
        let count = CFDataGetLength(cfData)
        var nonMattePixels = 0
        for i in stride(from: 0, to: count - 3, by: 4) {
            if abs(Int(ptr[i]) - 15) > 10 || abs(Int(ptr[i + 1]) - 15) > 10 || abs(Int(ptr[i + 2]) - 15) > 10 {
                nonMattePixels += 1
            }
        }
        XCTAssertGreaterThan(nonMattePixels, 5000)
    }

    func testMissingCatalogPhotoRefusesDevelopAndStaysInLibrary() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-missing-photo-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        _ = MainWindowController(runtime: runtime)

        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 1))
        runtime.tickNow()
        let row = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first)

        let photoFile = tempDir.appendingPathComponent("photos/\(row.fileName)")
        try FileManager.default.removeItem(at: photoFile)

        runtime.openDevelopPhoto(row.id)
        runtime.tickNow()
        let snap = try XCTUnwrap(runtime.latestSnapshot)
        XCTAssertEqual(snap.module, "library")
        XCTAssertTrue(snap.statusLine.contains("can't be opened"))
    }

    func testNativeWindowChromeUsesUnifiedToolbarAndSharedSplitSidebar() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-native-chrome-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime)
        let window = try XCTUnwrap(controller.window)

        XCTAssertNotNil(window.toolbar, "Main window must use a real NSToolbar")
        XCTAssertEqual(window.toolbarStyle, .unified)
        XCTAssertEqual(window.titleVisibility, .hidden)
        XCTAssertTrue(window.contentViewController is NSSplitViewController)

        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 3))
        runtime.tickNow()
        let firstId = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first?.id)
        let splitVC = try XCTUnwrap(window.contentViewController as? NSSplitViewController)
        XCTAssertFalse(splitVC.splitViewItems[0].isCollapsed, "Shared left sidebar visible in Library")

        runtime.openDevelopPhoto(firstId)
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.module, "develop")
        XCTAssertFalse(splitVC.splitViewItems[0].isCollapsed, "Shared left sidebar stays visible in Develop")

        // F7 toggles shared left sidebar; F8 toggles right panels; Edit rail toggles adjustments.
        XCTAssertTrue(runtime.dispatchKey(name: "f7", physical: "f7"))
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.panelsLeft, false)
        XCTAssertTrue(splitVC.splitViewItems[0].isCollapsed)

        XCTAssertTrue(runtime.dispatchCommand(["type": "change_panels", "change": "adjustments"]))
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.panelsAdjustments, false)
    }

    func testCompareScreenCacheStaysBoundedAcrossTwentySteps() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-screen-bound-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 24))
        runtime.tickNow()
        let rows = runtime.fetchLibraryRange(offset: 0, limit: 24).items
        XCTAssertEqual(rows.count, 24)
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_library_view", "view": "compare"]))
        runtime.tickNow()

        let selectId = rows[0].id
        for i in 1..<21 {
            runtime.setScreenDemand(slot: RM_SCREEN_SLOT_COMPARE, photoIds: [selectId, rows[i].id], edgePx: 640)
            runtime.tickNow()
        }
        let cached = runtime.testScreenCacheCount()
        XCTAssertGreaterThanOrEqual(cached, 0)
        XCTAssertLessThanOrEqual(cached, 6, "Compare screen cache must stay bounded (shown + KEPT=4), got \(cached)")

        runtime.setScreenDemand(slot: RM_SCREEN_SLOT_COMPARE, photoIds: [], edgePx: 640)
        runtime.tickNow()
        XCTAssertLessThanOrEqual(runtime.testScreenCacheCount(), 4)
    }

    func testKeymapGuardsRepeatAndPhysicalShiftedNumberKeys() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-keymap-guards-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 3))
        runtime.tickNow()
        let rows = runtime.fetchLibraryRange(offset: 0, limit: 3).items
        let firstId = rows[0].id

        // Shift+1 produces "!" on US layouts; physical key "1" must still rate 1 star.
        XCTAssertTrue(runtime.dispatchKey(name: "!", physical: "1", shift: true))
        runtime.tickNow()
        let afterRate = runtime.fetchLibraryRange(offset: 0, limit: 3).items
        XCTAssertEqual(afterRate.first(where: { $0.id == firstId })?.rating, 1)

        // Repeated press of a `once_per_press` rating key must be ignored.
        XCTAssertFalse(runtime.dispatchKey(name: "5", physical: "5", isRepeat: true))

        // Open Develop, edit exposure, and verify Cmd+Shift+R is blocked while textFocused == true.
        runtime.openDevelopPhoto(firstId)
        let deadline = Date(timeIntervalSinceNow: 4.0)
        while Date() < deadline {
            runtime.tickNow()
            if runtime.latestSnapshot?.develop.hasImage == true && runtime.latestSnapshot?.develop.loading == false {
                break
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        runtime.setDevelopParam(name: "exposure", value: 1.25)
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.develop.exposure ?? 0, 1.25, accuracy: 0.01)

        runtime.hostState.textFocused = true
        XCTAssertFalse(runtime.dispatchKey(name: "r", physical: "r", cmd: true, shift: true))
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.develop.exposure ?? 0, 1.25, accuracy: 0.01)

        runtime.hostState.textFocused = false
        XCTAssertTrue(runtime.dispatchKey(name: "r", physical: "r", cmd: true, shift: true))
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.develop.exposure ?? 99, 0.0, accuracy: 0.01)
    }

    func testPerPanelResetPreservesOtherDisabledPanelsAndVisualizeLeavesEditClean() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-panel-reset-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 1))
        runtime.tickNow()
        let firstId = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first?.id)
        runtime.openDevelopPhoto(firstId)
        let deadline = Date(timeIntervalSinceNow: 4.0)
        while Date() < deadline {
            runtime.tickNow()
            if runtime.latestSnapshot?.develop.hasImage == true && runtime.latestSnapshot?.develop.loading == false {
                break
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }

        // Disable Detail panel and raise sharpening, then edit Basic and reset ONLY Basic.
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_panel_enabled", "panel": "detail", "enabled": false]))
        runtime.setDevelopParam(name: "exposure", value: 0.8)
        XCTAssertTrue(runtime.dispatchCommand(["type": "reset_panel", "panel": "basic"]))
        runtime.tickNow()

        let insp = try XCTUnwrap(runtime.fetchDevelopInspector())
        XCTAssertEqual(runtime.latestSnapshot?.develop.exposure ?? 99, 0.0, accuracy: 0.01)
        XCTAssertEqual(insp.panelSwitches["detail"], false, "Resetting Basic must not wipe or re-enable Detail")

        // Point Color Visualize Range must be transient (never records a History step).
        XCTAssertTrue(runtime.dispatchCommand(["type": "add_point_color_swatch"]))
        runtime.tickNow()
        let historyBefore = runtime.fetchDevelopSidebar()?.history.count ?? 0
        XCTAssertTrue(runtime.dispatchCommand(["type": "set_point_color_visualize", "index": 0]))
        runtime.tickNow()
        let historyAfter = runtime.fetchDevelopSidebar()?.history.count ?? 0
        XCTAssertEqual(historyBefore, historyAfter, "Visualize Range must not mutate Document::edit or History")
    }

    func testRemoveFromCatalogRemovesRowsWithoutDeletingDiskFiles() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-remove-cat-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 3))
        runtime.tickNow()
        let rows = runtime.fetchLibraryRange(offset: 0, limit: 3).items
        XCTAssertEqual(rows.count, 3)

        let target = rows[0]
        let diskFile = tempDir.appendingPathComponent("photos/\(target.fileName)")
        XCTAssertTrue(FileManager.default.fileExists(atPath: diskFile.path))

        XCTAssertTrue(runtime.dispatchCommand(["type": "remove_from_catalog", "photo_ids": [target.id]]))
        runtime.tickNow()

        XCTAssertEqual(runtime.libraryVisibleCount(), 2)
        XCTAssertTrue(FileManager.default.fileExists(atPath: diskFile.path), "Remove from Catalog must never delete disk files")
    }

    func testSliderDragGestureRecordsFormattedHistoryStepDetail() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-drag-history-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 1))
        runtime.tickNow()
        let firstId = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first?.id)
        runtime.openDevelopPhoto(firstId)
        let deadline = Date(timeIntervalSinceNow: 4.0)
        while Date() < deadline {
            runtime.tickNow()
            if runtime.latestSnapshot?.develop.hasImage == true && runtime.latestSnapshot?.develop.loading == false {
                break
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }

        runtime.hostState.pointerDown = true
        runtime.updateDevelopGesture(id: 99, name: "exposure", value: 0.35)
        runtime.updateDevelopGesture(id: 99, name: "exposure", value: 0.75)
        runtime.hostState.pointerDown = false
        runtime.endDevelopGesture(id: 99)
        runtime.tickNow()

        let history = runtime.fetchDevelopSidebar()?.history ?? []
        let lastStep = try XCTUnwrap(history.last)
        XCTAssertEqual(lastStep.name, "Exposure")
        XCTAssertFalse(lastStep.value.isEmpty, "Dragged slider step must record formatted value (e.g. +0.75)")
    }
}
