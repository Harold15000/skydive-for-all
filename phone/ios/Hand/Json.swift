import Foundation

/// JSON that is written in the order it is given and never throws: the one of the system ends the program with a number that is not finite,
/// and iOS gives such numbers for what has no place on the screen.
enum Json {
    case null
    case bool(Bool)
    case number(Double)
    case text(String)
    case list([Json])
    case object([(String, Json)])

    /// Null if it is not JSON.
    init?(_ data: Data) {
        guard let value = try? JSONSerialization.jsonObject(with: data) else { return nil }
        self.init(value)
    }

    private init(_ value: Any) {
        switch value {
        // To the system, `true` is also the number 1.
        case let value as NSNumber where CFGetTypeID(value) == CFBooleanGetTypeID(): self = .bool(value.boolValue)
        case let value as NSNumber: self = .number(value.doubleValue)
        case let value as String: self = .text(value)
        case let value as [Any]: self = .list(value.map(Json.init))
        case let value as [String: Any]: self = .object(value.map { ($0.key, Json($0.value)) })
        default: self = .null
        }
    }

    var data: Data {
        var out = ""
        write(to: &out)
        return Data(out.utf8)
    }

    private func write(to out: inout String) {
        switch self {
        case .null: out += "null"
        case .bool(let value): out += value ? "true" : "false"
        case .number(let value): out += Json.written(value)
        case .text(let value): Json.write(value, to: &out)
        case .list(let values):
            out += "["
            for (i, value) in values.enumerated() {
                if i > 0 { out += ", " }
                value.write(to: &out)
            }
            out += "]"
        case .object(let pairs):
            out += "{"
            for (i, pair) in pairs.enumerated() {
                if i > 0 { out += ", " }
                Json.write(pair.0, to: &out)
                out += ": "
                pair.1.write(to: &out)
            }
            out += "}"
        }
    }

    /// With one decimal at most: three pixels are a point.
    private static func written(_ value: Double) -> String {
        guard value.isFinite, abs(value) < 1e15 else { return "0" }
        let rounded = (value * 10).rounded() / 10
        return rounded == rounded.rounded() ? String(Int64(rounded)) : String(rounded)
    }

    private static func write(_ value: String, to out: inout String) {
        out += "\""
        for c in value.unicodeScalars {
            switch c {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\r": out += "\\r"
            case "\t": out += "\\t"
            case _ where c.value < 0x20: out += String(format: "\\u%04x", c.value)
            default: out.unicodeScalars.append(c)
            }
        }
        out += "\""
    }
}

/// An object of a request, read with care: what is missing, what is of another kind and what nobody expects are told. A name with a letter
/// changed would otherwise be a check that is not made.
struct Fields {
    private let values: [String: Json]
    private let place: String

    init(_ json: Json?, in place: String, only names: Set<String>) throws {
        guard case .object(let pairs)? = json else { throw Refusal.badRequest("\(place) has to be a JSON object") }
        if let odd = pairs.first(where: { !names.contains($0.0) }) { throw Refusal.badRequest("\(place) has nothing called \"\(odd.0)\"") }
        values = Dictionary(pairs, uniquingKeysWith: { $1 })
        self.place = place
    }

    /// Whether it comes, be it `null` or not.
    func has(_ name: String) -> Bool { values[name] != nil }

    /// Null also if it comes as `null`.
    func optional(_ name: String) -> Json? {
        guard let value = values[name] else { return nil }
        if case .null = value { return nil }
        return value
    }

    func text(_ name: String) throws -> String {
        guard case .text(let value)? = values[name] else { throw Refusal.badRequest("\"\(name)\" has to be a text") }
        return value
    }

    func number(_ name: String) throws -> Double {
        guard case .number(let value)? = values[name] else { throw Refusal.badRequest("\"\(name)\" has to be a number") }
        return value
    }

    func list(_ name: String) throws -> [Json] {
        guard case .list(let value)? = values[name] else { throw Refusal.badRequest("\"\(name)\" has to be a list") }
        return value
    }

    /// If it comes.
    func mustBeFlag(_ name: String) throws {
        guard let value = values[name] else { return }
        guard case .bool = value else { throw Refusal.badRequest("\"\(name)\" has to be true or false") }
    }

    /// Exactly this many numbers.
    static func numbers(_ json: Json, _ count: Int) -> [Double]? {
        guard case .list(let list) = json, list.count == count else { return nil }
        let numbers = list.compactMap { value -> Double? in
            guard case .number(let number) = value, number.isFinite else { return nil }
            return number
        }
        return numbers.count == count ? numbers : nil
    }
}
