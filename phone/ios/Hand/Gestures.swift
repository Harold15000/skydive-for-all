import UIKit

/// What is done on the phone. One thing at a time, in the order it is asked for: iOS refuses a gesture while another one is not finished.
/// What has to be there is looked at when the turn comes, just before touching it.
final class Gestures {
    /// How much more than what it lasts an order may take.
    private static let margin = 3.0

    private let phone: Phone
    private let turns = DispatchQueue(label: "gestures", qos: .userInteractive)
    /// The processes of the apps that have already got a key of metal. Only looked at when it is one's turn.
    private var awake: Set<Int32> = []

    init(_ phone: Phone) {
        self.phone = phone
    }

    typealias Finger = [(point: CGPoint, at: Double)]

    func touch(_ fingers: [Finger], on expected: There, for request: Request) throws -> Answer {
        let lasts = fingers.compactMap(\.last?.at).max() ?? 0
        return try inTurn(request, lasts: lasts) { limit in
            try self.play(until: limit) {
                let turn = try self.phone.insisting { try self.allow(fingers, on: expected, until: limit) }
                let steps = fingers.map { finger in
                    finger.flatMap { step -> [NSNumber] in
                        let p = turn.upright(step.point)
                        return [NSNumber(value: p.x), NSNumber(value: p.y), NSNumber(value: step.at)]
                    }
                }
                return { HandTouch(steps, $0) }
            }
        }
    }

    /// Ends if these fingers must not touch the screen as it is now, and says how it is turned if they can.
    private func allow(_ fingers: [Finger], on expected: There, until limit: Limit) throws -> Turn {
        let state = try look(until: limit)
        let screen = state.turn.screen
        guard fingers.joined().allSatisfy({ screen.contains($0.point) }) else { throw Refusal.moved("there is no such point on the screen as it is now") }
        if let focus = state.focus, focus.element.isSecure {
            for down in fingers.compactMap(\.first) {
                // Its place too: iOS does not always say what there is at a point of the keyboard.
                guard focus.keyboard?.contains(down.point) != true else { throw Refusal.secureField }
                let there = try phone.lineage(at: down.point, of: state, until: limit)
                guard !there.contains(where: \.writes) else { throw Refusal.secureField }
            }
        }
        if case .anything = expected { return state.turn }
        guard let down = fingers.first?.first, expected.isSo(try phone.lineage(at: down.point, of: state, until: limit)) else {
            throw Refusal.moved("something else is there now")
        }
        return state.turn
    }

    func type(_ text: String, into expected: Expected?, for request: Request) throws -> Answer {
        // It is written at some 500 letters a second, and each piece takes a quarter of a second more to be confirmed.
        let breaks = Double(text.filter { $0 == "\n" || $0 == "\t" }.count)
        return try inTurn(request, lasts: Double(text.count) / 500 + breaks * 0.3) { limit in
            var rest = Substring(text)
            while !rest.isEmpty {
                var piece = Substring()
                try self.play(until: limit) {
                    // Each time: a page can take the keyboard to a password at any moment.
                    guard let focus = try self.look(until: limit).focus else {
                        throw Refusal.moved(rest.count == text.count ? "nothing has the keyboard" : "the keyboard went away before all of it was written")
                    }
                    guard !focus.element.isSecure else { throw Refusal.secureField }
                    // Only for the first letter: a Return can take it to another field, and what comes after is for that one.
                    if rest.count == text.count, let expected, !expected.isSame(as: focus.element) { throw Refusal.moved("something else has the keyboard") }
                    piece = Gestures.piece(of: rest, inLines: focus.element.takesLines)
                    return { [piece] in HandType(String(piece), $0) }
                }
                rest = rest[piece.endIndex...]
            }
        }
    }

    /// Up to what can take the keyboard somewhere else: there it is looked at again.
    private static func piece(of text: Substring, inLines: Bool) -> Substring {
        text.firstIndex { $0 == "\t" || ($0 == "\n" && !inLines) }.map { text[...$0] } ?? text
    }

    func press(_ press: Press, into expected: Expected?, for request: Request) throws -> Answer {
        try inTurn(request, lasts: press.isOfMetal ? 2.5 : 0) { limit in
            let allow = { () throws -> Phone.State in
                let state = try self.look(until: limit)
                guard state.focus?.element.isSecure != true else { throw Refusal.secureField }
                if let expected {
                    guard let focus = state.focus else { throw Refusal.moved("nothing has the keyboard") }
                    guard expected.isSame(as: focus.element) else { throw Refusal.moved("something else has the keyboard") }
                }
                return state
            }
            let once = {
                try self.play(until: limit) {
                    _ = try allow()
                    return press.play
                }
            }
            if press.selectsAll, try self.selectAll(until: limit, allow, once) { return }
            if press.isOfMetal { try self.wake(try allow().front.process, until: limit, allow) }
            try once()
            Thread.sleep(forTimeInterval: press.lag)
        }
    }

    /// What `cmd+a` did is known, since iOS tells what is selected in a field: it is pressed until it is heard, and if it is not, that is said, or what
    /// is typed next would go behind what there was. False if there is nothing written, or the app does not tell.
    private func selectAll(until limit: Limit, _ allow: () throws -> Phone.State, _ press: () throws -> Void) throws -> Bool {
        let patience = DispatchTime.now() + 2.5
        repeat {
            let state = try allow()
            guard let focus = state.focus, !focus.text.isEmpty, let before = try phone.selection(in: focus, until: limit) else { return false }
            if before.location == 0, before.length >= focus.text.utf16.count { return true }
            try press()
            let heard = DispatchTime.now() + 0.25
            repeat {
                // Not compared with what is written: an app can tell of more than what there is to select.
                if let now = try phone.selection(in: focus, until: limit), now != before, now.location == 0, now.length > 0 {
                    awake.insert(state.front.process)
                    return true
                }
                usleep(20_000)
            } while DispatchTime.now() < heard
        } while DispatchTime.now() < patience
        throw Refusal.notSelected
    }

    /// The first keys of metal that an app gets since it was started do nothing: they are what tells it that there is such a keyboard, and it hears no
    /// other until it has got over it. So those are `cmd` alone, which is not for anything.
    private func wake(_ app: Int32, until limit: Limit, _ allow: () throws -> Phone.State) throws {
        guard !awake.contains(app) else { return }
        for _ in 1...3 {
            try play(until: limit) {
                _ = try allow()
                return Press.nothing.play
            }
            Thread.sleep(forTimeInterval: 0.4)
        }
        awake.insert(app)
    }

    func home(for request: Request) throws -> Answer {
        try inTurn(request, lasts: 0) { limit in
            try self.play(until: limit) {
                guard try !self.phone.isLocked() else { throw Refusal.locked }
                return { HandButton(0x0C, 0x40, 0.05, $0) }
            }
        }
    }

    func open(_ id: String, link: String?, for request: Request) throws -> Answer {
        // The app, and then the link: two things to wait for.
        try inTurn(request, lasts: link == nil ? 0 : Gestures.margin) { limit in
            try self.play(until: limit) {
                guard try !self.phone.isLocked() else { throw Refusal.locked }
                guard let link else { return { HandOpen(id, $0) } }
                return { HandOpenLink(link, id, { DispatchTime.now() < limit && !request.isAbandoned() }, $0) }
            }
        }
    }

    private func look(until limit: Limit) throws -> Phone.State {
        let state = try phone.state(until: limit)
        guard !state.isLocked else { throw Refusal.locked }
        return state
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

    /// `look`: ends if it must not be done, and otherwise says what to ask for. The one before may still be ending, if it took so long that nobody
    /// waited for it: it is tried again, and as anything can have changed meanwhile, it is looked at each time.
    private func play(until limit: Limit, _ look: () throws -> (@escaping HandReply) -> Void) throws {
        while true {
            let ask = try look()
            do {
                _ = try Reply(ask, read: { $0 as? Bool }).take(until: limit)
                return
            } catch let refusal as Refusal where refusal.message == Refusal.handsFull.message && DispatchTime.now() < limit {
                usleep(20_000)
            }
        }
    }
}
