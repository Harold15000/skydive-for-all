/// Some of what is on the screen, with what each thing is in.
struct Tree {
    /// Each one after those that contain it.
    private(set) var elements: [Element] = []
    private(set) var nodes: [HandNode] = []
    private var places: [String: Int] = [:]
    private var around: [Around] = []
    /// Rows with a switch that say that they are the switch.
    private var disguised: Set<Int> = []

    private struct Around {
        /// The one it is in.
        var parent: Int?
        var isTabBar = false
        var isKeyboard = false
        /// The nearest one that can be touched.
        var control: Int?
        /// The one it is in, if another process draws it: its frames are not those of the screen.
        var window: UInt32?
    }

    /// `parts`: what an app says of itself, and then what others say that show something in it. What comes in two of them is there once.
    init(_ parts: [[HandNode]], in app: Int32) {
        for part in parts {
            let known = places
            var here: [Int] = []
            for node in part {
                if let place = known[node.key] {
                    here.append(place)
                } else {
                    here.append(nodes.count)
                    add(node, in: here.indices.contains(node.parent) ? here[node.parent] : -1, of: app)
                }
            }
        }
        nameTheSwitches()
        nameTheNameless()
    }

    private mutating func add(_ node: HandNode, in parent: Int, of app: Int32) {
        var mine = Around()
        if parent >= 0 {
            mine = around[parent]
            mine.parent = parent
            let role = elements[parent].role
            if role == .keyboard || role == .key || Tree.wordsOfTheKeyboard.contains(nodes[parent].mark) { mine.isKeyboard = true }
            if role.isControl { mine.control = parent }
            if nodes[parent].type == Element.Kind.tabBar.number { mine.isTabBar = true }
        }
        if node.window != (parent >= 0 ? nodes[parent].window : 0) { mine.window = node.process == app ? nil : node.window }
        if places[node.key] == nil { places[node.key] = nodes.count }
        nodes.append(node)
        around.append(mine)
        elements.append(Element(node, inTabBar: mine.isTabBar))
    }

    /// The processes that show something in an app in windows of their own.
    static func guests(in app: Int32, _ nodes: [HandNode]) -> Set<Int32> {
        Set(nodes.filter { $0.process != app && $0.parent >= 0 && $0.window != nodes[$0.parent].window }.map(\.process))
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

    /// The bar with the words that the keyboard proposes. They are buttons, and could be taken for one of the app that is called the same. In an app
    /// that has just been started iOS calls it as the second.
    private static let wordsOfTheKeyboard: Set = ["inputAssistantView", "SystemInputAssistantView"]

    /// Where the ones that a person could touch are, on the screen or not. Without what is of the keyboard.
    var touchable: [Int] {
        elements.indices.filter { elements[$0].role.isControl && !around[$0].isKeyboard && !disguised.contains($0) }
    }

    func place(of id: String) -> Int? { places[id] }

    /// The window that it is in, if another process draws it.
    func window(of place: Int) -> UInt32? { around[place].window }

    /// This and what it is in, from the inside out. Without the window and the app, which are not things to touch.
    func ancestry(of place: Int) -> [HandNode] {
        sequence(first: place, next: { around[$0].parent }).lazy.map { nodes[$0] }.prefix { !$0.isWhole }.map { $0 }
    }

    /// What does something when this is touched: it, or the nearest one that it is in.
    func control(of place: Int) -> Int? { elements[place].role.isControl ? place : around[place].control }
}
