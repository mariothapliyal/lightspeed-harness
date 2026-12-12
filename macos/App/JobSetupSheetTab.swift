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
                    strip(sheet)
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

    private func strip(_ sheet: JobSetupSheet) -> some View {
        Panel("Setup sheet", subtitle: sheet.released ? "The released sheet for the person at the machine, as the hub stored it. It prints on A4 as shown." : "The sheet for the person at the machine, built by the hub from this result. It prints on A4 as shown.") {
            HStack(spacing: 8) {
                Button {
                    SetupSheetPrinter.print(sheet)
                } label: { Label("Print…", systemImage: "printer") }
                .buttonStyle(GhostButtonStyle())
                .help("Print the setup sheet on A4, black on white")
                Button {
                    switch SetupSheetPrinter.askAndSavePDF(sheet) {
                    case .written(let url):
                        store.banner = Banner(kind: .success, title: "Saved the setup sheet as \(url.lastPathComponent).",
                                              detail: "\(url.path). Its sheet digest is \(Format.short(sheet.sheetDigest)).")
                    case .failed(let url):
                        store.banner = Banner(kind: .failure, title: "The setup sheet was not saved.",
                                              detail: "The macOS print system did not write \(url.path). Check that the folder can be written to, then save again.")
                    case .cancelled:
                        break
                    }
                } label: { Label("Save as PDF…", systemImage: "arrow.down.doc") }
                .buttonStyle(GhostButtonStyle())
                .help("Save the setup sheet as a PDF through the macOS print system")
            }
        } content: {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 10) {
                    StatusPill(text: sheet.released ? "RELEASED" : "NOT RELEASED", tone: sheet.released ? .positive : .critical)
                    Text(sheet.releaseText).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text)
                        .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
                    Spacer()
                    VStack(alignment: .trailing, spacing: 3) {
                        MonoLabel("Sheet \(Format.short(sheet.sheetDigest, 16))")
                        if let release = sheet.releaseDigest { MonoLabel("Release \(Format.short(release, 16))") }
                    }
                }
                if sheet.released {
                    Text("This is the sheet the hub stored when it released the program. Its digest is the one the release names.")
                        .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
                }
                ForEach(sheet.findings, id: \.self) { finding in
                    AlertRow(text: finding, tone: .warning)
                }
            }
        }
    }
}

/// The sheet as a sheet of paper: the same text view that prints, at the A4 text width.
private struct SetupSheetPaper: View {
    let sheet: JobSetupSheet

    var body: some View {
        let view = SetupSheetTextView.make(sheet)
        HStack {
            Spacer(minLength: 0)
            SheetTextHost(sheet: sheet)
                .frame(width: view.frame.width, height: view.contentHeight)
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
        let fresh = SetupSheetTextView.make(sheet)
        if let storage = view.textStorage, let text = fresh.textStorage, storage != text {
            storage.setAttributedString(text)
        }
    }
}
