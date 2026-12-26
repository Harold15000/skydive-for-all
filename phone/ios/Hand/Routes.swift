import UIKit

/// What can be asked, as `phone/PROTOCOL.md` says.
final class Routes {
    /// How long a question may take, in seconds.
    private static let patience = 2.0
    /// How long is given to what a picture can go without, in seconds.
    private static let glimpse = 0.2
    /// In milliseconds.
    private static let longestTouch = 10_000.0
    private static let mostFingers = 10
    private static let mostLetters = 200

    private let phone: Phone
    private let gestures: Gestures
    private let hello: Json

    /// On the main thread.
    init(_ phone: Phone) {
        self.phone = phone
        gestures = Gestures(phone)
        let simulated = ProcessInfo.processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"]
        hello = .object([
            ("hand", .number(1)), ("system", .text("\(UIDevice.current.systemName) \(UIDevice.current.systemVersion)")),
            ("model", .text(simulated ?? Routes.machine)), ("simulator", .bool(simulated != nil)),
        ])
    }

    func answer(_ request: Request) -> Answer {
        do {
            return try route(request)
        } catch {
            return Answer(error as? Refusal ?? .failed("unknown"))
        }
    }

    private func route(_ request: Request) throws -> Answer {
        let limit = DispatchTime.now() + Routes.patience
        switch (request.method, request.path) {
        case ("GET", "/v1/hello"): return Answer(hello)
        case ("GET", "/v1/state"): return Answer(phone.json(try phone.state(until: limit)))
        case ("GET", "/v1/screen"): return try screen(request, until: limit)
        case ("GET", "/v1/at"): return try at(request, until: limit)
        case ("GET", "/v1/controls"): return try controls(request, until: limit)
        case ("GET", "/v1/value"): return try value(request, until: limit)
        case ("GET", "/v1/apps"): return try apps(until: limit)
        case ("POST", "/v1/touch"): return try touch(request)
        case ("POST", "/v1/type"): return try type(request)
        case ("POST", "/v1/key"): return try key(request)
        case ("POST", "/v1/button"): return try button(request)
        case ("POST", "/v1/open"): return try open(request)
        case ("POST", "/v1/awake"): return try awake(request, until: limit)
        #if targetEnvironment(simulator)
        case ("POST", "/v1/simulator"): return try simulator(request)
        #endif
        default: throw Refusal.notFound
        }
    }

    // MARK: Questions

    private func screen(_ request: Request, until limit: Limit) throws -> Answer {
        let quality = try number("quality", in: request, or: 60)
        guard (1...100).contains(quality) else { throw Refusal.badRequest("\"quality\" goes from 1 to 100") }
        let picture = try phone.picture(quality: quality / 100, until: limit)
        if request.query["seen"] == picture.hash { return Answer(status: 304, headers: picture.headers, type: "", body: Data()) }
        // It is asked for only now because it takes some more milliseconds. Without it the picture is as good, so it does not wait for it much.
        let keyboard = try? phone.whatTheKeyboardTakes(in: picture.state, until: min(limit, .now() + Routes.glimpse))
        let more = keyboard.map { [(name: "X-Keyboard", value: Picture.sides(of: $0))] } ?? []
        return Answer(status: 200, headers: picture.headers + more, type: "image/jpeg", body: picture.jpeg)
    }

    private func at(_ request: Request, until limit: Limit) throws -> Answer {
        let point = CGPoint(x: try number("x", in: request), y: try number("y", in: request))
        let lineage = try phone.insisting { try self.phone.lineage(at: point, of: try self.look(until: limit), until: limit) }
        return Answer(.object([("lineage", .list(lineage.map(\.json)))]))
    }

    private func controls(_ request: Request, until limit: Limit) throws -> Answer {
        let name = Element.clean(request.query["name"] ?? "")
        let hidden = request.query["hidden"] ?? "0"
        guard ["0", "1"].contains(hidden) else { throw Refusal.badRequest("\"hidden\" has to be 0 or 1") }
        let controls = try phone.insisting {
            try self.phone.controls(named: name, withHidden: hidden == "1", of: try self.look(until: limit), until: limit)
        }
        return Answer(.object([("controls", .list(controls.map(\.json)))]))
    }

    private func value(_ request: Request, until limit: Limit) throws -> Answer {
        guard let id = request.query["id"] else { throw Refusal.badRequest("\"id\" is missing") }
        guard let focus = try look(until: limit).focus else { throw Refusal.moved("nothing has the keyboard") }
        // Before looking if it is the one that was asked for: with the keyboard in a password, nothing is read.
        guard !focus.element.isSecure else { throw Refusal.secureField }
        guard focus.element.id == id else { throw Refusal.moved("something else has the keyboard") }
        return Answer(.object([("value", .text(focus.text))]))
    }

    private func apps(until limit: Limit) throws -> Answer {
        let all = try Reply({ done in DispatchQueue.global().async { done(Apps.all(), nil) } }, read: { $0 as? [Apps.App] }).take(until: limit)
        return Answer(.object([("apps", .list(all.map { .object([("id", .text($0.id)), ("name", .text($0.name))]) }))]))
    }

    /// Nothing of a locked phone is told.
    private func look(until limit: Limit) throws -> Phone.State {
        let state = try phone.state(until: limit)
        guard !state.isLocked else { throw Refusal.locked }
        return state
    }

    private func number(_ name: String, in request: Request, or usual: Double? = nil) throws -> Double {
        guard let text = request.query[name] else {
            guard let usual else { throw Refusal.badRequest("\"\(name)\" is missing") }
            return usual
        }
        guard let number = Double(text), number.isFinite else { throw Refusal.badRequest("\"\(name)\" has to be a number") }
        return number
    }

    // MARK: Orders

    private func body(_ request: Request, _ names: Set<String>) throws -> Fields {
        try Fields(Json(request.body), in: "the body", only: names)
    }

    private func touch(_ request: Request) throws -> Answer {
        let fields = try body(request, ["fingers", "on"])
        let fingers = try fields.list("fingers").map(Routes.finger)
        guard (1...Routes.mostFingers).contains(fingers.count) else { throw Refusal.badRequest("from 1 to \(Routes.mostFingers) fingers") }
        let there = try fields.optional("on").map { There.this(try Expected($0, in: "on")) } ?? (fields.has("on") ? .nothing : .anything)
        return try gestures.touch(fingers, on: there, for: request)
    }

    private static func finger(_ json: Json) throws -> Gestures.Finger {
        let shape = Refusal.badRequest("a finger is a list of two or more [x, y, ms]")
        guard case .list(let steps) = json, steps.count > 1 else { throw shape }
        var last = 0.0
        return try steps.map { step in
            guard let numbers = Fields.numbers(step, 3) else { throw shape }
            let at = numbers[2]
            guard at >= last, at <= longestTouch else { throw Refusal.badRequest("the times of a finger go up, from 0 to \(Int(longestTouch)) ms") }
            last = at
            return (CGPoint(x: numbers[0], y: numbers[1]), at / 1000)
        }
    }

    private func type(_ request: Request) throws -> Answer {
        let fields = try body(request, ["text", "into"])
        let text = try fields.text("text").replacingOccurrences(of: "\r\n", with: "\n")
        guard (1...Routes.mostLetters).contains(text.count) else { throw Refusal.badRequest("from 1 to \(Routes.mostLetters) characters") }
        guard !Press.isHidden(text) else { throw Refusal.badRequest("the text brings keys: those go in /v1/key") }
        return try gestures.type(text, into: try fields.optional("into").map { try Expected($0, in: "into") }, for: request)
    }

    private func key(_ request: Request) throws -> Answer {
        let fields = try body(request, ["key", "modifiers", "into"])
        let modifiers = try fields.optional("modifiers") == nil ? [] : fields.list("modifiers").map { json -> String in
            guard case .text(let name) = json else { throw Refusal.badRequest("\"modifiers\" has to be a list of texts") }
            return name
        }
        let press = try Press(try fields.text("key"), modifiers)
        return try gestures.press(press, into: try fields.optional("into").map { try Expected($0, in: "into") }, for: request)
    }

    private func button(_ request: Request) throws -> Answer {
        guard try body(request, ["button"]).text("button") == "home" else { throw Refusal.badRequest("there is no such button") }
        return try gestures.home(for: request)
    }

    private func open(_ request: Request) throws -> Answer {
        let fields = try body(request, ["id", "link"])
        let id = try fields.text("id")
        let link = try fields.optional("link") == nil ? nil : fields.text("link")
        // As what comes from a page: with nothing that is not of a link of the web. Which ones are for this, whoever asks knows.
        if let link, !link.hasPrefix("https://") || !link.utf8.allSatisfy({ (0x21...0x7E).contains($0) }) || URL(string: link) == nil {
            throw Refusal.badRequest("\"link\" has to be one of the web")
        }
        // This program is not for people, and opening it again could end it.
        guard id != Apps.own else { throw Refusal.noApp }
        return try gestures.open(id, link: link, for: request)
    }

    /// It is no gesture: it waits for none.
    private func awake(_ request: Request, until limit: Limit) throws -> Answer {
        guard let process = Int32(exactly: try body(request, ["process"]).number("process")), process > 0 else {
            throw Refusal.badRequest("\"process\" has to be the number of one")
        }
        _ = try Reply({ done in HandKeepAwake(process, done) }, read: { $0 as? Bool }).take(until: limit)
        return Answer(.object([]))
    }

    private static var machine: String {
        var system = utsname()
        uname(&system)
        return withUnsafeBytes(of: &system.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
    }
}

#if targetEnvironment(simulator)
private extension Routes {
    /// What a person does to the phone itself, which is not of the hand: only so that `phone/check.py` can look at what comes after.
    func simulator(_ request: Request) throws -> Answer {
        let fields = try Fields(Json(request.body), in: "the body", only: ["turn", "press"])
        let done: Reply<Bool>
        if case .number(let turn)? = fields.optional("turn"), [1, 2, 3, 4].contains(turn) {
            done = Reply(onMain: { if let error = HandSimulateTurn(Int(turn)) { throw error } else { return true } })
        } else if case .text("lock")? = fields.optional("press") {
            done = Reply(onMain: { if let error = HandSimulateLock() { throw error } else { return true } })
        } else {
            throw Refusal.badRequest("either \"turn\", from 1 to 4, or \"press\": \"lock\"")
        }
        _ = try done.take(until: .now() + 10)
        return Answer(.object([]))
    }
}
#endif
