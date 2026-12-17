import AppKit
import SafariServices
import SafeGuardCore

extension AppFilterManager {
    static let app = AppFilterManager()
}

/// Native entry points route to the extension's own tab, including Finder launches.
@MainActor
enum AppWindows {
    static func main() { open("filters") }
    static func downloads() { open("downloads") }
    static func settings(pane: String? = nil) { open(pane ?? "settings") }
    static func siteOverrides(host: String?) { open("websites", value: host) }

    static func open(_ section: String, value: String? = nil) {
        SFSafariApplication.dispatchMessage(
            withName: "safeguard:dashboard",
            toExtensionWithIdentifier: SafariExtensionSetupSupport.scriptsExtensionIdentifier,
            userInfo: ["action": "safeguard:dashboard", "section": section, "value": value ?? ""]
        ) { error in
            if error != nil {
                Task { @MainActor in SafariExtensionSetupSupport.openScriptsExtensionSettings() }
            }
        }
    }
}
