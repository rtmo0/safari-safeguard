//
//  MusicLibrary.swift
//  MediaService
//
//  Adds finished audio to the Music app. The first choice is AppleScript,
//  which also files the track in a playlist; macOS asks once for permission.
//  Without that permission the file goes to Music's "Automatically Add to
//  Music" folder, which Music empties into the library by itself.
//

import Foundation

enum MusicLibrary {
    struct Outcome {
        /// Where the track now lives; Music may have copied it into its media folder.
        var path: String
        var playlistAdded: Bool
        var note: String?
    }

    private static let script = """
    on run argv
        set trackFile to POSIX file (item 1 of argv)
        set playlistName to item 2 of argv
        tell application "Music"
            set newTrack to add trackFile
            if newTrack is missing value then error "Music did not add the file."
            if playlistName is not "" then
                if not (exists user playlist playlistName) then
                    make new user playlist with properties {name:playlistName}
                end if
                duplicate newTrack to user playlist playlistName
            end if
            try
                return POSIX path of (location of newTrack as alias)
            on error
                return ""
            end try
        end tell
    end run
    """

    static func add(_ path: String, playlist: String) async -> Outcome? {
        let result = try? await ProcessRunner.run(
            URL(fileURLWithPath: "/usr/bin/osascript"),
            arguments: ["-e", script, path, playlist],
            environment: ProcessInfo.processInfo.environment
        )
        if let result, result.status == 0 {
            let location = result.stdout.trimmingCharacters(in: .whitespacesAndNewlines)
            var finalPath = path
            // Music copied the file into its own media folder: drop our duplicate.
            if !location.isEmpty, location != path, FileManager.default.fileExists(atPath: location) {
                try? FileManager.default.removeItem(atPath: path)
                finalPath = location
            }
            return Outcome(path: finalPath, playlistAdded: !playlist.isEmpty, note: nil)
        }

        guard let folder = autoAddFolder() else { return nil }
        let destination = folder.appendingPathComponent((path as NSString).lastPathComponent)
        do {
            try FileManager.default.moveItem(at: URL(fileURLWithPath: path), to: destination)
        } catch {
            return nil
        }
        let reason = result?.stderr.trimmingCharacters(in: .whitespacesAndNewlines)
        return Outcome(
            path: destination.path,
            playlistAdded: false,
            note: "Added through the Automatically Add to Music folder, without a playlist. " +
                "Allow Safe Guard to control Music in System Settings › Privacy & Security › Automation."
                + ((reason?.isEmpty == false) ? " (\(reason!))" : "")
        )
    }

    /// ~/Music/Music/Media.localized/Automatically Add to Music.localized, whatever the localization suffixes.
    private static func autoAddFolder() -> URL? {
        let fm = FileManager.default
        let music = fm.homeDirectoryForCurrentUser.appendingPathComponent("Music/Music", isDirectory: true)
        guard let media = (try? fm.contentsOfDirectory(at: music, includingPropertiesForKeys: nil))?
            .first(where: { $0.lastPathComponent.hasPrefix("Media") }) else { return nil }
        return (try? fm.contentsOfDirectory(at: media, includingPropertiesForKeys: nil))?
            .first(where: { $0.lastPathComponent.hasPrefix("Automatically Add to Music") })
    }
}
