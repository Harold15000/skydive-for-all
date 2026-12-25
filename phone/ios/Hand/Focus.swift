import UIKit

/// Who has the keyboard. It is where passwords are written, so what is not known is never taken for nothing.
extension Phone {
    struct Focus {
        let element: Element
        /// How the phone finds it again.
        let handle: Any
        /// What is written in it.
        let text: String
        /// Where the keyboard is on the screen, only for a password: `.null` if there is one and that is not known. Null also with one of metal.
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
        // A web page is drawn by a process that has no window, and what has the keyboard for it may not have it: the one that shows the page knows.
        if keyboard != nil, let over = try onTop([high], in: app, turned: turn, until: limit).first,
           let host = try outwards(from: over, until: limit, { $0.window == 0 ? nil : $0.process }) {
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
        if let focus = try fieldUnderAMenu(in: app, of: keyboard, at: frame, windows, until: limit) { return .of(focus) }
        let element = Element(keyboard: keyboard.key, frame.isNull ? turn.screen : frame)
        return .secret(Focus(element: element, handle: keyboard.element, text: "", keyboard: frame, process: keyboard.process))
    }

    /// What is selected of what is written in it, or where its cursor is. Null if the app does not tell.
    func selection(in focus: Focus, until limit: Limit) throws -> NSRange? {
        let found = try unlessFailed { try self.fetch(focus.handle, ["SelectedTextRange"]).take(until: limit) }
        return (found?["SelectedTextRange"] as? String).map(NSRangeFromString)
    }

    /// The field that had the keyboard a moment ago, if it still does. A menu that opens from what an app puts over the keyboard, such as the bar of a
    /// reminder, makes iOS say that nobody has it, until more than a second after the menu has gone. What is typed goes on going to the field: it
    /// says that the cursor is in it, and over its window there are only the keyboard and that menu. What takes the keyboard without saying so, as
    /// the code that an app asks for, either takes the cursor away from the field or comes in a window that covers it.
    private func fieldUnderAMenu(in app: Int32, of keyboard: HandNode, at frame: CGRect, _ windows: Windows, until limit: Limit) throws -> Focus? {
        guard let last = lastFocus.withLockUnchecked({ $0 }), last.app == app, !frame.isNull else { return nil }
        // It may not be there any more.
        let again = { try self.focus(last.focus.handle, of: last.focus.process, in: app, windows, until: limit) }
        guard let focus = try unlessFailed(again) ?? nil, focus.element.hasCursor, !focus.element.isSecure else { return nil }
        guard let window = try window(of: focus.handle, until: limit) else { return nil }
        let places = [0.2, 0.5, 0.8].map { CGPoint(x: frame.midX, y: frame.minY * $0) }
        let onTop = try onTop(places, in: app, turned: windows.turn, until: limit)
        let isAlone = try onTop.allSatisfy { one in
            try outwards(from: one, until: limit) { node in
                (node.window != 0 && [window, keyboard.window].contains(node.window)) || node.view == "_UIContextMenuContainerView" ? true : nil
            } ?? false
        }
        return isAlone && onTop.count == places.count ? focus : nil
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
            guard !frame.isNull, frame.height < screen.height else { break }
            (all, next) = (frame, parent)
        }
        let seen = all.intersection(screen)
        return seen.isSound ? seen : nil
    }

    /// The responder of a process can also be something that takes no text, such as a page or a list. It can be of another process that says nothing
    /// of itself, as at the home screen while an app opens: that is as if it was not told, and what is known then is whether there is a keyboard.
    private func focus(_ responder: Any?, of process: Int32, in app: Int32, _ windows: Windows, until limit: Limit) throws -> Focus? {
        guard let responder else { return nil }
        let ask = { try self.describe(responder).take(until: limit).node }
        guard let node = HandProcess(responder) == process ? try ask() : try unlessFailed(ask) else { return nil }
        var element = Element(node)
        var isPlaced = true
        if process != app {
            let place = try window(of: responder, until: limit).flatMap { try windows.onScreen(element.frame, in: $0, until: limit) }
            isPlaced = place != nil
            element.frame = place ?? element.frame
        }
        // A password that is not known where it is can be anywhere, and all of it has to be covered.
        if element.isSecure, !isPlaced || !element.frame.isSound { element.frame = windows.turn.screen }
        let text = node.value == node.hint ? "" : node.value
        // Only when it matters: an app with a long list takes 40 ms to say that it has no keyboard, and this is asked all the time.
        if element.isField, !element.isSecure { return Focus(element: element, handle: responder, text: text, keyboard: nil, process: process) }
        let keyboard = try activeKeyboard(of: process, until: limit)
        guard element.isField || keyboard != nil else { return nil }
        let frame = try keyboard.map { try place($0, in: app, windows, until: limit) }
        return Focus(element: element, handle: responder, text: text, keyboard: frame, process: process)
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

    /// Where something is on the screen, which another process can draw. `.null` if that is not known.
    private func place(_ node: HandNode, in app: Int32, _ windows: Windows, until limit: Limit) throws -> CGRect {
        let window = node.process == app || node.window == 0 ? nil : node.window
        return try windows.onScreen(node.frame, in: window, until: limit) ?? .null
    }

    /// What is in a web page does not say its window: what it is in does.
    private func window(of element: Any, until limit: Limit) throws -> UInt32? {
        try outwards(from: element, until: limit) { $0.window == 0 ? nil : $0.window }
    }

    /// What is found out from something, or from what it is in, or from what that is in.
    private func outwards<Found>(from element: Any, until limit: Limit, _ find: (HandNode) -> Found?) throws -> Found? {
        var next: Any? = element
        // No screen goes so deep: it is so that a broken one ends.
        for _ in 0..<60 {
            guard let now = next else { return nil }
            let (node, parent) = try describe(now).take(until: limit)
            if let found = find(node) { return found }
            next = parent
        }
        return nil
    }
}
