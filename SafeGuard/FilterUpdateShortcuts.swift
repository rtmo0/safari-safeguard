import AppIntents
import Foundation
import SafeGuardCore

@available(iOS 16.0, macOS 13.0, *)
struct UpdateSafeGuardFiltersIntent: AppIntent {
    static var title: LocalizedStringResource = "Update Safe Guard Filters"
    static var description = IntentDescription("Checks for Safe Guard filter updates and applies them when available.")
    /// iOS cuts an intent off after about 30 seconds, in the background or not, which
    /// stopped full applies between content-blocker reloads. There the shortcut opens
    /// Safe Guard and hands the apply to the visible app. macOS has no such limit.
    static var openAppWhenRun: Bool { false }

    init() {}

    @MainActor
    func perform() async throws -> some ProvidesDialog {
        guard let manager = await Self.runUpdate() else {
            return .result(dialog: IntentDialog("A Safe Guard filter update is already in progress."))
        }
        if manager.lastApplySucceeded && !manager.hasError {
            return .result(dialog: IntentDialog("Safe Guard filter update completed."))
        }
        return .result(dialog: IntentDialog("Safe Guard filter update completed with errors."))
    }

    /// Returns the manager that ran the update, or nil when another apply was in flight.
    @MainActor
    @discardableResult
    private static func runUpdate() async -> AppFilterManager? {
        await SafeGuardLaunchSetup.run()
        let manager = await appFilterManager() ?? AppFilterManager()
        await manager.waitUntilReady()
        await UserScriptManager.shared.waitUntilReady()
        manager.setUserScriptManager(UserScriptManager.shared)
        return await manager.performFilterUpdate(showProgress: openAppWhenRun) ? manager : nil
    }

    /// The app's own manager, so its progress sheet and apply guard see this update.
    @MainActor
    private static func appFilterManager() async -> AppFilterManager? {
        return AppDelegate.current?.filterManager
    }
}

@available(iOS 16.0, macOS 13.0, *)
struct SafeGuardShortcutsProvider: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(
            intent: UpdateSafeGuardFiltersIntent(),
            phrases: [
                "Update \(.applicationName) filters",
                "Check \(.applicationName) filters",
                "Update filters in \(.applicationName)",
            ],
            shortTitle: "Update Filters",
            systemImageName: "arrow.triangle.2.circlepath"
        )
    }
}
