import AppIntents

/// To talk to it from anywhere: the Action button, the back of the phone, Siri or a shortcut. It listens without coming to the front, and acts on what
/// the person was seeing. To ask for it again is to have finished.
struct TalkIntent: AudioRecordingIntent, LiveActivityIntent {
    static let title: LocalizedStringResource = "Talk to Skydive"
    static let description = IntentDescription("Listens until you stop talking, and does it in the app that you are in.")
    static let openAppWhenRun = false
    @available(iOS 26, *) static var supportedModes: IntentModes { [.background, .foreground(.dynamic)] }

    @MainActor func perform() async throws -> some IntentResult {
        guard let why = await Engine.shared.call() else { return .result() }
        try await come(because: why) { await Engine.shared.open(toHear: true, because: why) }
        return .result()
    }
}

/// What the person wants, in words: Siri asks them for it and, in a shortcut, it can come from another action.
struct AskIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Ask Skydive for something"
    static let description = IntentDescription("Asks you what you want, and does it in the app that you are in.")
    static let openAppWhenRun = false
    @available(iOS 26, *) static var supportedModes: IntentModes { [.background, .foreground(.dynamic)] }
    static var parameterSummary: some ParameterSummary { Summary("Ask Skydive for \(\.$task)") }

    @Parameter(title: "Task", requestValueDialog: "What do you want?") var task: String

    @MainActor func perform() async throws -> some IntentResult {
        guard let why = await Engine.shared.ask(task) else { return .result() }
        try await come(because: why) { await Engine.shared.open(toHear: false, because: why) }
        return .result()
    }
}

@available(iOS, deprecated: 26) extension TalkIntent: ForegroundContinuableIntent {}
@available(iOS, deprecated: 26) extension AskIntent: ForegroundContinuableIntent {}

private extension ForegroundContinuableIntent {
    /// It has to be in the app. iOS opens it or, if it wants the person to say so, asks them with these words.
    @MainActor func come(because why: String, _ then: @escaping @MainActor () async -> Void) async throws {
        guard #available(iOS 26, *) else { throw needsToContinueInForegroundError("\(why)", continuation: then) }
        try await continueInForeground("\(why)", alwaysConfirm: false)
        await then()
    }
}

struct Shortcuts: AppShortcutsProvider {
    static let shortcutTileColor = ShortcutTileColor.blue

    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: TalkIntent(), phrases: ["Talk to \(.applicationName)"], shortTitle: "Talk", systemImageName: "waveform")
        AppShortcut(
            intent: AskIntent(), phrases: ["Ask \(.applicationName) for something", "Tell \(.applicationName) to do something"], shortTitle: "Ask",
            systemImageName: "text.bubble")
        AppShortcut(intent: StopIntent(), phrases: ["Stop \(.applicationName)"], shortTitle: "Stop", systemImageName: "stop.fill")
    }
}
