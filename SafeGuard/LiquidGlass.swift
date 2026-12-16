//
//  LiquidGlass.swift
//  Safe Guard
//
//  Liquid Glass behind Safe Guard's own windows. NSGlassEffectView follows the
//  Liquid Glass look chosen in System Settings › Appearance (clear or tinted).
//

import AppKit
import SwiftUI

/// An AppKit panel's content on Liquid Glass.
final class LiquidGlassController: NSViewController {
    private let content: NSViewController

    init(content: NSViewController) {
        self.content = content
        super.init(nibName: nil, bundle: nil)
        addChild(content)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func loadView() {
        let glass = NSGlassEffectView()
        glass.cornerRadius = 16
        content.view.translatesAutoresizingMaskIntoConstraints = true
        content.view.autoresizingMask = [.width, .height]
        glass.contentView = content.view
        view = glass
    }

    override func viewWillAppear() {
        super.viewWillAppear()
        guard let window = view.window else { return }
        window.isOpaque = false
        window.backgroundColor = .clear
    }
}

/// Liquid Glass behind a SwiftUI window's content, title bar included.
struct GlassWindowBackground: NSViewRepresentable {
    func makeNSView(context: Context) -> GlassBackgroundView {
        GlassBackgroundView()
    }

    func updateNSView(_ view: GlassBackgroundView, context: Context) {}

    final class GlassBackgroundView: NSGlassEffectView {
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window else { return }
            window.isOpaque = false
            window.backgroundColor = .clear
            window.titlebarAppearsTransparent = true
            window.titleVisibility = .hidden
            window.styleMask.insert(.fullSizeContentView)
            cornerRadius = 16
        }
    }
}

extension View {
    /// Puts the window on Liquid Glass.
    func liquidGlassWindow() -> some View {
        background(GlassWindowBackground().ignoresSafeArea())
    }
}

/// A window's title on the row of its close and minimize buttons, as the chat has.
struct StackWindowHeader<Trailing: View>: View {
    let title: LocalizedStringKey
    @ViewBuilder var trailing: Trailing

    init(title: LocalizedStringKey, @ViewBuilder trailing: () -> Trailing) {
        self.title = title
        self.trailing = trailing()
    }

    var body: some View {
        HStack(spacing: 8) {
            Text(title)
                .font(.system(size: 13, weight: .semibold))
                .lineLimit(1)
            Spacer(minLength: 8)
            trailing
        }
        .padding(.leading, 78)
        .padding(.trailing, 10)
        .frame(height: 32)
        // Above the content: a scroll view below reaches up under the title bar and would take its clicks.
        .contentShape(Rectangle())
        .zIndex(1)
    }
}

extension StackWindowHeader where Trailing == EmptyView {
    init(title: LocalizedStringKey) {
        self.init(title: title) { EmptyView() }
    }
}
