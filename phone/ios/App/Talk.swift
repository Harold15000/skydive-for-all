import AppIntents

/// To talk to it from anywhere: the Action button, the back of the phone, Siri or a shortcut. It listens without coming to the front, and acts on what
/// the person was seeing. To ask for it again is to have finished.
struct TalkIntent: AudioRecordingIntent, LiveActivityIntent {
    static let title: LocalizedStringResource = "Talk to Skydive"
    static let description = IntentDescription("Listens until you stop talking, and does it in the app that you are in.")
    static let openAppWhenRun = false
    @available(iOS 26, *) static var supportedModes: IntentModes { [.background, .foreground(.dynamic)] }

    @MainActor func perform() async throws -> some IntentResult {
        if let missed = await Engine.shared.call() { try await come(because: missed) }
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
        if let missed = await Engine.shared.ask(task) { try await come(because: missed) }
        return .result()
    }
}

@available(iOS, deprecated: 26) extension TalkIntent: ForegroundContinuableIntent {}
@available(iOS, deprecated: 26) extension AskIntent: ForegroundContinuableIntent {}

/// Why it cannot be, for iOS to say it over the app that they are in.
private struct Trouble: Error, CustomLocalizedStringResourceConvertible {
    let why: String
    var localizedStringResource: LocalizedStringResource { "\(why)" }
}

private extension ForegroundContinuableIntent {
    /// It has to be in the app. iOS opens it or, if it wants the person to say so, asks them with these words. Not in the middle of something: to open
    /// the app stops it.
    @MainActor func come(because missed: Engine.Missed) async throws {
        guard !missed.isBusy else { throw Trouble(why: missed.why) }
        guard #available(iOS 26, *) else {
            throw needsToContinueInForegroundError("\(missed.why)") { await Engine.shared.open(missed) }
        }
        try await continueInForeground("\(missed.why)", alwaysConfirm: false)
        await Engine.shared.open(missed)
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
