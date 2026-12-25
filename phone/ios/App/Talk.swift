import AppIntents

/// To talk to it from anywhere: the Action button, the back of the phone, Siri or a shortcut.
struct TalkIntent: AppIntent {
    static let title: LocalizedStringResource = "Talk to Skydive"
    static let description = IntentDescription("Opens the app and listens, hands-free, until you turn it off.")
    /// The microphone can only be opened by an app that is in front.
    static let openAppWhenRun = true

    @MainActor func perform() async throws -> some IntentResult {
        await Engine.shared.listen(true)
        return .result()
    }
}

struct Shortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: TalkIntent(), phrases: ["Talk to \(.applicationName)"], shortTitle: "Talk", systemImageName: "mic.fill")
        AppShortcut(intent: StopIntent(), phrases: ["Stop \(.applicationName)"], shortTitle: "Stop", systemImageName: "stop.fill")
    }
}
