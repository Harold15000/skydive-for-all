import XCTest

/// Something on the screen, as the computer hears of it.
struct Element {
    enum Role: String {
        case button = "Button", link = "Hyperlink", menuItem = "MenuItem", checkBox = "CheckBox", radio = "RadioButton", tab = "TabItem"
        case item = "ListItem", edit = "Edit", combo = "ComboBox", slider = "Slider", key = "Key", keyboard = "Keyboard", document = "Document"
        case list = "List", pane = "Pane", text = "Text", image = "Image", group = "Group"

        /// What a person touches for something to happen.
        var isControl: Bool {
            switch self {
            case .button, .link, .menuItem, .checkBox, .radio, .tab, .item, .edit, .combo, .slider: return true
            case .key, .keyboard, .document, .list, .pane, .text, .image, .group: return false
            }
        }
    }

    let id: String
    let role: Role
    var label: String
    /// In the points of the screen as it is turned.
    var frame: CGRect
    let isEnabled: Bool
    let isSelected: Bool
    /// It takes text.
    let isField: Bool
    let isSecure: Bool
    let takesLines: Bool
    /// What is written in it is looked for when Return is pressed.
    let searches: Bool
    /// The cursor is in it: what is typed goes there.
    let hasCursor: Bool

    init(_ node: HandNode, inTabBar: Bool = false) {
        let traits = Traits(rawValue: node.traits)
        let kind = Kind(rawValue: UInt(clamping: node.type)) ?? .any
        id = node.key
        isSecure = traits.contains(.secure) || kind == .secureTextField
        // Before the type: what takes text says so also where the type is of no use, as in a page or in a view made by an app.
        isField = isSecure || traits.contains(.takesText) || kind == .textField || kind == .searchField
        role = isField ? (kind == .comboBox ? .combo : .edit) : Element.role(kind, traits, inTabBar: inTabBar)
        label = isField ? Element.nameOfField(node) : Element.clean(node.label)
        frame = node.frame
        isEnabled = !traits.contains(.notEnabled)
        // A switch that is on says so in its value.
        isSelected = traits.contains(.selected) || ((role == .checkBox || role == .radio) && node.value == "1")
        takesLines = isField && !isSecure && (kind == .textView || traits.contains(.textArea))
        searches = isField && !isSecure && (kind == .searchField || traits.contains(.search))
        hasCursor = traits.contains(.cursor)
    }

    /// Whoever has a keyboard that does not say who has it: a password for all that is known.
    init(keyboard id: String, _ frame: CGRect) {
        (self.id, self.frame) = (id, frame)
        (role, label) = (.edit, "")
        (isEnabled, isSelected, isField, isSecure, takesLines, searches, hasCursor) = (true, false, true, true, false, false, true)
    }

    var json: Json {
        .object([("id", .text(id)), ("role", .text(role.rawValue)), ("label", .text(label)), ("frame", frame.json), ("enabled", .bool(isEnabled)),
                 ("selected", .bool(isSelected)), ("secure", .bool(isSecure)), ("lines", .bool(takesLines)), ("search", .bool(searches))])
    }

    /// Only holds others, and has no name.
    var isBare: Bool { role == .group && label.isEmpty }

    /// It can be touched, and does not say what it is. Of a field it is not looked for: what it has inside is what is written in it.
    var isNameless: Bool { role.isControl && !isField && label.isEmpty }

    /// It writes or erases a letter: the keyboard of the system, or the numbers that an app draws for a passcode.
    var writes: Bool { role == .key || role == .keyboard || (role.isControl && label.count == 1 && label.allSatisfy(\.isNumber)) }

    /// Where a touch in the middle may reach it. In a web page, the frame of a box holds its words too, and what is touched on them is not the box:
    /// that is at one of the two ends.
    var places: [CGRect] {
        guard role == .checkBox || role == .radio, frame.width > frame.height else { return [frame] }
        let end = CGRect(x: frame.minX, y: frame.minY, width: frame.height, height: frame.height)
        return [frame, end, end.offsetBy(dx: frame.width - frame.height, dy: 0)]
    }

    /// Without looking at capitals or accents. Everything is called "".
    func isCalled(_ name: String) -> Bool {
        name.isEmpty || label.range(of: name, options: [.caseInsensitive, .diacriticInsensitive]) != nil
    }

    typealias Kind = XCUIElement.ElementType

    private static func role(_ kind: Kind, _ traits: Traits, inTabBar: Bool) -> Role {
        // Some of the keyboard, such as the one of the capitals, say that they are buttons.
        if traits.contains(.key) { return .key }
        // Those of a web page say nothing else.
        if traits.contains(.radio) { return .radio }
        switch kind {
        case .button: return inTabBar || traits.contains(.tab) ? .tab : .button
        case .disclosureTriangle, .menuButton, .toolbarButton, .icon, .colorWell, .incrementArrow, .decrementArrow, .dockItem: return .button
        case .link: return .link
        case .menuItem, .menuBarItem: return .menuItem
        case .checkBox, .switch, .toggle: return .checkBox
        case .radioButton: return .radio
        case .tab: return .tab
        case .cell, .tableRow, .outlineRow: return .item
        case .popUpButton, .comboBox: return .combo
        case .slider, .pickerWheel, .stepper, .pageIndicator: return .slider
        case .key: return .key
        case .keyboard: return .keyboard
        case .webView: return .document
        case .table, .collectionView, .outline, .grid, .picker: return .list
        case .scrollView, .map: return .pane
        // A text view that does not take text only shows it.
        case .staticText, .textView: return .text
        case .image: return .image
        default:
            // Apps with views of their own often say only this.
            if traits.contains(.button) { return inTabBar || traits.contains(.tab) ? .tab : .button }
            if traits.contains(.link) { return .link }
            if traits.contains(.adjustable) { return .slider }
            if traits.contains(.text) { return .text }
            if traits.contains(.image) { return .image }
            return .group
        }
    }

    /// What a field is called, and never what is written in it: some give their text as their name.
    private static func nameOfField(_ node: HandNode) -> String {
        let (label, written, hint) = (clean(node.label), clean(node.value), clean(node.hint))
        // An empty one gives as its text what it shows while it is empty.
        if written.isEmpty || written == hint { return label.isEmpty ? hint : label }
        return [label, hint].first { !$0.isEmpty && !tells($0, written) } ?? ""
    }

    /// Whether a name brings what is written, whole or its beginning.
    private static func tells(_ name: String, _ written: String) -> Bool {
        if name == written || (name.count > 2 && written.hasPrefix(name)) { return true }
        guard let found = name.range(of: written) else { return false }
        // «S» is in «Search», and is not what is written in it: only whole words count.
        let isLetter = { (c: Character) in c.isLetter || c.isNumber }
        let before = found.lowerBound > name.startIndex && isLetter(name[name.index(before: found.lowerBound)])
        let after = found.upperBound < name.endIndex && isLetter(name[found.upperBound])
        return !before && !after
    }

    /// In one line, without the marks of direction that iOS puts around some texts, and not longer than a name can be.
    static func clean(_ text: String) -> String {
        let marks = CharacterSet(charactersIn: "\u{200e}\u{200f}\u{2068}\u{2069}\u{202a}\u{202c}\u{fffc}")
        let bare = String(String.UnicodeScalarView(text.unicodeScalars.filter { !marks.contains($0) }))
        let words = bare.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return words.count > 300 ? String(words.prefix(299)) + "…" : words
    }
}

extension Element.Kind {
    /// As the phone gives it.
    var number: Int { Int(rawValue) }
}

extension HandNode {
    /// The window or the app: they are not things to touch.
    var isWhole: Bool { type == Element.Kind.window.number || type == Element.Kind.application.number }
}

/// `UIAccessibilityTraits`, with those that Apple does not document. They tell more than the type, which is 0 for many views.
struct Traits: OptionSet {
    let rawValue: UInt64

    static let button = Traits(rawValue: 1 << 0)
    static let link = Traits(rawValue: 1 << 1)
    static let image = Traits(rawValue: 1 << 2)
    static let selected = Traits(rawValue: 1 << 3)
    static let key = Traits(rawValue: 1 << 5)
    static let text = Traits(rawValue: 1 << 6)
    static let notEnabled = Traits(rawValue: 1 << 8)
    static let search = Traits(rawValue: 1 << 10)
    static let adjustable = Traits(rawValue: 1 << 12)
    static let takesText = Traits(rawValue: 1 << 18)
    static let radio = Traits(rawValue: 1 << 20)
    static let cursor = Traits(rawValue: 1 << 21)
    static let secure = Traits(rawValue: 1 << 24)
    static let tab = Traits(rawValue: 1 << 28)
    static let textArea = Traits(rawValue: 1 << 47)
}

extension CGRect {
    var json: Json { .list([.number(minX), .number(minY), .number(width), .number(height)]) }

    var middle: CGPoint { CGPoint(x: midX, y: midY) }

    var area: Double { width * height }

    /// Where a touch can be for it: a small one takes those that fall around it, as if it had the 44 points that a finger needs.
    var forAFinger: CGRect { insetBy(dx: min(0, width - 44) / 2, dy: min(0, height - 44) / 2) }

    /// It is somewhere, and can be seen: what has no place comes with nothing in it, or without end.
    var isSound: Bool { [minX, minY, width, height].allSatisfy(\.isFinite) && width >= 1 && height >= 1 }

    /// The same one, 2 points more or less.
    func isAlmost(_ other: CGRect) -> Bool {
        abs(minX - other.minX) <= 2 && abs(minY - other.minY) <= 2 && abs(width - other.width) <= 2 && abs(height - other.height) <= 2
    }
}

/// What there has to be where a finger goes down, for it to do so.
enum There {
    /// It does not matter.
    case anything
    /// Nothing that does something when it is touched.
    case nothing
    case this(Expected)

    func isSo(_ lineage: [Element]) -> Bool {
        switch self {
        case .anything: return true
        case .nothing: return !lineage.contains { $0.role.isControl || $0.role == .key }
        // What it has inside and does something would be what is touched, and not it.
        case .this(let one): return lineage.firstIndex(where: one.isSame).map { There.nothing.isSo(Array(lineage[..<$0])) } ?? false
        }
    }
}

/// An element that the computer gives back, to be found again before touching it or writing in it.
struct Expected {
    private let id: String
    private let role: String
    private let label: String
    private let frame: CGRect

    init(_ json: Json, in place: String) throws {
        let names: Set = ["id", "role", "label", "frame", "enabled", "selected", "secure", "lines", "search"]
        let fields = try Fields(json, in: "\"\(place)\"", only: names)
        id = try fields.text("id")
        role = try fields.text("role")
        label = try fields.text("label")
        guard let sides = Fields.numbers(.list(try fields.list("frame")), 4) else { throw Refusal.badRequest("\"frame\" has to be [x, y, w, h]") }
        frame = CGRect(x: sides[0], y: sides[1], width: sides[2], height: sides[3])
        // They change while it is the same one, so that they are not compared.
        try ["enabled", "selected", "secure", "lines", "search"].forEach(fields.mustBeFlag)
    }

    /// It is called the same, and is the same one for the phone or has been drawn again in the same place by the same process. The id is not
    /// enough: a list that moves gives the one of a row that goes to another that comes.
    func isSame(as element: Element) -> Bool {
        guard element.role.rawValue == role else { return false }
        // The name of a field goes away while what is written in it begins as it does.
        if element.id == id { return element.label == label || (element.isField && (element.label.isEmpty || label.isEmpty)) }
        let process = { (id: String) in id.prefix { $0 != "." } }
        return element.label == label && element.frame.isAlmost(frame) && process(element.id) == process(id)
    }
}
