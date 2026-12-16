import AppKit
import SafariServices
import SwiftUI
import UniformTypeIdentifiers
import SafeGuardCore

struct SettingsView: View {
    @ObservedObject var filterManager: AppFilterManager
    @ObservedObject private var dataManager = ProtobufDataManager.shared
    @ObservedObject private var zapperRuleManager = ZapperRuleManager.shared
    @ObservedObject private var appUpdater = AppUpdater.shared
    @ObservedObject private var router = SettingsRouter.shared
    @State private var showingRegexRedirects = false
    @State private var showingLogs = false
    @State private var showingDiagnostics = false
    @AppStorage(AppMode.storageKey) private var appMode: AppMode = .basic
    @State private var showAllListsSwitch = UserDefaults.standard.string(forKey: AppMode.storageKey) == AppMode.advanced.rawValue
    @State private var cosmeticFilteringEnabled = CosmeticFilteringPreference.isEnabled()
    @State private var cosmeticIncludesGeneric = CosmeticFilteringPreference.sites().includesGeneric
    @State private var isCosmeticFilteringExpanded = false
    @Environment(\.openURL) private var openURL
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private static let autoUpdateIntervalPresets: [Double] = [1, 2, 4, 6, 12, 24, 48, 72, 168]
    static let reportIssueURL = URL(string: "https://github.com/rtmo0/safari-safeguard/issues/new")!
    static let sourceCodeURL = URL(string: "https://github.com/rtmo0/safari-safeguard")!
    static let faqURL = URL(string: "https://github.com/rtmo0/safari-safeguard#readme")!
    @State private var nextScheduleLine = String(localized: "Waiting")
    /// Short form of the schedule for the Next Update pill.
    @State private var nextUpdateValue = String(localized: "Waiting")
    @State private var isOverdue = false
    @StateObject private var scheduleRefreshTimer = ScheduleRefreshTimer()
    @State private var launchAgentStatusLine = String(localized: "Checking background agent…")
    @State private var launchAgentNeedsApproval = false
    @State private var showingRestartConfirmation = false
    @State private var isRestarting = false
    @State private var showingImportDialog = false
    @State private var showingRestoreBackupConfirmation = false
    @State private var pendingBackup: SafeGuardBackup? = nil
    @State private var backupStatusMessage: String? = nil
    @State private var showingBackupStatus = false
    @State private var showingBlockedCountWarning = false
    @AppStorage(AppAppearance.storageKey) private var appearance = AppAppearance.system

    // Computed properties backed by protobuf
    private var autoUpdateEnabled: Bool {
        dataManager.autoUpdateFiltersEnabled || dataManager.autoUpdateUserScriptsEnabled
    }

    private var autoUpdateFiltersEnabled: Bool {
        dataManager.autoUpdateFiltersEnabled
    }

    private var autoUpdateUserScriptsEnabled: Bool {
        dataManager.autoUpdateUserScriptsEnabled
    }

    private var isAutoUpdateScheduleActive: Bool {
        dataManager.isAutoUpdateScheduleActive
    }

    private var autoUpdateIntervalHours: Double {
        dataManager.autoUpdateIntervalHours
    }

    private var autoUpdateDiagnostics: AutoUpdateDiagnosticsSnapshot {
        dataManager.autoUpdateDiagnostics
    }

    private var backgroundAgentDisabled: Bool {
        dataManager.backgroundAgentDisabled
    }

    var body: some View {
        settingsContent
        .environment(\.controlActiveState, .active)
        .task {
            await updateScheduleLine()
            guard !Task.isCancelled else { return }
            await MainActor.run { startTimer() }
        }
        .onDisappear {
            stopTimer()
        }
        .alert("Restart Onboarding?", isPresented: $showingRestartConfirmation) {
            Button("Cancel", role: .cancel) {}
            Button("Restart", role: .destructive) { restartOnboarding() }
        } message: {
            Text(
                "This will remove all filters, userscripts, and preferences, then relaunch the onboarding flow."
            )
        }
        .alert("Restore Settings?", isPresented: $showingRestoreBackupConfirmation, presenting: pendingBackup) { _ in
            Button("Cancel", role: .cancel) { pendingBackup = nil }
            Button("Restore", role: .destructive) { performRestore() }
        } message: { backup in
            Text(backup.restoreConfirmation)
        }
        .alert("Turn On Blocked Request Count?", isPresented: $showingBlockedCountWarning) {
            Button("Cancel", role: .cancel) {}
            Button("Turn On") {
                Task {
                    await dataManager.setBlockedRequestCountEnabled(true)
                    await filterManager.refreshDNRRules()
                }
            }
        } message: {
            Text("Safari counts matching rules, not individual blocked elements. Counts include repeated requests and may be much lower than expected. Safe Guard applies the same blocking rules regardless of this count.")
        }
        .alert("Backup", isPresented: $showingBackupStatus) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(backupStatusMessage ?? "")
        }
        .onChangeCompat(of: showingBackupStatus) { _, shown in
            if shown {
            }
        }
        .fileImporter(
            isPresented: $showingImportDialog,
            allowedContentTypes: [.json],
            allowsMultipleSelection: false
        ) { result in
            handleImportResult(result)
        }
    }

    // MARK: - Shared section builders

    private var autoUpdateToggleBinding: Binding<Bool> {
        Binding(
            get: { autoUpdateEnabled },
            set: { newValue in
                Task {
                    await dataManager.setAutoUpdateEnabled(newValue)
                    await handleAutoUpdateConfigChange()
                    await MainActor.run {
                        if dataManager.isAutoUpdateScheduleActive { startTimer() } else { stopTimer() }
                    }
                }
            }
        )
    }

    private var autoUpdateFiltersToggleBinding: Binding<Bool> {
        Binding(
            get: { autoUpdateFiltersEnabled },
            set: { newValue in
                Task {
                    await dataManager.setAutoUpdateCategories(
                        filtersEnabled: newValue,
                        userScriptsEnabled: autoUpdateUserScriptsEnabled
                    )
                    await handleAutoUpdateConfigChange()
                    await MainActor.run {
                        if dataManager.isAutoUpdateScheduleActive { startTimer() } else { stopTimer() }
                    }
                }
            }
        )
    }

    private var autoUpdateUserScriptsToggleBinding: Binding<Bool> {
        Binding(
            get: { autoUpdateUserScriptsEnabled },
            set: { newValue in
                Task {
                    await dataManager.setAutoUpdateCategories(
                        filtersEnabled: autoUpdateFiltersEnabled,
                        userScriptsEnabled: newValue
                    )
                    await handleAutoUpdateConfigChange()
                    await MainActor.run {
                        if dataManager.isAutoUpdateScheduleActive { startTimer() } else { stopTimer() }
                    }
                }
            }
        )
    }

    private var autoUpdateIntervalBinding: Binding<Double> {
        Binding(
            get: { Self.nearestPreset(to: autoUpdateIntervalHours) },
            set: { newValue in
                Task {
                    await dataManager.setAutoUpdateIntervalHours(newValue)
                    await handleAutoUpdateConfigChange()
                }
            }
        )
    }

    private var backgroundAgentEnabledBinding: Binding<Bool> {
        Binding(
            get: { !backgroundAgentDisabled },
            set: { newValue in
                Task {
                    await dataManager.setBackgroundAgentDisabled(!newValue)
                    let desired = dataManager.isAutoUpdateScheduleActive && !dataManager.backgroundAgentDisabled
                    await MainActor.run {
                        _ = AutoUpdateLaunchAgentManager.shared.reconcileWithAutoUpdateSetting(desired)
                    }
                    await updateScheduleLine(shouldTriggerOverdue: false)
                }
            }
        )
    }

    private var showAllListsBinding: Binding<Bool> {
        Binding(
            get: { showAllListsSwitch },
            set: { showAll in
                let newMode: AppMode = showAll ? .advanced : .basic
                showAllListsSwitch = showAll
                guard newMode != appMode else { return }
                NotificationCenter.default.post(name: .safeguardSetAppModeRequest, object: newMode.rawValue)
            }
        )
    }

    private var masterProtectionBinding: Binding<Bool> {
        Binding(
            get: { filterManager.pausedComponents != .all },
            set: { enabled in
                Task { await filterManager.setBlockingPaused(!enabled) }
            }
        )
    }

    private func componentEnabledBinding(_ component: BlockingPauseComponents) -> Binding<Bool> {
        Binding(
            get: { !filterManager.pausedComponents.contains(component) },
            set: { enabled in
                var next = filterManager.pausedComponents
                if enabled { next.remove(component) } else { next.insert(component) }
                Task { await filterManager.setPausedComponents(next) }
            }
        )
    }

    private var cosmeticFilteringBinding: Binding<Bool> {
        Binding(
            get: { cosmeticFilteringEnabled },
            set: { enabled in
                cosmeticFilteringEnabled = enabled
                if !enabled { isCosmeticFilteringExpanded = false }
                CosmeticFilteringPreference.setEnabled(enabled)
                filterManager.markNonSelectionChangesPending()
            }
        )
    }

    private var cosmeticGenericRulesBinding: Binding<Bool> {
        Binding(
            get: { cosmeticIncludesGeneric },
            set: { includesGeneric in
                cosmeticIncludesGeneric = includesGeneric
                let current = CosmeticFilteringPreference.sites()
                var updated = CosmeticFilteringPreference.Sites(
                    selectedSites: current.selectedSites,
                    excludedSites: current.excludedSites,
                    includesGeneric: includesGeneric
                )
                updated.onlySelectedSites = current.onlySelectedSites
                CosmeticFilteringPreference.setSites(updated)
                filterManager.markNonSelectionChangesPending()
            }
        )
    }

    private var blockAutoplayBinding: Binding<Bool> {
        Binding(
            get: { dataManager.isNoAutoplayEnabled },
            set: { enabled in Task { await dataManager.setNoAutoplayEnabled(enabled) } }
        )
    }

    private var gpcLearnMore: AttributedString {
        var text = AttributedString(localized: "Learn More")
        text.link = URL(string: "https://globalprivacycontrol.org/faq#StateCompliance")
        return text
    }

    private var globalPrivacyControlBinding: Binding<Bool> {
        Binding(
            get: { dataManager.isGlobalPrivacyControlEnabled },
            set: { enabled in Task { await dataManager.setGlobalPrivacyControlEnabled(enabled) } }
        )
    }

    private var blockedRequestCountBinding: Binding<Bool> {
        Binding(
            get: { dataManager.isBlockedRequestCountEnabled },
            set: { enabled in
                if enabled {
                    showingBlockedCountWarning = true
                } else {
                    Task {
                        await dataManager.setBlockedRequestCountEnabled(false)
                        await filterManager.refreshDNRRules()
                    }
                }
            }
        )
    }

    private var siteOverrideCount: Int {
        SiteOverridesView.overrideSiteCount(
            filterManager: filterManager,
            dataManager: dataManager,
            ruleManager: zapperRuleManager
        )
    }

    private var nextScheduleSubtitle: Text {
        Text(String.localizedStringWithFormat(NSLocalizedString("Next update: %@", comment: "Auto-update schedule"), nextScheduleLine))
    }

    private var autoUpdateMasterDetail: Text? {
        if autoUpdateFiltersEnabled && !autoUpdateUserScriptsEnabled {
            return Text("Filter lists only")
        }
        if !autoUpdateFiltersEnabled && autoUpdateUserScriptsEnabled {
            return Text("Userscripts only")
        }
        let optedInCount = dataManager.activePerItemAutoUpdateOptInCount
        if !autoUpdateEnabled && optedInCount > 0 {
            return Text(
                String.localizedStringWithFormat(
                    NSLocalizedString(
                        "On for %d selected item(s)",
                        comment: "Automatic Updates summary when only per-item opt-ins are active"
                    ),
                    optedInCount
                )
            )
        }
        return nil
    }

    @ViewBuilder
    private var autoUpdateDiagnosticsDetail: some View {
        diagnosticsContainer {
            Section {
                diagnosticDetailView(title: "Background Update Agent", detail: launchAgentStatusLine)
                if launchAgentNeedsApproval {
                    Button("Open Login Items") {
                        AutoUpdateLaunchAgentManager.shared.openLoginItemsSettings()
                    }
                }
                diagnosticDetailView(
                    title: "Auto-Update",
                    detail: dataManager.autoUpdateIsRunning ? String(localized: "Updating…")
                        : (isAutoUpdateScheduleActive ? String(localized: "Enabled") : String(localized: "Disabled"))
                )
                diagnosticDetailView(title: "Update Interval", detail: intervalDescription(hours: autoUpdateIntervalHours))
                diagnosticDetailView(title: "Next update", detail: nextScheduleLine)
                diagnosticDetailView(title: "Last Update Check", detail: formatDiagnosticTime(dataManager.autoUpdateLastCheckTime))
                diagnosticDetailView(title: "Last Successful Update", detail: formatDiagnosticTime(dataManager.autoUpdateLastSuccessfulTime))
                diagnosticDetailView(title: "Foreground Catch-up", detail: foregroundCatchUpDiagnosticsLine)
            } footer: {
            }
        }
        .pageTitle("Background Diagnostics")
        .task {
            _ = await dataManager.refreshFromDiskIfModified(forceRead: true)
            await updateScheduleLine(shouldTriggerOverdue: false)
        }
    }

    /// macOS shows the diagnostics in a grouped Form like Settings; a plain
    /// List left an empty band and a divider above the first row.
    @ViewBuilder
    private func diagnosticsContainer<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        CompatibleGroupedForm { content() }
    }

    @ViewBuilder
    private func backgroundTaskDiagnosticsView(
        title: String,
        diagnostics: BackgroundTaskDiagnosticsSnapshot
    ) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(LocalizedStringKey(title))
                .font(.subheadline)
                .foregroundStyle(.secondary)
            Text(
                String.localizedStringWithFormat(
                    NSLocalizedString("Scheduling: %@", comment: "Background task diagnostics"),
                    diagnosticEventLine(
                        timestamp: diagnostics.lastScheduleAttemptTime,
                        result: diagnostics.lastScheduleResult,
                        error: diagnostics.lastScheduleError,
                        fallback: String(localized: "No submit attempt yet")
                    )
                )
            )
            Text(
                String.localizedStringWithFormat(
                    NSLocalizedString("Execution: %@", comment: "Background task diagnostics"),
                    backgroundTaskExecutionLine(diagnostics)
                )
            )
        }
        .font(.body)
    }

    @ViewBuilder
    private func diagnosticDetailView(title: String, detail: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(LocalizedStringKey(title))
                .font(.subheadline)
                .foregroundStyle(.secondary)
            Text(detail)
                .font(.body)
        }
    }


    @ViewBuilder
    private var settingsContent: some View {
        // A narrow window, like the widgets column: the pane's name on the
        // window's top row and the panes as a row of icons under it.
        VStack(spacing: 0) {
            VStack(spacing: 0) {
                StackWindowHeader(title: router.pane.title)
                SettingsPaneStrip(selection: $router.pane)
                    .padding(.horizontal, 12)
                    .padding(.bottom, 6)
                Divider().opacity(0.5)
            }
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                SettingsHeight.shared.chrome = height
            }
            paneView(router.pane)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .id(router.pane)
                .transition(.opacity)
        }
        .animation(.snappy(duration: 0.2), value: router.pane)
        .ignoresSafeArea(.container, edges: .top)
        .liquidGlassWindow()
        .onAppear {
            showAllListsSwitch = (appMode == .advanced)
            syncCosmeticFilteringState()
        }
        .onChangeCompat(of: dataManager.hasCompletedOnboarding) { _, _ in
            syncCosmeticFilteringState()
        }
        .onChangeCompat(of: appMode) { _, newMode in
            let isAdvanced = (newMode == .advanced)
            if showAllListsSwitch != isAdvanced {
                showAllListsSwitch = isAdvanced
            }
        }
        .sheet(item: $router.siteOverridesRequest) { request in
            SettingsSheet {
                SiteOverridesView(filterManager: filterManager, initialHost: request.host)
            }
        }
        .sheet(isPresented: $showingRegexRedirects) {
            SettingsSheet { RegexRedirectsView(filterManager: filterManager) }
        }
        .sheet(isPresented: $showingLogs) {
            SettingsSheet { LogsView().macToolbarTitle("Logs") }
        }
        .sheet(isPresented: $showingDiagnostics) {
            SettingsSheet { autoUpdateDiagnosticsDetail }
        }
    }

    @ViewBuilder
    private func paneView(_ pane: SettingsPane) -> some View {
        switch pane {
        case .general: generalPane
        case .protection: protectionPane
        case .network: NetworkSettingsPane()
        case .websites: websitesPane
        case .search: SearchSettingsPane()
        case .media: MediaSettingsPane()
        case .updates: updatesPane
        case .backup: backupPane
        case .advanced: advancedPane
        }
    }

    private var generalPane: some View {
        SettingsPaneLayout {
            SettingsRow("Appearance") {
                Picker("Appearance", selection: $appearance) {
                    ForEach(AppAppearance.allCases) { option in
                        Text(option.title).tag(option)
                    }
                }
                .labelsHidden()
                .fixedSize()
            }
            SettingsRow("Filter Lists") {
                SettingsCheckbox(
                    title: "Show All Lists",
                    isOn: showAllListsBinding,
                    note: Text("Adds search, reordering, custom lists and a manual Apply.")
                )
            }
            SettingsRow("Toolbar Button") {
                SettingsCheckbox(
                    title: "Blocked Request Count",
                    isOn: blockedRequestCountBinding,
                    note: Text("A count of blocked requests on the Safari button.")
                )
            }
            SettingsDivider()
            SettingsRow("Safari Extensions") {
                Button("Open Safari Extension Settings") {
                    SafariExtensionSetupSupport.openScriptsExtensionSettings()
                }
            }
        }
    }

    private var protectionPane: some View {
        SettingsPaneLayout {
            SettingsRow("Protection") {
                SettingsCheckbox(
                    title: "SafeGuard",
                    isOn: masterProtectionBinding,
                    note: Text("Turns all protection on or off.")
                )
                .disabled(filterManager.isReloadBusy)
            }
            SettingsDivider()
            SettingsRow("Components") {
                SettingsCheckbox(
                    title: "Content Filtering",
                    isOn: componentEnabledBinding(.filters),
                    note: Text("Blocks ads, trackers, and annoyances with your enabled filter lists.")
                )
                if !filterManager.pausedComponents.contains(.filters) {
                    SettingsCheckbox(
                        title: "Cosmetic Filtering",
                        isOn: cosmeticFilteringBinding,
                        note: Text("Hides leftover ad spaces on pages.")
                    )
                    if cosmeticFilteringEnabled {
                        SettingsCheckbox(
                            title: "Generic Rules",
                            isOn: cosmeticGenericRulesBinding,
                            note: Text("Rules for every site. Off makes pages lighter.")
                        )
                        .padding(.leading, 20)
                    }
                }
                SettingsCheckbox(
                    title: "Userscripts & Userstyles",
                    isOn: componentEnabledBinding(.userScripts),
                    note: Text("Runs your enabled userscripts and userstyles.")
                )
                SettingsCheckbox(
                    title: "Element Zapper",
                    isOn: componentEnabledBinding(.elementZapper),
                    note: Text("Applies the rules you made by zapping page elements.")
                )
                if filterManager.pausedComponents != .all {
                    SettingsCheckbox(
                        title: "Block Autoplay",
                        isOn: blockAutoplayBinding,
                        note: Text("Video and audio wait until you click the page.")
                    )
                }
            }
            .disabled(filterManager.isReloadBusy)
            SettingsRow(nil) {
                SettingsNote("For a single site, use the Safe Guard button in Safari.")
            }
        }
    }

    private var websitesPane: some View {
        SettingsPaneLayout {
            SettingsRow("Site Overrides") {
                HStack(spacing: 8) {
                    Button("Edit…") { router.showSiteOverrides(host: nil) }
                    let count = siteOverrideCount
                    if count > 0 {
                        Text("\(count)")
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                }
                SettingsNote("Per-site settings and Element Zapper rules.")
            }
            if ProtobufDataManager.safariSupportsRegexRedirects {
                SettingsRow("Regex Redirects") {
                    Button("Edit…") { showingRegexRedirects = true }
                }
            }
            if !ProtobufDataManager.safariHasGlobalPrivacyControl {
                SettingsDivider()
                SettingsRow("Privacy") {
                    SettingsCheckbox(
                        title: "Global Privacy Control",
                        isOn: globalPrivacyControlBinding,
                        note: Text("Asks sites not to sell or share your data. It may make you easier to fingerprint.")
                            + Text(" ") + Text(gpcLearnMore)
                    )
                }
            }
        }
    }

    private var updatesPane: some View {
        SettingsPaneLayout {
            SettingsRow("Automatic Updates") {
                SettingsCheckbox(title: "Filter Lists", isOn: autoUpdateFiltersToggleBinding)
                SettingsCheckbox(title: "Userscripts", isOn: autoUpdateUserScriptsToggleBinding)
                if let detail = autoUpdateMasterDetail {
                    SettingsNote(detail)
                }
            }
            SettingsRow("Update Interval") {
                Picker("Update Interval", selection: autoUpdateIntervalBinding) {
                    ForEach(Self.autoUpdateIntervalPresets, id: \.self) { hours in
                        Text(intervalDescription(hours: hours)).tag(hours)
                    }
                }
                .labelsHidden()
                .fixedSize()
                .disabled(!isAutoUpdateScheduleActive)
                if isAutoUpdateScheduleActive {
                    SettingsNote(nextScheduleSubtitle)
                }
            }
            SettingsRow(nil) {
                SettingsCheckbox(
                    title: "Background Update Agent",
                    isOn: backgroundAgentEnabledBinding,
                    note: Text("Updates filters even when Safe Guard isn't running.")
                )
                .disabled(!isAutoUpdateScheduleActive)
            }
            SettingsDivider()
            SettingsRow("SafeGuard") {
                SettingsCheckbox(
                    title: "Automatically Check for Updates",
                    isOn: $appUpdater.automaticallyChecksForUpdates
                )
                HStack(spacing: 8) {
                    Button("Check for Updates…") { appUpdater.checkForUpdates() }
                        .disabled(!appUpdater.canCheckForUpdates)
                    Text(appVersionLine)
                        .foregroundStyle(.secondary)
                }
            }
        }
    }

    private var appVersionLine: String {
        let info = Bundle.main.infoDictionary
        let version = info?["CFBundleShortVersionString"] as? String ?? "?"
        let build = info?["CFBundleVersion"] as? String ?? "?"
        return "\(version) (\(build))"
    }

    private var backupPane: some View {
        SettingsPaneLayout {
            SettingsRow("Local Backup") {
                HStack(spacing: 8) {
                    Button("Export…") { exportBackup() }
                    Button("Import…") { showingImportDialog = true }
                }
                SettingsNote("Filter lists, userscripts, site settings and preferences, in one file.")
            }
        }
    }

    private var advancedPane: some View {
        SettingsPaneLayout {
            SettingsRow("Diagnostics") {
                HStack(spacing: 8) {
                    Button("View Logs") { showingLogs = true }
                    Button("Background Diagnostics") { showingDiagnostics = true }
                }
            }
            SettingsDivider()
            SettingsRow("Reset") {
                Button(isRestarting ? "Restarting…" : "Restart Onboarding", role: .destructive) {
                    showingRestartConfirmation = true
                }
                .disabled(isRestarting)
                SettingsNote("This will remove all filters, userscripts, and preferences, then relaunch the onboarding flow.")
            }
            SettingsDivider()
            SettingsRow("Help") {
                HStack(spacing: 8) {
                    Button("Source Code") { openURL(Self.sourceCodeURL) }
                    Button("Report an Issue") { openURL(Self.reportIssueURL) }
                }
            }
        }
    }

    private func handleAutoUpdateConfigChange() async {
        await SharedAutoUpdateManager.shared.resetScheduleAfterConfigurationChange()
        await updateScheduleLine()
    }

}
extension SettingsView {

    // MARK: - Backup/Restore

    private func exportFilename() -> String {
        let formatter = DateFormatter()
        formatter.dateFormat = "yyyy-MM-dd"
        return "SafeGuard-Backup-\(formatter.string(from: Date())).json"
    }

    private func exportBackup() {
        Task { @MainActor in
            let data: Data
            do {
                let backup = try await BackupManager.createBackup(filterManager: filterManager)
                data = try await Task.detached(priority: .utility) {
                    try BackupManager.exportData(backup: backup)
                }.value
            } catch {
                await ConcurrentLogManager.shared.operation("settings-export", fields: ["result": "creation-failed"], level: .error)
                backupStatusMessage = String.localizedStringWithFormat(
                    NSLocalizedString("Export failed: %@", comment: "Backup export failure"),
                    error.localizedDescription
                )
                showingBackupStatus = true
                return
            }

            // Attach the save panel to the window as a sheet. A free-floating
            // panel let every extra click on Export stack another dialog (#625).
            guard let window = NSApp.keyWindow ?? NSApp.mainWindow, window.attachedSheet == nil else { return }
            let panel = NSSavePanel()
            panel.allowedContentTypes = [.json]
            panel.nameFieldStringValue = exportFilename()
            panel.beginSheetModal(for: window) { response in
                guard response == .OK, let url = panel.url else {
                    Task { await ConcurrentLogManager.shared.operation("settings-export", fields: ["result": "cancelled"]) }
                    return
                }
                do {
                    try url.withSecurityScopedAccess { accessibleURL in
                        try data.write(to: accessibleURL, options: .atomic)
                    }
                    Task { await ConcurrentLogManager.shared.operation("settings-export", fields: ["result": "saved", "bytes": String(data.count)]) }
                } catch {
                    let failure = error as NSError
                    Task { await ConcurrentLogManager.shared.operation("settings-export", fields: ["result": "failed", "domain": failure.domain, "code": String(failure.code)], level: .error) }
                    backupStatusMessage = String.localizedStringWithFormat(
                        NSLocalizedString("Export failed: %@", comment: "Backup export failure"),
                        error.localizedDescription
                    )
                    showingBackupStatus = true
                }
            }
        }
    }

    private func handleImportResult(_ result: Result<[URL], Error>) {
        switch result {
        case .success(let urls):
            guard let url = urls.first else { return }
            Task { @MainActor in
                do {
                    let backup = try await Task.detached(priority: .utility) {
                        try url.withSecurityScopedAccess { accessibleURL in
                            try BackupManager.importData(from: Data(contentsOf: accessibleURL))
                        }
                    }.value
                    pendingBackup = backup
                    showingRestoreBackupConfirmation = true
                } catch {
                    backupStatusMessage = String.localizedStringWithFormat(
                        NSLocalizedString("Failed to read backup: %@", comment: "Backup import read failure"),
                        error.localizedDescription
                    )
                    showingBackupStatus = true
                }
            }
        case .failure(let error):
            backupStatusMessage = String.localizedStringWithFormat(
                NSLocalizedString("Import failed: %@", comment: "Backup import failure"),
                error.localizedDescription
            )
            showingBackupStatus = true
        }
    }

    private func performRestore() {
        guard let backup = pendingBackup else { return }
        pendingBackup = nil
        Task {
            do {
                try await BackupManager.restoreBackup(backup, filterManager: filterManager)
            } catch {
                backupStatusMessage = String.localizedStringWithFormat(
                    NSLocalizedString("Import failed: %@", comment: "Backup import failure"),
                    error.localizedDescription
                )
                showingBackupStatus = true
                return
            }
            await MainActor.run {
                syncCosmeticFilteringState()
            }
            await SharedAutoUpdateManager.shared.resetScheduleAfterConfigurationChange()
            // Apply straight away instead of asking for a manual Apply tap (#630).
            // The Apply sheet reports progress; an alert here would race it for the presenter.
            filterManager.forceApplyChanges(checkForUpdates: true)
        }
    }

    // MARK: - User Defaults / Onboarding

    private func restartOnboarding() {
        guard !isRestarting else { return }
        isRestarting = true
        showingRestartConfirmation = false
        stopTimer()

        Task {
            defer {
                Task { @MainActor in isRestarting = false }
            }
            await filterManager.completeResetForOnboarding()
            await MainActor.run {
                syncCosmeticFilteringState()
                isCosmeticFilteringExpanded = false
                nextScheduleLine = String(localized: "Waiting")
                nextUpdateValue = String(localized: "Waiting")
            }
            await updateScheduleLine()
        }
    }

    private func syncCosmeticFilteringState() {
        cosmeticFilteringEnabled = CosmeticFilteringPreference.isEnabled()
        cosmeticIncludesGeneric = CosmeticFilteringPreference.sites().includesGeneric
        if !cosmeticFilteringEnabled {
            isCosmeticFilteringExpanded = false
        }
    }

    private static func nearestPreset(to hours: Double) -> Double {
        autoUpdateIntervalPresets.min(by: { abs($0 - hours) < abs($1 - hours) }) ?? 6
    }

    private func intervalDescription(hours: Double) -> String {
        if hours.truncatingRemainder(dividingBy: 24) == 0 {
            let days = Int(hours / 24)
            return localizedIntervalCount("Every %d days", count: days)
        }

        if hours >= 24 {
            let days = Int(hours / 24)
            let remainingHours = Int(hours) % 24
            if remainingHours == 0 {
                return localizedIntervalCount("Every %d days", count: days)
            }
            let duration = TimeInterval(hours * 3600)
            let formattedDuration = LocalizedFormatting.dateComponentsFormatter(
                allowedUnits: [.day, .hour],
                unitsStyle: .abbreviated,
                maximumUnitCount: 2
            ).string(from: duration)

            return String.localizedStringWithFormat(
                NSLocalizedString("Every %@", comment: "Auto-update interval"),
                formattedDuration ?? "\(days) \(remainingHours)"
            )
        }

        return localizedIntervalCount("Every %d hours", count: Int(hours))
    }

    private func localizedIntervalCount(_ key: String, count: Int) -> String {
        String.localizedStringWithFormat(
            NSLocalizedString(key, comment: "Auto-update interval"),
            count
        )
    }

    private func shortSchedule(_ status: SharedAutoUpdateManager.AutoUpdateStatus) -> String {
        if status.isRunning { return String(localized: "Updating…") }
        guard let scheduledAt = status.scheduledAt, let remaining = status.remaining else {
            return String(localized: "Waiting")
        }
        if status.isOverdue || remaining < 60 { return String(localized: "Due Now") }
        return LocalizedFormatting.relativeDateTimeFormatter(unitsStyle: .abbreviated)
            .localizedString(for: scheduledAt, relativeTo: Date())
    }

    private func formatSchedule(scheduledAt: Date?, remaining: TimeInterval?, isOverdue: Bool, isRunning: Bool)
        -> String
    {
        guard let scheduledAt, let remaining else {
            return String(localized: "Waiting")
        }

        if isOverdue || remaining <= 0 {
            if isRunning {
                return String(localized: "Updating…")
            }
            return String(localized: "due now")
        }

        let componentsFormatter = LocalizedFormatting.dateComponentsFormatter(
            allowedUnits: [.day, .hour, .minute],
            unitsStyle: .short,
            maximumUnitCount: 2
        )
        let relative = componentsFormatter.string(from: remaining) ?? String(localized: "soon")

        let timeFormatter = LocalizedFormatting.timeFormatter()
        let timeString = timeFormatter.string(from: scheduledAt)

        return String.localizedStringWithFormat(
            NSLocalizedString("in %@ (%@)", comment: "Relative schedule"),
            relative,
            timeString
        )
    }

    private var foregroundCatchUpDiagnosticsLine: String {
        let timestamp = autoUpdateDiagnostics.lastForegroundCatchUpTime
        guard timestamp > 0 else {
            return String(localized: "No foreground catch-up recorded")
        }

        return String.localizedStringWithFormat(
            NSLocalizedString("%@ %@", comment: "Diagnostic event summary"),
            humanReadableDiagnosticResult(autoUpdateDiagnostics.lastForegroundCatchUpReason),
            formatDiagnosticTime(timestamp)
        )
    }

    private func formatDiagnosticTime(_ timestamp: Int64) -> String {
        guard timestamp > 0 else { return String(localized: "never") }
        let formatter = LocalizedFormatting.relativeDateTimeFormatter(unitsStyle: .short)
        return formatter.localizedString(
            for: Date(timeIntervalSince1970: TimeInterval(timestamp)),
            relativeTo: Date()
        )
    }

    private func diagnosticEventLine(
        timestamp: Int64,
        result: String,
        error: String,
        fallback: String
    ) -> String {
        guard timestamp > 0 else { return fallback }
        let normalizedResult = result.isEmpty ? AutoUpdateDiagnosticResult.recorded.rawValue : result
        let status = humanReadableDiagnosticResult(normalizedResult)
        if error.isEmpty {
            return String.localizedStringWithFormat(
                NSLocalizedString("%@ %@", comment: "Diagnostic event summary"),
                status,
                formatDiagnosticTime(timestamp)
            )
        }
        return String.localizedStringWithFormat(
            NSLocalizedString("%@ %@, %@", comment: "Diagnostic event summary with error"),
            status,
            formatDiagnosticTime(timestamp),
            error
        )
    }

    private func backgroundTaskExecutionLine(_ diagnostics: BackgroundTaskDiagnosticsSnapshot) -> String {
        if diagnostics.lastExpirationTime >= diagnostics.lastCompletionTime,
           diagnostics.lastExpirationTime >= diagnostics.lastStartTime,
           diagnostics.lastExpirationTime > 0
        {
            return String.localizedStringWithFormat(
                NSLocalizedString("Expired %@", comment: "Background task execution status"),
                formatDiagnosticTime(diagnostics.lastExpirationTime)
            )
        }

        if diagnostics.lastCompletionTime > 0 {
            return String.localizedStringWithFormat(
                NSLocalizedString("%@ %@", comment: "Diagnostic event summary"),
                humanReadableDiagnosticResult(diagnostics.lastCompletionResult),
                formatDiagnosticTime(diagnostics.lastCompletionTime)
            )
        }

        if diagnostics.lastStartTime > 0 {
            return String.localizedStringWithFormat(
                NSLocalizedString("Started %@", comment: "Background task execution status"),
                formatDiagnosticTime(diagnostics.lastStartTime)
            )
        }

        return String(localized: "No background run recorded")
    }

    private func humanReadableDiagnosticResult(_ value: String) -> String {
        guard let result = AutoUpdateDiagnosticResult(
            rawValue: value.isEmpty ? AutoUpdateDiagnosticResult.recorded.rawValue : value
        ) else {
            return value.replacingOccurrences(of: "_", with: " ").localizedCapitalized
        }

        switch result {
        case .registered:
            return String(localized: "Registered")
        case .failed:
            return String(localized: "Failed")
        case .submitted:
            return String(localized: "Submitted")
        case .infoPlistMissing:
            return String(localized: "Info.plist missing")
        case .tooManyPending:
            return String(localized: "Too many pending tasks")
        case .unavailable:
            return String(localized: "Unavailable")
        case .schedulerError:
            return String(localized: "Scheduler error")
        case .submitFailed:
            return String(localized: "Submit failed")
        case .completed:
            return String(localized: "Completed")
        case .timedOut:
            return String(localized: "Timed out")
        case .deferred:
            return String(localized: "Deferred")
        case .overdue:
            return String(localized: "Overdue catch-up")
        case .dueSoon:
            return String(localized: "Due soon catch-up")
        case .recorded:
            return String(localized: "Recorded")
        @unknown default:
            return value.replacingOccurrences(of: "_", with: " ").localizedCapitalized
        }
    }



    private func updateScheduleLine(shouldTriggerOverdue: Bool = true) async {
        let launchAgentStatus = await AutoUpdateLaunchAgentManager.shared.currentStatusForDisplay()
        guard !Task.isCancelled else { return }
        let agentIntentionallyOff = backgroundAgentDisabled && !launchAgentStatus.isRegistered
        let launchAgentDetail = agentIntentionallyOff
            ? String(localized: "Background agent off (updates run while Safe Guard is open)")
            : launchAgentStatus.detail
        let launchAgentApproval = agentIntentionallyOff ? false : launchAgentStatus.needsApproval

        guard isAutoUpdateScheduleActive else {
            await MainActor.run {
                nextScheduleLine = String(localized: "Disabled")
                nextUpdateValue = String(localized: "Off")
                isOverdue = false
                launchAgentStatusLine = launchAgentDetail
                launchAgentNeedsApproval = launchAgentApproval
            }
            return
        }

        let status = await SharedAutoUpdateManager.shared.nextScheduleStatus()

        let scheduleDescription = formatSchedule(
            scheduledAt: status.scheduledAt, remaining: status.remaining,
            isOverdue: status.isOverdue, isRunning: status.isRunning)
        let shortDescription = shortSchedule(status)
        await MainActor.run {
            nextScheduleLine = scheduleDescription
            nextUpdateValue = shortDescription
            isOverdue = status.isOverdue
            launchAgentStatusLine = launchAgentDetail
            launchAgentNeedsApproval = launchAgentApproval
        }

        // Trigger overdue updates ONLY on first call (not recursive)
        if shouldTriggerOverdue && status.isOverdue && !status.isRunning {
            await SharedAutoUpdateManager.shared.maybeRunAutoUpdate(
                trigger: "SettingsOverdueDetection", force: true)
            // Refresh display WITHOUT retriggering overdue check
            await updateScheduleLine(shouldTriggerOverdue: false)
        }
    }

    @MainActor
    private func startTimer() {
        guard isAutoUpdateScheduleActive else {
            scheduleRefreshTimer.stop()
            return
        }
        scheduleRefreshTimer.start(interval: 30) {
            await updateScheduleLine(shouldTriggerOverdue: false)
        }
    }

    @MainActor
    private func stopTimer() {
        scheduleRefreshTimer.stop()
    }
}

/// Owns the settings schedule-refresh timer so it can be invalidated without
/// relying on a SwiftUI value-type method capture staying alive.
@MainActor
private final class ScheduleRefreshTimer: ObservableObject {
    private var timer: Timer?
    private var onTick: (@MainActor () async -> Void)?

    func start(interval: TimeInterval, onTick: @escaping @MainActor () async -> Void) {
        stop()
        self.onTick = onTick
        let timer = Timer(timeInterval: interval, repeats: true) { [weak self] _ in
            Task { @MainActor in
                guard let self, let onTick = self.onTick else { return }
                await onTick()
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    func stop() {
        timer?.invalidate()
        timer = nil
        onTick = nil
    }

    deinit {
        timer?.invalidate()
    }
}

/// Floating bottom accessory shown while blocking is paused.
struct PauseBlockingBanner: View {
    @ObservedObject var filterManager: AppFilterManager

    private var pausedSubtitle: String? {
        let normalized = filterManager.pausedComponents.intersection(.all)
        guard !normalized.isEmpty else { return nil }
        if normalized == .all {
            return nil
        }
        return PauseBlockingCopy.pausedSummary(for: normalized)
    }

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "shield.slash.fill")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.orange)

            VStack(alignment: .leading, spacing: 1) {
                Text("Protection Paused")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    .minimumScaleFactor(0.85)
                if let pausedSubtitle {
                    Text(pausedSubtitle)
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
            }
            .layoutPriority(1)

            Spacer(minLength: 8)

            Button {
                Task { await filterManager.setBlockingPaused(false) }
            } label: {
                if filterManager.isLoading {
                    ProgressView()
                        .controlSize(.small)
                } else {
                    Text("Resume")
                        .font(.caption.weight(.semibold))
                }
            }
            // Inside macOS 26 Liquid Glass, a prominent orange bezel double-vibrances into
            // washed-out yellow behind white text (#1232). Keep a neutral capsule bezel.
            .buttonStyle(.bordered)
            .controlSize(.small)
            .modifier(CapsuleButtonShapeCompat())
            .fixedSize()
            .disabled(filterManager.isReloadBusy)
            .accessibilityLabel("Resume Blocking")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
    }
}

private struct CapsuleButtonShapeCompat: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 15.0, macOS 14.0, *) {
            content.buttonBorderShape(.capsule)
        } else {
            content
        }
    }
}

/// The pause control every tab shows in the same leading spot. A tap pauses or
/// resumes every component; individual defaults live in Settings > Protection.
struct PauseBlockingToolbarItem: ToolbarContent {
    @ObservedObject var filterManager: AppFilterManager

    var body: some ToolbarContent {
        ToolbarItem(placement: .navigation) {
            PauseBlockingButton(filterManager: filterManager)
        }
    }
}

struct PauseBlockingButton: View {
    @ObservedObject var filterManager: AppFilterManager

    private func setPaused(_ pause: Bool) {
        if pause {
        }
        Task { await filterManager.setBlockingPaused(pause) }
    }

    var body: some View {
        let isPaused = !filterManager.pausedComponents.isEmpty
        let title: LocalizedStringKey = isPaused ? "Resume Blocking" : "Pause Blocking"
        let pauseBinding = Binding(
            get: { isPaused },
            set: { newValue in
                guard newValue != isPaused else { return }
                setPaused(newValue)
            }
        )
        return Toggle(isOn: pauseBinding) {
            Label(title, systemImage: "pause.fill")
        }
        .toggleStyle(.button)
        .help(title)
        .disabled(filterManager.isReloadBusy)
    }
}
