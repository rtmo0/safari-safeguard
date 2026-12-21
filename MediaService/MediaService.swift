//
//  MediaService.swift
//  MediaService
//

import Foundation
import SafeGuardCore

final class MediaService: NSObject, MediaServiceProtocol {
    private let queue = MediaQueue.shared
    private let encoder = JSONEncoder()

    func enqueue(_ request: Data, reply: @escaping (String) -> Void) {
        guard let decoded = try? JSONDecoder().decode(MediaDownloadRequest.self, from: request),
              MediaDownloadLink.isDownloadablePage(decoded.url) else {
            reply("")
            return
        }
        Task { reply(await queue.enqueue(decoded)) }
    }

    func snapshot(_ reply: @escaping (Data) -> Void) {
        Task { [encoder] in
            let snapshot = await queue.snapshot()
            reply((try? encoder.encode(snapshot)) ?? Data())
        }
    }

    func cancel(_ jobID: String) { Task { await queue.cancel(jobID) } }
    func retry(_ jobID: String) { Task { await queue.retry(jobID) } }
    func retryYouTube(_ jobID: String, session: Data, reply: @escaping (Bool) -> Void) {
        Task { reply(await queue.retryYouTube(jobID, session: session)) }
    }
    func remove(_ jobID: String) { Task { await queue.remove(jobID) } }
    func clearFinished() { Task { await queue.clearFinished() } }

    func reveal(_ jobID: String) {
        Task {
            guard let path = await queue.outputPath(of: jobID),
                  FileManager.default.fileExists(atPath: path) else { return }
            _ = try? await ProcessRunner.run(URL(fileURLWithPath: "/usr/bin/open"), arguments: ["-R", path],
                                             environment: ProcessInfo.processInfo.environment)
        }
    }

    func updateTools(_ reply: @escaping (String?) -> Void) {
        Task {
            do {
                try await MediaTools.shared.install(force: true)
                reply(nil)
            } catch {
                reply(error.localizedDescription)
            }
        }
    }
}
