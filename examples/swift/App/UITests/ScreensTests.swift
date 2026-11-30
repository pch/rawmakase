// The app as a user meets it, in the simulator: each state it can be in, in
// both orientations, with a screenshot of each kept in the test's results.
// scripts/screenshots.sh runs it on an iPad and an iPhone and saves the
// pictures; they are for looking at, not references.
import XCTest

@MainActor
final class ScreensTests: XCTestCase {
    override func setUp() async throws {
        continueAfterFailure = false
    }

    func testPortrait() throws {
        try walk(.portrait, "portrait")
    }

    func testLandscape() throws {
        try walk(.landscapeLeft, "landscape")
    }

    /// Each drag of a slider is one History step, Temp's too, whose end
    /// SwiftUI once never reported: Undo takes back the second drag alone.
    func testEachDragIsOneStep() throws {
        XCUIDevice.shared.orientation = .portrait
        let app = XCUIApplication()
        app.launch()
        XCTAssert(app.staticTexts["frame"].waitForExistence(timeout: 180))
        let temp = app.sliders["temperature"]
        let start = temp.value as? String
        temp.adjust(toNormalizedSliderPosition: 0.45)
        let first = temp.value as? String
        temp.adjust(toNormalizedSliderPosition: 0.3)
        XCTAssertNotEqual(temp.value as? String, first)
        app.buttons["undo"].tap()
        XCTAssertEqual(temp.value as? String, first)
        app.buttons["undo"].tap()
        XCTAssertEqual(temp.value as? String, start)
    }

    /// Opens nothing, then a file that isn't there, then the sample, and
    /// edits it: sliders, the curve, Undo, Save and Export.
    private func walk(_ orientation: UIDeviceOrientation, _ name: String) throws {
        XCUIDevice.shared.orientation = orientation
        let app = XCUIApplication()
        // The message over the photo, and the message once it starts with `text`.
        let message = app.descendants(matching: .any)["message"]
        let said = { (text: String) in
            app.descendants(matching: .any).matching(
                NSPredicate(format: "identifier == 'message' AND label BEGINSWITH %@", text)
            ).firstMatch
        }

        app.launchArguments = ["--photo="]
        app.launch()
        XCTAssert(app.buttons["Open a Photo…"].waitForExistence(timeout: 60))
        shot("\(name)-1-no-photo")

        app.launchArguments = ["--photo=/nonexistent/missing.dng"]
        app.launch()
        XCTAssert(message.waitForExistence(timeout: 60))
        shot("\(name)-2-error")

        app.launchArguments = []
        app.launch()
        let frame = app.staticTexts["frame"]
        // A cold launch builds Metal's pipelines first, slowly on a CI runner.
        XCTAssert(frame.waitForExistence(timeout: 180))
        settle(frame)
        shot("\(name)-3-open")

        // Sliders a phone shows without scrolling, each seen to move.
        for (id, position) in [("exposure", 0.62), ("tint", 0.6), ("temperature", 0.45)] {
            let slider = app.sliders[id]
            let before = slider.value as? String
            slider.adjust(toNormalizedSliderPosition: position)
            XCTAssertNotEqual(slider.value as? String, before, id)
        }
        settle(frame)
        shot("\(name)-4-sliders")

        // Where the panel shows one of the sliders and the curve at a time,
        // switch to the curve.
        let curve = app.descendants(matching: .any)["curve"]
        if !curve.exists { app.buttons["Tone Curve"].tap() }
        XCTAssert(curve.waitForExistence(timeout: 5))
        let from = curve.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.7))
        let to = curve.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.55))
        from.press(forDuration: 0.05, thenDragTo: to)
        let high = curve.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.25))
        high.press(
            forDuration: 0.05,
            thenDragTo: curve.coordinate(
                withNormalizedOffset: CGVector(dx: 0.75, dy: 0.32)))
        settle(frame)
        shot("\(name)-5-curve")

        app.buttons["undo"].tap()
        settle(frame)
        shot("\(name)-6-undone")

        app.buttons["save"].tap()
        XCTAssert(said("Saved synthetic-d65.json").waitForExistence(timeout: 60))
        shot("\(name)-7-saved")

        app.buttons["export"].tap()
        // Named after the photo, with a number once an earlier walk's is there.
        XCTAssert(said("Exported synthetic-d65").waitForExistence(timeout: 120))
        shot("\(name)-8-exported")
    }

    /// Waits until the frame line says a finished frame is shown.
    private func settle(_ frame: XCUIElement) {
        let finished = NSPredicate(format: "label BEGINSWITH 'Frame'")
        _ = XCTWaiter.wait(
            for: [expectation(for: finished, evaluatedWith: frame)], timeout: 30)
        // The frame's image reaches the screen a moment after the text.
        Thread.sleep(forTimeInterval: 0.5)
    }

    private func shot(_ name: String) {
        let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
