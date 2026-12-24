import CryptoKit
import UIKit

/// What can be asked, as `phone/PROTOCOL.md` says.
final class Routes {
    /// How long a question may take.
    private static let patience = 2.0
    private static let longestGesture = 10_000.0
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
        case ("POST", "/v1/touch"): return try touch(request)
        case ("POST", "/v1/type"): return try type(request)
        case ("POST", "/v1/button"): return try button(request)
        case ("POST", "/v1/open"):
            return try gestures.open(try Fields(Json(request.body), in: "the body", only: ["id"]).text("id"), for: request)
        default: throw Refusal.notFound
        }
    }

    // MARK: Questions

    private func screen(_ request: Request, until limit: Limit) throws -> Answer {
        let quality = try number("quality", in: request, or: 60)
        guard (1...100).contains(quality) else { throw Refusal.badRequest("\"quality\" goes from 1 to 100") }
        let state = try phone.state(until: limit)
        guard !state.isLocked else { throw Refusal.locked }
        let picture = try phone.picture(quality: quality / 100, until: limit)
        let hash = SHA256.hash(data: picture).prefix(16).map { String(format: "%02x", $0) }.joined()
        let size = state.turn.size
        let headers = [("X-Hash", hash), ("X-Turn", "\(state.turn.number)"), ("X-Size", "\(Int(size.width))x\(Int(size.height))"), ("X-App", state.front.id)]
        if request.query["seen"] == hash { return Answer(status: 304, headers: headers, type: "", body: Data()) }
        return Answer(status: 200, headers: headers, type: "image/jpeg", body: picture)
    }

    private func at(_ request: Request, until limit: Limit) throws -> Answer {
        let point = CGPoint(x: try number("x", in: request), y: try number("y", in: request))
        let state = try phone.state(until: limit)
        guard !state.isLocked else { throw Refusal.locked }
        return Answer(.object([("lineage", .list(try phone.lineage(at: point, of: state, until: limit).map(\.json)))]))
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

    private func touch(_ request: Request) throws -> Answer {
        let fields = try Fields(Json(request.body), in: "the body", only: ["fingers", "on"])
        let fingers = try fields.list("fingers").map(Routes.finger)
        guard (1...Routes.mostFingers).contains(fingers.count) else { throw Refusal.badRequest("from 1 to \(Routes.mostFingers) fingers") }
        return try gestures.touch(fingers, on: try fields.optional("on").map { try Expected($0, in: "on") }, for: request)
    }

    private static func finger(_ json: Json) throws -> Gestures.Finger {
        guard case .list(let steps) = json, steps.count > 1 else { throw Refusal.badRequest("a finger is a list of two or more [x, y, ms]") }
        var last = 0.0
        return try steps.map { step in
            guard let numbers = Fields.numbers(step, 3) else { throw Refusal.badRequest("a finger is a list of two or more [x, y, ms]") }
            let at = numbers[2]
            guard at >= last, at <= longestGesture else { throw Refusal.badRequest("the times of a finger go up, from 0 to \(Int(longestGesture)) ms") }
            last = at
            return (CGPoint(x: numbers[0], y: numbers[1]), at / 1000)
        }
    }

    private func type(_ request: Request) throws -> Answer {
        let fields = try Fields(Json(request.body), in: "the body", only: ["text", "into"])
        let text = try fields.text("text")
        guard (1...Routes.mostLetters).contains(text.count) else { throw Refusal.badRequest("from 1 to \(Routes.mostLetters) characters") }
        return try gestures.type(text, into: try fields.optional("into").map { try Expected($0, in: "into") }, for: request)
    }

    private func button(_ request: Request) throws -> Answer {
        switch try Fields(Json(request.body), in: "the body", only: ["button"]).text("button") {
        case "home": return try gestures.home(for: request)
        default: throw Refusal.badRequest("there is no such button")
        }
    }

    private static var machine: String {
        var system = utsname()
        uname(&system)
        return withUnsafeBytes(of: &system.machine) { String(decoding: $0.prefix { $0 != 0 }, as: UTF8.self) }
    }
}
