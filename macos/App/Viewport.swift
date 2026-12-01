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

/// A large, dark, blueprint-style viewport showing one view or all four.
struct DrawingViewport: View {
    let drawing: Drawing?
    let inspection: InspectionReport?
    var placeholder: String = "No drawing yet"
    var isWorking = false
    @Binding var selectedFeature: String?
    @State private var view: ViewChoice = .iso
    @State private var zoom: CGFloat = 1
    @State private var pan: CGSize = .zero
    @State private var dragStart: CGSize = .zero
    @State private var pinchStart: CGFloat = 1
    @Environment(\.accent) private var accent

    enum ViewChoice: Hashable {
        case single(Drawing.View)
        case quad

        static let iso = ViewChoice.single(.iso)
    }

    var body: some View {
        ZStack(alignment: .topLeading) {
            Palette.well
            BlueprintGrid()
            RadialGradient(colors: [accent.opacity(0.10), .clear], center: .center, startRadius: 10, endRadius: 420)
                .allowsHitTesting(false)
            content
            controls
        }
        .clipShape(RoundedRectangle(cornerRadius: Metric.radius, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: Metric.radius, style: .continuous).strokeBorder(Palette.hairline))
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
                    MonoLabel("Rendering the drawing…")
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
            DrawingCanvas(
                lines: drawing.lines(single), view: single, inspection: inspection,
                selectedFeature: selectedFeature, accent: accent, zoom: zoom, pan: pan, detailed: true
            )
        case .quad:
            VStack(spacing: 1) {
                HStack(spacing: 1) { quadCell(drawing, .top); quadCell(drawing, .front) }
                HStack(spacing: 1) { quadCell(drawing, .right); quadCell(drawing, .iso) }
            }
            .background(Palette.hairline)
        }
    }

    private func quadCell(_ drawing: Drawing, _ single: Drawing.View) -> some View {
        ZStack(alignment: .bottomLeading) {
            Palette.well.opacity(0.6)
            DrawingCanvas(
                lines: drawing.lines(single), view: single, inspection: inspection,
                selectedFeature: selectedFeature, accent: accent, zoom: zoom, pan: pan, detailed: false
            )
            MonoLabel(single.title).padding(10)
        }
        .contentShape(Rectangle())
        .onTapGesture(count: 2) { view = .single(single) }
    }

    private var controls: some View {
        VStack {
            HStack(alignment: .top) {
                Segmented(
                    options: [(ViewChoice.single(.iso), "ISO"), (.single(.top), "TOP"), (.single(.front), "FRONT"),
                              (.single(.right), "RIGHT"), (.quad, "4-UP")],
                    selection: $view
                )
                .disabled(drawing == nil)
                Spacer()
                HStack(spacing: 4) {
                    IconButton(systemImage: "minus.magnifyingglass", label: "Zoom out") { zoom = max(0.4, zoom / 1.25) }
                    IconButton(systemImage: "plus.magnifyingglass", label: "Zoom in") { zoom = min(8, zoom * 1.25) }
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

/// Draws one view's lines with a soft glow, corner brackets, envelope
/// dimensions and hole callouts.
private struct DrawingCanvas: View {
    let lines: Drawing.Lines
    let view: Drawing.View
    let inspection: InspectionReport?
    let selectedFeature: String?
    let accent: Color
    let zoom: CGFloat
    let pan: CGSize
    let detailed: Bool

    var body: some View {
        Canvas { context, size in
            guard !lines.bounds.isNull, lines.bounds.width + lines.bounds.height > 0 else { return }
            let transform = fit(in: size)
            var path = Path()
            for line in lines.polylines {
                guard let first = line.first else { continue }
                path.move(to: first.applying(transform))
                for point in line.dropFirst() { path.addLine(to: point.applying(transform)) }
            }
            context.drawLayer { glow in
                glow.addFilter(.blur(radius: detailed ? 5 : 3))
                glow.stroke(path, with: .color(accent.opacity(0.55)), lineWidth: detailed ? 3 : 2)
            }
            context.stroke(path, with: .color(accent), lineWidth: detailed ? 1.15 : 0.9)

            let box = lines.bounds.applying(transform)
            drawBrackets(context: context, rect: box.insetBy(dx: -14, dy: -14))
            if detailed, let inspection, let axes = view.modelAxes {
                drawDimensions(context: context, box: box, inspection: inspection, axes: axes)
                drawCallouts(context: context, transform: transform, inspection: inspection, axes: axes)
            }
        }
    }

    /// Fits the view's own bounds into the canvas, then applies zoom and pan.
    private func fit(in size: CGSize) -> CGAffineTransform {
        let inset: CGFloat = detailed ? 90 : 28
        let bounds = lines.bounds
        let width = max(bounds.width, 1)
        let height = max(bounds.height, 1)
        let scale = min((size.width - inset * 2) / width, (size.height - inset * 2) / height) * zoom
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
        context.stroke(path, with: .color(Palette.secondary.opacity(0.7)), lineWidth: 1)
    }

    private func drawDimensions(
        context: GraphicsContext, box: CGRect, inspection: InspectionReport, axes: (right: Int, up: Int, normal: Int)
    ) {
        let size = inspection.size
        guard size.count == 3 else { return }
        let color = Palette.secondary
        var path = Path()
        let y = box.maxY + 40
        path.move(to: CGPoint(x: box.minX, y: y))
        path.addLine(to: CGPoint(x: box.maxX, y: y))
        for x in [box.minX, box.maxX] {
            path.move(to: CGPoint(x: x, y: y - 5))
            path.addLine(to: CGPoint(x: x, y: y + 5))
        }
        let x = box.maxX + 40
        path.move(to: CGPoint(x: x, y: box.minY))
        path.addLine(to: CGPoint(x: x, y: box.maxY))
        for yy in [box.minY, box.maxY] {
            path.move(to: CGPoint(x: x - 5, y: yy))
            path.addLine(to: CGPoint(x: x + 5, y: yy))
        }
        context.stroke(path, with: .color(color.opacity(0.6)), style: StrokeStyle(lineWidth: 0.8, dash: [3, 3]))
        let axisNames = ["X", "Y", "Z"]
        let width = Text("\(axisNames[axes.right]) \(Format.mm(size[axes.right])) mm")
            .font(Typeface.mono(10.5, .medium)).foregroundColor(color)
        context.draw(width, at: CGPoint(x: box.midX, y: y + 13))
        let height = Text("\(axisNames[axes.up]) \(Format.mm(size[axes.up])) mm")
            .font(Typeface.mono(10.5, .medium)).foregroundColor(color)
        var rotated = context
        rotated.translateBy(x: x + 13, y: box.midY)
        rotated.rotate(by: .degrees(-90))
        rotated.draw(height, at: .zero)
    }

    /// Circles holes whose axis runs along the view direction. The positions are
    /// mapped from the inspected bounding box, so they are for display only.
    private func drawCallouts(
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
        for feature in inspection.features where feature.axisOrigin.count == 3 && feature.axisDirection.count == 3 {
            guard abs(abs(feature.axisDirection[axes.normal]) - 1) < 1e-6 else { continue }
            let local = CGPoint(
                x: bounds.minX + CGFloat(feature.axisOrigin[axes.right] - inspection.bboxMin[axes.right]) * fit,
                y: bounds.minY + CGFloat(inspection.bboxMax[axes.up] - feature.axisOrigin[axes.up]) * fit
            )
            let centre = local.applying(transform)
            let radius = CGFloat(feature.diameter / 2) * fit * transform.a
            let selected = feature.id == selectedFeature
            let ring = Path(ellipseIn: CGRect(x: centre.x - radius - 5, y: centre.y - radius - 5,
                                              width: (radius + 5) * 2, height: (radius + 5) * 2))
            context.stroke(ring, with: .color(accent.opacity(selected ? 1 : 0.6)),
                           style: StrokeStyle(lineWidth: selected ? 1.6 : 1, dash: selected ? [] : [4, 3]))
            var leader = Path()
            let elbow = CGPoint(x: centre.x + radius + 18, y: centre.y - radius - 18)
            leader.move(to: CGPoint(x: centre.x + (radius + 5) * 0.707, y: centre.y - (radius + 5) * 0.707))
            leader.addLine(to: elbow)
            leader.addLine(to: CGPoint(x: elbow.x + 14, y: elbow.y))
            context.stroke(leader, with: .color(accent.opacity(0.8)), lineWidth: 0.9)
            let depth = feature.through == true ? "THRU" : feature.length.map { "↧\(Format.mm($0))" } ?? ""
            let label = Text("⌀\(Format.mm(feature.diameter)) \(depth)")
                .font(Typeface.mono(10.5, .semibold)).foregroundColor(accent)
            context.draw(label, at: CGPoint(x: elbow.x + 18, y: elbow.y), anchor: .leading)
        }
    }
}

/// A fine dot grid with heavier lines every few cells.
struct BlueprintGrid: View {
    var body: some View {
        Canvas { context, size in
            let step: CGFloat = 24
            var minor = Path()
            var x: CGFloat = 0
            while x <= size.width {
                var y: CGFloat = 0
                while y <= size.height {
                    minor.addEllipse(in: CGRect(x: x - 0.6, y: y - 0.6, width: 1.2, height: 1.2))
                    y += step
                }
                x += step
            }
            context.fill(minor, with: .color(Palette.grid))
            var major = Path()
            var gx: CGFloat = 0
            while gx <= size.width {
                major.move(to: CGPoint(x: gx, y: 0))
                major.addLine(to: CGPoint(x: gx, y: size.height))
                gx += step * 5
            }
            var gy: CGFloat = 0
            while gy <= size.height {
                major.move(to: CGPoint(x: 0, y: gy))
                major.addLine(to: CGPoint(x: size.width, y: gy))
                gy += step * 5
            }
            context.stroke(major, with: .color(Palette.grid.opacity(0.7)), lineWidth: 0.5)
        }
        .allowsHitTesting(false)
    }
}

private struct AxisGizmo: View {
    let view: Drawing.View
    @Environment(\.accent) private var accent

    var body: some View {
        Canvas { context, size in
            let origin = CGPoint(x: 6, y: size.height - 6)
            let axes: [(String, CGPoint, Color)]
            switch view {
            case .top: axes = [("X", CGPoint(x: 24, y: 0), Palette.critical), ("Y", CGPoint(x: 0, y: -24), Palette.positive)]
            case .front: axes = [("X", CGPoint(x: 24, y: 0), Palette.critical), ("Z", CGPoint(x: 0, y: -24), accent)]
            case .right: axes = [("Y", CGPoint(x: 24, y: 0), Palette.positive), ("Z", CGPoint(x: 0, y: -24), accent)]
            case .iso:
                axes = [("X", CGPoint(x: 20, y: 11), Palette.critical), ("Y", CGPoint(x: -2, y: 14), Palette.positive),
                        ("Z", CGPoint(x: 0, y: -24), accent)]
            }
            for (name, vector, color) in axes {
                var path = Path()
                let end = CGPoint(x: origin.x + vector.x, y: origin.y + vector.y)
                path.move(to: origin)
                path.addLine(to: end)
                context.stroke(path, with: .color(color), lineWidth: 1.4)
                context.draw(Text(name).font(Typeface.mono(9, .bold)).foregroundColor(color),
                             at: CGPoint(x: end.x + vector.x * 0.25, y: end.y + vector.y * 0.25))
            }
        }
        .frame(width: 44, height: 40)
        .accessibilityHidden(true)
    }
}

/// A small, non-interactive iso thumbnail for part cards.
struct DrawingThumbnail: View {
    let drawing: Drawing?
    @Environment(\.accent) private var accent

    var body: some View {
        ZStack {
            Palette.well
            BlueprintGrid().opacity(0.6)
            if let drawing, !drawing.isEmpty {
                ThumbCanvas(lines: drawing.lines(.iso), accent: accent)
            } else {
                Image(systemName: "cube.transparent").font(.system(size: 22, weight: .thin)).foregroundStyle(Palette.tertiary)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.hairline))
    }
}

private struct ThumbCanvas: View {
    let lines: Drawing.Lines
    let accent: Color

    var body: some View {
        Canvas { context, size in
            guard !lines.bounds.isNull else { return }
            let inset: CGFloat = 16
            let scale = min((size.width - inset * 2) / max(lines.bounds.width, 1),
                            (size.height - inset * 2) / max(lines.bounds.height, 1))
            let transform = CGAffineTransform(a: scale, b: 0, c: 0, d: scale,
                                              tx: size.width / 2 - lines.bounds.midX * scale,
                                              ty: size.height / 2 - lines.bounds.midY * scale)
            var path = Path()
            for line in lines.polylines {
                guard let first = line.first else { continue }
                path.move(to: first.applying(transform))
                for point in line.dropFirst() { path.addLine(to: point.applying(transform)) }
            }
            context.drawLayer { glow in
                glow.addFilter(.blur(radius: 3))
                glow.stroke(path, with: .color(accent.opacity(0.5)), lineWidth: 2)
            }
            context.stroke(path, with: .color(accent), lineWidth: 0.9)
        }
    }
}
