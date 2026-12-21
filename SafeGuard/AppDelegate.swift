//
//  AppDelegate.swift
//  Safe Guard
//
//  Created by Alexander Skula on 5/24/25.
//

import SwiftUI
import Combine
import os.log
import Cocoa
import SafeGuardCore

// Define the notification name globally or in a shared place
extension Notification.Name {
    static let applySafeGuardChangesNotification = Notification.Name("applySafeGuardChangesNotification_unique_identifier")
    /// Menu commands and hardware-keyboard shortcuts post these; ContentView
    /// routes them to whichever tab owns the sheet or search field.
    static let safeguardAddFilterListRequest = Notification.Name("safeguardAddFilterListRequest")
    static let safeguardAddUserScriptRequest = Notification.Name("safeguardAddUserScriptRequest")
    static let safeguardSearchRequest = Notification.Name("safeguardSearchRequest")
    /// Scoped update checks (#657): filters only or userscripts only.
    static let safeguardCheckFilterUpdatesRequest = Notification.Name("safeguardCheckFilterUpdatesRequest")
    static let safeguardCheckScriptUpdatesRequest = Notification.Name("safeguardCheckScriptUpdatesRequest")
    /// macOS menu commands (#999). The tab request carries the tab index.
    static let safeguardSelectTabRequest = Notification.Name("safeguardSelectTabRequest")
    static let safeguardScrollFiltersToTopRequest = Notification.Name("safeguardScrollFiltersToTopRequest")
    static let safeguardUpdateRequest = Notification.Name("safeguardUpdateRequest")
    static let safeguardToggleEnabledOnlyRequest = Notification.Name("safeguardToggleEnabledOnlyRequest")
    static let safeguardShowLogsRequest = Notification.Name("safeguardShowLogsRequest")
    static let safeguardSetAppModeRequest = Notification.Name("safeguardSetAppModeRequest")
    /// Deep-link from the Safari popover to Site Overrides (optional host string in `object`).
    static let safeguardOpenSiteOverridesRequest = Notification.Name("safeguardOpenSiteOverridesRequest")
    /// Opens Settings at a pane (`SettingsPane` raw value in `object`, else General).
    static let safeguardOpenSettingsRequest = Notification.Name("safeguardOpenSettingsRequest")
}


@MainActor
class AppDelegate: NSObject {
    private(set) static weak var current: AppDelegate?
    private var receivedLink = false
    private var filterManagerWaiters: [CheckedContinuation<AppFilterManager, Never>] = []
    var filterManager: AppFilterManager? {
        didSet {
            guard let filterManager, !filterManagerWaiters.isEmpty else { return }
            let waiters = filterManagerWaiters
            filterManagerWaiters = []
            waiters.forEach { $0.resume(returning: filterManager) }
        }
    }
    /// Trigger saved when a foreground catch-up was skipped for an upgrade rebuild or active apply.
    private var deferredForegroundCatchUpTrigger: String?

    override init() {
        super.init()
        Self.current = self
    }

    // MARK: - Background Update Constants

    /// Time threshold (in seconds) for considering an update "due soon"
    private let dueSoonThresholdSeconds: TimeInterval = 300 // 5 minutes

    /// Percentage of interval used for scheduler tolerance (0.0-1.0)
    private let schedulerTolerancePercentage: Double = 0.2 // 20%
    /// Maximum tolerance in hours regardless of interval
    private let maxSchedulerToleranceHours: Double = 1.0
    /// Interval for periodic timer checks (in seconds)
    private let periodicTimerInterval: TimeInterval = 30 * 60 // 30 minutes
    /// macOS-only scheduler holder
    private var backgroundScheduler: NSBackgroundActivityScheduler?
    /// The interval `backgroundScheduler` was built with, so a settings change can rebuild it.
    private var scheduledAutoUpdateIntervalHours: Double?
    /// Periodic timer for regular update checks
    private var periodicUpdateTimer: Timer?
    private var lastAppLaunchCatchUpAt: Date?
    private var autoUpdateSaveObserver: AnyCancellable?
    private var lastObservedLaunchAgentDesiredState: Bool?


    nonisolated static func shouldDeferForegroundCatchUp(skipReason: String) -> Bool {
        skipReason == "awaiting_app_upgrade" || skipReason == "foreground_apply"
    }

    func triggerDeferredForegroundCatchUpIfNeeded() {
        guard let trigger = deferredForegroundCatchUpTrigger else { return }
        deferredForegroundCatchUpTrigger = nil
        runForegroundAutoUpdate(trigger: trigger, forceWhenOverdue: true, logSchedule: false)
    }
}

private extension AppDelegate {
    /// A catch-up that comes out over Safari's limit applies nothing. The app is
    /// open, so run the normal apply, whose failure sheet says what to turn off.
    @MainActor
    func showOverLimitFailure(after outcome: SharedAutoUpdateManager.AutoUpdateRunOutcome) {
        guard case .overLimit = outcome else { return }
        filterManager?.forceApplyChanges()
    }

    @discardableResult
    func runForcedAutoUpdate(trigger: String) async -> SharedAutoUpdateManager.AutoUpdateRunOutcome {
        await SharedAutoUpdateManager.shared.maybeRunAutoUpdate(trigger: trigger, force: true)
    }

    private func waitForFilterManagerReady() async {
        let manager: AppFilterManager = if let filterManager {
            filterManager
        } else {
            await withCheckedContinuation { filterManagerWaiters.append($0) }
        }
        await manager.waitUntilReady()
    }

    /// Runs foreground catch-up once the filter manager finishes launch setup so progress
    /// updates are connected and an upgrade rebuild is not racing the scheduler. If skipped
    /// for an upgrade rebuild or foreground apply, remembers the trigger to run right after.
    private func runForegroundAutoUpdate(
        trigger: String,
        forceWhenOverdue: Bool,
        logSchedule: Bool
    ) {
        guard !HeadlessLaunch.isHeadlessProcess else { return }
        guard !BlockingPauseStore.isPaused(.filters) else { return }

        // The catch-up recompiles every list. At the UI's inherited priority it
        // stalled scrolling for seconds right after launch, so it yields the CPU.
        Task(priority: .utility) {
            await self.waitForFilterManagerReady()
            let status = await SharedAutoUpdateManager.shared.nextScheduleStatus()
            let isDueSoon = status.remaining.map { $0 < self.dueSoonThresholdSeconds } ?? false
            let shouldForce: Bool
            let catchUpReason: AutoUpdateDiagnosticResult?
            if forceWhenOverdue {
                shouldForce = status.isOverdue || (isDueSoon && !status.isRunning)
                catchUpReason = shouldForce ? (status.isOverdue ? .overdue : .dueSoon) : nil
            } else {
                let oneHourInSeconds: TimeInterval = 3600
                let isSignificantlyOverdue = status.remaining == 0
                    && status.scheduledAt.map { Date().timeIntervalSince($0) > oneHourInSeconds } ?? false
                shouldForce = isSignificantlyOverdue && !status.isRunning
                catchUpReason = shouldForce ? .overdue : nil
            }

            let outcome: SharedAutoUpdateManager.AutoUpdateRunOutcome
            if shouldForce {
                os_log("App active with overdue/due update (%{public}@) - forcing update", type: .info, trigger)
                outcome = await self.runForcedAutoUpdate(trigger: trigger)
            } else {
                outcome = await SharedAutoUpdateManager.shared.maybeRunAutoUpdate(trigger: trigger)
            }

            if case .skipped(let reason) = outcome {
                if Self.shouldDeferForegroundCatchUp(skipReason: reason) {
                    await MainActor.run { self.deferredForegroundCatchUpTrigger = trigger }
                }
            } else if let catchUpReason {
                await ProtobufDataManager.shared.recordAutoUpdateForegroundCatchUp(reason: catchUpReason)
            }

            await self.showOverLimitFailure(after: outcome)
            if logSchedule {
                let postRunStatus = await SharedAutoUpdateManager.shared.nextScheduleStatus()
                await ConcurrentLogManager.shared.info(.autoUpdate, scheduleMessage(from: postRunStatus), metadata: [:])
            }
        }
    }

    @MainActor
    func configuredAutoUpdateIntervalHours() -> Double {
        BackgroundUpdateSchedule.intervalHours(ProtobufDataManager.shared.autoUpdateIntervalHours)
    }
}


// MARK: - Shared helper for schedule log formatting (platform-agnostic)
fileprivate func scheduleMessage(from status: SharedAutoUpdateManager.AutoUpdateStatus) -> String {
    var message = ""
    if let scheduledAt = status.scheduledAt, let remaining = status.remaining {
        if status.isRunning {
            message = LocalizedStrings.text("Auto-update: currently running")
        } else if status.isOverdue {
            message = LocalizedStrings.text("Auto-update: overdue (will run on next trigger)")
        } else if remaining == 0 {
            message = LocalizedStrings.text("Auto-update: due now (will run on next trigger)")
        } else {
            let hrs = Int(remaining) / 3600
            let mins = (Int(remaining) % 3600) / 60
            let secs = Int(remaining) % 60
            message = LocalizedStrings.format("Auto-update: next in %dh %dm %ds", hrs, mins, secs)
        }
        message += LocalizedStrings.format(" · Scheduled: %@", LogDateFormatters.exportTimeFormatter.string(from: scheduledAt))
    } else {
        message = LocalizedStrings.format("Auto-update: no prior run yet (interval=%dh)", status.intervalHours)
    }

    if let lastSuccessful = status.lastSuccessful {
        message += LocalizedStrings.format(" · Last success: %@", LogDateFormatters.exportTimeFormatter.string(from: lastSuccessful))
    }

    return message
}

extension AppDelegate: NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        // Safe Guard keeps running with its windows closed: downloads and
        // Safari's links need it. A headless run quits itself when done.
        false
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let filterManager = filterManager, filterManager.hasUnappliedChanges else {
            return flushPendingSavesBeforeTerminate()
        }

        let alert = NSAlert()
        alert.messageText = LocalizedStrings.text(
            "Unapplied Filter Changes",
            comment: "Quit confirmation title"
        )
        alert.informativeText = LocalizedStrings.text(
            "You have unapplied filter changes. Do you want to apply them before quitting?",
            comment: "Quit confirmation message"
        )
        alert.addButton(
            withTitle: LocalizedStrings.text(
                "Apply Changes and Quit",
                comment: "Quit confirmation primary action"
            )
        )
        alert.addButton(
            withTitle: LocalizedStrings.text(
                "Quit Without Applying",
                comment: "Quit confirmation destructive action"
            )
        )
        alert.alertStyle = .warning

        let response = alert.runModal()

        switch response {
        case .alertFirstButtonReturn: // Apply Changes and Quit
            finishTerminationAfterFlushing(applyFirst: true)
            return .terminateLater
        case .alertSecondButtonReturn: // Quit Without Applying
            return flushPendingSavesBeforeTerminate()
        default:
            return flushPendingSavesBeforeTerminate()
        }
    }

    @MainActor
    private func flushPendingSavesBeforeTerminate() -> NSApplication.TerminateReply {
        guard filterManager?.pendingSaveTask != nil else {
            return .terminateNow
        }
        finishTerminationAfterFlushing(applyFirst: false)
        return .terminateLater
    }

    @MainActor
    private func finishTerminationAfterFlushing(applyFirst: Bool) {
        Task { @MainActor in
            if applyFirst, let filterManager {
                await filterManager.performFilterUpdate(showProgress: true)
            }
            await filterManager?.flushPendingSaveNow()
            _ = await ProtobufDataManager.shared.saveDataImmediately()
            NSApp.reply(toApplicationShouldTerminate: true)
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        Task { await ConcurrentLogManager.shared.persistNow() }

        // Clean up periodic timer
        periodicUpdateTimer?.invalidate()
        periodicUpdateTimer = nil

        backgroundScheduler?.invalidate()
        backgroundScheduler = nil

        // Flush any pending coalesced filter list saves
        filterManager?.flushPendingSave()

        // Flush any pending protobuf saves
        ProtobufDataManager.shared.saveData()
    }

    func applicationWillFinishLaunching(_ notification: Notification) {
        // A headless launch from the Safari extension (#528) must never show
        // a Dock icon or a window. Accessory policy has to be set before the
        // scene machinery creates the window.
        if HeadlessLaunch.isHeadlessProcess {
            NSApp.setActivationPolicy(.accessory)
        }
    }

    /// True when macOS started the app from Login Items at sign-in.
    private static func launchedAsLoginItem() -> Bool {
        guard let event = NSAppleEventManager.shared().currentAppleEvent,
              event.eventID == AEEventID(kAEOpenApplication) else { return false }
        return event.paramDescriptor(forKeyword: AEKeyword(keyAEPropData))?.enumCodeValue == OSType(keyAELaunchedAsLogInItem)
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        if let reason = HeadlessLaunch.reason() {
            runHeadlessUpdateAndQuit(reason: reason)
            return
        }
        Task { await ConcurrentLogManager.shared.logLaunch() }
        if filterManager == nil { filterManager = AppFilterManager.app }
        Task { @MainActor in
            await SafeGuardLaunchSetup.run()
            let manager = AppFilterManager.app
            await manager.waitUntilReady()
            AppMode.seedIfNeeded(
                hasCompletedOnboarding: ProtobufDataManager.shared.hasCompletedOnboarding,
                hasCustomContent: AppMode.detectCustomContent(
                    filterLists: manager.filterLists, isRetiredBuiltInURL: FilterListLoader.isRetiredBuiltInURL
                )
            )
        }
        // A link from Safari starts the app with no window; updates are checked all the same.
        AppUpdater.shared.startIfNeeded()
        let isDefaultLaunch = notification.userInfo?[NSApplication.launchIsDefaultUserInfoKey] as? Bool ?? true
        // Open at Login starts the app the way Finder does; it should stay out of sight.
        if isDefaultLaunch && !Self.launchedAsLoginItem() && !receivedLink {
            AppWindows.main()
        }

        UserScriptManager.invalidateDocumentStartExecutionCache()
        // Setup periodic auto-update system for macOS
        setupMacOSAutoUpdate()
        observeMacOSAutoUpdateSettingSaves()
        Task { @MainActor in
            await reconcileMacOSLaunchAgentRegistration(reason: "Launch")
        }

        // Opportunistic update on app launch
        lastAppLaunchCatchUpAt = Date()
        runForegroundAutoUpdate(trigger: "AppLaunch", forceWhenOverdue: false, logSchedule: true)
    }
    
    func applicationWillBecomeActive(_ notification: Notification) {
        if let launchedAt = lastAppLaunchCatchUpAt, Date().timeIntervalSince(launchedAt) < 5 {
            return
        }
        runForegroundAutoUpdate(trigger: "BecomeActive", forceWhenOverdue: true, logSchedule: false)
    }
    
    // MARK: - macOS Auto-Update System
    
    @MainActor private func setupMacOSAutoUpdate() {
        // More aggressive periodic trigger while app is running; tolerance lets macOS coalesce timer wakes.
        let timer = Timer.scheduledTimer(withTimeInterval: periodicTimerInterval, repeats: true) { [weak self] _ in
            Task { await self?.runMacOSBackgroundUpdate(trigger: "PeriodicTimer") }
        }
        timer.tolerance = 5 * 60
        periodicUpdateTimer = timer

        scheduleMacOSBackgroundActivity()
    }

    /// Builds the macOS background activity at the configured interval. Runs again when the
    /// interval changes, so the new value applies without a relaunch.
    @MainActor private func scheduleMacOSBackgroundActivity() {
        let intervalHours = configuredAutoUpdateIntervalHours()
        backgroundScheduler?.invalidate()

        let scheduler = NSBackgroundActivityScheduler(identifier: "com.rtmo0.safeguard.filterupdate")
        scheduler.repeats = true
        scheduler.interval = intervalHours * 60 * 60 // Use configured interval
        scheduler.tolerance = min(intervalHours * schedulerTolerancePercentage, maxSchedulerToleranceHours) * 60 * 60
        scheduler.qualityOfService = .utility
        scheduler.schedule { [weak self] completion in
            Task {
                await self?.runMacOSBackgroundUpdate(trigger: "BackgroundActivityScheduler")
                completion(NSBackgroundActivityScheduler.Result.finished)
            }
        }
        self.backgroundScheduler = scheduler
        scheduledAutoUpdateIntervalHours = intervalHours
    }

    @MainActor private func observeMacOSAutoUpdateSettingSaves() {
        autoUpdateSaveObserver = ProtobufDataManager.shared.didSaveData
            .receive(on: DispatchQueue.main)
            .sink { [weak self] in
                Task { @MainActor in
                    await self?.reconcileMacOSLaunchAgentRegistration(reason: "SavedSettings")
                    if self?.configuredAutoUpdateIntervalHours() != self?.scheduledAutoUpdateIntervalHours {
                        self?.scheduleMacOSBackgroundActivity()
                    }
                }
            }
    }

    @MainActor private func reconcileMacOSLaunchAgentRegistration(reason: String) async {
        await ProtobufDataManager.shared.waitUntilLoaded()
        let dataManager = ProtobufDataManager.shared
        let desired = dataManager.isAutoUpdateScheduleActive && !dataManager.backgroundAgentDisabled
        guard lastObservedLaunchAgentDesiredState != desired || reason == "Launch" else { return }

        let status = AutoUpdateLaunchAgentManager.shared.reconcileWithAutoUpdateSetting(desired)
        if status.satisfies(desiredEnabled: desired) {
            lastObservedLaunchAgentDesiredState = desired
        }
        os_log(
            "Launch agent reconciliation (%{public}@): %{public}@",
            type: .info,
            reason,
            status.detail
        )
    }


    private func runMacOSBackgroundUpdate(trigger: String) async {
        // Run in-process: helpers can only stage rules for the app to reload,
        // so handing this off while the app is open never reaches Safari (#879).
        let status = await SharedAutoUpdateManager.shared.nextScheduleStatus()

        // Force update if overdue
        if status.isOverdue && !status.isRunning {
            await runForcedAutoUpdate(trigger: trigger)
        } else {
            await SharedAutoUpdateManager.shared.maybeRunAutoUpdate(trigger: trigger)
        }
    }

    /// Headless mode: rebuild whatever is queued or staged, then terminate.
    /// The popup status is written by the shared manager's finish call so the
    /// Safari popup can report the result after this process is gone.
    private func runHeadlessUpdateAndQuit(reason: HeadlessLaunch.Reason) {
        for window in NSApp.windows {
            window.orderOut(nil)
        }
        Task { @MainActor in
            await ConcurrentLogManager.shared.info(
                .autoUpdate,
                "Headless launch from Safari extension",
                metadata: ["reason": reason.rawValue]
            )
            let popupClaim = FilterUpdatePopupStatus.consumeUpdateRequest()
            if popupClaim != nil || reason == .stagedDownloads {
                let outcome = await SharedAutoUpdateManager.shared.maybeRunAutoUpdate(
                    trigger: "Headless-\(reason.rawValue)",
                    force: true
                )
                await ConcurrentLogManager.shared.info(
                    .autoUpdate,
                    "Headless update finished",
                    metadata: ["reason": reason.rawValue, "outcome": "\(outcome)"]
                )
                if reason == .stagedDownloads {
                    switch outcome {
                    case .completed:
                        HeadlessLaunch.recordAutoRebuildLaunchOutcome(.rebuildSucceeded)
                    case .skipped(reason: "already_running"), .skipped(reason: "awaiting_app_upgrade"):
                        // Another run owns the rebuild, or the app has not yet applied this
                        // version. Neither is a failed rebuild, so the launch gate is not charged.
                        break
                    default:
                        HeadlessLaunch.recordAutoRebuildLaunchOutcome(.rebuildFailed)
                    }
                }
                if let popupClaim {
                    FilterUpdatePopupStatus.finish(outcome, claim: popupClaim)
                }
            }
            await ConcurrentLogManager.shared.persistNow()
            ProtobufDataManager.shared.saveData()
            NSApp.terminate(nil)
        }
    }

    /// Finder, the Dock or Spotlight opening the app again while it runs.
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if !flag { AppWindows.main() }
        return false
    }

    /// Safari sends native actions and filter subscriptions here.
    func application(_ application: NSApplication, open urls: [URL]) {
        receivedLink = true
        for url in urls { handle(url) }
    }

    @MainActor
    private func handle(_ url: URL) {
        if let subscription = FilterListSubscriptionLink.parse(url) {
            AppWindows.open("filters", value: subscription.location.absoluteString)
            return
        }
        guard url.scheme?.lowercased() == "safeguard" else { return }
        // Downloads asked for from Safari's popup run in the background; the
        // notification at the end is the only interruption.
        if let media = MediaDownloadLink.parse(url) {
            MediaDownloadManager.shared.enqueue(url: media.pageURL, kind: media.kind, format: media.format)
            return
        }
        if let jobID = MediaDownloadLink.parseCancel(url) {
            MediaDownloadManager.shared.cancel(id: jobID)
            return
        }
        switch url.host?.lowercased() {
        case "browser-request":
            guard let id = UUID(uuidString: url.lastPathComponent) else { return }
            let key = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.first { $0.name == "k" }?.value
            Task { await BrowserSettings.handle(id, key: key) }
        case "update-filters":
            // The popup wakes the app only so it can run the queued update;
            // pulling focus away from Safari for that is what users complain about.
            return
        case "pause", "resume":
            // From the popup's switch; Safari stays in front.
            let paused = url.host?.lowercased() == "pause"
            Task { @MainActor in
                await SafeGuardLaunchSetup.run()
                let manager = AppFilterManager.app
                await manager.waitUntilReady()
                guard BlockingPauseStore.isPaused() != paused || manager.isBlockingPaused != paused else { return }
                _ = await manager.setBlockingPaused(paused)
            }
        case "settings":
            AppWindows.settings(pane: url.pathComponents.dropFirst().first)
        case "site-overrides":
            let host = URLComponents(url: url, resolvingAgainstBaseURL: false)?
                .queryItems?.first(where: { $0.name == "host" })?.value
            AppWindows.siteOverrides(host: host)
        case "downloads":
            AppWindows.downloads()
        default:
            AppWindows.main()
        }
    }

}


