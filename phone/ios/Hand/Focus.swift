import UIKit

/// Who has the keyboard. It is where passwords are written, so what is not known is never taken for nothing.
extension Phone {
    struct Focus {
        let element: Element
        /// What is written in it.
        let text: String
        /// Where the keyboard is on the screen, only for a password. Null also with one of metal.
        let keyboard: CGRect?
        /// The process that knows of it, which is not that of the element if it is in a web page.
        let process: Int32
    }

    enum Keyboard {
        /// Nothing has it.
        case free
        case of(Focus)
        /// There is one on the screen and the phone does not say who has it, as with the code of Screen Time.
        case secret(Focus)
    }

    /// `responder`: what hears first of what is pressed, as the app tells it.
    func keyboard(in app: Int32, heardBy responder: Any?, turned turn: Turn, until limit: Limit) throws -> Keyboard {
        let windows = Windows(turn)
        if let focus = try focus(responder, of: app, in: app, windows, until: limit) { return .of(focus) }

        // The app does not tell what others that show something in it have: they are on top where a keyboard comes out, or higher.
        let (low, high) = (CGPoint(x: turn.size.width / 2, y: turn.size.height * 0.85), CGPoint(x: turn.size.width / 2, y: turn.size.height * 0.25))
        var others: [Int32] = []
        let keyboard: HandNode?
        if let onTop = try onTop([low], in: app, turned: turn, until: limit).first {
            let (node, parent) = try describe(onTop).take(until: limit)
            keyboard = try self.keyboard(around: node, in: parent, until: limit)
            if node.window != 0 { others.append(node.process) }
        } else {
            // While a keyboard goes away iOS does not find what is there. The app knows of it too, but it can take 40 ms to say that there is none.
            keyboard = try activeKeyboard(of: app, until: limit)
        }
        if keyboard != nil, let over = try onTop([high], in: app, turned: turn, until: limit).first, let host = try host(of: over, until: limit) {
            others.append(host)
        }
        for process in others where process != app {
            guard let other = HandApplication(process) else { continue }
            // Some of them do not know of keyboards.
            let found = try unlessFailed { try self.fetch(other, ["ResponderElement"]).take(until: limit) }
            if let focus = try focus(found?["ResponderElement"], of: process, in: app, windows, until: limit) { return .of(focus) }
        }

        guard let keyboard else { return .free }
        let frame = try place(keyboard, in: app, windows, until: limit)
        return .secret(Focus(element: Element(keyboard: keyboard.key, frame), text: "", keyboard: frame, process: keyboard.process))
    }

    /// All that comes out with the keyboard and covers what was there: also the words that it proposes, and what an app puts over it. Null if there
    /// is none on the screen, as with one of metal.
    func whatTheKeyboardTakes(in state: State, until limit: Limit) throws -> CGRect? {
        guard let focus = state.focus, let application = HandApplication(focus.process) else { return nil }
        var next = try fetch(application, ["ActiveKeyboard"]).take(until: limit)["ActiveKeyboard"]
        let (screen, windows) = (state.turn.screen, Windows(state.turn))
        var all = CGRect.null
        // What it is in is as big as all of it, and what that is in, as the screen.
        for _ in 0..<8 {
            guard let now = next else { break }
            let (node, parent) = try describe(now).take(until: limit)
            let frame = try place(node, in: state.front.process, windows, until: limit)
            guard frame.height < screen.height else { break }
            (all, next) = (frame, parent)
        }
        let seen = all.intersection(screen)
        return seen.isSound ? seen : nil
    }

    /// The responder of a process can also be something that takes no text, such as a page or a list. It can be of another process that says nothing
    /// of itself, as at the home screen while an app opens: that is as if it was not told, and what is known then is whether there is a keyboard.
    private func focus(_ responder: Any?, of process: Int32, in app: Int32, _ windows: Windows, until limit: Limit) throws -> Focus? {
        guard let responder else { return nil }
        let ask = { try self.describe(responder).take(until: limit) }
        guard let (node, parent) = HandProcess(responder) == process ? try ask() : try unlessFailed(ask) else { return nil }
        var element = Element(node)
        if process != app {
            let window = try window(of: node, in: parent, until: limit)
            element.frame = try windows.onScreen(element.frame, in: window, until: limit) ?? element.frame
        }
        let text = node.value == node.hint ? "" : node.value
        // Only when it matters: an app with a long list takes 40 ms to say that it has no keyboard, and this is asked all the time.
        if element.isField, !element.isSecure { return Focus(element: element, text: text, keyboard: nil, process: process) }
        let keyboard = try activeKeyboard(of: process, until: limit)
        guard element.isField || keyboard != nil else { return nil }
        return Focus(element: element, text: text, keyboard: try keyboard.map { try place($0, in: app, windows, until: limit) }, process: process)
    }

    private func activeKeyboard(of process: Int32, until limit: Limit) throws -> HandNode? {
        guard let application = HandApplication(process) else { return nil }
        return try fetch(application, ["ActiveKeyboard"]).take(until: limit)["ActiveKeyboard"].map { try describe($0).take(until: limit).node }
    }

    /// The keyboard of the system that something is part of. An app can draw keys of its own, and those are in none.
    private func keyboard(around node: HandNode, in parent: Any?, until limit: Limit) throws -> HandNode? {
        var (node, next) = (node, parent)
        for _ in 0..<8 {
            let element = Element(node)
            if element.role == .keyboard { return node }
            guard element.role == .key || element.isBare, let outer = next else { return nil }
            (node, next) = try describe(outer).take(until: limit)
        }
        return nil
    }

    /// The process in whose window something is. A web page is drawn by one that has none, and what has the keyboard for it may not have it: the
    /// one that shows the page knows.
    private func host(of element: Any, until limit: Limit) throws -> Int32? {
        var next: Any? = element
        for _ in 0..<60 {
            guard let now = next else { return nil }
            let (node, parent) = try describe(now).take(until: limit)
            if node.window != 0 { return node.process }
            next = parent
        }
        return nil
    }

    /// Where something is on the screen, which another process can draw.
    private func place(_ node: HandNode, in app: Int32, _ windows: Windows, until limit: Limit) throws -> CGRect {
        let window = node.process == app || node.window == 0 ? nil : node.window
        return try windows.onScreen(node.frame, in: window, until: limit) ?? node.frame
    }

    /// What is in a web page does not say its window: what it is in does.
    private func window(of node: HandNode, in parent: Any?, until limit: Limit) throws -> UInt32? {
        var (node, next) = (node, parent)
        for _ in 0..<60 {
            if node.window != 0 { return node.window }
            guard let outer = next else { return nil }
            (node, next) = try describe(outer).take(until: limit)
        }
        return nil
    }
}
