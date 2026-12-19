//
//  ProcessRunner.swift
//  MediaService
//

import Foundation

/// A running child process whose output arrives line by line.
final class ProcessHandle: @unchecked Sendable {
    /// Why the process was ended; the first reason stays, later ones are ignored.
    enum EndReason: Sendable { case userCancelled, taskCancelled, timedOut }

    let process = Process()
    private let lock = NSLock()
    private var reason: EndReason?
    private var finished = false

    private func lockedReason() -> EndReason? {
        lock.lock(); defer { lock.unlock() }
        return reason
    }

    var endReason: EndReason? { lockedReason() }

    var isCancelled: Bool { lockedReason() == .userCancelled }

    var didTimeOut: Bool { lockedReason() == .timedOut }

    var wasStopped: Bool { lockedReason() != nil }

    /// Called when the process has exited: a stop that arrives later changes nothing.
    func markFinished() {
        lock.lock(); finished = true; lock.unlock()
    }

    /// Records the reason unless another came first. After the process ended only the user's
    /// cancel counts: the queue must still show a job cancelled while it was being finished.
    private func record(_ new: EndReason) {
        lock.lock()
        if reason == nil, !finished || new == .userCancelled { reason = new }
        lock.unlock()
    }

    /// Ends the process: SIGTERM first, SIGKILL if it is still running after `grace` seconds.
    /// Safe to call before the process starts; `ProcessRunner` then never launches it.
    func stop(timedOut: Bool = false, grace: TimeInterval = 2) {
        record(timedOut ? .timedOut : .taskCancelled)
        terminateNow(grace: grace)
    }

    /// Used by `ProcessRunner` right after launch, when a stop came in before the process ran.
    func terminateNow(grace: TimeInterval) {
        guard process.isRunning else { return }
        process.terminate()
        DispatchQueue.global().asyncAfter(deadline: .now() + grace) { [process] in
            if process.isRunning { kill(process.processIdentifier, SIGKILL) }
        }
    }

    func cancel() {
        record(.userCancelled)
        if process.isRunning {
            // yt-dlp stops its own ffmpeg children on SIGINT and leaves no stray processes.
            process.interrupt()
            DispatchQueue.global().asyncAfter(deadline: .now() + 5) { [process] in
                if process.isRunning { process.terminate() }
            }
            DispatchQueue.global().asyncAfter(deadline: .now() + 8) { [process] in
                if process.isRunning { kill(process.processIdentifier, SIGKILL) }
            }
        }
    }
}

enum ProcessRunnerError: Error, LocalizedError {
    case timedOut(seconds: TimeInterval)

    var errorDescription: String? {
        switch self {
        case .timedOut(let seconds): return "The process did not finish within \(Int(seconds)) seconds and was stopped."
        }
    }
}

enum ProcessRunner {
    /// Short tools (version checks, ditto, osascript, open) must not hang forever.
    static let defaultTimeout: TimeInterval = 120

    struct Result: Sendable {
        var status: Int32
        var stdout: String
        var stderr: String
    }

    /// Runs a tool to completion and returns everything it printed. Throws `ProcessRunnerError.timedOut`
    /// after `timeout` seconds (nil: no limit) and `CancellationError` when the calling task is cancelled;
    /// in both cases the process gets SIGTERM, then SIGKILL after `killGrace` seconds.
    static func run(_ executable: URL, arguments: [String], environment: [String: String],
                    timeout: TimeInterval? = defaultTimeout, killGrace: TimeInterval = 2) async throws -> Result {
        let out = LineCollector()
        let err = LineCollector()
        let status = try await stream(
            executable, arguments: arguments, environment: environment, handle: ProcessHandle(),
            timeout: timeout, killGrace: killGrace,
            onStdout: { out.append($0) },
            onStderr: { err.append($0) }
        )
        return Result(status: status, stdout: out.text, stderr: err.text)
    }

    /// Runs a tool and hands each output line to the callbacks as it arrives. Long jobs such as downloads
    /// have no time limit by default; task cancellation always stops the process.
    static func stream(
        _ executable: URL,
        arguments: [String],
        environment: [String: String],
        currentDirectory: URL? = nil,
        input: Data? = nil,
        handle: ProcessHandle,
        timeout: TimeInterval? = nil,
        killGrace: TimeInterval = 2,
        onStdout: @escaping @Sendable (String) -> Void,
        onStderr: @escaping @Sendable (String) -> Void
    ) async throws -> Int32 {
        let process = handle.process
        process.executableURL = executable
        process.arguments = arguments
        process.environment = environment
        if let currentDirectory { process.currentDirectoryURL = currentDirectory }
        let stdout = Pipe()
        let stderr = Pipe()
        process.standardOutput = stdout
        process.standardError = stderr
        // Written from another thread once the process runs: a pipe holds only 64 KB, and a
        // prompt with a page in it is often more.
        let stdin = input.map { _ in Pipe() }
        process.standardInput = stdin ?? FileHandle.nullDevice

        let inWriter = stdin.flatMap { pipe in input.map { PipeWriter(pipe.fileHandleForWriting, data: $0) } }
        let outReader = PipeReader(stdout.fileHandleForReading, onLine: onStdout)
        let errReader = PipeReader(stderr.fileHandleForReading, onLine: onStderr)
        outReader.start()
        errReader.start()

        let timer = timeout.map { seconds in
            Task {
                try? await Task.sleep(nanoseconds: UInt64(max(0, seconds) * 1_000_000_000))
                if !Task.isCancelled { handle.stop(timedOut: true, grace: killGrace) }
            }
        }
        defer { timer?.cancel() }

        let status: Int32 = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
            // Weak: the handle owns the process, which owns this closure.
            process.terminationHandler = { [weak handle] finished in
                handle?.markFinished()
                // Only what is in the pipes now: a child that outlives the process must not hold this up.
                inWriter?.finish()
                outReader.finish()
                errReader.finish()
                continuation.resume(returning: finished.terminationStatus)
            }
            do {
                // Cancelled or timed out before launch: the process is never started.
                if let reason = handle.endReason { throw Self.error(for: reason, timeout: timeout) }
                try process.run()
                // A stop that arrived while launching had nothing to end yet.
                if handle.wasStopped { handle.terminateNow(grace: killGrace) }
                inWriter?.start()
            } catch {
                process.terminationHandler = nil
                inWriter?.finish()
                outReader.finish()
                errReader.finish()
                continuation.resume(throwing: error)
            }
            }
        } onCancel: {
            handle.stop(grace: killGrace)
        }
        if let reason = handle.endReason { throw Self.error(for: reason, timeout: timeout) }
        return status
    }

    private static func error(for reason: ProcessHandle.EndReason, timeout: TimeInterval?) -> Error {
        if reason == .timedOut, let timeout { return ProcessRunnerError.timedOut(seconds: timeout) }
        return CancellationError()
    }
}

/// Owns one output pipe: reading, line delivery and the final drain all run on one serial queue,
/// so nothing is read or delivered after `finish()` returns, and no read can block.
final class PipeReader: @unchecked Sendable {
    /// FIONREAD from <sys/filio.h>, which Swift does not import.
    private static let fionread: UInt = 0x4004_667F

    private let file: FileHandle
    private let lines: LineReader
    private let queue = DispatchQueue(label: "ProcessRunner.PipeReader")
    private var source: DispatchSourceRead?
    private var finished = false
    private var closed = false

    init(_ file: FileHandle, onLine: @escaping @Sendable (String) -> Void) {
        self.file = file
        self.lines = LineReader(onLine: onLine)
    }

    func start() {
        let fd = file.fileDescriptor
        _ = fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK)
        let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
        source.setEventHandler { [self] in
            guard !finished else { return }
            // Zero bytes on a readable pipe is the end of the output: stop watching it.
            if drainAvailable() == 0 { source.cancel() }
        }
        // Set before resume, so a cancel can never come without it. It runs on the queue.
        source.setCancelHandler { [self] in closeOnce() }
        self.source = source
        source.resume()
    }

    /// Always on the queue: the one place the descriptor is closed.
    private func closeOnce() {
        guard !closed else { return }
        closed = true
        try? file.close()
    }

    /// Takes the last data, delivers the last line and closes the pipe. Never waits for the
    /// write end to close, so a child that outlives the process cannot hold it up.
    func finish() {
        queue.sync {
            guard !finished else { return }
            finished = true
            _ = drainAvailable()
            lines.flush()
            if let source {
                source.setEventHandler(handler: nil)
                source.cancel()   // the cancel handler closes the pipe
                self.source = nil
            } else {
                closeOnce()
            }
        }
    }

    /// Reads the bytes in the pipe at this moment, no more: a child that keeps writing must not
    /// keep this going. The count is known beforehand, so no read waits.
    private func drainAvailable() -> Int {
        guard !closed else { return 0 }
        let fd = file.fileDescriptor
        var remaining: Int32 = 0
        guard ioctl(fd, Self.fionread, &remaining) == 0, remaining > 0 else { return 0 }
        var left = Int(remaining)
        var buffer = [UInt8](repeating: 0, count: min(left, 65536))
        while left > 0 {
            let count = read(fd, &buffer, min(left, buffer.count))
            if count > 0 { lines.consume(Data(buffer[0..<count])); left -= count }
            else if count < 0, errno == EINTR { continue }
            else { break }
        }
        return Int(remaining) - left
    }
}

/// Feeds a process's standard input without ever blocking: a child that does not read it, or
/// closes it, must not leave a thread stuck in write or the process hanging on SIGPIPE.
final class PipeWriter: @unchecked Sendable {
    private let file: FileHandle
    private let data: Data
    private let queue = DispatchQueue(label: "ProcessRunner.PipeWriter")
    private var source: DispatchSourceWrite?
    private var offset = 0
    private var closed = false

    init(_ file: FileHandle, data: Data) {
        self.file = file
        self.data = data
    }

    func start() {
        queue.sync {
            guard !closed else { return }
            let fd = file.fileDescriptor
            _ = fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK)
            _ = fcntl(fd, F_SETNOSIGPIPE, 1)
            guard !data.isEmpty else { return closeOnce() }
            let source = DispatchSource.makeWriteSource(fileDescriptor: fd, queue: queue)
            source.setEventHandler { [self] in writeChunk() }
            source.setCancelHandler { [self] in closeOnce() }
            self.source = source
            source.resume()
        }
    }

    /// Stops writing and closes the pipe; the data not yet written is dropped.
    func finish() {
        queue.sync {
            if let source {
                source.setEventHandler(handler: nil)
                source.cancel()   // the cancel handler closes the pipe
                self.source = nil
            } else {
                closeOnce()
            }
        }
    }

    private func closeOnce() {
        guard !closed else { return }
        closed = true
        try? file.close()
    }

    private func writeChunk() {
        guard !closed else { return }
        let fd = file.fileDescriptor
        while offset < data.count {
            let count = data.withUnsafeBytes { write(fd, $0.baseAddress! + offset, data.count - offset) }
            if count > 0 { offset += count }
            else if count < 0, errno == EINTR { continue }
            else if count < 0, errno == EAGAIN { return }
            else { break }   // EPIPE: the process closed its input
        }
        // All written, or nobody is reading any more: close so the child sees the end of input.
        source?.cancel()
    }
}

/// Splits a byte stream into UTF-8 lines; yt-dlp ends progress updates with \r or \n.
final class LineReader: @unchecked Sendable {
    private let lock = NSLock()
    private var buffer = Data()
    private let onLine: @Sendable (String) -> Void

    init(onLine: @escaping @Sendable (String) -> Void) {
        self.onLine = onLine
    }

    func consume(_ data: Data) {
        guard !data.isEmpty else { return }
        lock.lock()
        buffer.append(data)
        var lines: [String] = []
        while let index = buffer.firstIndex(where: { $0 == 0x0A || $0 == 0x0D }) {
            let lineData = buffer[buffer.startIndex..<index]
            buffer.removeSubrange(buffer.startIndex...index)
            if let line = String(data: lineData, encoding: .utf8), !line.isEmpty { lines.append(line) }
        }
        lock.unlock()
        lines.forEach(onLine)
    }

    func flush() {
        lock.lock()
        let rest = buffer
        buffer.removeAll()
        lock.unlock()
        if let line = String(data: rest, encoding: .utf8), !line.isEmpty { onLine(line) }
    }
}

private final class LineCollector: @unchecked Sendable {
    private let lock = NSLock()
    private var lines: [String] = []

    func append(_ line: String) {
        lock.withLock { lines.append(line) }
    }

    var text: String {
        lock.withLock { lines.joined(separator: "\n") }
    }
}
