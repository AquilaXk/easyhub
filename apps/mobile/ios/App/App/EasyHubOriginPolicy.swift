import Foundation
import WebKit

/// Which origins may load in the WebView and talk to the native bridge: the
/// bundled pairing screen and the relay origins of paired hosts. Same rules as
/// apps/mobile/src/origins.ts and android OriginPolicy.java, pinned by
/// test-vectors/origin-policy.json.
enum EasyHubOriginPolicy {
    static let bundled: Set<String> = ["https://localhost", "capacitor://localhost"]
    private static let savedKey = "easyhub.allowed.origins"
    private static let loopback: Set<String> = ["localhost", "127.0.0.1", "[::1]"]
    private static let maxOrigins = 32

    /// scheme://host[:port], lower-case, default port dropped; nil for anything else.
    static func origin(scheme rawScheme: String, host rawHost: String, port: Int?) -> String? {
        let scheme = rawScheme.lowercased()
        var host = rawHost.lowercased()
        if host.contains(":") && !host.hasPrefix("[") { host = "[\(host)]" }
        guard !host.isEmpty else { return nil }
        if scheme == "capacitor" { return host == "localhost" && port == nil ? "capacitor://localhost" : nil }
        guard scheme == "https" || scheme == "http" else { return nil }
        var suffix = ""
        if let port, port > 0, port != (scheme == "https" ? 443 : 80) { suffix = ":\(port)" }
        return "\(scheme)://\(host)\(suffix)"
    }

    static func origin(of url: URL) -> String? {
        guard url.user == nil, url.password == nil, let scheme = url.scheme, let host = url.host else { return nil }
        return origin(scheme: scheme, host: host, port: url.port)
    }

    static func origin(of securityOrigin: WKSecurityOrigin) -> String? {
        origin(scheme: securityOrigin.protocol, host: securityOrigin.host,
               port: securityOrigin.port == 0 ? nil : securityOrigin.port)
    }

    /// https, or http on a loopback host.
    static func isRemote(_ origin: String) -> Bool {
        guard let url = URL(string: origin), let host = url.host else { return false }
        if url.scheme == "https" { return true }
        let shown = host.contains(":") ? "[\(host)]" : host
        return url.scheme == "http" && loopback.contains(shown.lowercased())
    }

    static func sanitize(_ list: [Any]) -> [String] {
        var out: [String] = []
        for item in list {
            guard let text = item as? String, let url = URL(string: text.trimmingCharacters(in: .whitespaces)),
                  let origin = origin(of: url), isRemote(origin), !bundled.contains(origin), !out.contains(origin)
            else { continue }
            out.append(origin)
            if out.count >= maxOrigins { break }
        }
        return out
    }

    private static let savedLock = NSLock()
    private static var cachedSaved: [String]?
    private static var cachedSavedSet: Set<String> = []

    private static func loadSavedLocked() -> ([String], Set<String>) {
        if let existing = cachedSaved {
            return (existing, cachedSavedSet)
        }
        let sanitized = sanitize(UserDefaults.standard.array(forKey: savedKey) ?? [])
        let set = Set(sanitized)
        cachedSaved = sanitized
        cachedSavedSet = set
        return (sanitized, set)
    }

    static var saved: [String] {
        savedLock.lock()
        defer { savedLock.unlock() }
        return loadSavedLocked().0
    }

    static func save(_ list: [Any]) {
        let sanitized = sanitize(list)
        savedLock.lock()
        defer { savedLock.unlock() }
        UserDefaults.standard.set(sanitized, forKey: savedKey)
        cachedSaved = sanitized
        cachedSavedSet = Set(sanitized)
    }

    static func isAllowed(_ origin: String?) -> Bool {
        guard let origin else { return false }
        if bundled.contains(origin) { return true }
        savedLock.lock()
        defer { savedLock.unlock() }
        return loadSavedLocked().1.contains(origin)
    }

    static func isAllowed(url: URL) -> Bool {
        isAllowed(origin(of: url))
    }
}
