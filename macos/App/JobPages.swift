import SwiftUI

// Jobs: machining job files imported in the workspace, and the results the hub records when it runs
// the CAM pipeline on them (`lsh job list`, `show` and `result`). State words, their text, finding
// text and numbers all come from the hub; these screens map a state word to a colour and nothing more.

extension Tone {
    /// The colour for a job or result state word from the hub.
    static func forJobState(_ state: String) -> Tone {
        switch state {
        case "clean", "gate_passed", "released": .positive
        case "findings": .warning
        case "stopped": .critical
        default: .neutral
        }
    }

    static func forSeverity(_ severity: String) -> Tone {
        switch severity {
        case "blocking": .critical
        case "uncertain": .warning
        default: .neutral
        }
    }

    static func forStage(_ state: String) -> Tone {
        switch state {
        case "done": .positive
        case "stopped": .critical
        default: .neutral
        }
    }

    static func forToolCheck(_ status: String) -> Tone {
        switch status {
        case "passed": .positive
        case "failed": .warning
        default: .neutral
        }
    }
}

/// A job or result state as a pill: the hub's word, upper case.
struct JobStatePill: View {
    let state: String

    var body: some View {
        StatusPill(text: readable(state).uppercased(), tone: .forJobState(state))
    }
}

// MARK: - Jobs list

struct JobsPage: View {
    @EnvironmentObject private var store: WorkspaceStore
    @State private var editor: JobEditorStart?

    var body: some View {
        PageScaffold(title: "Jobs", subtitle: "Machining job files imported in the workspace, \(store.tenant). The hub runs the CAM pipeline on each and records the result. Nothing here talks to a machine.") {
            HStack(spacing: 8) {
                CommandButton("Import job…", systemImage: "square.and.arrow.down", key: "jobs") {
                    Task { await store.importJob() }
                }
                .buttonStyle(GhostButtonStyle())
                .help("Choose a job file: a lightspeed-job-1 file or a bare job manifest")
                Button {
                    editor = .new
                } label: {
                    Label("New job…", systemImage: "plus")
                }
                .buttonStyle(AccentButtonStyle())
                .help("Make a job in the editor: part, machine, stock, work offset, fixtures, tools and operations")
            }
        } content: {
            HubAnswer(answer: store.jobsAnswer) { metadata in
                let jobs = JobRow.list(metadata)
                VStack(alignment: .leading, spacing: Metric.gutter) {
                    summary(jobs)
                    if jobs.isEmpty {
                        Panel("No jobs yet") {
                            EmptyState(icon: "list.bullet.clipboard", title: "Import the first job",
                                       message: "A job file is the CAM job manifest for one part revision, written by an agent or exported from elsewhere. Import it, then press Run on its page. Its library tools are checked against the shop's tool library, \(store.shopTenant).") {
                                Button("Import job…") { Task { await store.importJob() } }
                                    .buttonStyle(PrimaryButtonStyle())
                            }
                        }
                    } else {
                        table(jobs)
                    }
                }
            }
        }
        .sheet(item: $editor) { start in JobEditorSheet(start: start).environmentObject(store) }
        .onAppear {
            if store.takeLaunchSheet(for: .jobs) == .newJob { editor = .new }
        }
    }

    private func summary(_ jobs: [JobRow]) -> some View {
        let count = { (state: String) in jobs.filter { $0.state == state }.count }
        return HStack(spacing: Metric.gutter) {
            StatTile(label: "Jobs", value: "\(jobs.count)", caption: "\(Format.counted(jobs.map(\.versions).reduce(0, +), "version")) imported",
                     icon: "list.bullet.clipboard")
            StatTile(label: "Clean", value: "\(count("clean"))", caption: "Latest result clean, as the hub says",
                     tone: count("clean") > 0 ? .positive : .neutral, icon: "checkmark.circle")
            StatTile(label: "With findings", value: "\(count("findings"))", caption: "Each finding in the hub's words",
                     tone: count("findings") > 0 ? .warning : .neutral, icon: "exclamationmark.triangle")
            StatTile(label: "Stopped or not run", value: "\(count("stopped") + count("imported"))",
                     caption: "\(count("stopped")) stopped · \(count("imported")) not run", icon: "pause.circle")
        }
    }

    private var columns: [Column] {
        [Column(title: "Job"), Column(title: "Machine", width: 70), Column(title: "Versions", width: 60, alignment: .trailing),
         Column(title: "Last result", width: 166, alignment: .trailing), Column(title: "Findings", width: 100, alignment: .trailing),
         Column(title: "State", width: 160, alignment: .trailing)]
    }

    private func table(_ jobs: [JobRow]) -> some View {
        VStack(spacing: 0) {
            TableHeader(columns: columns)
            Divided()
            ForEach(jobs) { job in
                row(job)
                if job.id != jobs.last?.id { Divided() }
            }
        }
        .card(padding: 0)
    }

    private func row(_ job: JobRow) -> some View {
        Button { store.route = .job(job.id) } label: {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(job.id).font(Typeface.ui(12.5, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                    MonoLabel("\(job.partName ?? job.part) · revision \(Format.short(job.revision))")
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(job.machine ?? "None").foregroundStyle(job.machine == nil ? Palette.tertiary : Palette.text)
                    .lineLimit(1).frame(width: 70, alignment: .leading)
                Text("\(job.versions)").frame(width: 60, alignment: .trailing)
                VStack(alignment: .trailing, spacing: 2) {
                    Text(job.latestResult.map { ToolText.date($0.at) } ?? "Not run").lineLimit(1)
                        .foregroundStyle(job.latestResult == nil ? Palette.tertiary : Palette.text)
                    if let by = job.latestResult?.by { MonoLabel("by \(by)") }
                }
                .frame(width: 166, alignment: .trailing)
                VStack(alignment: .trailing, spacing: 2) {
                    Text(job.latestResult.map { "\($0.blocking) blocking" } ?? "—").lineLimit(1)
                    if let uncertain = job.latestResult?.uncertain { MonoLabel("\(uncertain) uncertain") }
                }
                .foregroundStyle(Palette.secondary).frame(width: 100, alignment: .trailing)
                VStack(alignment: .trailing, spacing: 3) {
                    JobStatePill(state: job.state)
                    // A release time in local time; the hub's UTC text on hover.
                    let shown = JobText.localTimes(in: job.stateText)
                    Text(shown).font(Typeface.caption).foregroundStyle(Palette.secondary)
                        .lineLimit(2).multilineTextAlignment(.trailing)
                        .help(shown == job.stateText ? "" : job.stateText)
                }
                .frame(width: 160, alignment: .trailing)
            }
            .font(Typeface.mono(11.5))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 14).padding(.vertical, 10)
            .rowHover(radius: 0)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Open job \(job.id), \(JobText.localTimes(in: job.stateText))")
    }
}
