import Foundation

/// The settings as the engine gives them (`src/panel/state.rs`), without what is only of a computer.
struct Settings: Decodable, Equatable {
    var version: String
    var key: Key
    /// The apps that the person has added to those that it stays out of by itself. Null if the engine is one of before, that does not take them.
    var blockedApps: [String]?
    var voice: Voice
    var memory: Memory
    var spending: Spending
    var general: General

    /// The one of OpenAI. It never comes out again.
    struct Key: Decodable, Equatable {
        var `is`: Kind

        enum Kind: String, Decodable {
            case test, none, env, kept
            var isReal: Bool { self == .env || self == .kept }
        }
    }

    struct Voice: Decodable, Equatable {
        /// The codes of the languages that it understands. Empty, whichever.
        var languages: [String]
        /// Nobody has chosen them.
        var auto: Bool
        var allLanguages: [String]
        var words: [String]
    }

    struct Memory: Decodable, Equatable {
        var on: Bool
        /// It changes when what is learned does.
        var mark: String
    }

    struct Spending: Decodable, Equatable {
        var total: Double
        /// In dollars. 0: none.
        var limit: Double
    }

    struct General: Decodable, Equatable {
        var steps: Int
        var stepsChoices: [Steps]
    }

    /// How many steps, and how they are called.
    struct Steps: Decodable, Equatable {
        var count: Int
        var name: String

        init(from decoder: Decoder) throws {
            var both = try decoder.unkeyedContainer()
            count = try both.decode(Int.self)
            name = try both.decode(String.self)
        }
    }
}

/// What it has learned from the tasks of before.
struct Learned: Decodable, Equatable {
    var recipes: [Recipe]
    var facts: [Fact]
    var lessons: [String]
    /// How many things that were asked it remembers.
    var asked: Int
    /// Whether what came with it is in use.
    var catalog: Bool?

    struct Recipe: Decodable, Equatable, Identifiable {
        var id: String
        var name: String
        var factory: Bool
    }

    struct Fact: Decodable, Equatable, Identifiable {
        var id: String
        var app: String
        var text: String
    }
}
