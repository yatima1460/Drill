import SwiftUI

struct McpPreferences {
    static let standard = McpPreferences(domain: "software.drill")
    static let key = "mcpEnabled" as CFString

    let domain: String

    func isEnabled() -> Bool {
        // Read only the saved user value. UserDefaults also searches command-line overrides.
        guard synchronize(), let value = read() else { return false }
        return CFGetTypeID(value) == CFBooleanGetTypeID() && CFEqual(value, kCFBooleanTrue)
    }

    func setEnabled(_ enabled: Bool) -> Bool {
        guard synchronize() else { return false }
        let previous = read()
        var saved = false
        defer {
            if !saved {
                write(previous)
                _ = synchronize()
            }
        }
        // Preferences can treat numeric 0 or 1 as equal to a Boolean on write.
        if let previous, CFGetTypeID(previous) != CFBooleanGetTypeID() {
            write(nil)
            guard synchronize() else { return false }
        }
        let value: CFBoolean = enabled ? kCFBooleanTrue : kCFBooleanFalse
        write(value)
        guard synchronize(), let stored = read() else { return false }
        saved = CFGetTypeID(stored) == CFBooleanGetTypeID() && CFEqual(stored, value)
        return saved
    }

    private func synchronize() -> Bool {
        CFPreferencesSynchronize(domain as CFString, kCFPreferencesCurrentUser, kCFPreferencesAnyHost)
    }

    private func read() -> CFPropertyList? {
        CFPreferencesCopyValue(Self.key, domain as CFString, kCFPreferencesCurrentUser, kCFPreferencesAnyHost)
    }

    private func write(_ value: CFPropertyList?) {
        CFPreferencesSetValue(Self.key, value, domain as CFString, kCFPreferencesCurrentUser, kCFPreferencesAnyHost)
    }
}

struct AISettings: View {
    let preferences: McpPreferences
    @State private var enabled: Bool
    @State private var saveFailed = false

    init(preferences: McpPreferences) {
        self.preferences = preferences
        _enabled = State(initialValue: preferences.isEnabled())
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Toggle("Enable MCP server", isOn: Binding(get: { enabled }, set: setEnabled))
                .toggleStyle(.checkbox)

            Text("A local MCP client can search for files and apps and receive their names and paths.")
                .foregroundStyle(.secondary)

            if let executable = Bundle.main.executableURL {
                Text("Use this executable as the MCP command and pass `--mcp` as its only argument.")
                    .foregroundStyle(.secondary)
                Text(verbatim: executable.path)
                    .font(.system(.caption, design: .monospaced))
                    .textSelection(.enabled)
            }

            if saveFailed {
                Text("Could not save the MCP setting.")
                    .foregroundStyle(.red)
            }
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func setEnabled(_ requested: Bool) {
        saveFailed = !preferences.setEnabled(requested)
        if !saveFailed { enabled = requested }
    }
}
