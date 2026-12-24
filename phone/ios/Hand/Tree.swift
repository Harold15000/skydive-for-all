/// Some of what is on the screen, with what each thing is in.
struct Tree {
    /// Each one after those that contain it.
    private(set) var elements: [Element] = []
    let nodes: [HandNode]
    private let places: [String: Int]
    private var around: [Around] = []
    /// Rows with a switch that say that they are the switch.
    private var disguised: Set<Int> = []

    private struct Around {
        var isTabBar = false
        var isKeyboard = false
        /// The nearest one that can be touched.
        var control: Int?
    }

    init(_ nodes: [HandNode]) {
        self.nodes = nodes
        places = Dictionary(nodes.enumerated().map { ($0.element.key, $0.offset) }, uniquingKeysWith: { first, _ in first })
        for (place, node) in nodes.enumerated() {
            var mine = Around()
            if node.parent >= 0, node.parent < place {
                mine = around[node.parent]
                let role = elements[node.parent].role
                if role == .keyboard || role == .key { mine.isKeyboard = true }
                if role.isControl { mine.control = node.parent }
                if nodes[node.parent].type == Element.Kind.tabBar.number { mine.isTabBar = true }
            }
            around.append(mine)
            elements.append(Element(node, inTabBar: mine.isTabBar))
        }
        nameTheSwitches()
        nameTheNameless()
    }

    /// A row with a switch often comes as two, one in the other: the whole row, with the name, which does nothing when it is touched in the
    /// middle, and the switch, without one. For a person they are one thing, called as the first and touched in the second.
    private mutating func nameTheSwitches() {
        for place in elements.indices where elements[place].role == .checkBox && elements[place].isNameless {
            guard let row = around[place].control, elements[row].role == .checkBox, !elements[row].label.isEmpty else { continue }
            elements[place].label = elements[row].label
            disguised.insert(row)
        }
    }

    /// Rows and some buttons have no name of their own: they are called as what is written in them, and if nothing is, as their pictures.
    /// Not as what is in another control that they have inside.
    private mutating func nameTheNameless() {
        var inside: [Int: [Element]] = [:]
        for (place, element) in elements.enumerated() where !element.role.isControl && !element.label.isEmpty {
            if let control = around[place].control, elements[control].isNameless { inside[control, default: []].append(element) }
        }
        for (control, named) in inside {
            let texts = named.filter { $0.role == .text }
            var names: [String] = []
            for name in (texts.isEmpty ? named : texts).map(\.label) where names.last != name { names.append(name) }
            elements[control].label = Element.clean(names.joined(separator: ", "))
        }
    }

    /// Where the ones that a person could touch are, on the screen or not. Without the keys of the keyboard.
    var touchable: [Int] {
        elements.indices.filter { elements[$0].role.isControl && !around[$0].isKeyboard && !disguised.contains($0) }
    }

    func place(of id: String) -> Int? { places[id] }

    /// Whether it is that one, or is inside it.
    func isIn(_ place: Int, _ other: Int) -> Bool {
        var now = place
        while now > other { now = nodes[now].parent }
        return now == other
    }
}
