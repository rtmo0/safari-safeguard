//
//  MediaDownloadXPC.swift
//  SafeGuardCore
//
//  The interface between the app and MediaService, the unsandboxed XPC
//  service that downloads audio and video with yt-dlp and adds tracks to
//  Music. Payloads cross the connection as JSON so the models stay plain
//  Codable structs.
//

import Foundation

public enum MediaServiceName {
    public static let value = "com.rtmo0.SafeGuard.MediaService"
}

@objc public protocol MediaServiceProtocol {
    /// Queues a download. `request` is a JSON `MediaDownloadRequest`; replies with the job id.
    func enqueue(_ request: Data, reply: @escaping (String) -> Void)
    /// Replies with a JSON `MediaServiceSnapshot`.
    func snapshot(_ reply: @escaping (Data) -> Void)
    func cancel(_ jobID: String)
    func retry(_ jobID: String)
    func retryYouTube(_ jobID: String, session: Data, reply: @escaping (Bool) -> Void)
    func remove(_ jobID: String)
    func clearFinished()
    func reveal(_ jobID: String)
    /// Downloads or refreshes yt-dlp, ffmpeg, ffprobe and deno.
    func updateTools(_ reply: @escaping (String?) -> Void)
}


@frozen public enum MediaKind: String, Codable, Sendable, CaseIterable {
    case audio
    case video
}

@frozen public enum MediaAudioFormat: String, Codable, Sendable, CaseIterable {
    /// AAC in M4A. YouTube serves it directly, so it is not re-encoded.
    case m4a
    case mp3
}

@frozen public enum MediaVideoQuality: String, Codable, Sendable, CaseIterable {
    case best
    case p2160
    case p1080
    case p720

    public var maxHeight: Int? {
        switch self {
        case .best: nil
        case .p2160: 2160
        case .p1080: 1080
        case .p720: 720
        }
    }
}

public struct MediaDownloadRequest: Codable, Sendable {
    public var url: String
    public var kind: MediaKind
    public var audioFormat: MediaAudioFormat
    public var videoQuality: MediaVideoQuality
    public var addToMusic: Bool
    public var playlist: String
    /// Folder for the finished files; nil means ~/Music/SafeGuard or ~/Movies/SafeGuard.
    public var outputFolder: String?

    public init(
        url: String,
        kind: MediaKind,
        audioFormat: MediaAudioFormat = .m4a,
        videoQuality: MediaVideoQuality = .p1080,
        addToMusic: Bool = true,
        playlist: String = "SafeGuard",
        outputFolder: String? = nil
    ) {
        self.url = url
        self.kind = kind
        self.audioFormat = audioFormat
        self.videoQuality = videoQuality
        self.addToMusic = addToMusic
        self.playlist = playlist
        self.outputFolder = outputFolder
    }
}

@frozen public enum MediaJobState: String, Codable, Sendable {
    case queued
    case preparingTools
    case downloading
    case converting
    case addingToMusic
    case finished
    case failed
    case cancelled

    public var isActive: Bool {
        switch self {
        case .queued, .preparingTools, .downloading, .converting, .addingToMusic: true
        case .finished, .failed, .cancelled: false
        }
    }
}

public struct MediaJob: Codable, Sendable, Identifiable, Equatable {
    public var usedYouTubeSession: Bool?
    public var needsAutomaticYouTubeRetry: Bool {
        guard canRetryWithYouTubeSession, usedYouTubeSession != true,
              let url = URL(string: request.url), url.port == nil,
              let message = error?.lowercased().replacingOccurrences(of: "’", with: "'") else { return false }
        return message.contains("sign in to confirm you're not a bot") ||
            message.contains("sign in to confirm you are not a bot")
    }
    public var canRetryWithYouTubeSession: Bool {
        guard state == .failed, let url = URL(string: request.url), url.scheme == "https",
              let host = url.host?.lowercased(), url.user == nil, url.password == nil,
              ["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com", "youtu.be"].contains(host)
        else { return false }
        return usedYouTubeSession == true || error?.localizedCaseInsensitiveContains("sign in to confirm") == true
            || error?.localizedCaseInsensitiveContains("HTTP Error 403: Forbidden") == true
    }
    public var id: String
    public var request: MediaDownloadRequest
    public var title: String?
    public var state: MediaJobState
    /// 0...1 while downloading; nil when unknown.
    public var progress: Double?
    public var speedBytesPerSecond: Double?
    public var outputPath: String?
    public var addedToMusic: Bool
    public var error: String?
    public var createdAt: Date
    public var finishedAt: Date?

    public init(id: String = UUID().uuidString, request: MediaDownloadRequest) {
        self.id = id
        self.request = request
        state = .queued
        addedToMusic = false
        createdAt = Date()
    }

    public static func == (lhs: MediaJob, rhs: MediaJob) -> Bool {
        lhs.id == rhs.id && lhs.title == rhs.title && lhs.state == rhs.state
            && lhs.usedYouTubeSession == rhs.usedYouTubeSession
            && lhs.progress == rhs.progress && lhs.speedBytesPerSecond == rhs.speedBytesPerSecond
            && lhs.outputPath == rhs.outputPath && lhs.addedToMusic == rhs.addedToMusic
            && lhs.error == rhs.error && lhs.finishedAt == rhs.finishedAt
    }
}

public struct MediaToolsStatus: Codable, Sendable, Equatable {
    public var ytDlpVersion: String?
    public var ffmpegInstalled: Bool
    public var denoInstalled: Bool
    public var isUpdating: Bool
    public var lastError: String?
    public var lastUpdated: Date?
    /// The tool being downloaded now and how far along it is: on a slow link
    /// the tools take minutes, and a bare spinner looks stuck.
    public var downloadingTool: String?
    public var downloadedBytes: Int64?
    public var downloadTotalBytes: Int64?
    public var downloadBytesPerSecond: Double?

    public var downloadFraction: Double? {
        guard let done = downloadedBytes, let total = downloadTotalBytes, total > 0 else { return nil }
        return min(Double(done) / Double(total), 1)
    }

    public init(ytDlpVersion: String? = nil, ffmpegInstalled: Bool = false, denoInstalled: Bool = false,
                isUpdating: Bool = false, lastError: String? = nil, lastUpdated: Date? = nil) {
        self.ytDlpVersion = ytDlpVersion
        self.ffmpegInstalled = ffmpegInstalled
        self.denoInstalled = denoInstalled
        self.isUpdating = isUpdating
        self.lastError = lastError
        self.lastUpdated = lastUpdated
    }

    public var isReady: Bool { ytDlpVersion != nil && ffmpegInstalled && denoInstalled }
}

public struct MediaServiceSnapshot: Codable, Sendable, Equatable {
    public var jobs: [MediaJob]
    public var tools: MediaToolsStatus

    public init(jobs: [MediaJob], tools: MediaToolsStatus) {
        self.jobs = jobs
        self.tools = tools
    }
}

/// The link the extension opens to hand a page to the app:
/// `safeguard://media-download?url=<page>&kind=audio|video`.
public enum MediaDownloadLink {
    public static let host = "media-download"
    public static let cancelHost = "media-cancel"

    /// `format` is an audio format (m4a, mp3) or a video quality (best, p2160, p1080, p720);
    /// nil keeps the one in Settings › Media.
    public static func url(for pageURL: String, kind: MediaKind, format: String? = nil) -> URL? {
        var components = URLComponents()
        components.scheme = "safeguard"
        components.host = host
        components.queryItems = [
            URLQueryItem(name: "url", value: pageURL),
            URLQueryItem(name: "kind", value: kind.rawValue),
        ]
        if let format, !format.isEmpty { components.queryItems?.append(URLQueryItem(name: "format", value: format)) }
        return components.url
    }

    public static func parse(_ url: URL) -> (pageURL: String, kind: MediaKind, format: String?)? {
        guard url.scheme?.lowercased() == "safeguard", url.host == host,
              let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems,
              let page = items.first(where: { $0.name == "url" })?.value,
              isDownloadablePage(page) else { return nil }
        let kind = items.first(where: { $0.name == "kind" })?.value.flatMap(MediaKind.init(rawValue:)) ?? .audio
        return (page, kind, items.first(where: { $0.name == "format" })?.value)
    }

    /// A link that stops a download, by its job id.
    public static func cancelURL(jobID: String) -> URL? {
        var components = URLComponents()
        components.scheme = "safeguard"
        components.host = cancelHost
        components.queryItems = [URLQueryItem(name: "id", value: jobID)]
        return components.url
    }

    public static func parseCancel(_ url: URL) -> String? {
        guard url.scheme?.lowercased() == "safeguard", url.host == cancelHost else { return nil }
        let id = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "id" }?.value
        return id?.isEmpty == false ? id : nil
    }

    public static func isDownloadablePage(_ string: String) -> Bool {
        guard let url = URL(string: string), let scheme = url.scheme?.lowercased(),
              scheme == "http" || scheme == "https", url.host?.isEmpty == false else { return false }
        return true
    }
}


/// Turns a callback-style XPC call into an await that always finishes once:
/// with the reply, or with `fallback` when the connection fails first.
public enum XPCCall {
    public static func run<T: Sendable>(
        fallback: T,
        start: (_ fail: @escaping @Sendable (Error) -> Void, _ done: @escaping @Sendable (T) -> Void) -> Bool
    ) async -> T {
        await withCheckedContinuation { continuation in
            let lock = NSLock()
            nonisolated(unsafe) var finished = false
            let finish: @Sendable (T) -> Void = { value in
                lock.lock()
                let first = !finished
                finished = true
                lock.unlock()
                if first { continuation.resume(returning: value) }
            }
            if !start({ _ in finish(fallback) }, finish) { finish(fallback) }
        }
    }
}
