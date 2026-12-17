//
//  MediaSettingsPane.swift
//  Safe Guard
//

import AppKit
import SafeGuardCore
import SwiftUI

struct MediaSettingsPane: View {
    @ObservedObject var manager = MediaDownloadManager.shared
    @AppStorage(MediaSettings.audioFormatKey) private var audioFormat = MediaAudioFormat.m4a.rawValue
    @AppStorage(MediaSettings.videoQualityKey) private var videoQuality = MediaVideoQuality.p1080.rawValue
    @AppStorage(MediaSettings.addToMusicKey) private var addToMusic = true
    @AppStorage(MediaSettings.playlistKey) private var playlist = "SafeGuard"
    @AppStorage(MediaSettings.notifyKey) private var notify = true
    @AppStorage(MediaSettings.folderKey) private var folder = ""
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        SettingsPaneLayout {
            SettingsRow("Audio format") {
                Picker("Audio format", selection: $audioFormat) {
                    Text("M4A (AAC, original quality)").tag(MediaAudioFormat.m4a.rawValue)
                    Text("MP3 (converted)").tag(MediaAudioFormat.mp3.rawValue)
                }
                .labelsHidden()
                .fixedSize()
                SettingsNote("M4A keeps the original sound; MP3 is converted.")
            }

            SettingsRow("Music") {
                SettingsCheckbox(title: "Add audio to the Music library", isOn: $addToMusic)
                HStack(spacing: 6) {
                    Text("Playlist:")
                    TextField("None", text: $playlist)
                        .textFieldStyle(.roundedBorder)
                        .frame(maxWidth: 180)
                }
                .disabled(!addToMusic)
                SettingsNote("macOS asks once to let Safe Guard add tracks to the playlist.")
            }

            SettingsDivider()

            SettingsRow("Video quality") {
                Picker("Video quality", selection: $videoQuality) {
                    Text("Best Available").tag(MediaVideoQuality.best.rawValue)
                    Text(verbatim: "4K (2160p)").tag(MediaVideoQuality.p2160.rawValue)
                    Text(verbatim: "1080p").tag(MediaVideoQuality.p1080.rawValue)
                    Text(verbatim: "720p").tag(MediaVideoQuality.p720.rawValue)
                }
                .labelsHidden()
                .fixedSize()
                SettingsNote("Saved as MP4 that QuickTime and Photos open.")
            }

            SettingsRow("Folders") {
                Text(verbatim: folder.isEmpty
                     ? "~/Music/SafeGuard · ~/Movies/SafeGuard"
                     : (folder as NSString).abbreviatingWithTildeInPath)
                    .textSelection(.enabled)
                HStack(spacing: 8) {
                    Button("Choose…") { chooseFolder() }
                    Button("Use Default") { folder = "" }.disabled(folder.isEmpty)
                }
                SettingsCheckbox(title: "Notify when a download finishes", isOn: $notify)
            }

            SettingsDivider()

            SettingsRow("Download tools") {
                ToolsStatusLabel(tools: manager.tools, isUpdating: manager.isUpdatingTools || manager.tools.isUpdating)
                HStack(spacing: 8) {
                    Button("Update Tools") { manager.updateTools() }
                        .disabled(manager.isUpdatingTools || manager.tools.isUpdating)
                    Button("Show Downloads") { openWindow(id: DownloadsWindow.id) }
                }
                SettingsNote("yt-dlp, ffmpeg and deno from their official releases, checksum-verified. DRM-protected streams can't be saved.")
            }
        }
        .onAppear { manager.viewAppeared() }
        .onDisappear { manager.viewDisappeared() }
    }
}

extension MediaSettingsPane {
    fileprivate func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = String(localized: "Choose")
        if !folder.isEmpty { panel.directoryURL = URL(fileURLWithPath: folder) }
        if panel.runModal() == .OK, let url = panel.url { folder = url.path }
    }
}

enum DownloadsWindow {
    static let id = "downloads"
}
