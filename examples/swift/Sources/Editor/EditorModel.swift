// The editor as the window sees it: the binding's `Editor` (src/editor.rs),
// the controls' state it returns and the frames its render thread sends.
// The library's editor keeps the order between photos: the model asks it for
// a key when the user picks a photo, and names the photo by that key in every
// call after.
// Everything about a control (its range, step, scale and text) and the curve
// comes from the library; nothing about one is written here.
import CoreGraphics
import Foundation
import Observation
import RawmakaseBinding

/// The open photo and its recipe as they were when Export was pressed: what
/// the export writes, whatever opens while the user chooses where.
public struct Capture: Sendable {
    fileprivate let snapshot: Snapshot
    /// The photo's file, where the app reaches it only by the user's choice.
    fileprivate let source: URL?
}

/// The photo the window showed when Save was pressed: what `save(_:to:)`
/// saves, refused once another photo has taken its place.
public struct SaveTarget: Sendable {
    fileprivate let photo: UInt64
}

/// A frame as the window shows it.
public struct Shown: Sendable {
    /// The revision of the change it shows, as the library numbered it.
    public let revision: UInt64
    public let draft: Bool
    /// Whether the GPU rendered it.
    public let gpu: Bool
    public let image: CGImage
    /// The render, from the recipe to RGBA, in milliseconds.
    public let renderMs: Double
}

@MainActor
@Observable
public final class EditorModel {
    public private(set) var state: EditorState
    public private(set) var shown: Shown?
    /// The last failure, or what Save or Export did, to show beside the photo.
    public private(set) var message: String?
    /// Whether `message` only says what was done, and may go by itself; a
    /// failure stays until it is read.
    public private(set) var done = false
    /// How many messages have been said: a message said again is new.
    public private(set) var said = 0
    /// Whether a photo is being opened.
    public var opening: Bool { openings > 0 }

    private let editor: Editor
    /// The revision of the open photo's first frame: what is older belongs to
    /// the photo before it.
    private var floor: UInt64 = 0
    /// The key the editor gave the open photo, which every call about it
    /// names.
    private var photo: UInt64?
    /// The open photo's file, while the app may reach it only by the user's
    /// choice (a file picked outside the app's own folders): kept reachable
    /// as long as the photo is open, as an export reads it again.
    private var picked: URL?
    /// The opens under way.
    private var openings = 0

    /// An editor keeping RAWmakase's data and cache in `data` and `cache`,
    /// rendering on the GPU where there is one, unless `gpu` is false.
    public init(data: URL, cache: URL, gpu: Bool = true) throws {
        let sink = Sink()
        let config = Config(
            dataDir: data.path, cacheDir: cache.path, buildId: Self.buildId(), gpu: gpu)
        editor = try Editor(config: config, sink: sink)
        state = editor.state()
        sink.model = self
    }

    /// An editor with the app's own folders: Application Support and Caches.
    public convenience init() throws {
        let files = FileManager.default
        let support = try files.url(
            for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil,
            create: true)
        let caches = try files.url(
            for: .cachesDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
        try self.init(
            data: support.appending(path: "RAWmakase example"),
            cache: caches.appending(path: "RAWmakase example"))
    }

    /// What the cache's entries belong to: this build of the app, which links
    /// the library, named by its executable's size and time.
    private static func buildId() -> String {
        guard let path = Bundle.main.executablePath,
            let attributes = try? FileManager.default.attributesOfItem(atPath: path),
            let size = attributes[.size] as? Int,
            let date = attributes[.modificationDate] as? Date
        else { return "unknown" }
        return "\(size)-\(Int(date.timeIntervalSince1970 * 1000))"
    }

    /// Opens and decodes the photo at `url` off the main thread. The photo
    /// already open stays until this one is ready; a photo opened meanwhile
    /// wins, and this one is dropped without a word.
    public func open(_ url: URL) async {
        let editor = self.editor
        // Asked here, on the main actor, so the photo picked last wins.
        let key = editor.ask()
        openings += 1
        defer { openings -= 1 }
        let access = url.startAccessingSecurityScopedResource()
        do {
            let opened = try await Task.detached { try editor.open(key: key, path: url.path) }
                .value
            // A photo opened later may have come back first: its first frame's
            // revision is the higher, and it stays.
            if opened.revision <= floor {
                if access { url.stopAccessingSecurityScopedResource() }
                return
            }
            if let picked { picked.stopAccessingSecurityScopedResource() }
            picked = access ? url : nil
            floor = opened.revision
            photo = key
            if let shown, shown.revision < floor { self.shown = nil }
            state = opened.state
            message = nil
        } catch {
            if access { url.stopAccessingSecurityScopedResource() }
            // Superseded by a photo asked for later, or replaced by one as soon
            // as it opened; or a photo asked for later opened meanwhile, and
            // this one's failure is no longer news.
            if Self.isLate(error) { return }
            if let photo, photo > key { return }
            say("\(url.lastPathComponent) could not be opened: \(Self.describe(error))", done: false)
        }
    }

    /// Clears the message once the user has read it.
    public func dismissMessage() {
        message = nil
        done = false
    }

    private func say(_ text: String, done: Bool) {
        message = text
        self.done = done
        said &+= 1
    }

    /// The long edge, in pixels, the photo is shown at.
    public func setView(edge: UInt32) {
        editor.setView(maxEdge: edge)
    }

    /// Where along its slider, from 0 to 1, a control's value sits.
    public func position(_ control: Control) -> Double {
        Double(sliderPosition(control: control, value: control.value))
    }

    /// Moves a control's slider to `position` (0 to 1) while it is dragged:
    /// the drag is one History step once `release()` lets go of it.
    public func move(_ control: Control, to position: Double) {
        let value = sliderValue(control: control, position: Float(position))
        change(control.id) {
            try $0.setParameter(key: $1, name: control.id, value: value, held: true)
        }
    }

    /// Sets a control to `value`, in the recipe's units, as one History step.
    public func set(_ id: String, to value: Float) {
        change(id) { try $0.setParameter(key: $1, name: id, value: value, held: false) }
    }

    /// Lets go of a slider or curve point being dragged: what it changed is one
    /// History step.
    public func release() {
        guard let photo else { return }
        editor.release(key: photo)
        state.history = editor.history()
    }

    /// Undoes the latest History step.
    public func undo() {
        step { try $0.undo(key: $1) }
    }

    /// Redoes the step undone last.
    public func redo() {
        step { try $0.redo(key: $1) }
    }

    private func step(_ apply: (Editor, UInt64) throws -> EditorState) {
        guard let photo else { return }
        do {
            state = try apply(editor, photo)
        } catch {
            fail(error)
        }
    }

    /// The photo the window shows, for `save(_:to:)`: taken when Save is
    /// pressed, before the user chooses where, so a photo that finishes
    /// opening meanwhile is not the one saved. `nil` with no photo open.
    public func saveTarget() -> SaveTarget? {
        photo.map(SaveTarget.init(photo:))
    }

    /// Saves the edit of the photo `target` names as RAWmakase's saved recipe at
    /// `url`, off the main thread; the edit then has no unsaved changes,
    /// unless it changed meanwhile. A photo that has replaced it is not saved.
    public func save(_ target: SaveTarget, to url: URL) async {
        let editor = self.editor
        let photo = target.photo
        do {
            try await Task.detached { try editor.saveEdit(key: photo, path: url.path) }.value
            // Another photo opened meanwhile has a history of its own.
            state.history = editor.history()
            say("Saved \(url.lastPathComponent)", done: true)
        } catch {
            state.history = editor.history()
            say(Self.describe(error), done: false)
        }
    }

    /// Puts a control back to what the photo starts from without an edit.
    public func reset(_ control: Control) {
        change(control.id) { try $0.resetParameter(key: $1, name: control.id) }
    }

    private func change(_ id: String, _ apply: (Editor, UInt64) throws -> Control) {
        guard let photo else { return }
        do {
            let control = try apply(editor, photo)
            if let index = state.controls.firstIndex(where: { $0.id == id }) {
                state.controls[index] = control
            }
            state.history = editor.history()
        } catch {
            fail(error)
        }
    }

    /// Adds a curve point at `x`, `y` (0 to 1) and returns the index of the
    /// point to drag.
    public func curveInsert(x: Float, y: Float) -> UInt32? {
        curve { editor, photo in
            let inserted = try editor.curveInsert(key: photo, x: x, y: y)
            return (inserted.curve, inserted.index)
        }
    }

    /// Moves a curve point while it is dragged; `release()` lets go of it.
    public func curveMove(_ index: UInt32, x: Float, y: Float) {
        _ = curve { (try $0.curveMove(key: $1, index: index, x: x, y: y, held: true), index) }
    }

    public func curveRemove(_ index: UInt32) {
        _ = curve { (try $0.curveRemove(key: $1, index: index), 0) }
    }

    public func curveReset() {
        _ = curve { (try $0.curveReset(key: $1), 0) }
    }

    private func curve(_ apply: (Editor, UInt64) throws -> (Curve, UInt32)) -> UInt32? {
        guard let photo else { return nil }
        do {
            let (curve, index) = try apply(editor, photo)
            state.curve = curve
            state.history = editor.history()
            return index
        } catch {
            fail(error)
            return nil
        }
    }

    /// The photo the window shows and its recipe as they are now, for
    /// `export(_:to:)`. Taken when Export is pressed, before the user chooses
    /// where: a photo that finishes opening meanwhile is not the one written.
    public func capture() -> Capture? {
        guard let photo else { return nil }
        do {
            return try Capture(snapshot: editor.snapshot(key: photo), source: picked)
        } catch {
            say(Self.describe(error), done: false)
            return nil
        }
    }

    /// Exports what `capture` took to `url`, in the format its extension
    /// names, off the main thread.
    public func export(_ capture: Capture, to url: URL) async {
        // The photo's file is read again: kept reachable for the export even
        // if another photo opens meanwhile.
        let source = capture.source
        let access = source?.startAccessingSecurityScopedResource() ?? false
        defer { if access { source?.stopAccessingSecurityScopedResource() } }
        do {
            let warning = try await Task.detached { try capture.snapshot.export(path: url.path) }
                .value
            say(warning ?? "Exported \(url.lastPathComponent)", done: warning == nil)
        } catch {
            say(Self.describe(error), done: false)
        }
    }

    fileprivate func show(_ shown: Shown) {
        // The library sends no frame older than the one shown, and no draft
        // after its own frame; this keeps that order on the way to the main
        // thread, which each frame reaches in a task of its own.
        if shown.revision < floor { return }
        if let current = self.shown,
            shown.revision < current.revision
                || (shown.revision == current.revision && shown.draft)
        {
            return
        }
        self.shown = shown
    }

    fileprivate func failed(revision: UInt64, message: String) {
        if revision < floor { return }
        say(message, done: false)
    }

    /// Says what went wrong with a change, unless the change came too late:
    /// a slider moved on a photo another has just replaced changes nothing,
    /// and is no failure to show.
    private func fail(_ error: Error) {
        if Self.isLate(error) { return }
        say(Self.describe(error), done: false)
    }

    /// Whether the call came too late: the photo it named was superseded
    /// while it opened, or replaced since.
    private static func isLate(_ error: Error) -> Bool {
        guard case EditorError.Library(let kind, _) = error else { return false }
        return kind == .cancelled || kind == .notOpen
    }

    private static func describe(_ error: Error) -> String {
        guard let error = error as? EditorError else { return "\(error)" }
        switch error {
        case .Library(.notOpen, _): return "Another photo was opened meanwhile"
        case .Library(_, let message): return message
        case .UnknownControl(let name): return "No control is named \(name)"
        case .NoSuchPoint(let index): return "The curve has no point \(index)"
        case .Thread(let message): return "The render thread could not start: \(message)"
        }
    }
}

/// Where the render thread sends its frames: made into an image there, and
/// shown on the main thread.
private final class Sink: FrameSink, @unchecked Sendable {
    // Set once, right after the editor is made, before any frame can come:
    // nothing renders until the window says its size.
    weak var model: EditorModel?

    func frame(frame: Frame) {
        guard let image = Self.image(frame) else { return }
        let shown = Shown(
            revision: frame.revision, draft: frame.draft, gpu: frame.gpu, image: image,
            renderMs: frame.renderMs)
        Task { @MainActor [weak model] in model?.show(shown) }
    }

    func failed(revision: UInt64, message: String) {
        Task { @MainActor [weak model] in model?.failed(revision: revision, message: message) }
    }

    /// The frame's RGBA as an image, in sRGB as the library renders it.
    static func image(_ frame: Frame) -> CGImage? {
        guard let provider = CGDataProvider(data: frame.rgba as CFData),
            let space = CGColorSpace(name: CGColorSpace.sRGB)
        else { return nil }
        return CGImage(
            width: Int(frame.width), height: Int(frame.height), bitsPerComponent: 8,
            bitsPerPixel: 32, bytesPerRow: Int(frame.width) * 4, space: space,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
            provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
    }
}
