import Foundation

/// The apps that a person can open, as far as iOS tells this program. On a real iPhone it tells of few or none.
enum Apps {
    struct App {
        let id: String
        let name: String
    }

    static func all() -> [App] {
        HandApps().compactMap { app -> App? in
            guard let id = app["id"] as? String, let name = app["name"] as? String, !name.isEmpty, app["closed"] as? Bool != true else { return nil }
            let tags = app["tags"] as? [String] ?? []
            guard !tags.contains(where: notForPeople.contains), !odd.contains(id), !id.contains("Poster"), id != own else { return nil }
            return App(id: id, name: name)
        }.sorted { ($0.name, $0.id) < ($1.name, $1.id) }
    }

    /// This program.
    static let own = Bundle.main.bundleIdentifier ?? ""

    /// The marks of the apps that iOS does not show at the home screen.
    private static let notForPeople: Set<String> = ["hidden", "SBNonDefaultSystemAppTag"]
    /// Pieces of the system that do not have them.
    private static let odd: Set<String> = ["com.apple.PreviewShell", "com.apple.webapp", "com.apple.SiriApp"]
}
