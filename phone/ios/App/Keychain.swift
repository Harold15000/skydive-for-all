import Foundation
import Security

/// The key of OpenAI, where iOS keeps the passwords of the apps. It neither goes to another phone nor to a copy.
enum Keychain {
    private static let item = [
        kSecClass: kSecClassGenericPassword,
        kSecAttrService: "skydive",
        kSecAttrAccount: "openai",
    ] as [CFString: Any]

    static func key() -> String? {
        var found: CFTypeRef?
        let asked = item.merging([kSecReturnData: true]) { $1 }
        guard SecItemCopyMatching(asked as CFDictionary, &found) == errSecSuccess, let data = found as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func forget() { SecItemDelete(item as CFDictionary) }

    /// In the place of the one there was.
    static func keep(_ key: String) -> Bool {
        // A task can begin with the phone locked.
        let value = [kSecValueData: Data(key.utf8), kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly] as [CFString: Any]
        let status = SecItemUpdate(item as CFDictionary, value as CFDictionary)
        guard status == errSecItemNotFound else { return status == errSecSuccess }
        return SecItemAdd(item.merging(value) { $1 } as CFDictionary, nil) == errSecSuccess
    }
}
