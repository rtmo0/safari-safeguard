import Foundation

/// Only a random identifier crosses the URL scheme. Commands and responses
/// stay inside the app group shared with the signed extension.
public enum BrowserExchange {
    public static func directory() throws -> URL {
        guard let group = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: GroupIdentifier.shared.value)
        else { throw CocoaError(.fileNoSuchFile) }
        let folder = group.appendingPathComponent("Library/Caches/BrowserExchange", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }
}
