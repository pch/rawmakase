import AppKit
import RawmakaseCore
import SwiftUI

/// Compact top Library Filter Bar: Grid/Loupe/Compare/Survey switcher, Flag /
/// Min-Star / Color-Label / Text Search filters, collapsible Metadata facets
/// strip, Sort order & direction, and Grid cell style toggle (`J`).
struct LibraryFilterBarView: View {
    let runtime: AppRuntime
    var model: LibrarySidebarModel

    @State private var searchText: String = ""
    @State private var showFacets: Bool = false
    @FocusState private var searchFocused: Bool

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
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                // View switcher: Grid (G), Loupe (E), Compare (C), Survey (N)
                HStack(spacing: 2) {
                    viewButton("grid", icon: "square.grid.2x2", help: "Grid (G)", active: (snap?.view ?? "grid") == "grid")
                    viewButton("loupe", icon: "photo", help: "Loupe (E)", active: snap?.view == "loupe")
                    viewButton("compare", icon: "rectangle.split.2x1", help: "Compare (C)", active: snap?.view == "compare")
                    viewButton("survey", icon: "rectangle.grid.2x2", help: "Survey (N)", active: snap?.view == "survey")
                }
                .padding(2)
                .background(
                    RoundedRectangle(cornerRadius: 6)
                        .fill(DesignTokens.color(DesignTokens.Tone.field))
                        .overlay(
                            RoundedRectangle(cornerRadius: 6)
                                .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
                        )
                )

                Divider()
                    .frame(height: 16)
                    .overlay(DesignTokens.color(DesignTokens.Tone.outline))

                // Flag filter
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
                                        : DesignTokens.color(DesignTokens.Tone.faint)
                                )
                                .frame(width: 14, height: 22)
                        }
                        .buttonStyle(.plain)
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
                                        .stroke(
                                            isSelected ? DesignTokens.color(DesignTokens.Tone.bright) : Color.clear,
                                            lineWidth: 1.5
                                        )
                                )
                        }
                        .buttonStyle(.plain)
                        .help("Filter \(item.title)")
                        .accessibilityIdentifier("library.filter.label.\(item.key)")
                    }
                }

                // Search text field (strictly syncs hostState.textFocused)
                HStack(spacing: 5) {
                    Image(systemName: "magnifyingglass")
                        .font(.system(size: 11))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                    TextField("Search…", text: $searchText)
                        .textFieldStyle(.plain)
                        .font(.system(size: 12))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.bright))
                        .focused($searchFocused)
                        .onChange(of: searchText) { _, newValue in
                            if newValue != (model.snapshot?.filters.query ?? "") {
                                runtime.dispatchCommand([
                                    "type": "set_filter_query",
                                    "query": newValue,
                                ])
                            }
                        }
                        .accessibilityIdentifier("library.filter.search")
                    if !searchText.isEmpty {
                        Button {
                            searchText = ""
                            runtime.dispatchCommand(["type": "set_filter_query", "query": ""])
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.system(size: 10))
                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.horizontal, 7)
                .frame(minWidth: 96, maxWidth: 180, minHeight: 24, maxHeight: 24)
                .background(
                    RoundedRectangle(cornerRadius: 5)
                        .fill(DesignTokens.color(DesignTokens.Tone.field))
                        .overlay(
                            RoundedRectangle(cornerRadius: 5)
                                .stroke(
                                    searchFocused
                                        ? DesignTokens.color(DesignTokens.accentHover)
                                        : DesignTokens.color(DesignTokens.Tone.outline),
                                    lineWidth: 1
                                )
                        )
                )

                // Metadata facets toggle
                Button {
                    showFacets.toggle()
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "line.3.horizontal.decrease.circle")
                            .font(.system(size: 11))
                        Text("Metadata")
                            .font(.system(size: 11, weight: .medium))
                    }
                    .padding(.horizontal, 7)
                    .frame(height: 24)
                    .background(
                        RoundedRectangle(cornerRadius: 5)
                            .fill(showFacets ? DesignTokens.color(DesignTokens.accent) : DesignTokens.color(DesignTokens.Tone.raised))
                            .overlay(
                                RoundedRectangle(cornerRadius: 5)
                                    .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
                            )
                    )
                    .foregroundStyle(DesignTokens.color(DesignTokens.Tone.strong))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("library.filter.facetsToggle")

                if (filters?.activeCount ?? 0) > 0 {
                    Button {
                        searchText = ""
                        runtime.dispatchCommand(["type": "clear_filters"])
                    } label: {
                        Text("Clear")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(DesignTokens.color(DesignTokens.warning))
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("library.filter.clear")
                }

                Spacer(minLength: 4)

                // Sort menu + direction
                let currentSort = filters?.sort ?? "capture_time"
                let sortTitle = Self.sortChoices.first(where: { $0.id == currentSort })?.title ?? "Capture Time"
                Menu {
                    ForEach(Self.sortChoices, id: \.id) { opt in
                        Button {
                            runtime.dispatchCommand([
                                "type": "set_sort",
                                "sort": opt.id,
                            ])
                        } label: {
                            HStack {
                                Text(opt.title)
                                if opt.id == currentSort {
                                    Image(systemName: "checkmark")
                                }
                            }
                        }
                    }
                } label: {
                    Text("Sort: \(sortTitle)")
                        .font(.system(size: 11))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))
                        .padding(.horizontal, 7)
                        .frame(height: 24)
                        .background(
                            RoundedRectangle(cornerRadius: 5)
                                .fill(DesignTokens.color(DesignTokens.Tone.raised))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 5)
                                        .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
                                )
                        )
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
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
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))
                        .frame(width: 24, height: 24)
                        .background(
                            RoundedRectangle(cornerRadius: 5)
                                .fill(DesignTokens.color(DesignTokens.Tone.raised))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 5)
                                        .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
                                )
                        )
                }
                .buttonStyle(.plain)
                .help("Reverse Sort Direction")
                .accessibilityIdentifier("library.filter.sortDirection")

                // Grid cell style button (J)
                Button {
                    runtime.dispatchCommand(["type": "cycle_grid_cell_style"])
                } label: {
                    Image(systemName: "info.square")
                        .font(.system(size: 11))
                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))
                        .frame(width: 24, height: 24)
                        .background(
                            RoundedRectangle(cornerRadius: 5)
                                .fill(DesignTokens.color(DesignTokens.Tone.raised))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 5)
                                        .stroke(DesignTokens.color(DesignTokens.Tone.outline), lineWidth: 1)
                                )
                        )
                }
                .buttonStyle(.plain)
                .help("Cycle Cell Style (J)")
                .accessibilityIdentifier("library.filter.cellStyle")
            }
            .padding(.horizontal, 12)
            .frame(height: 36)
            .background(DesignTokens.color(DesignTokens.Tone.bar))

            if showFacets, let facets = snap?.facets, !facets.isEmpty {
                Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))
                HStack(alignment: .top, spacing: 10) {
                    ForEach(facets) { group in
                        VStack(alignment: .leading, spacing: 4) {
                            Text(group.title.uppercased())
                                .font(.system(size: 9, weight: .semibold))
                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.faint))
                            ScrollView(.vertical, showsIndicators: false) {
                                VStack(alignment: .leading, spacing: 2) {
                                    if group.values.isEmpty {
                                        Text("None")
                                            .font(.system(size: 11))
                                            .foregroundStyle(DesignTokens.color(DesignTokens.Tone.muted))
                                    } else {
                                        ForEach(group.values) { val in
                                            Button {
                                                var payload: [String: Any] = [
                                                    "type": "toggle_metadata_facet",
                                                    "attribute": group.attribute,
                                                ]
                                                if let raw = val.rawValue {
                                                    payload["value"] = raw
                                                }
                                                runtime.dispatchCommand(payload)
                                            } label: {
                                                HStack(spacing: 4) {
                                                    Text(val.label)
                                                        .font(.system(size: 11))
                                                        .lineLimit(1)
                                                    Spacer(minLength: 4)
                                                    Text("\(val.count)")
                                                        .font(.system(size: 10).monospacedDigit())
                                                        .foregroundStyle(DesignTokens.color(DesignTokens.Tone.secondary))
                                                }
                                                .padding(.horizontal, 6)
                                                .frame(height: 20)
                                                .background(
                                                    RoundedRectangle(cornerRadius: 4)
                                                        .fill(val.selected ? DesignTokens.color(DesignTokens.accent) : Color.clear)
                                                )
                                                .foregroundStyle(DesignTokens.color(DesignTokens.Tone.text))
                                            }
                                            .buttonStyle(.plain)
                                        }
                                    }
                                }
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(height: 92)
                .background(DesignTokens.color(DesignTokens.Tone.window))
            }

            Divider().overlay(DesignTokens.color(DesignTokens.Tone.outline))
        }
        .onChange(of: searchFocused) { _, focused in
            runtime.hostState.textFocused = focused
        }
        .onChange(of: model.snapshot?.filters.query) { _, latest in
            if let latest, !searchFocused, latest != searchText {
                searchText = latest
            }
        }
    }

    private func viewButton(_ id: String, icon: String, help: String, active: Bool) -> some View {
        Button {
            runtime.dispatchCommand(["type": "set_library_view", "view": id])
        } label: {
            Image(systemName: icon)
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(
                    active
                        ? DesignTokens.color(DesignTokens.Tone.bright)
                        : DesignTokens.color(DesignTokens.Tone.secondary)
                )
                .frame(width: 24, height: 20)
                .background(
                    RoundedRectangle(cornerRadius: 4)
                        .fill(active ? DesignTokens.color(DesignTokens.accent) : Color.clear)
                )
        }
        .buttonStyle(.plain)
        .help(help)
        .accessibilityIdentifier("library.view.\(id)")
    }

    private func flagFilterButton(flag: Int32, icon: String, help: String, active: Bool) -> some View {
        Button {
            var payload: [String: Any] = ["type": "set_filter_flag"]
            if !active {
                payload["flag"] = Int(flag)
            }
            runtime.dispatchCommand(payload)
        } label: {
            Image(systemName: icon)
                .font(.system(size: 11))
                .foregroundStyle(
                    active
                        ? (flag < 0 ? DesignTokens.color(DesignTokens.danger) : DesignTokens.color(DesignTokens.Tone.bright))
                        : DesignTokens.color(DesignTokens.Tone.muted)
                )
                .frame(width: 22, height: 22)
                .background(
                    RoundedRectangle(cornerRadius: 4)
                        .fill(active ? DesignTokens.color(DesignTokens.accent) : Color.clear)
                )
        }
        .buttonStyle(.plain)
        .help("Filter \(help)")
        .accessibilityIdentifier("library.filter.flag.\(flag)")
    }
}
