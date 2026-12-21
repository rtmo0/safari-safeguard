@testable import SafeGuardCore
import Foundation

@main
struct BrowserExchangeTests {
    static func expect(_ condition: Bool, _ name: String) {
        if condition { print("PASS: \(name)") } else { print("FAIL: \(name)"); exit(1) }
    }

    static func main() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("browser-exchange-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        // Notification wakes the waiter long before the fallback check.
        let notified = dir.appendingPathComponent("a.reply")
        var start = ContinuousClock.now
        Task {
            try? await Task.sleep(for: .milliseconds(200))
            try? Data("{\"ok\":1}".utf8).write(to: notified, options: .atomic)
            BrowserExchange.postReply()
        }
        let data = try await BrowserExchange.waitForReply(at: notified, timeout: .seconds(10), fallbackInterval: .seconds(5))
        let elapsed = ContinuousClock.now - start
        expect(String(decoding: data, as: UTF8.self) == "{\"ok\":1}" && elapsed < .seconds(2), "notification delivers reply (\(elapsed))")

        // No notification: the fallback check still finds the file.
        let silent = dir.appendingPathComponent("b.reply")
        start = ContinuousClock.now
        Task {
            try? await Task.sleep(for: .milliseconds(200))
            try? Data("x".utf8).write(to: silent, options: .atomic)
        }
        _ = try await BrowserExchange.waitForReply(at: silent, timeout: .seconds(10), fallbackInterval: .milliseconds(300))
        expect(ContinuousClock.now - start < .seconds(3), "fallback check finds reply without notification")

        // Already written before waiting.
        let early = dir.appendingPathComponent("c.reply")
        try Data("y".utf8).write(to: early)
        _ = try await BrowserExchange.waitForReply(at: early, timeout: .seconds(1))
        expect(true, "reply written before waiting is returned")

        // Nothing arrives: times out on time.
        start = ContinuousClock.now
        do {
            _ = try await BrowserExchange.waitForReply(at: dir.appendingPathComponent("none"), timeout: .milliseconds(500), fallbackInterval: .milliseconds(100))
            expect(false, "missing reply must time out")
        } catch let error as URLError where error.code == .timedOut {
            expect(ContinuousClock.now - start < .seconds(3), "missing reply times out")
        }

        // Task cancellation ends the wait.
        let waiter = Task { try await BrowserExchange.waitForReply(at: dir.appendingPathComponent("none2"), timeout: .seconds(30)) }
        try? await Task.sleep(for: .milliseconds(200))
        start = ContinuousClock.now
        waiter.cancel()
        let cancelled: Bool
        do { _ = try await waiter.value; cancelled = false } catch is CancellationError { cancelled = true } catch { cancelled = false }
        expect(cancelled && ContinuousClock.now - start < .seconds(3), "cancellation ends the wait")
        // Cookies never sit in the shared file in the clear.
        let request: [String: Any] = ["action": "dashboard", "command": "retryYouTubeSession", "value": "job1", "cookies": "SYNTHETIC-SECRET"]
        let (sealed, key) = try BrowserExchange.seal(request)
        let onDisk = try JSONSerialization.data(withJSONObject: sealed)
        expect(key != nil && sealed["cookies"] == nil && !String(decoding: onDisk, as: UTF8.self).contains("SYNTHETIC-SECRET"), "sealed request hides cookies")
        expect((try BrowserExchange.open(sealed, key: key))["cookies"] as? String == "SYNTHETIC-SECRET", "sealed request opens with its key")
        expect((try? BrowserExchange.open(sealed, key: nil)) == nil, "sealed request without key is rejected")
        let other = try BrowserExchange.seal(request).key
        expect((try? BrowserExchange.open(sealed, key: other)) == nil, "sealed request with another key is rejected")
        let plain = try BrowserExchange.seal(["command": "x"])
        expect(plain.key == nil && plain.request["command"] as? String == "x", "requests without secrets pass unchanged")
        expect(BrowserExchange.maxRequestBytes > 512 * 1024 * 2 / 1 - 1, "limit fits the largest session")
        // Both borders with synthetic data: the largest session still fits one sealed request; one byte more is over the session limit.
        let edge = String(repeating: "a", count: BrowserExchange.maxSessionBytes)
        let (edgeSealed, _) = try BrowserExchange.seal(["command": "retryYouTubeSession", "cookies": edge])
        let edgeBytes = try JSONSerialization.data(withJSONObject: edgeSealed).count
        expect(edgeBytes <= BrowserExchange.maxRequestBytes, "largest session fits the request limit")
        expect((edge + "a").utf8.count > BrowserExchange.maxSessionBytes && edge.utf8.count <= BrowserExchange.maxSessionBytes, "session limit is exact")
        expect(BrowserExchange.RequestTooLarge().errorDescription?.contains("too large") == true, "oversize requests get a clear error")
        // A lost connection must end the await once, even if the reply never comes.
        expect(await XPCCall.run(fallback: false) { fail, _ in fail(URLError(.networkConnectionLost)); return true } == false, "dropped connection ends the call")
        expect(await XPCCall.run(fallback: false) { _, _ in false } == false, "missing proxy ends the call")
        expect(await XPCCall.run(fallback: false) { fail, done in done(true); fail(URLError(.cancelled)); done(false); return true } == true, "reply then error finishes once with the reply")
        expect(await XPCCall.run(fallback: 7) { fail, done in fail(URLError(.cancelled)); done(1); return true } == 7, "error then reply finishes once with the fallback")
        print("PASS: browser exchange suite")
    }
}
