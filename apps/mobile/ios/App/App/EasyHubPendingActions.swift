import Foundation

/// Parked notification actions queued until the web page for the matching host
/// connects and acknowledges them. Entries expire after 6 hours and are capped
/// at the 8 most recent entries.
enum EasyHubPendingActions {
    private static let pendingKey = "easyhub.pending.actions"
    private static let pendingTTL: TimeInterval = 6 * 60 * 60

    /// Parked actions that have not expired; entries from older builds get an id and a timestamp.
    static func loadQueue() -> [[String: String]] {
        let now = Date().timeIntervalSince1970
        let stored = (UserDefaults.standard.array(forKey: pendingKey) as? [[String: String]]) ?? []
        return stored.map { item -> [String: String] in
            var entry = item
            if entry["id"] == nil { entry["id"] = UUID().uuidString }
            if entry["createdAt"] == nil { entry["createdAt"] = String(now) }
            return entry
        }.filter { now - (Double($0["createdAt"] ?? "") ?? 0) <= pendingTTL }
    }

    static func park(id: String, action: String, sessionId: String, approvalId: String?, hostId: String?) {
        var queue = loadQueue()
        // A re-delivered response parks once.
        guard !queue.contains(where: { $0["id"] == id }) else { return }
        var entry = [
            "id": id,
            "action": action,
            "sessionId": sessionId,
            "createdAt": String(Date().timeIntervalSince1970),
        ]
        if let approvalId, !approvalId.isEmpty { entry["approvalId"] = approvalId }
        if let hostId, !hostId.isEmpty { entry["hostId"] = hostId }
        queue.append(entry)
        UserDefaults.standard.set(Array(queue.suffix(8)), forKey: pendingKey)
    }

    /// Actions the page connected to `hostId` may act on (its own and unbound ones); nothing is removed.
    static func peek(hostId: String) -> [[String: String]] {
        let queue = loadQueue()
        UserDefaults.standard.set(queue, forKey: pendingKey)
        return queue.filter { ($0["hostId"] ?? "").isEmpty || $0["hostId"] == hostId }
    }

    static func ack(id: String) {
        UserDefaults.standard.set(loadQueue().filter { $0["id"] != id }, forKey: pendingKey)
    }

    static func clear(hostId: String) {
        guard !hostId.isEmpty else { return }
        UserDefaults.standard.set(loadQueue().filter { $0["hostId"] != hostId }, forKey: pendingKey)
    }

    static func hasPending() -> Bool {
        !loadQueue().isEmpty
    }
}
