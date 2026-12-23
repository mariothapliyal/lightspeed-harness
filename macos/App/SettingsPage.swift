import SwiftUI

struct DesignAgentSettings: View {
    @AppStorage(SettingsKey.designAgentCommand) private var command = ""
    @State private var draft = ""
    @AppStorage(SettingsKey.build123dPython) private var python = ""
    @State private var pythonDraft = ""

    var body: some View {
        Form {
            Section("Runner command") {
                TextField("Command and arguments (JSON array)", text: $draft, axis: .vertical)
                    .lineLimit(3...7)
                    .font(.system(.body, design: .monospaced))
                Text(#"Example: ["/absolute/path/to/runner", "--mcp-config", "{mcpConfig}", "--prompt-file", "{promptFile}"]"#)
                    .font(.caption).foregroundStyle(.secondary)
                    .textSelection(.enabled)
                Text("Use {mcpConfig} for the local MCP setup and {promptFile} or {prompt} for the request. The app does not run a shell. Use your runner’s own Keychain, sign-in, or environment variables for credentials. Do not put tokens in this command.")
                    .font(.caption).foregroundStyle(.secondary)
                Text("The command runs with your Mac user permissions and can share saved design data with its configured model. Use a runner and model you trust.")
                    .font(.caption).foregroundStyle(.secondary)
                if let problem {
                    Text(problem).font(.caption).foregroundStyle(Palette.warning)
                }
                HStack {
                    Spacer()
                    Button("Apply") { command = trimmed }
                        .keyboardShortcut(.defaultAction)
                        .disabled(trimmed == command || problem != nil)
                }
            }
            Section("build123d engine (optional)") {
                TextField("Python with build123d", text: $pythonDraft, prompt: Text("/path/to/environment/bin/python"))
                    .font(.system(.body, design: .monospaced))
                Text("Agents always have SolidCraft. Give the full path of a Python that has build123d installed and they can also pick it for a part, for shapes that need a program. Its result is STEP geometry, not an editable SolidCraft design. Keep the Python environment in a folder of its own, not directly in your home folder.")
                    .font(.caption).foregroundStyle(.secondary)
                Text("After a change, choose Connect Claude Desktop in Design again. That checks the engine in the design sandbox first.")
                    .font(.caption).foregroundStyle(.secondary)
                if let pythonProblem {
                    Text(pythonProblem).font(.caption).foregroundStyle(Palette.warning)
                }
                HStack {
                    Spacer()
                    Button("Apply") { python = trimmedPython }
                        .disabled(trimmedPython == python || pythonProblem != nil)
                }
            }
            Section("Without a configured runner") {
                Text("Use Copy MCP prompt & setup in Design to file your request and paste its prompt and scoped MCP setup into an agent of your choice.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .onAppear { draft = command; pythonDraft = python }
    }

    private var trimmed: String { draft.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var trimmedPython: String { pythonDraft.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var pythonProblem: String? {
        do { _ = try Build123dEngine(path: pythonDraft); return nil }
        catch { return error.localizedDescription }
    }

    private var problem: String? {
        guard !trimmed.isEmpty else { return nil }
        do { _ = try DesignAgentRunner(trimmed); return nil }
        catch { return error.localizedDescription }
    }
}
