import Foundation

/// What the QR code of an agent says: its address and, after a `#`, its key.
struct Invitation: Equatable {
    var address: String
    var key: String

    /// Null if it is of something else.
    init?(_ text: String) {
        let parts = text.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
        guard let address = parts.first.map(String.init), let url = URL(string: address), url.host()?.isEmpty == false else { return nil }
        guard ["http", "https"].contains(url.scheme?.lowercased()) else { return nil }
        self.address = address
        key = parts.count > 1 ? String(parts[1]) : ""
    }
}
