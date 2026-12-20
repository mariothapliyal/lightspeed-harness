import AppKit
import SwiftUI

enum DesignStartAction {
    case new(String)
    case revision(DesignRevision)
    case sample(DesignSample)
    case file(URL)
}

enum DesignSample: String, CaseIterable, Identifiable {
    case plate = "plate_with_hole"
    case bracket = "l_bracket"

    var id: Self { self }
    var resource: String { rawValue }
    var name: String {
        switch self {
        case .plate: "Plate with hole"
        case .bracket: "L-bracket"
        }
    }
    var subtitle: String {
        switch self {
        case .plate: "Flat plate with a through-hole"
        case .bracket: "Right-angle bracket"
        }
    }
}

struct DesignStartScreen: View {
    let revisions: [DesignRevision]
    let workspaceLoaded: Bool
    let onAction: (DesignStartAction) -> Void
    let onImport: () -> Void

    private static let editorMark = Bundle.main.resourceURL
        .map { $0.appendingPathComponent("DesignEditor/icons/256x256/io.tangencylabs.solidcraft.png") }
        .flatMap { NSImage(contentsOf: $0) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Metric.gutter) {
                VStack(alignment: .leading, spacing: 5) {
                    HStack(spacing: 7) {
                        if let mark = Self.editorMark {
                            Image(nsImage: mark).resizable().scaledToFit().frame(width: 20, height: 20)
                                .accessibilityHidden(true)
                        }
                        Text("SolidCraft").font(Typeface.caption).foregroundStyle(Palette.secondary)
                    }
                    Text("Start a design")
                        .font(.system(size: 28, weight: .semibold)).foregroundStyle(Palette.text)
                        .accessibilityAddTraits(.isHeader)
                    Text("Create a new design, open a workspace revision, or start from a model.")
                        .font(Typeface.body).foregroundStyle(Palette.secondary)
                }
                HStack(alignment: .top, spacing: Metric.gutter) {
                    VStack(spacing: Metric.gutter) {
                        Panel("New design") {
                            HStack(spacing: 8) {
                                Button { onAction(.new("mm")) } label: {
                                    Label("Millimetres (mm)", systemImage: "plus")
                                }
                                .buttonStyle(AccentButtonStyle())
                                Button { onAction(.new("in")) } label: {
                                    Label("Inches (in)", systemImage: "plus")
                                }
                                .buttonStyle(GhostButtonStyle())
                            }
                        }
                        recent
                    }
                    VStack(spacing: Metric.gutter) {
                        Panel("Import") {
                            Button(action: onImport) {
                                Label("Choose STEP file…", systemImage: "square.and.arrow.down")
                            }
                            .buttonStyle(GhostButtonStyle())
                        }
                        Panel("Samples") {
                            VStack(alignment: .leading, spacing: 8) {
                                ForEach(DesignSample.allCases) { sample in
                                    row(sample.name, subtitle: sample.subtitle, icon: "cube") {
                                        onAction(.sample(sample))
                                    }
                                }
                            }
                        }
                    }
                }
            }
            .frame(maxWidth: 980, alignment: .leading)
            .padding(24)
            .frame(maxWidth: .infinity, alignment: .center)
        }
        .background(Palette.canvas)
    }

    private var recent: some View {
        Panel("Recent harness revisions") {
            if revisions.isEmpty {
                Text(workspaceLoaded ? "No design or STEP revisions in this workspace yet." : "Loading workspace revisions…")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
            } else {
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(revisions) { revision in
                        row(revision.name, subtitle: "Revision \(revision.number) · \(Format.short(revision.id))", icon: "clock") {
                            onAction(.revision(revision))
                        }
                    }
                }
            }
        }
    }

    private func row(_ title: String, subtitle: String, icon: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: icon).frame(width: 18)
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(Typeface.body)
                    Text(subtitle).font(Typeface.caption).foregroundStyle(Palette.secondary)
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").font(Typeface.caption)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(GhostButtonStyle())
    }
}
