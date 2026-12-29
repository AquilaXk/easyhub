import CryptoKit
import Foundation
import Security

/// The per-install P-256 key pair for native push. The private key lives only
/// in the Keychain, in an access group shared by the app and its Notification
/// Service Extension (Info.plist `EasyHubKeychainGroup` =
/// `$(AppIdentifierPrefix)io.easyhub.app.shared`), readable after first unlock
/// so the extension can decrypt while the phone is locked, and never synced
/// or migrated off this device.
enum EasyHubKeychain {
    private static let service = "io.easyhub.native-push"
    private static let account = "device-key-v1"

    private static var accessGroup: String? {
        Bundle.main.object(forInfoDictionaryKey: "EasyHubKeychainGroup") as? String
    }

    private static func query() -> [String: Any] {
        var query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        if let group = accessGroup, !group.isEmpty { query[kSecAttrAccessGroup as String] = group }
        return query
    }

    private static func load() -> P256.KeyAgreement.PrivateKey? {
        var request = query()
        request[kSecReturnData as String] = true
        request[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: AnyObject?
        guard SecItemCopyMatching(request as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data
        else { return nil }
        return try? P256.KeyAgreement.PrivateKey(rawRepresentation: data)
    }

    /// Existing key, or a freshly generated one stored before it is returned.
    static func privateKey() -> P256.KeyAgreement.PrivateKey? {
        if let existing = load() { return existing }
        let key = P256.KeyAgreement.PrivateKey()
        var item = query()
        item[kSecValueData as String] = key.rawRepresentation
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let status = SecItemAdd(item as CFDictionary, nil)
        if status == errSecSuccess { return key }
        // Another process (the extension) may have raced us to create it.
        return load()
    }

    /// Uncompressed public key (65 bytes), base64url.
    static func publicKey() -> String {
        guard let key = privateKey() else { return "" }
        return NativePushCrypto.base64URLEncode(key.publicKey.x963Representation)
    }

    // MARK: - Forgotten hosts (shared with NotificationService via Keychain access group)

    private static let forgottenAccount = "forgotten-hosts-v1"

    private static func forgottenQuery() -> [String: Any] {
        var q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: forgottenAccount,
        ]
        if let group = accessGroup, !group.isEmpty { q[kSecAttrAccessGroup as String] = group }
        return q
    }

    private static func loadForgottenHosts() -> Set<String> {
        var req = forgottenQuery()
        req[kSecReturnData as String] = true
        req[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: AnyObject?
        guard SecItemCopyMatching(req as CFDictionary, &result) == errSecSuccess,
              let data = result as? Data,
              let list = try? JSONSerialization.jsonObject(with: data) as? [String]
        else { return [] }
        return Set(list)
    }

    private static func saveForgottenHosts(_ hosts: Set<String>) {
        guard let data = try? JSONSerialization.data(withJSONObject: Array(hosts)) else { return }
        let query = forgottenQuery()
        let attrs: [String: Any] = [kSecValueData as String: data]
        let status = SecItemUpdate(query as CFDictionary, attrs as CFDictionary)
        if status == errSecItemNotFound {
            var item = query
            item[kSecValueData as String] = data
            item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            _ = SecItemAdd(item as CFDictionary, nil)
        }
    }

    static func forgetHost(_ hostId: String) {
        guard !hostId.isEmpty else { return }
        var hosts = loadForgottenHosts()
        hosts.insert(hostId)
        saveForgottenHosts(hosts)
    }

    static func clearForgottenHost(_ hostId: String) {
        guard !hostId.isEmpty else { return }
        var hosts = loadForgottenHosts()
        if hosts.remove(hostId) != nil { saveForgottenHosts(hosts) }
    }

    static func isHostForgotten(_ hostId: String) -> Bool {
        guard !hostId.isEmpty else { return false }
        return loadForgottenHosts().contains(hostId)
    }
}
