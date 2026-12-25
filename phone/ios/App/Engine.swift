import SwiftUI

/// The engine as the app sees it. It is the one of the computer, inside of this same program (`src/ios`): it hears, thinks and acts through the
/// hand. Here there is only what it says of itself and what the person asks it for.
@MainActor @Observable
final class Engine {
    static let shared = Engine()

    /// What it is doing.
    private(set) var doing = Doing()
    private(set) var hand = Hand()
    /// Null until they are read.
    private(set) var settings: Settings?
    /// Why it has not started, if it has not.
    private(set) var trouble: String?
    /// The button to talk is held.
    private(set) var isHeld = false

    /// Who touches the phone for it.
    struct Hand: Decodable, Equatable {
        var ready = false
        /// Whether iOS lets the app go on when it leaves the front.
        var awake = false
        /// Why it is not there.
        var why: String?
    }

    @ObservationIgnored private let live = Live()
    /// What is asked for goes in its turn, and what can take seconds in another line: to stop never waits for a change in the settings.
    @ObservationIgnored private let orders = DispatchQueue(label: "skydive.orders", qos: .userInitiated)
    @ObservationIgnored private let changes = DispatchQueue(label: "skydive.changes", qos: .userInitiated)

    var isReady: Bool { trouble == nil && hand.ready }
    /// Without a key there is nobody to listen, nor with the model that only follows a script.
    var canListen: Bool { isReady && (settings?.key.is ?? .kept).isReal }

    func start() {
        live.clean()
        let files = FileManager.default
        let own = files.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        // Just installed. iOS keeps what a deleted app had in the Keychain, and whoever deleted it wanted no key here.
        if !files.fileExists(atPath: own.path) { Keychain.forget() }
        let shared = files.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let how = Engine.written([
            "app": Bundle.main.bundleIdentifier ?? "",
            // As it is under its icon.
            "name": Bundle.main.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String ?? "",
            "folder": own.path,
            // Where the Mac leaves what says where the hand is.
            "link": shared.appendingPathComponent("link.json").path,
            "language": Locale.preferredLanguages.first ?? "en",
            // The one of the texts of the app, for all of them to be in the same.
            "texts": Bundle.main.preferredLocalizations.first ?? "en",
            "key": Keychain.key() ?? "",
        ])
        orders.async {
            let host = SkydiveHost(
                context: nil,
                told: { _, what in Engine.told(what) },
                microphone: { _, on in Sound.take(on) },
                keep_key: { _, key in Keychain.keep(String(cString: key)) })
            let why = skydive_start(how, host)
            defer { skydive_free(why) }
            let said = why.map { String(cString: $0) }
            DispatchQueue.main.async {
                self.trouble = said
                self.read()
            }
        }
    }

    // MARK: What the person does

    /// They have opened the app, or have left it.
    func front(_ isIt: Bool) {
        order(["what": "front", "is": isIt])
        live.isInFront = isIt
        if isIt { read() }
    }

    func send(_ task: String) {
        live.begin(doing)
        order(["what": "task", "text": task])
    }

    /// The finger is on the button.
    func press() {
        guard !isHeld else { return }
        guard Sound.isAllowed != nil else { return Sound.ask() }
        isHeld = true
        order(["what": "talk", "is": "pressed"])
    }

    /// It is up or, if it was not the person who took it away, what was said does not count.
    func release(isCancelled: Bool) {
        guard isHeld else { return }
        isHeld = false
        // Later the app is not in front any more, and iOS does not let an activity begin.
        if !isCancelled { live.begin(doing) }
        order(["what": "talk", "is": isCancelled ? "cancelled" : "released"])
    }

    func stop() { order(["what": "stop"]) }

    func resume() {
        live.begin(doing)
        order(["what": "continue"])
    }

    /// Hands-free, on or off. Null if it is so, or why not.
    @discardableResult
    func listen(_ isOn: Bool) async -> String? {
        if isOn {
            guard Sound.isAllowed != nil else {
                Sound.ask()
                return nil
            }
            live.begin(doing)
        }
        do {
            try await change("hands_free", to: isOn)
            return nil
        } catch {
            live.show(doing)
            return error.localizedDescription
        }
    }

    // MARK: The settings

    /// Something could not be, and what there is to say of it.
    struct Refused: LocalizedError {
        let errorDescription: String?
    }

    private struct Answer: Decodable {
        var wrong: String?
        var message: String?
        var settings: Settings?
    }

    func read() {
        changes.async {
            let told = Engine.ask(["what": "settings"])
            guard let settings = try? Engine.decoder.decode(Settings.self, from: told) else { return }
            DispatchQueue.main.async { self.settings = settings }
        }
    }

    /// Changes one thing, and waits until it is in place. With what there is to say of it, if there is something.
    @discardableResult
    func change(_ name: String, to value: Any) async throws -> String {
        let asked = Engine.written(["what": "change", "name": name, "value": value])
        let told = await withCheckedContinuation { done in changes.async { done.resume(returning: Engine.ask(asked)) } }
        let answer = try? Engine.decoder.decode(Answer.self, from: told)
        if let settings = answer?.settings { self.settings = settings }
        let message = answer?.message ?? ""
        guard let answer, answer.wrong == nil else {
            throw Refused(errorDescription: message.isEmpty ? String(localized: "It did not work. Try again.") : message)
        }
        return message
    }

    func learned() async -> Learned? {
        let told = await withCheckedContinuation { done in changes.async { done.resume(returning: Engine.ask(["what": "learned"])) } }
        return try? Engine.decoder.decode(Learned.self, from: told)
    }

    // MARK: Through the door

    nonisolated private static let decoder = {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }()

    private func order(_ asked: [String: Any]) {
        let asked = Engine.written(asked)
        orders.async { _ = Engine.ask(asked) }
    }

    nonisolated private static func written(_ what: [String: Any]) -> String {
        String(decoding: (try? JSONSerialization.data(withJSONObject: what)) ?? Data(), as: UTF8.self)
    }

    nonisolated private static func ask(_ what: [String: Any]) -> Data { ask(written(what)) }

    nonisolated private static func ask(_ what: String) -> Data {
        let told = skydive_ask(what)
        defer { skydive_free(told) }
        return Data(String(cString: told).utf8)
    }

    private struct Told: Decodable { let what: String }

    /// From any thread, with locks of the engine taken: it is only passed on, in its order.
    nonisolated private static func told(_ what: UnsafePointer<CChar>) {
        let told = Data(String(cString: what).utf8)
        switch try? decoder.decode(Told.self, from: told).what {
        case "screen":
            guard let doing = try? decoder.decode(Doing.self, from: told) else { return }
            DispatchQueue.main.async { shared.show(doing) }
        case "hand":
            guard let hand = try? decoder.decode(Hand.self, from: told) else { return }
            DispatchQueue.main.async { shared.hand = hand }
        default: return
        }
    }

    private func show(_ doing: Doing) {
        self.doing = doing
        live.show(doing)
    }
}
