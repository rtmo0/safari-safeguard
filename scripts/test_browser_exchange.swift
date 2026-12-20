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
        print("PASS: browser exchange suite")
    }
}
