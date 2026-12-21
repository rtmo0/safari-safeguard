//
//  MediaDownloadManager.swift
//  Safe Guard
//
//  The app's side of media downloads: holds the connection to MediaService,
//  mirrors its job list for the Downloads window and posts a notification
//  when a download finishes.
//

import Foundation
import SafeGuardCore
import SwiftUI
import UserNotifications

enum MediaSettings {
    static let audioFormatKey = "media.audioFormat"
    static let videoQualityKey = "media.videoQuality"
    static let addToMusicKey = "media.addToMusic"
    static let playlistKey = "media.playlist"
    static let notifyKey = "media.notify"
    static let folderKey = "media.folder"

    static func request(for url: String, kind: MediaKind, defaults: UserDefaults = .standard) -> MediaDownloadRequest {
        MediaDownloadRequest(
            url: url,
            kind: kind,
            audioFormat: defaults.string(forKey: audioFormatKey).flatMap(MediaAudioFormat.init(rawValue:)) ?? .m4a,
            videoQuality: defaults.string(forKey: videoQualityKey).flatMap(MediaVideoQuality.init(rawValue:)) ?? .p1080,
            addToMusic: defaults.object(forKey: addToMusicKey) as? Bool ?? true,
            playlist: (defaults.string(forKey: playlistKey) ?? "SafeGuard").trimmingCharacters(in: .whitespacesAndNewlines),
            outputFolder: defaults.string(forKey: folderKey).flatMap { $0.isEmpty ? nil : $0 }
        )
    }
}

@MainActor
final class MediaDownloadManager: ObservableObject {
    static let shared = MediaDownloadManager()

    @Published private(set) var jobs: [MediaJob] = []
    @Published private(set) var tools = MediaToolsStatus()
    @Published private(set) var serviceError: String?
    @Published private(set) var isUpdatingTools = false
    private static let sessionKey = "media.youtube.readOnlyBookmark"
    @Published private(set) var hasYouTubeFile = UserDefaults.standard.data(forKey: MediaDownloadManager.sessionKey) != nil

    func forgetYouTubeFile() {
        UserDefaults.standard.removeObject(forKey: Self.sessionKey)
        hasYouTubeFile = false
    }

    func retryWithSavedFile(_ job: MediaJob) {
        guard job.canRetryWithYouTubeSession,
              let bookmark = UserDefaults.standard.data(forKey: Self.sessionKey) else { return }
        do {
            var stale = false
            let file = try URL(resolvingBookmarkData: bookmark, options: [.withSecurityScope, .withoutUI, .withoutMounting],
                               relativeTo: nil, bookmarkDataIsStale: &stale)
            guard file.startAccessingSecurityScopedResource() else { throw CocoaError(.fileReadNoPermission) }
            defer { file.stopAccessingSecurityScopedResource() }
            submitYouTubeFile(file, job: job, remember: stale)
        } catch {
            forgetYouTubeFile()
            serviceError = String(localized: "The saved YouTube file is unavailable. Choose it again.")
        }
    }

    private var connection: NSXPCConnection?
    private var pollTask: Task<Void, Never>?
    private var visibleViews = 0
    private var knownStates: [String: MediaJobState] = [:]
    private var hasLoaded = false
    private var recentEnqueues: [String: Date] = [:]

    private let notificationDelegate = MediaNotificationDelegate()

    private init() {
        UNUserNotificationCenter.current().delegate = notificationDelegate
    }

    var activeCount: Int { jobs.filter { $0.state.isActive }.count }

    // MARK: Actions

    /// `format`, from Safari's popup, overrides the audio format or video quality in Settings.
    func enqueue(url: String, kind: MediaKind, format: String? = nil) {
        let trimmed = url.trimmingCharacters(in: .whitespacesAndNewlines)
        var request = MediaSettings.request(for: trimmed, kind: kind)
        if let format {
            if kind == .audio, let audio = MediaAudioFormat(rawValue: format) { request.audioFormat = audio }
            if kind == .video, let quality = MediaVideoQuality(rawValue: format) { request.videoQuality = quality }
        }
        guard MediaDownloadLink.isDownloadablePage(trimmed),
              let data = try? JSONEncoder().encode(request) else {
            serviceError = String(localized: "This is not a web page link.")
            return
        }
        // The same link can arrive twice (the URL reaches both the scene and
        // the app delegate); one download is enough.
        let key = "\(kind.rawValue) \(trimmed)"
        if let last = recentEnqueues[key], Date().timeIntervalSince(last) < 5 { return }
        recentEnqueues = recentEnqueues.filter { Date().timeIntervalSince($0.value) < 5 }
        recentEnqueues[key] = Date()
        requestNotificationPermissionIfNeeded()
        proxy()?.enqueue(data) { [weak self] id in
            Task { @MainActor in
                guard let self else { return }
                if id.isEmpty { self.serviceError = String(localized: "Safe Guard could not queue this link.") }
                await self.refresh()
                self.startPolling()
            }
        }
    }

    func cancel(_ job: MediaJob) { cancel(id: job.id) }
    func cancel(id: String) { proxy()?.cancel(id); refreshSoon() }
    func retry(_ job: MediaJob) { proxy()?.retry(job.id); refreshSoon(); startPolling() }
    func retryWithYouTubeSession(_ job: MediaJob) {
        guard job.canRetryWithYouTubeSession else { return }
        let panel = NSOpenPanel()
        panel.title = String(localized: "YouTube session")
        let remember = NSButton(checkboxWithTitle: String(localized: "Remember this file for future YouTube retries"), target: nil, action: nil)
        remember.state = .off
        remember.sizeToFit()
        panel.accessoryView = remember
        panel.isAccessoryViewDisclosed = true
        panel.message = String(localized: "Choose your YouTube-only cookies.txt (Netscape format). SafeGuard will retry this download once and delete the temporary copy.")
        panel.prompt = String(localized: "Retry")
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let file = panel.url else { return }
        let scoped = file.startAccessingSecurityScopedResource()
        defer { if scoped { file.stopAccessingSecurityScopedResource() } }
        submitYouTubeFile(file, job: job, remember: remember.state == .on)
    }

    private func submitYouTubeFile(_ file: URL, job: MediaJob, remember: Bool) {
        guard job.canRetryWithYouTubeSession else { return }
        let invalid = String(localized: "Choose an unexpired YouTube-only cookies.txt file up to 512 KB.")
        guard let info = try? file.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]),
              info.isRegularFile == true, let size = info.fileSize, size > 0, size <= 512 * 1024,
              let data = try? Data(contentsOf: file) else { serviceError = invalid; return }
        let bookmark = remember ? try? file.bookmarkData(options: [.withSecurityScope, .securityScopeAllowOnlyReadAccess],
                                                         includingResourceValuesForKeys: nil, relativeTo: nil) : nil
        proxy()?.retryYouTube(job.id, session: data) { [weak self] accepted in
            Task { @MainActor in
                guard let self else { return }
                guard accepted else { self.serviceError = invalid; return }
                self.serviceError = nil
                if let bookmark {
                    UserDefaults.standard.set(bookmark, forKey: Self.sessionKey)
                    self.hasYouTubeFile = true
                } else if remember {
                    self.serviceError = String(localized: "Retry started, but access to the file could not be saved.")
                }
                self.refreshSoon()
                self.startPolling()
            }
        }
    }
    func remove(_ job: MediaJob) { proxy()?.remove(job.id); refreshSoon() }
    func clearFinished() { proxy()?.clearFinished(); refreshSoon() }
    func reveal(_ job: MediaJob) { proxy()?.reveal(job.id) }

    func updateTools() {
        isUpdatingTools = true
        serviceError = nil
        startPolling()
        proxy()?.updateTools { [weak self] error in
            Task { @MainActor in
                self?.isUpdatingTools = false
                self?.serviceError = error
                await self?.refresh()
            }
        }
    }

    /// The Downloads window and the Media settings pane keep the list live while shown.
    func viewAppeared() {
        visibleViews += 1
        startPolling()
    }

    func viewDisappeared() {
        visibleViews = max(0, visibleViews - 1)
    }

    // MARK: Connection

    private func proxy() -> MediaServiceProtocol? {
        if connection == nil {
            let connection = NSXPCConnection(serviceName: MediaServiceName.value)
            connection.remoteObjectInterface = NSXPCInterface(with: MediaServiceProtocol.self)
            connection.invalidationHandler = { [weak self] in
                Task { @MainActor in self?.connection = nil }
            }
            connection.interruptionHandler = { [weak self] in
                Task { @MainActor in self?.serviceError = String(localized: "The download service stopped. Running downloads were interrupted.") }
            }
            connection.resume()
            self.connection = connection
        }
        return connection?.remoteObjectProxyWithErrorHandler { [weak self] error in
            Task { @MainActor in self?.serviceError = error.localizedDescription }
        } as? MediaServiceProtocol
    }

    func refresh() async {
        guard let proxy = proxy() else { return }
        let data: Data = await withCheckedContinuation { continuation in
            proxy.snapshot { continuation.resume(returning: $0) }
        }
        guard let snapshot = try? JSONDecoder().decode(MediaServiceSnapshot.self, from: data) else { return }
        notifyTransitions(snapshot.jobs)
        if snapshot.jobs != jobs || !hasLoaded {
            jobs = snapshot.jobs
            MediaDownloadBoard.publish(snapshot.jobs)
        }
        if snapshot.tools != tools { tools = snapshot.tools }
        hasLoaded = true
    }

    private func refreshSoon() {
        Task { await refresh() }
    }

    private func startPolling() {
        guard pollTask == nil else { return }
        pollTask = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                await self.refresh()
                let keepGoing = self.visibleViews > 0 || self.activeCount > 0 || self.isUpdatingTools
                if !keepGoing { break }
                try? await Task.sleep(nanoseconds: 500_000_000)
            }
            self?.pollTask = nil
        }
    }

    // MARK: Notifications

    private func notifyTransitions(_ next: [MediaJob]) {
        defer { knownStates = Dictionary(next.map { ($0.id, $0.state) }, uniquingKeysWith: { a, _ in a }) }
        // The first load reports history, not news.
        guard hasLoaded else { return }
        guard UserDefaults.standard.object(forKey: MediaSettings.notifyKey) as? Bool ?? true else { return }
        for job in next {
            guard let previous = knownStates[job.id], previous.isActive, !job.state.isActive else { continue }
            switch job.state {
            case .finished: post(job, title: job.addedToMusic ? String(localized: "Added to Music") : String(localized: "Download Finished"))
            case .failed: post(job, title: String(localized: "Download Failed"))
            default: break
            }
        }
    }

    private func post(_ job: MediaJob, title: String) {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = job.title ?? job.request.url
        if job.state == .failed, let error = job.error { content.body += "\n" + error }
        if job.state == .finished, let path = job.outputPath {
            content.body += "\n" + (path as NSString).abbreviatingWithTildeInPath
            content.userInfo = ["path": path]
        }
        let request = UNNotificationRequest(identifier: "media-\(job.id)", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request)
    }

    private func requestNotificationPermissionIfNeeded() {
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }
}


/// A click on a download notification shows the file in Finder, or opens
/// Downloads when there is no file (a failure).
final class MediaNotificationDelegate: NSObject, UNUserNotificationCenterDelegate {
    func userNotificationCenter(_ center: UNUserNotificationCenter,
                                didReceive response: UNNotificationResponse,
                                withCompletionHandler completionHandler: @escaping () -> Void) {
        let path = response.notification.request.content.userInfo["path"] as? String
        DispatchQueue.main.async {
            if let path, FileManager.default.fileExists(atPath: path) {
                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
            } else {
                AppWindows.downloads()
            }
            completionHandler()
        }
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter,
                                willPresent notification: UNNotification,
                                withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .sound])
    }
}
