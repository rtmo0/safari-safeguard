import Darwin
import notify
import Foundation
import CryptoKit

/// Only a random identifier crosses the URL scheme. Commands and responses
/// stay inside the app group shared with the signed extension.
public enum BrowserExchange {
    /// Largest request the exchange accepts; session cookies can be a few hundred KiB.
    public static let maxRequestBytes = 1_048_576

    /// Largest cookie file the media service accepts.
    public static let maxSessionBytes = 512 * 1024

    public struct RequestTooLarge: LocalizedError {
        public init() {}
        public var errorDescription: String? { "The request is too large (limit 1 MiB)." }
    }

    /// Secrets never reach the shared folder in the clear. The extension seals
    /// `cookies` with a one-time key that travels only in the launch URL; the
    /// file holds ciphertext, so a copy left after a crash is unreadable.
    public static func seal(_ request: [String: Any]) throws -> (request: [String: Any], key: String?) {
        guard let secret = request["cookies"] as? String else { return (request, nil) }
        var rest = request
        rest["cookies"] = nil
        let key = SymmetricKey(size: .bits256)
        let box = try AES.GCM.seal(Data(secret.utf8), using: key)
        guard let combined = box.combined else { throw CocoaError(.coderInvalidValue) }
        rest["sealed"] = combined.base64EncodedString()
        let keyText = key.withUnsafeBytes { Data($0) }.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        return (rest, keyText)
    }

    public static func open(_ request: [String: Any], key: String?) throws -> [String: Any] {
        guard let sealed = request["sealed"] as? String else { return request }
        guard let key, let blob = Data(base64Encoded: sealed) else { throw CocoaError(.coderReadCorrupt) }
        var text = key.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        text += String(repeating: "=", count: (4 - text.count % 4) % 4)
        guard let raw = Data(base64Encoded: text), raw.count == 32 else { throw CocoaError(.coderReadCorrupt) }
        let plain = try AES.GCM.open(try AES.GCM.SealedBox(combined: blob), using: SymmetricKey(data: raw))
        var out = request
        out["sealed"] = nil
        out["cookies"] = String(decoding: plain, as: UTF8.self)
        return out
    }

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
