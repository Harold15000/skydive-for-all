import XCTest

/// A key, as iOS wants it: some only work as text, others only as keys, and one only as that of a keyboard of metal.
enum Press {
    case text(String)
    case key(String, modifiers: UInt)
    case metal(usage: UInt32)

    /// `cmd` alone.
    static let nothing = Press.key("", modifiers: cmd)
    private static let cmd = XCUIElement.KeyModifierFlags.command.rawValue

    init(_ name: String, _ modifiers: [String]) throws {
        var held: XCUIElement.KeyModifierFlags = []
        for modifier in modifiers {
            guard let one = Press.modifiers[modifier] else { throw Refusal.badKey }
            held.insert(one)
        }
        // With another one held, those that erase do nothing: it is better to know it than to believe that something was erased.
        guard held.isEmpty || !Press.erasers.contains(name) else { throw Refusal.badKey }
        if name == "delete" {
            self = .metal(usage: 0x4C)
        } else {
            guard let key = Press.named[name] ?? (name.count == 1 && !Press.isHidden(name) ? name : nil) else { throw Refusal.badKey }
            self = held.isEmpty && !Press.onlyKeys.contains(name) ? .text(key) : .key(key, modifiers: held.rawValue)
        }
    }

    func play(_ reply: @escaping HandReply) {
        switch self {
        case .text(let text): HandType(text, reply)
        case .key(let key, let modifiers): HandKey(key, modifiers, reply)
        case .metal(let usage): HandButton(0x07, usage, 0.05, reply)
        }
    }

    /// Whether it is pressed as on a keyboard of metal, and not written on the one of the screen.
    var isOfMetal: Bool {
        if case .text = self { return false }
        return true
    }

    /// Whether it is `cmd+a`.
    var selectsAll: Bool {
        if case .key("a", modifiers: Press.cmd) = self { return true }
        return false
    }

    /// How long the app is given to do it once iOS says that it is done, in seconds. What is typed next comes by another way, and could be there before.
    var lag: Double { isOfMetal ? 0.2 : 0 }

    /// Whether a text brings something that is not to be read, such as the arrows of Apple, which are letters that nobody sees.
    static func isHidden(_ text: String) -> Bool {
        text.unicodeScalars.contains { ($0.value < 0x20 && $0 != "\n" && $0 != "\t") || $0.value == 0x7f || (0xF700...0xF8FF).contains($0.value) }
    }

    private static let modifiers: [String: XCUIElement.KeyModifierFlags] = [
        "cmd": .command, "shift": .shift, "option": .option, "control": .control,
    ]

    private static let named: [String: String] = [
        "return": "\n", "tab": "\t", "space": " ", "backspace": XCUIKeyboardKey.delete.rawValue, "escape": XCUIKeyboardKey.escape.rawValue,
        "left": XCUIKeyboardKey.leftArrow.rawValue, "right": XCUIKeyboardKey.rightArrow.rawValue, "up": XCUIKeyboardKey.upArrow.rawValue,
        "down": XCUIKeyboardKey.downArrow.rawValue,
    ]

    /// As text they do nothing.
    private static let onlyKeys: Set<String> = ["escape", "left", "right", "up", "down"]
    private static let erasers: Set<String> = ["backspace", "delete"]
}
