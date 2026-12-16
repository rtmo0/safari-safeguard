//
//  main.swift
//  MediaService
//
//  An unsandboxed XPC service inside SafeGuard.app. It runs yt-dlp and ffmpeg,
//  which the sandboxed app cannot launch, and talks to the Music app.
//

import Foundation
import SafeGuardCore

final class ServiceDelegate: NSObject, NSXPCListenerDelegate {
    // One exported object for every connection, so the queue outlives reconnects.
    private let service = MediaService()

    func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
        connection.exportedInterface = NSXPCInterface(with: MediaServiceProtocol.self)
        connection.exportedObject = service
        connection.resume()
        return true
    }
}

// A child that exits before reading all its input must not take the service down.
signal(SIGPIPE, SIG_IGN)

let delegate = ServiceDelegate()
let listener = NSXPCListener.service()
listener.delegate = delegate
listener.resume()
