import Darwin
import notify
import Foundation

/// Only a random identifier crosses the URL scheme. Commands and responses
/// stay inside the app group shared with the signed extension.
public enum BrowserExchange {
    public static func directory() throws -> URL {
        guard let group = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: GroupIdentifier.shared.value)
        else { throw CocoaError(.fileNoSuchFile) }
        let folder = group.appendingPathComponent("Library/Caches/BrowserExchange", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }

    /// Darwin notification the app posts after writing a reply file.
    static var replyNotificationName: String { "\(GroupIdentifier.shared.value).browser-exchange.reply" }

    /// Tells a waiting extension that a reply file was written.
    public static func postReply() {
        notify_post(replyNotificationName)
    }

    /// Waits for the reply file at `url`. Wakes on the app's Darwin notification
    /// and also checks once a second, so a lost notification only costs latency.
    public static func waitForReply(
        at url: URL,
        timeout: Duration = .seconds(60),
        fallbackInterval: Duration = .seconds(1)
    ) async throws -> Data {
        let (wakeups, continuation) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        var token: Int32 = 0
        let registered = notify_register_dispatch(replyNotificationName, &token, .global()) { _ in
            continuation.yield()
        } == NOTIFY_STATUS_OK
        let ticker = Task {
            while !Task.isCancelled {
                try? await Task.sleep(for: fallbackInterval)
                continuation.yield()
            }
        }
        let deadline = Task {
            try? await Task.sleep(for: timeout)
            continuation.finish()
        }
        defer {
            if registered { notify_cancel(token) }
            ticker.cancel()
            deadline.cancel()
            continuation.finish()
        }

        // Registered before this first read, so a reply written in between is not missed.
        if let data = try? Data(contentsOf: url) { return data }
        for await _ in wakeups {
            try Task.checkCancellation()
            if let data = try? Data(contentsOf: url) { return data }
        }
        try Task.checkCancellation()
        if let data = try? Data(contentsOf: url) { return data }
        throw URLError(.timedOut)
    }
}
