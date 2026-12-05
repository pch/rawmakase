import AppKit
import CRAWmakaseFFI
import RawmakaseCore
import RawmakaseViewport

/// Reusable Basic-panel slider control with aligned left label, right tabular
/// numeric readout, and gesture-lease lifecycle (`update` while dragging,
/// `end` on release).
@MainActor
public final class DevelopSliderRow: NSView {
    public let titleLabel: NSTextField
    public let valueLabel: NSTextField
    public let slider: NSSlider

    private let paramId: UInt32
    private let gestureSlot: UInt64
    private var unitSuffix: String = ""
    private var decimals: Int = 0
    private var signed: Bool = true
    private var isSyncingFromCore = false

    public var onUpdate: ((UInt64, UInt32, Float) -> Void)?
    public var onEnd: ((UInt64) -> Void)?

    public init(
        title: String,
        paramId: UInt32,
        gestureSlot: UInt64,
        min: Double,
        max: Double,
        initial: Double,
        decimals: Int = 0,
        signed: Bool = true,
        unit: String = ""
    ) {
        self.paramId = paramId
        self.gestureSlot = gestureSlot
        self.decimals = decimals
        self.signed = signed
        self.unitSuffix = unit

        self.titleLabel = NSTextField(labelWithString: title)
        self.valueLabel = NSTextField(labelWithString: Self.formatLocal(Float(initial), decimals: decimals, signed: signed, unit: unit))
        self.slider = NSSlider(value: initial, minValue: min, maxValue: max, target: nil, action: nil)
        super.init(frame: .zero)
        translatesAutoresizingMaskIntoConstraints = false

        titleLabel.font = DesignTokens.Font.label
        titleLabel.textColor = DesignTokens.Tone.label
        titleLabel.translatesAutoresizingMaskIntoConstraints = false

        valueLabel.font = DesignTokens.Font.readout
        valueLabel.textColor = DesignTokens.Tone.strong
        valueLabel.alignment = .right
        valueLabel.translatesAutoresizingMaskIntoConstraints = false

        slider.isContinuous = true
        slider.controlSize = .small
        slider.target = self
        slider.action = #selector(sliderChanged(_:))
        slider.translatesAutoresizingMaskIntoConstraints = false
        slider.setAccessibilityLabel(title)

        addSubview(titleLabel)
        addSubview(valueLabel)
        addSubview(slider)

        NSLayoutConstraint.activate([
            titleLabel.leadingAnchor.constraint(equalTo: leadingAnchor),
            titleLabel.topAnchor.constraint(equalTo: topAnchor),

            valueLabel.trailingAnchor.constraint(equalTo: trailingAnchor),
            valueLabel.centerYAnchor.constraint(equalTo: titleLabel.centerYAnchor),

            slider.leadingAnchor.constraint(equalTo: leadingAnchor),
            slider.trailingAnchor.constraint(equalTo: trailingAnchor),
            slider.topAnchor.constraint(equalTo: titleLabel.bottomAnchor, constant: 6),
            slider.bottomAnchor.constraint(equalTo: bottomAnchor),
        ])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public func syncFromCore(_ spec: ParamSliderSnapshot) {
        isSyncingFromCore = true
        if slider.minValue != Double(spec.min) {
            slider.minValue = Double(spec.min)
        }
        if slider.maxValue != Double(spec.max) {
            slider.maxValue = Double(spec.max)
        }
        unitSuffix = spec.unit
        signed = spec.min < 0
        slider.doubleValue = Double(spec.value)
        valueLabel.stringValue = "\(spec.text)\(spec.unit)"
        isSyncingFromCore = false
    }

    private static func formatLocal(_ value: Float, decimals: Int, signed: Bool, unit: String) -> String {
        if decimals > 0 {
            let fmt = signed ? "%+.\(decimals)f" : "%.\(decimals)f"
            return "\(String(format: fmt, value))\(unit)"
        }
        let n = Int(value.rounded())
        let num = (signed && n > 0) ? "+\(n)" : "\(n)"
        return "\(num)\(unit)"
    }

    @objc private func sliderChanged(_ sender: NSSlider) {
        guard !isSyncingFromCore else { return }
        let val = Float(sender.doubleValue)
        valueLabel.stringValue = Self.formatLocal(val, decimals: decimals, signed: signed, unit: unitSuffix)
        let event = NSApp.currentEvent
        onUpdate?(gestureSlot, paramId, val)
        if event?.type != .leftMouseDown && event?.type != .leftMouseDragged {
            onEnd?(gestureSlot)
        }
    }
}

/// Native Develop workspace: dedicated `CAMetalLayer` stage (`DevelopViewportNSView`)
/// paired with a sibling `DevelopOverlayView` and the Basic adjustments inspector
/// (Temperature, Tint, Exposure, Contrast) plus Undo/Redo controls.
@MainActor
public final class DevelopViewController: NSViewController {
    private let runtime: AppRuntime
    public let viewportView: DevelopViewportNSView
    public let overlayView = DevelopOverlayView(frame: .zero)

    public let inspectorView: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.panel.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let basicCard: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.card.cgColor
        v.layer?.cornerRadius = DesignTokens.Radius.card
        v.layer?.borderWidth = 1
        v.layer?.borderColor = DesignTokens.Tone.outline.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let stageStatusBar: NSView = {
        let v = NSView()
        v.wantsLayer = true
        v.layer?.backgroundColor = DesignTokens.Tone.bar.cgColor
        v.translatesAutoresizingMaskIntoConstraints = false
        return v
    }()

    private let fileNameLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.labelMedium
        l.textColor = DesignTokens.Tone.strong
        l.lineBreakMode = .byTruncatingMiddle
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    private let stageStatusLabel: NSTextField = {
        let l = NSTextField(labelWithString: "")
        l.font = DesignTokens.Font.caption
        l.textColor = DesignTokens.Tone.secondary
        l.alignment = .right
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }()

    public let temperatureRow: DevelopSliderRow
    public let tintRow: DevelopSliderRow
    public let exposureRow: DevelopSliderRow
    public let contrastRow: DevelopSliderRow

    public let undoButton: StudioButton
    public let redoButton: StudioButton
    public let backButton: StudioButton

    public init(runtime: AppRuntime) {
        self.runtime = runtime
        self.viewportView = DevelopViewportNSView(runtime: runtime)
        self.temperatureRow = DevelopSliderRow(
            title: "Temp",
            paramId: RM_PARAM_TEMPERATURE,
            gestureSlot: 1,
            min: 2000,
            max: 15000,
            initial: 5500,
            decimals: 0,
            signed: false,
            unit: " K"
        )
        self.tintRow = DevelopSliderRow(
            title: "Tint",
            paramId: RM_PARAM_TINT,
            gestureSlot: 2,
            min: -150,
            max: 150,
            initial: 0,
            decimals: 0,
            signed: true
        )
        self.exposureRow = DevelopSliderRow(
            title: "Exposure",
            paramId: RM_PARAM_EXPOSURE,
            gestureSlot: 3,
            min: -5.0,
            max: 5.0,
            initial: 0.0,
            decimals: 2,
            signed: true
        )
        self.contrastRow = DevelopSliderRow(
            title: "Contrast",
            paramId: RM_PARAM_CONTRAST,
            gestureSlot: 4,
            min: -100,
            max: 100,
            initial: 0,
            decimals: 0,
            signed: true
        )
        self.undoButton = StudioButton(title: "Undo", style: .secondary)
        self.redoButton = StudioButton(title: "Redo", style: .secondary)
        self.backButton = StudioButton(title: "Library", style: .secondary)
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    public override func loadView() {
        let root = NSView(frame: NSRect(x: 0, y: 0, width: 1200, height: 760))
        root.wantsLayer = true
        root.layer?.backgroundColor = DesignTokens.Tone.deep.cgColor
        self.view = root

        let inspectorDivider = NSView()
        inspectorDivider.wantsLayer = true
        inspectorDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        inspectorDivider.translatesAutoresizingMaskIntoConstraints = false

        let statusDivider = NSView()
        statusDivider.wantsLayer = true
        statusDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        statusDivider.translatesAutoresizingMaskIntoConstraints = false

        let headerTitle = NSTextField(labelWithString: "Basic")
        headerTitle.font = DesignTokens.Font.section
        headerTitle.textColor = DesignTokens.Tone.bright
        headerTitle.translatesAutoresizingMaskIntoConstraints = false

        backButton.target = self
        backButton.action = #selector(handleBackToLibrary)
        backButton.setAccessibilityIdentifier("develop.backToLibrary")

        let wbHeading = makeGroupHeading("WHITE BALANCE")
        let toneHeading = makeGroupHeading("TONE")

        let cardDivider = NSView()
        cardDivider.wantsLayer = true
        cardDivider.layer?.backgroundColor = DesignTokens.Tone.outline.cgColor
        cardDivider.translatesAutoresizingMaskIntoConstraints = false

        for row in [temperatureRow, tintRow, exposureRow, contrastRow] {
            row.onUpdate = { [weak self] gestureId, param, value in
                guard let self else { return }
                self.runtime.updateDevelopGesture(id: gestureId, param: param, value: value)
            }
            row.onEnd = { [weak self] gestureId in
                guard let self else { return }
                self.runtime.endDevelopGesture(id: gestureId)
            }
        }

        undoButton.target = self
        undoButton.action = #selector(handleUndo)
        undoButton.setAccessibilityIdentifier("develop.undo")

        redoButton.target = self
        redoButton.action = #selector(handleRedo)
        redoButton.setAccessibilityIdentifier("develop.redo")

        let historyRow = NSStackView(views: [undoButton, redoButton])
        historyRow.orientation = .horizontal
        historyRow.distribution = .fillEqually
        historyRow.spacing = DesignTokens.Space.m
        historyRow.translatesAutoresizingMaskIntoConstraints = false

        stageStatusBar.addSubview(statusDivider)
        stageStatusBar.addSubview(fileNameLabel)
        stageStatusBar.addSubview(stageStatusLabel)

        basicCard.addSubview(wbHeading)
        basicCard.addSubview(temperatureRow)
        basicCard.addSubview(tintRow)
        basicCard.addSubview(cardDivider)
        basicCard.addSubview(toneHeading)
        basicCard.addSubview(exposureRow)
        basicCard.addSubview(contrastRow)

        inspectorView.addSubview(headerTitle)
        inspectorView.addSubview(basicCard)
        inspectorView.addSubview(historyRow)

        root.addSubview(viewportView)
        root.addSubview(overlayView)
        root.addSubview(stageStatusBar)
        root.addSubview(inspectorDivider)
        root.addSubview(inspectorView)

        NSLayoutConstraint.activate([
            viewportView.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            viewportView.trailingAnchor.constraint(equalTo: inspectorDivider.leadingAnchor),
            viewportView.topAnchor.constraint(equalTo: root.topAnchor),
            viewportView.bottomAnchor.constraint(equalTo: stageStatusBar.topAnchor),

            overlayView.leadingAnchor.constraint(equalTo: viewportView.leadingAnchor),
            overlayView.trailingAnchor.constraint(equalTo: viewportView.trailingAnchor),
            overlayView.topAnchor.constraint(equalTo: viewportView.topAnchor),
            overlayView.bottomAnchor.constraint(equalTo: viewportView.bottomAnchor),

            stageStatusBar.leadingAnchor.constraint(equalTo: root.leadingAnchor),
            stageStatusBar.trailingAnchor.constraint(equalTo: inspectorDivider.leadingAnchor),
            stageStatusBar.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            stageStatusBar.heightAnchor.constraint(equalToConstant: 28),

            statusDivider.leadingAnchor.constraint(equalTo: stageStatusBar.leadingAnchor),
            statusDivider.trailingAnchor.constraint(equalTo: stageStatusBar.trailingAnchor),
            statusDivider.topAnchor.constraint(equalTo: stageStatusBar.topAnchor),
            statusDivider.heightAnchor.constraint(equalToConstant: 1),

            fileNameLabel.leadingAnchor.constraint(equalTo: stageStatusBar.leadingAnchor, constant: 14),
            fileNameLabel.centerYAnchor.constraint(equalTo: stageStatusBar.centerYAnchor),

            stageStatusLabel.trailingAnchor.constraint(equalTo: stageStatusBar.trailingAnchor, constant: -14),
            stageStatusLabel.centerYAnchor.constraint(equalTo: stageStatusBar.centerYAnchor),

            inspectorDivider.trailingAnchor.constraint(equalTo: inspectorView.leadingAnchor),
            inspectorDivider.topAnchor.constraint(equalTo: root.topAnchor),
            inspectorDivider.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            inspectorDivider.widthAnchor.constraint(equalToConstant: 1),

            inspectorView.trailingAnchor.constraint(equalTo: root.trailingAnchor),
            inspectorView.topAnchor.constraint(equalTo: root.topAnchor),
            inspectorView.bottomAnchor.constraint(equalTo: root.bottomAnchor),
            inspectorView.widthAnchor.constraint(equalToConstant: 288),

            headerTitle.leadingAnchor.constraint(equalTo: inspectorView.leadingAnchor, constant: 16),
            headerTitle.topAnchor.constraint(equalTo: inspectorView.topAnchor, constant: 16),

            basicCard.leadingAnchor.constraint(equalTo: inspectorView.leadingAnchor, constant: 12),
            basicCard.trailingAnchor.constraint(equalTo: inspectorView.trailingAnchor, constant: -12),
            basicCard.topAnchor.constraint(equalTo: headerTitle.bottomAnchor, constant: 12),

            wbHeading.leadingAnchor.constraint(equalTo: basicCard.leadingAnchor, constant: 14),
            wbHeading.topAnchor.constraint(equalTo: basicCard.topAnchor, constant: 14),

            temperatureRow.leadingAnchor.constraint(equalTo: basicCard.leadingAnchor, constant: 14),
            temperatureRow.trailingAnchor.constraint(equalTo: basicCard.trailingAnchor, constant: -14),
            temperatureRow.topAnchor.constraint(equalTo: wbHeading.bottomAnchor, constant: 12),

            tintRow.leadingAnchor.constraint(equalTo: basicCard.leadingAnchor, constant: 14),
            tintRow.trailingAnchor.constraint(equalTo: basicCard.trailingAnchor, constant: -14),
            tintRow.topAnchor.constraint(equalTo: temperatureRow.bottomAnchor, constant: 14),

            cardDivider.leadingAnchor.constraint(equalTo: basicCard.leadingAnchor, constant: 14),
            cardDivider.trailingAnchor.constraint(equalTo: basicCard.trailingAnchor, constant: -14),
            cardDivider.topAnchor.constraint(equalTo: tintRow.bottomAnchor, constant: 16),
            cardDivider.heightAnchor.constraint(equalToConstant: 1),

            toneHeading.leadingAnchor.constraint(equalTo: basicCard.leadingAnchor, constant: 14),
            toneHeading.topAnchor.constraint(equalTo: cardDivider.bottomAnchor, constant: 14),

            exposureRow.leadingAnchor.constraint(equalTo: basicCard.leadingAnchor, constant: 14),
            exposureRow.trailingAnchor.constraint(equalTo: basicCard.trailingAnchor, constant: -14),
            exposureRow.topAnchor.constraint(equalTo: toneHeading.bottomAnchor, constant: 12),

            contrastRow.leadingAnchor.constraint(equalTo: basicCard.leadingAnchor, constant: 14),
            contrastRow.trailingAnchor.constraint(equalTo: basicCard.trailingAnchor, constant: -14),
            contrastRow.topAnchor.constraint(equalTo: exposureRow.bottomAnchor, constant: 14),
            contrastRow.bottomAnchor.constraint(equalTo: basicCard.bottomAnchor, constant: -16),

            historyRow.leadingAnchor.constraint(equalTo: inspectorView.leadingAnchor, constant: 12),
            historyRow.trailingAnchor.constraint(equalTo: inspectorView.trailingAnchor, constant: -12),
            historyRow.bottomAnchor.constraint(equalTo: inspectorView.bottomAnchor, constant: -14),
            historyRow.heightAnchor.constraint(equalToConstant: 28),
        ])
    }

    public func update(snapshot: WorkspaceSnapshot, surfaceChanged: Bool) {
        let dev = snapshot.develop
        fileNameLabel.stringValue = dev.fileName.isEmpty ? "No photo selected" : dev.fileName
        if let err = dev.error, !err.isEmpty {
            let status = dev.status.isEmpty ? err : dev.status
            stageStatusLabel.stringValue = status
            overlayView.setStatusBadge("Could not open photo: \(err)")
        } else if dev.renderFailed && !dev.loading {
            let status = dev.status.isEmpty ? "Preview render failed" : dev.status
            stageStatusLabel.stringValue = status
            overlayView.setStatusBadge("Preview render failed")
        } else {
            let status = dev.status.isEmpty ? (dev.loading ? "Loading RAW…" : "Ready") : dev.status
            stageStatusLabel.stringValue = status
            overlayView.setStatusBadge(dev.loading ? "Loading…" : nil)
        }
        viewportView.setHdrMasterDue(dev.hdrMasterDue)

        temperatureRow.syncFromCore(dev.temperatureSlider)
        tintRow.syncFromCore(dev.tintSlider)
        exposureRow.syncFromCore(dev.exposureSlider)
        contrastRow.syncFromCore(dev.contrastSlider)
        undoButton.isEnabled = dev.canUndo
        redoButton.isEnabled = dev.canRedo

        if surfaceChanged {
            viewportView.presentNow()
        }
    }

    private func makeGroupHeading(_ text: String) -> NSTextField {
        let l = NSTextField(labelWithString: text)
        l.font = DesignTokens.Font.micro
        l.textColor = DesignTokens.Tone.faint
        l.translatesAutoresizingMaskIntoConstraints = false
        return l
    }

    @objc private func handleBackToLibrary() {
        runtime.backToLibrary()
    }

    @objc private func handleUndo() {
        runtime.undo()
    }

    @objc private func handleRedo() {
        runtime.redo()
    }
}
