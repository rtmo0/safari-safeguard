//
//  WebClipper.swift
//  SafeGuardCore
//
//  Saves a page clipped in the popup to Apple Notes (AppleScript) or to
//  Obsidian (its obsidian://new link). The popup makes the Markdown and the
//  cleaned HTML; this side only delivers them.
//

import AppKit
import Foundation

public enum WebClipper {
    public static let maxLength = 400_000

    /// Makes a note in the default Notes folder. Notes reads the body as HTML.
    public static func saveToNotes(title: String, html: String, url: String) async -> (ok: Bool, error: String?) {
        let source = "<h1>\(escapeHTML(title))</h1><p><a href=\"\(escapeHTML(url))\">\(escapeHTML(url))</a></p>" + String(html.prefix(maxLength))
        let script = """
        tell application id "com.apple.Notes"
            make new note with properties {body:"\(escapeAppleScript(source))"}
        end tell
        """
        return await MainActor.run {
            var error: NSDictionary?
            guard let compiled = NSAppleScript(source: script) else { return (false, "Invalid script.") }
            compiled.executeAndReturnError(&error)
            guard let error else { return (true, nil) }
            if error[NSAppleScript.errorNumber] as? Int == -1743 {
                return (false, "Allow Safe Guard to control Notes in System Settings › Privacy & Security › Automation.")
            }
            return (false, error[NSAppleScript.errorMessage] as? String ?? "Notes did not respond.")
        }
    }

    /// Opens Obsidian with a new note; `vault` empty means the last one used.
    public static func openInObsidian(title: String, markdown: String, url: String, vault: String) async -> (ok: Bool, error: String?) {
        let name = title
            .components(separatedBy: CharacterSet(charactersIn: "/\\:*?\"<>|#^[]"))
            .joined(separator: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        var components = URLComponents()
        components.scheme = "obsidian"
        components.host = "new"
        var items = [
            URLQueryItem(name: "name", value: String((name.isEmpty ? "Clipping" : name).prefix(120))),
            URLQueryItem(name: "content", value: "Source: \(url)\n\n" + String(markdown.prefix(maxLength))),
        ]
        if !vault.isEmpty { items.insert(URLQueryItem(name: "vault", value: vault), at: 0) }
        components.queryItems = items
        // "+" in a query means a space to some readers; Obsidian wants %2B.
        components.percentEncodedQuery = components.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        guard let link = components.url else { return (false, "Could not make the Obsidian link.") }
        guard NSWorkspace.shared.urlForApplication(toOpen: link) != nil else { return (false, "Obsidian is not installed.") }
        return await withCheckedContinuation { continuation in
            NSWorkspace.shared.open(link, configuration: NSWorkspace.OpenConfiguration()) { _, error in
                continuation.resume(returning: (error == nil, error.map { _ in "Could not open Obsidian." }))
            }
        }
    }

    static func escapeHTML(_ text: String) -> String {
        text.replacingOccurrences(of: "&", with: "&amp;")
            .replacingOccurrences(of: "<", with: "&lt;")
            .replacingOccurrences(of: ">", with: "&gt;")
            .replacingOccurrences(of: "\"", with: "&quot;")
    }

    static func escapeAppleScript(_ text: String) -> String {
        text.replacingOccurrences(of: "\\", with: "\\\\").replacingOccurrences(of: "\"", with: "\\\"")
    }
}
