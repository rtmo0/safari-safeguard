//
//  WindowStack.swift
//  Safe Guard
//
//  Safe Guard's small windows line up in one column at the right of the screen,
//  under the menu bar, where the widgets and Notification Center come out:
//  always in the same order (Settings, Downloads, Chat, Call Assistant). Each
//  has a stable height; only when they do not all fit do the
//  tallest give up height, evenly. A window slides in from the right edge and
//  back out when closed; the others slide into its room.
//

import AppKit

enum DownloadsWindow {
    static let id = "downloads"
}

@MainActor
final class WindowStack {
    static let shared = WindowStack()

    /// As wide as the widgets and Notification Center column.
    static let width: CGFloat = 360
    private static let margin: CGFloat = 10
    private static let gap: CGFloat = 10
    private static let duration: TimeInterval = 0.28

    /// Panels Safe Guard makes itself carry this identifier prefix.
    static let identifierPrefix = "safeguard.stack."

    static let settingsHeight: CGFloat = 560
    static let downloadsHeight: CGFloat = 440
    private static let minimumHeight: CGFloat = 220

    private var windows: [NSWindow] = []
    private var targets: [ObjectIdentifier: NSRect] = [:]
    private var observers: [ObjectIdentifier: [NSObjectProtocol]] = [:]
    private var isApplying = false
    private var started = false
    private let closer = Closer()

    /// Watches for Settings and Downloads, which SwiftUI opens on its own.
    func start() {
        guard !started else { return }
        started = true
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didBecomeMainNotification] {
            NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { note in
                guard let window = note.object as? NSWindow else { return }
                MainActor.assumeIsolated {
                    let stack = WindowStack.shared
                    if Self.belongs(window), !stack.windows.contains(window) { stack.add(window) }
                }
            }
        }
    }

    static func belongs(_ window: NSWindow) -> Bool {
        guard let id = window.identifier?.rawValue else { return false }
        return id.hasPrefix(identifierPrefix) || id.contains("Settings") || id.hasPrefix(DownloadsWindow.id)
    }

    /// Where a window goes in the column, top first.
    private static func rank(_ window: NSWindow) -> Int {
        let id = window.identifier?.rawValue ?? ""
        if id.contains("Settings") { return 0 }
        if id.hasPrefix(DownloadsWindow.id) { return 1 }
        if id == identifierPrefix + "chat" { return 2 }
        if id == identifierPrefix + "call" { return 3 }
        return 4
    }

    private func preferredHeight(_ window: NSWindow) -> CGFloat {
        switch Self.rank(window) {
        case 0: Self.settingsHeight
        case 1: Self.downloadsHeight
        case 2: 560
        case 3: 600
        default: 480
        }
    }

    /// Puts a window into the column; call before showing it so it slides in.
    func add(_ window: NSWindow) {
        guard Self.belongs(window), !windows.contains(window) else { return }
        windows.append(window)
        windows.sort { Self.rank($0) < Self.rank($1) }
        window.animationBehavior = .none
        // Like the widgets: the column stays above other apps' windows.
        window.level = .floating
        // The column places its windows; a click on a button in the top row
        // must not start dragging the window instead.
        window.isMovable = false
        window.minSize = NSSize(width: 300, height: 200)
        if let close = window.standardWindowButton(.closeButton) {
            close.target = closer
            close.action = #selector(Closer.close(_:))
        }
        let id = ObjectIdentifier(window)
        let center = NotificationCenter.default
        observers[id] = [
            center.addObserver(forName: NSWindow.willCloseNotification, object: window, queue: .main) { [weak window] _ in
                MainActor.assumeIsolated { if let window { WindowStack.shared.remove(window) } }
            },
            center.addObserver(forName: NSWindow.didMiniaturizeNotification, object: window, queue: .main) { [weak window] _ in
                MainActor.assumeIsolated { if let window { WindowStack.shared.remove(window) } }
            },
            // SwiftUI sizes Settings to its content; the column keeps it in its place.
            center.addObserver(forName: NSWindow.didResizeNotification, object: window, queue: .main) { [weak window] _ in
                MainActor.assumeIsolated { if let window { WindowStack.shared.keepInPlace(window) } }
            },
        ]
        computeTargets()
        // The new window waits just past the screen's right edge, then slides in.
        if let target = targets[id] {
            isApplying = true
            window.alphaValue = 0
            window.setFrame(target.offsetBy(dx: target.width + Self.margin * 2, dy: 0), display: false)
            isApplying = false
        }
        DispatchQueue.main.async { self.animate() }
    }

    func remove(_ window: NSWindow) {
        let id = ObjectIdentifier(window)
        guard windows.contains(window) else { return }
        observers.removeValue(forKey: id)?.forEach(NotificationCenter.default.removeObserver)
        targets.removeValue(forKey: id)
        windows.removeAll { $0 === window }
        computeTargets()
        animate()
    }

    /// The close button: the window slides out to the right, the rest move into its room.
    func slideOut(_ window: NSWindow) {
        remove(window)
        let gone = window.frame.offsetBy(dx: window.frame.width + Self.margin * 2, dy: 0)
        NSAnimationContext.runAnimationGroup { context in
            context.duration = Self.duration
            context.timingFunction = CAMediaTimingFunction(name: .easeIn)
            window.animator().setFrame(gone, display: true)
            window.animator().alphaValue = 0
        } completionHandler: {
            MainActor.assumeIsolated {
                window.close()
                window.alphaValue = 1
            }
        }
    }

    private func keepInPlace(_ window: NSWindow) {
        guard !isApplying, !window.inLiveResize, let target = targets[ObjectIdentifier(window)],
              window.frame.integral != target.integral else { return }
        DispatchQueue.main.async { [weak window] in
            guard let window, !self.isApplying, !window.inLiveResize,
                  self.targets[ObjectIdentifier(window)] == target,
                  window.frame.integral != target.integral else { return }
            self.isApplying = true
            window.setFrame(target, display: true)
            self.isApplying = false
        }
    }

    /// Each window's place: the column's width and the preferred height, top down from under the menu bar.
    private func computeTargets() {
        guard !windows.isEmpty,
              let screen = (NSScreen.main ?? windows.first?.screen)?.visibleFrame else { return }
        let available = screen.height - Self.margin * 2 - Self.gap * CGFloat(windows.count - 1)
        let heights = Self.fit(windows.map(preferredHeight), into: available, minimum: Self.minimumHeight)
        let width = min(Self.width, screen.width - Self.margin * 2)
        var top = screen.maxY - Self.margin
        for (window, height) in zip(windows, heights) {
            targets[ObjectIdentifier(window)] = NSRect(x: screen.maxX - Self.margin - width, y: top - height, width: width, height: height)
            top -= height + Self.gap
        }
    }

    /// Heights that fit `available`: all as wanted when they fit; otherwise
    /// the short ones keep theirs and the rest share what is left evenly.
    nonisolated static func fit(_ wanted: [CGFloat], into available: CGFloat, minimum: CGFloat) -> [CGFloat] {
        guard wanted.reduce(0, +) > available else { return wanted }
        var heights = wanted
        var open = Set(wanted.indices)
        var left = available
        while !open.isEmpty {
            let share = left / CGFloat(open.count)
            let short = open.filter { wanted[$0] <= share }
            if short.isEmpty {
                for index in open { heights[index] = max(minimum, floor(share)) }
                break
            }
            for index in short { heights[index] = wanted[index]; left -= wanted[index] }
            open.subtract(short)
        }
        return heights
    }

    private func animate() {
        computeTargets()
        isApplying = true
        NSAnimationContext.runAnimationGroup { context in
            context.duration = Self.duration
            context.timingFunction = CAMediaTimingFunction(name: .easeOut)
            context.allowsImplicitAnimation = true
            for window in windows {
                guard let frame = targets[ObjectIdentifier(window)] else { continue }
                window.animator().setFrame(frame, display: true)
                window.animator().alphaValue = 1
            }
        } completionHandler: {
            MainActor.assumeIsolated { WindowStack.shared.isApplying = false }
        }
    }
}

/// Target for the windows' close buttons, which must be an Objective-C object.
private final class Closer: NSObject {
    @MainActor @objc func close(_ sender: NSButton) {
        guard let window = sender.window else { return }
        WindowStack.shared.slideOut(window)
    }
}

