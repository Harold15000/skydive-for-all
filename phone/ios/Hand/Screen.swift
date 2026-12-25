import UIKit

/// What there is on the screen.
extension Phone {
    /// What a touch there would reach, and what that is in, from the inside out.
    func lineage(at point: CGPoint, of state: State, until limit: Limit) throws -> [Element] {
        let app = state.front.process
        guard state.turn.screen.contains(point), let there = try hit(point, in: app, turned: state.turn, until: limit) else { return [] }
        var nodes = try ancestry(of: there, until: limit)
        let button = try pictured(at: point, not: nodes, in: app, turned: state.turn, until: limit) { other, known in
            try self.unlessFailed { try self.ancestry(of: other, before: known, until: limit) } ?? []
        }
        if let button { nodes = try ancestry(of: button.element, until: limit) }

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

    /// This and what it is in, from the inside out, and only what comes before one of those that are known. Without the window and the app, which are
    /// not things to touch.
    private func ancestry(of element: Any, before known: Set<String> = [], until limit: Limit) throws -> [HandNode] {
        var nodes: [HandNode] = []
        var next = element
        // No screen goes so deep: it is so that a broken one ends.
        while nodes.count < 60, !known.contains(HandElementKey(next)) {
            let (node, parent) = try describe(next).take(until: limit)
            if node.isWhole { break }
            nodes.append(node)
            guard let parent else { break }
            next = parent
        }
        return nodes
    }

    /// The button that is at a point where iOS says that there is something else. It is wrong at the picture of some of those that float over a page,
    /// as the ones of its bars, and at that of the icons of the home screen: it tells there of another one, or of what is behind. The finger does
    /// reach the one with the picture, and beside the picture iOS says so. So it is asked there too, and is wrong if what it said is not at the
    /// point, or if it is bigger and is also where iOS says that there is the button. Null if it is not.
    /// `ancestry`: that of something, before one of those that are known.
    private func pictured(at point: CGPoint, not said: [HandNode], in app: Int32, turned turn: Turn, until limit: Limit,
                          _ ancestry: (Any, Set<String>) throws -> [HandNode]) throws -> HandNode? {
        // A page is only one thing for what floats over it. What another app shows in this one is in a window of its own, and says where it is in it.
        let roles = said.map { Element($0).role }
        guard let other = roles.firstIndex(of: .document) ?? roles.firstIndex(where: \.isControl) ?? roles.indices.first,
              said[other].process == app || said[other].window == 0, said[other].frame.isSound else { return nil }
        let frame = said[other].frame
        let isElsewhere = !frame.forAFinger.contains(point)
        guard isElsewhere || frame.contains(point) else { return nil }
        var known = Set(said.map(\.key))
        // Out of the picture, that of an icon of the home screen too, which is one of the biggest.
        for step in [26.0, 44, 70] {
            for (right, down) in [(-step, 0), (step, 0), (0, -step), (0, step)] {
                let beside = CGPoint(x: point.x + right, y: point.y + down)
                guard isElsewhere || frame.contains(beside), turn.screen.contains(beside),
                      let there = try onTop([beside], in: app, turned: turn, until: limit).first, HandProcess(there) == app else { continue }
                let nodes = try ancestry(there, known)
                let place = nodes.firstIndex { Element($0).role.isControl }
                // Not a link: it can take several lines, and there is more in its frame than it. That of a button is all of it, also what a list or a
                // menu does not let be seen. Some of those that only hold others have no size.
                if let place, [.button, .tab].contains(Element(nodes[place]).role), nodes[place].frame.contains(point),
                   isElsewhere || nodes[place].frame.area < frame.area,
                   nodes[place...].allSatisfy({ $0.frame.contains(point) || !$0.frame.isSound }) {
                    return nodes[place]
                }
                // It is none of these, wherever else they are found.
                known.formUnion(nodes.prefix((place ?? nodes.count) + 1).map(\.key))
            }
        }
        return nil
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
        // Each one that is not where it seems costs several more questions, and there can be a lot of them behind something.
        let patience = min(limit, .now() + 0.3)
        for (place, frame) in zip(candidates, exact) {
            var element = tree.elements[place]
            if let frame {
                // It may have gone since the tree was asked for.
                guard let now = try unlessFailed({ try frame.take(until: limit) }) else { continue }
                element.frame = try windows.onScreen(HandRectangle(now["Frame"]), in: tree.window(of: place), until: limit) ?? .null
            }
            guard element.frame.isSound else { continue }
            for frame in element.places where screen.contains(frame.middle) {
                guard let there = try onTop([frame.middle], in: app, turned: state.turn, until: limit).first,
                      let nearest = try nearest(to: there, in: tree, until: limit) else { continue }
                if tree.control(of: nearest) != place {
                    guard [.button, .tab].contains(element.role), .now() < patience else { continue }
                    let said = tree.ancestry(of: nearest)
                    let button = try pictured(at: frame.middle, not: said, in: app, turned: state.turn, until: limit) { other, known in
                        guard let place = tree.place(of: HandElementKey(other)) else { return [] }
                        return Array(tree.ancestry(of: place).prefix { !known.contains($0.key) })
                    }
                    guard button?.key == tree.nodes[place].key else { continue }
                }
                element.frame = frame
                found.append(element)
                break
            }
        }
        return found
    }

    /// Where in the tree this is, or the nearest of what it is in.
    private func nearest(to there: Any, in tree: Tree, until limit: Limit) throws -> Int? {
        var next: Any? = there
        for _ in 0..<60 {
            guard let now = next else { return nil }
            // Almost always it is in the tree, and there is nothing else to ask.
            if let found = tree.place(of: HandElementKey(now)) { return found }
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
