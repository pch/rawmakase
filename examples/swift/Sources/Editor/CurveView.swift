// The point tone curve: drawn from the samples the library evaluated, its
// points dragged and added through the editor. Click or tap to add a point and
// drag it; double-click or double-tap a point to remove it.
import RawmakaseBinding
import SwiftUI

struct CurveView: View {
    let curve: Curve
    let model: EditorModel
    /// The point being dragged.
    @State private var dragging: UInt32?
    /// Whether a drag is under way: SwiftUI resets it when a drag ends and when
    /// the system cancels one, which never calls `onEnded`.
    @GestureState private var held = false

    private func letGo() {
        guard dragging != nil else { return }
        dragging = nil
        model.release()
    }

    /// How near, in points, a touch must be to a point to take it: half of
    /// the 44-point target the system's guidelines give a finger.
    private let reach: CGFloat = 22

    var body: some View {
        GeometryReader { geometry in
            let size = geometry.size
            Canvas { context, _ in
                var grid = Path()
                for quarter in 1..<4 {
                    let at = CGFloat(quarter) / 4
                    grid.move(to: CGPoint(x: at * size.width, y: 0))
                    grid.addLine(to: CGPoint(x: at * size.width, y: size.height))
                    grid.move(to: CGPoint(x: 0, y: at * size.height))
                    grid.addLine(to: CGPoint(x: size.width, y: at * size.height))
                }
                context.stroke(grid, with: .color(.secondary.opacity(0.3)))
                var line = Path()
                for (i, sample) in curve.samples.enumerated() {
                    let point = place(sample, in: size)
                    if i == 0 { line.move(to: point) } else { line.addLine(to: point) }
                }
                context.stroke(line, with: .color(.primary), lineWidth: 1.5)
                for point in curve.points {
                    let at = place(point, in: size)
                    context.fill(
                        Path(ellipseIn: CGRect(x: at.x - 5, y: at.y - 5, width: 10, height: 10)),
                        with: .color(.primary))
                }
            }
            .background(.quaternary.opacity(0.3))
            .contentShape(Rectangle())
            .accessibilityElement()
            .accessibilityLabel("Tone curve")
            .gesture(
                DragGesture(minimumDistance: 0)
                    .updating($held) { _, held, _ in held = true }
                    .onChanged { drag in
                        let (x, y) = unit(drag.location, in: size)
                        if let index = dragging {
                            model.curveMove(index, x: x, y: y)
                        } else {
                            dragging =
                                nearest(drag.startLocation, in: size)
                                ?? model.curveInsert(x: x, y: y)
                        }
                    }
                    // A drag that ends lets go of its point at once, as one
                    // History step; one the system cancels never ends, and
                    // `held` resetting does it.
                    .onEnded { _ in letGo() }
            )
            .onChange(of: held) { _, held in if !held { letGo() } }
            // Taken away mid-drag (the window turned, the panel switched),
            // where `held` can no longer change.
            .onDisappear { letGo() }
            .simultaneousGesture(
                SpatialTapGesture(count: 2).onEnded { tap in
                    if let index = nearest(tap.location, in: size) { model.curveRemove(index) }
                })
        }
    }

    private func place(_ point: CurvePoint, in size: CGSize) -> CGPoint {
        CGPoint(x: CGFloat(point.x) * size.width, y: (1 - CGFloat(point.y)) * size.height)
    }

    private func unit(_ location: CGPoint, in size: CGSize) -> (Float, Float) {
        let x = min(max(location.x / size.width, 0), 1)
        let y = min(max(1 - location.y / size.height, 0), 1)
        return (Float(x), Float(y))
    }

    private func nearest(_ location: CGPoint, in size: CGSize) -> UInt32? {
        let distances = curve.points.enumerated().map { i, point in
            let at = place(point, in: size)
            return (i, hypot(at.x - location.x, at.y - location.y))
        }
        guard let (index, distance) = distances.min(by: { $0.1 < $1.1 }), distance <= reach
        else { return nil }
        return UInt32(index)
    }
}
