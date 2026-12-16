//
//  FeaturesView.swift
//  Safe Guard
//
//  The Features tab of the main window: one card per Safe Guard feature beyond
//  blocking, with what it is doing now and the way into it.
//

import SafeGuardCore
import SwiftUI

/// Opens the parts of Safe Guard from any view: settings panes, windows and panels.
struct FeatureOpeners {
    let openWindow: OpenWindowAction
    let openSettings: OpenSettingsAction

    @MainActor func settings(_ pane: SettingsPane) {
        SettingsRouter.shared.pane = pane
        openSettings()
        Self.present { $0.identifier?.rawValue.contains("Settings") == true }
    }

    @MainActor func downloads() {
        openWindow(id: DownloadsWindow.id)
        Self.present { $0.identifier?.rawValue.hasPrefix(DownloadsWindow.id) == true }
    }

    /// Brings a window SwiftUI just opened to the front and into the window
    /// column: Safe Guard is not always the active app (it is reached from Safari), so the
    /// window may not become key on its own.
    @MainActor private static func present(_ matches: @escaping (NSWindow) -> Bool) {
        NSApp.activate()
        // SwiftUI shows the window a moment later; bring it up once it is there.
        for delay in [0.0, 0.15, 0.4] {
            DispatchQueue.main.asyncAfter(deadline: .now() + delay) {
                guard let window = NSApp.windows.first(where: { matches($0) && $0.isVisible }) else { return }
                WindowStack.shared.add(window)
                window.orderFrontRegardless()
                window.makeKey()
            }
        }
    }


    @MainActor static func mainWindow() {
        NSApp.activate()
        if let window = NSApp.windows.first(where: { $0.canBecomeMain && $0.identifier?.rawValue.contains("Settings") != true && !($0 is NSPanel) }) {
            window.makeKeyAndOrderFront(nil)
        } else if let url = URL(string: "safeguard://open") {
            NSWorkspace.shared.open(url)
        }
    }
}

struct FeaturesView: View {
    @ObservedObject private var downloads = MediaDownloadManager.shared
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @State private var search = SearchPreferences.load()

    private var open: FeatureOpeners { FeatureOpeners(openWindow: openWindow, openSettings: openSettings) }

    private let columns = [GridItem(.adaptive(minimum: 230, maximum: 420), spacing: 14)]

    var body: some View {
        ScrollView {
            LazyVGrid(columns: columns, alignment: .leading, spacing: 14) {
                FeatureCard("Downloads", systemImage: "arrow.down.circle", tint: .blue) {
                    Text(downloadsLine)
                        .foregroundStyle(.secondary)
                    if let job = downloads.jobs.first(where: { $0.state.isActive }), let progress = job.progress {
                        ProgressView(value: progress)
                        Text(job.title ?? job.request.url).font(.caption).lineLimit(1)
                    }
                } actions: {
                    Button("Show Downloads") { open.downloads() }
                }

                FeatureCard("Search", systemImage: "magnifyingglass", tint: .orange) {
                    Text(searchLine)
                        .foregroundStyle(.secondary)
                    if search.bangsEnabled {
                        Text("\(search.activeBangs.count) bangs, for example !yt, !w, !gpt")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                } actions: {
                    Button("Search Settings…") { open.settings(.search) }
                }
            }
            .padding(18)
        }
        .task {
            await downloads.refresh()
        }
        .onAppear {
            search = SearchPreferences.load()
            downloads.viewAppeared()
        }
        .onDisappear { downloads.viewDisappeared() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            search = SearchPreferences.load()
        }
    }

    private var downloadsLine: String {
        let active = downloads.activeCount
        if active > 0 { return String(localized: "\(active) downloading") }
        let finished = downloads.jobs.filter { $0.state == .finished }.count
        return finished > 0 ? String(localized: "\(finished) finished") : String(localized: "No downloads yet")
    }

    private var searchLine: String {
        guard search.redirectEnabled, search.engineTemplate != nil else {
            return String(localized: "Safari’s own search engine")
        }
        let name = SearchPreferences.engines.first { $0.id == search.engineID }?.name ?? String(localized: "Custom engine")
        return String(localized: "Searches go to \(name)")
    }
}

private struct FeatureCard<Content: View, Actions: View>: View {
    let title: LocalizedStringKey
    let systemImage: String
    let tint: Color
    @ViewBuilder let content: Content
    @ViewBuilder let actions: Actions

    init(_ title: LocalizedStringKey, systemImage: String, tint: Color,
         @ViewBuilder content: () -> Content, @ViewBuilder actions: () -> Actions) {
        self.title = title
        self.systemImage = systemImage
        self.tint = tint
        self.content = content()
        self.actions = actions()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label {
                Text(title).font(.headline)
            } icon: {
                Image(systemName: systemImage).foregroundStyle(tint)
            }
            VStack(alignment: .leading, spacing: 6) {
                content
            }
            Spacer(minLength: 0)
            HStack(spacing: 8) {
                actions
            }
            .controlSize(.small)
        }
        .padding(14)
        .frame(maxWidth: .infinity, minHeight: 150, alignment: .topLeading)
        .background(.background.secondary, in: RoundedRectangle(cornerRadius: 12))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(Color.primary.opacity(0.06)))
    }
}
