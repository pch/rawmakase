import AppKit
import RawmakaseCore
import SwiftUI

/// Neutral studio slider driven directly by `ParamSliderSnapshot` from
/// `rawmakase-model` (`ParameterId`), with tabular `.monospacedDigit()`
/// readout, gesture-lease lifecycle, and double-click reset.
struct StudioDevelopSlider: View {
    let runtime: AppRuntime
    let spec: ParamSliderSnapshot
    let gestureSlot: UInt64
    var tint: Color? = nil

    @State private var localValue: Double = 0
    @State private var isDragging: Bool = false

    private var normalizedValue: Double {
        let lo = Double(spec.min)
        let hi = Double(spec.max)
        guard hi > lo else { return 0.5 }
        let v = isDragging ? localValue : Double(spec.value)
        if spec.reciprocal && lo > 0 && hi > 0 && v > 0 {
            let invLo = 1.0 / lo
            let invHi = 1.0 / hi
            return ((1.0 / v) - invLo) / (invHi - invLo)
        }
        return (v - lo) / (hi - lo)
    }

    private func valueFromNormalized(_ t: Double) -> Float {
        let clamped = min(max(t, 0.0), 1.0)
        let lo = Double(spec.min)
        let hi = Double(spec.max)
        if spec.reciprocal && lo > 0 && hi > 0 {
            let invLo = 1.0 / lo
            let invHi = 1.0 / hi
            let inv = invLo + (invHi - invLo) * clamped
            return Float(1.0 / max(inv, 1e-6))
        }
        return Float(lo + (hi - lo) * clamped)
    }

    private var defaultNormalized: Double {
        let lo = Double(spec.min)
        let hi = Double(spec.max)
        guard hi > lo else { return 0.5 }
        let def = Double(spec.defaultValue)
        if spec.reciprocal && lo > 0 && hi > 0 && def > 0 {
            let invLo = 1.0 / lo
            let invHi = 1.0 / hi
            return ((1.0 / def) - invLo) / (invHi - invLo)
        }
        return min(max((def - lo) / (hi - lo), 0.0), 1.0)
    }

    var body: some View {
        VStack(spacing: 4) {
            HStack(spacing: 6) {
                if let tint {
                    Circle()
                        .fill(tint)
                        .frame(width: 7, height: 7)
                }
                Text(spec.label)
                    .font(.system(size: 11))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.label))
                    .lineLimit(1)
                Spacer(minLength: 4)
                Text(displayText)
                    .font(.system(size: 11, weight: .medium).monospacedDigit())
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.strong))
            }
            .contentShape(Rectangle())
            .onTapGesture(count: 2) {
                runtime.dispatchCommand(["type": "reset_param", "name": spec.id])
            }

            GeometryReader { geo in
                let w = max(geo.size.width, 1)
                let t = min(max(normalizedValue, 0.0), 1.0)
                let defT = defaultNormalized
                let fillStart = min(t, defT) * w
                let fillWidth = max(abs(t - defT) * w, 1)

                ZStack(alignment: .leading) {
                    // Track
                    Capsule()
                        .fill(DesignTokens.color(DesignTokens.Tone.field))
                        .frame(height: 4)
                        .overlay(
                            Capsule()
                                .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 0.5)
                        )

                    // Active delta bar from default
                    Capsule()
                        .fill((tint ?? DesignTokens.color(DesignTokens.accentHover)).opacity(0.85))
                        .frame(width: fillWidth, height: 4)
                        .offset(x: fillStart)

                    // Center / default tick mark
                    Rectangle()
                        .fill(DesignTokens.color(DesignTokens.Tone.faint))
                        .frame(width: 1, height: 8)
                        .offset(x: defT * w - 0.5)

                    // Thumb
                    Circle()
                        .fill(isDragging ? DesignTokens.color(DesignTokens.Tone.bright) : DesignTokens.color(DesignTokens.Tone.soft))
                        .frame(width: 11, height: 11)
                        .shadow(color: .black.opacity(0.45), radius: 1.5, y: 0.5)
                        .offset(x: min(max(t * w - 5.5, 0), w - 11))
                }
                .frame(height: 16)
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 2)
                        .onChanged { value in
                            let nextT = Double(value.location.x / w)
                            let nextVal = valueFromNormalized(nextT)
                            isDragging = true
                            localValue = Double(nextVal)
                            runtime.hostState.pointerDown = true
                            runtime.updateDevelopGesture(id: gestureSlot, name: spec.id, value: nextVal)
                        }
                        .onEnded { _ in
                            isDragging = false
                            runtime.hostState.pointerDown = false
                            runtime.endDevelopGesture(id: gestureSlot)
                        }
                )
                .simultaneousGesture(
                    TapGesture(count: 2).onEnded {
                        runtime.dispatchCommand(["type": "reset_param", "name": spec.id])
                    }
                )
            }
            .frame(height: 16)
        }
        .onDisappear {
            if isDragging {
                isDragging = false
                runtime.hostState.pointerDown = false
                runtime.endDevelopGesture(id: gestureSlot)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(spec.label)
        .accessibilityValue(displayText)
        .accessibilityIdentifier("develop.slider.\(spec.id)")
    }

    private var displayText: String {
        if !isDragging {
            return "\(spec.text)\(spec.unit)"
        }
        if spec.decimals > 0 {
            let fmt = spec.signed ? "%+.\(spec.decimals)f" : "%.\(spec.decimals)f"
            return "\(String(format: fmt, localValue))\(spec.unit)"
        }
        let n = Int(localValue.rounded())
        let str = (spec.signed && n > 0) ? "+\(n)" : "\(n)"
        return "\(str)\(spec.unit)"
    }
}

/// Generic dark studio slider for direct callbacks (Color Grading, Point Color,
/// HSL/B&W bands, Vignette extra).
struct StudioValueSlider: View {
    let label: String
    let value: Float
    let range: ClosedRange<Float>
    let defaultValue: Float
    var decimals: Int = 0
    var signed: Bool = true
    var unit: String = ""
    var tint: Color? = nil
    var accessibilityId: String
    let onDrag: (Float) -> Void
    let onEnd: () -> Void
    let onReset: () -> Void

    @State private var localValue: Float = 0
    @State private var isDragging: Bool = false

    var body: some View {
        let shown = isDragging ? localValue : value
        let lo = range.lowerBound
        let hi = range.upperBound
        let span = max(hi - lo, 1e-5)
        let t = Double(min(max((shown - lo) / span, 0), 1))
        let defT = Double(min(max((defaultValue - lo) / span, 0), 1))

        VStack(spacing: 4) {
            HStack(spacing: 6) {
                if let tint {
                    Circle().fill(tint).frame(width: 7, height: 7)
                }
                Text(label)
                    .font(.system(size: 11))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.label))
                    .lineLimit(1)
                Spacer(minLength: 4)
                Text(formatValue(shown))
                    .font(.system(size: 11, weight: .medium).monospacedDigit())
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.strong))
            }
            .contentShape(Rectangle())
            .onTapGesture(count: 2, perform: onReset)

            GeometryReader { geo in
                let w = max(geo.size.width, 1)
                let fillStart = min(t, defT) * w
                let fillWidth = max(abs(t - defT) * w, 1)

                ZStack(alignment: .leading) {
                    Capsule()
                        .fill(DesignTokens.color(DesignTokens.Tone.field))
                        .frame(height: 4)
                    Capsule()
                        .fill((tint ?? DesignTokens.color(DesignTokens.accentHover)).opacity(0.85))
                        .frame(width: fillWidth, height: 4)
                        .offset(x: fillStart)
                    Rectangle()
                        .fill(DesignTokens.color(DesignTokens.Tone.faint))
                        .frame(width: 1, height: 8)
                        .offset(x: defT * w - 0.5)
                    Circle()
                        .fill(isDragging ? DesignTokens.color(DesignTokens.Tone.bright) : DesignTokens.color(DesignTokens.Tone.soft))
                        .frame(width: 11, height: 11)
                        .offset(x: min(max(t * w - 5.5, 0), w - 11))
                }
                .frame(height: 16)
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 2)
                        .onChanged { drag in
                            let frac = Float(min(max(drag.location.x / w, 0), 1))
                            let next = lo + span * frac
                            isDragging = true
                            localValue = next
                            onDrag(next)
                        }
                        .onEnded { _ in
                            isDragging = false
                            onEnd()
                        }
                )
                .simultaneousGesture(TapGesture(count: 2).onEnded(onReset))
            }
            .frame(height: 16)
        }
        .onDisappear {
            if isDragging {
                isDragging = false
                onEnd()
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(label)
        .accessibilityValue(formatValue(shown))
        .accessibilityIdentifier(accessibilityId)
    }

    private func formatValue(_ v: Float) -> String {
        if decimals > 0 {
            let fmt = signed ? "%+.\(decimals)f" : "%.\(decimals)f"
            return "\(String(format: fmt, v))\(unit)"
        }
        let n = Int(v.rounded())
        let num = (signed && n > 0) ? "+\(n)" : "\(n)"
        return "\(num)\(unit)"
    }
}

/// Collapsible Develop inspector card with disclosure chevron, optional panel
/// on/off switch, and Reset action.
struct CollapsibleInspectorCard<Content: View>: View {
    let title: String
    let panelKey: String?
    let panelEnabled: Bool?
    @Binding var expanded: Bool
    var onTogglePanel: ((Bool) -> Void)? = nil
    var onResetPanel: (() -> Void)? = nil
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Button {
                    expanded.toggle()
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: expanded ? "chevron.down" : "chevron.right")
                            .font(.system(size: 9, weight: .bold))
                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                            .frame(width: 10)
                        Text(title)
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("develop.card.\(panelKey ?? title.lowercased())")

                Spacer()

                if let onResetPanel {
                    Button {
                        onResetPanel()
                    } label: {
                        Image(systemName: "arrow.counterclockwise")
                            .font(.system(size: 10, weight: .medium))
                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                    }
                    .buttonStyle(.plain)
                    .help("Reset \(title)")
                }

                if let enabled = panelEnabled, let onTogglePanel {
                    Toggle("", isOn: Binding(
                        get: { enabled },
                        set: { onTogglePanel($0) }
                    ))
                    .toggleStyle(.switch)
                    .controlSize(.mini)
                    .labelsHidden()
                    .accessibilityLabel("Enable \(title)")
                }
            }
            .padding(.horizontal, 12)
            .frame(height: 32)
            .background(DesignTokens.color(DesignTokens.Tone.card))

            if expanded {
                Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))
                VStack(alignment: .leading, spacing: 10) {
                    content()
                }
                .padding(12)
                .background(DesignTokens.color(DesignTokens.Tone.card))
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.card))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.card)
                .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
        )
    }
}

/// Native Retina Develop Histogram (SDR + HDR extended range + headroom dimming
/// + shadow/highlight clipping indicators).
struct HistogramView: View {
    let histogram: HistogramSnapshot
    let hdrEnabled: Bool
    let sdrPreview: Bool

    var body: some View {
        VStack(spacing: 4) {
            ZStack(alignment: .top) {
                Canvas { ctx, size in
                    let w = size.width
                    let h = size.height
                    guard w > 4, h > 4 else { return }

                    let showHdr = histogram.hdrActive && histogram.hdrBins > 0
                    let sdrWidth = showHdr ? (w * 0.62) : w
                    let hdrWidth = w - sdrWidth

                    // Background well
                    ctx.fill(
                        Path(CGRect(origin: .zero, size: size)),
                        with: .color(DesignTokens.color(DesignTokens.Tone.deep))
                    )

                    // Subtle SDR zone vertical guides (Blacks, Shadows, Exposure, Highlights, Whites)
                    for frac in [0.2, 0.4, 0.6, 0.8] {
                        let x = sdrWidth * frac
                        var p = Path()
                        p.move(to: CGPoint(x: x, y: 0))
                        p.addLine(to: CGPoint(x: x, y: h))
                        ctx.stroke(p, with: .color(DesignTokens.color(DesignTokens.Tone.outline).opacity(0.45)), lineWidth: 0.75)
                    }

                    // HDR extended zone background & stop ticks (+1, +2, +3, +4)
                    if showHdr {
                        ctx.fill(
                            Path(CGRect(x: sdrWidth, y: 0, width: hdrWidth, height: h)),
                            with: .color(DesignTokens.color(DesignTokens.Tone.well))
                        )
                        var sep = Path()
                        sep.move(to: CGPoint(x: sdrWidth, y: 0))
                        sep.addLine(to: CGPoint(x: sdrWidth, y: h))
                        ctx.stroke(sep, with: .color(DesignTokens.color(DesignTokens.Tone.outlineStrong)), lineWidth: 1)

                        let stops = max(Double(histogram.hdrStops), 1.0)
                        for s in 1...Int(ceil(stops)) {
                            let fx = Double(s) / stops
                            let x = sdrWidth + hdrWidth * fx
                            var tick = Path()
                            tick.move(to: CGPoint(x: x, y: 0))
                            tick.addLine(to: CGPoint(x: x, y: h))
                            ctx.stroke(tick, with: .color(DesignTokens.color(DesignTokens.Tone.outline).opacity(0.55)), lineWidth: 0.75)
                        }

                        // Headroom dimming beyond display capability
                        let headroomFrac = min(max(Double(histogram.hdrHeadroomStops) / stops, 0.0), 1.0)
                        if headroomFrac < 0.99 {
                            let dimX = sdrWidth + hdrWidth * headroomFrac
                            ctx.fill(
                                Path(CGRect(x: dimX, y: 0, width: max(0, w - dimX), height: h)),
                                with: .color(Color.black.opacity(0.42))
                            )
                            var hLine = Path()
                            hLine.move(to: CGPoint(x: dimX, y: 0))
                            hLine.addLine(to: CGPoint(x: dimX, y: h))
                            ctx.stroke(hLine, with: .color(DesignTokens.color(DesignTokens.warning).opacity(0.8)), lineWidth: 1)
                        }
                    }

                    // Compute smooth max excluding extreme clipped endpoints 0 & 255
                    let peakSdr = max(
                        maxInterior(histogram.r),
                        max(maxInterior(histogram.g), maxInterior(histogram.b)),
                        maxInterior(histogram.luma),
                        1
                    )
                    let peakHdr = showHdr ? max(
                        histogram.hdrR.max() ?? 0,
                        max(histogram.hdrG.max() ?? 0, histogram.hdrB.max() ?? 0),
                        histogram.hdrLuma.max() ?? 0
                    ) : 0
                    let peak = Double(max(peakSdr, peakHdr))

                    func drawChannel(_ bins: [UInt32], xStart: CGFloat, width: CGFloat, fill: Color, stroke: Color) {
                        guard bins.count >= 2, width > 1 else { return }
                        var path = Path()
                        path.move(to: CGPoint(x: xStart, y: h))
                        let step = width / CGFloat(bins.count - 1)
                        for (i, val) in bins.enumerated() {
                            let norm = min(Double(val) / peak, 1.0)
                            let y = h - CGFloat(pow(norm, 0.75)) * (h - 6)
                            path.addLine(to: CGPoint(x: xStart + CGFloat(i) * step, y: y))
                        }
                        path.addLine(to: CGPoint(x: xStart + width, y: h))
                        path.closeSubpath()
                        ctx.fill(path, with: .color(fill))
                        ctx.stroke(path, with: .color(stroke), lineWidth: 0.9)
                    }

                    // Draw SDR channels
                    drawChannel(histogram.r, xStart: 0, width: sdrWidth, fill: Color(red: 0.85, green: 0.25, blue: 0.25).opacity(0.32), stroke: Color(red: 0.95, green: 0.35, blue: 0.35).opacity(0.85))
                    drawChannel(histogram.g, xStart: 0, width: sdrWidth, fill: Color(red: 0.25, green: 0.80, blue: 0.35).opacity(0.32), stroke: Color(red: 0.35, green: 0.90, blue: 0.45).opacity(0.85))
                    drawChannel(histogram.b, xStart: 0, width: sdrWidth, fill: Color(red: 0.28, green: 0.50, blue: 0.95).opacity(0.32), stroke: Color(red: 0.42, green: 0.65, blue: 1.0).opacity(0.85))
                    drawChannel(histogram.luma, xStart: 0, width: sdrWidth, fill: Color.white.opacity(0.14), stroke: Color.white.opacity(0.65))

                    // Draw HDR extended channels
                    if showHdr {
                        drawChannel(histogram.hdrR, xStart: sdrWidth, width: hdrWidth, fill: Color(red: 0.95, green: 0.35, blue: 0.30).opacity(0.36), stroke: Color(red: 1.0, green: 0.45, blue: 0.40).opacity(0.9))
                        drawChannel(histogram.hdrG, xStart: sdrWidth, width: hdrWidth, fill: Color(red: 0.35, green: 0.88, blue: 0.45).opacity(0.36), stroke: Color(red: 0.45, green: 0.95, blue: 0.55).opacity(0.9))
                        drawChannel(histogram.hdrB, xStart: sdrWidth, width: hdrWidth, fill: Color(red: 0.38, green: 0.62, blue: 1.0).opacity(0.36), stroke: Color(red: 0.52, green: 0.76, blue: 1.0).opacity(0.9))
                    }
                }
                .frame(height: 92)
                .clipShape(RoundedRectangle(cornerRadius: 6))
                .overlay(
                    RoundedRectangle(cornerRadius: 6)
                        .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
                )

                // Shadow & highlight clipping indicators
                HStack {
                    Image(systemName: "triangle.fill")
                        .font(.system(size: 7))
                        .foregroundStyle(
                            histogram.shadowClip
                                ? Color(red: 0.35, green: 0.65, blue: 1.0)
                                : DesignTokens.color(DesignTokens.Tone.outlineStrong)
                        )
                        .padding(5)
                    Spacer()
                    if histogram.hdrActive {
                        Text(String(format: "HDR +%.1f EV", histogram.hdrStops))
                            .font(.system(size: 9, weight: .semibold).monospacedDigit())
                            .foregroundStyle(DesignTokens.color(DesignTokens.warning))
                            .padding(.horizontal, 5)
                            .padding(.vertical, 2)
                            .background(Capsule().fill(Color.black.opacity(0.55)))
                            .padding(.top, 4)
                    } else if hdrEnabled && sdrPreview {
                        Text("SDR PREVIEW")
                            .font(.system(size: 9, weight: .semibold))
                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.soft))
                            .padding(.horizontal, 5)
                            .padding(.vertical, 2)
                            .background(Capsule().fill(Color.black.opacity(0.55)))
                            .padding(.top, 4)
                    }
                    Image(systemName: "triangle.fill")
                        .font(.system(size: 7))
                        .foregroundStyle(
                            histogram.highlightClip
                                ? DesignTokens.color(DesignTokens.danger)
                                : DesignTokens.color(DesignTokens.Tone.outlineStrong)
                        )
                        .padding(5)
                }
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(histogram.hdrActive ? "HDR Histogram" : "Histogram")
        .accessibilityIdentifier("develop.histogram")
    }

    private func maxInterior(_ bins: [UInt32]) -> UInt32 {
        guard bins.count > 4 else { return bins.max() ?? 0 }
        return bins[2..<(bins.count - 2)].max() ?? 0
    }
}

/// Interactive Tone Curve canvas (RGB / Red / Green / Blue) with input
/// histogram backdrop, smooth spline preview, click-to-add, drag-to-move, and
/// double-click-to-delete interior control points.
struct ToneCurveCanvas: View {
    let runtime: AppRuntime
    let channel: String
    let points: [CurvePointDto]
    let inputHistogram: HistogramSnapshot
    let gestureSlot: UInt64

    @State private var localPoints: [CurvePointDto] = []
    @State private var draggingIndex: Int? = nil

    private var strokeColor: Color {
        switch channel {
        case "r": return Color(red: 0.95, green: 0.36, blue: 0.36)
        case "g": return Color(red: 0.36, green: 0.90, blue: 0.46)
        case "b": return Color(red: 0.42, green: 0.66, blue: 1.0)
        default: return DesignTokens.color(DesignTokens.Tone.bright)
        }
    }

    private var activePoints: [CurvePointDto] {
        let src = draggingIndex != nil ? localPoints : points
        return src.count >= 2 ? src : [CurvePointDto(x: 0, y: 0), CurvePointDto(x: 1, y: 1)]
    }

    var body: some View {
        GeometryReader { geo in
            let w = max(geo.size.width, 1)
            let h = max(geo.size.height, 1)
            let pts = activePoints

            ZStack {
                Canvas { ctx, size in
                    ctx.fill(
                        Path(CGRect(origin: .zero, size: size)),
                        with: .color(DesignTokens.color(DesignTokens.Tone.deep))
                    )

                    // Input histogram backdrop
                    let bins: [UInt32] = switch channel {
                    case "r": inputHistogram.r
                    case "g": inputHistogram.g
                    case "b": inputHistogram.b
                    default: inputHistogram.luma
                    }
                    let peak = Double(max(bins.dropFirst(2).dropLast(2).max() ?? 1, 1))
                    if bins.count >= 2 {
                        var hPath = Path()
                        hPath.move(to: CGPoint(x: 0, y: size.height))
                        let step = size.width / CGFloat(bins.count - 1)
                        for (i, v) in bins.enumerated() {
                            let norm = min(Double(v) / peak, 1.0)
                            let y = size.height - CGFloat(pow(norm, 0.75)) * (size.height * 0.85)
                            hPath.addLine(to: CGPoint(x: CGFloat(i) * step, y: y))
                        }
                        hPath.addLine(to: CGPoint(x: size.width, y: size.height))
                        hPath.closeSubpath()
                        ctx.fill(hPath, with: .color(strokeColor.opacity(0.14)))
                    }

                    // 4x4 grid
                    for i in 1...3 {
                        let frac = CGFloat(i) / 4.0
                        var vLine = Path()
                        vLine.move(to: CGPoint(x: size.width * frac, y: 0))
                        vLine.addLine(to: CGPoint(x: size.width * frac, y: size.height))
                        ctx.stroke(vLine, with: .color(DesignTokens.color(DesignTokens.Tone.outline).opacity(0.55)), lineWidth: 0.75)

                        var hLine = Path()
                        hLine.move(to: CGPoint(x: 0, y: size.height * frac))
                        hLine.addLine(to: CGPoint(x: size.width, y: size.height * frac))
                        ctx.stroke(hLine, with: .color(DesignTokens.color(DesignTokens.Tone.outline).opacity(0.55)), lineWidth: 0.75)
                    }

                    // Identity diagonal
                    var diag = Path()
                    diag.move(to: CGPoint(x: 0, y: size.height))
                    diag.addLine(to: CGPoint(x: size.width, y: 0))
                    ctx.stroke(
                        diag,
                        with: .color(DesignTokens.color(DesignTokens.Tone.outlineStrong).opacity(0.6)),
                        style: StrokeStyle(lineWidth: 0.8, dash: [3, 3])
                    )

                    // Smooth curve polyline (monotone Hermite interpolation)
                    let curvePath = buildMonotonePath(pts: pts, size: size)
                    ctx.stroke(curvePath, with: .color(strokeColor), lineWidth: 1.8)

                    // Control points
                    for (idx, pt) in pts.enumerated() {
                        let cx = CGFloat(pt.x) * size.width
                        let cy = (1.0 - CGFloat(pt.y)) * size.height
                        let r: CGFloat = (draggingIndex == idx) ? 5.5 : 4.2
                        let rect = CGRect(x: cx - r, y: cy - r, width: r * 2, height: r * 2)
                        ctx.fill(Path(ellipseIn: rect), with: .color(DesignTokens.color(DesignTokens.Tone.deep)))
                        ctx.stroke(Path(ellipseIn: rect), with: .color(strokeColor), lineWidth: 1.8)
                    }
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 6))
            .overlay(
                RoundedRectangle(cornerRadius: 6)
                    .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
            )
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { value in
                        let nx = Float(min(max(value.location.x / w, 0), 1))
                        let ny = Float(min(max(1.0 - value.location.y / h, 0), 1))
                        if draggingIndex == nil {
                            var work = activePoints
                            if let hit = nearestPointIndex(in: work, to: value.location, w: w, h: h, radius: 14) {
                                draggingIndex = hit
                                localPoints = work
                            } else {
                                let newPt = CurvePointDto(x: nx, y: ny)
                                work.append(newPt)
                                work.sort { $0.x < $1.x }
                                if let idx = work.firstIndex(where: { $0.x == nx && $0.y == ny }) {
                                    draggingIndex = idx
                                    localPoints = work
                                }
                            }
                        }
                        if let idx = draggingIndex, idx < localPoints.count {
                            let minX: Float = idx == 0 ? 0.0 : (localPoints[idx - 1].x + 0.01)
                            let maxX: Float = idx == localPoints.count - 1 ? 1.0 : (localPoints[idx + 1].x - 0.01)
                            let clampedX = min(max(nx, minX), maxX)
                            localPoints[idx] = CurvePointDto(x: clampedX, y: ny)
                            runtime.hostState.pointerDown = true
                            sendPoints(localPoints, gestureId: gestureSlot)
                        }
                    }
                    .onEnded { _ in
                        if draggingIndex != nil {
                            draggingIndex = nil
                            runtime.hostState.pointerDown = false
                            runtime.endDevelopGesture(id: gestureSlot)
                        }
                    }
            )
            .onTapGesture(count: 2) { location in
                // Double-click interior point to remove it
                var work = activePoints
                if let hit = nearestPointIndex(in: work, to: location, w: w, h: h, radius: 14),
                   hit > 0 && hit < work.count - 1
                {
                    work.remove(at: hit)
                    sendPoints(work, gestureId: nil)
                }
            }
        }
        .frame(height: 176)
        .onDisappear {
            if draggingIndex != nil {
                draggingIndex = nil
                runtime.hostState.pointerDown = false
                runtime.endDevelopGesture(id: gestureSlot)
            }
        }
        .accessibilityLabel("Tone Curve \(channel.uppercased())")
        .accessibilityIdentifier("develop.toneCurve.canvas.\(channel)")
    }

    private func sendPoints(_ pts: [CurvePointDto], gestureId: UInt64?) {
        let pairs: [[Float]] = pts.map { [$0.x, $0.y] }
        var payload: [String: Any] = [
            "type": "set_tone_curve_points",
            "channel": channel,
            "points": pairs,
        ]
        if let gestureId {
            payload["gesture_id"] = gestureId
        }
        runtime.dispatchCommand(payload)
    }

    private func nearestPointIndex(
        in pts: [CurvePointDto],
        to loc: CGPoint,
        w: CGFloat,
        h: CGFloat,
        radius: CGFloat
    ) -> Int? {
        var bestIdx: Int?
        var bestDist = radius
        for (i, pt) in pts.enumerated() {
            let px = CGFloat(pt.x) * w
            let py = (1.0 - CGFloat(pt.y)) * h
            let d = hypot(loc.x - px, loc.y - py)
            if d < bestDist {
                bestDist = d
                bestIdx = i
            }
        }
        return bestIdx
    }

    private func buildMonotonePath(pts: [CurvePointDto], size: CGSize) -> Path {
        var path = Path()
        guard pts.count >= 2 else { return path }
        let sorted = pts.sorted { $0.x < $1.x }
        let n = sorted.count
        var sec = [Double](repeating: 0, count: n - 1)
        for i in 0..<(n - 1) {
            let dx = max(Double(sorted[i + 1].x - sorted[i].x), 1e-4)
            sec[i] = Double(sorted[i + 1].y - sorted[i].y) / dx
        }
        var m = [Double](repeating: 0, count: n)
        m[0] = sec[0]
        m[n - 1] = sec[n - 2]
        for i in 1..<(n - 1) {
            if sec[i - 1] * sec[i] <= 0 {
                m[i] = 0
            } else {
                m[i] = 0.5 * (sec[i - 1] + sec[i])
            }
        }
        for i in 0..<(n - 1) {
            if abs(sec[i]) < 1e-6 {
                m[i] = 0
                m[i + 1] = 0
            } else {
                let a = m[i] / sec[i]
                let b = m[i + 1] / sec[i]
                let hVal = hypot(a, b)
                if hVal > 3.0 {
                    let t = 3.0 / hVal
                    m[i] = t * a * sec[i]
                    m[i + 1] = t * b * sec[i]
                }
            }
        }

        let steps = 96
        for s in 0...steps {
            let x = Double(s) / Double(steps)
            let y: Double
            if x <= Double(sorted[0].x) {
                y = Double(sorted[0].y)
            } else if x >= Double(sorted[n - 1].x) {
                y = Double(sorted[n - 1].y)
            } else {
                var seg = 0
                while seg + 1 < n - 1 && Double(sorted[seg + 1].x) < x {
                    seg += 1
                }
                let x0 = Double(sorted[seg].x)
                let x1 = Double(sorted[seg + 1].x)
                let y0 = Double(sorted[seg].y)
                let y1 = Double(sorted[seg + 1].y)
                let dx = max(x1 - x0, 1e-4)
                let t = (x - x0) / dx
                let t2 = t * t
                let t3 = t2 * t
                let h00 = 2 * t3 - 3 * t2 + 1
                let h10 = t3 - 2 * t2 + t
                let h01 = -2 * t3 + 3 * t2
                let h11 = t3 - t2
                y = min(max(h00 * y0 + h10 * dx * m[seg] + h01 * y1 + h11 * dx * m[seg + 1], 0.0), 1.0)
            }
            let cg = CGPoint(x: CGFloat(x) * size.width, y: CGFloat(1.0 - y) * size.height)
            if s == 0 {
                path.move(to: cg)
            } else {
                path.addLine(to: cg)
            }
        }
        return path
    }
}

/// Interactive 2D Hue/Saturation Color Grading Wheel with companion Luminance
/// slider and double-click reset.
struct ColorWheelControl: View {
    let runtime: AppRuntime
    let title: String
    let wheel: GradingWheelSnapshot
    let gestureSlot: UInt64

    @State private var localHue: Float = 0
    @State private var localSat: Float = 0
    @State private var dragging = false

    private var shownHue: Float { dragging ? localHue : wheel.hueDegrees }
    private var shownSat: Float { dragging ? localSat : wheel.saturation }

    var body: some View {
        VStack(spacing: 6) {
            HStack {
                Text(title)
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))
                Spacer()
                Text("\(Int(shownHue.rounded()))° · \(Int(shownSat.rounded()))%")
                    .font(.system(size: 10).monospacedDigit())
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
            }

            GeometryReader { geo in
                let side = min(geo.size.width, geo.size.height)
                let r = side * 0.5
                let center = CGPoint(x: geo.size.width * 0.5, y: geo.size.height * 0.5)
                let rad = Double(shownHue) * .pi / 180.0
                let dist = CGFloat(min(max(shownSat / 100.0, 0), 1)) * (r - 6)
                let puckX = center.x + cos(rad) * dist
                let puckY = center.y - sin(rad) * dist

                ZStack {
                    // Radial HSV chromatic wheel
                    Circle()
                        .fill(
                            AngularGradient(
                                gradient: Gradient(colors: [
                                    Color(hue: 0.0, saturation: 0.65, brightness: 0.72),
                                    Color(hue: 0.16, saturation: 0.65, brightness: 0.72),
                                    Color(hue: 0.33, saturation: 0.65, brightness: 0.72),
                                    Color(hue: 0.50, saturation: 0.65, brightness: 0.72),
                                    Color(hue: 0.66, saturation: 0.65, brightness: 0.72),
                                    Color(hue: 0.83, saturation: 0.65, brightness: 0.72),
                                    Color(hue: 1.0, saturation: 0.65, brightness: 0.72),
                                ]),
                                center: .center,
                                angle: .degrees(0)
                            )
                        )
                        .scaleEffect(y: -1)
                        .overlay(
                            Circle()
                                .fill(
                                    RadialGradient(
                                        gradient: Gradient(colors: [
                                            DesignTokens.color(DesignTokens.Tone.card),
                                            DesignTokens.color(DesignTokens.Tone.card).opacity(0.15),
                                            Color.clear,
                                        ]),
                                        center: .center,
                                        startRadius: 2,
                                        endRadius: r
                                    )
                                )
                        )
                        .overlay(
                            Circle()
                                .stroke(DesignTokens.color(DesignTokens.Tone.outlineStrong), lineWidth: 1)
                        )
                        .frame(width: side, height: side)

                    // Center crosshair
                    Path { p in
                        p.move(to: CGPoint(x: center.x - 5, y: center.y))
                        p.addLine(to: CGPoint(x: center.x + 5, y: center.y))
                        p.move(to: CGPoint(x: center.x, y: center.y - 5))
                        p.addLine(to: CGPoint(x: center.x, y: center.y + 5))
                    }
                    .stroke(DesignTokens.color(DesignTokens.Tone.faint), lineWidth: 0.8)

                    // Line from center to puck
                    Path { p in
                        p.move(to: center)
                        p.addLine(to: CGPoint(x: puckX, y: puckY))
                    }
                    .stroke(Color.white.opacity(0.65), lineWidth: 1)

                    // Draggable puck
                    Circle()
                        .fill(Color(hue: Double(shownHue / 360.0), saturation: Double(shownSat / 100.0), brightness: 0.92))
                        .frame(width: 11, height: 11)
                        .overlay(Circle().stroke(Color.white, lineWidth: 1.5))
                        .position(x: puckX, y: puckY)
                }
                .contentShape(Circle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { drag in
                            let dx = Double(drag.location.x - center.x)
                            let dy = Double(center.y - drag.location.y)
                            let rawAngle = atan2(dy, dx) * 180.0 / .pi
                            let hue = Float((rawAngle.truncatingRemainder(dividingBy: 360) + 360).truncatingRemainder(dividingBy: 360))
                            let sat = Float(min(max(hypot(dx, dy) / Double(max(r - 6, 1)), 0), 1) * 100.0)
                            dragging = true
                            localHue = hue
                            localSat = sat
                            runtime.hostState.pointerDown = true
                            runtime.dispatchCommand([
                                "type": "set_color_grading",
                                "region": wheel.region,
                                "hue_deg": hue,
                                "sat_pct": sat,
                                "lum_pct": wheel.luminance,
                                "gesture_id": gestureSlot,
                            ])
                        }
                        .onEnded { _ in
                            dragging = false
                            runtime.hostState.pointerDown = false
                            runtime.endDevelopGesture(id: gestureSlot)
                        }
                )
                .simultaneousGesture(
                    TapGesture(count: 2).onEnded {
                        runtime.dispatchCommand([
                            "type": "set_color_grading",
                            "region": wheel.region,
                            "hue_deg": Float(0),
                            "sat_pct": Float(0),
                            "lum_pct": Float(0),
                        ])
                    }
                )
            }
            .frame(height: 112)

            StudioValueSlider(
                label: "Luminance",
                value: wheel.luminance,
                range: -100...100,
                defaultValue: 0,
                accessibilityId: "develop.grading.\(wheel.region).lum",
                onDrag: { nextLum in
                    runtime.hostState.pointerDown = true
                    runtime.dispatchCommand([
                        "type": "set_color_grading",
                        "region": wheel.region,
                        "hue_deg": wheel.hueDegrees,
                        "sat_pct": wheel.saturation,
                        "lum_pct": nextLum,
                        "gesture_id": gestureSlot + 10,
                    ])
                },
                onEnd: {
                    runtime.hostState.pointerDown = false
                    runtime.endDevelopGesture(id: gestureSlot + 10)
                },
                onReset: {
                    runtime.dispatchCommand([
                        "type": "set_color_grading",
                        "region": wheel.region,
                        "hue_deg": wheel.hueDegrees,
                        "sat_pct": wheel.saturation,
                        "lum_pct": Float(0),
                    ])
                }
            )
        }
        .onDisappear {
            if dragging {
                dragging = false
                runtime.hostState.pointerDown = false
                runtime.endDevelopGesture(id: gestureSlot)
            }
        }
        .accessibilityIdentifier("develop.grading.wheel.\(wheel.region)")
    }
}
