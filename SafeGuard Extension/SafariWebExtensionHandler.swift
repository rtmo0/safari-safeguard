//
//  SafariWebExtensionHandler.swift
//  Safe Guard
//
//  Created by Alexander Skula on 3/17/26.
//

import SafeGuardCore
import Foundation
import AppKit
import SafariServices

public class SafariWebExtensionHandler: NSObject, NSExtensionRequestHandling {
    public func beginRequest(with context: NSExtensionContext) {
        if let item = context.inputItems.first as? NSExtensionItem,
           let request = item.userInfo?[SFExtensionMessageKey] as? [String: Any],
           request["action"] as? String == "dashboard",
           JSONSerialization.isValidJSONObject(request) {
            Task { @MainActor in
                let response = NSExtensionItem()
                do { response.userInfo = [SFExtensionMessageKey: try await Self.dashboard(request)] }
                catch { response.userInfo = [SFExtensionMessageKey: ["error": error.localizedDescription]] }
                context.completeRequest(returningItems: [response])
            }
            return
        }
        WebExtensionRequestHandler.beginRequest(with: context)
    }
}

private extension SafariWebExtensionHandler {
    @MainActor static func dashboard(_ request: [String: Any]) async throws -> Any {
        let (sealed, key) = try BrowserExchange.seal(request)
        let data = try JSONSerialization.data(withJSONObject: sealed)
        guard data.count <= BrowserExchange.maxRequestBytes else { throw BrowserExchange.RequestTooLarge() }
        guard let app = HeadlessLaunch.containingAppURL() else { throw CocoaError(.fileReadUnknown) }
        let id = UUID().uuidString
        let folder = try BrowserExchange.directory()
        let input = folder.appendingPathComponent(id)
        let output = input.appendingPathExtension("reply")
        let fm = FileManager.default
        defer {
            try? fm.removeItem(at: input)
            try? fm.removeItem(at: output)
        }
        try data.write(to: input, options: .atomic)
        try fm.setAttributes([.posixPermissions: 0o600], ofItemAtPath: input.path)
        let config = NSWorkspace.OpenConfiguration()
        config.activates = false
        config.createsNewApplicationInstance = false
        let url = URL(string: "safeguard://browser-request/\(id)" + (key.map { "?k=\($0)" } ?? ""))!
        _ = try await NSWorkspace.shared.open([url], withApplicationAt: app, configuration: config)
        let result = try await BrowserExchange.waitForReply(at: output)
        return try JSONSerialization.jsonObject(with: result)
    }
}
