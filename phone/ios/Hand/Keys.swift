import XCTest

/// A key, as iOS wants it: some only work as text, and others only as keys.
enum Press {
    case text(String)
    case key(String, modifiers: UInt)

    init(_ name: String, _ modifiers: [String]) throws {
        var held: XCUIElement.KeyModifierFlags = []
        for modifier in modifiers {
            guard let one = Press.modifiers[modifier] else { throw Refusal.badKey }
            held.insert(one)
        }
        guard let key = Press.named[name] ?? (name.count == 1 && !Press.isHidden(name) ? name : nil) else { throw Refusal.badKey }
        self = held.isEmpty && !Press.onlyKeys.contains(name) ? .text(key) : .key(key, modifiers: held.rawValue)
    }

    func play(_ reply: @escaping HandReply) {
        switch self {
        case .text(let text): HandType(text, reply)
        case .key(let key, let modifiers): HandKey(key, modifiers, reply)
        }
    }

    /// Whether a text brings something that is not to be read, such as the arrows of Apple, which are letters that nobody sees.
    static func isHidden(_ text: String) -> Bool {
        text.unicodeScalars.contains { ($0.value < 0x20 && $0 != "\n" && $0 != "\t") || $0.value == 0x7f || (0xF700...0xF8FF).contains($0.value) }
    }

    private static let modifiers: [String: XCUIElement.KeyModifierFlags] = [
        "cmd": .command, "shift": .shift, "option": .option, "control": .control,
    ]

    private static let named: [String: String] = [
        "return": "\n", "tab": "\t", "space": " ", "backspace": XCUIKeyboardKey.delete.rawValue, "delete": XCUIKeyboardKey.forwardDelete.rawValue,
        "escape": XCUIKeyboardKey.escape.rawValue, "left": XCUIKeyboardKey.leftArrow.rawValue, "right": XCUIKeyboardKey.rightArrow.rawValue,
        "up": XCUIKeyboardKey.upArrow.rawValue, "down": XCUIKeyboardKey.downArrow.rawValue,
    ]

    /// As text they do nothing.
    private static let onlyKeys: Set<String> = ["delete", "escape", "left", "right", "up", "down"]
}
