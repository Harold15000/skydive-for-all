import UIKit

/// What there is on the screen.
extension Phone {
    /// What a touch there would reach, and what that is in, from the inside out.
    func lineage(at point: CGPoint, of state: State, until limit: Limit) throws -> [Element] {
        let app = state.front.process
        guard state.turn.screen.contains(point), var next = try hit(point, in: app, turned: state.turn, until: limit) else { return [] }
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
        // All of them are in the same window, though what is in a web page does not say which one it is.
        if let outer = nodes.first(where: { $0.window != 0 }), outer.process != app {
            let windows = Windows(state.turn)
            for place in elements.indices {
                elements[place].frame = try windows.onScreen(elements[place].frame, in: outer.window, until: limit) ?? elements[place].frame
            }
        }
        nameTheSwitch(&elements)
        try nameTheNameless(&elements, nodes, in: app, until: limit)
        // What is inside a field and is no control is what is written in it.
        if let field = elements.firstIndex(where: \.isField), !elements[..<field].contains(where: \.role.isControl) {
            elements.removeFirst(field)
        }
        // A view that only holds others and has no name tells nothing, unless it is what is touched.
        return Array(elements.enumerated().filter { $0.offset == 0 || !$0.element.isBare }.map(\.element).prefix(12))
    }

    /// A row that is one with its switch: it is called as the row, as in a tree.
    private func nameTheSwitch(_ elements: inout [Element]) {
        for place in elements.indices where elements[place].role == .checkBox && elements[place].isNameless {
            guard let row = elements[(place + 1)...].first(where: \.role.isControl), row.role == .checkBox else { continue }
            elements[place].label = row.label
        }
    }

    /// The name of a row is in the texts that it has inside, and those are not all in the lineage of a point.
    private func nameTheNameless(_ elements: inout [Element], _ nodes: [HandNode], in app: Int32, until limit: Limit) throws {
        guard let last = elements.lastIndex(where: \.isNameless) else { return }
        guard let part = try unlessFailed({ try self.tree(of: nodes[last].element).take(until: limit) }) else { return }
        let tree = Tree([part], in: app)
        for place in elements.indices where elements[place].isNameless {
            if let other = tree.place(of: elements[place].id) { elements[place].label = tree.elements[other].label }
        }
    }

    /// What can be touched now and has this in its name: a touch in the middle of it is for it. Each one after those that contain it.
    /// `withHidden`: also what a finger does not reach, and all of it only where the tree says that it is.
    func controls(named name: String, withHidden: Bool, of state: State, until limit: Limit) throws -> [Element] {
        let app = state.front.process
        let tree = try everything(in: app, turned: state.turn, until: limit)
        let windows = Windows(state.turn)
        if withHidden {
            return try tree.touchable.filter { tree.elements[$0].isCalled(name) }.map { place in
                var element = tree.elements[place]
                let frame = try windows.onScreen(element.frame, in: tree.window(of: place), until: limit) ?? .null
                element.frame = frame.isSound ? frame : .zero
                return element
            }
        }
        let screen = state.turn.screen
        // In a page, what the tree says of where things are can be up to a bar of the screen wrong: it only serves to leave out what is far.
        let near = screen.insetBy(dx: -100, dy: -100)
        let candidates = try tree.touchable.filter { place in
            let element = tree.elements[place]
            guard element.isCalled(name), element.frame.isSound else { return false }
            return try windows.onScreen(element.frame, in: tree.window(of: place), until: limit).map(near.intersects) ?? false
        }
        let exact = candidates.map { place -> Reply<[String: Any]>? in
            let node = tree.nodes[place]
            return node.process == app ? nil : fetch(node.element, ["Frame"])
        }

        var found: [Element] = []
        for (place, frame) in zip(candidates, exact) {
            var element = tree.elements[place]
            if let frame {
                // It may have gone since the tree was asked for.
                guard let now = try unlessFailed({ try frame.take(until: limit) }) else { continue }
                element.frame = try windows.onScreen(HandRectangle(now["Frame"]), in: tree.window(of: place), until: limit) ?? .null
            }
            guard element.frame.isSound else { continue }
            for frame in element.places where screen.contains(frame.middle) {
                guard let there = try onTop([frame.middle], in: app, turned: state.turn, until: limit).first else { continue }
                guard try control(of: there, in: tree, until: limit) == place else { continue }
                element.frame = frame
                found.append(element)
                break
            }
        }
        return found
    }

    /// Which one of the tree does something when it is touched here, where this is what is on top.
    private func control(of there: Any, in tree: Tree, until limit: Limit) throws -> Int? {
        var next: Any? = there
        for _ in 0..<60 {
            guard let now = next else { return nil }
            // Almost always it is in the tree, and there is nothing else to ask.
            if let found = tree.place(of: HandElementKey(now)) { return tree.control(of: found) }
            guard let described = try unlessFailed({ try describe(now).take(until: limit) }) else { return nil }
            next = described.parent
        }
        return nil
    }

    /// All that is in an app. Of what other processes show in it, it tells little or nothing: the sheet to share can be one more empty view for it.
    /// So they are looked for from top to bottom of the screen, and asked too.
    private func everything(in app: Int32, turned turn: Turn, until limit: Limit) throws -> Tree {
        guard let application = HandApplication(app) else { return Tree([], in: app) }
        let own = try tree(of: application).take(until: limit)
        let points = [0.1, 0.3, 0.5, 0.7, 0.9].map { CGPoint(x: turn.size.width / 2, y: turn.size.height * $0) }
        let unknown = Set(try onTop(points, in: app, turned: turn, until: limit).map(HandProcess)).subtracting(own.map(\.process))
        let others = Tree.guests(in: app, own).union(unknown).compactMap(HandApplication).map(tree)
        return Tree([own] + (try others.compactMap { other in try unlessFailed { try other.take(until: limit) } }), in: app)
    }

    private func tree(of element: Any) -> Reply<[HandNode]> {
        Reply({ HandTree(element, $0) }, read: { $0 as? [HandNode] })
    }

    /// What is on top at those points, except where iOS does not say what there is.
    func onTop(_ points: [CGPoint], in app: Int32, turned turn: Turn, until limit: Limit) throws -> [Any] {
        try points.compactMap { point in try unlessFailed { try self.hit(point, in: app, turned: turn, until: limit) } ?? nil }
    }

    /// What is on top at a point of the screen as it is seen.
    private func hit(_ point: CGPoint, in app: Int32, turned turn: Turn, until limit: Limit) throws -> Any? {
        guard let application = HandApplication(app) else { return nil }
        let upright = turn.upright(point)
        return try Reply(onMain: { () throws -> Any? in
            var error: NSError?
            let found = HandHit(application, upright, &error)
            if found == nil, let error { throw error }
            return found
        }).take(until: limit)
    }
}
