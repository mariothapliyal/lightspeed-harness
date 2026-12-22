import SwiftUI

struct DesignAgentSettings: View {
    @AppStorage(SettingsKey.designAgentCommand) private var command = ""
    @State private var draft = ""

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
            Section("Without a configured runner") {
                Text("Use Copy MCP prompt & setup in Design to file your request and paste its prompt and scoped MCP setup into an agent of your choice.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .onAppear { draft = command }
    }

    private var trimmed: String { draft.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var problem: String? {
        guard !trimmed.isEmpty else { return nil }
        do { _ = try DesignAgentRunner(trimmed); return nil }
        catch { return error.localizedDescription }
    }
}
