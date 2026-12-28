import SwiftUI

struct DesignAgentSettings: View {
    var body: some View {
        Form {
            Section("Live design editing") {
                Text("Open Design and choose Connect AI to connect Claude Desktop to the current workspace.")
                Text("If Claude Desktop is not set up yet, the button copies the configuration for an MCP client.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}
