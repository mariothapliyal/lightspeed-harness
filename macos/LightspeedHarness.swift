import AppKit
import SwiftUI
import UniformTypeIdentifiers

@main
struct LightspeedHarnessApp: App {
    var body: some Scene {
        Window("Lightspeed Harness", id: "inspection") {
            InspectionView()
        }
        .defaultSize(width: 600, height: 540)
    }
}

private struct InspectionView: View {
    private enum Status {
        case ready, running, finished(Inspection), failed(String)
    }

    @State private var file: URL?
    @State private var stlUnit: STLUnit?
    @State private var status = Status.ready
    @State private var activeTask: Task<Void, Never>?
    @State private var cancelToken: ProcessCancelToken?
    @State private var historyNotice: String?

    private var isSTL: Bool { file?.pathExtension.lowercased() == "stl" }
    private var isRunning: Bool {
        if case .running = status { return true }
        return false
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 6) {
                Text("Part inspection").font(.largeTitle.bold())
                Text("Check a STEP or STL file on this Mac. No machine is connected.")
                    .foregroundStyle(.secondary)
            }
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Button("Choose Part…", action: choosePart)
                    Button("Use Sample Part", action: chooseSample)
                    Button("Clear History", action: clearHistory)
                    Spacer()
                    Button("Run Inspection", action: inspect)
                        .keyboardShortcut(.defaultAction)
                        .buttonStyle(.borderedProminent)
                        .disabled(file == nil || (isSTL && stlUnit == nil))
                }
                Text(file?.lastPathComponent ?? "No part selected")
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                if let historyNotice {
                    Text(historyNotice)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                if isSTL {
                    Picker("STL export unit", selection: $stlUnit) {
                        Text("Choose a unit").tag(nil as STLUnit?)
                        ForEach(STLUnit.allCases) { unit in
                            Text(unit.label).tag(Optional(unit))
                        }
                    }
                    .fixedSize()
                    .onChange(of: stlUnit) { _ in status = .ready }
                }
            }
            .disabled(isRunning)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    switch status {
                    case .ready:
                        Text("Choose a part or use the sample to get started.")
                            .foregroundStyle(.secondary)
                    case .running:
                        HStack(spacing: 12) {
                            ProgressView("Inspecting part…")
                            Spacer()
                            Button("Cancel", role: .cancel, action: cancelInspection)
                        }
                    case .finished(let report):
                        results(report)
                    case .failed(let message):
                        Label("Could not inspect the part", systemImage: "exclamationmark.circle")
                            .font(.title2.bold())
                        Text(message).textSelection(.enabled)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(24)
        .frame(minWidth: 510, minHeight: 380)
        .onDisappear { cancelInspection() }
    }

    private func results(_ report: Inspection) -> some View {
        Group {
            Label(report.passed ? "Inspection passed" : "Inspection did not pass",
                  systemImage: report.passed ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                .font(.title2.bold())
                .foregroundStyle(report.passed ? Color.green : Color.orange)
            if let measurements = report.measurements {
                Text("Volume: \(Inspection.formatMeasurement(measurements.volume_mm3)) mm³")
                Text("Surface area: \(Inspection.formatMeasurement(measurements.area_mm2)) mm²")
                if let dims = measurements.bboxDimensionsMM {
                    let x = Inspection.formatMeasurement(dims[0])
                    let y = Inspection.formatMeasurement(dims[1])
                    let z = Inspection.formatMeasurement(dims[2])
                    Text("Bounding box: \(x) × \(y) × \(z) mm")
                }
            }
            if !report.features.isEmpty {
                Text("Features").font(.headline)
                ForEach(report.features) { feature in
                    if let length = feature.length_mm {
                        Text("\(featureName(feature)): ⌀ \(Inspection.formatMeasurement(feature.diameter_mm)) mm, length \(Inspection.formatMeasurement(length)) mm")
                    } else {
                        Text("\(featureName(feature)): ⌀ \(Inspection.formatMeasurement(feature.diameter_mm)) mm")
                    }
                }
            }
            if !report.thin_sections.isEmpty {
                Text("Thin sections").font(.headline)
                ForEach(report.thin_sections) { section in
                    let thickness = Inspection.formatMeasurement(section.thickness_mm)
                    if section.span_mm.count == 2 {
                        let a = Inspection.formatMeasurement(section.span_mm[0])
                        let b = Inspection.formatMeasurement(section.span_mm[1])
                        Text("\(section.kind.capitalized): \(thickness) mm thick, span \(a) × \(b) mm")
                    } else {
                        Text("\(section.kind.capitalized): \(thickness) mm thick")
                    }
                }
            }
            if !report.findings.isEmpty {
                Text("Findings").font(.headline)
                ForEach(report.findings.indices, id: \.self) { index in
                    Text(report.findings[index]).foregroundStyle(.secondary)
                }
            }
        }
        .textSelection(.enabled)
    }

    private func featureName(_ feature: Inspection.Feature) -> String {
        if feature.kind == "hole", let through = feature.through {
            return through ? "Through hole" : "Blind hole"
        }
        return feature.kind.capitalized
    }

    private func choosePart() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = ["step", "stp", "stl"].compactMap { UTType(filenameExtension: $0) }
        panel.canChooseDirectories = false
        if panel.runModal() == .OK, let chosen = panel.url {
            select(chosen)
        }
    }

    private func chooseSample() {
        if let sample = Bundle.main.url(forResource: "plate_with_hole", withExtension: "step") {
            select(sample)
        } else {
            status = .failed("The sample file is missing from this copy of the app.")
        }
    }

    private func select(_ chosen: URL) {
        file = chosen
        stlUnit = nil
        historyNotice = nil
        status = .ready
    }

    private func storageDirectory() -> URL? {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)
            .first?
            .appendingPathComponent("Lightspeed Harness")
    }

    private func clearHistory() {
        guard !isRunning, let storage = storageDirectory() else { return }
        if FileManager.default.fileExists(atPath: storage.path) {
            do {
                try FileManager.default.removeItem(at: storage)
                historyNotice = "Local inspection history cleared."
            } catch {
                status = .failed("Could not clear local history: \(error.localizedDescription)")
            }
        } else {
            historyNotice = "No local inspection history to clear."
        }
    }

    private func cancelInspection() {
        cancelToken?.cancel()
        activeTask?.cancel()
        cancelToken = nil
        activeTask = nil
        if isRunning {
            status = .ready
        }
    }

    private func inspect() {
        guard let file else { return }
        guard let storage = storageDirectory(),
              let executable = Bundle.main.url(forAuxiliaryExecutable: "lsh") else {
            status = .failed("The app cannot find its bundled harness or its data folder.")
            return
        }
        cancelInspection()
        let harness = Harness(executable: executable, storage: storage)
        let unit = stlUnit
        let token = ProcessCancelToken()
        cancelToken = token
        historyNotice = nil
        status = .running
        activeTask = Task {
            do {
                let report = try await Task.detached {
                    try harness.inspect(file, stlUnit: unit, cancelToken: token)
                }.value
                guard !token.isCancelled else { return }
                status = .finished(report)
            } catch HarnessError.cancelled {
                status = .ready
            } catch {
                guard !token.isCancelled else { return }
                status = .failed(error.localizedDescription)
            }
            if cancelToken === token {
                cancelToken = nil
                activeTask = nil
            }
        }
    }
}
