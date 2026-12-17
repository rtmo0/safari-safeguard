//
//  AppWindows.swift
//  Safe Guard
//
//  Safe Guard has no menu bar item and no Dock icon of its own: it is reached
//  from the Safari toolbar button. The popup wakes the app with a safeguard://
//  link, and this opens the window the link names. While one of its windows is
//  on screen the app shows in the Dock and the menu bar like any other app, so
//  it can be switched to and quit; with them all closed it is invisible again.
//

import AppKit
import SafeGuardCore

extension AppFilterManager {
    /// The one manager the app's windows and its safeguard:// links share.
    static let app = AppFilterManager()
}

@MainActor
enum AppWindows {
    /// The main window: filter lists, userscripts, features.
    static func main() {
        LaunchWindow.keep()
        show()
        if let window = NSApp.windows.first(where: isMainWindow) {
            window.makeKeyAndOrderFront(nil)
            return
        }
        // ⌘0 is the menu command that opens a new main window.
        if performMenuItem(key: "0", modifiers: [.command]) {
            present(isMainWindow)
        }
    }

    static func settings(pane: String? = nil) {
        if let pane, let settingsPane = SettingsPane(rawValue: pane) {
            SettingsRouter.shared.pane = settingsPane
        }
        openSettings()
    }

    static func siteOverrides(host: String?) {
        SettingsRouter.shared.showSiteOverrides(host: host)
        openSettings()
    }

    static func downloads() {
        show()
        if performMenuItem(key: "d", modifiers: [.command, .option]) {
            present { $0.identifier?.rawValue.hasPrefix(DownloadsWindow.id) == true }
        }
    }

    private static func openSettings() {
        show()
        // SwiftUI's Settings scene opens from its menu item (⌘,); there is no
        // other public way to open it without a view on screen.
        if performMenuItem(key: ",", modifiers: [.command]) {
            present { $0.identifier?.rawValue.contains("Settings") == true }
        }
    }

    // MARK: - Dock and menu bar

    /// Starts showing the app in the Dock while one of its windows is open.
    static func trackWindows() {
        let center = NotificationCenter.default
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.willCloseNotification, NSWindow.didMiniaturizeNotification] {
            center.addObserver(forName: name, object: nil, queue: .main) { _ in
                // A closing window is still visible while this posts.
                DispatchQueue.main.async { MainActor.assumeIsolated { refreshPresence() } }
            }
        }
    }

    static func refreshPresence() {
        guard !HeadlessLaunch.isHeadlessProcess else { return }
        let shown = NSApp.windows.contains { isAppWindow($0) && $0.isVisible }
        let wanted: NSApplication.ActivationPolicy = shown ? .regular : .accessory
        guard NSApp.activationPolicy() != wanted else { return }
        NSApp.setActivationPolicy(wanted)
        if shown { NSApp.activate() }
    }

    private static func show() {
        if NSApp.activationPolicy() != .regular {
            NSApp.setActivationPolicy(.regular)
        }
        NSApp.activate()
    }

    static func isMainWindow(_ window: NSWindow) -> Bool {
        isAppWindow(window)
            && window.identifier?.rawValue.contains("Settings") != true
            && window.identifier?.rawValue.hasPrefix(DownloadsWindow.id) != true
            && window.identifier?.rawValue.hasPrefix(WindowStack.identifierPrefix) != true
    }

    private static func isAppWindow(_ window: NSWindow) -> Bool {
        window.canBecomeMain && !(window is NSPanel) && window.styleMask.contains(.titled)
    }

    /// Brings a window SwiftUI is about to show to the front once it is there.
    static func present(_ matches: @escaping (NSWindow) -> Bool) {
        NSApp.activate()
        @MainActor func attempt(_ retries: Int) {
            if let window = NSApp.windows.first(where: { matches($0) && $0.isVisible }) {
                if WindowStack.belongs(window) { WindowStack.shared.add(window) }
                window.orderFrontRegardless()
                window.makeKey()
            } else if retries > 0 {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) { attempt(retries - 1) }
            }
        }
        DispatchQueue.main.async { attempt(4) }
    }

    /// Runs the app menu command with this shortcut. SwiftUI builds the main
    /// menu at launch, so its commands are there with every window closed.
    private static func performMenuItem(key: String, modifiers: NSEvent.ModifierFlags) -> Bool {
        func search(_ menu: NSMenu) -> Bool {
            menu.update()
            for (index, item) in menu.items.enumerated() {
                if item.keyEquivalent == key,
                   item.keyEquivalentModifierMask.intersection(.deviceIndependentFlagsMask) == modifiers {
                    menu.performActionForItem(at: index)
                    return true
                }
                if let submenu = item.submenu, search(submenu) { return true }
            }
            return false
        }
        guard let menu = NSApp.mainMenu else { return false }
        return search(menu)
    }
}
