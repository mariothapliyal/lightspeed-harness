import Foundation

@main
struct HarnessSmokeTest {
    static func main() throws {
        let tinyVolume = 0.04 * 0.03 * 0.02
        precondition(Inspection.formatMeasurement(tinyVolume) ==
                     0.000024.formatted(.number.precision(.fractionLength(6))),
                     "Tiny positive volumes must not round to zero")
        precondition(Inspection.formatMeasurement(20) == 20.formatted(),
                     "Ordinary feature dimensions should remain unchanged")

        let app = URL(fileURLWithPath: CommandLine.arguments[1])
        let root = URL(fileURLWithPath: CommandLine.arguments[2])
        let stlFixture = URL(fileURLWithPath: CommandLine.arguments[3])
        let harness = Harness(
            executable: app.appendingPathComponent("Contents/MacOS/lsh"),
            storage: root.appendingPathComponent("Lightspeed data")
        )

        let step = root.appendingPathComponent("-sample part.STP")
        try FileManager.default.copyItem(
            at: app.appendingPathComponent("Contents/Resources/plate_with_hole.step"), to: step
        )
        let mislabeled = root.appendingPathComponent("sample part.stl")
        try FileManager.default.copyItem(at: step, to: mislabeled)
        do {
            _ = try harness.inspect(mislabeled, stlUnit: .mm)
            preconditionFailure("A STEP file labeled STL should be refused")
        } catch let error as HarnessError {
            precondition(error.localizedDescription.contains("Refused:"))
        }
        let report = try harness.inspect(step, stlUnit: nil)
        precondition(report.passed && report.measurements != nil, "The packaged sample should pass")
        if let dims = report.measurements?.bboxDimensionsMM {
            precondition(dims.allSatisfy { $0 > 0 }, "Bounding box dimensions should be positive")
        } else {
            preconditionFailure("The sample report should include bounding box dimensions")
        }
        precondition(report.features.contains {
            $0.kind == "hole" && abs($0.diameter_mm - 20) < 1e-9 && ($0.length_mm ?? 0) > 0
        }, "The sample should have a 20 mm hole with positive length")
        precondition(!report.findings.isEmpty, "The single-method warning must be shown")

        let cancelled = ProcessCancelToken()
        cancelled.cancel()
        do {
            _ = try harness.inspect(step, stlUnit: nil, cancelToken: cancelled)
            preconditionFailure("A pre-cancelled inspection should throw HarnessError.cancelled")
        } catch HarnessError.cancelled {
            // Expected.
        }

        let invalid = root.appendingPathComponent("unreadable.step")
        try Data("not a STEP file".utf8).write(to: invalid)
        do {
            _ = try harness.inspect(invalid, stlUnit: nil)
            preconditionFailure("Malformed STEP should be refused")
        } catch let error as HarnessError {
            precondition(error.localizedDescription.contains("Refused:"))
        }

        let mesh = root.appendingPathComponent("mesh.stl")
        try FileManager.default.copyItem(at: stlFixture, to: mesh)
        do {
            _ = try harness.inspect(mesh, stlUnit: nil)
            preconditionFailure("STL should require an explicit unit")
        } catch let error as HarnessError {
            precondition(error.localizedDescription.contains("export"))
        }
        let inches = try harness.inspect(mesh, stlUnit: .in)
        let millimetres = try harness.inspect(mesh, stlUnit: .mm)
        precondition(inches.passed && millimetres.passed)
        if let inVolume = inches.measurements?.volume_mm3, let mmVolume = millimetres.measurements?.volume_mm3 {
            precondition(abs(inVolume / mmVolume - pow(25.4, 3)) < 1e-6, "Use the selected export unit")
        } else {
            preconditionFailure("STL inspections must include measurements")
        }

        let openMesh = root.appendingPathComponent("open mesh.stl")
        try """
        solid open
          facet normal 0 0 1
            outer loop
              vertex 0 0 0
              vertex 1 0 0
              vertex 0 1 0
            endloop
          endfacet
        endsolid open
        """.write(to: openMesh, atomically: true, encoding: .utf8)
        let openReport = try harness.inspect(openMesh, stlUnit: .mm)
        precondition(!openReport.passed && !openReport.findings.isEmpty,
                     "An open mesh should return a failed inspection report, not a refusal")

        print("Packaged harness passed STEP, STL, refusal and failed-inspection smoke tests.")
    }
}
