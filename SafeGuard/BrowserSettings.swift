import AppKit
import SafeGuardCore

@MainActor
enum BrowserSettings {
    private static let manager = AppFilterManager.app
    private static let scripts = UserScriptManager.shared
    private static let store = ProtobufDataManager.shared
    private static let defaults = UserDefaults.standard
    private static var writing = false

    static func handle(_ id: UUID, key: String? = nil) async {
        guard let directory = try? BrowserExchange.directory() else { return }
        let input = directory.appendingPathComponent(id.uuidString)
        let output = input.appendingPathExtension("reply")
        guard let timestamp = try? input.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate,
              abs(timestamp.timeIntervalSinceNow) < 60,
              let data = try? Data(contentsOf: input),
              (try? FileManager.default.removeItem(at: input)) != nil else { return }
        let result: [String: Any]
        do {
            guard data.count <= BrowserExchange.maxRequestBytes else { throw BrowserExchange.RequestTooLarge() }
            guard let parsed = try JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let command = parsed["command"] as? String else { return }
            let request = try BrowserExchange.open(parsed, key: key)
            await SafeGuardLaunchSetup.run()
            await manager.waitUntilReady()
            result = try await execute(command, request)
        } catch {
            result = ["error": error.localizedDescription]
        }
        if let bytes = try? JSONSerialization.data(withJSONObject: result) {
            try? bytes.write(to: output, options: .atomic)
            BrowserExchange.postReply()
            Task {
                try? await Task.sleep(for: .seconds(90))
                try? FileManager.default.removeItem(at: output)
            }
        }
    }

    private static func execute(_ command: String, _ request: [String: Any]) async throws -> [String: Any] {
        let value = request["value"] as? String ?? ""
        let enabled = request["enabled"] as? Bool == true
        let media = MediaDownloadManager.shared
        let dns = EncryptedDNSController.shared
        var search = SearchPreferences.load()
        let invalid = CocoaError(.validationMissingMandatoryProperty)
        if command == "state" {
            _ = await store.refreshFromDiskIfModified()
            return snapshot()
        }
        if command == "jobs" {
            await media.refresh()
            let data = try JSONEncoder().encode(media.jobs)
            return ["jobs": try JSONSerialization.jsonObject(with: data), "ready": media.tools.isReady,
                    "hasYouTubeFile": media.hasYouTubeFile,
                    "autoYouTubeRetry": media.automaticYouTubeRetry,
                    "youtubeRetryIDs": media.jobs.filter(\.canRetryWithYouTubeSession).map(\.id),
                    "updating": media.isUpdatingTools, "serviceError": media.serviceError ?? ""]
        }
        if command == "network" {
            await dns.refresh()
            return ["installed": dns.installed, "enabled": dns.enabled, "provider": dns.providerID,
                    "providers": EncryptedDNSProvider.all.map { ["id": $0.id, "name": $0.name] },
                    "message": dns.error ?? ""]
        }
        guard !writing else { return ["error": "Another change is in progress. Try again."] }
        writing = true
        defer { writing = false }
        switch command {
        case "recommended":
            guard !manager.isApplyInFlight else { throw invalid }
            manager.setFilterListSelections(manager.filterLists.compactMap {
                FilterListLoader.recommendedFilterNames.contains($0.name) ? ($0.id, true) : nil
            })
        case "appearance":
            guard let appearance = AppAppearance(rawValue: value) else { throw invalid }
            defaults.set(appearance.rawValue, forKey: AppAppearance.storageKey)
            appearance.applyNativeAppearance()
        case "content", "userscripts", "zapper":
            let component: BlockingPauseComponents = command == "content" ? .filters : command == "userscripts" ? .userScripts : .elementZapper
            var paused = manager.pausedComponents
            if enabled { paused.remove(component) } else { paused.insert(component) }
            guard await manager.setPausedComponents(paused) else { throw invalid }
        case "cosmetic":
            CosmeticFilteringPreference.setEnabled(enabled)
            manager.markNonSelectionChangesPending()
        case "generic":
            let old = CosmeticFilteringPreference.sites()
            var next = CosmeticFilteringPreference.Sites(selectedSites: old.selectedSites, excludedSites: old.excludedSites, includesGeneric: enabled)
            next.onlySelectedSites = old.onlySelectedSites
            CosmeticFilteringPreference.setSites(next)
            manager.markNonSelectionChangesPending()
        case "gpc":
            guard await store.setGlobalPrivacyControlEnabled(enabled) else { throw invalid }
        case "autoplay":
            guard await store.setNoAutoplayEnabled(enabled) else { throw invalid }
        case "count":
            await store.setBlockedRequestCountEnabled(enabled)
            _ = await manager.refreshDNRRules()
        case "agent":
            await store.setBackgroundAgentDisabled(!enabled)
            _ = AutoUpdateLaunchAgentManager.shared.reconcileWithAutoUpdateSetting(store.isAutoUpdateScheduleActive && enabled)
        case "addRedirect", "redirect", "removeRedirect":
            var rules = RegexRedirectPreference.rules()
            if command == "addRedirect" {
                guard let target = request["target"] as? String else { throw invalid }
                if let error = RegexRedirectPreference.validationError(pattern: value, replacement: target) { return ["error": error] }
                let rule = RegexRedirectPreference.Rule(pattern: value, replacement: target)
                guard !RegexRedirectPreference.hasMatchConflict([rule], existing: rules) else { throw invalid }
                rules.append(rule)
            } else {
                guard let i = rules.firstIndex(where: { $0.id.uuidString == value }) else { throw invalid }
                if command == "redirect" { rules[i].isEnabled = enabled } else { rules.remove(at: i) }
            }
            RegexRedirectPreference.setRules(rules)
            _ = await manager.refreshDNRRules()
        case "filter":
            guard let id = UUID(uuidString: value), manager.filterLists.contains(where: { $0.id == id }),
                  !manager.isApplyInFlight else { throw invalid }
            manager.setFilterListSelection(id: id, selected: enabled)
        case "addFilter":
            guard let url = FilterListURLSupport.validatedRemoteURL(from: value) else { throw invalid }
            guard !manager.hasFilterList(at: url) else { throw CocoaError(.fileWriteFileExists) }
            manager.addFilterList(name: "", urlString: url.absoluteString)
        case "removeFilter":
            guard let list = manager.filterLists.first(where: { $0.id.uuidString == value && $0.isCustom }) else { throw invalid }
            manager.removeCustomFilterList(list)
        case "apply":
            guard !manager.isApplyInFlight, !manager.isLoading, !manager.isAutoUpdateRunning else { throw invalid }
            if !store.hasCompletedOnboarding {
                scripts.markInitialSetupComplete()
                manager.markFreshInstallMigrationsComplete()
                guard await store.setHasCompletedOnboarding(true) else { throw CocoaError(.fileWriteUnknown) }
            }
            manager.forceApplyChanges(checkForUpdates: true)
        case "script", "removeScript":
            guard let script = scripts.userScripts.first(where: { $0.id.uuidString == value }) else { throw invalid }
            if command == "removeScript" {
                guard !scripts.isDefaultUserScript(script) else { throw invalid }
                await scripts.removeUserScript(script)
            } else {
                var ids = Set(scripts.userScripts.filter(\.isEnabled).map(\.id))
                if enabled { ids.insert(script.id) } else { ids.remove(script.id) }
                await scripts.setEnabledScripts(withIDs: ids)
                guard scripts.userScripts.first(where: { $0.id == script.id })?.isEnabled == enabled else { throw invalid }
            }
        case "addScript":
            guard let url = URL(string: value), url.scheme == "https", url.host != nil else { throw invalid }
            if let error = await scripts.addUserScript(from: url) { throw error }
        case "pause":
            guard await manager.setBlockingPaused(enabled) else { throw invalid }
        case "engine":
            guard SearchPreferences.engines.contains(where: { $0.id == value }) || value.isEmpty else { throw invalid }
            search.redirectEnabled = !value.isEmpty
            if !value.isEmpty { search.engineID = value }
            SearchPreferences.save(search)
        case "template":
            guard SearchPreferences.isValidTemplate(value) else { throw invalid }
            search.customTemplate = value
            search.engineID = SearchPreferences.customEngineID
            search.redirectEnabled = true
            SearchPreferences.save(search)
        case "builtin":
            guard SearchPreferences.builtinBangs.contains(where: { $0.trigger == value }) else { throw invalid }
            search.disabledBuiltins.removeAll { $0 == value }
            if !enabled { search.disabledBuiltins.append(value) }
            SearchPreferences.save(search)
        case "addBang", "removeBang":
            if command == "addBang" {
                guard let target = request["target"] as? String,
                      SearchPreferences.isValidTemplate(target), value.count < 50 else { throw invalid }
                let bang = SearchPreferences.Bang(trigger: value, name: value, template: target)
                guard !bang.normalizedTrigger.isEmpty, !bang.normalizedTrigger.contains(where: { $0.isWhitespace }) else { throw invalid }
                search.customBangs.removeAll { $0.normalizedTrigger == bang.normalizedTrigger }
                search.customBangs.append(bang)
            } else { search.customBangs.removeAll { $0.id.uuidString == value } }
            SearchPreferences.save(search)
        case "bangs":
            search.bangsEnabled = enabled
            SearchPreferences.save(search)
        case "audio":
            guard MediaAudioFormat(rawValue: value) != nil else { throw invalid }
            defaults.set(value, forKey: MediaSettings.audioFormatKey)
        case "video":
            guard MediaVideoQuality(rawValue: value) != nil else { throw invalid }
            defaults.set(value, forKey: MediaSettings.videoQualityKey)
        case "music": defaults.set(enabled, forKey: MediaSettings.addToMusicKey)
        case "notify": defaults.set(enabled, forKey: MediaSettings.notifyKey)
        case "playlist": defaults.set(String(value.prefix(200)), forKey: MediaSettings.playlistKey)
        case "defaultFolder": defaults.removeObject(forKey: MediaSettings.folderKey)
        case "folder", "restore":
            let panel = NSOpenPanel()
            panel.canChooseDirectories = command == "folder"
            panel.canChooseFiles = !panel.canChooseDirectories
            panel.canCreateDirectories = panel.canChooseDirectories
            NSApp.activate()
            if panel.runModal() == .OK, let url = panel.url {
                if command == "folder" { defaults.set(url.path, forKey: MediaSettings.folderKey) }
                else {
                    let backup = try BackupManager.importData(from: Data(contentsOf: url))
                    try await BackupManager.restoreBackup(backup, filterManager: manager)
                    await SharedAutoUpdateManager.shared.resetScheduleAfterConfigurationChange()
                    manager.forceApplyChanges(checkForUpdates: true)
                }
            }
        case "backup":
            let backup = try await BackupManager.createBackup(filterManager: manager)
            let data = try BackupManager.exportData(backup: backup)
            let panel = NSSavePanel()
            panel.nameFieldStringValue = "SafeGuard.json"
            NSApp.activate()
            if panel.runModal() == .OK, let url = panel.url { try data.write(to: url, options: .atomic) }
        case "tools": media.updateTools()
        case "clear": media.clearFinished()
        case "forgetYouTubeFile": media.forgetYouTubeFile()
        case "autoYouTubeRetry": media.setAutomaticYouTubeRetry(enabled)
        case "startMedia":
            guard MediaDownloadLink.isDownloadablePage(value),
                  let raw = request["kind"] as? String, let kind = MediaKind(rawValue: raw) else { throw invalid }
            media.enqueue(url: value, kind: kind, format: request["format"] as? String, fromSafariButton: true)
        case "retryYouTubeSession":
            await media.refresh()
            guard let job = media.jobs.first(where: { $0.id == value && $0.canRetryWithYouTubeSession }),
                  let text = request["cookies"] as? String else { throw invalid }
            guard text.utf8.count <= BrowserExchange.maxSessionBytes else { throw BrowserExchange.RequestTooLarge() }
            guard await media.retryWithSession(job, data: Data(text.utf8)) else { throw invalid }
        case "retrySavedYouTube":
            await media.refresh()
            guard let job = media.jobs.first(where: { $0.id == value && $0.canRetryWithYouTubeSession }) else { throw invalid }
            guard media.hasYouTubeFile else { throw invalid }
            media.retryWithSavedFile(job)
        case "reveal", "retry", "cancel", "remove":
            guard let job = media.jobs.first(where: { $0.id == value }) else { throw invalid }
            if command == "reveal" { media.reveal(job) }
            if command == "retry" { media.retry(job) }
            if command == "cancel" { media.cancel(job) }
            if command == "remove" { media.remove(job) }
        case "dns":
            if value.isEmpty { await dns.remove() }
            else {
                guard EncryptedDNSProvider.all.contains(where: { $0.id == value }) else { throw invalid }
                dns.providerID = value
                await dns.install()
            }
            if let error = dns.error { return ["error": error] }
        case "filtersAuto", "scriptsAuto", "interval":
            if command == "interval" {
                guard let hours = Double(value), [1,2,4,6,12,24,48,72,168].contains(hours) else { throw invalid }
                await store.setAutoUpdateIntervalHours(hours)
            } else {
                await store.setAutoUpdateCategories(
                    filtersEnabled: command == "filtersAuto" ? enabled : store.autoUpdateFiltersEnabled,
                    userScriptsEnabled: command == "scriptsAuto" ? enabled : store.autoUpdateUserScriptsEnabled)
            }
            await SharedAutoUpdateManager.shared.resetScheduleAfterConfigurationChange()
        case "appAuto": AppUpdater.shared.automaticallyChecksForUpdates = enabled
        case "update": AppUpdater.shared.checkForUpdates()
        case "safari": SafariExtensionSetupSupport.openScriptsExtensionSettings()
        default: throw invalid
        }
        return ["ok": true]
    }

    private static func snapshot() -> [String: Any] {
        let search = SearchPreferences.load()
        let filters: [[String: Any]] = manager.filterLists.map {
            ["id": $0.id.uuidString, "name": $0.name, "group": $0.category.rawValue,
             "enabled": $0.isSelected, "custom": $0.isCustom, "detail": $0.description]
        }
        let items: [[String: Any]] = scripts.userScripts.map {
            ["id": $0.id.uuidString, "name": $0.name, "enabled": $0.isEnabled,
             "custom": !scripts.isDefaultUserScript($0), "detail": $0.description]
        }
        let rules: [[String: Any]] = RegexRedirectPreference.rules().map {
            ["id": $0.id.uuidString, "pattern": $0.pattern, "target": $0.replacement, "enabled": $0.isEnabled]
        }
        let custom = search.customBangs.map { ["id": $0.id.uuidString, "trigger": $0.trigger, "target": $0.template] }
        let builtins: [[String: Any]] = SearchPreferences.builtinBangs.map {
            ["trigger": $0.trigger, "name": $0.name, "enabled": !search.disabledBuiltins.contains($0.trigger)]
        }
        let paused = manager.pausedComponents
        return [
            "appearance": defaults.string(forKey: AppAppearance.storageKey) ?? "system",
            "content": !paused.contains(.filters), "userscripts": !paused.contains(.userScripts),
            "zapper": !paused.contains(.elementZapper), "autoplay": store.isNoAutoplayEnabled,
            "cosmetic": CosmeticFilteringPreference.isEnabled(), "generic": CosmeticFilteringPreference.sites().includesGeneric,
            "gpc": store.isGlobalPrivacyControlEnabled, "count": store.isBlockedRequestCountEnabled,
            "agent": !store.backgroundAgentDisabled, "redirects": rules, "customBangs": custom,
            "template": search.customTemplate, "builtins": builtins,
            "version": Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "",
            "filters": filters, "scripts": items, "sites": store.disabledSites,
            "first": !store.hasCompletedOnboarding, "pending": manager.hasUnappliedChanges,
            "busy": manager.isApplyInFlight || manager.isLoading || manager.isAutoUpdateRunning, "failed": manager.hasError,
            "paused": BlockingPauseStore.isPaused(),
            "engines": SearchPreferences.engines.map { ["id": $0.id, "name": $0.name] },
            "engine": search.redirectEnabled ? search.engineID : "", "bangs": search.bangsEnabled,
            "audio": defaults.string(forKey: MediaSettings.audioFormatKey) ?? "m4a",
            "video": defaults.string(forKey: MediaSettings.videoQualityKey) ?? "p1080",
            "music": defaults.object(forKey: MediaSettings.addToMusicKey) as? Bool ?? true,
            "playlist": defaults.string(forKey: MediaSettings.playlistKey) ?? "SafeGuard",
            "notify": defaults.object(forKey: MediaSettings.notifyKey) as? Bool ?? true,
            "folder": defaults.string(forKey: MediaSettings.folderKey) ?? "",
            "filtersAuto": store.autoUpdateFiltersEnabled, "scriptsAuto": store.autoUpdateUserScriptsEnabled,
            "interval": store.autoUpdateIntervalHours, "appAuto": AppUpdater.shared.automaticallyChecksForUpdates
        ]
    }
}
