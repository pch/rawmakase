import AppKit
import CRAWmakaseFFI
import Foundation
import UniformTypeIdentifiers

/// Walks the `attachedSheet` chain on `window` so close-guard alerts and
/// `NSOpenPanel` / `NSSavePanel` sheets always attach to the topmost sheet
/// cleanly (never colliding with or replacing an existing sheet).
@MainActor
public func topmostSheet(of window: NSWindow) -> NSWindow {
    var current = window
    while let sheet = current.attachedSheet {
        current = sheet
    }
    return current
}

/// Tracks live window/host facts delivered into `rm_app_tick`.
@MainActor
public struct HostStateTracker {
    public var visible: Bool = true
    public var focused: Bool = true
    public var pointerDown: Bool = false
    public var textFocused: Bool = false
    public var fullscreen: Bool = false
    public var displayHdrCurrent: Float = 1.0
    public var displayHdrPotential: Float = 1.0
    public var backingScale: Float = 2.0

    public init() {}

    public func makeFfiState(nowNs: UInt64 = DispatchTime.now().uptimeNanoseconds) -> RmHostState {
        let livePointer = pointerDown || (NSEvent.pressedMouseButtons != 0)
        return RmHostState(
            now_ns: nowNs,
            visible: visible,
            focused: focused,
            pointer_down: livePointer,
            text_focused: textFocused,
            fullscreen: fullscreen,
            _pad0: (0, 0, 0),
            display_hdr_current: displayHdrCurrent,
            display_hdr_potential: displayHdrPotential,
            backing_scale: backingScale
        )
    }
}

/// Callback target for `AppRuntime` observer notifications.
@MainActor
public protocol AppRuntimeObserver: AnyObject {
    func runtimeDidUpdate(dirty: DirtyFlags, snapshot: WorkspaceSnapshot)
    func runtimeDidRequestCloseGuard(modal: QuitDecision, snapshot: WorkspaceSnapshot)
    func runtimeDidRequestExitNow()
    func runtimeDidBecomePoisoned()
}

/// Single `@MainActor` owner of the opaque `RmApp` FFI handle.
///
/// Enforces:
/// - Explicit `.running` / `.exiting` / `.exited` lifecycle state machine.
/// - `withLiveHandle` gating and `RM_STATUS_REENTRANT` safe re-enqueue onto
///   `DispatchQueue.main.async`.
/// - Zero idle CPU: driven by coalesced `WakeBridge` callbacks, a single
///   reusable `DispatchSourceTimer` armed only for `next_deadline_ns`, and
///   display-sync ticks only when `schedule_immediate` is true.
/// - Sheet-safe `attemptClose()` and `topmostSheet(of:)` anchoring for both
///   close-guard sheets and `NSOpenPanel`/`NSSavePanel` host dialogs.
@MainActor
public final class AppRuntime {
    public enum Lifecycle: Equatable {
        case running
        case exiting
        case exited
        case poisoned
    }

    public private(set) var lifecycle: Lifecycle = .running
    public var hostState = HostStateTracker()
    public private(set) var latestSnapshot: WorkspaceSnapshot?
    public private(set) var lastPendingQuitWork: Bool = false
    public private(set) var reentrantRescheduleCount: Int = 0
    public weak var observer: AppRuntimeObserver?
    public weak var mainWindow: NSWindow?
    public weak var preferencesWindow: NSWindow?
    public let imageCache = LibraryImageCache(capacity: 256)

    nonisolated(unsafe) private var handle: OpaquePointer?
    nonisolated(unsafe) private var wakeContextBox: Unmanaged<WakeBox>?
    nonisolated(unsafe) private var deadlineTimer: DispatchSourceTimer?
    private var tickScheduled: Bool = false
    private var activeDialogIds: Set<UInt64> = []
    private var activePanels: [UInt64: NSSavePanel] = [:]
    private var lastCatalogKey: String?
    private let decoder = JSONDecoder()

    public var hasActiveDeadlineTimer: Bool {
        deadlineTimer != nil
    }

    private final class WakeBox: @unchecked Sendable {
        weak var runtime: AppRuntime?
        init(_ runtime: AppRuntime) { self.runtime = runtime }
    }

    public init(sessionFile: String? = nil, isolatedTest: Bool = false) throws {
        var rawHandle: OpaquePointer?
        let box = WakeBox(self)
        let unmanaged = Unmanaged.passRetained(box)
        let wakeCb: RmWakeCallback = { ctx in
            guard let ctx else { return }
            let box = Unmanaged<WakeBox>.fromOpaque(ctx).takeUnretainedValue()
            DispatchQueue.main.async {
                box.runtime?.scheduleImmediateTick()
            }
        }
        let status: Int32 = if let sessionFile {
            sessionFile.withCString { cPath in
                rm_app_create(wakeCb, unmanaged.toOpaque(), cPath, isolatedTest, &rawHandle)
            }
        } else {
            rm_app_create(wakeCb, unmanaged.toOpaque(), nil, isolatedTest, &rawHandle)
        }
        guard status == RM_STATUS_OK, let rawHandle else {
            unmanaged.release()
            throw NSError(
                domain: "RawmakaseCore.AppRuntime",
                code: Int(status),
                userInfo: [NSLocalizedDescriptionKey: "rm_app_create failed with status \(status)"]
            )
        }
        self.handle = rawHandle
        self.wakeContextBox = unmanaged
    }

    deinit {
        // Explicit `terminateCleanly()` / `emergencyCleanupAndDestroy()` should
        // already have destroyed the handle on `@MainActor`. If `deinit` runs
        // off the main thread, dispatch `rm_app_destroy` onto the main queue so
        // the owner-thread contract is never violated.
        let remainingHandle = handle
        let remainingBox = wakeContextBox
        handle = nil
        wakeContextBox = nil
        deadlineTimer?.cancel()
        deadlineTimer = nil
        if let h = remainingHandle {
            if Thread.isMainThread {
                rm_app_destroy(h)
                remainingBox?.release()
            } else {
                nonisolated(unsafe) let ptr = h
                let box = remainingBox
                DispatchQueue.main.async {
                    rm_app_destroy(ptr)
                    box?.release()
                }
            }
        } else {
            remainingBox?.release()
        }
    }

    /// Executes an FFI call against a live `.running` handle.
    /// Reentrant calls (`RM_STATUS_REENTRANT`) are re-enqueued onto the next
    /// main-queue turn rather than dropping or crashing. Panics poison the
    /// runtime cleanly.
    @discardableResult
    public func withLiveHandle(
        requeueOnReentrancy: (@MainActor () -> Void)? = nil,
        _ body: (OpaquePointer) -> Int32
    ) -> Int32 {
        guard lifecycle == .running, let handle else {
            return lifecycle == .poisoned ? RM_STATUS_POISONED : RM_STATUS_ERROR
        }
        let status = body(handle)
        if status == RM_STATUS_REENTRANT {
            reentrantRescheduleCount += 1
            if let requeue = requeueOnReentrancy {
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.lifecycle == .running else { return }
                    requeue()
                }
            }
        } else if status == RM_STATUS_PANIC || status == RM_STATUS_POISONED {
            lifecycle = .poisoned
            disarmTimers()
            observer?.runtimeDidBecomePoisoned()
        }
        return status
    }

    public func scheduleImmediateTick() {
        guard lifecycle == .running, !tickScheduled else { return }
        tickScheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.tickScheduled = false
            self.tickNow()
        }
    }

    @discardableResult
    public func tickNow(nowNs: UInt64 = DispatchTime.now().uptimeNanoseconds) -> RmTickOutcome? {
        var host = hostState.makeFfiState(nowNs: nowNs)
        var outcome = RmTickOutcome()
        let status = withLiveHandle(requeueOnReentrancy: { [weak self] in
            self?.scheduleImmediateTick()
        }) { h in
            rm_app_tick(h, &host, &outcome)
        }
        guard status == RM_STATUS_OK else { return nil }

        lastPendingQuitWork = outcome.has_pending_quit_work

        if outcome.schedule_immediate {
            scheduleImmediateTick()
        } else if outcome.has_next_deadline {
            armDeadlineTimer(deadlineNs: outcome.next_deadline_ns, nowNs: nowNs)
        } else {
            disarmTimers()
        }

        let dirty = DirtyFlags(rawValue: outcome.dirty_mask)
        if dirty.contains(.hostDialogs) {
            drainHostDialogs()
        }

        if !dirty.isEmpty || latestSnapshot == nil {
            if let snap = fetchSnapshot() {
                let catalogKey = snap.catalogPath.map { "\($0)#\(snap.catalogGeneration)" }
                if catalogKey != lastCatalogKey {
                    imageCache.clear()
                    lastCatalogKey = catalogKey
                }
                latestSnapshot = snap
                observer?.runtimeDidUpdate(dirty: dirty, snapshot: snap)
            }
        }

        if let decision = QuitDecision(rawValue: outcome.quit_decision) {
            switch decision {
            case .exitNow, .allow:
                observer?.runtimeDidRequestExitNow()
            case .deferConfirmQuit, .deferPendingWork:
                if let snap = latestSnapshot ?? fetchSnapshot() {
                    latestSnapshot = snap
                    observer?.runtimeDidRequestCloseGuard(modal: decision, snapshot: snap)
                }
            case .none:
                break
            }
        }
        return outcome
    }

    private func armDeadlineTimer(deadlineNs: UInt64, nowNs: UInt64) {
        let deltaNs = deadlineNs > nowNs ? (deadlineNs - nowNs) : 1_000_000
        let timer: DispatchSourceTimer
        if let existing = deadlineTimer {
            timer = existing
        } else {
            let created = DispatchSource.makeTimerSource(queue: .main)
            created.setEventHandler { [weak self] in
                self?.tickNow()
            }
            created.resume()
            deadlineTimer = created
            timer = created
        }
        timer.schedule(deadline: .now() + .nanoseconds(Int(min(deltaNs, UInt64(Int.max)))))
    }

    private func disarmTimers() {
        deadlineTimer?.cancel()
        deadlineTimer = nil
    }

    public func fetchSnapshot() -> WorkspaceSnapshot? {
        var bytes = RmBytes(ptr: nil, len: 0, cap: 0)
        let status = withLiveHandle { h in
            rm_app_snapshot_json(h, &bytes)
        }
        guard status == RM_STATUS_OK else { return nil }
        return decodeAndFree(bytes, as: WorkspaceSnapshot.self)
    }

    public func libraryVisibleCount() -> UInt64 {
        var count: UInt64 = 0
        let status = withLiveHandle { h in
            rm_library_visible_count(h, &count)
        }
        return status == RM_STATUS_OK ? count : 0
    }

    public func fetchLibraryRange(offset: UInt64, limit: UInt64) -> LibraryRange {
        var bytes = RmBytes(ptr: nil, len: 0, cap: 0)
        let status = withLiveHandle { h in
            rm_library_fetch_range_json(h, offset, limit, &bytes)
        }
        guard status == RM_STATUS_OK, let range = decodeAndFree(bytes, as: LibraryRange.self) else {
            return LibraryRange(total: 0, offset: offset, items: [])
        }
        return range
    }

    public func setGridDemand(photoIds: [Int64], targetEdgePx: UInt32 = 384) {
        withLiveHandle(requeueOnReentrancy: { [weak self] in
            self?.setGridDemand(photoIds: photoIds, targetEdgePx: targetEdgePx)
        }) { h in
            photoIds.withUnsafeBufferPointer { buf in
                rm_library_set_grid_demand(h, buf.baseAddress, buf.count, targetEdgePx)
            }
        }
    }

    public func setFilmstripDemand(photoIds: [Int64], targetEdgePx: UInt32 = 240) {
        withLiveHandle(requeueOnReentrancy: { [weak self] in
            self?.setFilmstripDemand(photoIds: photoIds, targetEdgePx: targetEdgePx)
        }) { h in
            photoIds.withUnsafeBufferPointer { buf in
                rm_library_set_filmstrip_demand(h, buf.baseAddress, buf.count, targetEdgePx)
            }
        }
    }

    public func selectLibraryPhoto(_ photoId: Int64) {
        withLiveHandle { h in
            rm_library_select_photo(h, photoId)
        }
        scheduleImmediateTick()
    }

    public func thumbnailImage(for photoId: Int64) -> CGImage? {
        imageCache.image(for: photoId) { id in
            var buf = RmImageBuffer()
            let status = withLiveHandle { h in
                rm_library_thumbnail_rgba8(h, id, &buf)
            }
            return status == RM_STATUS_OK ? buf : nil
        }
    }

    public func setScreenDemand(slot: UInt32, photoIds: [Int64], edgePx: UInt32) {
        let _ = withLiveHandle { h in
            if photoIds.isEmpty {
                return rm_library_set_screen_demand(h, slot, nil, 0, edgePx)
            }
            return photoIds.withUnsafeBufferPointer { buf in
                rm_library_set_screen_demand(h, slot, buf.baseAddress, buf.count, edgePx)
            }
        }
        scheduleImmediateTick()
    }

    public func screenPreviewImage(slot: UInt32, photoId: Int64, edgePx: UInt32) -> CGImage? {
        var buf = RmImageBuffer()
        let status = withLiveHandle { h in
            rm_library_screen_rgba8(h, slot, photoId, edgePx, &buf)
        }
        guard status == RM_STATUS_OK else { return nil }
        return makeZeroCopyCGImage(from: buf)
    }

    public func fetchLibrarySidebar() -> LibrarySidebarSnapshot? {
        var bytes = RmBytes(ptr: nil, len: 0, cap: 0)
        let status = withLiveHandle { h in
            rm_library_sidebar_json(h, &bytes)
        }
        guard status == RM_STATUS_OK else { return nil }
        return decodeAndFree(bytes, as: LibrarySidebarSnapshot.self)
    }

    public func fetchDevelopInspector() -> DevelopInspectorSnapshot? {
        var bytes = RmBytes(ptr: nil, len: 0, cap: 0)
        let status = withLiveHandle { h in
            rm_develop_inspector_json(h, &bytes)
        }
        guard status == RM_STATUS_OK else { return nil }
        return decodeAndFree(bytes, as: DevelopInspectorSnapshot.self)
    }

    public func fetchDevelopSidebar() -> DevelopSidebarSnapshot? {
        var bytes = RmBytes(ptr: nil, len: 0, cap: 0)
        let status = withLiveHandle { h in
            rm_develop_sidebar_json(h, &bytes)
        }
        guard status == RM_STATUS_OK else { return nil }
        return decodeAndFree(bytes, as: DevelopSidebarSnapshot.self)
    }

    public func fetchHistogram() -> HistogramSnapshot {
        var data = RmHistogramData()
        let status = withLiveHandle { h in rm_develop_histogram(h, &data) }
        guard status == RM_STATUS_OK else { return .empty }
        return HistogramSnapshot(ffi: data)
    }

    public func fetchCurveHistogram() -> HistogramSnapshot {
        var data = RmHistogramData()
        let status = withLiveHandle { h in rm_develop_curve_histogram(h, &data) }
        guard status == RM_STATUS_OK else { return .empty }
        return HistogramSnapshot(ffi: data)
    }

    public func vectorscopeImage() -> CGImage? {
        var buf = RmImageBuffer()
        let status = withLiveHandle { h in rm_develop_vectorscope_rgba8(h, &buf) }
        guard status == RM_STATUS_OK else { return nil }
        return makeZeroCopyCGImage(from: buf)
    }

    /// Synchronizes `hostState.textFocused` from the active key window's
    /// first responder so single-key Library/Develop shortcuts never steal
    /// keystrokes while editing search, metadata, or preset filters.
    public func syncTextFocus(from window: NSWindow? = nil) {
        let target = window ?? mainWindow
        let responder = target?.firstResponder
        let isEditingText = (responder is NSTextView) || (responder is NSTextField)
        if hostState.textFocused != isEditingText {
            hostState.textFocused = isEditingText
        }
    }

    @discardableResult
    public func dispatchCommand(_ payload: [String: Any]) -> Bool {
        guard let data = try? JSONSerialization.data(withJSONObject: payload),
              let json = String(data: data, encoding: .utf8)
        else { return false }
        let status = withLiveHandle { h in
            json.withCString { cJson in rm_dispatch_json(h, cJson) }
        }
        if status == RM_STATUS_OK {
            scheduleImmediateTick()
            return true
        }
        return false
    }

    @discardableResult
    public func dispatchKey(
        name: String,
        physical: String? = nil,
        cmd: Bool = false,
        ctrl: Bool = false,
        alt: Bool = false,
        shift: Bool = false,
        isRepeat: Bool = false
    ) -> Bool {
        var handled = false
        let status = withLiveHandle { h in
            name.withCString { cName in
                if let physical {
                    return physical.withCString { cPhys in
                        rm_dispatch_key_event(
                            h,
                            cName,
                            cPhys,
                            cmd,
                            ctrl,
                            alt,
                            shift,
                            isRepeat,
                            hostState.textFocused,
                            &handled
                        )
                    }
                }
                return rm_dispatch_key_event(
                    h,
                    cName,
                    nil,
                    cmd,
                    ctrl,
                    alt,
                    shift,
                    isRepeat,
                    hostState.textFocused,
                    &handled
                )
            }
        }
        if status == RM_STATUS_OK && handled {
            scheduleImmediateTick()
            return true
        }
        return false
    }

    public func setDevelopParam(name: String, value: Float) {
        withLiveHandle { h in
            name.withCString { cName in rm_develop_set_param_by_name(h, cName, value) }
        }
        scheduleImmediateTick()
    }

    public func updateDevelopGesture(id: UInt64, name: String, value: Float) {
        withLiveHandle { h in
            name.withCString { cName in rm_develop_gesture_update_by_name(h, id, cName, value) }
        }
        scheduleImmediateTick()
    }

    public func setSdrPreview(_ enabled: Bool) {
        withLiveHandle { h in rm_develop_set_sdr_preview(h, enabled) }
        scheduleImmediateTick()
    }

    public func promptOpenCatalog(origin: UInt32 = RM_DIALOG_ORIGIN_MAIN_WINDOW) {
        withLiveHandle { h in rm_catalog_prompt_open(h, origin) }
        scheduleImmediateTick()
    }

    public func promptCreateCatalog(origin: UInt32 = RM_DIALOG_ORIGIN_MAIN_WINDOW) {
        withLiveHandle { h in rm_catalog_prompt_create(h, origin) }
        scheduleImmediateTick()
    }

    public func promptAddFolder(origin: UInt32 = RM_DIALOG_ORIGIN_MAIN_WINDOW) {
        withLiveHandle { h in rm_catalog_prompt_add_folder(h, origin) }
        scheduleImmediateTick()
    }

    public func openCatalog(path: String, create: Bool = false) {
        withLiveHandle { h in
            path.withCString { cPath in rm_catalog_open_path(h, cPath, create) }
        }
        scheduleImmediateTick()
    }

    public func addFolder(path: String) {
        withLiveHandle { h in
            path.withCString { cPath in rm_catalog_add_folder_path(h, cPath) }
        }
        scheduleImmediateTick()
    }

    public func openDevelopPhoto(_ photoId: Int64) {
        withLiveHandle { h in rm_develop_open_photo(h, photoId) }
        scheduleImmediateTick()
    }

    public func backToLibrary() {
        withLiveHandle { h in rm_develop_back_to_library(h) }
        scheduleImmediateTick()
    }

    public func setDevelopParam(_ param: UInt32, value: Float) {
        withLiveHandle { h in rm_develop_set_param(h, param, value) }
        scheduleImmediateTick()
    }

    public func updateDevelopGesture(id: UInt64, param: UInt32, value: Float) {
        withLiveHandle { h in rm_develop_gesture_update(h, id, param, value) }
        scheduleImmediateTick()
    }

    public func endDevelopGesture(id: UInt64) {
        withLiveHandle { h in rm_develop_gesture_end(h, id) }
        scheduleImmediateTick()
    }

    public func cancelDevelopGesture(id: UInt64) {
        withLiveHandle { h in rm_develop_gesture_cancel(h, id) }
        scheduleImmediateTick()
    }

    public func undo() {
        withLiveHandle { h in rm_develop_undo(h) }
        scheduleImmediateTick()
    }

    public func redo() {
        withLiveHandle { h in rm_develop_redo(h) }
        scheduleImmediateTick()
    }

    @discardableResult
    public func attachMetalLayer(_ layer: CALayer) -> Bool {
        let ptr = Unmanaged.passUnretained(layer).toOpaque()
        let status = withLiveHandle { h in rm_viewport_attach_layer(h, ptr) }
        return status == RM_STATUS_OK
    }

    public func detachMetalLayer() {
        guard let handle, lifecycle != .exited && lifecycle != .poisoned else { return }
        _ = rm_viewport_detach_layer(handle)
    }

    @discardableResult
    public func presentViewport(config: RmViewportConfig) -> Bool {
        var cfg = config
        let status = withLiveHandle { h in rm_viewport_configure_and_present(h, &cfg) }
        return status == RM_STATUS_OK
    }

    public func snapshotViewportCGImage(widthPx: UInt32, heightPx: UInt32) -> CGImage? {
        var buf = RmImageBuffer()
        let status = withLiveHandle { h in
            rm_viewport_snapshot_rgba8(h, widthPx, heightPx, &buf)
        }
        guard status == RM_STATUS_OK else { return nil }
        return makeZeroCopyCGImage(from: buf)
    }

    public func fetchMenuState(workspaceModal: Bool) -> [MenuItemState] {
        var bytes = RmBytes(ptr: nil, len: 0, cap: 0)
        let status = withLiveHandle { h in
            rm_menu_state_json(h, hostState.textFocused, workspaceModal, hostState.fullscreen, &bytes)
        }
        guard status == RM_STATUS_OK, let items = decodeAndFree(bytes, as: [MenuItemState].self) else {
            return []
        }
        return items
    }

    public func invokeMenuAction(_ action: String) {
        withLiveHandle { h in
            action.withCString { cStr in rm_menu_invoke(h, cStr) }
        }
        scheduleImmediateTick()
    }

    // --- Close guard & bounded exit ---

    public func hasPendingQuitWork() -> Bool {
        var pending = false
        let status = withLiveHandle { h in rm_app_has_pending_quit_work(h, &pending) }
        return status == RM_STATUS_OK && pending
    }

    public func requestClose(nowNs: UInt64 = DispatchTime.now().uptimeNanoseconds) -> QuitDecision {
        var raw: UInt32 = RM_QUIT_NONE
        let status = withLiveHandle { h in rm_app_request_close(h, nowNs, &raw) }
        guard status == RM_STATUS_OK else { return .none }
        return QuitDecision(rawValue: raw) ?? .none
    }

    public func answerQuit(quit: Bool) -> QuitDecision {
        var raw: UInt32 = RM_QUIT_NONE
        let status = withLiveHandle { h in rm_app_answer_quit(h, quit, &raw) }
        guard status == RM_STATUS_OK else { return .none }
        return QuitDecision(rawValue: raw) ?? .none
    }

    public func closeAnyway() -> QuitDecision {
        var raw: UInt32 = RM_QUIT_NONE
        let status = withLiveHandle { h in rm_app_close_anyway(h, &raw) }
        guard status == RM_STATUS_OK else { return .none }
        return QuitDecision(rawValue: raw) ?? .none
    }

    public func closeWithoutSaving() -> QuitDecision {
        var raw: UInt32 = RM_QUIT_NONE
        let status = withLiveHandle { h in rm_app_close_without_saving(h, &raw) }
        guard status == RM_STATUS_OK else { return .none }
        return QuitDecision(rawValue: raw) ?? .none
    }

    public func lastError() -> String? {
        guard let handle else { return nil }
        var bytes = RmBytes(ptr: nil, len: 0, cap: 0)
        guard rm_app_last_error(handle, &bytes) == RM_STATUS_OK else { return nil }
        defer { rm_bytes_free(bytes) }
        guard let ptr = bytes.ptr, bytes.len > 0 else { return nil }
        return String(bytes: UnsafeBufferPointer(start: ptr, count: bytes.len), encoding: .utf8)
    }

    /// Cancels any open `NSOpenPanel` / `NSSavePanel` sheet before evaluating
    /// the close guard so host panels are never orphaned under a quit prompt.
    public func cancelActiveHostPanels() {
        let panels = Array(activePanels.values)
        for panel in panels {
            panel.cancel(nil)
        }
    }

    public func keepEditing() {
        withLiveHandle { h in rm_app_keep_editing(h) }
        scheduleImmediateTick()
    }

    /// Runs the bounded `docs/shutdown.md` exit sequence once and destroys the handle.
    public func terminateCleanly(deadlineMs: UInt64 = 0) {
        guard lifecycle == .running, let handle else { return }
        lifecycle = .exiting
        disarmTimers()
        _ = rm_app_exit(handle, deadlineMs)
        rm_app_destroy(handle)
        self.handle = nil
        wakeContextBox?.release()
        wakeContextBox = nil
        imageCache.clear()
        lifecycle = .exited
    }

    public func emergencyCleanupAndDestroy() {
        disarmTimers()
        if let handle {
            rm_app_emergency_cleanup(handle)
            rm_app_destroy(handle)
            self.handle = nil
        }
        wakeContextBox?.release()
        wakeContextBox = nil
        imageCache.clear()
        lifecycle = .exited
    }

    // --- Host file/folder/save dialog outbox (anchored via `topmostSheet(of:)`) ---

    private func drainHostDialogs() {
        var bytes = RmBytes(ptr: nil, len: 0, cap: 0)
        let status = withLiveHandle { h in rm_take_host_dialogs_json(h, &bytes) }
        guard status == RM_STATUS_OK, let requests = decodeAndFree(bytes, as: [HostDialogRequest].self) else {
            return
        }
        for req in requests {
            presentHostDialog(req)
        }
    }

    private func presentHostDialog(_ req: HostDialogRequest) {
        guard !activeDialogIds.contains(req.id) else { return }
        activeDialogIds.insert(req.id)

        let originWindow: NSWindow? = (req.origin == "preferences_window" ? preferencesWindow : nil) ?? mainWindow
        let anchor = originWindow.map { topmostSheet(of: $0) }

        let finish: @MainActor (String) -> Void = { [weak self] json in
            guard let self else { return }
            self.activeDialogIds.remove(req.id)
            self.activePanels.removeValue(forKey: req.id)
            self.withLiveHandle { h in
                json.withCString { cJson in rm_complete_host_dialog_json(h, req.id, cJson) }
            }
            self.scheduleImmediateTick()
        }

        switch req.kind {
        case "save_file":
            let panel = NSSavePanel()
            activePanels[req.id] = panel
            panel.appearance = DesignTokens.darkAppearance()
            panel.title = req.title ?? "Save"
            if let name = req.fileName { panel.nameFieldStringValue = name }
            if let dir = req.directory { panel.directoryURL = URL(fileURLWithPath: dir) }
            applyFilters(req.filters, to: panel)
            let handler: (NSApplication.ModalResponse) -> Void = { response in
                if response == .OK, let url = panel.url {
                    let escaped = Self.encodeDialogPath(url.path)
                    finish(escaped)
                } else {
                    finish(#"{"status":"cancelled"}"#)
                }
            }
            if let anchor {
                panel.beginSheetModal(for: anchor, completionHandler: handler)
            } else {
                handler(panel.runModal())
            }

        default:
            let panel = NSOpenPanel()
            activePanels[req.id] = panel
            panel.appearance = DesignTokens.darkAppearance()
            panel.title = req.title ?? "Open"
            panel.canChooseDirectories = (req.kind == "pick_folder")
            panel.canChooseFiles = (req.kind != "pick_folder")
            panel.allowsMultipleSelection = req.multiple
            if let dir = req.directory { panel.directoryURL = URL(fileURLWithPath: dir) }
            applyFilters(req.filters, to: panel)
            let handler: (NSApplication.ModalResponse) -> Void = { response in
                if response == .OK {
                    if req.multiple {
                        let paths = panel.urls.map(\.path)
                        finish(Self.encodeDialogPaths(paths))
                    } else if let url = panel.url {
                        finish(Self.encodeDialogPath(url.path))
                    } else {
                        finish(#"{"status":"cancelled"}"#)
                    }
                } else {
                    finish(#"{"status":"cancelled"}"#)
                }
            }
            if let anchor {
                panel.beginSheetModal(for: anchor, completionHandler: handler)
            } else {
                handler(panel.runModal())
            }
        }
    }

    private func applyFilters(_ filters: [HostDialogFilter], to panel: NSSavePanel) {
        let exts = filters.flatMap(\.extensions)
        let types = exts.compactMap { UTType(filenameExtension: $0) }
        if !types.isEmpty {
            panel.allowedContentTypes = types
        }
    }

    private static func encodeDialogPath(_ path: String) -> String {
        struct Payload: Encodable {
            let status = "path"
            let path: String
        }
        guard let data = try? JSONEncoder().encode(Payload(path: path)),
              let str = String(data: data, encoding: .utf8)
        else {
            return #"{"status":"cancelled"}"#
        }
        return str
    }

    private static func encodeDialogPaths(_ paths: [String]) -> String {
        struct Payload: Encodable {
            let status = "paths"
            let paths: [String]
        }
        guard let data = try? JSONEncoder().encode(Payload(paths: paths)),
              let str = String(data: data, encoding: .utf8)
        else {
            return #"{"status":"cancelled"}"#
        }
        return str
    }

    private func decodeAndFree<T: Decodable>(_ bytes: RmBytes, as type: T.Type) -> T? {
        defer { rm_bytes_free(bytes) }
        guard let ptr = bytes.ptr, bytes.len > 0 else { return nil }
        let data = Data(bytes: ptr, count: bytes.len)
        return try? decoder.decode(type, from: data)
    }

    // --- Deterministic test probes (debug/test builds only; omitted from release archives) ---
    #if DEBUG
    public func testTriggerPanic() -> Int32 {
        withLiveHandle { h in rm_test_trigger_panic(h) }
    }

    public func testTriggerReentrancyProbe() -> Int32 {
        let box = WakeBox(self)
        let unmanaged = Unmanaged.passRetained(box)
        defer { unmanaged.release() }
        let cb: RmTestReentryCallback = { ctx in
            guard let ctx else { return }
            let box = Unmanaged<WakeBox>.fromOpaque(ctx).takeUnretainedValue()
            MainActor.assumeIsolated {
                guard let runtime = box.runtime else { return }
                var pending = false
                let status = runtime.withLiveHandle(requeueOnReentrancy: {
                    runtime.scheduleImmediateTick()
                }) { h in
                    rm_app_has_pending_quit_work(h, &pending)
                }
                assert(status == RM_STATUS_REENTRANT, "Expected RM_STATUS_REENTRANT during probe")
            }
        }
        return withLiveHandle { h in
            rm_test_trigger_reentrancy(h, cb, unmanaged.toOpaque())
        }
    }

    public func testSeedSyntheticCatalog(directory: String, photoCount: UInt32 = 8) -> Bool {
        let status = withLiveHandle { h in
            directory.withCString { cDir in rm_test_seed_synthetic_catalog(h, cDir, photoCount) }
        }
        return status == RM_STATUS_OK
    }

    public func testSeedRichCatalog(directory: String, dngSource: String? = nil) -> Bool {
        let status = withLiveHandle { h in
            directory.withCString { cDir in
                if let dngSource {
                    return dngSource.withCString { cDng in rm_test_seed_rich_catalog(h, cDir, cDng) }
                } else {
                    return rm_test_seed_rich_catalog(h, cDir, nil)
                }
            }
        }
        return status == RM_STATUS_OK
    }

    public func testBeginBlockingFolderChange() -> Bool {
        withLiveHandle { h in rm_test_begin_blocking_folder_change(h) } == RM_STATUS_OK
    }

    public func testFinishBlockingWork() {
        withLiveHandle { h in rm_test_finish_blocking_work(h) }
    }

    public func testMarkDirtyEdit(exposure: Float) -> Bool {
        withLiveHandle { h in rm_test_mark_dirty_edit(h, exposure) } == RM_STATUS_OK
    }

    public func testSetConfirmQuit(_ enabled: Bool) -> Bool {
        withLiveHandle { h in rm_test_set_confirm_quit(h, enabled) } == RM_STATUS_OK
    }

    public func testScreenCacheCount() -> Int {
        var count: Int = 0
        let status = withLiveHandle { h in rm_test_screen_cache_count(h, &count) }
        return status == RM_STATUS_OK ? count : -1
    }
    #endif
}
