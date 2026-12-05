import AppKit
import RawmakaseCore
import SwiftUI

/// Observable state model driving the full Develop Inspector and Scopes.
@MainActor
@Observable
public final class DevelopInspectorModel {
    public var inspector: DevelopInspectorSnapshot?
    public var histogram: HistogramSnapshot = .empty
    public var curveHistogram: HistogramSnapshot = .empty
    public var vectorscopeImage: CGImage? = nil

    // Expanded state per inspector card (exposed so tests & ScreenshotTests can
    // deterministically expand specific panels like Tone Curve or Color Mixer).
    public var vectorscopeExpanded: Bool = false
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

/// Complete scrollable native Develop Inspector hosting:
/// Histogram & collapsible Vectorscope, Basic, Tone Curve (parametric + point
/// curve), Color Mixer / B&W Mixer, Point Color, Color Grading (3-way wheels),
/// Detail (+ AI Denoise), Lens Corrections, Transform (+ Upright), Effects,
/// Calibration, Negative, and the pinned Undo / Redo / Reset All action bar.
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
            // Fixed Histogram & collapsible Vectorscope at top of inspector
            VStack(spacing: 6) {
                HistogramView(
                    histogram: model.histogram,
                    hdrEnabled: insp?.hdrEnabled ?? false,
                    sdrPreview: insp?.sdrPreview ?? false
                )

                // Collapsible Vectorscope
                VStack(spacing: 0) {
                    Button {
                        model.vectorscopeExpanded.toggle()
                        runtime.dispatchCommand([
                            "type": "set_vectorscope_shown",
                            "shown": model.vectorscopeExpanded,
                        ])
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: model.vectorscopeExpanded ? "chevron.down" : "chevron.right")
                                .font(.system(size: 8, weight: .bold))
                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                            Text("Vectorscope")
                                .font(.system(size: 11, weight: .medium))
                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.soft))
                            Spacer()
                            Text("Rec. 709")
                                .font(.system(size: 9))
                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))
                        }
                        .padding(.horizontal, 8)
                        .frame(height: 22)
                        .background(
                            RoundedRectangle(cornerRadius: 5)
                                .fill(DesignTokens.color(DesignTokens.Tone.card))
                        )
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("develop.vectorscope.toggle")

                    if model.vectorscopeExpanded {
                        ZStack {
                            DesignTokens.color(DesignTokens.Tone.deep)
                            if let cg = model.vectorscopeImage {
                                Image(decorative: cg, scale: 1.0)
                                    .interpolation(.high)
                                    .resizable()
                                    .aspectRatio(1, contentMode: .fit)
                                    .padding(6)
                            } else {
                                Text("Measuring scope…")
                                    .font(.system(size: 11))
                                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                            }
                        }
                        .frame(height: 156)
                        .clipShape(RoundedRectangle(cornerRadius: 6))
                        .overlay(
                            RoundedRectangle(cornerRadius: 6)
                                .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
                        )
                        .padding(.top, 4)
                    }
                }
            }
            .padding(10)
            .background(DesignTokens.color(DesignTokens.Tone.panel))

            Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))

            // Scrollable Adjustment Cards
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
                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                            .padding(.top, 40)
                    }
                }
                .padding(10)
            }

            Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))

            // Bottom pinned Undo / Redo / Reset All bar
            HStack(spacing: 6) {
                Button("Undo") { runtime.undo() }
                    .buttonStyle(StudioSwiftUIButtonStyle(primary: false, compact: true))
                    .frame(maxWidth: .infinity)
                    .frame(height: 26)
                    .disabled(!(insp?.canUndo ?? false))
                    .opacity((insp?.canUndo ?? false) ? 1.0 : 0.45)
                    .accessibilityIdentifier("develop.undo")

                Button("Redo") { runtime.redo() }
                    .buttonStyle(StudioSwiftUIButtonStyle(primary: false, compact: true))
                    .frame(maxWidth: .infinity)
                    .frame(height: 26)
                    .disabled(!(insp?.canRedo ?? false))
                    .opacity((insp?.canRedo ?? false) ? 1.0 : 0.45)
                    .accessibilityIdentifier("develop.redo")

                Button("Reset") {
                    runtime.dispatchCommand(["type": "reset_all"])
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: false, compact: true))
                .frame(width: 64, height: 26)
                .accessibilityIdentifier("develop.resetAll")
            }
            .padding(10)
            .background(DesignTokens.color(DesignTokens.Tone.bar))
        }
        .background(DesignTokens.color(DesignTokens.Tone.panel))
        .onChange(of: model.toneCurveExpanded) { _, shown in
            runtime.dispatchCommand(["type": "set_curve_histogram_shown", "shown": shown])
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
            // Treatment: Color | Black & White
            HStack(spacing: 6) {
                Text("Treatment")
                    .font(.system(size: 11))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                Spacer()
                HStack(spacing: 2) {
                    segmentButton("Color", active: insp.treatment == "color") {
                        runtime.dispatchCommand(["type": "set_treatment", "treatment": "color"])
                    }
                    segmentButton("B&W", active: insp.treatment == "bw") {
                        runtime.dispatchCommand(["type": "set_treatment", "treatment": "bw"])
                    }
                }
            }

            // Camera Profile dropdown
            HStack(spacing: 6) {
                Text("Profile")
                    .font(.system(size: 11))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                Spacer()
                Menu {
                    ForEach(insp.profiles) { prof in
                        Button {
                            var payload: [String: Any] = ["type": "set_profile"]
                            if let idx = prof.index { payload["index"] = idx }
                            runtime.dispatchCommand(payload)
                        } label: {
                            HStack {
                                Text(prof.name)
                                if prof.selected { Image(systemName: "checkmark") }
                            }
                        }
                    }
                } label: {
                    dropdownPill(insp.profileName.isEmpty ? "Default" : insp.profileName)
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                .accessibilityIdentifier("develop.basic.profile")
            }

            // HDR Toggle + Preview for SDR
            HStack(spacing: 6) {
                Button {
                    runtime.dispatchCommand(["type": "set_hdr_enabled", "enabled": !insp.hdrEnabled])
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "sun.max.fill")
                            .font(.system(size: 10))
                        Text("HDR")
                            .font(.system(size: 11, weight: .semibold))
                    }
                    .padding(.horizontal, 10)
                    .frame(height: 24)
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: insp.hdrEnabled, compact: true))
                .accessibilityIdentifier("develop.basic.hdr")

                if insp.hdrEnabled {
                    Toggle("Preview for SDR", isOn: Binding(
                        get: { insp.sdrPreview },
                        set: { runtime.setSdrPreview($0) }
                    ))
                    .toggleStyle(.checkbox)
                    .font(.system(size: 11))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))
                    .accessibilityIdentifier("develop.basic.sdrPreview")
                }

                Spacer()

                Button {
                    runtime.dispatchCommand(["type": "auto_tone"])
                } label: {
                    Text(insp.autoRunning ? "Auto…" : "Auto")
                        .font(.system(size: 11, weight: .medium))
                        .padding(.horizontal, 10)
                        .frame(height: 24)
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: insp.autoInEffect, compact: true))
                .disabled(insp.autoRunning)
                .accessibilityIdentifier("develop.basic.auto")
            }

            if insp.hdrEnabled && !insp.hdrNote.isEmpty {
                Text(insp.hdrNote)
                    .font(.system(size: 10))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
                    .fixedSize(horizontal: false, vertical: true)
            }

            Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))

            // White Balance Preset + Temp/Tint
            HStack(spacing: 6) {
                Text("WB")
                    .font(.system(size: 11))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                Spacer()
                Menu {
                    ForEach(insp.whiteBalancePresets, id: \.self) { preset in
                        Button {
                            runtime.dispatchCommand(["type": "set_white_balance_preset", "preset": preset])
                        } label: {
                            HStack {
                                Text(preset)
                                if preset == insp.whiteBalancePreset { Image(systemName: "checkmark") }
                            }
                        }
                    }
                } label: {
                    dropdownPill(insp.whiteBalancePreset)
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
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
            HStack(spacing: 4) {
                ForEach([("rgb", "RGB"), ("r", "Red"), ("g", "Green"), ("b", "Blue")], id: \.0) { ch, label in
                    segmentButton(label, active: curveChannel == ch) {
                        curveChannel = ch
                    }
                }
                Spacer()
                Button("Linear") {
                    runtime.dispatchCommand([
                        "type": "set_tone_curve_points",
                        "channel": curveChannel,
                        "points": [[Float(0), Float(0)], [Float(1), Float(1)]],
                    ])
                }
                .buttonStyle(.plain)
                .font(.system(size: 10, weight: .medium))
                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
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
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                    Spacer()
                    Button("Auto") {
                        runtime.dispatchCommand(["type": "auto_black_white_mix"])
                    }
                    .buttonStyle(StudioSwiftUIButtonStyle(primary: false, compact: true))
                    .frame(width: 48, height: 22)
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
                HStack(spacing: 4) {
                    segmentButton("Hue", active: mixerTab == "hue") { mixerTab = "hue" }
                    segmentButton("Saturation", active: mixerTab == "sat") { mixerTab = "sat" }
                    segmentButton("Luminance", active: mixerTab == "lum") { mixerTab = "lum" }
                }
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

        return CollapsibleInspectorCard(
            title: "Point Color",
            panelKey: "point_color",
            panelEnabled: insp.panelSwitches["point_color"] ?? true,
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
                                        safeIdx == sw.index ? DesignTokens.color(DesignTokens.Tone.bright) : DesignTokens.color(DesignTokens.Tone.outlineStrong),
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
                            .font(.system(size: 16))
                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.soft))
                    }
                    .buttonStyle(.plain)
                    .help("Add Swatch")
                }

                Spacer()

                if let sw = swatch {
                    Button {
                        runtime.dispatchCommand(["type": "delete_point_color_swatch", "index": sw.index])
                    } label: {
                        Image(systemName: "trash")
                            .font(.system(size: 11))
                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                    }
                    .buttonStyle(.plain)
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
                .font(.system(size: 11))
                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))
            } else {
                Text("Add a swatch to target a specific color")
                    .font(.system(size: 11))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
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
            HStack(spacing: 3) {
                segmentButton("Shadows", active: gradingTab == "shadows") { gradingTab = "shadows" }
                segmentButton("Midtones", active: gradingTab == "midtones") { gradingTab = "midtones" }
                segmentButton("Highlights", active: gradingTab == "highlights") { gradingTab = "highlights" }
                segmentButton("Global", active: gradingTab == "global") { gradingTab = "global" }
            }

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
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))
                Spacer()
                Text(insp.aiDenoiseStatus)
                    .font(.system(size: 10))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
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
            .font(.system(size: 11))
            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))

            Toggle("Remove Chromatic Aberration", isOn: Binding(
                get: { insp.lensCaEnabled },
                set: { on in
                    runtime.dispatchCommand(["type": "set_lens_toggle", "field": "ca", "enabled": on])
                }
            ))
            .toggleStyle(.checkbox)
            .font(.system(size: 11))
            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))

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
            HStack(spacing: 3) {
                ForEach([("off", "Off"), ("auto", "Auto"), ("level", "Level"), ("vertical", "Vert"), ("full", "Full")], id: \.0) { mode, label in
                    segmentButton(label, active: insp.uprightMode == mode) {
                        runtime.dispatchCommand(["type": "set_upright_mode", "mode": mode])
                    }
                }
            }

            Toggle("Constrain Crop", isOn: Binding(
                get: { insp.constrainCrop },
                set: { on in
                    runtime.dispatchCommand(["type": "set_constrain_crop", "enabled": on])
                }
            ))
            .toggleStyle(.checkbox)
            .font(.system(size: 11))
            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))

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
            HStack {
                Text("Style")
                    .font(.system(size: 11))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                Spacer()
                HStack(spacing: 3) {
                    ForEach([("highlight_priority", "Highlight"), ("color_priority", "Color"), ("paint_overlay", "Overlay")], id: \.0) { st, label in
                        segmentButton(label, active: insp.vignetteStyle == st) {
                            runtime.dispatchCommand(["type": "set_vignette_style", "style": st])
                        }
                    }
                }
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
            HStack(spacing: 6) {
                HStack(spacing: 3) {
                    segmentButton("Color Film", active: insp.negativeFilmType == "color") {
                        runtime.dispatchCommand([
                            "type": "set_negative_enabled",
                            "enabled": true,
                            "film": "color",
                        ])
                    }
                    segmentButton("B&W Film", active: insp.negativeFilmType == "bw") {
                        runtime.dispatchCommand([
                            "type": "set_negative_enabled",
                            "enabled": true,
                            "film": "bw",
                        ])
                    }
                }
                Spacer()
                Button("Auto") {
                    runtime.dispatchCommand(["type": "auto_negative"])
                }
                .buttonStyle(StudioSwiftUIButtonStyle(primary: false, compact: true))
                .frame(width: 48, height: 22)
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
            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))
            .padding(.top, 2)
    }

    private func segmentButton(_ title: String, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 10, weight: .medium))
                .padding(.horizontal, 7)
                .frame(height: 22)
                .background(
                    RoundedRectangle(cornerRadius: 4)
                        .fill(active ? DesignTokens.color(DesignTokens.accent) : DesignTokens.color(DesignTokens.Tone.field))
                )
                .foregroundStyle(
                    active ? DesignTokens.color(DesignTokens.Tone.bright) : DesignTokens.color(DesignTokens.Tone.secondary)
                )
        }
        .buttonStyle(.plain)
    }

    private func dropdownPill(_ title: String) -> some View {
        Text(title)
            .font(.system(size: 11))
            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.strong))
            .lineLimit(1)
            .padding(.horizontal, 8)
            .frame(height: 22)
            .background(
                RoundedRectangle(cornerRadius: 4)
                    .fill(DesignTokens.color(DesignTokens.Tone.field))
                    .overlay(
                        RoundedRectangle(cornerRadius: 4)
                            .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
                    )
            )
    }
}
