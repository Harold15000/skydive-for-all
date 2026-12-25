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
    /// The password that has the keyboard, if it is one.
    private let password = OSAllocatedUnfairLock<Password?>(initialState: nil)
    /// How long a keyboard is given to say who has it, in seconds. One that has just come out takes a little.
    private static let patience = 0.5
    /// How long the app behind is given to say what it is called, in seconds.
    private static let glimpse = 0.1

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
        let front: App
        /// The one that is seen too, behind the one in front.
        let under: App?
        let turn: Turn
        let focus: Focus?
        let isLocked: Bool
    }

    struct App: Equatable {
        let process: Int32
        let id: String
        let name: String

        /// Pages of any of them.
        static let any = App(process: 0, id: "*", name: "")

        var json: Json { .object([("id", .text(id)), ("name", .text(name)), ("pid", .number(Double(process)))]) }
    }

    func state(until limit: Limit) throws -> State {
        try insisting { try self.glance(until: limit) }
    }

    private func glance(until limit: Limit) throws -> State {
        let asked = Reply(HandTurn) { [size] in ($0 as? Int).map { Turn($0, of: size) } }
        let top = try top(until: limit)
        let id = identifier(of: top.process)
        let turn = try asked.take(until: limit)
        let isLocked = try isLocked()
        // What is behind a lock screen is not looked at.
        let inside = isLocked ? nil : try inside(top.process, turned: turn, until: limit)
        let front = app(top.process, try id.take(until: limit), calledByItself: inside?.name ?? "")
        return State(front: front, under: isLocked ? nil : try under(top, until: limit), turn: turn, focus: inside?.focus, isLocked: isLocked)
    }

    func json(_ state: State) -> Json {
        let size = state.turn.size
        return .object([
            ("app", state.front.json), ("under", state.under?.json ?? .null),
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

    /// What SpringBoard says that is on top of everything.
    private struct Top {
        let process: Int32
        /// The one that it takes the place of, while it does.
        let leaving: Int32?
        /// It is SpringBoard itself: the home screen, a notice of the system over an app or the apps switcher.
        let isOfTheSystem: Bool
        let isSwitching: Bool
    }

    private func top(until limit: Limit) throws -> Top {
        if let top = try topAsToldBy(system.withLock { $0 }, until: limit) { return top }
        // SpringBoard has another process after it falls: it is looked for again.
        let found = try Reply(onMain: HandSystemProcess).take(until: limit)
        system.withLock { $0 = found }
        guard let top = try topAsToldBy(found, until: limit) else { throw Refusal.failed("iOS does not say which app is in front") }
        return top
    }

    /// Null if that process is not SpringBoard any more.
    private func topAsToldBy(_ system: Int32, until limit: Limit) throws -> Top? {
        guard system != 0, let element = HandApplication(system) else { return nil }
        let asked = ["FocusedApplications", "IsAppSwitcherVisible"]
        guard let found = try unlessFailed({ try self.fetch(element, asked).take(until: limit) }) else { return nil }
        let all = (found["FocusedApplications"] as? [Any] ?? []).map(HandProcess).filter { $0 != 0 }
        let process = all.first ?? system
        return Top(process: process, leaving: all.first { $0 != process && $0 != system }, isOfTheSystem: process == system,
                   isSwitching: (found["IsAppSwitcherVisible"] as? NSNumber)?.boolValue ?? false)
    }

    /// What is seen besides what is in front: the app that gives its place to another, or the one behind a notice of the system. At the home
    /// screen, nothing.
    private func under(_ top: Top, until limit: Limit) throws -> App? {
        if top.isSwitching { return .any }
        if let leaving = top.leaving {
            return try unlessFailed { try identifier(of: leaving).take(until: limit) }.map { behind(leaving, $0, until: limit) }
        }
        guard top.isOfTheSystem, let system = HandApplication(top.process) else { return nil }
        let running = try fetch(system, ["RunningApplications"]).take(until: limit)["RunningApplications"] as? [Any] ?? []
        let asked = running.map(HandProcess).filter { $0 != top.process }.map { ($0, identifier(of: $0)) }
        // One that has just ended is not called anything.
        let all = try asked.compactMap { process, id in try unlessFailed { try id.take(until: limit) }.map { (process, $0) } }
        // The one that draws the keyboard is always on the screen.
        let seen = try Reply(onMain: { all.first { $0.1 != "com.apple.InputUI" && HandIsOnScreen($0.1) } }).take(until: limit)
        return seen.map { behind($0.0, $0.1, until: limit) }
    }

    /// It is not waited for much to know what it is called: behind a notice, it can have nothing to say.
    private func behind(_ process: Int32, _ id: String, until limit: Limit) -> App {
        let asked = names.withLock { $0[id] } == nil ? HandApplication(process).map { fetch($0, ["Label"]) } : nil
        let said = try? asked?.take(until: min(limit, .now() + Phone.glimpse))
        return app(process, id, calledByItself: Element.clean(said?["Label"] as? String ?? ""))
    }

    private func identifier(of process: Int32) -> Reply<String> {
        Reply({ HandIdentifier(process, $0) }, read: { $0 as? String })
    }

    private func app(_ process: Int32, _ id: String, calledByItself name: String) -> App {
        App(process: process, id: id, name: names.withLock { $0[id] } ?? name)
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
                password.withLock { $0 = nil }
                lastFocus.withLockUnchecked { $0 = nil }
                return (name, nil)
            case .of(let focus):
                secret.withLock { $0 = "" }
                let now = focus.element.isSecure ? Password(id: focus.element.id, frame: focus.element.frame, since: .now()) : nil
                password.withLock { last in
                    if let now, last?.id == now.id, last?.frame.isAlmost(now.frame) == true { return }
                    last = now
                }
                lastFocus.withLockUnchecked { $0 = now == nil ? (process, focus) : nil }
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

    // MARK: A password that moves

    private struct Password {
        let id: String
        /// Where iOS says that it is, and since when it says so.
        let frame: CGRect
        let since: DispatchTime
        /// It has been seen that it is there.
        var isThere = false
    }

    /// Whether the password that has the keyboard, if there is one, is where iOS says. While a page goes up to leave room for the keyboard, which takes
    /// some 0.4 seconds, iOS already says where each thing will be: only the picture tells that it goes on moving. `still`: for how many seconds it has
    /// been the same. In a page where something always moves, it is taken to be there after a while, or there would never be a picture.
    func passwordIsThere(still: Double) -> Bool {
        password.withLock { last in
            guard let it = last, !it.isThere else { return true }
            let passed = it.since.passed
            guard passed > 1.5 || (passed > 0.7 && still > 0.15) else { return false }
            last?.isThere = true
            return true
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

    /// Does it again, from its beginning, while the phone says that it cannot, for almost all the time that a question has. An app that is leaving
    /// does not answer any more, and iOS goes on saying that it is the one in front: for up to half a second, or more than one if it is busy. One
    /// that has just been opened does not answer yet.
    func insisting<Value>(_ body: () throws -> Value) throws -> Value {
        let patience = DispatchTime.now() + 1.8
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
