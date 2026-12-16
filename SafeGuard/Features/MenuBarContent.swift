//
//  MenuBarContent.swift
//  Safe Guard
//
//  Safe Guard lives in the menu bar (it has no Dock icon): blocking on or paused,
//  the Music player, downloads, the assistants, the search engine and every
//  settings pane, without opening the app.
//

import SafeGuardCore
import SwiftUI

struct MenuBarContent: View {
    @ObservedObject var filterManager: AppFilterManager
    @ObservedObject private var downloads = MediaDownloadManager.shared
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @Environment(\.dismiss) private var dismiss
    @State private var search = SearchPreferences.load()

    private var open: FeatureOpeners { FeatureOpeners(openWindow: openWindow, openSettings: openSettings) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            Divider().padding(.vertical, 8)
            VStack(alignment: .leading, spacing: 2) {
                row("Downloads", systemImage: "arrow.down.circle", detail: downloadsDetail) { closeMenu { open.downloads() } }
            }
            Divider().padding(.vertical, 8)
            searchSection
            Divider().padding(.vertical, 8)
            settingsSection
            Divider().padding(.vertical, 8)
            HStack {
                Button("Filter Lists…") { closeMenu { FeatureOpeners.mainWindow() } }
                Spacer()
                Button("Quit") { NSApp.terminate(nil) }
            }
            .controlSize(.small)
        }
        .padding(12)
        .frame(width: 300)
        .onAppear {
            search = SearchPreferences.load()
            downloads.viewAppeared()
        }
        .onDisappear { downloads.viewDisappeared() }
    }

    /// A window opened from the menu must not come up under the menu's
    /// panel: the panel closes first, then the window slides into the column.
    private func closeMenu(then action: @escaping @MainActor () -> Void) {
        dismiss()
        // `dismiss` closes the panel on current systems; order it out too in
        // case it did not.
        for window in NSApp.windows where window.isVisible
            && String(describing: type(of: window)).contains("MenuBarExtra") {
            window.orderOut(nil)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15) { action() }
    }

    private var header: some View {
        HStack(spacing: 10) {
            Image(nsImage: NSApp.applicationIconImage)
                .resizable()
                .frame(width: 30, height: 30)
                .saturation(filterManager.isBlockingPaused ? 0 : 1)
            VStack(alignment: .leading, spacing: 1) {
                Text("SafeGuard").font(.headline)
                Text(filterManager.isBlockingPaused ? "Blocking is paused" : "Blocking is on")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            Toggle("", isOn: Binding(
                get: { !filterManager.isBlockingPaused },
                set: { on in Task { await filterManager.setBlockingPaused(!on) } }
            ))
            .toggleStyle(.switch)
            .labelsHidden()
            .disabled(filterManager.isReloadBusy)
            .help(filterManager.isBlockingPaused ? "Resume Blocking" : "Pause Blocking")
        }
    }

    private var settingsSection: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Settings").font(.caption).foregroundStyle(.secondary)
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 4), count: 3), spacing: 4) {
                ForEach(SettingsPane.allCases) { pane in
                    Button { closeMenu { open.settings(pane) } } label: {
                        VStack(spacing: 3) {
                            Image(systemName: pane.systemImage).font(.system(size: 15)).frame(height: 18)
                            Text(pane.title).font(.caption).lineLimit(1)
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 6)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(MenuRowStyle())
                }
            }
        }
    }

    private var downloadsDetail: String {
        let active = downloads.activeCount
        return active > 0 ? String(localized: "\(active) downloading") : ""
    }

    private var searchSection: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .frame(width: 20)
            Text("Search with")
                .fixedSize()
            Spacer(minLength: 4)
            Picker("Engine", selection: Binding(
                get: { search.engineID },
                set: { search.engineID = $0; SearchPreferences.save(search) }
            )) {
                ForEach(SearchPreferences.engines) { engine in
                    Text(engine.name).tag(engine.id)
                }
                if !search.customTemplate.isEmpty {
                    Text("Custom").tag(SearchPreferences.customEngineID)
                }
            }
            .labelsHidden()
            .controlSize(.small)
            .fixedSize()
            .disabled(!search.redirectEnabled)
            Toggle("Search with", isOn: Binding(
                get: { search.redirectEnabled },
                set: { search.redirectEnabled = $0; SearchPreferences.save(search) }
            ))
            .toggleStyle(.switch)
            .labelsHidden()
            .controlSize(.mini)
        }
        .padding(.horizontal, 6)
    }

    private func row(_ title: LocalizedStringKey, systemImage: String, detail: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                // A fixed width keeps every title on one line, whatever the symbol's width.
                Image(systemName: systemImage)
                    .frame(width: 20)
                Text(title)
                Spacer()
                Text(detail).font(.caption).foregroundStyle(.secondary)
            }
            .contentShape(Rectangle())
            .padding(.vertical, 4)
            .padding(.horizontal, 6)
        }
        .buttonStyle(MenuRowStyle())
    }
}

private struct MenuRowStyle: ButtonStyle {
    @State private var hovering = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(RoundedRectangle(cornerRadius: 6).fill(Color.primary.opacity(configuration.isPressed ? 0.14 : (hovering ? 0.08 : 0))))
            .onHover { hovering = $0 }
    }
}
