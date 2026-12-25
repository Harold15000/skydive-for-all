import UIKit
import os

/// What the phone tells of itself: the app in front, how it is turned and what has the keyboard. It is asked each time, and nothing of it is
/// kept but the names of the apps and which field had the keyboard last.
final class Phone {
    /// Of the upright screen, in points.
    private let size: CGSize
    private let scale: Double
    /// SpringBoard, which knows what is in front.
    private let system = OSAllocatedUnfairLock(initialState: Int32(0))
    private let names = OSAllocatedUnfairLock(initialState: [String: String]())
    /// The keyboard that is on the screen, if it is known that it does not say who has it.
    private let secret = OSAllocatedUnfairLock(initialState: "")
    /// Who said last that it has the keyboard that is on the screen, and in which app. No password.
    let lastFocus = OSAllocatedUnfairLock<(app: Int32, focus: Focus)?>(uncheckedState: nil)
    /// How long a keyboard is given to say who has it, in seconds. One that has just come out takes a little.
    private static let patience = 0.5

    /// On the main thread.
    init() {
        size = UIScreen.main.fixedCoordinateSpace.bounds.size
        scale = UIScreen.main.nativeScale
        system.withLock { $0 = HandSystemProcess() }
        DispatchQueue.global().async { [names] in
            let found = Apps.all().map { ($0.id, $0.name) }
            names.withLock { $0 = Dictionary(found, uniquingKeysWith: { first, _ in first }) }
        }
    }

    struct State {
        let front: Front
        let turn: Turn
        let focus: Focus?
        let isLocked: Bool
    }

    struct Front {
        let process: Int32
        let id: String
        let name: String
    }

    func state(until limit: Limit) throws -> State {
        try insisting { try self.glance(until: limit) }
    }

    private func glance(until limit: Limit) throws -> State {
        let asked = Reply(HandTurn) { [size] in ($0 as? Int).map { Turn($0, of: size) } }
        let process = try front(until: limit)
        let id = Reply({ HandIdentifier(process, $0) }, read: { $0 as? String })
        let turn = try asked.take(until: limit)
        let isLocked = try isLocked()
        // What is behind a lock screen is not looked at.
        let inside = isLocked ? nil : try inside(process, turned: turn, until: limit)
        let name = try id.take(until: limit)
        return State(front: Front(process: process, id: name, name: names.withLock { $0[name] } ?? inside?.name ?? ""),
                     turn: turn, focus: inside?.focus, isLocked: isLocked)
    }

    func json(_ state: State) -> Json {
        let size = state.turn.size
        return .object([
            ("app", .object([("id", .text(state.front.id)), ("name", .text(state.front.name)), ("pid", .number(Double(state.front.process)))])),
            ("size", .list([.number(size.width), .number(size.height)])), ("scale", .number(scale)), ("turn", .number(Double(state.turn.number))),
            ("locked", .bool(state.isLocked)), ("focus", state.focus?.element.json ?? .null),
        ])
    }

    /// Whether the lock screen is there. If iOS does not say, it is not taken for one that is not.
    func isLocked() throws -> Bool {
        guard let isLocked = HandIsLocked() else { throw Refusal.failed("iOS does not say whether it is locked") }
        return isLocked.boolValue
    }

    // MARK: The app in front

    /// With a notice of the system over it, iOS says SpringBoard, which is also the home screen.
    private func front(until limit: Limit) throws -> Int32 {
        if let process = try frontAsToldBy(system.withLock { $0 }, until: limit) { return process }
        // SpringBoard has another process after it falls: it is looked for again.
        let found = try Reply(onMain: HandSystemProcess).take(until: limit)
        system.withLock { $0 = found }
        guard let process = try frontAsToldBy(found, until: limit) else { throw Refusal.failed("iOS does not say which app is in front") }
        return process
    }

    /// Null if that process is not SpringBoard any more.
    private func frontAsToldBy(_ system: Int32, until limit: Limit) throws -> Int32? {
        guard system != 0, let element = HandApplication(system) else { return nil }
        guard let found = try unlessFailed({ try self.fetch(element, ["FocusedApplications"]).take(until: limit) }) else { return nil }
        guard let first = (found["FocusedApplications"] as? [Any])?.first else { return system }
        let process = HandProcess(first)
        return process == 0 ? system : process
    }

    /// What the app says of itself. If it does not answer, it is not known whether a password has the keyboard, and that is not taken for nothing.
    private func inside(_ process: Int32, turned turn: Turn, until limit: Limit) throws -> (name: String, focus: Focus?) {
        guard let application = HandApplication(process) else { throw Refusal.failed("the app in front is not there any more") }
        let patience = DispatchTime.now() + Phone.patience
        while true {
            let found = try fetch(application, ["Label", "ResponderElement"]).take(until: limit)
            let name = Element.clean(found["Label"] as? String ?? "")
            switch try keyboard(in: process, heardBy: found["ResponderElement"], turned: turn, until: limit) {
            case .free:
                secret.withLock { $0 = "" }
                lastFocus.withLockUnchecked { $0 = nil }
                return (name, nil)
            case .of(let focus):
                secret.withLock { $0 = "" }
                lastFocus.withLockUnchecked { $0 = focus.element.isSecure ? nil : (process, focus) }
                return (name, focus)
            case .secret(let focus):
                // It is waited for only once, and not each time that this is asked.
                if secret.withLock({ $0 == focus.element.id }) || .now() > patience {
                    secret.withLock { $0 = focus.element.id }
                    return (name, focus)
                }
                usleep(20_000)
            }
        }
    }

    // MARK: Asking

    func fetch(_ element: Any, _ attributes: [String]) -> Reply<[String: Any]> {
        Reply({ HandFetch(element, attributes, $0) }, read: { $0 as? [String: Any] })
    }

    /// The element and what contains it.
    func describe(_ element: Any) -> Reply<(node: HandNode, parent: Any?)> {
        Reply({ HandDescribe(element, $0) }, read: { found in
            guard let both = found as? [Any], both.count == 2, let node = both[0] as? HandNode else { return nil }
            return (node, both[1] is NSNull ? nil : both[1])
        })
    }

    /// Does it again, from its beginning, while the phone says that it cannot, for a second at most. An app that is leaving does not answer any more,
    /// and for up to half a second iOS goes on saying that it is the one in front; one that has just been opened does not answer yet.
    func insisting<Value>(_ body: () throws -> Value) throws -> Value {
        let patience = DispatchTime.now() + 1
        while true {
            do { return try body() } catch let refusal as Refusal where refusal.status == 500 && .now() < patience { usleep(20_000) }
        }
    }

    /// Null if the phone says that it cannot, which is not the same as not answering: what was there may have just gone.
    func unlessFailed<Value>(_ body: () throws -> Value) throws -> Value? {
        do { return try body() } catch let refusal as Refusal where refusal.status == 500 { return nil }
    }
}

/// How the screen is turned.
struct Turn: Equatable {
    /// As `UIInterfaceOrientation`: 1 upright, 2 upside down, 3 and 4 on its side.
    let number: Int
    private let uprightSize: CGSize

    init(_ number: Int, of size: CGSize) {
        self.number = (1...4).contains(number) ? number : 1
        uprightSize = size
    }

    /// Of the screen as it is seen.
    var size: CGSize { number > 2 ? CGSize(width: uprightSize.height, height: uprightSize.width) : uprightSize }

    var screen: CGRect { CGRect(origin: .zero, size: size) }

    /// Where a point that is seen here is in the upright phone, which is what iOS wants for touching and for looking.
    func upright(_ p: CGPoint) -> CGPoint {
        let (w, h) = (uprightSize.width, uprightSize.height)
        switch number {
        case 2: return CGPoint(x: w - p.x, y: h - p.y)
        case 3: return CGPoint(x: w - p.y, y: p.x)
        case 4: return CGPoint(x: p.y, y: h - p.x)
        default: return p
        }
    }

    /// The other way round: where a point of the upright phone is seen.
    func seen(_ p: CGPoint) -> CGPoint {
        let (w, h) = (uprightSize.width, uprightSize.height)
        switch number {
        case 2: return CGPoint(x: w - p.x, y: h - p.y)
        case 3: return CGPoint(x: p.y, y: w - p.x)
        case 4: return CGPoint(x: h - p.y, y: p.x)
        default: return p
        }
    }
}
