import SwiftUI

/// The harness's SVG render (top, front, right and isometric views in four
/// quadrants), parsed into line sets so the app can draw them in its own style.
struct Drawing: Sendable, Equatable {
    enum View: Int, CaseIterable, Identifiable, Sendable {
        case top, front, right, iso

        var id: Int { rawValue }

        var title: String {
            switch self {
            case .top: "TOP"
            case .front: "FRONT"
            case .right: "RIGHT"
            case .iso: "ISO"
            }
        }

        var axes: String {
            switch self {
            case .top: "X → · Y ↑"
            case .front: "X → · Z ↑"
            case .right: "Y → · Z ↑"
            case .iso: "ISOMETRIC"
            }
        }

        /// Model axes along the view's right and up directions, for orthographic views.
        var modelAxes: (right: Int, up: Int, normal: Int)? {
            switch self {
            case .top: (0, 1, 2)
            case .front: (0, 2, 1)
            case .right: (1, 2, 0)
            case .iso: nil
            }
        }
    }

    struct Lines: Sendable, Equatable {
        var polylines: [[CGPoint]] = []
        var bounds = CGRect.null
    }

    private(set) var views: [Lines] = Array(repeating: Lines(), count: 4)

    var isEmpty: Bool { views.allSatisfy { $0.polylines.isEmpty } }
    var segmentCount: Int { views[View.iso.rawValue].polylines.count }

    init(svg data: Data) {
        let text = String(decoding: data, as: UTF8.self)
        let cell: CGFloat = 400
        var cursor = text.startIndex
        while let start = text.range(of: "points=\"", range: cursor..<text.endIndex),
              let end = text.range(of: "\"", range: start.upperBound..<text.endIndex) {
            cursor = end.upperBound
            let points = text[start.upperBound..<end.lowerBound].split(separator: " ").compactMap { pair -> CGPoint? in
                let parts = pair.split(separator: ",")
                guard parts.count == 2, let x = Double(parts[0]), let y = Double(parts[1]) else { return nil }
                return CGPoint(x: x, y: y)
            }
            guard let first = points.first, points.count > 1 else { continue }
            let column = first.x >= cell ? 1 : 0
            let row = first.y >= cell ? 1 : 0
            let index = row * 2 + column
            let origin = CGPoint(x: CGFloat(column) * cell, y: CGFloat(row) * cell)
            let local = points.map { CGPoint(x: $0.x - origin.x, y: $0.y - origin.y) }
            if local.count == 2, local[0] == local[1] { continue }
            views[index].polylines.append(local)
            for point in local {
                views[index].bounds = views[index].bounds.union(CGRect(origin: point, size: .zero))
            }
        }
    }

    func lines(_ view: View) -> Lines { views[view.rawValue] }
}

/// The part viewport. Its look follows the theme: a drafting sheet, a CAD
/// viewport, a field view or a point cloud, all drawn from the harness render.
struct DrawingViewport: View {
    let drawing: Drawing?
    let inspection: InspectionReport?
    var placeholder: String = "No drawing yet"
    var isWorking = false
    @Binding var selectedFeature: String?
    /// A feature pointed at elsewhere (a table row); drawn as if selected while hovered.
    var hoveredFeature: String?
    @State private var view: ViewChoice = .initial
    @State private var zoom: CGFloat = 1
    @State private var pan: CGSize = .zero
    @State private var dragStart: CGSize = .zero
    @State private var pinchStart: CGFloat = 1
    private let spec = ThemeSpec.current

    enum ViewChoice: Hashable {
        case single(Drawing.View)
        case sheet
        case quad

        /// Drafting themes open on the multi-view sheet; others on the isometric view.
        static var initial: ViewChoice { ThemeSpec.current.viewport == .drawing ? .sheet : .single(.iso) }
    }

    var body: some View {
        ZStack(alignment: .topLeading) {
            ViewportBackground()
            content
            controls
        }
        .clipShape(RoundedRectangle(cornerRadius: Metric.radius, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Metric.radius, style: .continuous).strokeBorder(spec.cardBorder))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Part drawing")
    }

    @ViewBuilder private var content: some View {
        if let drawing, !drawing.isEmpty {
            canvasArea(drawing)
                .gesture(dragGesture)
                .simultaneousGesture(pinchGesture)
                .onTapGesture(count: 2) { resetView() }
        } else {
            VStack(spacing: 10) {
                if isWorking {
                    Spinner(size: 16)
                    MonoLabel("Drawing the part…")
                } else {
                    Image(systemName: "cube.transparent").font(.system(size: 30, weight: .thin)).foregroundStyle(Palette.tertiary)
                    MonoLabel(placeholder)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    @ViewBuilder private func canvasArea(_ drawing: Drawing) -> some View {
        switch view {
        case .single(let single):
            PartCanvas(lines: drawing.lines(single), view: single, inspection: inspection,
                       selectedFeature: hoveredFeature ?? selectedFeature, zoom: zoom, pan: pan, detailed: true)
        case .sheet:
            GeometryReader { proxy in
                let height = proxy.size.height
                let column = CGSize(width: proxy.size.width * 0.58, height: height)
                let top = drawing.lines(.top).bounds, front = drawing.lines(.front).bounds
                // The rows follow the two views' heights, so a part that is not a thin plate is not squeezed.
                let rows = SheetLayout.rows(height: Double(height), topHeight: top.isNull ? 0 : Double(top.height),
                                            frontHeight: front.isNull ? 0 : Double(front.height), inset: 54)
                // Top and front share one scale so they align, as on a drawing.
                let shared = min(
                    PartCanvas.fitScale(drawing.lines(.top), in: CGSize(width: column.width, height: rows.top), inset: 54),
                    PartCanvas.fitScale(drawing.lines(.front), in: CGSize(width: column.width, height: rows.front), inset: 54)
                )
                HStack(spacing: 0) {
                    VStack(spacing: 0) {
                        labelled(drawing, .top, scale: shared).frame(height: rows.top)
                        labelled(drawing, .front, scale: shared).frame(height: rows.front)
                    }
                    .frame(width: column.width)
                    labelled(drawing, .iso, scale: nil).frame(width: proxy.size.width * 0.42, height: height * 0.64)
                        .frame(maxHeight: .infinity, alignment: .top)
                }
            }
            .padding(.top, 44)
            .padding(.bottom, 26)
        case .quad:
            VStack(spacing: 1) {
                HStack(spacing: 1) { quadCell(drawing, .top); quadCell(drawing, .front) }
                HStack(spacing: 1) { quadCell(drawing, .right); quadCell(drawing, .iso) }
            }
            .background(Palette.hairline)
        }
    }

    private func labelled(_ drawing: Drawing, _ single: Drawing.View, scale: CGFloat?) -> some View {
        ZStack(alignment: .topLeading) {
            PartCanvas(lines: drawing.lines(single), view: single, inspection: inspection,
                       selectedFeature: hoveredFeature ?? selectedFeature, zoom: zoom, pan: pan, detailed: true, fixedScale: scale, inset: 54)
            MonoLabel("\(single.title) · \(single.axes)").padding(.leading, 18)
        }
    }

    private func quadCell(_ drawing: Drawing, _ single: Drawing.View) -> some View {
        ZStack(alignment: .bottomLeading) {
            ViewportBackground()
            PartCanvas(lines: drawing.lines(single), view: single, inspection: inspection,
                       selectedFeature: hoveredFeature ?? selectedFeature, zoom: zoom, pan: pan, detailed: false)
            MonoLabel(single.title).padding(10)
        }
        .contentShape(Rectangle())
        .onTapGesture(count: 2) { view = .single(single) }
    }

    private var options: [(ViewChoice, String)] {
        var list: [(ViewChoice, String)] = []
        if spec.viewport == .drawing { list.append((.sheet, "SHEET")) }
        list += [(.single(.iso), "ISO"), (.single(.top), "TOP"), (.single(.front), "FRONT"), (.single(.right), "RIGHT"), (.quad, "4-UP")]
        return list
    }

    private var controls: some View {
        VStack {
            HStack(alignment: .top) {
                Segmented(options: options, selection: $view).disabled(drawing == nil)
                Spacer()
                if spec.viewport == .cad { ViewCube().padding(.trailing, 6) }
                HStack(spacing: 4) {
                    // The buttons and a pinch share one base, so the next pinch starts where the buttons left off.
                    IconButton(systemImage: "minus.magnifyingglass", label: "Zoom out") { zoom = max(0.4, zoom / 1.25); pinchStart = zoom }
                    IconButton(systemImage: "plus.magnifyingglass", label: "Zoom in") { zoom = min(8, zoom * 1.25); pinchStart = zoom }
                    IconButton(systemImage: "arrow.up.left.and.down.right.and.arrow.up.right.and.down.left",
                               label: "Fit to view") { resetView() }
                }
                .disabled(drawing == nil)
            }
            Spacer()
            HStack(alignment: .bottom) {
                if case .single(let single) = view {
                    VStack(alignment: .leading, spacing: 4) {
                        MonoLabel(single.axes, color: Palette.secondary)
                        AxisGizmo(view: single)
                    }
                }
                Spacer()
                MonoLabel("Display only · not evidence")
            }
        }
        .padding(12)
    }

    private var dragGesture: some Gesture {
        DragGesture(minimumDistance: 2)
            .onChanged { value in
                pan = CGSize(width: dragStart.width + value.translation.width,
                             height: dragStart.height + value.translation.height)
            }
            .onEnded { _ in dragStart = pan }
    }

    private var pinchGesture: some Gesture {
        MagnificationGesture()
            .onChanged { value in zoom = min(8, max(0.4, pinchStart * value)) }
            .onEnded { _ in pinchStart = zoom }
    }

    private func resetView() {
        withAnimation(.easeOut(duration: 0.2)) {
            zoom = 1
            pan = .zero
        }
        dragStart = .zero
        pinchStart = 1
    }
}

/// The surface behind the drawing for the active theme.
struct ViewportBackground: View {
    private let spec = ThemeSpec.current

    var body: some View {
        ZStack {
            switch spec.viewport {
            case .drawing:
                spec.paper
                DotGrid(step: 16, radius: 0.6, color: spec.grid)
            case .cad:
                LinearGradient(colors: [spec.viewportTop, spec.viewportBottom], startPoint: .top, endPoint: .bottom)
            case .field:
                RadialGradient(colors: [spec.viewportTop, spec.viewportBottom], center: .center, startRadius: 0, endRadius: 520)
                DotGrid(step: 48, radius: 0, color: spec.grid, lines: true)
            case .stipple:
                spec.paper
                DotGrid(step: 22, radius: 0.7, color: spec.grid)
            }
        }
        .allowsHitTesting(false)
    }
}

struct DotGrid: View {
    let step: CGFloat
    let radius: CGFloat
    let color: Color
    var lines = false

    var body: some View {
        Canvas { context, size in
            var path = Path()
            if lines {
                var x: CGFloat = 0
                while x <= size.width { path.move(to: CGPoint(x: x, y: 0)); path.addLine(to: CGPoint(x: x, y: size.height)); x += step }
                var y: CGFloat = 0
                while y <= size.height { path.move(to: CGPoint(x: 0, y: y)); path.addLine(to: CGPoint(x: size.width, y: y)); y += step }
                context.stroke(path, with: .color(color), lineWidth: 0.5)
                return
            }
            var x: CGFloat = 0
            while x <= size.width {
                var y: CGFloat = 0
                while y <= size.height {
                    path.addEllipse(in: CGRect(x: x - radius, y: y - radius, width: radius * 2, height: radius * 2))
                    y += step
                }
                x += step
            }
            context.fill(path, with: .color(color))
        }
    }
}

/// Draws one view in the theme's style, with dimensions and feature marks.
private struct PartCanvas: View {
    let lines: Drawing.Lines
    let view: Drawing.View
    let inspection: InspectionReport?
    let selectedFeature: String?
    let zoom: CGFloat
    let pan: CGSize
    let detailed: Bool
    var fixedScale: CGFloat?
    var inset: CGFloat?
    private let spec = ThemeSpec.current

    static func fitScale(_ lines: Drawing.Lines, in size: CGSize, inset: CGFloat) -> CGFloat {
        guard !lines.bounds.isNull else { return 1 }
        return max(0.01, min((size.width - inset * 2) / max(lines.bounds.width, 1),
                             (size.height - inset * 2) / max(lines.bounds.height, 1)))
    }

    var body: some View {
        Canvas { context, size in
            guard !lines.bounds.isNull, lines.bounds.width + lines.bounds.height > 0 else { return }
            let transform = fit(in: size)
            let path = linePath(transform)
            switch spec.viewport {
            case .drawing:
                context.stroke(path, with: .color(spec.ink), lineWidth: detailed ? 1.25 : 1)
            case .cad:
                context.stroke(path, with: .color(Color.black.opacity(0.35)), lineWidth: 2.6)
                context.stroke(path, with: .color(spec.ink), lineWidth: 1.1)
            case .field:
                context.stroke(path, with: .color(spec.ink.opacity(0.85)), lineWidth: 1.1)
            case .stipple:
                drawStipple(context: context, transform: transform)
                context.stroke(path, with: .color(spec.ink.opacity(0.22)), lineWidth: 0.6)
            }
            let box = lines.bounds.applying(transform)
            if spec.viewport != .drawing { drawBrackets(context: context, rect: box.insetBy(dx: -14, dy: -14)) }
            if detailed, let inspection, let axes = view.modelAxes {
                drawDimensions(context: context, box: box, inspection: inspection, axes: axes)
                drawFeatures(context: context, transform: transform, inspection: inspection, axes: axes)
            }
        }
    }

    private func linePath(_ transform: CGAffineTransform) -> Path {
        var path = Path()
        for line in lines.polylines {
            guard let first = line.first else { continue }
            path.move(to: first.applying(transform))
            for point in line.dropFirst() { path.addLine(to: point.applying(transform)) }
        }
        return path
    }

    /// Samples dots along every edge, so the part reads as a point cloud.
    private func drawStipple(context: GraphicsContext, transform: CGAffineTransform) {
        var dots = Path()
        var seed: UInt64 = 0x9E3779B97F4A7C15
        func jitter() -> CGFloat {
            seed = seed &* 6364136223846793005 &+ 1442695040888963407
            return CGFloat(Int64(bitPattern: seed >> 11) % 1000) / 1000 * 1.6
        }
        for line in lines.polylines {
            for (a, b) in zip(line, line.dropFirst()) {
                let p = a.applying(transform), q = b.applying(transform)
                let length = hypot(q.x - p.x, q.y - p.y)
                let count = min(max(1, Format.whole(length / 2.6) ?? 1), 4000)
                for step in 0...count {
                    let t = CGFloat(step) / CGFloat(count)
                    let x = p.x + (q.x - p.x) * t + jitter() - 0.8
                    let y = p.y + (q.y - p.y) * t + jitter() - 0.8
                    dots.addEllipse(in: CGRect(x: x - 0.9, y: y - 0.9, width: 1.8, height: 1.8))
                }
            }
        }
        context.fill(dots, with: .color(spec.ink.opacity(0.85)))
    }

    private func fit(in size: CGSize) -> CGAffineTransform {
        let bounds = lines.bounds
        let margin = inset ?? (detailed ? min(86, size.width * 0.12) : 28)
        let scale = (fixedScale ?? Self.fitScale(lines, in: size, inset: margin)) * zoom
        let tx = size.width / 2 - bounds.midX * scale + pan.width
        let ty = size.height / 2 - bounds.midY * scale + pan.height
        return CGAffineTransform(a: scale, b: 0, c: 0, d: scale, tx: tx, ty: ty)
    }

    private func drawBrackets(context: GraphicsContext, rect: CGRect) {
        let length: CGFloat = min(18, rect.width / 4, rect.height / 4)
        var path = Path()
        let corners: [(CGPoint, CGFloat, CGFloat)] = [
            (CGPoint(x: rect.minX, y: rect.minY), 1, 1), (CGPoint(x: rect.maxX, y: rect.minY), -1, 1),
            (CGPoint(x: rect.minX, y: rect.maxY), 1, -1), (CGPoint(x: rect.maxX, y: rect.maxY), -1, -1)
        ]
        for (corner, dx, dy) in corners {
            path.move(to: CGPoint(x: corner.x + dx * length, y: corner.y))
            path.addLine(to: corner)
            path.addLine(to: CGPoint(x: corner.x, y: corner.y + dy * length))
        }
        context.stroke(path, with: .color(spec.dimension.opacity(0.7)), lineWidth: 1)
    }

    private func arrow(_ path: inout Path, at point: CGPoint, toward other: CGPoint) {
        let angle = atan2(other.y - point.y, other.x - point.x)
        let size: CGFloat = 7
        path.move(to: point)
        path.addLine(to: CGPoint(x: point.x + cos(angle + 0.28) * size, y: point.y + sin(angle + 0.28) * size))
        path.addLine(to: CGPoint(x: point.x + cos(angle - 0.28) * size, y: point.y + sin(angle - 0.28) * size))
        path.closeSubpath()
    }

    private func drawDimensions(
        context: GraphicsContext, box: CGRect, inspection: InspectionReport, axes: (right: Int, up: Int, normal: Int)
    ) {
        let size = inspection.size
        guard size.count == 3 else { return }
        let color = spec.dimension
        var lines = Path()
        var heads = Path()
        let y = box.maxY + 34
        lines.move(to: CGPoint(x: box.minX, y: box.maxY + 6)); lines.addLine(to: CGPoint(x: box.minX, y: y + 6))
        lines.move(to: CGPoint(x: box.maxX, y: box.maxY + 6)); lines.addLine(to: CGPoint(x: box.maxX, y: y + 6))
        lines.move(to: CGPoint(x: box.minX, y: y)); lines.addLine(to: CGPoint(x: box.maxX, y: y))
        arrow(&heads, at: CGPoint(x: box.minX, y: y), toward: CGPoint(x: box.maxX, y: y))
        arrow(&heads, at: CGPoint(x: box.maxX, y: y), toward: CGPoint(x: box.minX, y: y))
        let x = box.maxX + 34
        lines.move(to: CGPoint(x: box.maxX + 6, y: box.minY)); lines.addLine(to: CGPoint(x: x + 6, y: box.minY))
        lines.move(to: CGPoint(x: box.maxX + 6, y: box.maxY)); lines.addLine(to: CGPoint(x: x + 6, y: box.maxY))
        lines.move(to: CGPoint(x: x, y: box.minY)); lines.addLine(to: CGPoint(x: x, y: box.maxY))
        arrow(&heads, at: CGPoint(x: x, y: box.minY), toward: CGPoint(x: x, y: box.maxY))
        arrow(&heads, at: CGPoint(x: x, y: box.maxY), toward: CGPoint(x: x, y: box.minY))
        context.stroke(lines, with: .color(color.opacity(0.85)), lineWidth: 0.7)
        context.fill(heads, with: .color(color))
        let width = Text(Format.mm(size[axes.right])).font(Typeface.mono(11, .medium)).foregroundColor(color)
        context.draw(width, at: CGPoint(x: box.midX, y: y - 9))
        let height = Text(Format.mm(size[axes.up])).font(Typeface.mono(11, .medium)).foregroundColor(color)
        var rotated = context
        rotated.translateBy(x: x + 11, y: box.midY)
        rotated.rotate(by: .degrees(-90))
        rotated.draw(height, at: .zero)
    }

    /// Marks holes whose axis runs along the view direction. Positions are
    /// mapped from the inspected bounding box and are for display only.
    private func drawFeatures(
        context: GraphicsContext, transform: CGAffineTransform, inspection: InspectionReport,
        axes: (right: Int, up: Int, normal: Int)
    ) {
        guard inspection.bboxMin.count == 3, inspection.bboxMax.count == 3 else { return }
        let bounds = lines.bounds
        let rightSpan = inspection.bboxMax[axes.right] - inspection.bboxMin[axes.right]
        let upSpan = inspection.bboxMax[axes.up] - inspection.bboxMin[axes.up]
        let fit: CGFloat
        if rightSpan > 1e-9 {
            fit = bounds.width / CGFloat(rightSpan)
        } else if upSpan > 1e-9 {
            fit = bounds.height / CGFloat(upSpan)
        } else {
            return
        }
        var stacked: [String: Int] = [:]
        for (index, feature) in inspection.features.enumerated()
        where feature.axisOrigin.count == 3 && feature.axisDirection.count == 3 {
            let selected = feature.id == selectedFeature
            let along = abs(abs(feature.axisDirection[axes.normal]) - 1) < 1e-6
            let local = CGPoint(
                x: bounds.minX + CGFloat(feature.axisOrigin[axes.right] - inspection.bboxMin[axes.right]) * fit,
                y: bounds.minY + CGFloat(inspection.bboxMax[axes.up] - feature.axisOrigin[axes.up]) * fit
            )
            let centre = local.applying(transform)
            let radius = CGFloat(feature.diameter / 2) * fit * transform.a
            let mark = selected ? spec.accent : spec.dimension
            if along {
                var centreLines = Path()
                centreLines.move(to: CGPoint(x: centre.x - radius - 12, y: centre.y))
                centreLines.addLine(to: CGPoint(x: centre.x + radius + 12, y: centre.y))
                centreLines.move(to: CGPoint(x: centre.x, y: centre.y - radius - 12))
                centreLines.addLine(to: CGPoint(x: centre.x, y: centre.y + radius + 12))
                context.stroke(centreLines, with: .color(spec.dimension.opacity(0.8)),
                               style: StrokeStyle(lineWidth: 0.6, dash: [12, 3, 2, 3]))
                if selected {
                    let ring = Path(ellipseIn: CGRect(x: centre.x - radius, y: centre.y - radius, width: radius * 2, height: radius * 2))
                    context.stroke(ring, with: .color(spec.accent), lineWidth: 1.8)
                }
                if spec.viewport == .stipple && selected {
                    drawReticle(context: context, centre: centre, radius: radius)
                }
            }
            guard along else { continue }
            // Coaxial features share a centre in this view; stack their balloons.
            let key = "\(Format.whole(centre.x.rounded()).map(String.init) ?? "-")x\(Format.whole(centre.y.rounded()).map(String.init) ?? "-")"
            let stack = stacked[key, default: 0]
            stacked[key] = stack + 1
            let anchor = CGPoint(x: centre.x + radius * 0.72, y: centre.y - radius * 0.72)
            let bubble = CGPoint(x: centre.x + radius + 30, y: centre.y - radius - 30 - CGFloat(stack) * 28)
            var leader = Path()
            leader.move(to: anchor)
            leader.addLine(to: bubble)
            context.stroke(leader, with: .color(mark), lineWidth: 0.8)
            if spec.viewport == .drawing {
                let circle = Path(ellipseIn: CGRect(x: bubble.x - 11, y: bubble.y - 11, width: 22, height: 22))
                context.fill(circle, with: .color(selected ? spec.accent : spec.paper))
                context.stroke(circle, with: .color(mark), lineWidth: 1.2)
                context.draw(Text("\(index + 1)").font(Typeface.mono(10.5, .semibold))
                    .foregroundColor(selected ? spec.onAccent : spec.ink), at: bubble)
                context.draw(Text("⌀\(Format.mm(feature.diameter)) \(feature.through == true ? "THRU" : "")")
                    .font(Typeface.mono(10.5)).foregroundColor(spec.dimension),
                             at: CGPoint(x: bubble.x + 16, y: bubble.y), anchor: .leading)
            } else {
                let label = Text("⌀\(Format.mm(feature.diameter)) \(feature.through == true ? "THRU" : "")")
                    .font(Typeface.mono(10.5, .semibold)).foregroundColor(mark)
                context.draw(label, at: CGPoint(x: bubble.x + 4, y: bubble.y), anchor: .leading)
            }
        }
    }

    private func drawReticle(context: GraphicsContext, centre: CGPoint, radius: CGFloat) {
        let side = radius + 26
        let rect = CGRect(x: centre.x - side, y: centre.y - side, width: side * 2, height: side * 2)
        var path = Path()
        let arm: CGFloat = 14
        for (corner, dx, dy) in [(CGPoint(x: rect.minX, y: rect.minY), 1.0, 1.0), (CGPoint(x: rect.maxX, y: rect.minY), -1.0, 1.0),
                                 (CGPoint(x: rect.minX, y: rect.maxY), 1.0, -1.0), (CGPoint(x: rect.maxX, y: rect.maxY), -1.0, -1.0)] {
            path.move(to: CGPoint(x: corner.x + dx * arm, y: corner.y))
            path.addLine(to: corner)
            path.addLine(to: CGPoint(x: corner.x, y: corner.y + dy * arm))
        }
        context.stroke(path, with: .color(spec.ink), lineWidth: 1)
        let ring = Path(ellipseIn: CGRect(x: centre.x - radius - 10, y: centre.y - radius - 10,
                                          width: (radius + 10) * 2, height: (radius + 10) * 2))
        context.stroke(ring, with: .color(spec.ink.opacity(0.6)), style: StrokeStyle(lineWidth: 0.8, dash: [3, 4]))
    }
}

/// A small shaded cube showing the view directions, as in CAD tools.
private struct ViewCube: View {
    var body: some View {
        Canvas { context, _ in
            let top = Path { p in p.addLines([CGPoint(x: 30, y: 4), CGPoint(x: 56, y: 18), CGPoint(x: 30, y: 32), CGPoint(x: 4, y: 18)]); p.closeSubpath() }
            let left = Path { p in p.addLines([CGPoint(x: 4, y: 18), CGPoint(x: 30, y: 32), CGPoint(x: 30, y: 58), CGPoint(x: 4, y: 44)]); p.closeSubpath() }
            let right = Path { p in p.addLines([CGPoint(x: 30, y: 32), CGPoint(x: 56, y: 18), CGPoint(x: 56, y: 44), CGPoint(x: 30, y: 58)]); p.closeSubpath() }
            context.fill(top, with: .color(Color(hex: 0xCFD3D8)))
            context.fill(left, with: .color(Color(hex: 0x9EA3AA)))
            context.fill(right, with: .color(Color(hex: 0x80858C)))
            for face in [top, left, right] { context.stroke(face, with: .color(Color(hex: 0x1B1C1F)), lineWidth: 0.8) }
            let ink = Color(hex: 0x1B1C1F)
            context.draw(Text("TOP").font(.system(size: 7, weight: .semibold)).foregroundColor(ink), at: CGPoint(x: 30, y: 18))
            context.draw(Text("FRONT").font(.system(size: 6, weight: .semibold)).foregroundColor(ink), at: CGPoint(x: 17, y: 39))
            context.draw(Text("RIGHT").font(.system(size: 6, weight: .semibold)).foregroundColor(ink), at: CGPoint(x: 43, y: 39))
        }
        .frame(width: 60, height: 62)
        .accessibilityHidden(true)
    }
}

private struct AxisGizmo: View {
    let view: Drawing.View

    var body: some View {
        Canvas { context, size in
            let origin = CGPoint(x: 6, y: size.height - 6)
            let x = Color(hex: 0xD9615A), y = Color(hex: 0x4F9A5C), z = Color(hex: 0x4C82E0)
            let axes: [(String, CGPoint, Color)]
            switch view {
            case .top: axes = [("X", CGPoint(x: 24, y: 0), x), ("Y", CGPoint(x: 0, y: -24), y)]
            case .front: axes = [("X", CGPoint(x: 24, y: 0), x), ("Z", CGPoint(x: 0, y: -24), z)]
            case .right: axes = [("Y", CGPoint(x: 24, y: 0), y), ("Z", CGPoint(x: 0, y: -24), z)]
            case .iso: axes = [("X", CGPoint(x: 20, y: 11), x), ("Y", CGPoint(x: -2, y: 14), y), ("Z", CGPoint(x: 0, y: -24), z)]
            }
            for (name, vector, color) in axes {
                var path = Path()
                let end = CGPoint(x: origin.x + vector.x, y: origin.y + vector.y)
                path.move(to: origin)
                path.addLine(to: end)
                context.stroke(path, with: .color(color), lineWidth: 1.4)
                context.draw(Text(name).font(.system(size: 9, weight: .bold, design: .monospaced)).foregroundColor(color),
                             at: CGPoint(x: end.x + vector.x * 0.25, y: end.y + vector.y * 0.25))
            }
        }
        .frame(width: 44, height: 40)
        .accessibilityHidden(true)
    }
}

/// A small, non-interactive isometric thumbnail for part cards.
struct DrawingThumbnail: View {
    let drawing: Drawing?

    var body: some View {
        ZStack {
            ViewportBackground()
            if let drawing, !drawing.isEmpty {
                ThumbCanvas(lines: drawing.lines(.iso))
            } else {
                Image(systemName: "cube.transparent").font(.system(size: 22, weight: .thin)).foregroundStyle(Palette.tertiary)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).strokeBorder(Palette.hairline))
    }
}

private struct ThumbCanvas: View {
    let lines: Drawing.Lines
    private let spec = ThemeSpec.current

    var body: some View {
        Canvas { context, size in
            guard !lines.bounds.isNull else { return }
            let inset: CGFloat = 14
            let scale = max(0.01, min((size.width - inset * 2) / max(lines.bounds.width, 1),
                                      (size.height - inset * 2) / max(lines.bounds.height, 1)))
            let transform = CGAffineTransform(a: scale, b: 0, c: 0, d: scale,
                                              tx: size.width / 2 - lines.bounds.midX * scale,
                                              ty: size.height / 2 - lines.bounds.midY * scale)
            var path = Path()
            for line in lines.polylines {
                guard let first = line.first else { continue }
                path.move(to: first.applying(transform))
                for point in line.dropFirst() { path.addLine(to: point.applying(transform)) }
            }
            context.stroke(path, with: .color(spec.ink.opacity(0.9)), lineWidth: 0.9)
        }
    }
}

/// Kept for pages that draw a grid behind other content.
struct BlueprintGrid: View {
    var body: some View { DotGrid(step: 24, radius: 0.6, color: Palette.grid).allowsHitTesting(false) }
}
