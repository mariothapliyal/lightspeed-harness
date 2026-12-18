import AppKit
import SwiftUI

// The Toolpath tab of a job (docs/21-jobs-and-setup-sheets.md, the toolpath tab): the planned tool
// tip path of the result on show, drawn as a top view and a side view at one scale, with a height
// strip of tool tip Z against program time under them. One marked move is shared by all three: a
// click or drag on the strip, a finding row, or "Show on toolpath" on the Run tab marks it. Every
// number is the hub's, read from the stored plan; the app plans nothing.

struct JobToolpathTab: View {
    let resultID: String?
    @Binding var mark: ToolpathMark?
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let resultID {
            HubAnswer(answer: store.jobToolpathAnswer(resultID)) { metadata in
                let path = ToolpathCache.path(metadata)
                if path.planned {
                    // A new result starts with nothing marked and every operation shown.
                    ToolpathPanels(path: path, mark: $mark).id(path.result)
                } else {
                    Panel("No toolpath") {
                        VStack(alignment: .leading, spacing: 8) {
                            AlertRow(text: path.text, tone: .warning, detail: path.stoppedError)
                            Text("Fix the job and run it again; the toolpath is drawn from the plan a run stores.")
                                .font(Typeface.caption).foregroundStyle(Palette.secondary)
                        }
                    }
                }
            }
        } else {
            Panel("Not run yet") {
                EmptyState(icon: "point.topleft.down.to.point.bottomright.curvepath", title: "No toolpath yet",
                           message: "The hub draws the toolpath from a result's stored plan. Run the job first.")
            }
        }
    }
}

/// The last toolpath read parsed, by result digest. A result's stored plan never changes, so a
/// marked move or a store update redraws the tab without parsing every move of a large plan again.
@MainActor private enum ToolpathCache {
    private static var last: JobToolpath?

    static func path(_ metadata: JSON) -> JobToolpath {
        if let last, !last.result.isEmpty, last.result == metadata["result"]?.string,
           last.planned == (metadata["planned"]?.bool ?? false) {
            return last
        }
        let path = JobToolpath(metadata: metadata)
        last = path
        return path
    }
}

private struct ToolpathPanels: View {
    let path: JobToolpath
    /// The job page's mark. The strip, a finding's Mark and "Show on toolpath" all write it, so the
    /// marked move stays while the job page is open (docs/21, decision 13).
    @Binding var mark: ToolpathMark?
    @State private var filter: String?

    private var marked: Int? { path.position(mark) }

    var body: some View {
        let shown = path.shown(filter)
        VStack(alignment: .leading, spacing: Metric.gutter) {
            Panel("Toolpath", subtitle: path.frameText) {
                Picker("Operation", selection: $filter) {
                    Text("All operations").tag(String?.none)
                    ForEach(path.operations) { operation in
                        Text(operation.id).tag(Optional(operation.id))
                    }
                }
                .fixedSize()
                .font(Typeface.caption)
            } content: {
                VStack(alignment: .leading, spacing: 12) {
                    operationLines
                    views(shown)
                    ToolpathLegend()
                    ToolpathHeightStrip(path: path, shown: shown, marked: marked) { time in
                        if let move = path.mark(path.move(at: time)) { choose(move) }
                    }
                    .frame(height: 170)
                    readout
                    notes
                }
            }
            findings
        }
        .onAppear(perform: reveal)
        .onChange(of: mark) { _ in reveal() }
    }

    /// Shows every operation when the filter hides the marked move, however it was marked.
    private func reveal() { filter = path.filter(filter, showing: marked) }

    /// Marks a move and shows it. The filter is reset here, not only when the mark changes: marking the
    /// move already marked, after the filter was changed to hide it, writes the same mark.
    private func choose(_ value: ToolpathMark) {
        mark = value
        filter = path.filter(filter, revealing: value)
    }

    private var operationLines: some View {
        VStack(alignment: .leading, spacing: 3) {
            ForEach(path.operations) { operation in
                Text("\(operation.id) · \(operation.toolNumber.map { "T\($0) " } ?? "")\(operation.tool) · cutter \(operation.cutterText) · \(operation.spindleText) · feed up to \(operation.feedText) · \(Format.counted(operation.moves.count, "move")) · \(operation.timeText)")
                    .font(Typeface.mono(11)).foregroundStyle(filter == nil || filter == operation.id ? Palette.text : Palette.tertiary)
                    .textSelection(.enabled)
            }
            Text("Program time \(path.cycleTimeText) as the plan estimates it · \(Format.counted(path.moves.count, "move"))")
                .font(Typeface.caption).foregroundStyle(Palette.secondary)
        }
    }

    private func views(_ shown: Range<Int>) -> some View {
        GeometryReader { proxy in
            let gap: CGFloat = 12
            let width = (proxy.size.width - gap) / 2
            let box = path.bounds(filter)
            let top = ToolpathViewSpec(view: .top, size: CGSize(width: width, height: proxy.size.height))
            let side = ToolpathViewSpec(view: .side, size: CGSize(width: width, height: proxy.size.height))
            // Top and side share one scale, as views on a drawing do.
            let scale = ToolpathScale.fit([box.rect(right: 0, up: 1).size, box.rect(right: 0, up: 2).size],
                                          in: [top.plot.size, side.plot.size], inset: 0)
            HStack(spacing: gap) {
                ForEach([top, side], id: \.view) { spec in
                    // The plan is drawn once per view; only the marked move redraws as it changes.
                    ToolpathDrawing(path: path, spec: spec, box: box, scale: scale, shown: shown, marked: nil, filter: filter, live: false)
                        .equatable()
                        .overlay(ToolpathDrawing(path: path, spec: spec, box: box, scale: scale, shown: shown, marked: marked,
                                                 filter: filter, live: true))
                        .frame(width: width)
                }
            }
        }
        .frame(height: 380)
    }

    @ViewBuilder private var readout: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            MonoLabel("Marked")
            if let marked {
                Text(path.readout(marked)).font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                    .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            } else {
                Text("Click or drag on the height strip, or choose a finding, to mark a move in all three views.")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 12).padding(.vertical, 9)
        .background(RoundedRectangle(cornerRadius: Metric.smallRadius).fill(Palette.well))
    }

    @ViewBuilder private var notes: some View {
        let hidden = path.fixtures.filter { $0.box == nil }
        VStack(alignment: .leading, spacing: 3) {
            Text("\(path.stockText) \(path.envelopeText)").font(Typeface.caption).foregroundStyle(Palette.secondary)
                .fixedSize(horizontal: false, vertical: true)
            ForEach(hidden) { fixture in
                Text("Fixture \(fixture.id): \(fixture.text)").font(Typeface.caption).foregroundStyle(Palette.secondary)
            }
        }
    }

    private var findings: some View {
        let shown = path.shown(filter)
        return Panel("Findings on the toolpath", subtitle: "Each finding that names a move is marked in all three views; choose one to mark its move") {
            VStack(alignment: .leading, spacing: 0) {
                if path.findingsTruncated {
                    AlertRow(text: "Only the findings the hub records one by one are listed and marked.", tone: .warning)
                        .padding(.bottom, 8)
                }
                if path.findings.isEmpty {
                    Text("No findings.").font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
                ForEach(path.findings) { finding in
                    // Marked and in view; a marked move the filter hides can be marked again to show it.
                    let selected = finding.move.map { $0 == marked && shown.contains($0) } ?? false
                    ToolpathFindingRow(finding: finding, path: path, selected: selected) {
                        choose(.finding(finding.id))
                    }
                    if finding.id != path.findings.last?.id { Divided() }
                }
            }
        }
    }
}

private struct ToolpathFindingRow: View {
    let finding: JobToolpath.Finding
    let path: JobToolpath
    let selected: Bool
    let choose: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            StatusPill(text: finding.severity.uppercased(), tone: .forSeverity(finding.severity))
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 8) {
                    Text(readable(finding.code).capitalizedFirst).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                    MonoLabel([finding.operation.map { "operation \($0)" }, finding.moveIndex.map { "move \($0)" },
                               readable(finding.stage)].compactMap { $0 }.joined(separator: " · "))
                }
                if let detail = finding.detail {
                    Text(detail).font(Typeface.caption).foregroundStyle(Palette.text).lineLimit(2).textSelection(.enabled)
                }
                if finding.move == nil {
                    Text(finding.placedText).font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
            }
            Spacer()
            if finding.move != nil {
                Button(selected ? "Marked" : "Mark", action: choose)
                    .buttonStyle(GhostButtonStyle(compact: true))
                    .disabled(selected)
                    .help("Mark this finding's move in the top view, the side view and the height strip")
            }
        }
        .padding(.vertical, 8)
        .contentShape(Rectangle())
        .onTapGesture { if finding.move != nil { choose() } }
    }
}

private extension String {
    var capitalizedFirst: String { prefix(1).uppercased() + dropFirst() }
}

// MARK: - Views

/// Where one view draws: its axes, and the plot area inside its margins.
struct ToolpathViewSpec: Equatable {
    enum Kind { case top, side }

    let view: Kind
    let size: CGSize

    var axes: (right: Int, up: Int) { view == .top ? (0, 1) : (0, 2) }
    var title: String { view == .top ? "TOP VIEW · X → · Y ↑" : "SIDE VIEW, FROM THE FRONT · X → · Z ↑" }
    /// Room for the title above, the scale bar and axis key below, and height labels on the right of the side view.
    var margins: (left: CGFloat, right: CGFloat, top: CGFloat, bottom: CGFloat) {
        (22, view == .side ? 96 : 22, 34, 44)
    }
    var plot: CGRect {
        let m = margins
        return CGRect(x: m.left, y: m.top, width: max(10, size.width - m.left - m.right), height: max(10, size.height - m.top - m.bottom))
    }
}

/// One view, as two layers: the plan (`live` false), or the marked move over it (`live` true).
private struct ToolpathDrawing: View, Equatable {
    let path: JobToolpath
    let spec: ToolpathViewSpec
    let box: JobToolpath.Box
    let scale: Double
    let shown: Range<Int>
    let marked: Int?
    let filter: String?
    let live: Bool
    @Environment(\.accent) private var accent

    /// A result's plan never changes, so its digest and move count stand for the whole path.
    nonisolated static func == (a: Self, b: Self) -> Bool {
        a.path.result == b.path.result && a.path.moves.count == b.path.moves.count && a.spec == b.spec && a.box == b.box
            && a.scale == b.scale && a.shown == b.shown && a.marked == b.marked && a.filter == b.filter && a.live == b.live
    }

    @ViewBuilder var body: some View {
        if live {
            Canvas { context, _ in drawMarked(context: context, at: projection()) }
            .allowsHitTesting(false)
        } else {
            plan
        }
    }

    private var plan: some View {
        Canvas { context, size in
            let at = projection()
            func rect(_ b: JobToolpath.Box) -> CGRect {
                let low = at(b.min), high = at(b.max)
                return CGRect(x: min(low.x, high.x), y: min(low.y, high.y), width: abs(high.x - low.x), height: abs(high.y - low.y))
            }
            let ink = Palette.text, quiet = Palette.secondary

            // Fixtures: hatched, as sections are on a drawing.
            for fixture in path.fixtures {
                guard let b = fixture.box else { continue }
                drawFixture(context: context, rect: rect(b), spacing: 6)
            }
            // Stock: the outer box solid, the inner one dotted where it differs.
            if let outer = path.stockOuter {
                context.stroke(Path(rect(outer)), with: .color(ink.opacity(0.75)), lineWidth: 1)
                if let inner = path.stockInner, inner != outer {
                    context.stroke(Path(rect(inner)), with: .color(ink.opacity(0.6)), style: StrokeStyle(lineWidth: 0.75, dash: [1.5, 2.5]))
                }
            }
            // Finished part envelope: the band between its boxes lightly filled, the inner box dashed.
            if let outer = path.envelopeOuter {
                context.fill(Path(rect(outer)), with: .color(ink.opacity(0.05)))
                context.stroke(Path(rect(outer)), with: .color(ink.opacity(0.45)), style: StrokeStyle(lineWidth: 0.75, dash: [6, 3]))
            }
            if let inner = path.envelopeInner, inner != path.envelopeOuter {
                context.stroke(Path(rect(inner)), with: .color(ink.opacity(0.45)), style: StrokeStyle(lineWidth: 0.75, dash: [6, 3]))
            }
            // Heights of the operation shown, on the side view.
            if spec.view == .side { drawHeights(context: &context, at: at, size: size) }
            // Part zero.
            let zero = at(JobToolpath.Point(x: 0, y: 0, z: 0))
            var cross = Path()
            cross.move(to: CGPoint(x: zero.x - 6, y: zero.y)); cross.addLine(to: CGPoint(x: zero.x + 6, y: zero.y))
            cross.move(to: CGPoint(x: zero.x, y: zero.y - 6)); cross.addLine(to: CGPoint(x: zero.x, y: zero.y + 6))
            context.stroke(cross, with: .color(ink.opacity(0.7)), lineWidth: 0.75)
            context.stroke(Path(ellipseIn: CGRect(x: zero.x - 3, y: zero.y - 3, width: 6, height: 6)), with: .color(ink.opacity(0.7)), lineWidth: 0.75)

            // The tool tip path: rapids dashed and lighter, feed cuts solid.
            var rapids = Path(), feeds = Path()
            for index in shown {
                let move = path.moves[index]
                let a = at(move.start), b = at(move.end)
                if move.kind == .rapid {
                    rapids.move(to: a); rapids.addLine(to: b)
                } else {
                    feeds.move(to: a); feeds.addLine(to: b)
                }
            }
            context.stroke(rapids, with: .color(quiet.opacity(0.8)), style: StrokeStyle(lineWidth: 0.8, dash: [4, 3]))
            context.stroke(feeds, with: .color(accent), style: StrokeStyle(lineWidth: 1.1, lineJoin: .round))

            // Findings on the moves shown.
            for finding in path.findings {
                guard let index = finding.move, shown.contains(index) else { continue }
                let move = path.moves[index]
                let a = at(move.start), b = at(move.end)
                let mid = CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2)
                var mark = Path()
                mark.move(to: CGPoint(x: mid.x, y: mid.y - 6))
                mark.addLine(to: CGPoint(x: mid.x + 5.5, y: mid.y + 4))
                mark.addLine(to: CGPoint(x: mid.x - 5.5, y: mid.y + 4))
                mark.closeSubpath()
                let tone = Tone.forSeverity(finding.severity).color
                context.fill(mark, with: .color(Palette.card))
                context.stroke(mark, with: .color(tone), lineWidth: 1.2)
            }

            // Title, axis key and scale bar.
            context.draw(Text(spec.title).font(Typeface.mono(10, .medium)).foregroundColor(Palette.tertiary),
                         at: CGPoint(x: 12, y: 12), anchor: .topLeading)
            drawAxisKey(context: context, at: CGPoint(x: 16, y: size.height - 14))
            drawScaleBar(context: context, rightEdge: size.width - 14, baseline: size.height - 14)
        }
        .background(RoundedRectangle(cornerRadius: Metric.smallRadius).fill(Palette.well))
        .overlay(RoundedRectangle(cornerRadius: Metric.smallRadius).strokeBorder(Palette.hairline))
        .accessibilityElement()
        .accessibilityLabel(spec.view == .top ? "Toolpath, top view" : "Toolpath, side view")
    }

    /// From part coordinates to the view, centred in the plot area at the shared scale.
    private func projection() -> (JobToolpath.Point) -> CGPoint {
        let (right, up) = spec.axes
        let extent = box.rect(right: right, up: up)
        let plot = spec.plot
        let originX = Double(plot.minX) + (Double(plot.width) - Double(extent.width) * scale) / 2
        let originY = Double(plot.minY) + (Double(plot.height) - Double(extent.height) * scale) / 2
        let (minX, maxY) = (Double(extent.minX), Double(extent.maxY))
        return { point in CGPoint(x: originX + (point[right] - minX) * scale, y: originY + (maxY - point[up]) * scale) }
    }

    /// The marked move, with the cutter at its end.
    private func drawMarked(context: GraphicsContext, at: (JobToolpath.Point) -> CGPoint) {
        let ink = Palette.text
        if let marked, shown.contains(marked) {
            let move = path.moves[marked]
            let a = at(move.start), b = at(move.end)
            var line = Path()
            line.move(to: a); line.addLine(to: b)
            context.stroke(line, with: .color(ink), lineWidth: 2.2)
            context.stroke(Path(ellipseIn: CGRect(x: a.x - 3, y: a.y - 3, width: 6, height: 6)), with: .color(ink), lineWidth: 1)
            context.fill(Path(ellipseIn: CGRect(x: b.x - 3, y: b.y - 3, width: 6, height: 6)), with: .color(ink))
            if let diameter = path.operations[move.operation].cutterDiameter {
                let d = diameter * scale
                if spec.view == .top {
                    context.stroke(Path(ellipseIn: CGRect(x: b.x - d / 2, y: b.y - d / 2, width: d, height: d)), with: .color(ink), lineWidth: 1)
                } else {
                    // The cutter's outline above the tip, one diameter wide and one and a half tall.
                    let r = CGRect(x: b.x - d / 2, y: b.y - d * 1.5, width: d, height: d * 1.5)
                    context.stroke(Path(r), with: .color(ink), lineWidth: 1)
                }
                var centre = Path()
                if spec.view == .top {
                    centre.move(to: CGPoint(x: b.x - d / 2 - 4, y: b.y)); centre.addLine(to: CGPoint(x: b.x + d / 2 + 4, y: b.y))
                    centre.move(to: CGPoint(x: b.x, y: b.y - d / 2 - 4)); centre.addLine(to: CGPoint(x: b.x, y: b.y + d / 2 + 4))
                } else {
                    centre.move(to: CGPoint(x: b.x, y: b.y + 4)); centre.addLine(to: CGPoint(x: b.x, y: b.y - d * 1.5 - 4))
                }
                context.stroke(centre, with: .color(ink.opacity(0.7)), style: StrokeStyle(lineWidth: 0.6, dash: [8, 2, 2, 2]))
            }
        }
    }

    /// Clearance, retract, top and floor of the operation shown (the first one when all are shown),
    /// as thin lines across the plot with their values in the right margin, pushed apart to stay legible.
    private func drawHeights(context: inout GraphicsContext, at: (JobToolpath.Point) -> CGPoint, size: CGSize) {
        let operation = path.operations.first { $0.id == filter } ?? path.operations.first
        guard let heights = operation?.heights, !heights.isEmpty else { return }
        let plot = spec.plot
        let ys = heights.map { Double(at(JobToolpath.Point(x: 0, y: 0, z: $0.z)).y) }
        let placed = ToolpathScale.spread(ys, gap: 13, low: Double(plot.minY), high: Double(plot.maxY))
        let labelX = plot.maxX + 10
        for (index, height) in heights.enumerated() {
            let y = CGFloat(ys[index])
            var line = Path()
            line.move(to: CGPoint(x: plot.minX, y: y))
            line.addLine(to: CGPoint(x: plot.maxX + 4, y: y))
            context.stroke(line, with: .color(Palette.tertiary.opacity(0.8)), style: StrokeStyle(lineWidth: 0.5, dash: [2, 3]))
            let labelY = CGFloat(placed[index])
            if abs(labelY - y) > 0.5 {
                var leader = Path()
                leader.move(to: CGPoint(x: plot.maxX + 4, y: y))
                leader.addLine(to: CGPoint(x: labelX - 2, y: labelY))
                context.stroke(leader, with: .color(Palette.tertiary.opacity(0.8)), lineWidth: 0.5)
            }
            context.draw(Text("\(height.label) \(JobToolpath.number(height.z))").font(Typeface.mono(9.5)).foregroundColor(Palette.secondary),
                         at: CGPoint(x: labelX, y: labelY), anchor: .leading)
        }
    }

    private func drawAxisKey(context: GraphicsContext, at origin: CGPoint) {
        let length: CGFloat = 22
        var arrows = Path()
        arrows.move(to: origin); arrows.addLine(to: CGPoint(x: origin.x + length, y: origin.y))
        arrows.move(to: CGPoint(x: origin.x + length - 4, y: origin.y - 2.5)); arrows.addLine(to: CGPoint(x: origin.x + length, y: origin.y))
        arrows.addLine(to: CGPoint(x: origin.x + length - 4, y: origin.y + 2.5))
        arrows.move(to: origin); arrows.addLine(to: CGPoint(x: origin.x, y: origin.y - length))
        arrows.move(to: CGPoint(x: origin.x - 2.5, y: origin.y - length + 4)); arrows.addLine(to: CGPoint(x: origin.x, y: origin.y - length))
        arrows.addLine(to: CGPoint(x: origin.x + 2.5, y: origin.y - length + 4))
        context.stroke(arrows, with: .color(Palette.secondary), lineWidth: 0.9)
        let font = Typeface.mono(9.5, .medium)
        context.draw(Text("X").font(font).foregroundColor(Palette.secondary), at: CGPoint(x: origin.x + length + 4, y: origin.y), anchor: .leading)
        context.draw(Text(spec.view == .top ? "Y" : "Z").font(font).foregroundColor(Palette.secondary),
                     at: CGPoint(x: origin.x + 5, y: origin.y - length), anchor: .leading)
    }

    private func drawScaleBar(context: GraphicsContext, rightEdge: CGFloat, baseline: CGFloat) {
        guard scale > 0 else { return }
        // About 90 points long, so both views show the same bar at their shared scale.
        let millimetres = ToolpathScale.nice(90 / scale)
        let length = CGFloat(millimetres * scale)
        let left = rightEdge - length
        var bar = Path()
        bar.move(to: CGPoint(x: left, y: baseline)); bar.addLine(to: CGPoint(x: rightEdge, y: baseline))
        for x in [left, left + length / 2, rightEdge] {
            bar.move(to: CGPoint(x: x, y: baseline - (x == left + length / 2 ? 2.5 : 4)))
            bar.addLine(to: CGPoint(x: x, y: baseline))
        }
        context.stroke(bar, with: .color(Palette.secondary), lineWidth: 0.9)
        context.draw(Text("\(JobToolpath.number(millimetres)) mm").font(Typeface.mono(9.5)).foregroundColor(Palette.secondary),
                     at: CGPoint(x: left + length / 2, y: baseline - 6), anchor: .bottom)
    }
}

private struct ToolpathLegend: View {
    @Environment(\.accent) private var accent

    var body: some View {
        HStack(spacing: 16) {
            item("Feed cut") { context, size in
                var line = Path(); line.move(to: CGPoint(x: 0, y: size.height / 2)); line.addLine(to: CGPoint(x: size.width, y: size.height / 2))
                context.stroke(line, with: .color(accent), lineWidth: 1.1)
            }
            item("Rapid") { context, size in
                var line = Path(); line.move(to: CGPoint(x: 0, y: size.height / 2)); line.addLine(to: CGPoint(x: size.width, y: size.height / 2))
                context.stroke(line, with: .color(Palette.secondary.opacity(0.8)), style: StrokeStyle(lineWidth: 0.8, dash: [4, 3]))
            }
            item("Stock") { context, size in
                context.stroke(Path(CGRect(x: 1, y: 2, width: size.width - 2, height: size.height - 4)), with: .color(Palette.text.opacity(0.75)), lineWidth: 1)
            }
            item("Finished part envelope") { context, size in
                let r = CGRect(x: 1, y: 2, width: size.width - 2, height: size.height - 4)
                context.fill(Path(r), with: .color(Palette.text.opacity(0.05)))
                context.stroke(Path(r), with: .color(Palette.text.opacity(0.45)), style: StrokeStyle(lineWidth: 0.75, dash: [6, 3]))
            }
            item("Fixture") { context, size in
                drawFixture(context: context, rect: CGRect(x: 1, y: 2, width: size.width - 2, height: size.height - 4), spacing: 5)
            }
            item("Finding") { context, size in
                var mark = Path()
                let c = CGPoint(x: size.width / 2, y: size.height / 2)
                mark.move(to: CGPoint(x: c.x, y: c.y - 5)); mark.addLine(to: CGPoint(x: c.x + 4.5, y: c.y + 3.5))
                mark.addLine(to: CGPoint(x: c.x - 4.5, y: c.y + 3.5)); mark.closeSubpath()
                context.stroke(mark, with: .color(Palette.critical), lineWidth: 1.2)
            }
            item("Marked move and cutter") { context, size in
                var line = Path(); line.move(to: CGPoint(x: 0, y: size.height / 2)); line.addLine(to: CGPoint(x: size.width - 6, y: size.height / 2))
                context.stroke(line, with: .color(Palette.text), lineWidth: 2.2)
                context.stroke(Path(ellipseIn: CGRect(x: size.width - 11, y: size.height / 2 - 5, width: 10, height: 10)), with: .color(Palette.text), lineWidth: 1)
            }
            Spacer(minLength: 0)
        }
    }

    private func item(_ title: String, draw: @escaping (GraphicsContext, CGSize) -> Void) -> some View {
        HStack(spacing: 6) {
            Canvas { context, size in draw(context, size) }.frame(width: 24, height: 12)
            Text(title).font(Typeface.caption).foregroundStyle(Palette.secondary)
        }
    }
}

/// A fixture as a section is drawn: its outline, hatched at 45 degrees. Shared by the views and the legend.
private func drawFixture(context: GraphicsContext, rect r: CGRect, spacing: CGFloat) {
    var hatch = Path()
    var x = r.minX - r.height
    while x < r.maxX {
        hatch.move(to: CGPoint(x: x, y: r.maxY))
        hatch.addLine(to: CGPoint(x: x + r.height, y: r.minY))
        x += spacing
    }
    context.drawLayer { layer in
        layer.clip(to: Path(r))
        layer.stroke(hatch, with: .color(Palette.secondary.opacity(0.45)), lineWidth: 0.5)
    }
    context.stroke(Path(r), with: .color(Palette.secondary), lineWidth: 0.9)
}

// MARK: - Height strip

/// Tool tip Z against program time for the whole program, with a band under it that shows rapid or
/// feed, operation boundaries labelled, and findings ticked. Click or drag to mark the move running.
private struct ToolpathHeightStrip: View {
    let path: JobToolpath
    let shown: Range<Int>
    let marked: Int?
    let choose: (Double) -> Void
    /// The program time under the pointer, for the feed written above the band.
    @State private var hover: Double?
    @Environment(\.accent) private var accent

    var body: some View {
        GeometryReader { proxy in
            let strip = ToolpathStrip(total: path.totalTime, left: Double(StripLayer.left),
                                      width: Double(proxy.size.width - StripLayer.left - StripLayer.right))
            // The whole program is drawn once; only the hover and the marked move redraw as the pointer moves.
            StripLayer(path: path, shown: shown, strip: strip, accent: accent, live: false, hover: nil, marked: nil).equatable()
                .overlay(StripLayer(path: path, shown: shown, strip: strip, accent: accent, live: true, hover: hover, marked: marked))
                .overlay(StripPointer(press: { x in choose(strip.time(Double(x))) },
                                      hover: { x in hover = x.map { strip.time(Double($0)) } }))
        }
        .background(RoundedRectangle(cornerRadius: Metric.smallRadius).fill(Palette.well))
        .overlay(RoundedRectangle(cornerRadius: Metric.smallRadius).strokeBorder(Palette.hairline))
        .accessibilityElement()
        .accessibilityLabel("Height strip: tool tip Z against program time")
    }
}

/// One layer of the height strip: the whole program (`live` false), or the hover and the marked
/// move over it (`live` true), so a pointer move does not redraw every move of a large plan.
private struct StripLayer: View, Equatable {
    let path: JobToolpath
    let shown: Range<Int>
    let strip: ToolpathStrip
    let accent: Color
    let live: Bool
    let hover: Double?
    let marked: Int?

    static let left: CGFloat = 62, right: CGFloat = 16
    private static let plotTop: CGFloat = 40, plotBottom: CGFloat = 118, bandTop: CGFloat = 126, bandHeight: CGFloat = 12

    /// A result's plan never changes, so its digest and move count stand for the whole path.
    nonisolated static func == (a: Self, b: Self) -> Bool {
        a.path.result == b.path.result && a.path.moves.count == b.path.moves.count && a.shown == b.shown
            && a.strip == b.strip && a.accent == b.accent && a.live == b.live && a.hover == b.hover && a.marked == b.marked
    }

    var body: some View {
        Canvas { context, size in draw(context: context, size: size, strip: strip) }
    }

    private func draw(context: GraphicsContext, size: CGSize, strip: ToolpathStrip) {
        guard let heights = path.tipHeights else { return }
        let (low, high) = (heights.lowerBound, heights.upperBound)
        let span = max(high - low, 1e-6)
        func y(_ z: Double) -> CGFloat { Self.plotBottom - CGFloat((z - low) / span) * (Self.plotBottom - Self.plotTop) }
        func x(_ t: Double) -> CGFloat { CGFloat(strip.x(t)) }
        let plotLeft = Self.left, plotRight = size.width - Self.right
        let quiet = Palette.secondary

        if live {
            // Hover: the feed under the pointer, written above the band.
            if let hover, let index = path.move(at: hover) {
                let move = path.moves[index]
                let at = x(hover)
                var line = Path()
                line.move(to: CGPoint(x: at, y: Self.plotTop)); line.addLine(to: CGPoint(x: at, y: Self.bandTop + Self.bandHeight))
                context.stroke(line, with: .color(quiet.opacity(0.6)), style: StrokeStyle(lineWidth: 0.6, dash: [2, 2]))
                let text = move.kind == .rapid ? "Rapid" : "Feed \(move.feed.map { JobToolpath.number($0) } ?? "—") mm/min"
                let label = Text(text).font(Typeface.mono(9.5)).foregroundColor(Palette.text)
                let width = context.resolve(label).measure(in: CGSize(width: 300, height: 20)).width
                let lx = min(max(at + 6, plotLeft), plotRight - width)
                context.draw(label, at: CGPoint(x: lx, y: Self.bandTop - 2), anchor: .bottomLeading)
            }

            // The marked move.
            if let marked, path.moves.indices.contains(marked) {
                let move = path.moves[marked]
                let a = x(move.startTime), b = x(move.endTime)
                context.fill(Path(CGRect(x: a, y: Self.plotTop, width: max(b - a, 1), height: Self.bandTop + Self.bandHeight - Self.plotTop)),
                             with: .color(Palette.text.opacity(0.08)))
                var span = Path()
                span.move(to: CGPoint(x: a, y: y(move.start.z))); span.addLine(to: CGPoint(x: b, y: y(move.end.z)))
                context.stroke(span, with: .color(Palette.text), lineWidth: 2.2)
                for edge in [a, b] {
                    var line = Path()
                    line.move(to: CGPoint(x: edge, y: Self.plotTop)); line.addLine(to: CGPoint(x: edge, y: Self.bandTop + Self.bandHeight))
                    context.stroke(line, with: .color(Palette.text.opacity(0.7)), lineWidth: 0.7)
                }
            }
            return
        }

        context.draw(Text("TOOL TIP Z AGAINST PROGRAM TIME").font(Typeface.mono(10, .medium)).foregroundColor(Palette.tertiary),
                     at: CGPoint(x: 12, y: 6), anchor: .topLeading)
        // Z axis: the highest and lowest tip heights.
        var axis = Path()
        axis.move(to: CGPoint(x: plotLeft, y: Self.plotTop)); axis.addLine(to: CGPoint(x: plotLeft, y: Self.plotBottom))
        for z in [low, high] {
            axis.move(to: CGPoint(x: plotLeft - 4, y: y(z))); axis.addLine(to: CGPoint(x: plotLeft, y: y(z)))
            context.draw(Text("Z \(JobToolpath.number(z))").font(Typeface.mono(9.5)).foregroundColor(quiet),
                         at: CGPoint(x: plotLeft - 7, y: y(z)), anchor: .trailing)
        }
        context.stroke(axis, with: .color(Palette.hairlineStrong), lineWidth: 0.8)

        // Operation boundaries, labelled where there is room.
        var labelEnd: CGFloat = -.infinity
        for operation in path.operations {
            guard let first = operation.moves.first else { continue }
            let at = x(path.moves[first].startTime)
            var line = Path()
            line.move(to: CGPoint(x: at, y: Self.plotTop - 4)); line.addLine(to: CGPoint(x: at, y: Self.bandTop + Self.bandHeight))
            context.stroke(line, with: .color(Palette.hairlineStrong), lineWidth: 0.6)
            let label = Text(operation.id).font(Typeface.mono(9.5, .medium)).foregroundColor(Palette.secondary)
            let width = context.resolve(label).measure(in: CGSize(width: 400, height: 20)).width
            if at + 4 > labelEnd + 8 && at + 4 + width <= plotRight {
                context.draw(label, at: CGPoint(x: at + 4, y: Self.plotTop - 4), anchor: .bottomLeading)
                labelEnd = at + 4 + width
            }
        }

        // The step line, and the feed band under it. Moves outside the operation shown are lighter.
        var shownPath = Path(), otherPath = Path()
        for move in path.moves {
            let a = CGPoint(x: x(move.startTime), y: y(move.start.z)), b = CGPoint(x: x(move.endTime), y: y(move.end.z))
            if shown.contains(move.id) {
                shownPath.move(to: a); shownPath.addLine(to: b)
            } else {
                otherPath.move(to: a); otherPath.addLine(to: b)
            }
            let band = CGRect(x: a.x, y: Self.bandTop, width: max(b.x - a.x, 0.5), height: Self.bandHeight)
            let fill = move.kind == .feed ? accent.opacity(shown.contains(move.id) ? 0.55 : 0.2) : quiet.opacity(0.18)
            context.fill(Path(band), with: .color(fill))
        }
        context.stroke(otherPath, with: .color(quiet.opacity(0.5)), lineWidth: 0.8)
        context.stroke(shownPath, with: .color(Palette.text.opacity(0.85)), lineWidth: 1)
        context.draw(Text("FEED").font(Typeface.mono(8.5, .medium)).foregroundColor(Palette.tertiary),
                     at: CGPoint(x: plotLeft - 7, y: Self.bandTop + Self.bandHeight / 2), anchor: .trailing)

        // Time axis ticks.
        let step = ToolpathStrip.tick(total: path.totalTime, count: max(2, Int((plotRight - plotLeft) / 110)))
        var ticks = Path()
        var t = 0.0
        let tickY = Self.bandTop + Self.bandHeight + 2
        while t <= path.totalTime + 1e-9 {
            ticks.move(to: CGPoint(x: x(t), y: tickY)); ticks.addLine(to: CGPoint(x: x(t), y: tickY + 4))
            context.draw(Text(JobToolpath.clock(t)).font(Typeface.mono(9.5)).foregroundColor(quiet),
                         at: CGPoint(x: x(t), y: tickY + 6), anchor: .top)
            t += step
        }
        context.stroke(ticks, with: .color(Palette.hairlineStrong), lineWidth: 0.8)

        // Findings, ticked above the plot at their move.
        for finding in path.findings {
            guard let index = finding.move else { continue }
            let move = path.moves[index]
            let at = x((move.startTime + move.endTime) / 2)
            var mark = Path()
            mark.move(to: CGPoint(x: at, y: Self.plotTop + 7)); mark.addLine(to: CGPoint(x: at + 4.5, y: Self.plotTop - 1))
            mark.addLine(to: CGPoint(x: at - 4.5, y: Self.plotTop - 1)); mark.closeSubpath()
            context.fill(mark, with: .color(Palette.card))
            context.stroke(mark, with: .color(Tone.forSeverity(finding.severity).color), lineWidth: 1.1)
        }
    }
}

/// The strip's pointer: a press or drag marks the move under it, and hovering shows the feed. An
/// AppKit view, so every mouse event the window delivers reaches it, the first click included.
private struct StripPointer: NSViewRepresentable {
    let press: (CGFloat) -> Void
    let hover: (CGFloat?) -> Void

    func makeNSView(context: Context) -> PointerView {
        let view = PointerView()
        view.press = press
        view.hover = hover
        return view
    }

    func updateNSView(_ view: PointerView, context: Context) {
        view.press = press
        view.hover = hover
    }

    final class PointerView: NSView {
        var press: (CGFloat) -> Void = { _ in }
        var hover: (CGFloat?) -> Void = { _ in }

        override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            trackingAreas.forEach(removeTrackingArea)
            addTrackingArea(NSTrackingArea(rect: bounds, options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                           owner: self))
        }

        private func x(_ event: NSEvent) -> CGFloat { convert(event.locationInWindow, from: nil).x }

        override func mouseDown(with event: NSEvent) { press(x(event)) }
        override func mouseDragged(with event: NSEvent) { press(x(event)) }
        override func mouseMoved(with event: NSEvent) { hover(x(event)) }
        override func mouseExited(with event: NSEvent) { hover(nil) }
    }
}
