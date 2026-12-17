//
//  SafeGuardApp.swift
//  Safe Guard
//
//  Created by Alexander Skula on 5/23/25.
//

import SwiftUI
import SafeGuardCore

@MainActor
enum SafeGuardLaunchSetup {
    static func run() async {
        await ProtobufDataManager.shared.waitUntilLoaded()
        await UserScriptManager.shared.waitUntilReady()
    }
}

@main
struct safeguardApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) var appDelegate

    @StateObject private var filterManager = AppFilterManager.app

    @Environment(\.scenePhase) private var scenePhase
    @State private var hasStartedLaunchSetup = false
    @State private var hasCompletedLaunchSetup = false

    @State private var showingRestartConfirmation = false

    private func startLaunchSetupIfNeeded() {
        guard !hasStartedLaunchSetup else { return }
        hasStartedLaunchSetup = true

        Task {
            await SafeGuardLaunchSetup.run()
            // Wait for AppFilterManager's launch migrations (retired list cleanup,
            // custom copy folding, and handover recording) before seeding AppMode
            // so it does not see pre-migration 3.2.3 state.
            await filterManager.waitUntilReady()
            await MainActor.run {
                AppMode.seedIfNeeded(
                    hasCompletedOnboarding: ProtobufDataManager.shared.hasCompletedOnboarding,
                    hasCustomContent: AppMode.detectCustomContent(
                        filterLists: filterManager.filterLists,
                        isRetiredBuiltInURL: FilterListLoader.isRetiredBuiltInURL
                    )
                )
                hasCompletedLaunchSetup = true
            }
        }
    }


    @AppStorage(AppAppearance.storageKey) private var appearance = AppAppearance.system
    @AppStorage(AppMode.storageKey) private var appMode: AppMode = .basic

    var body: some Scene {
        WindowGroup(id: "main") {
            ContentView(filterManager: filterManager)
                .modifier(AppAppearanceModifier(appearance: appearance))
                .onAppear {
                    if HeadlessLaunch.isHeadlessProcess {
                        for window in NSApp.windows { window.orderOut(nil) }
                        return
                    }
                    appDelegate.filterManager = filterManager
                    AppUpdater.shared.startIfNeeded()
                    if appDelegate.hasPendingApplyNotification {
                        appDelegate.hasPendingApplyNotification = false
                        NotificationCenter.default.post(name: .applySafeGuardChangesNotification, object: nil)
                    }

                    startLaunchSetupIfNeeded()
                    LaunchWindow.windowAppeared()
                }
                .onChangeCompat(of: scenePhase) { _, newPhase in
                    if newPhase != .active {
                        filterManager.flushBasicAutoApplyIfNeeded()
                        return
                    }
                    guard hasCompletedLaunchSetup else { return }
                    Task { await filterManager.refreshRuleCountsOnForeground() }
                }
                // Every safeguard:// link goes to the app delegate, which opens
                // the window it names; SwiftUI must not open one of its own.
                .handlesExternalEvents(preferring: Set<String>(), allowing: Set<String>())
                .alert("Restart Onboarding?", isPresented: $showingRestartConfirmation) {
                    Button("Cancel", role: .cancel) {}
                    Button("Restart", role: .destructive) {
                        Task { @MainActor in
                            await filterManager.completeResetForOnboarding()
                        }
                    }
                } message: {
                    Text("This will remove all filters, userscripts, and preferences, then relaunch the onboarding flow.")
                }
        }
        // Restore before the first draw. Changing the frame on focus races SwiftUI layout.
        .defaultWindowPlacement { _, _ in
            if let frame = MainWindowFrameRestorer.initialPlacement() {
                return WindowPlacement(frame.origin, size: frame.size)
            }
            return WindowPlacement(width: MacTabWindow.minimumWidth, height: 720)
        }
        .handlesExternalEvents(matching: Set<String>())
        // The macOS and iPadOS menu bars, and hardware-keyboard shortcuts.
        .commands {
            CommandGroup(after: .appInfo) {
                Button("Check for Updates…") {
                    AppUpdater.shared.checkForUpdates()
                }
                Button("Restart Onboarding") {
                    showingRestartConfirmation = true
                }
            }
            // ⌘N used to open a second copy of the main window, which looked
            // like nothing happened. Repurpose it for the Add sheets.
            CommandGroup(replacing: .newItem) {
                Button("Add Filter List…") {
                    NotificationCenter.default.post(name: .safeguardAddFilterListRequest, object: nil)
                }
                .keyboardShortcut("n", modifiers: .command)
                .disabled(appMode == .basic)
                Button("Add Userscript or Userstyle…") {
                    NotificationCenter.default.post(name: .safeguardAddUserScriptRequest, object: nil)
                }
                .keyboardShortcut("n", modifiers: [.command, .shift])
                .disabled(appMode == .basic)
            }
            CommandGroup(after: .textEditing) {
                Button("Search") {
                    NotificationCenter.default.post(name: .safeguardSearchRequest, object: nil)
                }
                .keyboardShortcut("l", modifiers: .command)
                .disabled(appMode == .basic)
            }
            CommandGroup(before: .toolbar) {
                OpenMainWindowButton()
                Button("Filters") { post(.safeguardSelectTabRequest, 0) }
                    .keyboardShortcut("1", modifiers: .command)
                Button(appMode == .basic ? "Extras" : "Userscripts") { post(.safeguardSelectTabRequest, 1) }
                    .keyboardShortcut("2", modifiers: .command)
                Button("Features") { post(.safeguardSelectTabRequest, 2) }
                    .keyboardShortcut("3", modifiers: .command)
                Divider()
                Toggle("Show All Lists", isOn: Binding(
                    get: { appMode == .advanced },
                    set: { showAll in
                        let newMode: AppMode = showAll ? .advanced : .basic
                        guard newMode != appMode else { return }
                        NotificationCenter.default.post(name: .safeguardSetAppModeRequest, object: newMode.rawValue)
                    }
                ))
                Button("Show Enabled Only") { post(.safeguardToggleEnabledOnlyRequest) }
                    .keyboardShortcut("e", modifiers: [.command, .option])
                    .disabled(appMode == .basic)
                OpenDownloadsButton()
                Button("Logs") { post(.safeguardShowLogsRequest) }
                    .keyboardShortcut("l", modifiers: [.command, .option])
                Button(filterManager.isBlockingPaused ? "Resume Blocking" : "Pause Blocking") {
                    Task { await filterManager.setBlockingPaused(!filterManager.isBlockingPaused) }
                }
                .disabled(filterManager.isReloadBusy)
                Divider()
            }
            CommandGroup(replacing: .help) {
                Link("FAQ", destination: SettingsView.faqURL)
                Link("Report Issues", destination: SettingsView.reportIssueURL)
                Link("Source Code", destination: SettingsView.sourceCodeURL)
            }
            CommandMenu("Updates") {
                UpdatesMenuContent(filterManager: filterManager)
            }
        }

        Window("Downloads", id: DownloadsWindow.id) {
            DownloadsView(manager: MediaDownloadManager.shared)
                .modifier(AppAppearanceModifier(appearance: appearance))
        }
        .defaultSize(width: WindowStack.width, height: WindowStack.downloadsHeight)
        .handlesExternalEvents(matching: Set<String>())

        // Safari-style settings: a separate window with a toolbar of panes (⌘,).
        Settings {
            SettingsView(filterManager: filterManager)
                .modifier(AppAppearanceModifier(appearance: appearance))
        }
        .windowResizability(.contentMinSize)
    }

    private func post(_ name: Notification.Name, _ object: Int? = nil) {
        NotificationCenter.default.post(name: name, object: object)
    }
}

/// View › Safe Guard (⌘0): the main window, opened again after it was closed.
/// The app has no menu bar item, so the Safari popup reaches it through this.
private struct OpenMainWindowButton: View {
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Button("Safe Guard") {
            if let window = NSApp.windows.first(where: AppWindows.isMainWindow) {
                window.makeKeyAndOrderFront(nil)
            } else {
                openWindow(id: "main")
            }
        }
        .keyboardShortcut("0", modifiers: .command)
    }
}

/// View › Downloads (⌥⌘D). Commands cannot read the environment, so a view does.
private struct OpenDownloadsButton: View {
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Button("Downloads") { openWindow(id: DownloadsWindow.id) }
            .keyboardShortcut("d", modifiers: [.command, .option])
    }
}

/// The main window SwiftUI opens at launch stays only when someone opened the
/// app: the very first launch (Safari setup) or a launch from Finder, the Dock
/// or Spotlight. A launch by a safeguard:// link from Safari (a download, a
/// pause) or by an update relaunch closes it at once, so the app stays out of
/// sight until a window is asked for.
@MainActor
enum LaunchWindow {
    private static let launchedBeforeKey = "SafeGuard.launchedBefore"
    private static var handled = false
    private static var appeared = false
    private static var launchIsDefault: Bool?

    /// From applicationDidFinishLaunching: false when a link or a document launched the app.
    static func launched(isDefault: Bool) {
        launchIsDefault = isDefault
        decide()
    }

    /// A main window was asked for: the launch window is no longer the launch's to close.
    static func keep() {
        handled = true
    }

    static func windowAppeared() {
        appeared = true
        decide()
    }

    private static func decide() {
        guard !handled, appeared, let launchIsDefault else { return }
        handled = true
        // Only the window that came with the launch; one opened later stays.
        if let launched = NSRunningApplication.current.launchDate, Date().timeIntervalSince(launched) > 10 { return }
        let defaults = UserDefaults.standard
        // Installs from before this key existed have already stored their mode.
        let launchedBefore = defaults.bool(forKey: launchedBeforeKey) || defaults.object(forKey: AppMode.storageKey) != nil
        defaults.set(true, forKey: launchedBeforeKey)
        if !launchedBefore || launchIsDefault {
            AppWindows.refreshPresence()
            return
        }
        for window in NSApp.windows where AppWindows.isMainWindow(window) {
            window.orderOut(nil)
            window.close()
        }
        AppWindows.refreshPresence()
    }
}
