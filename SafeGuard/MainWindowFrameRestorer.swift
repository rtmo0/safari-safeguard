import Cocoa

@MainActor
final class MainWindowFrameRestorer: NSObject {
    static let frameDefaultsKey = "SafeGuard.MainWindowFrame"

    private weak var adoptedWindow: NSWindow?
    private var isInstalled = false

    func install(application: NSApplication) {
        guard !isInstalled else { return }
        isInstalled = true

        NotificationCenter.default.addObserver(
            self,
            selector: #selector(windowDidBecomeMain(_:)),
            name: NSWindow.didBecomeMainNotification,
            object: nil
        )
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(windowDidMoveOrResize(_:)),
            name: NSWindow.didMoveNotification,
            object: nil
        )
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(windowDidMoveOrResize(_:)),
            name: NSWindow.didResizeNotification,
            object: nil
        )
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(windowWillClose(_:)),
            name: NSWindow.willCloseNotification,
            object: nil
        )

        for window in application.windows {
            lockToolbarDisplayMode(of: window)
            if adoptedWindow == nil { adopt(window) }
        }
    }

    @discardableResult
    func adopt(_ window: NSWindow) -> Bool {
        guard adoptedWindow == nil || adoptedWindow === window else { return false }
        guard isMainWindowCandidate(window) else { return false }

        adoptedWindow = window
        return true
    }

    func saveFrame(for window: NSWindow) {
        guard adoptedWindow === window else { return }
        guard let frame = Self.clampedFrame(window.frame) else { return }
        UserDefaults.standard.set(NSStringFromRect(frame), forKey: Self.frameDefaultsKey)
    }

    func saveAdoptedWindow() {
        guard let adoptedWindow else { return }
        saveFrame(for: adoptedWindow)
    }

    static func initialPlacement() -> NSRect? {
        guard let encoded = UserDefaults.standard.string(forKey: Self.frameDefaultsKey) else {
            return nil
        }
        guard var frame = clampedFrame(NSRectFromString(encoded)),
              let primary = NSScreen.screens.first else { return nil }
        // AppKit measures up from the primary display's bottom, SwiftUI down from its top.
        frame.origin.y = primary.frame.maxY - frame.maxY
        return frame
    }

    private static func clampedFrame(_ frame: NSRect) -> NSRect? {
        let values = [frame.origin.x, frame.origin.y, frame.width, frame.height]
        guard values.allSatisfy(\.isFinite), !frame.isEmpty else { return nil }

        let targetScreen = NSScreen.screens
            .map { screen in (screen, NSIntersectionRect(frame, screen.frame).width * NSIntersectionRect(frame, screen.frame).height) }
            .filter { $0.1 > 0 }
            .max { $0.1 < $1.1 }?
            .0
        guard let targetScreen else { return nil }

        let visibleFrame = targetScreen.visibleFrame
        // Never narrower than the content: a saved narrow frame cut the lists off at both sides.
        let width = min(max(frame.width, MacTabWindow.minimumWidth), visibleFrame.width)
        let height = min(max(frame.height, 560), visibleFrame.height)
        let x = min(max(frame.minX, visibleFrame.minX), visibleFrame.maxX - width)
        let y = min(max(frame.minY, visibleFrame.minY), visibleFrame.maxY - height)
        return NSRect(x: x, y: y, width: width, height: height)
    }

    private func isMainWindowCandidate(_ window: NSWindow) -> Bool {
        guard !(window is NSPanel) else { return false }
        // Sparkle's update and progress windows are plain titled windows too,
        // and took the main window's size.
        if let controller = window.windowController {
            let name = NSStringFromClass(type(of: controller))
            if name.hasPrefix("SU") || name.hasPrefix("SPU") || name.contains("Sparkle") { return false }
        }
        // Settings, Downloads and the panels belong to the window column (WindowStack).
        let identifier = window.identifier?.rawValue ?? ""
        guard !identifier.contains("Settings"), !identifier.hasPrefix("downloads"), !identifier.hasPrefix("safeguard.stack.") else { return false }
        guard window.styleMask.contains(.titled), window.level == .normal else { return false }
        guard window.sheetParent == nil else { return false }
        guard !window.styleMask.contains(.utilityWindow), !window.styleMask.contains(.hudWindow) else { return false }
        return true
    }

    /// The compact toolbar items are icon-only custom views, so the toolbar's
    /// "Text Only" mode leaves them blank. Lock the mode and repair windows
    /// that restored a saved text mode.
    private func lockToolbarDisplayMode(of window: NSWindow) {
        guard let toolbar = window.toolbar else { return }
        toolbar.displayMode = .iconOnly
        if #available(macOS 15.0, *) {
            toolbar.allowsDisplayModeCustomization = false
        }
    }

    @objc private func windowDidBecomeMain(_ notification: Notification) {
        guard let window = notification.object as? NSWindow else { return }
        lockToolbarDisplayMode(of: window)
        adopt(window)
    }

    @objc private func windowDidMoveOrResize(_ notification: Notification) {
        guard let window = notification.object as? NSWindow else { return }
        saveFrame(for: window)
    }

    @objc private func windowWillClose(_ notification: Notification) {
        guard let window = notification.object as? NSWindow, adoptedWindow === window else { return }
        saveFrame(for: window)
        adoptedWindow = nil
    }
}
