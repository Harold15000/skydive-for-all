import ActivityKit
import AppIntents

/// What the engine says that it is doing: what the capsule of a computer shows.
struct Doing: Codable, Hashable {
    var title = ""
    var detail: String?
    var tone = Tone.neutral
    var face = Face.idle
    var handsFree = false
    /// There is something to stop.
    var active = false
    /// It is not over: there is something to see or to stop from outside of the app.
    var open = false
    /// How many times it has come to an end that whoever is in another app has to be told of.
    var ends = 0
    /// There is nothing to say but how to begin.
    var ready = false
    /// What was stopped can go on.
    var resumable = false
    /// Nobody hears the person any more, and they have not turned it off: how the app says it. It is in the detail too, before how the task ended.
    var lost: String?

    /// What the person has said, if that is what there is to read: the engine puts it in quotes.
    var quoted: String? {
        guard let detail, detail.count > 2, let first = detail.first, "“«".contains(first), let last = detail.last, "”»".contains(last) else { return nil }
        return String(detail.dropFirst().dropLast())
    }

    /// What there is to read is for the person to answer, or to do.
    var isQuestion: Bool { tone == .accent && face == .idle }

    /// What can be read of it with the phone locked, by whoever picks it up: how it goes, and neither what the person has said nor what it answers.
    /// While it does nothing, “Ready” would be taken for done, and what there is to read then is of the app: that it has heard no words, for example.
    var inSight: String {
        // What the person has said begins with a quote, and may have been cut before the other one.
        guard tone == .neutral, face == .idle, !ready, let detail, let first = detail.first, !"“«".contains(first) else { return title }
        return detail
    }

    /// And under it: whoever goes on talking has to know that nobody hears them.
    var inSightToo: String? { lost == inSight ? nil : lost }

    /// With what fits in an activity: iOS takes 4 KB in all.
    var short: Doing {
        var short = self
        short.title = String(title.prefix(120))
        short.detail = detail.map { $0.count > 400 ? $0.prefix(399) + "…" : $0 }
        return short
    }
}

enum Tone: String, Codable {
    case neutral, accent, warning, success, danger
}

enum Face: String, Codable {
    case idle, listening, thinking, working, happy, worried, resting
}

/// The activity that is on the locked screen and in the island at the top while it works.
struct DoingAttributes: ActivityAttributes {
    typealias ContentState = Doing
}

/// The button to stop it that is in the activity, and what the person can say to Siri or put in a button of the phone.
struct StopIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Stop Skydive"
    static let description = IntentDescription("Stops what it is doing or, if it is doing nothing, listening.")

    /// How it stops. Only the app knows: iOS runs this in it, and not in the program of the activity.
    @MainActor static var stop: () -> Void = {}

    @MainActor func perform() async throws -> some IntentResult {
        Self.stop()
        return .result()
    }
}
