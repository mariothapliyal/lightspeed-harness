import AppKit
import SwiftUI

// The Setup sheet tab of a job: the page for the person at the machine, as the hub builds it, laid
// out as it prints (black on white, A4) in every theme. Print and Save as PDF hand the same page to
// the macOS print system.

struct JobSetupSheetTab: View {
    let resultID: String?
    @EnvironmentObject private var store: WorkspaceStore

    var body: some View {
        if let resultID {
            let answer = store.jobSetupSheetAnswer(resultID)
            HubAnswer(answer: answer) { metadata in
                let sheet = JobSetupSheet(metadata: metadata, findings: answer?["findings"]?.strings ?? [])
                VStack(alignment: .leading, spacing: Metric.gutter) {
                    strip(sheet, resultID)
                    SetupSheetPaper(sheet: sheet)
                }
            }
        } else {
            Panel("Not run yet") {
                EmptyState(icon: "doc.text", title: "No setup sheet yet",
                           message: "The hub builds the setup sheet from a result's stored manifest and plan. Run the job first.")
            }
        }
    }

    private func strip(_ sheet: JobSetupSheet, _ resultID: String) -> some View {
        Panel("Setup sheet", subtitle: sheet.released ? "The released sheet for the person at the machine, as the hub stored it. It prints on A4 as shown." : "The sheet for the person at the machine, built by the hub from this result. It prints on A4 as shown.") {
            HStack(spacing: 8) {
                CommandButton("Print…", systemImage: "printer", key: WorkspaceStore.paperKey(resultID)) {
                    Task { if let paper = await store.setupSheetForPaper(resultID), store.mayUse(paper) { SetupSheetPrinter.print(paper) } }
                }
                .buttonStyle(GhostButtonStyle())
                .help("Read the setup sheet from the hub again, then print it on A4, black on white")
                CommandButton("Save as PDF…", systemImage: "arrow.down.doc", key: WorkspaceStore.paperKey(resultID)) {
                    Task { if let paper = await store.setupSheetForPaper(resultID), store.mayUse(paper) { save(paper) } }
                }
                .buttonStyle(GhostButtonStyle())
                .help("Read the setup sheet from the hub again, then save it as a PDF through the macOS print system")
            }
        } content: {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 10) {
                    StatusPill(text: sheet.released ? "RELEASED" : "NOT RELEASED", tone: sheet.released ? .positive : .critical)
                    // On screen the release time is local, as the Run tab shows times; the stored and printed
                    // sheet keep the hub's UTC text, which is the help.
                    let release = JobText.localTimes(in: sheet.releaseText)
                    Text(release)
                        .font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                        .help(release == sheet.releaseText ? "" : sheet.releaseText)
                    Spacer()
                    VStack(alignment: .trailing, spacing: 3) {
                        MonoLabel("Sheet \(Format.short(sheet.sheetDigest, 16))")
                        if let release = sheet.releaseDigest { MonoLabel("Release \(Format.short(release, 16))") }
                    }
                }
                if sheet.released {
                    Text("This is the sheet the hub stored when it released the program. Its digest is the one the release names. Its measurements are the shop's at the release; what has changed since is named here and on the page.")
                        .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
                }
                ForEach(sheet.findings, id: \.self) { finding in
                    AlertRow(text: finding, tone: .warning)
                }
            }
        }
    }

    private func save(_ paper: PaperSheet) {
        switch SetupSheetPrinter.askAndSavePDF(paper) {
        case .written(let url):
            store.banner = Banner(kind: .success, title: "Saved the setup sheet as \(url.lastPathComponent).",
                                  detail: "\(url.path). Its sheet digest is \(Format.short(paper.sheet.sheetDigest)).")
        case .failed(let url):
            store.banner = Banner(kind: .failure, title: "The setup sheet was not saved.",
                                  detail: "The macOS print system did not write \(url.path). Check that the folder can be written to, then save again.")
        case .cancelled:
            break
        }
    }
}

/// The sheet as a sheet of paper: the same text view that prints, at the A4 text width.
private struct SetupSheetPaper: View {
    let sheet: JobSetupSheet

    var body: some View {
        let rendered = SetupSheetDocument.rendered(sheet)
        HStack {
            Spacer(minLength: 0)
            SheetTextHost(sheet: sheet)
                .frame(width: SetupSheetLayout.textWidth, height: rendered.height)
                .padding(.horizontal, SetupSheetLayout.sideMargin)
                .padding(.vertical, SetupSheetLayout.sideMargin)
                .background(Color.white)
                .overlay(Rectangle().stroke(Palette.hairlineStrong, lineWidth: 1))
            Spacer(minLength: 0)
        }
    }
}

private struct SheetTextHost: NSViewRepresentable {
    let sheet: JobSetupSheet

    func makeNSView(context: Context) -> SetupSheetTextView { SetupSheetTextView.make(sheet) }

    func updateNSView(_ view: SetupSheetTextView, context: Context) {
        view.apply(sheet)
    }
}
