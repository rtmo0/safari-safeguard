//
//  UpdatesMenu.swift
//  Safe Guard
//
//  The Updates menu: one clear action for everything, the narrower checks,
//  when the filters were last updated, and the way to the settings and to a
//  newer Safe Guard. Items wait while an update or apply is running.
//

import SafeGuardCore
import SwiftUI

struct UpdatesMenuContent: View {
    @ObservedObject var filterManager: AppFilterManager
    @ObservedObject private var data = ProtobufDataManager.shared
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings

    private var isBusy: Bool {
        filterManager.isReloadBusy || filterManager.showingApplyProgressSheet
    }

    var body: some View {
        Button(primaryTitle) { post(.safeguardUpdateRequest) }
            .keyboardShortcut("r", modifiers: .command)
            .disabled(isBusy)
        Button("Check Filters Only") { post(.safeguardCheckFilterUpdatesRequest) }
            .keyboardShortcut("r", modifiers: [.command, .option])
            .disabled(isBusy)
        Button("Check Userscripts Only") { post(.safeguardCheckScriptUpdatesRequest) }
            .keyboardShortcut("r", modifiers: [.command, .option, .shift])
            .disabled(isBusy)

        Divider()

        Button("Apply Without Checking for Updates") { filterManager.forceApplyChanges() }
            .disabled(isBusy)

        Divider()

        // Read-only lines: macOS shows disabled items as plain information.
        Button(lastUpdatedLine) {}
            .disabled(true)
        Button(automaticLine) {}
            .disabled(true)
        Button("Update Settings…") {
            FeatureOpeners(openWindow: openWindow, openSettings: openSettings).settings(.updates)
        }

        Divider()

        Button("Check for a New Version of Safe Guard…") { AppUpdater.shared.checkForUpdates() }
    }

    private var primaryTitle: LocalizedStringKey {
        if isBusy { return "Updating…" }
        return filterManager.hasUnappliedChanges ? "Apply Changes and Update" : "Update Filters and Userscripts"
    }

    private var lastUpdatedLine: String {
        // The same date the main window shows: a list's own download or the
        // last automatic run, whichever is newer.
        let seconds = data.autoUpdateLastSuccessfulTime
        let automatic = seconds > 0 ? Date(timeIntervalSince1970: TimeInterval(seconds)) : nil
        let dates = filterManager.filterLists.compactMap(\.lastUpdated) + [automatic].compactMap { $0 }
        guard let date = dates.max() else { return String(localized: "Filters have not been updated yet") }
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .full
        let when = Date().timeIntervalSince(date) < 60
            ? String(localized: "just now")
            : formatter.localizedString(for: date, relativeTo: Date())
        return String(localized: "Filters updated \(when)")
    }

    private var automaticLine: String {
        guard data.autoUpdateEnabled else { return String(localized: "Automatic updates are off") }
        let hours = data.autoUpdateIntervalHours
        let interval = Duration.seconds(hours * 3600).formatted(.units(allowed: [.days, .hours], width: .wide))
        return String(localized: "Automatic updates every \(interval)")
    }

    private func post(_ name: Notification.Name) {
        NotificationCenter.default.post(name: name, object: nil)
    }
}
