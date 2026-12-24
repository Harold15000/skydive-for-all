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
    let label: String
    /// In the points of the screen as it is turned.
    var frame: CGRect
    let isEnabled: Bool
    let isSelected: Bool
    let isSecure: Bool
    let takesLines: Bool

    init(_ node: HandNode, inTabBar: Bool = false) {
        let traits = Traits(rawValue: node.traits)
        id = node.key
        role = Element.role(of: node, traits, inTabBar: inTabBar)
        isSecure = traits.contains(.secure) || node.type == Kind.secureTextField.rawValue
        label = role == .edit || isSecure ? Element.nameOfField(node) : Element.clean(node.label)
        frame = node.frame
        isEnabled = !traits.contains(.notEnabled)
        isSelected = traits.contains(.selected)
        takesLines = role == .edit && !isSecure && (node.type == Kind.textView.rawValue || traits.contains(.textArea))
    }

    var json: Json {
        .object([("id", .text(id)), ("role", .text(role.rawValue)), ("label", .text(label)), ("frame", frame.json), ("enabled", .bool(isEnabled)),
                 ("selected", .bool(isSelected)), ("secure", .bool(isSecure)), ("lines", .bool(takesLines))])
    }

    typealias Kind = XCUIElement.ElementType

    private static func role(of node: HandNode, _ traits: Traits, inTabBar: Bool) -> Role {
        // Before the type: what takes text says so also where the type is of no use, as in a view made by an app.
        if traits.contains(.secure) || traits.contains(.takesText) { return node.type == Kind.comboBox.rawValue ? .combo : .edit }
        switch Kind(rawValue: UInt(clamping: node.type)) ?? .any {
        case .button: return inTabBar || traits.contains(.tab) ? .tab : .button
        case .disclosureTriangle, .menuButton, .toolbarButton, .icon, .colorWell, .incrementArrow, .decrementArrow, .dockItem: return .button
        case .link: return .link
        case .menuItem, .menuBarItem: return .menuItem
        case .checkBox, .switch, .toggle: return .checkBox
        case .radioButton: return .radio
        case .tab: return .tab
        case .cell, .tableRow, .outlineRow: return .item
        case .textField, .secureTextField, .searchField: return .edit
        // One that only shows its text has not the trait of those that take it.
        case .textView: return .text
        case .popUpButton, .comboBox: return .combo
        case .slider, .pickerWheel, .stepper, .pageIndicator: return .slider
        case .key: return .key
        case .keyboard: return .keyboard
        case .webView: return .document
        case .table, .collectionView, .outline, .grid, .picker: return .list
        case .scrollView, .map: return .pane
        case .staticText: return .text
        case .image: return .image
        default:
            // Apps with views of their own often say only this.
            if traits.contains(.button) { return inTabBar || traits.contains(.tab) ? .tab : .button }
            if traits.contains(.link) { return .link }
            if traits.contains(.adjustable) { return .slider }
            if traits.contains(.key) { return .key }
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
    static let adjustable = Traits(rawValue: 1 << 12)
    static let takesText = Traits(rawValue: 1 << 18)
    static let secure = Traits(rawValue: 1 << 24)
    static let tab = Traits(rawValue: 1 << 28)
    static let textArea = Traits(rawValue: 1 << 47)
}

extension CGRect {
    var json: Json { .list([.number(minX), .number(minY), .number(width), .number(height)]) }

    /// The same one, 2 points more or less.
    func isAlmost(_ other: CGRect) -> Bool {
        abs(minX - other.minX) <= 2 && abs(minY - other.minY) <= 2 && abs(width - other.width) <= 2 && abs(height - other.height) <= 2
    }
}

/// An element that the computer gives back, to be found again before touching it or writing in it.
struct Expected {
    private let id: String
    private let role: String
    private let label: String
    private let frame: CGRect

    init(_ json: Json, in place: String) throws {
        let fields = try Fields(json, in: "\"\(place)\"", only: ["id", "role", "label", "frame", "enabled", "selected", "secure", "lines"])
        id = try fields.text("id")
        role = try fields.text("role")
        label = try fields.text("label")
        guard let sides = Fields.numbers(.list(try fields.list("frame")), 4) else { throw Refusal.badRequest("\"frame\" has to be [x, y, w, h]") }
        frame = CGRect(x: sides[0], y: sides[1], width: sides[2], height: sides[3])
    }

    /// What is drawn again can get another id: then it is the one with the same role and label in the same place.
    func isSame(as element: Element) -> Bool {
        element.id == id || (element.role.rawValue == role && element.label == label && element.frame.isAlmost(frame))
    }
}
