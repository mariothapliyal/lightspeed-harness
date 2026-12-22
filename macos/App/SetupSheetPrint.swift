import AppKit
import UniformTypeIdentifiers

// The setup sheet as a page: black text on white, A4, whatever the app's theme. The same text view
// is shown in the Setup sheet tab and handed to the macOS print system, so what is on screen is
// what prints. Every word and number is the hub's (`lsh job setup-sheet`); this file only lays
// them out. Meaning is never carried by colour: a changed tool says CHANGED in words.

extension JobSetupSheet {
    /// The release state as the sheet shows it: in capitals when not released, so it reads first.
    var releaseLine: String { released ? releaseText : releaseText.uppercased() }
    /// The hashes that tie the page to the job, with the sheet's own digest last.
    var hashRows: [SheetRow] { footer + [SheetRow(label: "Sheet digest", value: sheetDigest)] }
}

@MainActor
enum SetupSheetLayout {
    /// A4 in points.
    static let paper = NSSize(width: 595.28, height: 841.89)
    static let sideMargin: CGFloat = 36
    /// The same at the top and the foot. With a 54 pt top and a 96 pt foot the text ran over the
    /// footer digests on the first page; with both equal it does not. The cause was not found.
    static let topMargin: CGFloat = 92
    static let bottomMargin: CGFloat = 92
    static var textWidth: CGFloat { (paper.width - 2 * sideMargin).rounded(.down) }

    static let ink = NSColor.black
    static let rule = NSColor(white: 0.35, alpha: 1)
    static let headerFill = NSColor(white: 0.9, alpha: 1)

    static func font(_ size: CGFloat, _ weight: NSFont.Weight = .regular) -> NSFont {
        NSFont.systemFont(ofSize: size, weight: weight)
    }

    static func mono(_ size: CGFloat, _ weight: NSFont.Weight = .regular) -> NSFont {
        NSFont.monospacedSystemFont(ofSize: size, weight: weight)
    }
}

/// Builds the sheet's text: sections of paragraphs and ruled tables.
@MainActor
struct SetupSheetDocument {
    let sheet: JobSetupSheet
    private let text = NSMutableAttributedString()

    init(_ sheet: JobSetupSheet) { self.sheet = sheet }

    private struct CachedSheet {
        let sheet: JobSetupSheet
        let text: NSAttributedString
        let height: CGFloat
    }

    private static var cache: [CachedSheet] = []

    /// Builds and measures a setup sheet once per distinct `JobSetupSheet`, caching the result so
    /// SwiftUI redraws never reconstruct `NSTextTable` blocks or run `NSLayoutManager` redundantly.
    static func rendered(_ sheet: JobSetupSheet) -> (text: NSAttributedString, height: CGFloat) {
        if let hit = cache.first(where: { $0.sheet == sheet }) {
            return (hit.text, hit.height)
        }
        let attributed = text(sheet)
        let width = SetupSheetLayout.textWidth
        let storage = NSTextStorage(attributedString: attributed)
        let layout = NSLayoutManager()
        storage.addLayoutManager(layout)
        let container = NSTextContainer(size: NSSize(width: width, height: .greatestFiniteMagnitude))
        container.widthTracksTextView = false
        container.lineFragmentPadding = 0
        layout.addTextContainer(container)
        layout.ensureLayout(for: container)
        let height = ceil(layout.usedRect(for: container).height)
        cache.append(CachedSheet(sheet: sheet, text: attributed, height: height))
        if cache.count > 4 { cache.removeFirst() }
        return (attributed, height)
    }

    static func text(_ sheet: JobSetupSheet) -> NSAttributedString {
        let document = SetupSheetDocument(sheet)
        document.build()
        return document.text
    }

    private func paragraph(_ string: String, font: NSFont, before: CGFloat = 0, after: CGFloat = 4) {
        let style = NSMutableParagraphStyle()
        style.paragraphSpacingBefore = before
        style.paragraphSpacing = after
        text.append(NSAttributedString(string: string + "\n", attributes: [
            .font: font, .foregroundColor: SetupSheetLayout.ink, .paragraphStyle: style
        ]))
    }

    private func heading(_ title: String) {
        paragraph(title.uppercased(), font: SetupSheetLayout.font(10.5, .bold), before: 12, after: 4)
    }

    /// One table: a header row when `titles` is given, then the rows. Widths are percentages.
    private func table(widths: [CGFloat], titles: [String]? = nil, rows: [[String]],
                       strong: (Int, Int) -> Bool = { _, column in column == 0 }, size: CGFloat = 8.5,
                       monoColumns: Set<Int> = []) {
        let table = NSTextTable()
        table.numberOfColumns = widths.count
        table.layoutAlgorithm = .fixedLayoutAlgorithm
        table.collapsesBorders = true
        table.setContentWidth(100, type: .percentageValueType)
        var all: [(cells: [String], header: Bool)] = []
        if let titles { all.append((titles, true)) }
        all += rows.map { ($0, false) }
        for (rowIndex, row) in all.enumerated() {
            for (column, cell) in row.cells.enumerated() where column < widths.count {
                let block = NSTextTableBlock(table: table, startingRow: rowIndex, rowSpan: 1,
                                             startingColumn: column, columnSpan: 1)
                block.setContentWidth(widths[column], type: .percentageValueType)
                block.setWidth(0.5, type: .absoluteValueType, for: .border)
                block.setBorderColor(SetupSheetLayout.rule)
                block.setWidth(3, type: .absoluteValueType, for: .padding)
                if row.header { block.backgroundColor = SetupSheetLayout.headerFill }
                let style = NSMutableParagraphStyle()
                style.textBlocks = [block]
                let bold = row.header || strong(rowIndex - (titles == nil ? 0 : 1), column)
                let font = monoColumns.contains(column) && !row.header
                    ? SetupSheetLayout.mono(size - 0.5, bold ? .semibold : .regular)
                    : SetupSheetLayout.font(size, bold ? .semibold : .regular)
                text.append(NSAttributedString(string: cell + "\n", attributes: [
                    .font: font, .foregroundColor: SetupSheetLayout.ink, .paragraphStyle: style
                ]))
            }
        }
    }

    private func rows(_ rows: [SheetRow], monoValues: Bool = false) {
        table(widths: [26, 74], rows: rows.map { [$0.label, $0.value] }, monoColumns: monoValues ? [1] : [])
    }

    private func build() {
        paragraph("Setup sheet", font: SetupSheetLayout.font(17, .bold), after: 2)
        paragraph("Job \(sheet.job). For the person at the machine. Result: \(sheet.resultStateText).",
                  font: SetupSheetLayout.font(9.5), after: 6)
        // The release state, boxed so it reads first.
        table(widths: [99], rows: [[sheet.releaseLine]],
              strong: { _, _ in true }, size: 12)
        if !sheet.findings.isEmpty {
            // Beside the release, so nobody reads the old figures first.
            heading(sheet.released ? "Changed since the release" : "Changed since the run")
            table(widths: [99], rows: sheet.findings.map { [$0] }, strong: { _, _ in true }, size: 10)
            paragraph("The hub said this when the page was read. It is not part of the sheet whose digest is below.",
                      font: SetupSheetLayout.font(8), before: 2, after: 4)
        }

        heading("Job")
        rows(sheet.header)

        heading("Stock")
        rows(sheet.stockRows)

        heading("Work zero")
        rows(sheet.workZeroRows)
        paragraph(sheet.workZeroRule, font: SetupSheetLayout.font(9, .semibold), before: 4)

        heading("Fixtures")
        if sheet.fixtures.isEmpty {
            paragraph("The job declares no fixtures.", font: SetupSheetLayout.font(9))
        } else {
            table(widths: [16, 16, 16, 16, 22, 14],
                  titles: ["Record", "Frame", "Min corner", "Max corner", "Converted corners", "Stock contact"],
                  rows: sheet.fixtures.map { fixture in
                      [fixture.id, fixture.frameText, fixture.minText, fixture.maxText, fixture.convertedCorners, fixture.contactText]
                  })
            let notes = Array(Set(sheet.fixtures.map(\.recordText) + sheet.fixtures.compactMap { fixture in
                fixture.convertedMinText == nil ? nil : fixture.convertedText
            })).sorted()
            for note in notes { paragraph(note, font: SetupSheetLayout.font(8), before: 2, after: 1) }
        }

        heading("Tools")
        table(widths: [7, 19, 15, 10, 16, 16, 17],
              titles: ["Station", "Tool", "Holder, stick-out", "Gauge length, declared",
                       "Measured at the run, status", sheet.nowTitle, "Changed since the run"],
              rows: sheet.tools.map { tool in
                  let changed: String
                  switch tool.changed {
                  case true?: changed = "CHANGED. \(tool.changedText)"
                  case false?: changed = "No. \(tool.changedText)"
                  case nil: changed = tool.changedText
                  }
                  let diameter = tool.diameterAtRun.isEmpty ? "" : "\ndiameter \(tool.diameterAtRun)"
                  let station = tool.lengthComp.isEmpty ? tool.station : "\(tool.station)\n\(tool.lengthComp)"
                  return [station, "\(tool.id)\n\(tool.cutterText)\n\(tool.sourceText)",
                          "\(tool.holder)\n\(tool.stickOut)", tool.declaredGauge,
                          "\(tool.measuredAtRun)\(diameter)\n\(tool.statusAtRun)", "\(tool.measuredNow)\n\(tool.statusNow)", changed]
              },
              strong: { row, column in
                  column == 0 || (column == 6 && row < sheet.tools.count && sheet.tools[row].changed == true)
              })

        heading("Operations, in order")
        for operation in sheet.operations {
            paragraph("\(operation.number). \(operation.id): \(operation.strategyText), station \(operation.station), estimated time \(operation.time)",
                      font: SetupSheetLayout.font(9.5, .semibold), before: 4, after: 3)
            var pairs: [[String]] = []
            var index = 0
            while index < operation.settings.count {
                let left = operation.settings[index]
                let right = index + 1 < operation.settings.count ? operation.settings[index + 1] : SheetRow(label: "", value: "")
                pairs.append([left.label, left.value, right.label, right.value])
                index += 2
            }
            table(widths: [18, 32, 18, 32], rows: pairs, strong: { _, column in column == 0 || column == 2 })
        }

        heading("Time")
        paragraph("Total estimated time: \(sheet.totalTime).", font: SetupSheetLayout.font(9.5, .semibold), after: 2)
        paragraph(sheet.timeNote, font: SetupSheetLayout.font(8.5))

        heading("At the machine")
        for check in sheet.atTheMachine {
            paragraph("[   ]  \(check)", font: SetupSheetLayout.font(9.5), after: 5)
        }
        paragraph("Checked by ______________________   Date ____________", font: SetupSheetLayout.font(9.5), before: 6)

        heading("Hashes")
        rows(sheet.hashRows, monoValues: true)
    }
}

/// The sheet's text view: fixed A4 text width, black on white, with the release state, the time it
/// was read and the digests drawn on every printed page.
final class SetupSheetTextView: NSTextView {
    private var headLine = ""
    /// When the sheet was read, on paper only: the one on screen is kept up to date.
    private var readLine = ""
    private var footRows: [SheetRow] = []
    private var renderedSheet: JobSetupSheet?

    @MainActor
    static func make(_ paper: PaperSheet) -> SetupSheetTextView {
        let view = make(paper.sheet)
        view.readLine = paper.readLine
        return view
    }

    @MainActor
    static func make(_ sheet: JobSetupSheet) -> SetupSheetTextView {
        let width = SetupSheetLayout.textWidth
        let rendered = SetupSheetDocument.rendered(sheet)
        let storage = NSTextStorage(attributedString: rendered.text)
        let layout = NSLayoutManager()
        storage.addLayoutManager(layout)
        let container = NSTextContainer(size: NSSize(width: width, height: .greatestFiniteMagnitude))
        container.widthTracksTextView = false
        container.lineFragmentPadding = 0
        layout.addTextContainer(container)
        layout.ensureLayout(for: container)
        let view = SetupSheetTextView(frame: NSRect(x: 0, y: 0, width: width, height: rendered.height), textContainer: container)
        view.isEditable = false
        view.isSelectable = true
        view.drawsBackground = true
        view.backgroundColor = .white
        view.textContainerInset = .zero
        view.isVerticallyResizable = false
        view.isHorizontallyResizable = false
        view.appearance = NSAppearance(named: .aqua)
        view.describe(sheet)
        return view
    }

    @MainActor
    func apply(_ sheet: JobSetupSheet) {
        guard renderedSheet != sheet else { return }
        let rendered = SetupSheetDocument.rendered(sheet)
        textStorage?.setAttributedString(rendered.text)
        frame.size.height = rendered.height
        describe(sheet)
    }

    /// The page head, foot and label for this sheet.
    @MainActor
    private func describe(_ sheet: JobSetupSheet) {
        headLine = "Setup sheet, job \(sheet.job). \(sheet.releaseLine)"
        footRows = sheet.hashRows
        renderedSheet = sheet
        setAccessibilityLabel("Setup sheet for job \(sheet.job)")
    }

    /// Where each printed page starts, worked out from the laid-out lines so no line is cut.
    private var pageTops: [CGFloat] = []

    private func paginate() {
        let pageHeight = SetupSheetLayout.paper.height - SetupSheetLayout.topMargin - SetupSheetLayout.bottomMargin
        guard let layout = layoutManager, let container = textContainer else {
            pageTops = [0]
            return
        }
        var lines: [NSRect] = []
        let glyphs = layout.glyphRange(for: container)
        layout.enumerateLineFragments(forGlyphRange: glyphs) { rect, _, _, _, _ in lines.append(rect) }
        lines.sort { $0.minY < $1.minY }
        var tops: [CGFloat] = [0]
        for line in lines {
            let top = tops[tops.count - 1]
            if line.maxY > top + pageHeight && line.minY > top { tops.append(line.minY) }
        }
        pageTops = tops
    }

    override func knowsPageRange(_ range: NSRangePointer) -> Bool {
        paginate()
        range.pointee = NSRange(location: 1, length: pageTops.count)
        return true
    }

    override func rectForPage(_ page: Int) -> NSRect {
        guard page >= 1, page <= pageTops.count else { return .zero }
        let top = pageTops[page - 1]
        let bottom = page < pageTops.count ? pageTops[page] : bounds.height
        return NSRect(x: 0, y: top, width: bounds.width, height: bottom - top)
    }

    override func drawPageBorder(with borderSize: NSSize) {
        guard let operation = NSPrintOperation.current else { return }
        // The print system sets up the whole sheet of paper here. Positions are worked out from
        // the top of the page whether or not its context is flipped.
        let flipped = NSGraphicsContext.current?.isFlipped ?? false
        func y(_ fromTop: CGFloat, _ height: CGFloat) -> CGFloat {
            flipped ? fromTop : borderSize.height - fromTop - height
        }
        let left = SetupSheetLayout.sideMargin
        let right = borderSize.width - SetupSheetLayout.sideMargin
        let head: [NSAttributedString.Key: Any] = [.font: SetupSheetLayout.font(8.5, .semibold), .foregroundColor: SetupSheetLayout.ink]
        let headHeight = (headLine as NSString).size(withAttributes: head).height
        (headLine as NSString).draw(at: NSPoint(x: left, y: y(24, headHeight)), withAttributes: head)
        let pageText = "Page \(operation.currentPage) of \(operation.pageRange.length)" as NSString
        let pageSize = pageText.size(withAttributes: head)
        pageText.draw(at: NSPoint(x: right - pageSize.width, y: y(24, headHeight)), withAttributes: head)
        SetupSheetLayout.rule.setFill()
        NSRect(x: left, y: y(38, 0.5), width: right - left, height: 0.5).fill()
        if !readLine.isEmpty {
            let read: [NSAttributedString.Key: Any] = [.font: SetupSheetLayout.font(8), .foregroundColor: SetupSheetLayout.ink]
            let line = readLine as NSString
            line.draw(at: NSPoint(x: left, y: y(43, line.size(withAttributes: read).height)), withAttributes: read)
        }
        let foot: [NSAttributedString.Key: Any] = [.font: SetupSheetLayout.mono(6.3), .foregroundColor: SetupSheetLayout.ink]
        var top = borderSize.height - SetupSheetLayout.bottomMargin + 12
        NSRect(x: left, y: y(top - 4, 0.5), width: right - left, height: 0.5).fill()
        for row in footRows {
            let line = "\(row.label): \(row.value)" as NSString
            line.draw(at: NSPoint(x: left, y: y(top, line.size(withAttributes: foot).height)), withAttributes: foot)
            top += 9
        }
    }
}

/// Print and Save as PDF, through the macOS print system.
@MainActor
enum SetupSheetPrinter {
    static func printInfo() -> NSPrintInfo {
        let info = (NSPrintInfo.shared.copy() as? NSPrintInfo) ?? NSPrintInfo()
        info.paperSize = SetupSheetLayout.paper
        info.orientation = .portrait
        info.leftMargin = SetupSheetLayout.sideMargin
        info.rightMargin = SetupSheetLayout.sideMargin
        info.topMargin = SetupSheetLayout.topMargin
        info.bottomMargin = SetupSheetLayout.bottomMargin
        info.horizontalPagination = .fit
        info.verticalPagination = .automatic
        info.isHorizontallyCentered = false
        info.isVerticallyCentered = false
        return info
    }

    /// Opens the print panel for the sheet.
    static func print(_ paper: PaperSheet) {
        let operation = NSPrintOperation(view: SetupSheetTextView.make(paper), printInfo: printInfo())
        operation.jobTitle = "Setup sheet \(paper.sheet.job)"
        operation.showsPrintPanel = true
        operation.showsProgressPanel = true
        operation.run()
    }

    /// Writes the sheet as a PDF at `url` through the print system. True when the print system says
    /// it ran and the file is there, newly written: a file it replaced must have changed.
    @discardableResult
    static func savePDF(_ paper: PaperSheet, to url: URL) -> Bool {
        let written = { try? FileManager.default.attributesOfItem(atPath: url.path)[.modificationDate] as? Date }
        let before = written()
        let info = printInfo()
        info.jobDisposition = .save
        info.dictionary().setValue(url, forKey: NSPrintInfo.AttributeKey.jobSavingURL.rawValue)
        let operation = NSPrintOperation(view: SetupSheetTextView.make(paper), printInfo: info)
        operation.jobTitle = "Setup sheet \(paper.sheet.job)"
        operation.showsPrintPanel = false
        operation.showsProgressPanel = false
        guard operation.run(), let after = written() else { return false }
        return before.map { after > $0 } ?? true
    }

    /// What Save as PDF did.
    enum Saved {
        case written(URL)
        case cancelled
        /// The print system did not write the file, for example to a folder that cannot be written.
        case failed(URL)
    }

    /// Asks where to save, then writes the PDF.
    static func askAndSavePDF(_ paper: PaperSheet) -> Saved {
        let panel = NSSavePanel()
        panel.message = "Save the setup sheet as a PDF. The macOS print system writes it."
        panel.allowedContentTypes = [.pdf]
        panel.nameFieldStringValue = "\(paper.sheet.job)-setup-sheet.pdf"
        guard panel.runModal() == .OK, let url = panel.url else { return .cancelled }
        return savePDF(paper, to: url) ? .written(url) : .failed(url)
    }
}
