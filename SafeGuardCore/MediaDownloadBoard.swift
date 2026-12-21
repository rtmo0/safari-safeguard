//
//  MediaDownloadBoard.swift
//  SafeGuardCore
//
//  The app's downloads, posted to the app group so the Safari popup can
//  show how a download it started is going.
//

import Foundation

public enum MediaDownloadBoard {
    private static let key = "safeguard.mediaDownloads.v1"

    /// Called by the app whenever the jobs change. Keeps running jobs and
    /// those that ended in the last ten minutes.
    public static func publish(_ jobs: [MediaJob]) {
        guard let defaults = UserDefaults(suiteName: GroupIdentifier.shared.value) else { return }
        let cutoff = Date().addingTimeInterval(-600)
        let items: [[String: Any]] = jobs
            .filter { $0.state.isActive || ($0.finishedAt ?? $0.createdAt) > cutoff }
            .prefix(10)
            .map { job in
                [
                    "id": job.id,
                    "url": job.request.url,
                    "kind": job.request.kind.rawValue,
                    "title": job.title ?? "",
                    "state": job.state.rawValue,
                    "progress": job.progress ?? -1,
                    "error": job.error ?? "",
                    "addedToMusic": job.addedToMusic,
                    "usedYouTubeSession": job.usedYouTubeSession == true,
                    "createdAt": job.createdAt.timeIntervalSince1970 * 1000,
                ]
            }
        defaults.set(items, forKey: key)
    }

    /// Read by the extension's native handler for the popup.
    public static func read() -> [[String: Any]] {
        guard let defaults = UserDefaults(suiteName: GroupIdentifier.shared.value) else { return [] }
        defaults.synchronize()
        return defaults.array(forKey: key) as? [[String: Any]] ?? []
    }
}
