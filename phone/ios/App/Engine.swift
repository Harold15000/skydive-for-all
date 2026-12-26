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
    /// The program of the person that knows more of them, if they have connected one. Null until it is read.
    private(set) var agent: Agent?
    /// Why it has not started, if it has not.
    private(set) var trouble: String?
    /// A finger is on the drop.
    private(set) var isHeld = false
    /// It listens to somebody who has asked for it from outside of the app, and who holds nothing: it says by itself when they have finished.
    private(set) var isCalled = false
    /// Whether the person lets it hear them. Null: they have not been asked yet.
    private(set) var isHeard = Sound.isAllowed
    /// Whether they let it show what it does while another app is in front.
    private(set) var isSeen = Live.isAllowed
    /// Why what they have just asked for cannot be.
    var refused: String?
    /// Why what they had asked for from outside of the app has ended up in it. It is only said until they do something.
    private(set) var news: String?

    /// Who touches the phone for it.
    struct Hand: Decodable, Equatable {
        var ready = false
        /// Whether iOS lets the app go on when it leaves the front.
        var awake = false
        /// What it lacks.
        var why: String?
    }

    /// Where it is (`docs/OWN-CONTEXT.md`). Its key does not come out again.
    struct Agent: Decodable, Equatable {
        /// Empty if there is none.
        var address: String
        var hasKey: Bool
        /// How to make one.
        var guide: URL
    }

    /// Where it keeps what is its own.
    private static let own = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
    /// For so many seconds, to ask for it again is still to have finished.
    private static let isTheSame = 1.5

    @ObservationIgnored private let live = Live()
    @ObservationIgnored private var isInFront = false
    /// How many times they have stopped it or have taken the phone back. What was still getting ready to be sent does not go on.
    @ObservationIgnored private var stops = 0
    /// Those, and how many times the microphone has gone to something else. What was still getting ready to listen does not go on.
    @ObservationIgnored private var hushes = 0
    /// It has been asked to listen from outside of the app, and is seeing whether it can: how many `hushes` there were then. With more of them it does
    /// not count any more, and is only still to end.
    @ObservationIgnored private var coming: Int?
    /// How many times it has done it.
    @ObservationIgnored private var times = 0
    /// It has known by itself that they had finished, and what they said is still to come: until then it says that it listens.
    @ObservationIgnored private var isEnding = false
    /// When that last came.
    @ObservationIgnored private var finished = Date.distantPast
    /// What is asked for goes in its turn, and what can take seconds in another line: to stop never waits for a change in the settings.
    @ObservationIgnored private let orders = DispatchQueue(label: "skydive.orders", qos: .userInitiated)
    @ObservationIgnored private let changes = DispatchQueue(label: "skydive.changes", qos: .userInitiated)
    /// The last change that was asked for.
    @ObservationIgnored private var changing: Task<Void, Never>?

    private var isReady: Bool { trouble == nil && hand.ready }
    private var key: Settings.Key.Kind { settings?.key.is ?? .kept }
    /// What it does is behind other apps. iOS always lets one that is listening go on there.
    private var goesOn: Bool { hand.awake || doing.handsFree }
    /// Without a key there is nobody to think.
    var canAct: Bool { isReady && goesOn && key != .none }
    /// Nor to listen, and the model that only follows a script does not either.
    var canListen: Bool { isReady && key.isReal }
    /// What is said with the button is done when it is let go.
    var canTalk: Bool { canListen && goesOn }

    func start() {
        live.clean()
        let files = FileManager.default
        // Just installed. iOS keeps what a deleted app had in the Keychain, and whoever deleted it wanted no key here.
        if !files.fileExists(atPath: Engine.own.path) { Keychain.forget() }
        let shared = files.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let how = Engine.written([
            "app": Bundle.main.bundleIdentifier ?? "",
            // As it is under its icon.
            "name": Bundle.main.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String ?? "",
            "folder": Engine.own.path,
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
                // iOS has started it for a button, and nobody sees it.
                if !self.isInFront { self.order(["what": "front", "is": false]) }
                self.read()
            }
        }
    }

    // MARK: What the person does

    /// They have opened the app, or have left it.
    func front(_ isIt: Bool) {
        isInFront = isIt
        Sound.isInFront.store(isIt, ordering: .relaxed)
        // Out of sight there is no finger on the drop, and whoever opens it takes the phone back. Who leaves goes to where it is to act, and goes on
        // talking.
        release(isCancelled: true)
        if isIt { drop() } else { news = nil }
        order(["what": "front", "is": isIt])
        live.front(isIt)
        guard isIt else { return }
        (isHeard, isSeen) = (Sound.isAllowed, Live.isAllowed)
        read()
    }

    func send(_ task: String) {
        news = nil
        order(["what": "task", "text": task])
    }

    /// The finger is on the drop. The first time iOS asks the person whether it can hear them, and takes it away.
    func press() {
        guard !isHeld else { return }
        guard isHeard != nil else {
            Task { await askToHear() }
            return
        }
        drop()
        (isHeld, news) = (true, nil)
        order(["what": "talk", "is": "pressed"])
    }

    /// It is up or, if it was not the person who took it away, what was said does not count.
    func release(isCancelled: Bool) {
        guard isHeld else { return }
        isHeld = false
        order(["what": "talk", "is": isCancelled ? "cancelled" : "released"])
    }

    /// Also what is being said, or is about to be, if the drop is held by another finger or by VoiceOver, or nobody holds it.
    func stop() {
        release(isCancelled: true)
        drop()
        order(["what": "stop"])
    }

    /// iOS has given the microphone to something else, such as a call. Nobody has turned it off, and whoever is in another app is told. What they had
    /// asked for goes on, also if it was still to be sent.
    func deafen() {
        release(isCancelled: true)
        hush()
        order(["what": "deafened"])
    }

    func resume() { order(["what": "continue"]) }

    /// Hands-free, on or off. Only its button turns it on: whoever asks for anything else has not asked to be heard until they turn it off.
    func listen(_ isOn: Bool) async {
        let turn = hushes
        if isOn { await askToHear() }
        guard turn == hushes else { return }
        order(["what": "listen", "is": isOn])
    }

    private func askToHear() async {
        if Sound.isAllowed == nil { await Sound.ask() }
        isHeard = Sound.isAllowed
    }

    // MARK: From outside of the app

    /// Why what was asked for from outside of the app has to be in it.
    struct Missed {
        let why: String
        /// There it can listen.
        var isHeard = true
        /// It is at something else, which would stop there.
        var isBusy = false
    }

    /// With a button of the phone or with Siri. It listens in the app that they are in, until they have finished talking or until they ask for it again.
    func call() async -> Missed? {
        if isCalled {
            hang(isCancelled: false)
            return nil
        }
        if doing.handsFree {
            await listen(false)
            return nil
        }
        let turn = hushes
        // Whoever has stopped one and asks again wants another. Not both at once: the one that ends gives back the sound that the other is given.
        await wait(2) { self.coming == nil || self.coming == self.hushes }
        // Whoever asks again because it takes a moment has it on its way. And whoever wanted to end it, just as it ended by itself, has ended it.
        guard turn == hushes, coming != turn, !isHeld, doing.face != .listening, Date.now.timeIntervalSince(finished) > Engine.isTheSame else { return nil }
        let isBusy = doing.open
        guard coming == nil else { return Missed(why: String(localized: "It did not work. Try again."), isHeard: false, isBusy: isBusy) }
        coming = turn
        defer { coming = nil }
        let lacking = await lacks(toHear: true)
        guard turn == hushes else { return nil }
        if let lacking { return Missed(why: lacking, isBusy: isBusy) }
        let here = Missed(why: String(localized: "iOS does not let it listen from outside of the app. Here it can: talk."), isBusy: isBusy)
        // First what there is to see of it: iOS takes the sound away from who listens there without it. In the app there is no need, and it is the
        // engine who asks for the sound, as with the drop: it says what is wrong if it does not get it.
        live.call(Doing(title: String(localized: "Listening"), face: .listening, active: true, open: true))
        var isGiven = false
        if !isInFront, live.isThere { isGiven = await Sound.isGiven() }
        // They have stopped it in the meantime, or they have opened it and talk to it there.
        guard turn == hushes, !doing.handsFree else {
            live.hang(isAwaited: false)
            if isGiven { await giveBack() }
            return nil
        }
        guard isGiven || isInFront else {
            live.hang(isAwaited: false)
            return here
        }
        isCalled = true
        let before = doing
        if let why = await answer(["what": "talk", "is": "pressed"]).why {
            isCalled = false
            live.hang(isAwaited: false)
            await giveBack()
            return turn == hushes ? Missed(why: why, isBusy: isBusy) : nil
        }
        guard await follow() else {
            hang(isCancelled: true)
            // iOS had given the sound. It is something else, such as the connection, and the engine says what it knows of it.
            let news = doing == before || doing.ready ? nil : doing.detail
            return Missed(why: news ?? String(localized: "It did not work. Try again."), isHeard: false, isBusy: isBusy)
        }
        return nil
    }

    /// What they have said to Siri, or written in a shortcut. Why it cannot be, if it cannot.
    func ask(_ task: String) async -> Missed? {
        let (isBusy, turn) = (doing.open, stops)
        let lacking = await lacks(toHear: false)
        guard turn == stops else {
            // Whoever has opened the app in the meantime has taken the phone back, and there they are told that it has not begun.
            return isInFront ? Missed(why: String(localized: "It did not work. Try again."), isHeard: false) : nil
        }
        if let lacking { return Missed(why: lacking, isHeard: false, isBusy: isBusy) }
        live.call(Doing(title: String(localized: "One moment…"), face: .thinking, active: true, open: true))
        let why = await answer(["what": "task", "text": task]).why
        // Until the engine says that it has something to do, nothing else keeps there what there is to see of it.
        if why == nil { await wait(2) { self.doing.open || turn != self.stops } }
        live.hang(isAwaited: why == nil && turn == stops)
        return turn == stops ? why.map { Missed(why: $0, isHeard: false, isBusy: isBusy) } : nil
    }

    /// In the app what could not be out of it. It is said why, and whoever wanted to talk is heard here as they would have been there: until they
    /// have finished, and no longer.
    func open(_ missed: Missed) async {
        tell(missed.why)
        guard missed.isHeard, canTalk else { return }
        // To open the app ends what was being said, and this comes after it.
        await wait(2) { self.isInFront }
        if isHeard == nil {
            let turn = hushes
            await askToHear()
            // That was why.
            news = nil
            guard turn == hushes else { return }
        }
        if let still = await call() { tell(still.why) }
    }

    /// Why they are in the app, unless it is there already.
    private func tell(_ why: String) { news = canAct && doing.detail != why ? why : nil }

    /// They have finished, or what they were saying does not count.
    private func hang(isCancelled: Bool) {
        guard isCalled else { return }
        isCalled = false
        order(["what": "talk", "is": isCancelled ? "cancelled" : "released"])
        live.hang(isAwaited: !isCancelled)
    }

    /// Nor does what was still getting ready: whoever waits for something before sending a task looks at `stops` afterwards.
    private func drop() {
        stops += 1
        hush()
    }

    /// Only what was being said, or was about to be: whoever waits for something before listening looks at `hushes` afterwards.
    private func hush() {
        hushes += 1
        hang(isCancelled: true)
        if coming != nil { live.drop() }
    }

    /// The sound that iOS had given to listen. Not from under who talks to it in the app by now.
    private func giveBack() async {
        if !isHeld, !doing.handsFree { await Sound.giveBack() }
    }

    /// Hears when they have finished. It comes back once it is known whether iOS lets it listen here.
    private func follow() async -> Bool {
        times += 1
        let this = times
        // What they had said the time before can still be there to be read.
        var old = doing.quoted
        await wait(2) { self.doing.face == .listening || !self.isCalled }
        // The engine says at once that it listens and, if the connection fails, right after that it does not.
        await wait(1) { self.doing.face != .listening || skydive_level() > 0 }
        guard isCalled else { return true }
        guard doing.face == .listening else { return false }
        Task {
            let began = Date.now
            var ear = Ear()
            while isCalled, times == this {
                // It was not them who ended it, and the engine has said why.
                guard doing.face == .listening else { return hang(isCancelled: true) }
                if doing.quoted != old { old = nil }
                // With nothing heard it is also the engine who says so.
                let understood = old == nil ? doing.quoted : nil
                switch ear.hear(skydive_level(), understood, at: Date.now.timeIntervalSince(began)) {
                case .more: try? await Task.sleep(for: .milliseconds(50))
                case .all:
                    isEnding = true
                    return hang(isCancelled: false)
                case .nothing: return hang(isCancelled: false)
                }
            }
        }
        return true
    }

    /// So many seconds at most.
    private func wait(_ most: Double, until isSo: () -> Bool) async {
        let began = Date.now
        while !isSo(), Date.now.timeIntervalSince(began) < most { try? await Task.sleep(for: .milliseconds(20)) }
    }

    /// What it lacks to do something from where they are. iOS may have just started the app for that, and then nobody has looked for the hand.
    private func lacks(toHear: Bool) async -> String? {
        let told = await withCheckedContinuation { done in
            // After it has started. The hand can take seconds to answer, or not to.
            orders.async { [changes] in changes.async { done.resume(returning: (Engine.ask(["what": "hand"]), Engine.ask(["what": "settings"]))) } }
        }
        if let hand = try? Engine.decoder.decode(Hand.self, from: told.0) { self.hand = hand }
        if let settings = try? Engine.decoder.decode(Settings.self, from: told.1) { self.settings = settings }
        if let trouble { return trouble }
        if !hand.ready || !goesOn { return hand.why ?? String(localized: "It did not work. Try again.") }
        if toHear ? !key.isReal : key == .none { return String(localized: "It needs your OpenAI API key.") }
        if toHear, Sound.isAllowed != true { return String(localized: "It needs you to let it listen.") }
        if toHear, !isInFront, !Live.isAllowed {
            return String(localized: "To listen from outside of the app, it needs you to let it show what it does.")
        }
        return nil
    }

    // MARK: The settings

    /// Something could not be, and what there is to say of it.
    struct Refused: LocalizedError {
        let errorDescription: String?
    }

    private struct Answer: Decodable, Sendable {
        var wrong: String?
        var message: String?
        var settings: Settings?

        /// Why it could not be, if it could not. Empty if there is nothing to say of it.
        var why: String? { wrong == nil ? nil : message ?? "" }
    }

    func read() {
        changes.async {
            let told = Engine.ask(["what": "settings"])
            guard let settings = try? Engine.decoder.decode(Settings.self, from: told) else { return }
            let agent = try? Engine.decoder.decode(Agent.self, from: Engine.ask(["what": "agent"]))
            DispatchQueue.main.async { (self.settings, self.agent) = (settings, agent) }
        }
    }

    /// Connects an agent, if it answers. With no address, there is none any more.
    func connect(_ address: String, key: String) async throws {
        let asked = Engine.written(["what": "agent", "address": address, "key": key])
        let told = await withCheckedContinuation { done in changes.async { done.resume(returning: Engine.ask(asked)) } }
        guard let agent = try? Engine.decoder.decode(Agent.self, from: told) else {
            let why = (try? Engine.decoder.decode(Answer.self, from: told))?.message ?? ""
            throw Refused(errorDescription: why.isEmpty ? String(localized: "It did not work. Try again.") : why)
        }
        // Its key is in a file, and does not go with the rest into the copies that are made of the phone.
        var kept = Engine.own.appendingPathComponent("phone/context-key.txt")
        var here = URLResourceValues()
        here.isExcludedFromBackup = true
        try? kept.setResourceValues(here)
        self.agent = agent
    }

    /// Changes one thing, and waits until it is in place. With what there is to say of it, if there is something. What to change it to is worked out
    /// when its turn comes: it can depend on the change before.
    func change(_ name: String, to value: @autoclosure @escaping () -> Any) async throws -> String {
        let before = changing
        let this = Task {
            await before?.value
            return try await put(name, value())
        }
        changing = Task { _ = await this.result }
        return try await this.value
    }

    private func put(_ name: String, _ value: Any) async throws -> String {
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
        orders.async {
            let answer = Engine.answered(asked)
            // The one of what can be spent is on the screen already, where what they said would be.
            guard let why = answer.why, !why.isEmpty, answer.wrong != "limit" else { return }
            DispatchQueue.main.async { self.refused = why }
        }
    }

    /// The same, for whoever has to know how it was.
    private func answer(_ asked: [String: Any]) async -> Answer {
        let asked = Engine.written(asked)
        return await withCheckedContinuation { done in orders.async { done.resume(returning: Engine.answered(asked)) } }
    }

    nonisolated private static func answered(_ asked: String) -> Answer {
        (try? decoder.decode(Answer.self, from: ask(asked))) ?? Answer()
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
        if isEnding, doing.face != .listening { (isEnding, finished) = (false, .now) }
        self.doing = doing
        live.follow(doing)
    }
}
