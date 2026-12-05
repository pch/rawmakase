import AppKit
import RawmakaseCore
import SwiftUI

/// Observable state model driving the Develop Adjustments Panel and Scope Card.
@MainActor
@Observable
public final class DevelopInspectorModel {
    public var inspector: DevelopInspectorSnapshot?
    public var histogram: HistogramSnapshot = .empty
    public var curveHistogram: HistogramSnapshot = .empty
    public var vectorscopeImage: CGImage? = nil

    // Scope visibility matching `egui`'s `scope_cards` (`workspace.rs:2480-2563`):
    // right-click context menu toggles Histogram and Vectorscope (no disclosure
    // header on Vectorscope).
    public var histogramShown: Bool = true
    public var vectorscopeExpanded: Bool = false

    // Expanded state per adjustment section (exposed so tests & ScreenshotTests
    // can deterministically expand specific panels like Tone Curve or Color Mixer).
    public var basicExpanded: Bool = true
    public var toneCurveExpanded: Bool = false
    public var colorMixerExpanded: Bool = false
    public var pointColorExpanded: Bool = false
    public var colorGradingExpanded: Bool = false
    public var detailExpanded: Bool = false
    public var lensExpanded: Bool = false
    public var transformExpanded: Bool = false
    public var effectsExpanded: Bool = false
    public var calibrationExpanded: Bool = false
    public var negativeExpanded: Bool = false

    public init() {}
}

/// Native Develop Adjustments Panel (`adjustments`, immediately left of the
/// 36 pt right icon rail) matching `src/app/shell/workspace.rs:2480-2599`:
/// - Pinned top Scope card (`Tone.well` rounded card): Histogram + optional
///   Vectorscope stacked inside the same card with right-click context menu
///   (`Show Histogram` / `Show Vectorscope`).
/// - Scrollable 11 adjustment panels using native macOS controls (segmented
///   `Picker`, menu `Picker`, `.bordered`/`.borderedProminent` buttons, native
///   switches/checkboxes) plus specialized photography widgets (Histogram,
///   Vectorscope, Tone Curve, Color Grading wheels, bipolar Develop sliders).
/// - NO bottom `Undo / Redo / Reset` footer (those live in the Develop Photo
///   Toolbar directly below the photo, 1:1 with `egui`).
struct DevelopInspectorView: View {
    let runtime: AppRuntime
    @Bindable var model: DevelopInspectorModel

    @State private var curveChannel: String = "rgb"
    @State private var mixerTab: String = "hue" // "hue", "sat", "lum"
    @State private var activeSwatchIndex: Int = 0
    @State private var gradingTab: String = "shadows" // "shadows", "midtones", "highlights", "global"

    private static let bandColors: [Color] = [
        Color(red: 0.90, green: 0.28, blue: 0.28), // Red
        Color(red: 0.94, green: 0.56, blue: 0.24), // Orange
        Color(red: 0.92, green: 0.82, blue: 0.26), // Yellow
        Color(red: 0.36, green: 0.78, blue: 0.36), // Green
        Color(red: 0.28, green: 0.78, blue: 0.80), // Aqua
        Color(red: 0.30, green: 0.54, blue: 0.94), // Blue
        Color(red: 0.62, green: 0.38, blue: 0.88), // Purple
        Color(red: 0.88, green: 0.36, blue: 0.72), // Magenta
    ]

    var body: some View {
        let insp = model.inspector
        VStack(spacing: 0) {
            // Pinned Scope Card (`Tone.well` rounded card, `workspace.rs:2480-2563`)
            scopeCard(insp)
                .padding(.horizontal, 10)
                .padding(.top, 8)
                .padding(.bottom, 6)

            // Scrollable Adjustment Sections
            ScrollView(.vertical, showsIndicators: true) {
                VStack(spacing: 8) {
                    if let insp {
                        basicCard(insp)
                        toneCurveCard(insp)
                        colorMixerCard(insp)
                        pointColorCard(insp)
                        colorGradingCard(insp)
                        detailCard(insp)
                        lensCorrectionsCard(insp)
                        transformCard(insp)
                        effectsCard(insp)
                        calibrationCard(insp)
                        negativeCard(insp)
                    } else {
                        Text("Open a photograph to edit")
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                            .padding(.top, 40)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
            }
        }
        .background(DesignTokens.color(DesignTokens.Tone.window))
        .onChange(of: model.toneCurveExpanded) { _, shown in
            runtime.dispatchCommand(["type": "set_curve_histogram_shown", "shown": shown])
        }
    }

    // MARK: - Pinned Scope Card (Histogram + Optional Vectorscope)

    @ViewBuilder
    private func scopeCard(_ insp: DevelopInspectorSnapshot?) -> some View {
        if !model.histogramShown && !model.vectorscopeExpanded {
            // Empty band when both scopes are hidden (`workspace.rs:2550-2563`)
            Color.clear
                .frame(maxWidth: .infinity)
                .frame(height: 26)
                .contentShape(Rectangle())
                .help("Right-click to show the histogram or vectorscope")
                .contextMenu { scopeMenuItems }
                .accessibilityIdentifier("develop.scopes.hiddenBand")
        } else {
            VStack(spacing: 12) {
                if model.histogramShown {
                    HistogramView(
                        histogram: model.histogram,
                        hdrEnabled: insp?.hdrEnabled ?? false,
                        sdrPreview: insp?.sdrPreview ?? false
                    )
                }

                if model.vectorscopeExpanded {
                    ZStack {
                        DesignTokens.color(DesignTokens.Tone.well)
                        if let cg = model.vectorscopeImage {
                            Image(decorative: cg, scale: 1.0)
                                .interpolation(.high)
                                .resizable()
                                .aspectRatio(1, contentMode: .fit)
                                .padding(4)
                        } else {
                            Text("Measuring scope…")
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                        }
                    }
                    .frame(height: 156)
                    .accessibilityIdentifier("develop.vectorscope.canvas")
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(
                RoundedRectangle(cornerRadius: DesignTokens.Radius.card)
                    .fill(DesignTokens.color(DesignTokens.Tone.well))
            )
            .contextMenu { scopeMenuItems }
            .accessibilityIdentifier("develop.scopes.card")
        }
    }

    @ViewBuilder
    private var scopeMenuItems: some View {
        Button {
            model.histogramShown.toggle()
        } label: {
            if model.histogramShown {
                Label("Show Histogram", systemImage: "checkmark")
            } else {
                Text("Show Histogram")
            }
        }
        Button {
            model.vectorscopeExpanded.toggle()
            runtime.dispatchCommand([
                "type": "set_vectorscope_shown",
                "shown": model.vectorscopeExpanded,
            ])
        } label: {
            if model.vectorscopeExpanded {
                Label("Show Vectorscope", systemImage: "checkmark")
            } else {
                Text("Show Vectorscope")
            }
        }
    }

    // MARK: - 1. Basic Panel

    private func basicCard(_ insp: DevelopInspectorSnapshot) -> some View {
        CollapsibleInspectorCard(
            title: "Basic",
            panelKey: "basic",
            panelEnabled: nil,
            expanded: $model.basicExpanded,
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": "basic"])
            }
        ) {
            // Treatment: native segmented control (Color | B&W)
            HStack(spacing: 8) {
                Text("Treatment")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                Spacer()
                Picker("Treatment", selection: Binding(
                    get: { insp.treatment },
                    set: { next in
                        runtime.dispatchCommand(["type": "set_treatment", "treatment": next])
                    }
                )) {
                    Text("Color").tag("color")
                    Text("B&W").tag("bw")
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)
                .frame(width: 128)
            }

            // Camera Profile native pop-up menu
            HStack(spacing: 8) {
                Text("Profile")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                Spacer()
                Menu(insp.profileName.isEmpty ? "Default" : insp.profileName) {
                    ForEach(insp.profiles) { prof in
                        Button {
                            var payload: [String: Any] = ["type": "set_profile"]
                            if let idx = prof.index { payload["index"] = idx }
                            runtime.dispatchCommand(payload)
                        } label: {
                            if prof.selected {
                                Label(prof.name, systemImage: "checkmark")
                            } else {
                                Text(prof.name)
                            }
                        }
                    }
                }
                .controlSize(.small)
                .frame(maxWidth: 180, alignment: .trailing)
                .accessibilityIdentifier("develop.basic.profile")
            }

            // HDR Toggle + Preview for SDR + Auto
            HStack(spacing: 6) {
                Toggle(isOn: Binding(
                    get: { insp.hdrEnabled },
                    set: { on in
                        runtime.dispatchCommand(["type": "set_hdr_enabled", "enabled": on])
                    }
                )) {
                    Label("HDR", systemImage: "sun.max.fill")
                }
                .toggleStyle(.button)
                .controlSize(.small)
                .accessibilityIdentifier("develop.basic.hdr")

                if insp.hdrEnabled {
                    Toggle("SDR", isOn: Binding(
                        get: { insp.sdrPreview },
                        set: { runtime.setSdrPreview($0) }
                    ))
                    .toggleStyle(.checkbox)
                    .controlSize(.small)
                    .help("Preview for SDR display")
                    .accessibilityIdentifier("develop.basic.sdrPreview")
                }

                Spacer()

                if insp.autoInEffect {
                    Button(insp.autoRunning ? "Auto…" : "Auto") {
                        runtime.dispatchCommand(["type": "auto_tone"])
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .disabled(insp.autoRunning)
                    .accessibilityIdentifier("develop.basic.auto")
                } else {
                    Button(insp.autoRunning ? "Auto…" : "Auto") {
                        runtime.dispatchCommand(["type": "auto_tone"])
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(insp.autoRunning)
                    .accessibilityIdentifier("develop.basic.auto")
                }
            }

            if insp.hdrEnabled && !insp.hdrNote.isEmpty {
                Text(insp.hdrNote)
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Divider()

            // White Balance Preset native pop-up menu
            HStack(spacing: 8) {
                Text("WB")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                Spacer()
                Picker("WB", selection: Binding(
                    get: { insp.whiteBalancePreset },
                    set: { preset in
                        runtime.dispatchCommand(["type": "set_white_balance_preset", "preset": preset])
                    }
                )) {
                    ForEach(insp.whiteBalancePresets, id: \.self) { preset in
                        Text(preset).tag(preset)
                    }
                }
                .pickerStyle(.menu)
                .labelsHidden()
                .controlSize(.small)
                .frame(maxWidth: 160)
                .accessibilityIdentifier("develop.basic.wbPreset")
            }

            // Basic sliders grouped cleanly by White Balance / Tone / Presence
            ForEach(Array(insp.basic.enumerated()), id: \.element.id) { idx, spec in
                if spec.id == "exposure" {
                    groupSubheading("TONE")
                } else if spec.id == "texture" {
                    groupSubheading("PRESENCE")
                }
                StudioDevelopSlider(
                    runtime: runtime,
                    spec: spec,
                    gestureSlot: UInt64(100 + idx)
                )
            }
        }
    }

    // MARK: - 2. Tone Curve

    private func toneCurveCard(_ insp: DevelopInspectorSnapshot) -> some View {
        let activePts = insp.toneCurve.channels.first(where: { $0.channel == curveChannel })?.points ?? []
        return CollapsibleInspectorCard(
            title: "Tone Curve",
            panelKey: "tone_curve",
            panelEnabled: insp.panelSwitches["tone_curve"] ?? true,
            expanded: $model.toneCurveExpanded,
            onTogglePanel: { on in
                runtime.dispatchCommand(["type": "set_panel_enabled", "panel": "tone_curve", "enabled": on])
            },
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": "tone_curve"])
            }
        ) {
            HStack(spacing: 6) {
                Picker("Channel", selection: $curveChannel) {
                    Text("RGB").tag("rgb")
                    Text("Red").tag("r")
                    Text("Green").tag("g")
                    Text("Blue").tag("b")
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)

                Button("Linear") {
                    runtime.dispatchCommand([
                        "type": "set_tone_curve_points",
                        "channel": curveChannel,
                        "points": [[Float(0), Float(0)], [Float(1), Float(1)]],
                    ])
                }
                .buttonStyle(.borderless)
                .controlSize(.small)
            }

            ToneCurveCanvas(
                runtime: runtime,
                channel: curveChannel,
                points: activePts,
                inputHistogram: model.curveHistogram,
                gestureSlot: 300
            )

            groupSubheading("PARAMETRIC")
            ForEach(Array(insp.toneCurve.parametric.enumerated()), id: \.element.id) { idx, spec in
                StudioDevelopSlider(runtime: runtime, spec: spec, gestureSlot: UInt64(310 + idx))
            }
        }
    }

    // MARK: - 3. Color Mixer / B&W Mixer

    private func colorMixerCard(_ insp: DevelopInspectorSnapshot) -> some View {
        let isBw = (insp.treatment == "bw")
        let panelKey = isBw ? "black_white_mix" : "color_mixer"
        return CollapsibleInspectorCard(
            title: isBw ? "B&W Mixer" : "Color Mixer",
            panelKey: panelKey,
            panelEnabled: insp.panelSwitches[panelKey] ?? true,
            expanded: $model.colorMixerExpanded,
            onTogglePanel: { on in
                runtime.dispatchCommand(["type": "set_panel_enabled", "panel": panelKey, "enabled": on])
            },
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": panelKey])
            }
        ) {
            if isBw {
                HStack {
                    Text("8-Channel Monochrome Mix")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button("Auto") {
                        runtime.dispatchCommand(["type": "auto_black_white_mix"])
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
                ForEach(insp.hslBands) { band in
                    let paramName = "band\(band.index + 1).gray"
                    StudioValueSlider(
                        label: band.name,
                        value: band.gray,
                        range: -100...100,
                        defaultValue: 0,
                        tint: Self.bandColors[band.index % Self.bandColors.count],
                        accessibilityId: "develop.bw.\(band.name.lowercased())",
                        onDrag: { val in
                            runtime.hostState.pointerDown = true
                            runtime.updateDevelopGesture(id: UInt64(450 + band.index), name: paramName, value: val)
                        },
                        onEnd: {
                            runtime.hostState.pointerDown = false
                            runtime.endDevelopGesture(id: UInt64(450 + band.index))
                        },
                        onReset: {
                            runtime.dispatchCommand(["type": "reset_param", "name": paramName])
                        }
                    )
                }
            } else {
                Picker("Channel", selection: $mixerTab) {
                    Text("Hue").tag("hue")
                    Text("Saturation").tag("sat")
                    Text("Luminance").tag("lum")
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)

                ForEach(insp.hslBands) { band in
                    let current: Float = switch mixerTab {
                    case "sat": band.saturation
                    case "lum": band.luminance
                    default: band.hue
                    }
                    let paramName = "band\(band.index + 1).\(mixerTab)"
                    StudioValueSlider(
                        label: band.name,
                        value: current,
                        range: -100...100,
                        defaultValue: 0,
                        tint: Self.bandColors[band.index % Self.bandColors.count],
                        accessibilityId: "develop.hsl.\(mixerTab).\(band.name.lowercased())",
                        onDrag: { val in
                            runtime.hostState.pointerDown = true
                            runtime.updateDevelopGesture(id: UInt64(400 + band.index), name: paramName, value: val)
                        },
                        onEnd: {
                            runtime.hostState.pointerDown = false
                            runtime.endDevelopGesture(id: UInt64(400 + band.index))
                        },
                        onReset: {
                            runtime.dispatchCommand(["type": "reset_param", "name": paramName])
                        }
                    )
                }
            }
        }
    }

    // MARK: - 4. Point Color

    private func pointColorCard(_ insp: DevelopInspectorSnapshot) -> some View {
        let pc = insp.pointColor
        let safeIdx = min(activeSwatchIndex, max(pc.swatches.count - 1, 0))
        let swatch = pc.swatches.indices.contains(safeIdx) ? pc.swatches[safeIdx] : nil

        // Point Color shares `Panel::ColorMixer` switch in `rawmakase-model`.
        return CollapsibleInspectorCard(
            title: "Point Color",
            panelKey: "point_color",
            panelEnabled: insp.panelSwitches["color_mixer"] ?? true,
            expanded: $model.pointColorExpanded,
            onTogglePanel: { on in
                runtime.dispatchCommand(["type": "set_panel_enabled", "panel": "point_color", "enabled": on])
            },
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": "point_color"])
            }
        ) {
            HStack(spacing: 6) {
                ForEach(pc.swatches) { sw in
                    let hueNorm = Double(sw.srcHue / 6.0).truncatingRemainder(dividingBy: 1.0)
                    Button {
                        activeSwatchIndex = sw.index
                    } label: {
                        Circle()
                            .fill(Color(hue: max(0, hueNorm), saturation: max(0.3, Double(sw.srcSat)), brightness: max(0.35, Double(sw.srcLum))))
                            .frame(width: 20, height: 20)
                            .overlay(
                                Circle()
                                    .stroke(
                                        safeIdx == sw.index ? Color.white : DesignTokens.color(DesignTokens.Tone.outlineStrong),
                                        lineWidth: safeIdx == sw.index ? 2 : 1
                                    )
                            )
                    }
                    .buttonStyle(.plain)
                }

                if pc.swatches.count < 8 {
                    Button {
                        runtime.dispatchCommand(["type": "add_point_color_swatch"])
                        activeSwatchIndex = pc.swatches.count
                    } label: {
                        Image(systemName: "plus.circle")
                    }
                    .buttonStyle(.borderless)
                    .controlSize(.small)
                    .help("Add Swatch")
                }

                Spacer()

                if let sw = swatch {
                    Button {
                        runtime.dispatchCommand(["type": "delete_point_color_swatch", "index": sw.index])
                    } label: {
                        Image(systemName: "trash")
                    }
                    .buttonStyle(.borderless)
                    .controlSize(.small)
                    .help("Remove Swatch")
                }
            }

            if let sw = swatch {
                StudioValueSlider(
                    label: "Hue Shift",
                    value: sw.hueShift * 100,
                    range: -100...100,
                    defaultValue: 0,
                    accessibilityId: "develop.pointColor.hueShift",
                    onDrag: { val in
                        runtime.hostState.pointerDown = true
                        runtime.dispatchCommand([
                            "type": "update_point_color_swatch",
                            "index": sw.index,
                            "shift": [val / 100.0, sw.satShift, sw.lumShift],
                            "gesture_id": UInt64(500),
                        ])
                    },
                    onEnd: {
                        runtime.hostState.pointerDown = false
                        runtime.endDevelopGesture(id: 500)
                    },
                    onReset: {
                        runtime.dispatchCommand([
                            "type": "update_point_color_swatch",
                            "index": sw.index,
                            "shift": [Float(0), sw.satShift, sw.lumShift],
                        ])
                    }
                )
                StudioValueSlider(
                    label: "Saturation Shift",
                    value: sw.satShift * 100,
                    range: -100...100,
                    defaultValue: 0,
                    accessibilityId: "develop.pointColor.satShift",
                    onDrag: { val in
                        runtime.hostState.pointerDown = true
                        runtime.dispatchCommand([
                            "type": "update_point_color_swatch",
                            "index": sw.index,
                            "shift": [sw.hueShift, val / 100.0, sw.lumShift],
                            "gesture_id": UInt64(501),
                        ])
                    },
                    onEnd: {
                        runtime.hostState.pointerDown = false
                        runtime.endDevelopGesture(id: 501)
                    },
                    onReset: {
                        runtime.dispatchCommand([
                            "type": "update_point_color_swatch",
                            "index": sw.index,
                            "shift": [sw.hueShift, Float(0), sw.lumShift],
                        ])
                    }
                )
                StudioValueSlider(
                    label: "Luminance Shift",
                    value: sw.lumShift * 100,
                    range: -100...100,
                    defaultValue: 0,
                    accessibilityId: "develop.pointColor.lumShift",
                    onDrag: { val in
                        runtime.hostState.pointerDown = true
                        runtime.dispatchCommand([
                            "type": "update_point_color_swatch",
                            "index": sw.index,
                            "shift": [sw.hueShift, sw.satShift, val / 100.0],
                            "gesture_id": UInt64(502),
                        ])
                    },
                    onEnd: {
                        runtime.hostState.pointerDown = false
                        runtime.endDevelopGesture(id: 502)
                    },
                    onReset: {
                        runtime.dispatchCommand([
                            "type": "update_point_color_swatch",
                            "index": sw.index,
                            "shift": [sw.hueShift, sw.satShift, Float(0)],
                        ])
                    }
                )
                StudioValueSlider(
                    label: "Range",
                    value: sw.range * 100,
                    range: 0...100,
                    defaultValue: 50,
                    signed: false,
                    accessibilityId: "develop.pointColor.range",
                    onDrag: { val in
                        runtime.hostState.pointerDown = true
                        runtime.dispatchCommand([
                            "type": "update_point_color_swatch",
                            "index": sw.index,
                            "range": val / 100.0,
                            "gesture_id": UInt64(503),
                        ])
                    },
                    onEnd: {
                        runtime.hostState.pointerDown = false
                        runtime.endDevelopGesture(id: 503)
                    },
                    onReset: {
                        runtime.dispatchCommand([
                            "type": "update_point_color_swatch",
                            "index": sw.index,
                            "range": Float(0.5),
                        ])
                    }
                )

                Toggle("Visualize Range", isOn: Binding(
                    get: { pc.visualizeRange },
                    set: { on in
                        var payload: [String: Any] = ["type": "set_point_color_visualize"]
                        if on { payload["index"] = sw.index }
                        runtime.dispatchCommand(payload)
                    }
                ))
                .toggleStyle(.checkbox)
                .controlSize(.small)
            } else {
                Text("Add a swatch to target a specific color")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
            }
        }
    }

    // MARK: - 5. Color Grading

    private func colorGradingCard(_ insp: DevelopInspectorSnapshot) -> some View {
        let cg = insp.colorGrading
        let activeWheel: GradingWheelSnapshot = switch gradingTab {
        case "midtones": cg.midtones
        case "highlights": cg.highlights
        case "global": cg.global
        default: cg.shadows
        }

        return CollapsibleInspectorCard(
            title: "Color Grading",
            panelKey: "color_grading",
            panelEnabled: insp.panelSwitches["color_grading"] ?? true,
            expanded: $model.colorGradingExpanded,
            onTogglePanel: { on in
                runtime.dispatchCommand(["type": "set_panel_enabled", "panel": "color_grading", "enabled": on])
            },
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": "color_grading"])
            }
        ) {
            Picker("Region", selection: $gradingTab) {
                Text("Shadows").tag("shadows")
                Text("Midtones").tag("midtones")
                Text("Highlights").tag("highlights")
                Text("Global").tag("global")
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .controlSize(.small)

            ColorWheelControl(
                runtime: runtime,
                title: gradingTab.capitalized,
                wheel: activeWheel,
                gestureSlot: 600
            )

            StudioValueSlider(
                label: "Blending",
                value: cg.blending,
                range: 0...100,
                defaultValue: 50,
                signed: false,
                accessibilityId: "develop.grading.blending",
                onDrag: { val in
                    runtime.hostState.pointerDown = true
                    runtime.updateDevelopGesture(id: 620, name: "grading_blending", value: val)
                },
                onEnd: {
                    runtime.hostState.pointerDown = false
                    runtime.endDevelopGesture(id: 620)
                },
                onReset: {
                    runtime.dispatchCommand(["type": "reset_param", "name": "grading_blending"])
                }
            )
            StudioValueSlider(
                label: "Balance",
                value: cg.balance,
                range: -100...100,
                defaultValue: 0,
                accessibilityId: "develop.grading.balance",
                onDrag: { val in
                    runtime.hostState.pointerDown = true
                    runtime.updateDevelopGesture(id: 621, name: "grading_balance", value: val)
                },
                onEnd: {
                    runtime.hostState.pointerDown = false
                    runtime.endDevelopGesture(id: 621)
                },
                onReset: {
                    runtime.dispatchCommand(["type": "reset_param", "name": "grading_balance"])
                }
            )
        }
    }

    // MARK: - 6. Detail (+ AI Denoise)

    private func detailCard(_ insp: DevelopInspectorSnapshot) -> some View {
        CollapsibleInspectorCard(
            title: "Detail",
            panelKey: "detail",
            panelEnabled: insp.panelSwitches["detail"] ?? true,
            expanded: $model.detailExpanded,
            onTogglePanel: { on in
                runtime.dispatchCommand(["type": "set_panel_enabled", "panel": "detail", "enabled": on])
            },
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": "detail"])
            }
        ) {
            HStack {
                Toggle("AI Denoise", isOn: Binding(
                    get: { insp.aiDenoiseEnabled },
                    set: { on in
                        runtime.dispatchCommand(["type": "set_ai_denoise_enabled", "enabled": on])
                    }
                ))
                .toggleStyle(.checkbox)
                .controlSize(.small)
                Spacer()
                Text(insp.aiDenoiseStatus)
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
            }

            ForEach(Array(insp.detail.enumerated()), id: \.element.id) { idx, spec in
                if spec.id == "sharpening_amount" {
                    groupSubheading("SHARPENING")
                } else if spec.id == "luminance_noise" {
                    groupSubheading("NOISE REDUCTION")
                }
                StudioDevelopSlider(runtime: runtime, spec: spec, gestureSlot: UInt64(700 + idx))
            }
        }
    }

    // MARK: - 7. Lens Corrections

    private func lensCorrectionsCard(_ insp: DevelopInspectorSnapshot) -> some View {
        CollapsibleInspectorCard(
            title: "Lens Corrections",
            panelKey: "lens_corrections",
            panelEnabled: insp.panelSwitches["lens_corrections"] ?? true,
            expanded: $model.lensExpanded,
            onTogglePanel: { on in
                runtime.dispatchCommand(["type": "set_panel_enabled", "panel": "lens_corrections", "enabled": on])
            },
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": "lens_corrections"])
            }
        ) {
            Toggle("Enable Profile Corrections", isOn: Binding(
                get: { insp.lensProfileEnabled },
                set: { on in
                    runtime.dispatchCommand(["type": "set_lens_toggle", "field": "profile", "enabled": on])
                }
            ))
            .toggleStyle(.checkbox)
            .controlSize(.small)

            Toggle("Remove Chromatic Aberration", isOn: Binding(
                get: { insp.lensCaEnabled },
                set: { on in
                    runtime.dispatchCommand(["type": "set_lens_toggle", "field": "ca", "enabled": on])
                }
            ))
            .toggleStyle(.checkbox)
            .controlSize(.small)

            ForEach(Array(insp.lensCorrections.enumerated()), id: \.element.id) { idx, spec in
                StudioDevelopSlider(runtime: runtime, spec: spec, gestureSlot: UInt64(800 + idx))
            }
        }
    }

    // MARK: - 8. Transform (+ Upright)

    private func transformCard(_ insp: DevelopInspectorSnapshot) -> some View {
        CollapsibleInspectorCard(
            title: "Transform",
            panelKey: "transform",
            panelEnabled: insp.panelSwitches["transform"] ?? true,
            expanded: $model.transformExpanded,
            onTogglePanel: { on in
                runtime.dispatchCommand(["type": "set_panel_enabled", "panel": "transform", "enabled": on])
            },
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": "transform"])
            }
        ) {
            groupSubheading("UPRIGHT")
            Picker("Upright", selection: Binding(
                get: { insp.uprightMode },
                set: { mode in
                    runtime.dispatchCommand(["type": "set_upright_mode", "mode": mode])
                }
            )) {
                Text("Off").tag("off")
                Text("Auto").tag("auto")
                Text("Level").tag("level")
                Text("Vert").tag("vertical")
                Text("Full").tag("full")
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .controlSize(.small)

            Toggle("Constrain Crop", isOn: Binding(
                get: { insp.constrainCrop },
                set: { on in
                    runtime.dispatchCommand(["type": "set_constrain_crop", "enabled": on])
                }
            ))
            .toggleStyle(.checkbox)
            .controlSize(.small)

            ForEach(Array(insp.transform.enumerated()), id: \.element.id) { idx, spec in
                StudioDevelopSlider(runtime: runtime, spec: spec, gestureSlot: UInt64(900 + idx))
            }
        }
    }

    // MARK: - 9. Effects

    private func effectsCard(_ insp: DevelopInspectorSnapshot) -> some View {
        CollapsibleInspectorCard(
            title: "Effects",
            panelKey: "effects",
            panelEnabled: insp.panelSwitches["effects"] ?? true,
            expanded: $model.effectsExpanded,
            onTogglePanel: { on in
                runtime.dispatchCommand(["type": "set_panel_enabled", "panel": "effects", "enabled": on])
            },
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": "effects"])
            }
        ) {
            HStack(spacing: 8) {
                Text("Style")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                Spacer()
                Picker("Style", selection: Binding(
                    get: { insp.vignetteStyle },
                    set: { st in
                        runtime.dispatchCommand(["type": "set_vignette_style", "style": st])
                    }
                )) {
                    Text("Highlight").tag("highlight_priority")
                    Text("Color").tag("color_priority")
                    Text("Overlay").tag("paint_overlay")
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)
                .frame(width: 196)
            }

            ForEach(Array(insp.effects.enumerated()), id: \.element.id) { idx, spec in
                if spec.id == "grain_amount" {
                    groupSubheading("GRAIN")
                }
                StudioDevelopSlider(runtime: runtime, spec: spec, gestureSlot: UInt64(1000 + idx))
            }
        }
    }

    // MARK: - 10. Calibration

    private func calibrationCard(_ insp: DevelopInspectorSnapshot) -> some View {
        CollapsibleInspectorCard(
            title: "Calibration",
            panelKey: "calibration",
            panelEnabled: insp.panelSwitches["calibration"] ?? true,
            expanded: $model.calibrationExpanded,
            onTogglePanel: { on in
                runtime.dispatchCommand(["type": "set_panel_enabled", "panel": "calibration", "enabled": on])
            },
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": "calibration"])
            }
        ) {
            ForEach(Array(insp.calibration.enumerated()), id: \.element.id) { idx, spec in
                StudioDevelopSlider(runtime: runtime, spec: spec, gestureSlot: UInt64(1100 + idx))
            }
        }
    }

    // MARK: - 11. Negative

    private func negativeCard(_ insp: DevelopInspectorSnapshot) -> some View {
        CollapsibleInspectorCard(
            title: "Negative",
            panelKey: "negative",
            panelEnabled: insp.negativeEnabled,
            expanded: $model.negativeExpanded,
            onTogglePanel: { on in
                runtime.dispatchCommand(["type": "set_negative_enabled", "enabled": on])
            },
            onResetPanel: {
                runtime.dispatchCommand(["type": "reset_panel", "panel": "negative"])
            }
        ) {
            HStack(spacing: 8) {
                Picker("Film", selection: Binding(
                    get: { insp.negativeFilmType },
                    set: { film in
                        runtime.dispatchCommand([
                            "type": "set_negative_enabled",
                            "enabled": true,
                            "film": film,
                        ])
                    }
                )) {
                    Text("Color Film").tag("color")
                    Text("B&W Film").tag("bw")
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)

                Button("Auto") {
                    runtime.dispatchCommand(["type": "auto_negative"])
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }

            ForEach(Array(insp.negative.enumerated()), id: \.element.id) { idx, spec in
                StudioDevelopSlider(runtime: runtime, spec: spec, gestureSlot: UInt64(1200 + idx))
            }
        }
    }

    // MARK: - Helpers

    private func groupSubheading(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 9, weight: .semibold))
            .foregroundStyle(.secondary)
            .padding(.top, 2)
    }
}
