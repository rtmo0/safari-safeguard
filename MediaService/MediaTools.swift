//
//  MediaTools.swift
//  MediaService
//
//  Installs and refreshes the command-line tools MediaService runs:
//  yt-dlp (downloads), ffmpeg and ffprobe (merging, converting, cover art)
//  and deno (the JavaScript runtime yt-dlp needs for YouTube). Every archive
//  is checked against the SHA-256 its publisher lists next to it.
//

import CryptoKit
import Foundation
import SafeGuardCore
import os

enum MediaToolError: LocalizedError {
    case download(String)
    case checksum(String)
    case unpack(String)
    case missing(String)

    var errorDescription: String? {
        switch self {
        case .download(let name): "Could not download \(name)."
        case .checksum(let name): "The checksum of \(name) does not match. The file was discarded."
        case .unpack(let name): "Could not unpack \(name)."
        case .missing(let name): "\(name) is not installed."
        }
    }
}

actor MediaTools {
    static let shared = MediaTools()

    private let log = Logger(subsystem: "com.rtmo0.SafeGuard.MediaService", category: "Tools")
    private let fileManager = FileManager.default

    let supportDirectory: URL
    let binDirectory: URL
    /// yt-dlp's unpacked build: a folder with its program and libraries. The
    /// one-file build unpacked itself on every run, and macOS checked the
    /// unpacked libraries each time: eight seconds before any download began.
    var ytDlpFolder: URL { binDirectory.appendingPathComponent("yt-dlp.dist", isDirectory: true) }
    var ytDlp: URL { ytDlpFolder.appendingPathComponent("yt-dlp_macos") }
    /// Where the one-file build was kept, removed once the folder is in place.
    private var oldYtDlp: URL { binDirectory.appendingPathComponent("yt-dlp") }
    var ffmpeg: URL { binDirectory.appendingPathComponent("ffmpeg") }
    var ffprobe: URL { binDirectory.appendingPathComponent("ffprobe") }
    var deno: URL { binDirectory.appendingPathComponent("deno") }

    private(set) var status = MediaToolsStatus()
    private var installTask: Task<Void, Error>?
    /// The tool download under way, read for its progress.
    private var activeDownload: (name: String, watch: DownloadWatch, started: Date)?

    /// `status` with how far the tool download under way has got.
    var liveStatus: MediaToolsStatus {
        var current = status
        guard let active = activeDownload else { return current }
        let received = active.watch.received
        let elapsed = Date().timeIntervalSince(active.started)
        current.downloadingTool = active.name
        current.downloadedBytes = received
        current.downloadTotalBytes = active.watch.expected
        current.downloadBytesPerSecond = elapsed >= 1 && received > 0 ? Double(received) / elapsed : nil
        return current
    }

    /// yt-dlp must keep up with site changes; it updates itself at most this often.
    private let ytDlpUpdateInterval: TimeInterval = 24 * 60 * 60
    private var stampURL: URL { supportDirectory.appendingPathComponent("tools-updated") }

    init(stagingDirectory: URL? = nil) {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        supportDirectory = stagingDirectory ?? base.appendingPathComponent("SafeGuard", isDirectory: true)
        binDirectory = supportDirectory.appendingPathComponent("MediaTools", isDirectory: true)
    }

    // MARK: Status

    func refreshStatus() async -> MediaToolsStatus {
        var next = status
        next.ytDlpVersion = isExecutable(ytDlp) ? await version(of: ytDlp, arguments: ["--version"]) : nil
        next.ffmpegInstalled = isExecutable(ffmpeg) && isExecutable(ffprobe)
        next.denoInstalled = isExecutable(deno)
        next.lastUpdated = lastUpdate()
        status = next
        return next
    }

    private func version(of tool: URL, arguments: [String]) async -> String? {
        guard let result = try? await ProcessRunner.run(tool, arguments: arguments, environment: environment()),
              result.status == 0 else { return nil }
        return result.stdout.split(separator: "\n").first.map { String($0).trimmingCharacters(in: .whitespaces) }
    }

    private func isExecutable(_ url: URL) -> Bool {
        fileManager.isExecutableFile(atPath: url.path)
    }

    private func lastUpdate() -> Date? {
        (try? fileManager.attributesOfItem(atPath: stampURL.path))?[.modificationDate] as? Date
    }

    /// The environment every tool runs with: our bin folder first, so yt-dlp finds deno and ffmpeg.
    func environment() -> [String: String] {
        var env = ProcessInfo.processInfo.environment
        env["PATH"] = ([binDirectory.path, "/usr/bin", "/bin", "/usr/sbin", "/sbin"]).joined(separator: ":")
        env["LC_ALL"] = "en_US.UTF-8"
        env["PYTHONIOENCODING"] = "utf-8"
        return env
    }

    // MARK: Install and update

    /// Installs whatever is missing and lets yt-dlp update itself once a day.
    func ensureReady() async throws {
        if let installTask { return try await installTask.value }
        let missing = !isExecutable(ytDlp) || !isExecutable(ffmpeg) || !isExecutable(ffprobe) || !isExecutable(deno)
        if missing {
            try await install(force: false)
            return
        }
        if let last = lastUpdate(), Date().timeIntervalSince(last) < ytDlpUpdateInterval { return }
        touchStamp()
        // The unpacked build cannot update itself: a newer release is
        // downloaded instead. A failure leaves the working copy in place.
        if let latest = await latestYtDlpVersion(), latest != (await version(of: ytDlp, arguments: ["--version"])) {
            try? await installYtDlp()
        }
        _ = await refreshStatus()
    }

    /// Downloads every tool again (force) or only the missing ones.
    func install(force: Bool) async throws {
        if let installTask { return try await installTask.value }
        let task = Task { try await performInstall(force: force) }
        installTask = task
        status.isUpdating = true
        status.lastError = nil
        defer {
            installTask = nil
            status.isUpdating = false
        }
        do {
            try await task.value
            touchStamp()
            _ = await refreshStatus()
        } catch {
            status.lastError = error.localizedDescription
            _ = await refreshStatus()
            throw error
        }
    }

    func restoreBundledTools(from archive: URL) async throws {
        let stage = supportDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        defer { try? fileManager.removeItem(at: stage) }
        let result = try await ProcessRunner.run(URL(fileURLWithPath: "/usr/bin/ditto"),
            arguments: ["-x", "-k", archive.path, stage.path], environment: environment())
        let tools = [ytDlp, ffmpeg, ffprobe, deno]
        guard result.status == 0, tools.allSatisfy({ tool in
            isExecutable(stage.appendingPathComponent(tool == ytDlp ? "yt-dlp.dist/yt-dlp_macos" : tool.lastPathComponent))
        }) else { throw MediaToolError.unpack("MediaTools") }
        for tool in tools where !isExecutable(tool) {
            let destination = tool == ytDlp ? ytDlpFolder : tool
            let source = stage.appendingPathComponent(destination.lastPathComponent)
            if fileManager.fileExists(atPath: destination.path) {
                _ = try fileManager.replaceItemAt(destination, withItemAt: source)
            } else {
                try fileManager.moveItem(at: source, to: destination)
            }
        }
    }

    private func performInstall(force: Bool) async throws {
        try fileManager.createDirectory(at: binDirectory, withIntermediateDirectories: true)
        if !force, let archive = Bundle.main.url(forResource: "MediaTools", withExtension: "zip") {
            try await restoreBundledTools(from: archive)
            return
        }

        if force || !isExecutable(ytDlp) {
            try await installYtDlp()
        }
        if force || !isExecutable(deno) {
            let zip = "https://github.com/denoland/deno/releases/latest/download/deno-aarch64-apple-darwin.zip"
            let file = try await download(URL(string: zip)!, name: "deno")
            let sums = try await text(URL(string: zip + ".sha256sum")!, name: "deno checksum")
            try verify(file.location, expected: Self.checksum(in: sums, for: nil), name: "deno")
            try await unzip(file.location, tool: "deno", to: deno)
        }
        let ffmpegTools = [("ffmpeg", ffmpeg), ("ffprobe", ffprobe)].filter { force || !isExecutable($0.1) }
        // The site's "latest" redirects broke (ffprobe's returns 404), so the newest
        // release build is read off its download page; its checksum sits next to it.
        let page = ffmpegTools.isEmpty ? "" : try await text(URL(string: "https://ffmpeg.martin-riedl.de/")!, name: "ffmpeg builds")
        for (tool, destination) in ffmpegTools {
            guard let path = Self.ffmpegReleasePath(in: page, tool: tool),
                  let url = URL(string: "https://ffmpeg.martin-riedl.de" + path) else {
                throw MediaToolError.download(tool)
            }
            let file = try await download(url, name: tool)
            let sums = try await text(url.appendingPathExtension("sha256"), name: "\(tool) checksum")
            try verify(file.location, expected: Self.checksum(in: sums, for: nil), name: tool)
            try await unzip(file.location, tool: tool, to: destination)
        }
    }

    /// Downloads yt-dlp's newest unpacked build and puts its folder in place.
    private func installYtDlp() async throws {
        let base = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/"
        let file = try await download(URL(string: base + "yt-dlp_macos.zip")!, name: "yt-dlp")
        let sums = try await text(URL(string: base + "SHA2-256SUMS")!, name: "yt-dlp checksums")
        try verify(file.location, expected: Self.checksum(in: sums, for: "yt-dlp_macos.zip"), name: "yt-dlp")
        let folder = fileManager.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        defer {
            try? fileManager.removeItem(at: folder)
            try? fileManager.removeItem(at: file.location)
        }
        let result = try await ProcessRunner.run(
            URL(fileURLWithPath: "/usr/bin/ditto"),
            arguments: ["-x", "-k", file.location.path, folder.path],
            environment: environment()
        )
        let program = folder.appendingPathComponent("yt-dlp_macos")
        guard result.status == 0, fileManager.fileExists(atPath: program.path) else { throw MediaToolError.unpack("yt-dlp") }
        try fileManager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: program.path)
        if fileManager.fileExists(atPath: ytDlpFolder.path) { try fileManager.removeItem(at: ytDlpFolder) }
        try fileManager.moveItem(at: folder, to: ytDlpFolder)
        try? fileManager.removeItem(at: oldYtDlp)
        // macOS checks the new libraries on the first run: here, not when a download starts.
        _ = await version(of: ytDlp, arguments: ["--version"])
    }

    /// The newest yt-dlp release, from where GitHub's "latest" leads.
    private func latestYtDlpVersion() async -> String? {
        var request = URLRequest(url: URL(string: "https://github.com/yt-dlp/yt-dlp/releases/latest")!)
        request.httpMethod = "HEAD"
        guard let (_, response) = try? await URLSession.shared.data(for: request),
              let url = (response as? HTTPURLResponse)?.url,
              url.path.contains("/releases/tag/") else { return nil }
        return url.lastPathComponent
    }

    /// The newest Apple silicon release (not snapshot) build of `tool` on the
    /// download page: /download/macos/arm64/<time>_<version>/<tool>.zip, where a
    /// release's version starts with a digit and a snapshot's with "N-".
    static func ffmpegReleasePath(in page: String, tool: String) -> String? {
        let pattern = "/download/macos/arm64/([0-9]+)_[0-9][^/\"]*/\(tool)\\.zip"
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return nil }
        let range = NSRange(page.startIndex..., in: page)
        return regex.matches(in: page, range: range)
            .compactMap { match -> (Int, String)? in
                guard let whole = Range(match.range, in: page), let time = Range(match.range(at: 1), in: page),
                      let stamp = Int(page[time]) else { return nil }
                return (stamp, String(page[whole]))
            }
            .max { $0.0 < $1.0 }?
            .1
    }

    private func download(_ url: URL, name: String) async throws -> (location: URL, finalURL: URL) {
        log.info("Downloading \(name, privacy: .public) from \(url.absoluteString, privacy: .public)")
        let watch = DownloadWatch()
        activeDownload = (name, watch, Date())
        defer { if activeDownload?.watch === watch { activeDownload = nil } }
        do {
            let (temp, response) = try await URLSession.shared.download(from: url, delegate: watch)
            guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode) else {
                throw MediaToolError.download(name)
            }
            // The session deletes its file when this returns; keep a copy we own.
            let kept = fileManager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            try fileManager.moveItem(at: temp, to: kept)
            return (kept, http.url ?? url)
        } catch let error as MediaToolError {
            throw error
        } catch {
            throw MediaToolError.download(name)
        }
    }

    private func text(_ url: URL, name: String) async throws -> String {
        do {
            let (data, response) = try await URLSession.shared.data(from: url)
            guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode),
                  let string = String(data: data, encoding: .utf8) else { throw MediaToolError.download(name) }
            return string
        } catch let error as MediaToolError {
            throw error
        } catch {
            throw MediaToolError.download(name)
        }
    }

    /// The first SHA-256 on the line naming `file`, or in the text when `file` is nil.
    static func checksum(in text: String, for file: String?) -> String? {
        let lines = text.split(whereSeparator: \.isNewline).map(String.init)
        let candidates = file.map { name in lines.filter { $0.hasSuffix(" \(name)") || $0.hasSuffix("*\(name)") } } ?? lines
        for line in candidates {
            if let match = line.firstMatch(of: /[0-9a-fA-F]{64}/) {
                return String(match.output).lowercased()
            }
        }
        return nil
    }

    private func verify(_ file: URL, expected: String?, name: String) throws {
        guard let expected else { throw MediaToolError.checksum(name) }
        guard try Self.sha256(of: file) == expected else {
            try? fileManager.removeItem(at: file)
            throw MediaToolError.checksum(name)
        }
    }

    /// Lowercase hex SHA-256 of a file, read a megabyte at a time.
    static func sha256(of file: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: file)
        defer { try? handle.close() }
        var hasher = SHA256()
        while let chunk = try handle.read(upToCount: 1 << 20), !chunk.isEmpty {
            hasher.update(data: chunk)
        }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }

    private func unzip(_ archive: URL, tool: String, to destination: URL) async throws {
        let folder = fileManager.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        defer {
            try? fileManager.removeItem(at: folder)
            try? fileManager.removeItem(at: archive)
        }
        let result = try await ProcessRunner.run(
            URL(fileURLWithPath: "/usr/bin/ditto"),
            arguments: ["-x", "-k", archive.path, folder.path],
            environment: environment()
        )
        guard result.status == 0 else { throw MediaToolError.unpack(tool) }
        let enumerator = fileManager.enumerator(at: folder, includingPropertiesForKeys: nil)
        while let item = enumerator?.nextObject() as? URL {
            if item.lastPathComponent == tool {
                try place(item, at: destination)
                return
            }
        }
        throw MediaToolError.unpack(tool)
    }

    private func place(_ file: URL, at destination: URL) throws {
        if fileManager.fileExists(atPath: destination.path) {
            try fileManager.removeItem(at: destination)
        }
        try fileManager.moveItem(at: file, to: destination)
        try fileManager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: destination.path)
        // Files we download ourselves carry no quarantine flag, but clear it in case a copy did.
        removexattr(destination.path, "com.apple.quarantine", 0)
    }

    private func touchStamp() {
        try? fileManager.createDirectory(at: supportDirectory, withIntermediateDirectories: true)
        fileManager.createFile(atPath: stampURL.path, contents: Data())
        try? fileManager.setAttributes([.modificationDate: Date()], ofItemAtPath: stampURL.path)
    }
}

/// Keeps hold of a tool download's task so its byte counts can be read while it runs.
private final class DownloadWatch: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    private let task = OSAllocatedUnfairLock<URLSessionTask?>(initialState: nil)

    func urlSession(_ session: URLSession, didCreateTask task: URLSessionTask) {
        self.task.withLock { $0 = task }
    }

    var received: Int64 { task.withLock { $0?.countOfBytesReceived } ?? 0 }

    /// The archive's size once the server has said it; nil before that.
    var expected: Int64? {
        let total = task.withLock { $0?.countOfBytesExpectedToReceive } ?? 0
        return total > 0 ? total : nil
    }
}
