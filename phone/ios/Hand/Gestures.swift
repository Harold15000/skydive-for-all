import XCTest

/// What is done on the phone. One thing at a time, in the order it is asked for: iOS refuses a gesture while another one is not finished.
final class Gestures {
    /// How much more than what it lasts an order may take.
    private static let margin = 3.0

    private let phone: Phone
    private let turns = DispatchQueue(label: "gestures", qos: .userInteractive)

    init(_ phone: Phone) {
        self.phone = phone
    }

    typealias Finger = [(point: CGPoint, at: Double)]

    func touch(_ fingers: [Finger], on expected: Expected?, for request: Request) throws -> Answer {
        let lasts = fingers.compactMap(\.last?.at).max() ?? 0
        return try inTurn(request, lasts: lasts) { limit in
            let state = try self.phone.state(until: limit)
            guard !state.isLocked else { throw Refusal.locked }
            guard let first = fingers.first?.first?.point else { return }
            if let expected {
                let there = try self.phone.lineage(at: first, of: state, until: limit)
                guard there.contains(where: expected.isSame) else { throw Refusal.moved("something else is there now") }
            }
            let steps = fingers.map { finger in
                finger.flatMap { step -> [NSNumber] in
                    let p = state.turn.upright(step.point)
                    return [NSNumber(value: p.x), NSNumber(value: p.y), NSNumber(value: step.at)]
                }
            }
            try self.play(until: limit) { HandTouch(steps, $0) }
        }
    }

    func type(_ text: String, into expected: Expected?, for request: Request) throws -> Answer {
        try inTurn(request, lasts: Double(text.count) / 500) { limit in
            try self.checkKeyboard(expected, until: limit)
            try self.play(until: limit) { HandType(text, $0) }
        }
    }

    func home(for request: Request) throws -> Answer {
        try inTurn(request, lasts: 0) { limit in
            guard !self.phone.isLocked else { throw Refusal.locked }
            try self.play(until: limit) { HandButton(0x0C, 0x40, 0.05, $0) }
        }
    }

    func open(_ id: String, for request: Request) throws -> Answer {
        try inTurn(request, lasts: 0) { limit in
            guard !self.phone.isLocked else { throw Refusal.locked }
            guard HandApp(id) != nil else { throw Refusal.noApp }
            try self.play(until: limit) { HandOpen(id, $0) }
        }
    }

    /// At the last moment before writing: a page can move the keyboard to a password at any time.
    private func checkKeyboard(_ expected: Expected?, until limit: Limit) throws {
        let state = try phone.state(until: limit)
        guard !state.isLocked else { throw Refusal.locked }
        guard let focus = state.focus else { throw Refusal.moved("nothing has the keyboard") }
        guard !focus.element.isSecure else { throw Refusal.secureField }
        if let expected, !expected.isSame(as: focus.element) { throw Refusal.moved("something else has the keyboard") }
    }

    private func inTurn(_ request: Request, lasts: Double, _ body: (Limit) throws -> Void) throws -> Answer {
        try turns.sync {
            // Whoever asked has gone while it waited: it does not begin.
            guard !request.isAbandoned() else { throw Refusal.timeout }
            let start = DispatchTime.now()
            try body(start + lasts + Gestures.margin)
            let took = Double(DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1e6
            return Answer(.object([("ms", .number(took.rounded()))]))
        }
    }

    /// The one before may still be ending, if it took so long that nobody waited for it.
    private func play(until limit: Limit, _ ask: (@escaping HandReply) -> Void) throws {
        while true {
            do {
                _ = try Reply(ask, read: { $0 as? Bool }).take(until: limit)
                return
            } catch let refusal as Refusal where refusal.message == Refusal.handsFull.message && DispatchTime.now() < limit {
                usleep(20_000)
            }
        }
    }
}
