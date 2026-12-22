import SwiftUI

// One tool assembly: what `lsh tooling show` returns, as it is. The verdict on each
// measurement, the standing, the statuses the cutter may take and every reason are the hub's.

struct ToolPage: View {
    let assemblyID: String
    @EnvironmentObject private var store: WorkspaceStore
    @State private var sheet: ToolSheet?

    var body: some View {
        let answer = store.toolAnswer(assemblyID)
        let shown = answer?["ok"]?.bool == true ? answer?["metadata"] : nil
        PageScaffold(title: assemblyID, subtitle: shown.map(subtitle)) {
            if let shown { actions(shown) }
        } content: {
            HubAnswer(answer: answer) { metadata in
                content(metadata, findings: answer?["findings"]?.strings ?? [])
            }
        }
        .sheet(item: $sheet) { sheet in ToolSheetView(sheet: sheet).environmentObject(store) }
    }

    private func subtitle(_ shown: JSON) -> String {
        let spec = shown["assembly"]?["spec"]
        let cutter = shown["cutter"]
        return "\(ToolText.cutter(kind: cutter?["kind"]?.string ?? "", diameter: cutter?["diameter_mm"]?.double)) · cutter \(spec?["cutter"]?.string ?? "") · serial \(spec?["serial"]?.string ?? "") · holder \(spec?["holder"]?.string ?? "")"
    }

    // MARK: Actions

    @ViewBuilder private func actions(_ shown: JSON) -> some View {
        let record = shown["assembly"]
        let serial = record?["spec"]?["serial"]?.string ?? ""
        let dismantled = !(record?["dismantled"]?.isNull ?? true)
        let loaded = !(record?["loaded"]?.isNull ?? true)
        let allowed = shown["may_become"]?.strings ?? []
        let status = shown["status"]?.string ?? ""
        CommandButton("Measure…", systemImage: "ruler", key: "tools", enabled: !dismantled) { sheet = .measure(assemblyID) }
            .buttonStyle(GhostButtonStyle())
            .help(dismantled ? "The hub refuses a measurement of a dismantled assembly" : "Record a measured gauge length")
        if loaded {
            CommandButton("Unload", systemImage: "arrow.up.bin", key: "tools") { Task { await store.unloadTool(assemblyID) } }
                .buttonStyle(GhostButtonStyle())
                .help("Take it out of its station")
        } else {
            CommandButton("Load…", systemImage: "arrow.down.to.line", key: "tools", enabled: !dismantled) {
                sheet = .load(assembly: assemblyID, machine: nil, station: nil)
            }
            .buttonStyle(GhostButtonStyle())
            .help(dismantled ? "A dismantled assembly cannot be loaded; assemble the cutter again" : "Load it into a machine station")
        }
        CommandButton("Status…", systemImage: "flag", key: "tools", enabled: !allowed.isEmpty) {
            sheet = .status(serial: serial, current: status, allowed: allowed)
        }
        .buttonStyle(GhostButtonStyle())
        .help(allowed.isEmpty ? "The hub allows no status change from \(readable(status))" : "Change the cutter's status, with a reason")
        Menu {
            Button("Record use…") { sheet = .use(serial) }
            Button("Set life limit…") { sheet = .life(serial) }
            Divider()
            Button("Dismantle…") { sheet = .dismantle(assemblyID) }
                .disabled(loaded || dismantled)
            Divider()
            Button("Copy assembly identifier") { copyToPasteboard(assemblyID) }
        } label: {
            Image(systemName: "ellipsis").font(.system(size: 12, weight: .semibold)).frame(width: 26, height: 22)
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .disabled(store.isBusy("tools"))
        .fixedSize()
        .padding(.horizontal, 4)
        .padding(.vertical, 3)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Palette.raised))
        .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(Palette.hairline))
        .hoverWash()
        .help(loaded ? "More. Dismantle needs the tool unloaded first; the hub refuses to dismantle a loaded tool" : "More")
        .accessibilityLabel("More actions")
    }

    // MARK: Content

    private func content(_ shown: JSON, findings: [String]) -> some View {
        let record = shown["assembly"] ?? .null
        let serial = shown["serial"] ?? .null
        return VStack(alignment: .leading, spacing: Metric.gutter) {
            standing(shown, record: record)
            tiles(shown, record: record)
            // Two columns when the records have room beside the definitions; otherwise one below the other.
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .top, spacing: Metric.gutter) {
                    records(shown, record: record, serial: serial).frame(minWidth: 600, maxWidth: .infinity)
                    definitions(shown, record: record).frame(width: 340)
                }
                VStack(alignment: .leading, spacing: Metric.gutter) {
                    records(shown, record: record, serial: serial)
                    definitions(shown, record: record).frame(maxWidth: 520)
                }
            }
        }
    }

    private func records(_ shown: JSON, record: JSON, serial: JSON) -> some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            measurements(shown["measurements"]?.array ?? [], record: record)
            statusHistory(serial["statuses"]?.array ?? [])
            lifeAndUse(shown, serial: serial)
            cuttingData(shown["cutting_data"]?.array ?? [], cutter: shown["assembly"]?["spec"]?["cutter"]?.string ?? "")
        }
    }

    private func definitions(_ shown: JSON, record: JSON) -> some View {
        VStack(alignment: .leading, spacing: Metric.gutter) {
            assemblyPanel(record)
            cutterPanel(shown["cutter"] ?? .null)
            holderPanel(shown["holder"] ?? .null)
        }
    }

    @ViewBuilder private func standing(_ shown: JSON, record: JSON) -> some View {
        let standing = shown["standing"] ?? .null
        let usable = standing["usable"]?.bool == true
        let reasons = standing["reasons"]?.strings ?? []
        let notes = standing["notes"]?.strings ?? []
        let loading = record["loaded"]
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                UsablePill(usable: usable, dismantled: !(record["dismantled"]?.isNull ?? true))
                if let machine = loading?["machine"]?.string, let station = loading?["station"]?.int {
                    Text(usable ? "Usable on \(machine), in station \(station)." : "In station \(station) of \(machine).")
                        .font(Typeface.body).foregroundStyle(Palette.text)
                } else {
                    Text("In no machine.").font(Typeface.body).foregroundStyle(Palette.text)
                }
                Spacer()
                MonoLabel("The hub's verdict")
            }
            ForEach(reasons, id: \.self) { AlertRow(text: $0, tone: .warning) }
            ForEach(notes, id: \.self) { AlertRow(text: $0, tone: .neutral) }
        }
        .card()
    }

    private func tiles(_ shown: JSON, record: JSON) -> some View {
        let loading = record["loaded"]
        let latest = (shown["measurements"]?.array ?? []).last
        let status = shown["status"]?.string ?? ""
        let limit = shown["life_limit"]
        let overLife = !(shown["over_life"]?.strings.isEmpty ?? true)
        let tolerance = record["spec"]?["gauge_tolerance_mm"]?.double
        return HStack(spacing: Metric.gutter) {
            StatTile(label: "Station", value: loading?["station"]?.int.map { "T\($0)" } ?? "—",
                     caption: loading?["machine"]?.string ?? "Not loaded", icon: "square.grid.3x3")
            StatTile(label: "Gauge length", value: latest?["gauge_length_mm"]?.double.map(Format.mm) ?? "—", unit: latest == nil ? nil : "mm",
                     caption: "Declared \(ToolText.number(record["declared_gauge_mm"], unit: "mm")) ± \(Format.mm(tolerance))",
                     tone: latest == nil ? .warning : (latest?["within_tolerance"]?.bool == true ? .positive : .warning), icon: "ruler")
            StatTile(label: "Cutter status", value: readable(status).capitalized,
                     caption: "\((shown["serial"]?["statuses"]?.array?.count ?? 0)) change(s) recorded",
                     tone: .forToolStatus(status), icon: "flag")
            StatTile(label: "Use", value: Format.mm(shown["used_minutes"]?.double), unit: "min",
                     caption: lifeCaption(limit, count: shown["used_count"]?.int), tone: overLife ? .warning : .neutral, icon: "timer")
        }
    }

    private func lifeCaption(_ limit: JSON?, count: Int?) -> String {
        let uses = "\(count ?? 0) use\(count == 1 ? "" : "s")"
        guard let limit, !limit.isNull else { return "\(uses) · no life limit declared" }
        let parts = [limit["minutes"]?.double.map { "\(Format.mm($0)) min" }, limit["count"]?.int.map { "\($0) uses" }].compactMap { $0 }
        return "\(uses) · limit \(parts.joined(separator: ", "))"
    }

    private func measurements(_ entries: [JSON], record: JSON) -> some View {
        let spec = record["spec"]
        return Panel("Measurements", subtitle: "Declared \(ToolText.number(record["declared_gauge_mm"], unit: "mm")) gauge length, ± \(ToolText.number(spec?["gauge_tolerance_mm"], unit: "mm")); diameter ± \(ToolText.number(spec?["diameter_tolerance_mm"], unit: "mm")). The latest counts.") {
            if entries.isEmpty {
                AlertRow(text: "Not measured. Only its declared gauge length is known, so the hub does not count it usable.", tone: .warning)
            } else {
                VStack(spacing: 0) {
                    TableHeader(columns: [Column(title: "#", width: 26), Column(title: "When · who", width: 150), Column(title: "How"),
                                          Column(title: "Gauge", width: 66, alignment: .trailing), Column(title: "⌀", width: 56, alignment: .trailing),
                                          Column(title: "Verdict", width: 92, alignment: .trailing)])
                    Divided()
                    ForEach(Array(entries.reversed().enumerated()), id: \.offset) { offset, entry in
                        measurementRow(entry, latest: offset == 0)
                        if offset != entries.count - 1 { Divided() }
                    }
                }
                .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
            }
        }
    }

    private func measurementRow(_ entry: JSON, latest: Bool) -> some View {
        let within = entry["within_tolerance"]?.bool == true
        let how = [readable(entry["method"]?.string ?? ""), entry["instrument"]?.string, entry["machine"]?.string.map { "on \($0)" }]
            .compactMap { $0 }.joined(separator: " · ")
        return VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 12) {
                Text("\(entry["number"]?.int ?? 0)").frame(width: 26, alignment: .leading)
                VStack(alignment: .leading, spacing: 2) {
                    Text(ToolText.date(entry["at_ms"])).lineLimit(1)
                    MonoLabel(entry["by"]?.string ?? "")
                }
                .frame(width: 150, alignment: .leading)
                VStack(alignment: .leading, spacing: 2) {
                    Text(how).lineLimit(1)
                    if let note = entry["note"]?.string { MonoLabel(note) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Text(ToolText.number(entry["gauge_length_mm"])).frame(width: 66, alignment: .trailing)
                Text(ToolText.number(entry["diameter_mm"])).frame(width: 56, alignment: .trailing)
                HStack(spacing: 4) {
                    Spacer()
                    StatusPill(text: within ? "IN TOL" : "OUT OF TOL", tone: within ? .positive : .warning)
                }
                .frame(width: 92)
            }
            if let evidence = entry["evidence"]?.string {
                HStack(spacing: 6) {
                    MonoLabel("Evidence")
                    DigestLabel(digest: evidence, length: 16)
                        .help("The stored file's digest")
                    Button { revealEvidence(evidence) } label: { Label("Show in Finder", systemImage: "folder") }
                        .buttonStyle(GhostButtonStyle(compact: true))
                        .help("Show the stored evidence file in the shop's folder in Finder")
                }
                .padding(.leading, 38)
            }
            ForEach(entry["deviations"]?.strings ?? [], id: \.self) { deviation in
                Text(deviation).font(Typeface.caption).foregroundStyle(Palette.warning).padding(.leading, 38)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if latest { MonoLabel("Latest: this one counts", color: Palette.secondary).padding(.leading, 38) }
        }
        .font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
        .padding(.horizontal, 12).padding(.vertical, 8)
    }

    /// Evidence is stored in the shop, where the tool records are, not in the workspace.
    private func revealEvidence(_ digest: String) {
        let url = HarnessClient.artifactURL(root: store.dataRoot, tenant: store.shopTenant, digest: digest)
        if FileManager.default.fileExists(atPath: url.path) {
            NSWorkspace.shared.activateFileViewerSelecting([url])
        } else {
            store.banner = Banner(kind: .failure, title: "The evidence file is not in the shop's folder.",
                                  detail: "Expected at \(url.path).")
        }
    }

    private func statusHistory(_ changes: [JSON]) -> some View {
        Panel("Status history", subtitle: "Only a person changes a cutter's status, with a reason. Passing a life limit does not change it.") {
            if changes.isEmpty {
                Text("In service since the cutter was first assembled; no change is recorded.")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary)
            } else {
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(Array(changes.reversed().enumerated()), id: \.offset) { _, change in
                        let status = change["status"]?.string ?? ""
                        HStack(alignment: .top, spacing: 12) {
                            StatusPill(text: ToolText.status(status), tone: .forToolStatus(status)).frame(width: 104, alignment: .leading)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(change["reason"]?.string ?? "").font(Typeface.caption).foregroundStyle(Palette.text)
                                    .fixedSize(horizontal: false, vertical: true)
                                MonoLabel("\(change["by"]?.string ?? "") · \(ToolText.date(change["at_ms"]))")
                            }
                            Spacer(minLength: 0)
                        }
                    }
                }
            }
        }
    }

    private func lifeAndUse(_ shown: JSON, serial: JSON) -> some View {
        let limits = serial["life"]?.array ?? []
        let uses = serial["uses"]?.array ?? []
        let over = shown["over_life"]?.strings ?? []
        return Panel("Life and use", subtitle: "Kept on the physical cutter, so they follow it from one holder to the next.") {
            VStack(alignment: .leading, spacing: 12) {
                KeyValueRow(key: "Used", value: ToolText.amounts(minutes: shown["used_minutes"]?.double, count: shown["used_count"]?.int))
                KeyValueRow(key: "Life limit in force", value: limitText(shown["life_limit"]))
                ForEach(over, id: \.self) { AlertRow(text: $0, tone: .warning, detail: "Its status is unchanged until a person changes it") }
                if !limits.isEmpty {
                    Divided()
                    MonoLabel("Life limits, newest first")
                    ForEach(Array(limits.reversed().enumerated()), id: \.offset) { offset, limit in
                        historyLine(limitText(limit), detail: limit["reason"]?.string, entry: limit, tag: offset == 0 ? "IN FORCE" : nil)
                    }
                }
                if !uses.isEmpty {
                    Divided()
                    MonoLabel("Use recorded, newest first")
                    ForEach(Array(uses.reversed().enumerated()), id: \.offset) { _, use in
                        historyLine(ToolText.amounts(minutes: use["minutes"]?.double, count: use["count"]?.int), detail: use["note"]?.string, entry: use, tag: nil)
                    }
                }
            }
        }
    }

    private func limitText(_ limit: JSON?) -> String {
        guard let limit, !limit.isNull else { return "None declared" }
        let parts = [limit["minutes"]?.double.map { "\(Format.mm($0)) min" }, limit["count"]?.int.map { "\($0) uses" }].compactMap { $0 }
        return parts.joined(separator: " or ")
    }

    private func historyLine(_ text: String, detail: String?, entry: JSON, tag: String?) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(text).font(Typeface.mono(11.5)).foregroundStyle(Palette.text).frame(width: 150, alignment: .leading)
            VStack(alignment: .leading, spacing: 2) {
                if let detail { Text(detail).font(Typeface.caption).foregroundStyle(Palette.text).fixedSize(horizontal: false, vertical: true) }
                MonoLabel("\(entry["by"]?.string ?? "") · \(ToolText.date(entry["at_ms"]))")
            }
            Spacer(minLength: 0)
            if let tag { StatusPill(text: tag, tone: .neutral) }
        }
    }

    private func cuttingData(_ entries: [JSON], cutter: String) -> some View {
        Panel("Cutting data", subtitle: "For cutter definition \(cutter), newest first. Declared, simulated and measured entries are kept apart and never averaged.") {
            CommandButton("Record…", systemImage: "plus", key: "tools", enabled: !cutter.isEmpty) { sheet = .cuttingData(cutter) }
                .buttonStyle(GhostButtonStyle(compact: true))
                .fixedSize()
                .help("Record speeds and feeds for \(cutter) in one material")
        } content: {
            if entries.isEmpty {
                Text("No cutting data is recorded for this cutter; nothing is assumed.")
                    .font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                VStack(spacing: 0) {
                    TableHeader(columns: [Column(title: "Kind", width: 96), Column(title: "Material · machine"),
                                          Column(title: "rpm", width: 60, alignment: .trailing), Column(title: "Feed", width: 56, alignment: .trailing),
                                          Column(title: "Plunge", width: 56, alignment: .trailing), Column(title: "DOC · WOC", width: 80, alignment: .trailing)])
                    Divided()
                    ForEach(entries.indices, id: \.self) { index in
                        let entry = entries[index]
                        let truth = entry["truth"]?.string ?? ""
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 12) {
                                StatusPill(text: truth.uppercased(), tone: .forTruth(truth)).frame(width: 96, alignment: .leading)
                                Text("\(entry["material"]?.string ?? "") · \(entry["machine"]?.string ?? "any machine")").lineLimit(1)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                Text(ToolText.number(entry["spindle_rpm"])).frame(width: 60, alignment: .trailing)
                                Text(ToolText.number(entry["feed_mm_min"])).frame(width: 56, alignment: .trailing)
                                Text(ToolText.number(entry["plunge_mm_min"])).frame(width: 56, alignment: .trailing)
                                Text("\(ToolText.number(entry["stepdown_mm"])) · \(ToolText.number(entry["stepover_mm"]))").frame(width: 80, alignment: .trailing)
                            }
                            MonoLabel([entry["source"]?.string, entry["practice"]?.string.map { "practice \($0)" },
                                       entry["by"]?.string, Optional(ToolText.date(entry["at_ms"]))].compactMap { $0 }.joined(separator: " · "))
                                .padding(.leading, 108)
                        }
                        .font(Typeface.mono(11.5)).foregroundStyle(Palette.text)
                        .padding(.horizontal, 12).padding(.vertical, 8)
                        if index != entries.count - 1 { Divided() }
                    }
                }
                .background(RoundedRectangle(cornerRadius: Metric.smallRadius, style: .continuous).fill(Palette.well))
                Text("Feeds in mm/min, depth and width of cut in mm. Copied as recorded; not checked against the spindle or the cutting maths.")
                    .font(Typeface.caption).foregroundStyle(Palette.tertiary)
            }
        }
    }

    private func assemblyPanel(_ record: JSON) -> some View {
        let spec = record["spec"]
        return Panel("Assembly", subtitle: "One physical cutter in one holder at one stick-out") {
            VStack(alignment: .leading, spacing: 8) {
                KeyValueRow(key: "Stick-out", value: ToolText.number(spec?["stick_out_mm"], unit: "mm"))
                KeyValueRow(key: "Declared gauge length", value: ToolText.number(record["declared_gauge_mm"], unit: "mm"))
                KeyValueRow(key: "Gauge tolerance", value: "± \(ToolText.number(spec?["gauge_tolerance_mm"], unit: "mm"))")
                KeyValueRow(key: "Diameter tolerance", value: "± \(ToolText.number(spec?["diameter_tolerance_mm"], unit: "mm"))")
                KeyValueRow(key: "Mass", value: spec?["mass_g"]?.double.map { "\(Format.mm($0)) g" } ?? "Not stated")
                KeyValueRow(key: "Assembled by", value: "\(record["by"]?.string ?? "") · \(ToolText.date(record["at_ms"]))")
                if let loaded = record["loaded"], !loaded.isNull {
                    KeyValueRow(key: "Loaded by", value: "\(loaded["by"]?.string ?? "") · \(ToolText.date(loaded["at_ms"]))")
                }
                if let closed = record["dismantled"], !closed.isNull {
                    AlertRow(text: "Dismantled: \(closed["reason"]?.string ?? "")", tone: .neutral,
                             detail: "\(closed["by"]?.string ?? "") · \(ToolText.date(closed["at_ms"]))")
                }
                HStack {
                    MonoLabel("Digest")
                    Spacer()
                    DigestLabel(digest: record["digest"]?.string ?? "")
                }
            }
        }
    }

    private func cutterPanel(_ spec: JSON) -> some View {
        Panel("Cutter definition", subtitle: ToolText.maker(spec)) {
            VStack(alignment: .leading, spacing: 8) {
                KeyValueRow(key: "Kind", value: readable(spec["kind"]?.string ?? ""))
                KeyValueRow(key: "Cutting diameter", value: ToolText.number(spec["diameter_mm"], unit: "mm"))
                KeyValueRow(key: "Shank diameter", value: ToolText.number(spec["shank_diameter_mm"], unit: "mm"))
                KeyValueRow(key: "Flutes", value: spec["flutes"]?.int.map { "\($0)" } ?? "—")
                KeyValueRow(key: "Cutting length", value: ToolText.number(spec["cutting_length_mm"], unit: "mm"))
                if spec["reach_mm"] != nil {
                    KeyValueRow(key: "Reach · neck", value: "\(ToolText.number(spec["reach_mm"], unit: "mm")) · ⌀\(ToolText.number(spec["neck_diameter_mm"]))")
                }
                KeyValueRow(key: "Overall length", value: ToolText.number(spec["overall_length_mm"], unit: "mm"))
                if spec["corner_radius_mm"] != nil { KeyValueRow(key: "Corner radius", value: ToolText.number(spec["corner_radius_mm"], unit: "mm")) }
                if spec["point_angle_deg"] != nil { KeyValueRow(key: "Point angle", value: ToolText.number(spec["point_angle_deg"], unit: "°")) }
                if spec["tip_diameter_mm"] != nil { KeyValueRow(key: "Tip diameter", value: ToolText.number(spec["tip_diameter_mm"], unit: "mm")) }
                if let centre = store.toolsOverview?.forms?.centreCutting(spec) { KeyValueRow(key: "Cuts at its centre", value: centre) }
                KeyValueRow(key: "Substrate", value: [spec["substrate"]?.string, spec["coating"]?.string].compactMap { $0 }.joined(separator: " · "))
                if let note = spec["note"]?.string {
                    Text(note).font(Typeface.caption).foregroundStyle(Palette.secondary).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private func holderPanel(_ spec: JSON) -> some View {
        Panel("Holder definition", subtitle: ToolText.maker(spec)) {
            VStack(alignment: .leading, spacing: 8) {
                KeyValueRow(key: "Kind", value: readable(spec["kind"]?.string ?? ""))
                KeyValueRow(key: "Interface", value: spec["interface"]?.string ?? "—")
                KeyValueRow(key: "Clamps shanks", value: "\(ToolText.number(spec["clamp_min_mm"]))–\(ToolText.number(spec["clamp_max_mm"])) mm")
                KeyValueRow(key: "Projection to gauge line", value: ToolText.number(spec["projection_mm"], unit: "mm"))
                KeyValueRow(key: "Least grip", value: spec["min_grip_mm"]?.double.map { "\(Format.mm($0)) mm" } ?? "Not declared")
                KeyValueRow(key: "Body profile", value: "\(spec["body"]?.array?.count ?? 0) points")
                KeyValueRow(key: "Mass", value: spec["mass_g"]?.double.map { "\(Format.mm($0)) g" } ?? "Not stated")
            }
        }
    }
}

extension ToolText {
    /// Maker and part number, or nil when neither is declared, so the panel leaves no gap.
    static func maker(_ spec: JSON) -> String? {
        let parts = [spec["maker"]?.string, spec["part_number"]?.string].compactMap { $0 }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}
