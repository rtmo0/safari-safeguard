//
//  MediaQueue.swift
//  MediaService
//
//  Runs downloads two at a time and keeps the job list, which survives a
//  service restart in jobs.json.
//

import Foundation
import SafeGuardCore
import os.log
import XPC

actor MediaQueue {
    static let shared = MediaQueue()

    private let log = Logger(subsystem: "com.rtmo0.SafeGuard.MediaService", category: "Queue")
    private let maxConcurrent = 2
    private let historyLimit = 100

    private var jobs: [MediaJob] = []
    private var running: [String: ProcessHandle] = [:]
    private var sessions: [String: Data] = [:]
    /// Per job: which of its streams is downloading (a video comes as picture,
    /// then sound) and how far the current one had got.
    private var streams: [String: (index: Int, last: Double)] = [:]
    private var loaded = false

    private var historyURL: URL {
        MediaTools.shared.supportDirectory.appendingPathComponent("media-jobs.json")
    }

    // MARK: Public API

    func enqueue(_ request: MediaDownloadRequest) async -> String {
        await loadIfNeeded()
        let job = MediaJob(request: request)
        jobs.insert(job, at: 0)
        await save()
        pump()
        return job.id
    }

    func snapshot() async -> MediaServiceSnapshot {
        await loadIfNeeded()
        let tools = await MediaTools.shared.liveStatus
        // A job waiting for the tools shows how far their download has got.
        let shown = jobs.map { job -> MediaJob in
            guard job.state == .preparingTools else { return job }
            var job = job
            job.progress = tools.downloadFraction
            job.speedBytesPerSecond = tools.downloadBytesPerSecond
            return job
        }
        return MediaServiceSnapshot(jobs: shown, tools: tools)
    }

    func cancel(_ id: String) async {
        sessions[id] = nil
        if let handle = running[id] {
            handle.cancel()
            // Shown as cancelled at once, whatever step it was at (getting the
            // tools can take a while); the stopped run can no longer change it.
            update(id) { job in
                guard job.state.isActive else { return }
                job.state = .cancelled
                job.progress = nil
                job.speedBytesPerSecond = nil
                job.finishedAt = Date()
            }
            await save()
        } else {
            update(id) { job in
                guard job.state.isActive else { return }
                job.state = .cancelled
                job.finishedAt = Date()
            }
            await save()
        }
    }

    func retryYouTube(_ id: String, session: Data) async -> Bool {
        await loadIfNeeded()
        guard running[id] == nil, let job = jobs.first(where: { $0.id == id }),
              job.canRetryWithYouTubeSession, YouTubeSession.isValid(session) else { return false }
        sessions[id] = session
        await retry(id)
        return true
    }

    func retry(_ id: String) async {
        let authenticated = sessions[id] != nil
        update(id) { job in
            guard !job.state.isActive else { return }
            job.usedYouTubeSession = authenticated
            job.createdAt = Date()
            job.state = .queued
            job.progress = nil
            job.error = nil
            job.finishedAt = nil
        }
        await save()
        pump()
    }

    func remove(_ id: String) async {
        sessions[id] = nil
        running[id]?.cancel()
        jobs.removeAll { $0.id == id }
        await save()
    }

    func clearFinished() async {
        jobs.removeAll { !$0.state.isActive }
        await save()
    }

    func outputPath(of id: String) -> String? {
        jobs.first { $0.id == id }?.outputPath
    }

    // MARK: Scheduling

    private func pump() {
        while running.count < maxConcurrent,
              let next = jobs.last(where: { $0.state == .queued && running[$0.id] == nil }) {
            let handle = ProcessHandle()
            running[next.id] = handle
            if running.count == 1 { xpc_transaction_begin() }
            Task { await self.run(next.id, handle: handle) }
        }
    }

    private func finish(_ id: String) async {
        streams[id] = nil
        running[id] = nil
        if running.isEmpty { xpc_transaction_end() }
        await save()
        pump()
    }

    // MARK: One job

    private func run(_ id: String, handle: ProcessHandle) async {
        let session = sessions.removeValue(forKey: id)
        guard let job = jobs.first(where: { $0.id == id }) else { return await finish(id) }
        let tools = MediaTools.shared

        update(id) { $0.state = .preparingTools }
        do {
            try await tools.ensureReady()
        } catch {
            fail(id, error.localizedDescription)
            return await finish(id)
        }
        if handle.isCancelled { return await cancelled(id) }

        let outputFolder = folder(for: job.request)
        do {
            try FileManager.default.createDirectory(at: outputFolder, withIntermediateDirectories: true)
        } catch {
            fail(id, "Could not create \(outputFolder.path).")
            return await finish(id)
        }

        let ytDlp = await tools.ytDlp
        var arguments = YtDlpArguments.make(for: job.request, outputFolder: outputFolder,
                                             toolsFolder: tools.binDirectory,
                                             tempFolder: tools.supportDirectory.appendingPathComponent("MediaTemp"))
        let environment = await tools.environment()
        // No percentage until bytes flow: yt-dlp first reads the page, which
        // on YouTube takes a while, and a 0% standing still looks stuck.
        update(id) { $0.state = .downloading; $0.progress = nil }
        streams[id] = (0, 0)
        let isVideo = job.request.kind == .video

        let errors = ErrorCollector()
        let status: Int32
        do {
            status = try await TemporaryMediaFile.withFile(session) { file in
                if let file { arguments.insert(contentsOf: ["--cookies", file.path], at: 0) }
                return try await ProcessRunner.stream(
                    ytDlp, arguments: arguments, environment: environment, handle: handle,
                    onStdout: { line in Task { await self.handleOutput(line, for: id, isVideo: isVideo) } },
                    onStderr: { line in errors.append(line) }
                )
            }
        } catch {
            streams[id] = nil
            if error is CancellationError || handle.isCancelled { return await cancelled(id) }
            fail(id, session == nil ? error.localizedDescription : "YouTube session unavailable.")
            return await finish(id)
        }
        // Output lines are delivered through tasks; let them land before reading the job.
        try? await Task.sleep(nanoseconds: 200_000_000)
        streams[id] = nil
        if handle.isCancelled { return await cancelled(id) }

        guard status == 0, let path = jobs.first(where: { $0.id == id })?.outputPath,
              FileManager.default.fileExists(atPath: path) else {
            fail(id, session == nil ? (errors.summary ?? "yt-dlp stopped with code \(status).") :
                (errors.summary?.localizedCaseInsensitiveContains("sign in to confirm") == true
                 ? "YouTube: Sign in to confirm you’re not a bot." : "YouTube download failed with the selected session."))
            return await finish(id)
        }

        if job.request.kind == .audio, job.request.addToMusic {
            update(id) { $0.state = .addingToMusic; $0.progress = nil }
            if let outcome = await MusicLibrary.add(path, playlist: job.request.playlist) {
                update(id) { job in
                    job.outputPath = outcome.path
                    job.addedToMusic = true
                    job.error = outcome.note
                }
            } else {
                update(id) { $0.error = "The file was saved but could not be added to Music." }
            }
        }

        // Cancelled while it was being added to Music: it stays cancelled.
        if handle.isCancelled { return await cancelled(id) }

        update(id) { job in
            job.state = .finished
            job.progress = 1
            job.speedBytesPerSecond = nil
            job.finishedAt = Date()
        }
        log.info("Finished \(id, privacy: .public)")
        await finish(id)
    }

    private func handleOutput(_ line: String, for id: String, isVideo: Bool) {
        // Joining picture and sound, or converting the sound: past downloading.
        if line.hasPrefix("[Merger]") || line.hasPrefix("[ExtractAudio]") || line.hasPrefix("[VideoConvertor]") {
            update(id) { job in
                if job.state == .downloading { job.state = .converting; job.progress = nil }
            }
            return
        }
        if line.hasPrefix("SPTITLE ") {
            let title = String(line.dropFirst("SPTITLE ".count))
            update(id) { if $0.title == nil || $0.title == "NA" { $0.title = title } }
        } else if line.hasPrefix("SPFILE ") {
            let path = String(line.dropFirst("SPFILE ".count))
            update(id) { $0.outputPath = path; $0.state = .converting }
        } else if line.hasPrefix("SPPROG ") {
            let fields = line.dropFirst("SPPROG ".count).split(separator: " ").map { Double($0) }
            guard fields.count >= 4 else { return }
            let done = fields[0]
            let total = fields[1] ?? fields[2]
            guard let done, let total, total > 0 else { return }
            let fraction = min(1, done / total)
            // A new stream starts back at the beginning: the picture is done,
            // the sound is coming. One bar for both: picture 0–90%, sound the rest.
            var stream = streams[id] ?? (0, 0)
            if fraction < stream.last - 0.5 { stream.index += 1 }
            stream.last = fraction
            streams[id] = stream
            let overall = isVideo ? (stream.index == 0 ? fraction * 0.9 : 0.9 + fraction * 0.1) : fraction
            update(id) { job in
                guard job.state == .downloading else { return }
                job.progress = min(overall, 0.99)
                job.speedBytesPerSecond = fields[3]
            }
        }
    }

    private func folder(for request: MediaDownloadRequest) -> URL {
        if let custom = request.outputFolder, !custom.isEmpty {
            return URL(fileURLWithPath: (custom as NSString).expandingTildeInPath, isDirectory: true)
        }
        let home = FileManager.default.homeDirectoryForCurrentUser
        return request.kind == .audio
            ? home.appendingPathComponent("Music/SafeGuard", isDirectory: true)
            : home.appendingPathComponent("Movies/SafeGuard", isDirectory: true)
    }

    private func cancelled(_ id: String) async {
        update(id) { job in
            job.state = .cancelled
            job.speedBytesPerSecond = nil
            job.finishedAt = Date()
        }
        await finish(id)
    }

    private func fail(_ id: String, _ message: String) {
        log.error("Job \(id, privacy: .public) failed: \(message, privacy: .private)")
        update(id) { job in
            job.state = .failed
            job.error = message
            job.speedBytesPerSecond = nil
            job.finishedAt = Date()
        }
    }

    private func update(_ id: String, _ change: (inout MediaJob) -> Void) {
        guard let index = jobs.firstIndex(where: { $0.id == id }) else { return }
        // A cancelled run's last output and its failure do not bring it back.
        if jobs[index].state == .cancelled, running[id]?.isCancelled == true { return }
        change(&jobs[index])
    }

    // MARK: Persistence

    private func loadIfNeeded() async {
        guard !loaded else { return }
        loaded = true
        // A fresh service has no download running: whatever is here is left from a crash.
        TemporaryMediaFile.sweep(olderThan: 0)
        _ = await MediaTools.shared.refreshStatus()
        guard let data = try? Data(contentsOf: historyURL),
              let saved = try? JSONDecoder().decode([MediaJob].self, from: data) else { return }
        // Jobs that were running when the service stopped did not finish.
        jobs = saved.map { job in
            var job = job
            if job.state.isActive {
                job.state = .failed
                job.error = "Interrupted. Use Retry to start again."
            }
            return job
        }
    }

    private func save() async {
        if jobs.count > historyLimit {
            jobs = Array(jobs.prefix(historyLimit))
        }
        let url = historyURL
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        if let data = try? JSONEncoder().encode(jobs) {
            try? data.write(to: url, options: .atomic)
        }
    }
}

/// Keeps yt-dlp's error lines; the last ERROR line is what the user needs.
private final class ErrorCollector: @unchecked Sendable {
    private let lock = NSLock()
    private var lines: [String] = []

    func append(_ line: String) {
        lock.lock(); defer { lock.unlock() }
        lines.append(line)
        if lines.count > 200 { lines.removeFirst(lines.count - 200) }
    }

    var summary: String? {
        lock.lock(); defer { lock.unlock() }
        if let error = lines.last(where: { $0.hasPrefix("ERROR:") }) {
            return String(error.dropFirst("ERROR:".count)).trimmingCharacters(in: .whitespaces)
        }
        return lines.last
    }
}

enum TemporaryMediaFile {
    /// Folders older than this are leftovers of a crash; no download needs its file that long.
    static let staleAfter: TimeInterval = 15 * 60

    static func base(_ root: URL) -> URL { root.appendingPathComponent("SafeGuardSessions", isDirectory: true) }

    /// Folders of downloads running now. Their modification date does not move while yt-dlp works,
    /// so age alone would let a second download's sweep delete a long first one.
    private static let activeLock = NSLock()
    nonisolated(unsafe) private static var active = Set<String>()

    private static func setActive(_ directory: URL, _ on: Bool) {
        activeLock.lock(); defer { activeLock.unlock() }
        let path = directory.standardizedFileURL.path
        if on { active.insert(path) } else { active.remove(path) }
    }

    private static func isActive(_ directory: URL) -> Bool {
        activeLock.lock(); defer { activeLock.unlock() }
        return active.contains(directory.standardizedFileURL.path)
    }

    /// Removes session folders a crashed or killed service left behind.
    static func sweep(root: URL = FileManager.default.temporaryDirectory, olderThan age: TimeInterval = staleAfter) {
        let fm = FileManager.default
        let entries = (try? fm.contentsOfDirectory(at: base(root), includingPropertiesForKeys: [.contentModificationDateKey])) ?? []
        for entry in entries where !isActive(entry) {
            let modified = (try? entry.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            if Date().timeIntervalSince(modified) >= age { try? fm.removeItem(at: entry) }
        }
    }

    static func withFile<T>(_ data: Data?, root: URL = FileManager.default.temporaryDirectory,
                            operation: (URL?) async throws -> T) async throws -> T {
        guard let data else { return try await operation(nil) }
        let fm = FileManager.default
        sweep(root: root)
        try fm.createDirectory(at: base(root), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let directory = base(root).appendingPathComponent(UUID().uuidString, isDirectory: true)
        try fm.createDirectory(at: directory, withIntermediateDirectories: false,
                               attributes: [.posixPermissions: 0o700])
        setActive(directory, true)
        defer {
            try? fm.removeItem(at: directory)
            setActive(directory, false)
        }
        let file = directory.appendingPathComponent("session.txt")
        try data.write(to: file, options: .withoutOverwriting)
        try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
        return try await operation(file)
    }
}

enum YouTubeSession {
    static func isValid(_ data: Data) -> Bool {
        guard data.count <= 512 * 1024, let text = String(data: data, encoding: .utf8),
              text.hasPrefix("# Netscape HTTP Cookie File") || text.hasPrefix("# HTTP Cookie File") else { return false }
        var found = false
        for line in text.split(whereSeparator: \.isNewline) {
            let row = line.hasPrefix("#HttpOnly_") ? line.dropFirst(10) : line[...]
            if row.hasPrefix("#") { continue }
            let fields = row.split(separator: "\t", omittingEmptySubsequences: false)
            guard fields.count == 7, let expiry = Int64(fields[4]),
                  [".youtube.com", "youtube.com", "www.youtube.com", "music.youtube.com", "m.youtube.com"].contains(String(fields[0]).lowercased())
            else { return false }
            if !fields[6].isEmpty && (expiry == 0 || Double(expiry) > Date().timeIntervalSince1970) { found = true }
        }
        return found
    }
}

enum YtDlpArguments {
    static func make(for request: MediaDownloadRequest, outputFolder: URL, toolsFolder: URL, tempFolder: URL) -> [String] {
        var args = [
            "--ignore-config",
            "--no-playlist",
            "--newline",
            "--progress",
            "--no-simulate",
            "--no-mtime",
            "--embed-metadata",
            "--embed-thumbnail",
            "--convert-thumbnails", "jpg",
            "--ffmpeg-location", toolsFolder.path,
            "--paths", outputFolder.path,
            "--paths", "temp:\(tempFolder.path)",
            "--output", "%(title).180B.%(ext)s",
            "--print", "before_dl:SPTITLE %(title)s",
            "--print", "after_move:SPFILE %(filepath)s",
            "--progress-template",
            "download:SPPROG %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s %(progress.speed)s",
        ]
        switch request.kind {
        case .audio:
            args += [
                "--format", "bestaudio[ext=m4a]/bestaudio/best",
                "--extract-audio",
                "--audio-format", request.audioFormat.rawValue,
                "--audio-quality", "0",
                // Square cover art: cut the middle of the 16:9 thumbnail.
                "--postprocessor-args",
                "ThumbnailsConvertor+ffmpeg_o:-c:v mjpeg -qmin 1 -qscale:v 1 -vf crop=\"'if(gt(ih,iw),iw,ih)':'if(gt(iw,ih),ih,iw)'\"",
                // Videos without music metadata: the channel stands in for the artist.
                "--parse-metadata", "%(artist,creator,uploader,channel)s:%(meta_artist)s",
            ]
        case .video:
            var sort = ["vcodec:h264", "acodec:aac"]
            if let height = request.videoQuality.maxHeight {
                sort.insert("res:\(height)", at: 0)
            }
            args += [
                "--format", "bestvideo*+bestaudio/best",
                "--format-sort", sort.joined(separator: ","),
                "--merge-output-format", "mp4",
            ]
        }
        args.append("--")
        args.append(request.url)
        return args
    }
}
