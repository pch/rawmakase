import CRAWmakaseFFI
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

public struct ParamSliderSnapshot: Codable, Equatable, Sendable, Identifiable {
    public let id: String
    public let label: String
    public let value: Float
    public let min: Float
    public let max: Float
    public let defaultValue: Float
    public let text: String
    public let unit: String
    public let decimals: Int
    public let signed: Bool
    public let reciprocal: Bool

    enum CodingKeys: String, CodingKey {
        case id
        case label
        case value
        case min
        case max
        case defaultValue = "default_value"
        case text
        case unit
        case decimals
        case signed
        case reciprocal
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
    public let zoomOn: Bool
    public let zoomLevel: Float
    public let zoomLabel: String
    public let panX: Float
    public let panY: Float
    public let clippingOn: Bool
    public let beforeOn: Bool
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
        case zoomOn = "zoom_on"
        case zoomLevel = "zoom_level"
        case zoomLabel = "zoom_label"
        case panX = "pan_x"
        case panY = "pan_y"
        case clippingOn = "clipping_on"
        case beforeOn = "before_on"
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
    public let totalCount: UInt64
    public let selectedPhotoId: Int64?
    public let selectedCount: Int
    public let libraryView: String
    public let cellStyle: UInt8
    public let panelsLeft: Bool
    public let panelsRight: Bool
    public let panelsFilmstrip: Bool
    public let panelsPresets: Bool
    public let panelsAdjustments: Bool
    public let developTab: String
    public let autoAdvance: Bool
    public let autoSync: Bool
    public let canPasteSettings: Bool
    public let canPastePrevious: Bool
    public let syncTargetCount: Int
    public let displayDescription: String
    public let busy: Bool
    public let statusLine: String
    public let closeGuard: CloseGuardSnapshot
    public let develop: DevelopSnapshot

    enum CodingKeys: String, CodingKey {
        case module
        case hasCatalog = "has_catalog"
        case catalogName = "catalog_name"
        case catalogPath = "catalog_path"
        case catalogGeneration = "catalog_generation"
        case visibleCount = "visible_count"
        case totalCount = "total_count"
        case selectedPhotoId = "selected_photo_id"
        case selectedCount = "selected_count"
        case libraryView = "library_view"
        case cellStyle = "cell_style"
        case panelsLeft = "panels_left"
        case panelsRight = "panels_right"
        case panelsFilmstrip = "panels_filmstrip"
        case panelsPresets = "panels_presets"
        case panelsAdjustments = "panels_adjustments"
        case developTab = "develop_tab"
        case autoAdvance = "auto_advance"
        case autoSync = "auto_sync"
        case canPasteSettings = "can_paste_settings"
        case canPastePrevious = "can_paste_previous"
        case syncTargetCount = "sync_target_count"
        case displayDescription = "display_description"
        case busy
        case statusLine = "status_line"
        case closeGuard = "close_guard"
        case develop
    }
}

public struct LibraryPhotoRow: Codable, Equatable, Hashable, Sendable, Identifiable {
    public let id: Int64
    public let fileName: String
    public let rating: UInt8
    public let flag: Int8
    public let label: String
    public let copyName: String
    public let selected: Bool
    public let active: Bool
    public let hasEdits: Bool
    public let missing: Bool
    public let stackCount: UInt32
    public let stackCollapsed: Bool
    public let isVirtualCopy: Bool
    public let cellDetails: String

    enum CodingKeys: String, CodingKey {
        case id
        case fileName = "file_name"
        case rating
        case flag
        case label
        case copyName = "copy_name"
        case selected
        case active
        case hasEdits = "has_edits"
        case missing
        case stackCount = "stack_count"
        case stackCollapsed = "stack_collapsed"
        case isVirtualCopy = "is_virtual_copy"
        case cellDetails = "cell_details"
    }
}

public struct LibraryRange: Codable, Equatable, Sendable {
    public let total: UInt64
    public let offset: UInt64
    public let items: [LibraryPhotoRow]
}

// MARK: - Library Sidebar, Filters, Facets & Metadata

public struct FolderRow: Codable, Equatable, Sendable, Identifiable {
    public var id: String { key }
    public let key: String
    public let name: String
    public let depth: Int
    public let count: Int
    public let expanded: Bool
    public let selected: Bool
    public let missing: Bool
    public let hasChildren: Bool

    enum CodingKeys: String, CodingKey {
        case key
        case name
        case depth
        case count
        case expanded
        case selected
        case missing
        case hasChildren = "has_children"
    }
}

public struct CollectionRow: Codable, Equatable, Sendable, Identifiable {
    public let id: Int64
    public let name: String
    public let kind: String
    public let depth: Int
    public let count: Int
    public let selected: Bool
}

public struct FacetValue: Codable, Equatable, Sendable, Identifiable {
    public var id: String { "\(rawValue ?? "__none__")_\(label)" }
    public let label: String
    public let rawValue: String?
    public let count: Int
    public let selected: Bool

    enum CodingKeys: String, CodingKey {
        case label
        case rawValue = "raw_value"
        case count
        case selected
    }
}

public struct FacetGroup: Codable, Equatable, Sendable, Identifiable {
    public var id: String { attribute }
    public let attribute: String
    public let title: String
    public let values: [FacetValue]
}

public struct ActivePhotoInfo: Codable, Equatable, Sendable {
    public let id: Int64
    public let fileName: String
    public let path: String
    public let dimensions: String
    public let camera: String
    public let lens: String
    public let exposureLine: String
    public let shutter: String
    public let aperture: String
    public let iso: String
    public let focalLength: String
    public let date: String
    public let rating: UInt8
    public let flag: Int8
    public let label: String
    public let copyName: String
    public let title: String
    public let caption: String
    public let missing: Bool
    public let isVirtualCopy: Bool

    enum CodingKeys: String, CodingKey {
        case id
        case fileName = "file_name"
        case path
        case dimensions
        case camera
        case lens
        case exposureLine = "exposure_line"
        case shutter
        case aperture
        case iso
        case focalLength = "focal_length"
        case date
        case rating
        case flag
        case label
        case copyName = "copy_name"
        case title
        case caption
        case missing
        case isVirtualCopy = "is_virtual_copy"
    }
}

public struct LibraryFilterState: Codable, Equatable, Sendable {
    public let enabled: Bool
    public let flag: Int32?
    public let minRating: Int32?
    public let labels: [String]
    public let query: String
    public let sort: String
    public let reverse: Bool
    public let activeCount: Int

    enum CodingKeys: String, CodingKey {
        case enabled
        case flag
        case minRating = "min_rating"
        case labels
        case query
        case sort
        case reverse
        case activeCount = "active_count"
    }
}

public struct LibrarySidebarSnapshot: Codable, Equatable, Sendable {
    public let catalogName: String
    public let allCount: Int
    public let visibleCount: Int
    public let quickCount: Int
    public let previousImportCount: Int
    public let activeSource: String
    public let activeSourceName: String
    public let view: String
    public let cellStyle: UInt8
    public let selectedIds: [Int64]
    public let activePhotoId: Int64?
    public let compareSelectId: Int64?
    public let compareCandidateId: Int64?
    public let compareActiveCandidate: Bool
    public let folders: [FolderRow]
    public let collections: [CollectionRow]
    public let filters: LibraryFilterState
    public let facets: [FacetGroup]
    public let activeInfo: ActivePhotoInfo?

    enum CodingKeys: String, CodingKey {
        case catalogName = "catalog_name"
        case allCount = "all_count"
        case visibleCount = "visible_count"
        case quickCount = "quick_count"
        case previousImportCount = "previous_import_count"
        case activeSource = "active_source"
        case activeSourceName = "active_source_name"
        case view
        case cellStyle = "cell_style"
        case selectedIds = "selected_ids"
        case activePhotoId = "active_photo_id"
        case compareSelectId = "compare_select_id"
        case compareCandidateId = "compare_candidate_id"
        case compareActiveCandidate = "compare_active_candidate"
        case folders
        case collections
        case filters
        case facets
        case activeInfo = "active_info"
    }
}

// MARK: - Full Develop Inspector & Sidebar

public struct CurvePointDto: Codable, Equatable, Sendable {
    public let x: Float
    public let y: Float
    public init(x: Float, y: Float) {
        self.x = x
        self.y = y
    }
}

public struct CurveChannelSnapshot: Codable, Equatable, Sendable {
    public let channel: String
    public let points: [CurvePointDto]
}

public struct ToneCurveSnapshot: Codable, Equatable, Sendable {
    public let parametric: [ParamSliderSnapshot]
    public let channels: [CurveChannelSnapshot]
}

public struct HslBandSnapshot: Codable, Equatable, Sendable, Identifiable {
    public var id: Int { index }
    public let index: Int
    public let name: String
    public let hue: Float
    public let saturation: Float
    public let luminance: Float
    public let gray: Float
}

public struct PointColorSwatchSnapshot: Codable, Equatable, Sendable, Identifiable {
    public var id: Int { index }
    public let index: Int
    public let sourceRgb: [Float]
    public let shift: [Float]
    public let range: Float
    public let variance: Float
    public let visualizing: Bool

    public var srcHue: Float {
        guard sourceRgb.count == 3 else { return 0 }
        let r = sourceRgb[0], g = sourceRgb[1], b = sourceRgb[2]
        let mx = max(r, max(g, b)), mn = min(r, min(g, b)), d = mx - mn
        guard d > 1e-5 else { return 0 }
        var h: Float
        if mx == r { h = ((g - b) / d).truncatingRemainder(dividingBy: 6) }
        else if mx == g { h = (b - r) / d + 2 }
        else { h = (r - g) / d + 4 }
        if h < 0 { h += 6 }
        return h
    }
    public var srcSat: Float {
        guard sourceRgb.count == 3 else { return 0.5 }
        let mx = max(sourceRgb[0], max(sourceRgb[1], sourceRgb[2]))
        let mn = min(sourceRgb[0], min(sourceRgb[1], sourceRgb[2]))
        return mx > 1e-5 ? (mx - mn) / mx : 0
    }
    public var srcLum: Float {
        guard sourceRgb.count == 3 else { return 0.5 }
        return max(sourceRgb[0], max(sourceRgb[1], sourceRgb[2]))
    }
    public var hueShift: Float { shift.indices.contains(0) ? shift[0] : 0 }
    public var satShift: Float { shift.indices.contains(1) ? shift[1] : 0 }
    public var lumShift: Float { shift.indices.contains(2) ? shift[2] : 0 }

    enum CodingKeys: String, CodingKey {
        case index
        case sourceRgb = "source_rgb"
        case shift
        case range
        case variance
        case visualizing
    }
}

public struct PointColorSnapshot: Equatable, Sendable {
    public let swatches: [PointColorSwatchSnapshot]
    public let activeIndex: Int
    public let visualizeRange: Bool
}

public struct GradingWheelSnapshot: Codable, Equatable, Sendable {
    public let region: String
    public let title: String
    public let hueDegrees: Float
    public let saturation: Float
    public let luminance: Float

    enum CodingKeys: String, CodingKey {
        case region
        case title
        case hueDegrees = "hue_deg"
        case saturation = "sat_pct"
        case luminance = "lum_pct"
    }
}

public struct ColorGradingSnapshot: Equatable, Sendable {
    public let shadows: GradingWheelSnapshot
    public let midtones: GradingWheelSnapshot
    public let highlights: GradingWheelSnapshot
    public let global: GradingWheelSnapshot
    public let blending: Float
    public let balance: Float
}

public struct ProfileChoiceSnapshot: Codable, Equatable, Sendable, Identifiable {
    public var id: String { index.map(String.init) ?? "default" }
    public let index: Int?
    public let name: String
    public let group: String
    public let selected: Bool
}

public struct DevelopInspectorSnapshot: Codable, Equatable, Sendable {
    public let hasPhoto: Bool
    public let isRendered: Bool
    public let treatment: String
    public let whiteBalancePreset: String
    public let profileName: String
    public let profileAmount: Float
    public let profiles: [ProfileChoiceSnapshot]
    public let autoInEffect: Bool
    public let autoRunning: Bool
    public let hdrEnabled: Bool
    public let hdrLimit: Float
    public let hdrMasterDue: Bool
    public let sdrPreview: Bool
    public let hdrNote: String
    public let sliders: [String: ParamSliderSnapshot]
    public let curveRgb: [[Float]]
    public let curveRed: [[Float]]
    public let curveGreen: [[Float]]
    public let curveBlue: [[Float]]
    public let pointColors: [PointColorSwatchSnapshot]
    public let grading: [GradingWheelSnapshot]
    public let aiDenoiseEnabled: Bool
    public let aiDenoiseStatus: String
    public let aiDenoiseModelInstalled: Bool
    public let lensProfileEnabled: Bool
    public let lensCaEnabled: Bool
    public let lensBuiltin: Bool
    public let defringePurple: Float
    public let defringeGreen: Float
    public let uprightMode: String
    public let uprightRunning: Bool
    public let constrainCrop: Bool
    public let vignetteStyle: String
    public let vignetteRoundness: Float
    public let vignetteHighlights: Float
    public let negativeEnabled: Bool
    public let negativeFilmType: String
    public let panelSwitches: [String: Bool]
    public let vectorscopeShown: Bool
    public let curveHistogramShown: Bool
    public let zoomOn: Bool
    public let zoomLevel: Float
    public let zoomPan: [Float]
    public let zoomLabel: String
    public let canUndo: Bool
    public let canRedo: Bool

    public var whiteBalancePresets: [String] {
        if isRendered {
            return ["As Shot", "Auto", "Custom"]
        }
        return ["As Shot", "Auto", "Daylight", "Cloudy", "Shade", "Tungsten", "Fluorescent", "Flash", "Custom"]
    }

    private func orderedSliders(_ keys: [String]) -> [ParamSliderSnapshot] {
        keys.compactMap { sliders[$0] }
    }

    public var basic: [ParamSliderSnapshot] {
        orderedSliders([
            "temperature", "tint",
            "exposure", "contrast", "highlights", "shadows", "whites", "blacks",
            "texture", "clarity", "dehaze", "vibrance", "saturation",
        ])
    }

    public var toneCurve: ToneCurveSnapshot {
        let toPts: ([[Float]]) -> [CurvePointDto] = { arr in
            arr.compactMap { pair in pair.count >= 2 ? CurvePointDto(x: pair[0], y: pair[1]) : nil }
        }
        return ToneCurveSnapshot(
            parametric: orderedSliders([
                "parametric_highlights",
                "parametric_lights",
                "parametric_darks",
                "parametric_shadows",
                "curve_saturation",
            ]),
            channels: [
                CurveChannelSnapshot(channel: "rgb", points: toPts(curveRgb)),
                CurveChannelSnapshot(channel: "r", points: toPts(curveRed)),
                CurveChannelSnapshot(channel: "g", points: toPts(curveGreen)),
                CurveChannelSnapshot(channel: "b", points: toPts(curveBlue)),
            ]
        )
    }

    public var hslBands: [HslBandSnapshot] {
        let names = ["Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple", "Magenta"]
        return names.enumerated().map { idx, name in
            let n = idx + 1
            return HslBandSnapshot(
                index: idx,
                name: name,
                hue: sliders["band\(n).hue"]?.value ?? 0,
                saturation: sliders["band\(n).sat"]?.value ?? 0,
                luminance: sliders["band\(n).lum"]?.value ?? 0,
                gray: sliders["band\(n).gray"]?.value ?? 0
            )
        }
    }

    public var pointColor: PointColorSnapshot {
        let visIdx = pointColors.firstIndex(where: { $0.visualizing })
        return PointColorSnapshot(
            swatches: pointColors,
            activeIndex: visIdx ?? 0,
            visualizeRange: visIdx != nil
        )
    }

    public var colorGrading: ColorGradingSnapshot {
        func wheel(_ region: String, _ title: String) -> GradingWheelSnapshot {
            grading.first(where: { $0.region == region })
                ?? GradingWheelSnapshot(region: region, title: title, hueDegrees: 0, saturation: 0, luminance: 0)
        }
        return ColorGradingSnapshot(
            shadows: wheel("shadows", "Shadows"),
            midtones: wheel("midtones", "Midtones"),
            highlights: wheel("highlights", "Highlights"),
            global: wheel("global", "Global"),
            blending: sliders["grading_blending"]?.value ?? 50,
            balance: sliders["grading_balance"]?.value ?? 0
        )
    }

    public var detail: [ParamSliderSnapshot] {
        orderedSliders([
            "ai_denoise_amount",
            "sharpening_amount", "sharpening_radius", "sharpening_detail", "sharpening_masking",
            "luminance_noise", "luminance_detail", "luminance_contrast",
            "color_noise", "color_noise_detail", "color_noise_smoothness",
        ])
    }

    public var lensCorrections: [ParamSliderSnapshot] {
        orderedSliders([
            "lens_distortion", "lens_vignetting",
            "manual_distortion", "lens_vignette_amount", "lens_vignette_midpoint",
        ])
    }

    public var transform: [ParamSliderSnapshot] {
        orderedSliders([
            "transform_vertical", "transform_horizontal", "transform_rotate",
            "transform_aspect", "transform_scale", "transform_offset_x", "transform_offset_y",
        ])
    }

    public var effects: [ParamSliderSnapshot] {
        orderedSliders([
            "vignette_amount", "vignette_midpoint", "vignette_feather",
            "grain_amount", "grain_size", "grain_roughness",
        ])
    }

    public var calibration: [ParamSliderSnapshot] {
        orderedSliders([
            "shadow_tint",
            "red_primary_hue", "red_primary_saturation",
            "green_primary_hue", "green_primary_saturation",
            "blue_primary_hue", "blue_primary_saturation",
        ])
    }

    public var negative: [ParamSliderSnapshot] {
        orderedSliders([
            "negative_exposure", "negative_contrast", "negative_blacks", "negative_whites",
            "negative_shadows", "negative_highlights", "negative_temperature", "negative_tint",
            "negative_red", "negative_green", "negative_blue",
        ])
    }

    enum CodingKeys: String, CodingKey {
        case hasPhoto = "has_photo"
        case isRendered = "is_rendered"
        case treatment
        case whiteBalancePreset = "wb_preset"
        case profileName = "profile_name"
        case profileAmount = "profile_amount"
        case profiles
        case autoInEffect = "auto_in_effect"
        case autoRunning = "auto_running"
        case hdrEnabled = "hdr_enabled"
        case hdrLimit = "hdr_limit"
        case hdrMasterDue = "hdr_master_due"
        case sdrPreview = "sdr_preview"
        case hdrNote = "hdr_note"
        case sliders
        case curveRgb = "curve_rgb"
        case curveRed = "curve_red"
        case curveGreen = "curve_green"
        case curveBlue = "curve_blue"
        case pointColors = "point_colors"
        case grading
        case aiDenoiseEnabled = "ai_denoise_enabled"
        case aiDenoiseStatus = "ai_denoise_status"
        case aiDenoiseModelInstalled = "ai_denoise_model_installed"
        case lensProfileEnabled = "lens_profile"
        case lensCaEnabled = "lens_ca"
        case lensBuiltin = "lens_builtin"
        case defringePurple = "defringe_purple"
        case defringeGreen = "defringe_green"
        case uprightMode = "upright_mode"
        case uprightRunning = "upright_running"
        case constrainCrop = "constrain_crop"
        case vignetteStyle = "vignette_style"
        case vignetteRoundness = "vignette_roundness"
        case vignetteHighlights = "vignette_highlights"
        case negativeEnabled = "negative_enabled"
        case negativeFilmType = "negative_film"
        case panelSwitches = "panel_enabled"
        case vectorscopeShown = "vectorscope_shown"
        case curveHistogramShown = "curve_histogram_shown"
        case zoomOn = "zoom_on"
        case zoomLevel = "zoom_level"
        case zoomPan = "zoom_pan"
        case zoomLabel = "zoom_label"
        case canUndo = "can_undo"
        case canRedo = "can_redo"
    }
}

public struct PresetItemSnapshot: Codable, Equatable, Sendable, Identifiable {
    public let id: String
    public let name: String
    public let group: String
    public let favorite: Bool
    public let compatible: Bool
    public let selected: Bool
}

public struct LookItemSnapshot: Codable, Equatable, Sendable, Identifiable {
    public var id: String { key }
    public let key: String
    public let name: String
    public let group: String
    public let profileIndex: Int?
    public let selected: Bool

    enum CodingKeys: String, CodingKey {
        case key
        case name = "title"
        case group = "section"
        case profileIndex = "profile_index"
        case selected
    }
}

public struct SnapshotItemSnapshot: Codable, Equatable, Sendable, Identifiable {
    public let id: Int64
    public let name: String
}

public struct HistoryItemSnapshot: Codable, Equatable, Sendable, Identifiable {
    public var id: Int { index }
    public let index: Int
    public let name: String
    public let value: String
    public let current: Bool
}

public struct DevelopSidebarSnapshot: Codable, Equatable, Sendable {
    public let activeTab: String
    public let presetFilter: String
    public let lookFilter: String
    public let presets: [PresetItemSnapshot]
    public let looks: [LookItemSnapshot]
    public let snapshots: [SnapshotItemSnapshot]
    public let history: [HistoryItemSnapshot]

    enum CodingKeys: String, CodingKey {
        case activeTab = "active_tab"
        case presetFilter = "preset_filter"
        case lookFilter = "look_filter"
        case presets
        case looks
        case snapshots
        case history
    }
}

// MARK: - POD Histogram Snapshot

public struct HistogramSnapshot: Equatable, Sendable {
    public let r: [UInt32]
    public let g: [UInt32]
    public let b: [UInt32]
    public let luma: [UInt32]
    public let hdrR: [UInt32]
    public let hdrG: [UInt32]
    public let hdrB: [UInt32]
    public let hdrLuma: [UInt32]
    public let hdrBins: Int
    public let hdrStops: Float
    public let hdrHeadroomStops: Float
    public let hdrActive: Bool
    public let shadowClip: Bool
    public let highlightClip: Bool
    public let revision: UInt64

    public static let empty = HistogramSnapshot(
        r: Array(repeating: 0, count: 256),
        g: Array(repeating: 0, count: 256),
        b: Array(repeating: 0, count: 256),
        luma: Array(repeating: 0, count: 256),
        hdrR: [],
        hdrG: [],
        hdrB: [],
        hdrLuma: [],
        hdrBins: 0,
        hdrStops: 0,
        hdrHeadroomStops: 0,
        hdrActive: false,
        shadowClip: false,
        highlightClip: false,
        revision: 0
    )

    public init(
        r: [UInt32],
        g: [UInt32],
        b: [UInt32],
        luma: [UInt32],
        hdrR: [UInt32],
        hdrG: [UInt32],
        hdrB: [UInt32],
        hdrLuma: [UInt32],
        hdrBins: Int,
        hdrStops: Float,
        hdrHeadroomStops: Float,
        hdrActive: Bool,
        shadowClip: Bool,
        highlightClip: Bool,
        revision: UInt64
    ) {
        self.r = r
        self.g = g
        self.b = b
        self.luma = luma
        self.hdrR = hdrR
        self.hdrG = hdrG
        self.hdrB = hdrB
        self.hdrLuma = hdrLuma
        self.hdrBins = hdrBins
        self.hdrStops = hdrStops
        self.hdrHeadroomStops = hdrHeadroomStops
        self.hdrActive = hdrActive
        self.shadowClip = shadowClip
        self.highlightClip = highlightClip
        self.revision = revision
    }

    public init(ffi raw: RmHistogramData) {
        var copy = raw
        let read256: (UnsafeRawPointer) -> [UInt32] = { ptr in
            let typed = ptr.bindMemory(to: UInt32.self, capacity: 256)
            return Array(UnsafeBufferPointer(start: typed, count: 256))
        }
        self.r = withUnsafeBytes(of: &copy.r) { read256($0.baseAddress!) }
        self.g = withUnsafeBytes(of: &copy.g) { read256($0.baseAddress!) }
        self.b = withUnsafeBytes(of: &copy.b) { read256($0.baseAddress!) }
        self.luma = withUnsafeBytes(of: &copy.luma) { read256($0.baseAddress!) }
        let bins = min(256, Int(raw.hdr_bins))
        if raw.hdr_active && bins > 0 {
            self.hdrR = Array(withUnsafeBytes(of: &copy.hdr_r) { read256($0.baseAddress!) }.prefix(bins))
            self.hdrG = Array(withUnsafeBytes(of: &copy.hdr_g) { read256($0.baseAddress!) }.prefix(bins))
            self.hdrB = Array(withUnsafeBytes(of: &copy.hdr_b) { read256($0.baseAddress!) }.prefix(bins))
            self.hdrLuma = Array(withUnsafeBytes(of: &copy.hdr_luma) { read256($0.baseAddress!) }.prefix(bins))
        } else {
            self.hdrR = []
            self.hdrG = []
            self.hdrB = []
            self.hdrLuma = []
        }
        self.hdrBins = bins
        self.hdrStops = raw.hdr_stops
        self.hdrHeadroomStops = raw.hdr_headroom_stops
        self.hdrActive = raw.hdr_active
        self.shadowClip = raw.shadow_clip
        self.highlightClip = raw.highlight_clip
        self.revision = raw.revision
    }
}

// MARK: - Host Dialogs & Menus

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
    public static let scopes = DirtyFlags(rawValue: 1 << 9)
    public static let librarySidebar = DirtyFlags(rawValue: 1 << 10)
    public static let developPanels = DirtyFlags(rawValue: 1 << 11)
}
