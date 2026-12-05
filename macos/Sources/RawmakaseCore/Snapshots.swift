import Foundation

public struct CloseGuardSnapshot: Codable, Equatable, Sendable {
    public let askingToQuit: Bool
    public let confirmingWork: Bool
    public let waitingForWork: Bool
    public let waitsFor: String?
    public let saveFailed: Bool
    public let saveLate: Bool

    enum CodingKeys: String, CodingKey {
        case askingToQuit = "asking_to_quit"
        case confirmingWork = "confirming_work"
        case waitingForWork = "waiting_for_work"
        case waitsFor = "waits_for"
        case saveFailed = "save_failed"
        case saveLate = "save_late"
    }
}

public struct ParamSliderSnapshot: Codable, Equatable, Sendable {
    public let value: Float
    public let min: Float
    public let max: Float
    public let defaultValue: Float
    public let text: String
    public let unit: String

    enum CodingKeys: String, CodingKey {
        case value
        case min
        case max
        case defaultValue = "default_value"
        case text
        case unit
    }
}

public struct DevelopSnapshot: Codable, Equatable, Sendable {
    public let photoId: Int64?
    public let fileName: String
    public let isRendered: Bool
    public let loading: Bool
    public let hasImage: Bool
    public let status: String
    public let error: String?
    public let renderFailed: Bool
    public let surfaceRevision: UInt64
    public let exposure: Float
    public let temperature: Float
    public let tint: Float
    public let contrast: Float
    public let exposureSlider: ParamSliderSnapshot
    public let temperatureSlider: ParamSliderSnapshot
    public let tintSlider: ParamSliderSnapshot
    public let contrastSlider: ParamSliderSnapshot
    public let hdrEnabled: Bool
    public let hdrMasterDue: Bool
    public let sdrPreview: Bool
    public let canUndo: Bool
    public let canRedo: Bool
    public let dirty: Bool

    enum CodingKeys: String, CodingKey {
        case photoId = "photo_id"
        case fileName = "file_name"
        case isRendered = "is_rendered"
        case loading
        case hasImage = "has_image"
        case status
        case error
        case renderFailed = "render_failed"
        case surfaceRevision = "surface_revision"
        case exposure
        case temperature
        case tint
        case contrast
        case exposureSlider = "exposure_slider"
        case temperatureSlider = "temperature_slider"
        case tintSlider = "tint_slider"
        case contrastSlider = "contrast_slider"
        case hdrEnabled = "hdr_enabled"
        case hdrMasterDue = "hdr_master_due"
        case sdrPreview = "sdr_preview"
        case canUndo = "can_undo"
        case canRedo = "can_redo"
        case dirty
    }
}

public struct WorkspaceSnapshot: Codable, Equatable, Sendable {
    public let module: String
    public let hasCatalog: Bool
    public let catalogName: String
    public let catalogPath: String?
    public let catalogGeneration: UInt64
    public let visibleCount: UInt64
    public let selectedPhotoId: Int64?
    public let busy: Bool
    public let statusLine: String
    public let closeGuard: CloseGuardSnapshot
    public let develop: DevelopSnapshot

    public init(
        module: String,
        hasCatalog: Bool,
        catalogName: String,
        catalogPath: String?,
        catalogGeneration: UInt64,
        visibleCount: UInt64,
        selectedPhotoId: Int64?,
        busy: Bool,
        statusLine: String,
        closeGuard: CloseGuardSnapshot,
        develop: DevelopSnapshot
    ) {
        self.module = module
        self.hasCatalog = hasCatalog
        self.catalogName = catalogName
        self.catalogPath = catalogPath
        self.catalogGeneration = catalogGeneration
        self.visibleCount = visibleCount
        self.selectedPhotoId = selectedPhotoId
        self.busy = busy
        self.statusLine = statusLine
        self.closeGuard = closeGuard
        self.develop = develop
    }

    enum CodingKeys: String, CodingKey {
        case module
        case hasCatalog = "has_catalog"
        case catalogName = "catalog_name"
        case catalogPath = "catalog_path"
        case catalogGeneration = "catalog_generation"
        case visibleCount = "visible_count"
        case selectedPhotoId = "selected_photo_id"
        case busy
        case statusLine = "status_line"
        case closeGuard = "close_guard"
        case develop
    }
}

public struct LibraryPhotoRow: Codable, Equatable, Hashable, Sendable {
    public let id: Int64
    public let fileName: String
    public let rating: UInt8
    public let flag: Int8
    public let selected: Bool
    public let hasEdits: Bool
    public let missing: Bool

    enum CodingKeys: String, CodingKey {
        case id
        case fileName = "file_name"
        case rating
        case flag
        case selected
        case hasEdits = "has_edits"
        case missing
    }
}

public struct LibraryRange: Codable, Equatable, Sendable {
    public let total: UInt64
    public let offset: UInt64
    public let items: [LibraryPhotoRow]
}

public struct HostDialogFilter: Codable, Equatable, Sendable {
    public let name: String
    public let extensions: [String]
}

public struct HostDialogRequest: Codable, Equatable, Sendable {
    public let id: UInt64
    public let kind: String
    public let origin: String
    public let title: String?
    public let directory: String?
    public let fileName: String?
    public let multiple: Bool
    public let filters: [HostDialogFilter]

    enum CodingKeys: String, CodingKey {
        case id
        case kind
        case origin
        case title
        case directory
        case fileName = "file_name"
        case multiple
        case filters
    }
}

public struct MenuKeyEquivalent: Codable, Equatable, Sendable {
    public let key: String
    public let command: Bool
    public let shift: Bool
    public let option: Bool
    public let control: Bool
}

public struct MenuItemState: Codable, Equatable, Sendable {
    public let action: String
    public let enabled: Bool
    public let checked: Bool
    public let key: MenuKeyEquivalent?
}

public enum QuitDecision: UInt32, Sendable {
    case none = 0
    case allow = 1
    case exitNow = 2
    case deferConfirmQuit = 3
    case deferPendingWork = 4
}

public struct DirtyFlags: OptionSet, Sendable {
    public let rawValue: UInt32
    public init(rawValue: UInt32) { self.rawValue = rawValue }

    public static let workspace = DirtyFlags(rawValue: 1 << 0)
    public static let library = DirtyFlags(rawValue: 1 << 1)
    public static let libraryThumbs = DirtyFlags(rawValue: 1 << 2)
    public static let developParams = DirtyFlags(rawValue: 1 << 3)
    public static let developSurface = DirtyFlags(rawValue: 1 << 4)
    public static let status = DirtyFlags(rawValue: 1 << 5)
    public static let closeGuard = DirtyFlags(rawValue: 1 << 6)
    public static let hostDialogs = DirtyFlags(rawValue: 1 << 7)
    public static let menus = DirtyFlags(rawValue: 1 << 8)
}
