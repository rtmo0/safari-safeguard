//
//  SyntaxHighlightingTextView.swift
//  Safe Guard
//
//  Editable rules text with viewport syntax colouring. The text storage holds
//  the document with one base attribute run; ViewportSyntaxHighlighter colours
//  the visible lines on scroll and after edits. There is no length cap (#680).
//

import SwiftUI

import AppKit

struct SyntaxHighlightingTextView: NSViewRepresentable {
    @Binding var text: String
    func makeCoordinator() -> Coordinator {
        Coordinator(self)
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSScrollView()
        scrollView.drawsBackground = false
        scrollView.borderType = .noBorder
        scrollView.hasHorizontalScroller = true
        scrollView.hasVerticalScroller = true
        scrollView.autohidesScrollers = true
        // Rules editors can be embedded in sheet layouts; disable AppKit's
        // rubber-band response so wheel input never produces elastic drift.
        scrollView.horizontalScrollElasticity = .none
        scrollView.verticalScrollElasticity = .none

        let textView = NSTextView(usingTextLayoutManager: true)
        textView.frame = NSRect(x: 0, y: 0, width: 800, height: 600)

        textView.isRichText = false
        textView.allowsUndo = true
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.isAutomaticSpellingCorrectionEnabled = false
        textView.font = NSFont.monospacedSystemFont(ofSize: Self.fontSize, weight: .regular)
        textView.backgroundColor = .clear
        textView.drawsBackground = false
        textView.textContainerInset = NSSize(width: Self.textInsets.leading, height: Self.textInsets.top)
        textView.isHorizontallyResizable = true
        textView.isVerticallyResizable = true
        textView.minSize = .zero
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        if let textContainer = textView.textContainer {
            textContainer.lineFragmentPadding = 0
            textContainer.containerSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
            textContainer.widthTracksTextView = false
            textContainer.heightTracksTextView = false
        }
        textView.delegate = context.coordinator
        textView.typingAttributes = context.coordinator.highlighter.baseAttributes

        context.coordinator.textView = textView
        context.coordinator.setDocument(text, on: textView)
        scrollView.documentView = textView

        scrollView.contentView.postsBoundsChangedNotifications = true
        NotificationCenter.default.addObserver(
            context.coordinator,
            selector: #selector(Coordinator.boundsDidChange(_:)),
            name: NSView.boundsDidChangeNotification,
            object: scrollView.contentView
        )

        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        guard let textView = scrollView.documentView as? NSTextView else { return }
        guard textView.string != text else { return }
        context.coordinator.setDocument(text, on: textView)
    }

    @MainActor
    class Coordinator: NSObject, NSTextViewDelegate {
        var parent: SyntaxHighlightingTextView
        let highlighter: ViewportSyntaxHighlighter
        var isUpdating = false
        weak var textView: NSTextView?

        init(_ parent: SyntaxHighlightingTextView) {
            self.parent = parent
            highlighter = ViewportSyntaxHighlighter(baseAttributes: [
                .foregroundColor: NSColor.labelColor,
                .font: NSFont.monospacedSystemFont(ofSize: SyntaxHighlightingTextView.fontSize, weight: .regular),
            ])
        }

        func setDocument(_ text: String, on textView: NSTextView) {
            isUpdating = true
            let selectedRanges = textView.selectedRanges
            textView.textStorage?.setAttributedString(NSAttributedString(string: text, attributes: highlighter.baseAttributes))
            textView.typingAttributes = highlighter.baseAttributes
            let length = textView.string.utf16.count
            let validRanges = selectedRanges.filter { $0.rangeValue.location + $0.rangeValue.length <= length }
            if !validRanges.isEmpty { textView.selectedRanges = validRanges }
            isUpdating = false
            highlighter.reset()
            highlighter.scheduleHighlight(of: textView, delayNanoseconds: 0)
        }

        @objc func boundsDidChange(_ notification: Notification) {
            guard let textView else { return }
            highlighter.scheduleHighlight(of: textView)
        }

        func textDidChange(_ notification: Notification) {
            guard !isUpdating, let textView = notification.object as? NSTextView else { return }
            parent.text = textView.string
            highlighter.reset()
            highlighter.scheduleHighlight(of: textView, delayNanoseconds: 150_000_000)
        }
    }
}


extension SyntaxHighlightingTextView {
    static let fontSize: CGFloat = 13
    /// Where the first glyph sits, so a placeholder over the editor lines up with typed text (#950).
    static let textInsets = EdgeInsets(top: 6, leading: 4, bottom: 6, trailing: 4)
    static var font: Font { .system(size: fontSize, design: .monospaced) }
}
