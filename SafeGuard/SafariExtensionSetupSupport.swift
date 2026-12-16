import Foundation
import SafariServices
import SafeGuardCore
import AppKit

enum SafariExtensionSetupSupport {
    struct ContentBlockerSlotState: Identifiable, Sendable {
        let id: Int
        let name: String
        let bundleIdentifier: String
        /// `nil` when Safari returned an error instead of a confirmed state.
        let rawIsEnabled: Bool?
        let isEnabled: Bool

        init(
            id: Int,
            name: String,
            bundleIdentifier: String,
            rawIsEnabled: Bool? = nil,
            isEnabled: Bool? = nil
        ) {
            self.id = id
            self.name = name
            self.bundleIdentifier = bundleIdentifier
            self.rawIsEnabled = rawIsEnabled
            self.isEnabled = isEnabled ?? (rawIsEnabled ?? false)
        }
    }

    static let scriptsExtensionIdentifier = "com.rtmo0.SafeGuard.Extension"
    static let currentPlatform: Platform = .macOS

    // Safari lazily creates a shared XPC connection. Concurrent first queries
    // from onboarding can race its initialization and abort in xpc_connection_resume.
    @MainActor
    static func contentBlockerSlotStates(forPlatform platform: Platform = currentPlatform) async -> [ContentBlockerSlotState] {
        let targets = ContentBlockerTargetManager.shared.allTargets(forPlatform: platform)
        var results: [ContentBlockerSlotState] = []
        for target in targets {
            let rawIsEnabled: Bool? = await withCheckedContinuation { continuation in
                SFContentBlockerManager.getStateOfContentBlocker(withIdentifier: target.bundleIdentifier) { state, error in
                    guard error == nil, let state = state else {
                        continuation.resume(returning: nil)
                        return
                    }
                    continuation.resume(returning: state.isEnabled)
                }
            }
            results.append(
                ContentBlockerSlotState(
                    id: target.slot,
                    name: target.displayName,
                    bundleIdentifier: target.bundleIdentifier,
                    rawIsEnabled: rawIsEnabled
                )
            )
        }
        return results
    }

    // Some simulator runtimes include SafariServices but cannot launch its
    // ContentBlockerLoader. A confirmed off switch is not a loader failure.
    static func simulatorLoaderUnavailable(_ states: [ContentBlockerSlotState]) -> Bool {
        false
    }

    static func allContentBlockersEnabled(forPlatform platform: Platform = currentPlatform) async -> Bool {
        let states = await contentBlockerSlotStates(forPlatform: platform)
        guard !states.isEmpty else { return false }
        return states.allSatisfy(\.isEnabled)
    }

    @MainActor
    static func openScriptsExtensionSettings() {
        SFSafariApplication.showPreferencesForExtension(
            withIdentifier: scriptsExtensionIdentifier
        ) { error in
            guard error != nil else { return }
            DispatchQueue.main.async {
                if let safariURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.apple.Safari") {
                    NSWorkspace.shared.openApplication(at: safariURL, configuration: NSWorkspace.OpenConfiguration())
                }
            }
        }
    }

    @MainActor
    static func scriptsExtensionEnabledState() async -> Bool? {
        return await withCheckedContinuation { continuation in
            SFSafariExtensionManager.getStateOfSafariExtension(
                withIdentifier: scriptsExtensionIdentifier
            ) { state, error in
                guard error == nil else {
                    continuation.resume(returning: nil)
                    return
                }
                continuation.resume(returning: state?.isEnabled)
            }
        }
    }
}
