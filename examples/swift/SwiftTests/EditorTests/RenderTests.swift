// The editor renders one photo, through the same model the window uses: run
// on macOS (`swift test`) and in the iOS simulator (scripts/test-simulator.sh),
// which shows the library runs there and not only that it compiles.
import CoreGraphics
import Foundation
import RawmakaseBinding
import XCTest

@testable import Editor

/// A color chart from the repository: the simulator reads the Mac's files.
private let chart = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    .deletingLastPathComponent().deletingLastPathComponent()
    .appending(path: "tests/corpus/charts/synthetic-d65.dng")
/// Another chart, to tell which of two photos opened.
private let otherChart = chart.deletingLastPathComponent().appending(path: "synthetic-d50.dng")

private struct NoFrame: Error {}

@MainActor
final class RenderTests: XCTestCase {
    private var home: URL!

    override func setUp() async throws {
        home = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: home)
    }

    private func model() throws -> EditorModel {
        try EditorModel(data: home.appending(path: "data"), cache: home.appending(path: "cache"))
    }

    /// The frame of a revision after `after`, not a draft, once it is shown.
    private func frame(of model: EditorModel, after: UInt64) async throws -> Shown {
        let deadline = Date.now.addingTimeInterval(60)
        while Date.now < deadline {
            if let shown = model.shown, shown.revision > after, !shown.draft { return shown }
            if let message = model.message {
                XCTFail(message)
                throw NoFrame()
            }
            try await Task.sleep(for: .milliseconds(20))
        }
        throw NoFrame()
    }

    /// The mean of an image's samples, 0 to 255.
    private func mean(_ image: CGImage) -> Double {
        let data = image.dataProvider!.data! as Data
        let sum = data.enumerated().reduce(0) { $0 + ($1.offset % 4 == 3 ? 0 : Int($1.element)) }
        return Double(sum) / Double(data.count / 4 * 3)
    }

    func testAPhotoRendersAndAnEditChangesIt() async throws {
        let model = try model()
        await model.open(chart)
        XCTAssertNil(model.message)
        let photo = try XCTUnwrap(model.state.photo)
        XCTAssertEqual(photo.name, "synthetic-d65.dng")
        XCTAssertEqual([photo.width, photo.height], [970, 742])
        XCTAssertEqual(
            model.state.controls.map(\.id),
            ["temperature", "tint", "exposure", "contrast", "highlights", "shadows", "whites",
             "blacks"])

        model.setView(edge: 400)
        let first = try await frame(of: model, after: 0)
        // Metal where the system gives the simulator a GPU, the CPU where not
        // (a runner may have none): either renders the photo.
        print("The first frame rendered on the \(first.gpu ? "GPU" : "CPU")")
        XCTAssertEqual(max(first.image.width, first.image.height), 400)
        let before = mean(first.image)
        XCTAssertGreaterThan(before, 10)

        model.set("exposure", to: 1)
        XCTAssertEqual(model.state.controls[2].text, "+1.00")
        let brighter = try await frame(of: model, after: first.revision)
        XCTAssertGreaterThan(mean(brighter.image), before + 10)
    }

    /// Undo, Redo and unsaved changes come from the library's edit session.
    func testUndoRedoAndSavingComeFromTheEditSession() async throws {
        let model = try model()
        await model.open(chart)
        XCTAssertEqual(model.state.history?.unsaved, false)
        XCTAssertEqual(model.state.history?.canUndo, false)
        model.set("exposure", to: 1)
        XCTAssertEqual(model.state.history?.canUndo, true)
        XCTAssertEqual(model.state.history?.unsaved, true)
        model.undo()
        XCTAssertEqual(model.state.controls[2].text, "0.00")
        XCTAssertEqual(model.state.history?.canRedo, true)
        model.redo()
        XCTAssertEqual(model.state.controls[2].text, "+1.00")
        let out = home.appending(path: "edit.json")
        let target = try XCTUnwrap(model.saveTarget())
        await model.save(target, to: out)
        XCTAssertEqual(model.message, "Saved edit.json")
        XCTAssertEqual(model.state.history?.unsaved, false)
        XCTAssertTrue(FileManager.default.fileExists(atPath: out.path))
    }

    func testAnExportWritesItsFile() async throws {
        let model = try model()
        await model.open(chart)
        let out = home.appending(path: "chart.tiff")
        let capture = try XCTUnwrap(model.capture())
        await model.export(capture, to: out)
        XCTAssertEqual(model.message, "Exported chart.tiff")
        XCTAssertTrue(FileManager.default.fileExists(atPath: out.path))
    }

    /// What Export took when it was pressed can still be written after
    /// another photo has opened. That the file holds the first photo and its
    /// recipe is the Rust side's test (`an_export_writes_what_its_snapshot_took`).
    func testAnExportWritesThePhotoItWasPressedFor() async throws {
        let model = try model()
        await model.open(chart)
        let capture = try XCTUnwrap(model.capture())
        await model.open(chart)
        XCTAssertNotNil(model.capture())
        let out = home.appending(path: "first.png")
        await model.export(capture, to: out)
        XCTAssertEqual(model.message, "Exported first.png")
        XCTAssertTrue(FileManager.default.fileExists(atPath: out.path))
    }

    /// Of two photos picked one after the other, the one picked last opens,
    /// whichever decode finishes first, and the other is dropped without a
    /// word; the photo shown then takes edits.
    func testThePhotoPickedLastOpens() async throws {
        let model = try model()
        // Started in this order on the main actor, which asks for each photo
        // as its open starts.
        let first = Task { await model.open(chart) }
        let second = Task { await model.open(otherChart) }
        await first.value
        await second.value
        XCTAssertNil(model.message)
        XCTAssertFalse(model.opening)
        XCTAssertEqual(model.state.photo?.name, "synthetic-d50.dng")
        model.set("exposure", to: 1)
        XCTAssertNil(model.message)
        XCTAssertEqual(model.state.controls[2].text, "+1.00")
        XCTAssertEqual(model.state.history?.canUndo, true)
    }
}
