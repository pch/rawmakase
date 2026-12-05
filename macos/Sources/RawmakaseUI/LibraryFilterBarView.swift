import AppKit
import RawmakaseCore
import SwiftUI

/// Native macOS Library Filter Bar using authentic AppKit/SwiftUI controls:
/// Segmented View Switcher (`G`/`E`/`C`/`N`), Flag / Min-Star / Color-Label
/// filters, native `NSSearchField`, collapsible Metadata Facets strip, native
/// Sort `Picker`, direction button, and Grid cell style toggle (`J`).
struct LibraryFilterBarView: View {
    let runtime: AppRuntime
    var model: LibrarySidebarModel

    @State private var searchText: String = ""
    @State private var showFacets: Bool = false

    private static let colorLabels: [(key: String, title: String)] = [
        ("red", "Red"),
        ("yellow", "Yellow"),
        ("green", "Green"),
        ("blue", "Blue"),
        ("purple", "Purple"),
    ]

    private static let sortChoices: [(id: String, title: String)] = [
        ("capture_time", "Capture Time"),
        ("filename", "File Name"),
        ("rating", "Rating"),
        ("flag", "Pick Flag"),
        ("label", "Color Label"),
        ("edit_time", "Edit Time"),
        ("added", "Added Order"),
    ]

    var body: some View {
        let snap = model.snapshot
        let filters = snap?.filters
        let currentView = snap?.view ?? "grid"
        let currentSort = filters?.sort ?? "capture_time"

        VStack(spacing: 0) {
            HStack(spacing: 8) {
                // Native macOS segmented view switcher: Grid (G), Loupe (E), Compare (C), Survey (N)
                Picker("View", selection: Binding(
                    get: { currentView },
                    set: { next in
                        runtime.dispatchCommand(["type": "set_library_view", "view": next])
                    }
                )) {
                    Image(systemName: "square.grid.2x2")
                        .help("Grid · G")
                        .tag("grid")
                    Image(systemName: "photo")
                        .help("Loupe · E")
                        .tag("loupe")
                    Image(systemName: "rectangle.split.2x1")
                        .help("Compare · C")
                        .tag("compare")
                    Image(systemName: "rectangle.grid.2x2")
                        .help("Survey · N")
                        .tag("survey")
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)
                .frame(width: 132)
                .accessibilityIdentifier("library.view.switcher")

                Divider().frame(height: 16)

                // Flag filter buttons (native bordered / prominent toggles)
                HStack(spacing: 2) {
                    flagFilterButton(flag: 1, icon: "flag.fill", help: "Picked", active: filters?.flag == 1)
                    flagFilterButton(flag: 0, icon: "flag", help: "Unflagged", active: filters?.flag == 0)
                    flagFilterButton(flag: -1, icon: "xmark.circle", help: "Rejected", active: filters?.flag == -1)
                }

                // Star rating >= N
                HStack(spacing: 1) {
                    let minR = filters?.minRating ?? 0
                    ForEach(1...5, id: \.self) { star in
                        Button {
                            let next: Int? = (minR == star) ? nil : star
                            var payload: [String: Any] = ["type": "set_filter_min_rating"]
                            if let next { payload["rating"] = next }
                            runtime.dispatchCommand(payload)
                        } label: {
                            Image(systemName: star <= minR ? "star.fill" : "star")
                                .font(.system(size: 10))
                                .foregroundStyle(
                                    star <= minR
                                        ? DesignTokens.color(DesignTokens.warning)
                                        : Color.secondary
                                )
                                .frame(width: 14, height: 22)
                        }
                        .buttonStyle(.borderless)
                        .accessibilityIdentifier("library.filter.star.\(star)")
                    }
                }

                // Color label dots
                HStack(spacing: 4) {
                    let activeLabels = Set(filters?.labels ?? [])
                    ForEach(Self.colorLabels, id: \.key) { item in
                        let isSelected = activeLabels.contains(item.key)
                        let swatch = DesignTokens.ColorLabel.swiftUIColor(for: item.key) ?? .gray
                        Button {
                            runtime.dispatchCommand([
                                "type": "toggle_filter_label",
                                "label": item.key,
                            ])
                        } label: {
                            Circle()
                                .fill(swatch.opacity(isSelected ? 1.0 : 0.45))
                                .frame(width: 10, height: 10)
                                .overlay(
                                    Circle()
                                        .stroke(isSelected ? Color.white : Color.clear, lineWidth: 1.5)
                                )
                        }
                        .buttonStyle(.plain)
                        .help("Filter \(item.title)")
                        .accessibilityIdentifier("library.filter.label.\(item.key)")
                    }
                }

                // Real native NSSearchField
                NativeSearchField(
                    placeholder: "Search…",
                    text: $searchText,
                    runtime: runtime,
                    accessibilityId: "library.filter.search"
                )
                .frame(minWidth: 104, maxWidth: 180, minHeight: 22, maxHeight: 22)
                .onChange(of: searchText) { _, newValue in
                    if newValue != (model.snapshot?.filters.query ?? "") {
                        runtime.dispatchCommand([
                            "type": "set_filter_query",
                            "query": newValue,
                        ])
                    }
                }

                // Metadata facets toggle (native button)
                Toggle(isOn: $showFacets) {
                    Label("Metadata", systemImage: "line.3.horizontal.decrease.circle")
                }
                .toggleStyle(.button)
                .controlSize(.small)
                .accessibilityIdentifier("library.filter.facetsToggle")

                if (filters?.activeCount ?? 0) > 0 {
                    Button("Clear") {
                        searchText = ""
                        runtime.dispatchCommand(["type": "clear_filters"])
                    }
                    .buttonStyle(.borderless)
                    .controlSize(.small)
                    .foregroundStyle(DesignTokens.color(DesignTokens.warning))
                    .accessibilityIdentifier("library.filter.clear")
                }

                Spacer(minLength: 4)

                // Native macOS Sort pop-up menu
                Picker("Sort", selection: Binding(
                    get: { currentSort },
                    set: { opt in
                        runtime.dispatchCommand(["type": "set_sort", "sort": opt])
                    }
                )) {
                    ForEach(Self.sortChoices, id: \.id) { opt in
                        Text(opt.title).tag(opt.id)
                    }
                }
                .pickerStyle(.menu)
                .labelsHidden()
                .controlSize(.small)
                .frame(width: 118)
                .accessibilityIdentifier("library.filter.sort")

                Button {
                    let rev = !(filters?.reverse ?? false)
                    runtime.dispatchCommand([
                        "type": "set_sort",
                        "sort": currentSort,
                        "reverse": rev,
                    ])
                } label: {
                    Image(systemName: (filters?.reverse ?? false) ? "arrow.down" : "arrow.up")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .help((filters?.reverse ?? false) ? "Descending" : "Ascending")
                .accessibilityIdentifier("library.filter.sortDirection")

                Button {
                    runtime.dispatchCommand(["type": "cycle_grid_cell_style"])
                } label: {
                    Image(systemName: "rectangle.grid.3x2")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .help("Cycle Cell Style · J")
                .accessibilityIdentifier("library.filter.cellStyle")
            }
            .padding(.horizontal, 10)
            .frame(height: 36)
            .background(DesignTokens.color(DesignTokens.Tone.bar))

            if showFacets, let facets = snap?.facets, !facets.isEmpty {
                Divider()
                facetsStrip(facets)
            }

            Divider()
        }
        .onChange(of: model.snapshot?.filters.query ?? "") { _, coreQuery in
            if coreQuery != searchText {
                searchText = coreQuery
            }
        }
    }

    private func facetsStrip(_ facets: [FacetGroup]) -> some View {
        HStack(alignment: .top, spacing: 10) {
            ForEach(facets) { col in
                facetColumn(col)
            }
        }
        .padding(8)
        .background(DesignTokens.color(DesignTokens.Tone.window))
    }

    private func facetColumn(_ col: FacetGroup) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack {
                Text(col.title.uppercased())
                    .font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                if col.values.contains(where: \.selected) {
                    Button("All") {
                        runtime.dispatchCommand([
                            "type": "toggle_metadata_facet",
                            "attribute": col.attribute,
                        ])
                    }
                    .buttonStyle(.borderless)
                    .font(.system(size: 9, weight: .medium))
                }
            }
            .padding(.horizontal, 6)
            .padding(.top, 4)

            ScrollView(.vertical, showsIndicators: true) {
                VStack(spacing: 1) {
                    ForEach(col.values) { val in
                        facetRow(attribute: col.attribute, val: val)
                    }
                }
                .padding(.horizontal, 3)
                .padding(.bottom, 4)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: 116)
        .background(
            RoundedRectangle(cornerRadius: 6)
                .fill(DesignTokens.color(DesignTokens.Tone.field))
        )
    }

    private func facetRow(attribute: String, val: FacetValue) -> some View {
        let fg: Color = val.selected ? .white : .primary
        let countFg: Color = val.selected ? Color.white.opacity(0.85) : .secondary
        return Button {
            var payload: [String: Any] = [
                "type": "toggle_metadata_facet",
                "attribute": attribute,
            ]
            if let raw = val.rawValue {
                payload["value"] = raw
            }
            runtime.dispatchCommand(payload)
        } label: {
            HStack {
                Text(val.label)
                    .font(.system(size: 11, weight: val.selected ? .medium : .regular))
                    .foregroundStyle(fg)
                    .lineLimit(1)
                Spacer(minLength: 4)
                Text("\(val.count)")
                    .font(.system(size: 10).monospacedDigit())
                    .foregroundStyle(countFg)
            }
            .padding(.horizontal, 6)
            .frame(height: 20)
            .background(
                RoundedRectangle(cornerRadius: 4)
                    .fill(val.selected ? Color.accentColor : Color.clear)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func flagFilterButton(flag: Int, icon: String, help: String, active: Bool) -> some View {
        Toggle(isOn: Binding(
            get: { active },
            set: { _ in
                let next: Int? = active ? nil : flag
                var payload: [String: Any] = ["type": "set_filter_flag"]
                if let next { payload["flag"] = next }
                runtime.dispatchCommand(payload)
            }
        )) {
            Image(systemName: icon)
        }
        .toggleStyle(.button)
        .controlSize(.small)
        .help("Filter \(help)")
        .accessibilityIdentifier("library.filter.flag.\(flag)")
    }
}
