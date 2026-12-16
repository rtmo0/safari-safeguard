import AppKit

/// The menu bar picture: the app icon's solar halo as a template glyph
/// (a ring, a sun and a light streak), slashed while blocking is paused.
enum MenuBarGlyph {
    static let active = make(slashed: false)
    static let paused = make(slashed: true)

    private static func make(slashed: Bool) -> NSImage {
        let size = NSSize(width: 18, height: 18)
        let image = NSImage(size: size, flipped: false) { rect in
            let c = NSPoint(x: rect.midX, y: rect.midY)
            NSColor.black.set()

            // The halo ring.
            let ring = NSBezierPath(ovalIn: rect.insetBy(dx: 1.75, dy: 1.75))
            ring.lineWidth = 1.5
            ring.stroke()

            // The sun.
            let sun: CGFloat = 2.6
            NSBezierPath(ovalIn: NSRect(x: c.x - sun, y: c.y - sun, width: sun * 2, height: sun * 2)).fill()

            // A tapering streak through the sun, rising to the left like the icon's.
            let angle = CGFloat(152) * .pi / 180
            let dx = cos(angle), dy = sin(angle)
            let length: CGFloat = 6.4, half: CGFloat = 1.1
            let streak = NSBezierPath()
            streak.move(to: NSPoint(x: c.x + dx * length, y: c.y + dy * length))
            streak.line(to: NSPoint(x: c.x - dy * half, y: c.y + dx * half))
            streak.line(to: NSPoint(x: c.x - dx * length, y: c.y - dy * length))
            streak.line(to: NSPoint(x: c.x + dy * half, y: c.y - dx * half))
            streak.close()
            streak.fill()

            if slashed {
                let from = NSPoint(x: rect.minX + 2.5, y: rect.maxY - 2.5)
                let to = NSPoint(x: rect.maxX - 2.5, y: rect.minY + 2.5)
                // Clear a gap around the slash so it reads against the ring.
                NSGraphicsContext.current?.compositingOperation = .clear
                let gap = NSBezierPath(); gap.move(to: from); gap.line(to: to)
                gap.lineWidth = 3.6; gap.lineCapStyle = .round; gap.stroke()
                NSGraphicsContext.current?.compositingOperation = .sourceOver
                let slash = NSBezierPath(); slash.move(to: from); slash.line(to: to)
                slash.lineWidth = 1.5; slash.lineCapStyle = .round; slash.stroke()
            }
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = slashed ? "SafeGuard, blocking paused" : "SafeGuard"
        return image
    }
}

import SwiftUI

/// The menu bar item's picture. It is the one view Safe Guard always has on screen
/// (there is no Dock icon and the windows may all be closed), so it also opens
/// Settings for deep links and the Safari popover.
struct MenuBarLabel: View {
    let paused: Bool
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        Image(nsImage: paused ? MenuBarGlyph.paused : MenuBarGlyph.active)
            .onReceive(NotificationCenter.default.publisher(for: .safeguardOpenSettingsRequest)) { note in
                SettingsRouter.shared.pane = (note.object as? String).flatMap(SettingsPane.init(rawValue:)) ?? .general
                show()
            }
            .onReceive(NotificationCenter.default.publisher(for: .safeguardOpenSiteOverridesRequest)) { note in
                SettingsRouter.shared.showSiteOverrides(host: note.object as? String)
                show()
            }
    }

    private func show() {
        openSettings()
        NSApp.activate()
    }
}
