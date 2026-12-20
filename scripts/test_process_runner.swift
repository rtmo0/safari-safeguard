import Foundation

@main
struct ProcessRunnerTests {
    static func main() async throws {
        try await testCompletes()
        try await testTimeout()
        try await testTaskCancellation()
        try await testCancelBeforeStart()
        try await testKillWhenTermIgnored()
        try await testLingeringChildHoldingPipes()
        try await testCancelledHandleNeverStarts()
        try await testFirstReasonWins()
        try await testActivelyWritingChild()
        try await testHandleIsReleased()
        try await testUserCancelAfterExit()
        try await testEarlyEOFClosesFd()
        try await testUnreadStdin()
        try await testLastPacketAndOrderWithSilentChild()
        print("PASS: process runner suite")
    }

    private static func check(_ condition: Bool, _ message: String) {
        guard condition else { fputs("FAIL: \(message)\n", stderr); exit(1) }
    }

    private static let sh = URL(fileURLWithPath: "/bin/sh")
    private static let env = ProcessInfo.processInfo.environment

    private static func seconds(_ body: () async -> Void) async -> TimeInterval {
        let start = Date()
        await body()
        return Date().timeIntervalSince(start)
    }

    private static func testCompletes() async throws {
        let result = try await ProcessRunner.run(sh, arguments: ["-c", "echo out; echo err >&2; exit 3"], environment: env)
        check(result.status == 3 && result.stdout == "out" && result.stderr == "err", "normal run result mismatch: \(result)")
    }

    private static func testTimeout() async throws {
        var timedOut = false
        let elapsed = await seconds {
            do { _ = try await ProcessRunner.run(sh, arguments: ["-c", "sleep 30"], environment: env, timeout: 0.5) }
            catch ProcessRunnerError.timedOut { timedOut = true } catch {}
        }
        check(timedOut, "a run past its timeout must throw timedOut")
        check(elapsed < 10, "timeout must stop the process promptly, took \(elapsed)s")
    }

    private static func testTaskCancellation() async throws {
        let ready = FileManager.default.temporaryDirectory.appendingPathComponent("safeguard-pr-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: ready) }
        let task = Task {
            try await ProcessRunner.run(sh, arguments: ["-c", "touch '\(ready.path)'; sleep 30"], environment: env, timeout: nil)
        }
        for _ in 0..<500 where !FileManager.default.fileExists(atPath: ready.path) {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        check(FileManager.default.fileExists(atPath: ready.path), "the process must have started before cancelling")
        var thrown: Error?
        let elapsed = await seconds {
            task.cancel()
            do { _ = try await task.value } catch { thrown = error }
        }
        check(thrown is CancellationError, "a cancelled task must throw CancellationError, got \(String(describing: thrown))")
        check(elapsed < 10, "cancellation must stop the process promptly, took \(elapsed)s")
    }

    private static func testCancelBeforeStart() async throws {
        let marker = FileManager.default.temporaryDirectory.appendingPathComponent("safeguard-pr-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: marker) }
        let task = Task {
            // Cancelled for certain before the runner is called.
            while !Task.isCancelled { try? await Task.sleep(nanoseconds: 10_000_000) }
            return try await ProcessRunner.run(sh, arguments: ["-c", "touch '\(marker.path)'"], environment: env)
        }
        task.cancel()
        var thrown: Error?
        do { _ = try await task.value } catch { thrown = error }
        try await Task.sleep(nanoseconds: 300_000_000)
        check(thrown is CancellationError, "a task cancelled before launch must throw CancellationError, got \(String(describing: thrown))")
        check(!FileManager.default.fileExists(atPath: marker.path), "a task cancelled before launch must not start the process")
    }

    private static func testCancelledHandleNeverStarts() async throws {
        let marker = FileManager.default.temporaryDirectory.appendingPathComponent("safeguard-pr-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: marker) }
        let handle = ProcessHandle()
        handle.cancel()
        var thrown: Error?
        do {
            _ = try await ProcessRunner.stream(sh, arguments: ["-c", "touch '\(marker.path)'"], environment: env,
                                               handle: handle, onStdout: { _ in }, onStderr: { _ in })
        } catch { thrown = error }
        try await Task.sleep(nanoseconds: 300_000_000)
        check(thrown is CancellationError, "a cancelled handle must make stream throw CancellationError, got \(String(describing: thrown))")
        check(!FileManager.default.fileExists(atPath: marker.path), "a cancelled handle must not start the process")
    }

    private static func testFirstReasonWins() async throws {
        let late = ProcessHandle()
        late.markFinished()
        late.stop(timedOut: true)
        check(late.endReason == nil && !late.wasStopped, "a stop after the process finished must change nothing")
        late.cancel()
        check(late.isCancelled, "the user's cancel must still count after the process finished")

        let first = ProcessHandle()
        first.stop(timedOut: true)
        first.stop()
        first.cancel()
        check(first.endReason == .timedOut, "the first stop reason must stay, got \(String(describing: first.endReason))")
        check(!first.isCancelled, "a later cancel must not replace the first reason")
    }

    private static func testActivelyWritingChild() async throws {
        let pidFile = FileManager.default.temporaryDirectory.appendingPathComponent("safeguard-pr-\(UUID().uuidString)")
        defer {
            if let pid = (try? String(contentsOf: pidFile, encoding: .utf8))?.trimmingCharacters(in: .whitespacesAndNewlines),
               let value = Int32(pid) { kill(value, SIGKILL) }
            try? FileManager.default.removeItem(at: pidFile)
        }
        // The parent exits at once while a child keeps writing to the same stdout.
        var status: Int32 = -1
        let elapsed = await seconds {
            status = (try? await ProcessRunner.stream(
                sh, arguments: ["-c", "(while :; do echo spam; done) & echo $! > '\(pidFile.path)'; sleep 0.3; exit 0"],
                environment: env, handle: ProcessHandle(), onStdout: { _ in }, onStderr: { _ in })) ?? -1
        }
        check(status == 0, "the parent's exit status must be returned, got \(status)")
        check(elapsed < 5, "a child still writing must not hold up the end of the run, took \(elapsed)s")
    }

    private static func testHandleIsReleased() async throws {
        weak var cancelledHandle: ProcessHandle?
        do {
            let handle = ProcessHandle()
            cancelledHandle = handle
            handle.cancel()
            _ = try? await ProcessRunner.stream(sh, arguments: ["-c", "exit 0"], environment: env,
                                                handle: handle, onStdout: { _ in }, onStderr: { _ in })
        }
        check(cancelledHandle == nil, "a handle cancelled before launch must be released")
        weak var finishedHandle: ProcessHandle?
        do {
            let handle = ProcessHandle()
            finishedHandle = handle
            _ = try await ProcessRunner.stream(sh, arguments: ["-c", "exit 0"], environment: env,
                                               handle: handle, onStdout: { _ in }, onStderr: { _ in })
        }
        check(finishedHandle == nil, "a handle of a finished run must be released")
    }

    private static func openFileDescriptors() -> Int {
        ((try? FileManager.default.contentsOfDirectory(atPath: "/dev/fd")) ?? []).count
    }

    private static func testUserCancelAfterExit() async throws {
        let handle = ProcessHandle()
        let status = try await ProcessRunner.stream(sh, arguments: ["-c", "exit 0"], environment: env,
                                                    handle: handle, onStdout: { _ in }, onStderr: { _ in })
        check(status == 0, "run must finish normally")
        handle.stop(timedOut: true)
        check(handle.endReason == nil, "a timeout after the exit must not count")
        handle.cancel()
        check(handle.isCancelled, "a user cancel after the exit must be seen by the queue")
    }

    private static func testEarlyEOFClosesFd() async throws {
        let before = openFileDescriptors()
        for _ in 0..<30 {
            // Closes its output early, so the readers see the end before the process ends.
            _ = try await ProcessRunner.run(sh, arguments: ["-c", "exec >&- 2>&-; sleep 0.05"], environment: env)
        }
        try await Task.sleep(nanoseconds: 300_000_000)
        let after = openFileDescriptors()
        check(after <= before, "pipes must be closed after an early end of output: \(before) -> \(after)")
    }

    private static func testUnreadStdin() async throws {
        let big = Data(repeating: 0x61, count: 4_000_000)
        let before = openFileDescriptors()
        for script in ["sleep 0.2", "exec <&-; sleep 0.2", "head -c 10 > /dev/null"] {
            var status: Int32 = -1
            let elapsed = await seconds {
                status = (try? await ProcessRunner.stream(sh, arguments: ["-c", script], environment: env, input: big,
                                                          handle: ProcessHandle(), onStdout: { _ in }, onStderr: { _ in })) ?? -1
            }
            check(status == 0, "'\(script)' must end with status 0, got \(status)")
            check(elapsed < 5, "a child not reading its input must not hold up '\(script)', took \(elapsed)s")
        }
        try await Task.sleep(nanoseconds: 300_000_000)
        let after = openFileDescriptors()
        check(after <= before, "stdin pipes must be closed: \(before) -> \(after)")
    }

    private final class Lines: @unchecked Sendable {
        private let lock = NSLock()
        private var items: [String] = []
        func append(_ line: String) { lock.withLock { items.append(line) } }
        var all: [String] { lock.withLock { items } }
    }

    private static func testLastPacketAndOrderWithSilentChild() async throws {
        // Many lines, then the parent exits at once while a silent child keeps both pipes open.
        let out = Lines()
        let err = Lines()
        var status: Int32 = -1
        let elapsed = await seconds {
            status = (try? await ProcessRunner.stream(
                sh, arguments: ["-c", "(sleep 6) & i=1; while [ $i -le 3000 ]; do echo line$i; i=$((i+1)); done; echo last >&2; echo final; exit 0"],
                environment: env, handle: ProcessHandle(), onStdout: { out.append($0) }, onStderr: { err.append($0) })) ?? -1
        }
        check(status == 0, "exit status must be returned, got \(status)")
        check(elapsed < 5, "a silent child must not hold up the end of the run, took \(elapsed)s")
        let expected = (1...3000).map { "line\($0)" } + ["final"]
        check(out.all == expected, "stdout must arrive complete and in order, got \(out.all.count) lines")
        check(err.all == ["last"], "the last stderr packet must arrive, got \(err.all)")
    }

    private static func testKillWhenTermIgnored() async throws {
        var timedOut = false
        let elapsed = await seconds {
            do {
                _ = try await ProcessRunner.run(sh, arguments: ["-c", "trap '' TERM; while :; do sleep 1; done"],
                                                environment: env, timeout: 0.5, killGrace: 0.5)
            } catch ProcessRunnerError.timedOut { timedOut = true } catch {}
        }
        check(timedOut, "a process ignoring SIGTERM must still end with timedOut")
        check(elapsed < 10, "SIGKILL must follow SIGTERM after the grace period, took \(elapsed)s")
    }

    private static func testLingeringChildHoldingPipes() async throws {
        // The parent ignores SIGTERM and a child that also ignores it keeps stdout and stderr open.
        var timedOut = false
        let elapsed = await seconds {
            do {
                _ = try await ProcessRunner.run(
                    sh, arguments: ["-c", "trap '' TERM; (trap '' TERM; sleep 8) & while :; do sleep 1; done"],
                    environment: env, timeout: 0.5, killGrace: 0.5)
            } catch ProcessRunnerError.timedOut { timedOut = true } catch {}
        }
        check(timedOut, "a lingering child must not hide the timeout")
        check(elapsed < 6, "waiting for output must not outlast the process, took \(elapsed)s")
    }
}
