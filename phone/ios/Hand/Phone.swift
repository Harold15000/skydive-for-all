import UIKit
import os

/// What the phone tells of itself: the app in front, how it is turned and what has the keyboard. It is asked each time, and nothing of it is
/// kept but the names of the apps.
final class Phone {
    /// Of the upright screen, in points.
    private let size: CGSize
    private let scale: Double
    /// SpringBoard, which knows what is in front.
    private let system = OSAllocatedUnfairLock(initialState: Int32(0))
    private let names = OSAllocatedUnfairLock(initialState: [String: String]())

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

    /// What has the keyboard.
    struct Focus {
        let element: Element
        /// What is written in it.
        let text: String
        /// Where the keyboard is on the screen, only for a password. Null also with one of metal.
        let keyboard: CGRect?
    }

    func state(until limit: Limit) throws -> State {
        let turn = Reply(HandTurn) { [size] in ($0 as? Int).map { Turn($0, of: size) } }
        let process = try front(until: limit)
        let id = Reply({ HandIdentifier(process, $0) }, read: { $0 as? String })
        let isLocked = HandIsLocked()
        // What is behind a lock screen is not looked at.
        let inside = isLocked ? nil : try inside(process, until: limit)
        let name = try id.take(until: limit)
        return State(front: Front(process: process, id: name, name: names.withLock { $0[name] } ?? inside?.name ?? ""),
                     turn: try turn.take(until: limit), focus: inside?.focus, isLocked: isLocked)
    }

    func json(_ state: State) -> Json {
        let size = state.turn.size
        return .object([
            ("app", .object([("id", .text(state.front.id)), ("name", .text(state.front.name)), ("pid", .number(Double(state.front.process)))])),
            ("size", .list([.number(size.width), .number(size.height)])), ("scale", .number(scale)), ("turn", .number(Double(state.turn.number))),
            ("locked", .bool(state.isLocked)), ("focus", state.focus?.element.json ?? .null),
        ])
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

    /// What the app says of itself. Null for one that has just been opened, which does not answer yet: it has neither name nor keyboard.
    private func inside(_ process: Int32, until limit: Limit) throws -> (name: String, focus: Focus?)? {
        guard let application = HandApplication(process) else { return nil }
        var tries = 3
        while true {
            tries -= 1
            guard let found = try unlessFailed({ try self.fetch(application, ["Label", "ResponderElement"]).take(until: limit) }) else { return nil }
            do {
                return (Element.clean(found["Label"] as? String ?? ""), try focus(found["ResponderElement"], in: application, until: limit))
            } catch let refusal as Refusal where refusal.status == 500 && tries > 0 {
                // What had the keyboard has just gone: something else may have it, and it may be a password. It is never taken for nothing.
            }
        }
    }

    /// `responder`: what hears first of what is pressed. It can also be something that takes no text, such as a page or a list.
    private func focus(_ responder: Any?, in application: Any, until limit: Limit) throws -> Focus? {
        guard let responder else { return nil }
        let node = try describe(responder).take(until: limit).node
        let element = Element(node)
        let text = node.value == node.hint ? "" : node.value
        // Only when it matters: an app with a long list takes 40 ms to say that it has no keyboard, and this is asked all the time.
        if element.isField, !element.isSecure { return Focus(element: element, text: text, keyboard: nil) }
        let keyboard = try fetch(application, ["ActiveKeyboard"]).take(until: limit)["ActiveKeyboard"]
        guard element.isField || keyboard != nil else { return nil }
        return Focus(element: element, text: text, keyboard: try keyboard.map { HandRectangle(try fetch($0, ["Frame"]).take(until: limit)["Frame"]) })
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

    /// Whether a point is on the screen, its edges too.
    func holds(_ p: CGPoint) -> Bool { (0...size.width).contains(p.x) && (0...size.height).contains(p.y) }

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
}
