//
//  DownloadsView.swift
//  Safe Guard
//
//  The Downloads pane: paste a link to save its audio to Music or the video
//  to disk, and follow every download, as Safari's own Downloads list does.
//

import SafeGuardCore
import SwiftUI

struct DownloadsView: View {
    @ObservedObject var manager: MediaDownloadManager
    @State private var link = ""

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                if manager.hasYouTubeFile {
                    Text("YouTube file remembered").font(.caption)
                    Button("Forget file") { manager.forgetYouTubeFile() }.controlSize(.small)
                }
                Spacer()
                Button("Clear") { manager.clearFinished() }
                    .controlSize(.small)
                    .disabled(!manager.jobs.contains { !$0.state.isActive })
            }
            .padding(.horizontal, 18)
            linkBar
            Divider().opacity(0.5)
            if manager.jobs.isEmpty {
                emptyState
            } else {
                List {
                    ForEach(manager.jobs) { job in
                        DownloadRow(job: job, manager: manager)
                    }
                }
                .listStyle(.inset)
                .scrollContentBackground(.hidden)
            }
            Divider()
            footer
        }
        .onAppear { manager.viewAppeared() }
        .onDisappear { manager.viewDisappeared() }
    }

    private var linkBar: some View {
        VStack(spacing: 8) {
            HStack(spacing: 6) {
                TextField("Link to a video or a song", text: $link)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { start(.audio) }
                Button {
                    if let string = NSPasteboard.general.string(forType: .string) { link = string }
                } label: {
                    Image(systemName: "doc.on.clipboard")
                }
                .help("Paste")
            }
            HStack(spacing: 8) {
                Button { start(.audio) } label: {
                    Label("Audio", systemImage: "music.note").frame(maxWidth: .infinity)
                }
                Button { start(.video) } label: {
                    Label("Video", systemImage: "film").frame(maxWidth: .infinity)
                }
            }
            .buttonStyle(.glass)
            .disabled(!MediaDownloadLink.isDownloadablePage(link.trimmingCharacters(in: .whitespaces)))
        }
        .controlSize(.regular)
        .padding(.horizontal, 12)
        .padding(.bottom, 10)
    }

    private var emptyState: some View {
        VStack(spacing: 8) {
            Image(systemName: "arrow.down.circle")
                .font(.system(size: 34, weight: .light))
                .foregroundStyle(.secondary)
            Text("No Downloads")
                .font(.headline)
            Text("Paste a link above, or use the Safe Guard button in Safari's toolbar on a video page.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 320)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var footer: some View {
        HStack(spacing: 8) {
            ToolsStatusLabel(tools: manager.tools, isUpdating: manager.isUpdatingTools || manager.tools.isUpdating)
            if let error = manager.serviceError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(.red)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .help(error)
            }
            Spacer()
        }
        .controlSize(.small)
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
    }

    private func start(_ kind: MediaKind) {
        let value = link.trimmingCharacters(in: .whitespacesAndNewlines)
        guard MediaDownloadLink.isDownloadablePage(value) else { return }
        manager.enqueue(url: value, kind: kind)
        link = ""
    }
}

struct ToolsStatusLabel: View {
    let tools: MediaToolsStatus
    let isUpdating: Bool

    var body: some View {
        HStack(spacing: 5) {
            if isUpdating {
                ProgressView().controlSize(.mini)
                Text("Installing download tools…")
            } else if let version = tools.ytDlpVersion, tools.isReady {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                Text(verbatim: "yt-dlp \(version)")
            } else {
                Image(systemName: "arrow.down.circle").foregroundStyle(.secondary)
                Text("Download tools are installed with the first download.")
            }
        }
        .font(.caption)
        .foregroundStyle(.secondary)
    }
}

private struct DownloadRow: View {
    let job: MediaJob
    @ObservedObject var manager: MediaDownloadManager

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: job.request.kind == .audio ? "music.note" : "film")
                .font(.title3)
                .foregroundStyle(job.state == .failed ? Color.red : Color.accentColor)
                .frame(width: 26)

            VStack(alignment: .leading, spacing: 3) {
                Text(job.title ?? job.request.url)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if job.state.isActive, job.state != .queued {
                    // Moving while there is no percentage yet: it is working, not stuck.
                    if let progress = job.progress {
                        ProgressView(value: progress).progressViewStyle(.linear)
                    } else {
                        ProgressView().progressViewStyle(.linear)
                    }
                }
                Text(statusLine)
                    .font(.caption)
                    .foregroundStyle(job.state == .failed ? Color.red : Color.secondary)
                    .lineLimit(2)
                    .help(job.error ?? "")
                if job.canRetryWithYouTubeSession {
                    if manager.hasYouTubeFile {
                        Button("Retry with saved file") { manager.retryWithSavedFile(job) }
                            .controlSize(.small)
                    }
                    Button("Choose YouTube session and retry…") { manager.retryWithYouTubeSession(job) }
                        .controlSize(.small)
                }
                if job.usedYouTubeSession == true {
                    Text("YouTube session selected for this attempt").font(.caption).foregroundStyle(.secondary)
                }
            }

            Spacer(minLength: 4)
            actions
        }
        .padding(.vertical, 4)
        .contextMenu {
            if job.outputPath != nil { Button("Show in Finder") { manager.reveal(job) } }
            Button("Copy Link") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(job.request.url, forType: .string)
            }
            Divider()
            Button("Remove from List") { manager.remove(job) }
        }
    }

    @ViewBuilder
    private var actions: some View {
        HStack(spacing: 4) {
            if job.state.isActive {
                iconButton("xmark.circle.fill", help: "Cancel") { manager.cancel(job) }
            } else {
                if job.state == .failed || job.state == .cancelled {
                    iconButton("arrow.clockwise.circle.fill", help: "Retry") { manager.retry(job) }
                }
                if job.state == .finished, job.outputPath != nil {
                    iconButton("magnifyingglass.circle.fill", help: "Show in Finder") { manager.reveal(job) }
                }
            }
        }
    }

    private func iconButton(_ symbol: String, help: LocalizedStringKey, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.title3)
                .foregroundStyle(.secondary)
        }
        .buttonStyle(.plain)
        .help(help)
    }

    private var statusLine: String {
        switch job.state {
        case .queued: return String(localized: "Waiting…")
        case .preparingTools:
            // Which tool is coming and how fast: on a slow link this takes minutes.
            let tools = manager.tools
            guard let tool = tools.downloadingTool, let done = tools.downloadedBytes else {
                return String(localized: "Preparing download tools…")
            }
            var amount = ByteCountFormatter.string(fromByteCount: done, countStyle: .file)
            if let total = tools.downloadTotalBytes {
                amount = String(localized: "\(amount) of \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file))")
            }
            var parts = [String(localized: "Downloading \(tool)"), amount]
            if let speed = job.speedBytesPerSecond, speed > 0 {
                parts.append(ByteCountFormatter.string(fromByteCount: Int64(speed), countStyle: .file) + "/s")
            }
            return parts.joined(separator: " · ")
        case .downloading:
            var parts: [String] = []
            if let progress = job.progress { parts.append(progress.formatted(.percent.precision(.fractionLength(0)))) }
            if let speed = job.speedBytesPerSecond, speed > 0 {
                parts.append(ByteCountFormatter.string(fromByteCount: Int64(speed), countStyle: .file) + "/s")
            }
            return parts.isEmpty ? String(localized: "Downloading…") : parts.joined(separator: " · ")
        case .converting: return String(localized: "Converting…")
        case .addingToMusic: return String(localized: "Adding to Music…")
        case .finished:
            var line = job.addedToMusic ? String(localized: "Added to Music") : String(localized: "Saved")
            if let path = job.outputPath { line += " · " + (path as NSString).abbreviatingWithTildeInPath }
            if let note = job.error { line += "\n" + note }
            return line
        case .failed:
            if job.canRetryWithYouTubeSession, job.error?.localizedCaseInsensitiveContains("sign in to confirm") == true {
                return job.usedYouTubeSession == true
                    ? String(localized: "YouTube still requires verification. Check the session file.")
                    : String(localized: "YouTube requires verification. Safari sign-in is separate.")
            }
            return job.error ?? String(localized: "Download failed.")
        case .cancelled: return String(localized: "Cancelled")
        }
    }
}
