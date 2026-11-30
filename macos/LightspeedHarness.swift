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
                    Spacer()
                    Button("Run Inspection", action: inspect)
                        .keyboardShortcut(.defaultAction)
                        .buttonStyle(.borderedProminent)
                        .disabled(file == nil || (isSTL && stlUnit == nil))
                }
                Text(file?.lastPathComponent ?? "No part selected")
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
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
                        ProgressView("Inspecting part…")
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
    }

    private func results(_ report: Inspection) -> some View {
        Group {
            Label(report.passed ? "Inspection passed" : "Inspection did not pass",
                  systemImage: report.passed ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                .font(.title2.bold())
                .foregroundStyle(report.passed ? Color.green : Color.orange)
            if let measurements = report.measurements {
                Text("Volume: \(format(measurements.volume_mm3)) mm³")
                Text("Surface area: \(format(measurements.area_mm2)) mm²")
            }
            if !report.features.isEmpty {
                Text("Features").font(.headline)
                ForEach(report.features) { feature in
                    Text("\(featureName(feature)): ⌀ \(format(feature.diameter_mm)) mm")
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

    private func format(_ value: Double) -> String {
        value.formatted(.number.precision(.fractionLength(0...3)))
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
        status = .ready
    }

    private func inspect() {
        guard let file else { return }
        guard let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first,
              let executable = Bundle.main.url(forAuxiliaryExecutable: "lsh") else {
            status = .failed("The app cannot find its bundled harness or its data folder.")
            return
        }
        let harness = Harness(executable: executable, storage: support.appendingPathComponent("Lightspeed Harness"))
        let unit = stlUnit
        status = .running
        Task {
            do {
                let report = try await Task.detached { try harness.inspect(file, stlUnit: unit) }.value
                status = .finished(report)
            } catch {
                status = .failed(error.localizedDescription)
            }
        }
    }
}
