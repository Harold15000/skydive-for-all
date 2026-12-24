import UIKit

/// What there is on the screen.
extension Phone {
    /// What a touch there would reach, and what that is in, from the inside out.
    func lineage(at point: CGPoint, of state: State, until limit: Limit) throws -> [Element] {
        guard state.turn.screen.contains(point), var next = try hit(point, of: state, until: limit) else { return [] }
        var nodes: [HandNode] = []
        // No screen goes so deep: it is so that a broken one ends.
        while nodes.count < 60 {
            let (node, parent) = try describe(next).take(until: limit)
            // The window and the app are not things to touch.
            if node.type == Element.Kind.window.number || node.type == Element.Kind.application.number { break }
            nodes.append(node)
            guard let parent else { break }
            next = parent
        }

        let inTabBar = nodes.contains { $0.type == Element.Kind.tabBar.number }
        var elements = nodes.map { Element($0, inTabBar: inTabBar) }
        try nameTheNameless(&elements, nodes, until: limit)
        // What is inside a field and is no control is what is written in it.
        if let field = elements.firstIndex(where: \.isField), !elements[..<field].contains(where: \.role.isControl) {
            elements.removeFirst(field)
        }
        // A view that only holds others and has no name tells nothing, unless it is what is touched.
        return Array(elements.enumerated().filter { $0.offset == 0 || !$0.element.isBare }.map(\.element).prefix(12))
    }

    /// The name of a row is in the texts that it has inside, and those are not all in the lineage of a point.
    private func nameTheNameless(_ elements: inout [Element], _ nodes: [HandNode], until limit: Limit) throws {
        guard let last = elements.lastIndex(where: \.isNameless) else { return }
        guard let tree = try unlessFailed({ try self.tree(of: nodes[last].element, until: limit) }) else { return }
        for place in elements.indices where elements[place].isNameless {
            if let other = tree.place(of: elements[place].id) { elements[place].label = tree.elements[other].label }
        }
    }

    /// What can be touched now and has this in its name: a touch in the middle of it reaches it. Each one after those that contain it.
    func controls(named name: String, of state: State, until limit: Limit) throws -> [Element] {
        guard let application = HandApplication(state.front.process) else { return [] }
        let tree = try tree(of: application, until: limit)
        let screen = state.turn.screen
        // In a page, what the tree says of where things are can be up to a bar of the screen wrong: it only serves to leave out what is far.
        let near = screen.insetBy(dx: -100, dy: -100)
        let candidates = tree.touchable.filter { place in
            let element = tree.elements[place]
            return element.isCalled(name) && element.frame.isSound && near.intersects(element.frame)
        }
        let exact = candidates.map { place -> Reply<[String: Any]>? in
            let element = tree.nodes[place].element
            return HandProcess(element) == state.front.process ? nil : fetch(element, ["Frame"])
        }

        var found: [Element] = []
        for (place, frame) in zip(candidates, exact) {
            var element = tree.elements[place]
            if let frame {
                // It may have gone since the tree was asked for.
                guard let now = try unlessFailed({ try frame.take(until: limit) }) else { continue }
                element.frame = HandRectangle(now["Frame"])
            }
            guard element.frame.isSound, screen.contains(element.frame.middle) else { continue }
            guard let there = try hit(element.frame.middle, of: state, until: limit) else { continue }
            if try isIn(there, place, of: tree, until: limit) { found.append(element) }
        }
        return found
    }

    /// Whether what is on top at a point is this one of the tree, or is inside it.
    private func isIn(_ there: Any, _ place: Int, of tree: Tree, until limit: Limit) throws -> Bool {
        var next: Any? = there
        for _ in 0..<60 {
            guard let now = next else { return false }
            // Almost always it is in the tree, and there is nothing else to ask.
            if let found = tree.place(of: HandElementKey(now)) { return tree.isIn(found, place) }
            guard let described = try unlessFailed({ try describe(now).take(until: limit) }) else { return false }
            next = described.parent
        }
        return false
    }

    private func tree(of element: Any, until limit: Limit) throws -> Tree {
        Tree(try Reply({ HandTree(element, $0) }, read: { $0 as? [HandNode] }).take(until: limit))
    }

    private func hit(_ point: CGPoint, of state: State, until limit: Limit) throws -> Any? {
        guard let application = HandApplication(state.front.process) else { return nil }
        let upright = state.turn.upright(point)
        return try Reply(onMain: { () throws -> Any? in
            var error: NSError?
            let found = HandHit(application, upright, &error)
            if found == nil, let error { throw error }
            return found
        }).take(until: limit)
    }
}
