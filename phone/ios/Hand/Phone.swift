import UIKit
import os

/// What the phone tells: the app in front, what has the keyboard and what there is on the screen. It keeps nothing of what it told.
final class Phone {
    /// Of the upright screen, in points.
    private let size: CGSize
    private let scale: Double
    private let system = OSAllocatedUnfairLock(initialState: Int32(0))
    private let names = OSAllocatedUnfairLock(initialState: [String: String]())

    /// On the main thread.
    init() {
        size = UIScreen.main.fixedCoordinateSpace.bounds.size
        scale = UIScreen.main.nativeScale
        system.withLock { $0 = HandSystemProcess() }
    }

    // MARK: How it is now

    struct Front {
        let process: Int32
        let id: String
        let name: String
    }

    /// What has the keyboard.
    struct Focus {
        let element: Element
        /// To ask the phone for it again.
        let handle: Any
        /// What is written in it, and what it shows while it is empty.
        let text: String
        /// The keyboard on the screen, if there is one: with one of metal, there is none.
        let keyboard: Any?
    }

    struct State {
        let front: Front
        let turn: Turn
        let focus: Focus?
        let isLocked: Bool
    }

    func state(until limit: Limit) throws -> State {
        let turn = askTurn()
        let front = try front(until: limit)
        let focus = try focus(of: front.process, until: limit)
        return State(front: front, turn: try turn.take(until: limit), focus: focus, isLocked: isLocked)
    }

    var isLocked: Bool { false }

    func turn(until limit: Limit) throws -> Turn { try askTurn().take(until: limit) }

    private func askTurn() -> Reply<Turn> {
        let size = size
        return Reply(HandTurn) { ($0 as? Int).map { Turn($0, of: size) } }
    }

    func json(_ state: State) -> Json {
        let size = state.turn.size
        return .object([
            ("app", .object([("id", .text(state.front.id)), ("name", .text(state.front.name)), ("pid", .number(Double(state.front.process)))])),
            ("size", .list([.number(size.width), .number(size.height)])), ("scale", .number(scale)), ("turn", .number(Double(state.turn.number))),
            ("locked", .bool(state.isLocked)), ("focus", state.focus?.element.json ?? .null),
        ])
    }

    /// The app in front. With a notice of the system over it, iOS says SpringBoard, which is also the home screen.
    private func front(until limit: Limit) throws -> Front {
        var process = try focusedApplication(until: limit)
        if process == nil {
            // SpringBoard has another process after it falls: it is looked for again.
            let found = try Reply(onMain: HandSystemProcess).take(until: limit)
            system.withLock { $0 = found }
            process = try focusedApplication(until: limit) ?? found
        }
        guard let process, process != 0 else { throw Refusal.failed("no app is in front") }
        let id = try Reply({ HandIdentifier(process, $0) }, read: { $0 as? String }).take(until: limit)
        return Front(process: process, id: id, name: name(of: id))
    }

    private func focusedApplication(until limit: Limit) throws -> Int32? {
        let process = system.withLock { $0 }
        guard process != 0, let element = HandApplication(process) else { return nil }
        do {
            let found = try fetch(element, ["FocusedApplications"], until: limit)
            guard let first = (found["FocusedApplications"] as? [Any])?.first else { return process }
            return HandProcess(first)
        } catch let refusal as Refusal where refusal.status == 500 {
            return nil
        }
    }

    private func name(of id: String) -> String {
        if let name = names.withLock({ $0[id] }) { return name }
        let name = HandApp(id)?["name"] as? String ?? ""
        names.withLock { $0[id] = name }
        return name
    }

    // MARK: Asking

    private func fetch(_ element: Any, _ attributes: [String], until limit: Limit) throws -> [String: Any] {
        try Reply({ HandFetch(element, attributes, $0) }, read: { $0 as? [String: Any] }).take(until: limit)
    }

    private func describe(_ element: Any, until limit: Limit) throws -> (node: HandNode, parent: Any?) {
        try Reply({ HandDescribe(element, $0) }, read: { found -> (HandNode, Any?)? in
            guard let both = found as? [Any], both.count == 2, let node = both[0] as? HandNode else { return nil }
            return (node, both[1] is NSNull ? nil : both[1])
        }).take(until: limit)
    }

    private func focus(of process: Int32, until limit: Limit) throws -> Focus? {
        guard let application = HandApplication(process) else { return nil }
        let found = try fetch(application, ["ResponderElement", "ActiveKeyboard"], until: limit)
        guard let responder = found["ResponderElement"] else { return nil }
        let node = try describe(responder, until: limit).node
        let element = Element(node), keyboard = found["ActiveKeyboard"]
        // Something that takes no text can also be the first to hear of what is pressed, such as a page or a list.
        guard element.role == .edit || element.role == .combo || keyboard != nil else { return nil }
        return Focus(element: element, handle: responder, text: node.value == node.hint ? "" : node.value, keyboard: keyboard)
    }

    // MARK: What there is at a point

    /// What a touch there would reach, and what that is in, from the inside out.
    func lineage(at point: CGPoint, of state: State, until limit: Limit) throws -> [Element] {
        guard let application = HandApplication(state.front.process) else { return [] }
        let upright = state.turn.upright(point)
        let first = try Reply(onMain: { () throws -> Any? in
            var error: NSError?
            let found = HandHit(application, upright, &error)
            if found == nil, let error { throw error }
            return found
        }).take(until: limit)

        var nodes: [HandNode] = []
        var next = first
        // No screen goes so deep: it is so that a broken one ends.
        while let now = next, nodes.count < 60 {
            let (node, parent) = try describe(now, until: limit)
            // The window and the app are not things to touch.
            if node.type == Element.Kind.window.rawValue || node.type == Element.Kind.application.rawValue { break }
            nodes.append(node)
            next = parent
        }
        return Phone.elements(nodes)
    }

    private static func elements(_ nodes: [HandNode]) -> [Element] {
        let inTabBar = nodes.contains { $0.type == Element.Kind.tabBar.rawValue }
        var elements = nodes.map { Element($0, inTabBar: inTabBar) }
        // What is inside a field and is no button is what is written in it.
        if let field = elements.firstIndex(where: { $0.role == .edit }), !elements[..<field].contains(where: \.role.isControl) {
            elements.removeFirst(field)
        }
        // A view that only holds others and has no name tells nothing, unless it is what is touched.
        return Array(elements.enumerated().filter { $0.offset == 0 || $0.element.role != .group || !$0.element.label.isEmpty }.map(\.element).prefix(12))
    }

    // MARK: The picture

    func picture(quality: Double, until limit: Limit) throws -> Data {
        try Reply({ HandPicture(quality, $0) }, read: { $0 as? Data }).take(until: limit)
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
