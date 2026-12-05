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
        XCTAssertEqual(
            cleanLock,
            "",
            "Clean shutdown must truncate session.lock to empty"
        )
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

        // Subsequent calls fail cleanly with RM_STATUS_POISONED.
        let followUp = runtime.withLiveHandle { _ in RM_STATUS_OK }
        XCTAssertEqual(followUp, RM_STATUS_POISONED)

        // Emergency cleanup must NOT mark clean exit (active marker in session.lock must persist).
        XCTAssertEqual(try String(contentsOf: lockFile, encoding: .utf8), "running\n")
        runtime.emergencyCleanupAndDestroy()
        XCTAssertEqual(runtime.lifecycle, .exited)
        XCTAssertEqual(
            try String(contentsOf: lockFile, encoding: .utf8),
            "running\n",
            "Emergency cleanup after panic must preserve dirty session.lock for LaunchGuard crash recovery"
        )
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
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-sheet-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        let controller = MainWindowController(runtime: runtime)
        let window = try XCTUnwrap(controller.window)

        // Initially no sheet attached: topmostSheet(of:) returns the window itself.
        XCTAssertTrue(topmostSheet(of: window) === window)

        // Start blocking folder change and request close -> defers with PendingWork sheet.
        XCTAssertTrue(runtime.testBeginBlockingFolderChange())
        XCTAssertTrue(runtime.hasPendingQuitWork())
        let allowed = controller.attemptClose(fromTerminate: false)
        XCTAssertFalse(allowed, "Close must defer while folder change is running")

        let firstSheet = try XCTUnwrap(controller.activeCloseGuardSheet?.window)
        XCTAssertNotNil(firstSheet)

        // When attached to a window, topmostSheet walks to the leaf sheet.
        if window.attachedSheet != nil {
            XCTAssertTrue(topmostSheet(of: window) === firstSheet)
        }

        // Keep editing dismisses the sheet and leaves runtime running.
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
        controller.onTerminateReply = { reply in
            terminateReplies.append(reply)
        }

        // First attempt (simulating applicationShouldTerminate -> .terminateLater) defers with ConfirmQuit.
        XCTAssertFalse(controller.attemptClose(fromTerminate: true))
        XCTAssertNotNil(controller.activeCloseGuardSheet)
        XCTAssertEqual(terminateReplies, [])

        // Cancel ("Keep Editing") must send reply(false) and keep runtime alive.
        controller.handleCloseGuardAction(.keepEditing)
        XCTAssertEqual(terminateReplies, [false])
        XCTAssertEqual(runtime.lifecycle, .running)

        // Second attempt followed by Quit must cleanly terminate AND send reply(true).
        XCTAssertFalse(controller.attemptClose(fromTerminate: true))
        controller.handleCloseGuardAction(.confirmQuit)
        XCTAssertEqual(terminateReplies, [false, true])
        XCTAssertEqual(runtime.lifecycle, .exited)

        // Once exited, non-OK close-guard queries must never return .allow.
        XCTAssertEqual(runtime.requestClose(), .none)
        XCTAssertEqual(runtime.closeAnyway(), .none)
        XCTAssertEqual(runtime.closeWithoutSaving(), .none)
    }

    func testIdleRuntimeHasZeroActiveTimersInWelcomeAndSdrDevelop() throws {
        ensureAppInitialized()
        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }

        let controller = MainWindowController(runtime: runtime)
        runtime.tickNow()

        XCTAssertFalse(runtime.hasActiveDeadlineTimer, "Idle runtime must have no active deadline timer")
        XCTAssertFalse(
            controller.developController.viewportView.hasActiveEdrTimer,
            "Idle Welcome/Library must have no active 2 s EDR timer"
        )
    }

    func testSliderGestureCoalescesIntoSingleUndoStepAndRenderedTempUsesRelativeRange() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-gesture-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime)
        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 1))
        runtime.tickNow()

        let firstId = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first?.id)
        runtime.openDevelopPhoto(firstId)

        let deadline = Date(timeIntervalSinceNow: 4.0)
        while Date() < deadline {
            runtime.tickNow()
            if let snap = runtime.latestSnapshot, snap.develop.hasImage && !snap.develop.loading {
                break
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }

        // Rendered PNG must configure Temp slider to relative -100...100 (not 2000...15000 K).
        let snap = try XCTUnwrap(runtime.latestSnapshot)
        XCTAssertTrue(snap.develop.isRendered)
        XCTAssertEqual(controller.developController.temperatureRow.slider.minValue, -100, accuracy: 0.01)
        XCTAssertEqual(controller.developController.temperatureRow.slider.maxValue, 100, accuracy: 0.01)

        // Simulate continuous slider drag across ticks: must coalesce into ONE undo step.
        runtime.hostState.focused = true
        runtime.hostState.pointerDown = true
        runtime.updateDevelopGesture(id: 99, param: RM_PARAM_EXPOSURE, value: 0.25)
        runtime.tickNow()
        runtime.updateDevelopGesture(id: 99, param: RM_PARAM_EXPOSURE, value: 0.65)
        runtime.tickNow()
        runtime.updateDevelopGesture(id: 99, param: RM_PARAM_EXPOSURE, value: 1.10)
        runtime.hostState.pointerDown = false
        runtime.endDevelopGesture(id: 99)
        runtime.tickNow()
        XCTAssertEqual(runtime.latestSnapshot?.develop.exposure ?? 0, 1.10, accuracy: 0.01)

        runtime.undo()
        runtime.tickNow()
        XCTAssertEqual(
            runtime.latestSnapshot?.develop.exposure ?? 99,
            0.0,
            accuracy: 0.01,
            "Single Undo must revert the entire slider drag back to 0.0"
        )
    }

    func testScrolledLibraryGridReloadPreservesVisibleDemand() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-grid-demand-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1200, height: 760))

        // Seed 240 photos so scrolling far down moves completely past indices 0...63.
        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 240))
        runtime.tickNow()
        let initialSnap = try XCTUnwrap(runtime.latestSnapshot)
        let gridVC = controller.libraryController
        gridVC.view.layoutSubtreeIfNeeded()
        gridVC.collectionView.layoutSubtreeIfNeeded()

        let firstRow = try XCTUnwrap(runtime.fetchLibraryRange(offset: 0, limit: 1).items.first)
        let deepRow = try XCTUnwrap(runtime.fetchLibraryRange(offset: 180, limit: 1).items.first)

        // Scroll to item 180 and force layout + scroll demand update.
        gridVC.collectionView.scrollToItems(
            at: [IndexPath(item: 180, section: 0)],
            scrollPosition: .centeredVertically
        )
        gridVC.view.layoutSubtreeIfNeeded()
        gridVC.collectionView.layoutSubtreeIfNeeded()

        // Selection-only reload must keep demand centered around item 180, not snap back to 0...63.
        runtime.selectLibraryPhoto(deepRow.id)
        runtime.tickNow()
        XCTAssertTrue(
            gridVC.demandedPhotoIds.contains(deepRow.id),
            "Selection reload on a scrolled grid must demand the visible item around index 180"
        )
        XCTAssertFalse(
            gridVC.demandedPhotoIds.contains(firstRow.id),
            "Selection reload on a scrolled grid must not snap demand back to item 0"
        )

        // Full reload (simulated by catalog generation bump) must also keep demand around the scrolled rect.
        let bumpedSnap = WorkspaceSnapshot(
            module: initialSnap.module,
            hasCatalog: initialSnap.hasCatalog,
            catalogName: initialSnap.catalogName,
            catalogPath: initialSnap.catalogPath,
            catalogGeneration: initialSnap.catalogGeneration + 1,
            visibleCount: initialSnap.visibleCount,
            selectedPhotoId: deepRow.id,
            busy: initialSnap.busy,
            statusLine: initialSnap.statusLine,
            closeGuard: initialSnap.closeGuard,
            develop: initialSnap.develop
        )
        gridVC.reload(snapshot: bumpedSnap)
        XCTAssertTrue(
            gridVC.demandedPhotoIds.contains(deepRow.id),
            "Full reload on a scrolled grid must demand the visible items after layout"
        )
        XCTAssertFalse(
            gridVC.demandedPhotoIds.contains(firstRow.id),
            "Full reload on a scrolled grid must not snap demand back to 0...63"
        )
    }

    func testNonDragSliderActionEndsGestureWithoutStickingPointerDown() throws {
        ensureAppInitialized()
        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime)
        let developVC = controller.developController
        _ = developVC.view

        var endedSlots: [UInt64] = []
        let row = developVC.exposureRow
        let origEnd = row.onEnd
        row.onEnd = { slot in
            endedSlots.append(slot)
            origEnd?(slot)
        }

        // Trigger slider action with no active mouse drag (simulating VoiceOver / accessibility increment).
        row.slider.doubleValue = 0.5
        XCTAssertTrue(row.slider.sendAction(row.slider.action, to: row.slider.target))

        XCTAssertEqual(endedSlots, [3], "Non-drag slider change must end the gesture immediately")
        XCTAssertFalse(
            runtime.hostState.pointerDown,
            "Slider update must never leave hostState.pointerDown stuck at true"
        )
    }

    func testLibraryGridSelectionAndThumbnailRefreshStayConsistent() throws {
        ensureAppInitialized()
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-grid-sel-thumb-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime)
        let window = try XCTUnwrap(controller.window)
        window.setContentSize(NSSize(width: 1200, height: 760))

        XCTAssertTrue(runtime.testSeedSyntheticCatalog(directory: tempDir.path, photoCount: 4))
        runtime.tickNow()
        let gridVC = controller.libraryController
        gridVC.view.layoutSubtreeIfNeeded()
        gridVC.collectionView.layoutSubtreeIfNeeded()

        let rows = runtime.fetchLibraryRange(offset: 0, limit: 2).items
        XCTAssertEqual(rows.count, 2)
        let photoA = rows[0]
        let photoB = rows[1]

        // Initially photo A is selected and cached with row.selected == true.
        // Switch selection to photo B (hits selection-only fast path).
        runtime.selectLibraryPhoto(photoB.id)
        runtime.tickNow()
        let snapB = try XCTUnwrap(runtime.latestSnapshot)

        // Trigger a thumbs-only reload (must NOT re-highlight photo A from stale cached row.selected).
        gridVC.reload(snapshot: snapB, thumbsOnly: true)
        let visibleAfterThumb = gridVC.collectionView.visibleItems().compactMap { $0 as? LibraryPhotoItem }
        let itemA = try XCTUnwrap(visibleAfterThumb.first(where: { $0.photoId == photoA.id }))
        let itemB = try XCTUnwrap(visibleAfterThumb.first(where: { $0.photoId == photoB.id }))
        XCTAssertFalse(itemA.isShowingSelectedHighlight, "Photo A must not re-highlight after thumbnail refresh")
        XCTAssertTrue(itemB.isShowingSelectedHighlight, "Photo B must remain highlighted")

        // Edit photo B in Develop and return to Library: fast path must repaint the updated thumbnail.
        let beforeCG = try XCTUnwrap(itemB.displayedThumbnailCGImage)
        runtime.openDevelopPhoto(photoB.id)
        let decodeDeadline = Date(timeIntervalSinceNow: 4.0)
        var initialRendered = false
        while Date() < decodeDeadline {
            runtime.tickNow()
            if let s = runtime.latestSnapshot,
               s.develop.hasImage,
               !s.develop.loading,
               s.develop.status.contains("full quality")
            {
                initialRendered = true
                break
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        XCTAssertTrue(initialRendered, "Initial Develop render for photo B must finish before editing")
        let revBeforeEdit = runtime.latestSnapshot?.develop.surfaceRevision ?? 0
        runtime.setDevelopParam(RM_PARAM_EXPOSURE, value: 2.5)
        let renderDeadline = Date(timeIntervalSinceNow: 4.0)
        var editRendered = false
        while Date() < renderDeadline {
            runtime.tickNow()
            if let s = runtime.latestSnapshot,
               s.develop.surfaceRevision > revBeforeEdit,
               s.develop.status.contains("full quality")
            {
                editRendered = true
                break
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        XCTAssertTrue(editRendered, "Edited Develop render for photo B must finish before returning to Library")

        // Return to Library (triggers fast-path reload because catalog key and visible count match).
        runtime.backToLibrary()
        runtime.tickNow()
        let visibleAfterReturn = gridVC.collectionView.visibleItems().compactMap { $0 as? LibraryPhotoItem }
        let itemAAfterReturn = try XCTUnwrap(visibleAfterReturn.first(where: { $0.photoId == photoA.id }))
        let itemBAfterReturn = try XCTUnwrap(visibleAfterReturn.first(where: { $0.photoId == photoB.id }))
        XCTAssertFalse(itemAAfterReturn.isShowingSelectedHighlight, "Photo A must stay unselected after returning from Develop")
        XCTAssertTrue(itemBAfterReturn.isShowingSelectedHighlight, "Photo B must stay selected after returning from Develop")
        let afterCG = try XCTUnwrap(itemBAfterReturn.displayedThumbnailCGImage)
        XCTAssertFalse(
            beforeCG === afterCG,
            "Returning from Develop must repaint photo B's cell with its newly generated edited CGImage"
        )
    }

    func testDevelopViewportIsTrueLayerHostingMetalLayer() throws {
        ensureAppInitialized()
        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 1000) }
        let controller = MainWindowController(runtime: runtime)
        let viewport = controller.developController.viewportView

        XCTAssertTrue(viewport.wantsLayer, "DevelopViewportNSView must opt into layer hosting")
        XCTAssertEqual(viewport.layerContentsRedrawPolicy, .duringViewResize)
        XCTAssertTrue(
            viewport.layer === viewport.metalLayer,
            "AppKit backing layer must be the exact CAMetalLayer instance returned by makeBackingLayer()"
        )
    }

    func testRealOnscreenWindowPresentsSyntheticDngWithoutErrors() throws {
        ensureAppInitialized()
        // Locate tests/corpus/charts/synthetic-d65.dng relative to this source file.
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // RawmakaseAppTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // macos
            .deletingLastPathComponent() // repo root
        let dngSrc = repoRoot.appendingPathComponent("tests/corpus/charts/synthetic-d65.dng")
        XCTAssertTrue(FileManager.default.fileExists(atPath: dngSrc.path), "synthetic-d65.dng fixture must exist")

        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("rm-live-dng-\(UUID().uuidString)", isDirectory: true)
        let photosDir = tempDir.appendingPathComponent("photos", isDirectory: true)
        try FileManager.default.createDirectory(at: photosDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let dngDst = photosDir.appendingPathComponent("synthetic-d65.dng")
        try FileManager.default.copyItem(at: dngSrc, to: dngDst)
        let catalogPath = tempDir.appendingPathComponent("LiveDng.rawmakase").path

        let runtime = try AppRuntime(sessionFile: nil, isolatedTest: true)
        defer { runtime.terminateCleanly(deadlineMs: 2000) }
        let controller = MainWindowController(runtime: runtime)
        let window = try XCTUnwrap(controller.window)
        defer { window.orderOut(nil) }

        // Open catalog and import the real DNG BEFORE showing the window (reproduces startup race).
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

        // Open Develop while window is still hidden (window.isVisible == false).
        runtime.openDevelopPhoto(dngRow.id)
        runtime.tickNow()
        let viewport = controller.developController.viewportView
        XCTAssertTrue(viewport.layer === viewport.metalLayer)
        XCTAssertFalse(viewport.isAttached, "Hidden window should defer Metal attach until shown")

        // Now show the real window onscreen: showWindow must attach and present!
        controller.showWindow(nil)
        window.orderFrontRegardless()
        window.displayIfNeeded()

        let renderDeadline = Date(timeIntervalSinceNow: 10.0)
        var rendered = false
        while Date() < renderDeadline {
            runtime.tickNow()
            if let s = runtime.latestSnapshot,
               s.module == "develop",
               s.develop.hasImage,
               !s.develop.loading,
               s.develop.error == nil,
               s.develop.status.contains("full quality")
            {
                rendered = true
                break
            }
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        XCTAssertTrue(rendered, "Real synthetic DNG must finish rendering in Develop")
        XCTAssertTrue(viewport.isAttached, "showWindow must attach the CAMetalLayer when Develop is active")
        XCTAssertTrue(viewport.lastPresentSucceeded, "rm_viewport_configure_and_present must succeed on real CAMetalLayer")
        XCTAssertNil(runtime.lastError(), "Real Metal viewport presentation must report zero errors")

        // Verify the rendered viewport actually draws non-matte image pixels (not a solid black/matte viewport).
        let snapCG = try XCTUnwrap(runtime.snapshotViewportCGImage(widthPx: 320, heightPx: 200))
        let dataProvider = try XCTUnwrap(snapCG.dataProvider)
        let cfData = try XCTUnwrap(dataProvider.data)
        let ptr = CFDataGetBytePtr(cfData)!
        let count = CFDataGetLength(cfData)
        var nonMattePixels = 0
        for i in stride(from: 0, to: count - 3, by: 4) {
            let r = Int(ptr[i])
            let g = Int(ptr[i + 1])
            let b = Int(ptr[i + 2])
            if abs(r - 15) > 10 || abs(g - 15) > 10 || abs(b - 15) > 10 {
                nonMattePixels += 1
            }
        }
        XCTAssertGreaterThan(
            nonMattePixels,
            5000,
            "Rendered synthetic DNG viewport must contain visible non-matte image pixels"
        )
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

        // Delete the photo file on disk so it becomes missing/offline.
        let photoFile = tempDir.appendingPathComponent("photos/\(row.fileName)")
        try FileManager.default.removeItem(at: photoFile)

        // Attempting to open Develop must warn and stay in Library (never show a blank Develop stage).
        runtime.openDevelopPhoto(row.id)
        runtime.tickNow()
        let snap = try XCTUnwrap(runtime.latestSnapshot)
        XCTAssertEqual(snap.module, "library", "Missing photo must stay in Library instead of switching to Develop")
        XCTAssertTrue(
            snap.statusLine.contains("can't be opened"),
            "Status line must explain why the missing photo cannot be opened, got: \(snap.statusLine)"
        )
    }
}
