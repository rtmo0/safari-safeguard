#!/usr/bin/env swift

import AppKit

// Run from the repository root: swift scripts/render_toolbar_icons.swift
// Draws Safari's toolbar icon for Safe Guard: the app icon's sun halo, as one opaque
// shape: the sun, the ring around it and a streak of light through the sun.
// Safari tints toolbar icons by their alpha mask, so the streak is fainter in
// the alpha, and the disabled variant cuts a gap around a diagonal slash.
let directory = URL(fileURLWithPath: "SafeGuard Extension/Resources/assets/images", isDirectory: true)
let sizes = [16, 19, 32, 38, 48, 64, 96, 128, 256, 512]
let canvas: CGFloat = 1024

/// A streak of light through the sun, tapering to a point at each end.
func streak(_ context: CGContext, angle: CGFloat, length: CGFloat, width: CGFloat, alpha: CGFloat) {
    context.saveGState()
    context.translateBy(x: 512, y: 512)
    context.rotate(by: angle * .pi / 180)
    context.setFillColor(CGColor(gray: 0, alpha: alpha))
    context.move(to: CGPoint(x: -length, y: 0))
    context.addLine(to: CGPoint(x: 0, y: width / 2))
    context.addLine(to: CGPoint(x: length, y: 0))
    context.addLine(to: CGPoint(x: 0, y: -width / 2))
    context.closePath()
    context.fillPath()
    context.restoreGState()
}

func draw(disabled: Bool) -> CGImage {
    let context = CGContext(data: nil, width: Int(canvas), height: Int(canvas), bitsPerComponent: 8, bytesPerRow: 0,
                            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.setFillColor(.black)
    context.setStrokeColor(.black)
    // The halo ring.
    context.setLineWidth(76)
    context.strokeEllipse(in: CGRect(x: 512 - 430, y: 512 - 430, width: 860, height: 860))
    // The sun, and its streak of light (y points up here: upper left to lower right).
    context.fillEllipse(in: CGRect(x: 512 - 150, y: 512 - 150, width: 300, height: 300))
    streak(context, angle: -28, length: 360, width: 90, alpha: 0.6)
    if disabled {
        context.setBlendMode(.clear)
        context.setLineCap(.round)
        context.setLineWidth(170)
        context.move(to: CGPoint(x: 150, y: 874)); context.addLine(to: CGPoint(x: 874, y: 150)); context.strokePath()
        context.setBlendMode(.normal)
        context.setLineWidth(70)
        context.move(to: CGPoint(x: 150, y: 874)); context.addLine(to: CGPoint(x: 874, y: 150)); context.strokePath()
    }
    return context.makeImage()!
}

// Mac Safari crops a toolbar icon to its opaque bounds, so the shape fills the square.
func write(_ image: CGImage, size: Int, name: String) throws {
    let context = CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
                            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.interpolationQuality = .high
    let inset: CGFloat = 44 // the ring reaches 44...980
    context.draw(image, in: CGRect(x: -CGFloat(size) * inset / (canvas - 2 * inset),
                                   y: -CGFloat(size) * inset / (canvas - 2 * inset),
                                   width: CGFloat(size) * canvas / (canvas - 2 * inset),
                                   height: CGFloat(size) * canvas / (canvas - 2 * inset)))
    guard let output = context.makeImage(),
          let png = NSBitmapImageRep(cgImage: output).representation(using: .png, properties: [:]) else {
        fatalError("Cannot encode \(name)")
    }
    try png.write(to: directory.appendingPathComponent(name))
}

let enabled = draw(disabled: false)
let disabled = draw(disabled: true)
for size in sizes {
    try write(enabled, size: size, name: "icon-\(size).png")
    if size != 64 { try write(disabled, size: size, name: "icon-disabled-\(size).png") }
}
print("Wrote toolbar icons to \(directory.path)")
