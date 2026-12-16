#!/usr/bin/env swift

import AppKit

// Run from the repository root: swift scripts/render_icons.swift
// Draws every Safe Guard icon from one shape: a shield, its outline and its
// left half filled. The app icon is in Safari's colours: a white shield with
// a red half, as the compass needle, on its sky-blue gradient;
// Safari's toolbar icon is the shield alone, as an opaque mask, and its
// disabled variant cuts a gap around a diagonal slash.

let canvas: CGFloat = 1024

// MARK: The shield (1024 canvas, y pointing down, as in SVG)

let outlinePath = "M512 168 C612 226 702 246 792 252 L792 498 C792 694 670 806 512 866 C354 806 232 694 232 498 L232 252 C322 246 412 226 512 168 Z"
let halfPath = "M512 270 C442 308 378 326 318 332 L318 500 C318 642 402 732 512 774 Z"
let outlineWidth: CGFloat = 62

/// A CGPath from the subset of SVG path syntax used above (M, L, C, Z).
func path(_ d: String) -> CGPath {
    let path = CGMutablePath()
    var tokens = d.split(separator: " ").map(String.init)[...]
    func number() -> CGFloat { CGFloat(Double(tokens.removeFirst())!) }
    func point() -> CGPoint { let x = number(); return CGPoint(x: x, y: number()) }
    while let command = tokens.first {
        tokens.removeFirst()
        switch command {
        case "M": path.move(to: point())
        case "L": path.addLine(to: point())
        case "C": let c1 = point(), c2 = point(); path.addCurve(to: point(), control1: c1, control2: c2)
        case "Z": path.closeSubpath()
        default: fatalError("Unknown path command \(command)")
        }
    }
    return path
}

/// Spaces around each command letter, so the path splits into tokens.
func normalized(_ d: String) -> String {
    d.map { $0.isLetter ? " \($0) " : String($0) }.joined()
        .split(separator: " ").joined(separator: " ")
}

let outline = path(normalized(outlinePath))
let half = path(normalized(halfPath))

// MARK: Colours

struct Palette { var top: CGColor; var bottom: CGColor; var shield: CGColor; var half: CGColor }
// Safari's colours: its compass's sky-blue gradient, a white rim, and the
// needle's red for the filled half.
let light = Palette(top: CGColor(srgbRed: 0.13, green: 0.80, blue: 0.99, alpha: 1),
                    bottom: CGColor(srgbRed: 0.07, green: 0.38, blue: 0.93, alpha: 1),
                    shield: CGColor(gray: 1, alpha: 1),
                    half: CGColor(srgbRed: 1.0, green: 0.23, blue: 0.19, alpha: 1))
let dark = Palette(top: CGColor(srgbRed: 0.14, green: 0.16, blue: 0.20, alpha: 1),
                   bottom: CGColor(srgbRed: 0.05, green: 0.06, blue: 0.09, alpha: 1),
                   shield: CGColor(srgbRed: 0.25, green: 0.67, blue: 1.0, alpha: 1),
                   half: CGColor(srgbRed: 1.0, green: 0.27, blue: 0.23, alpha: 1))
let tinted = Palette(top: CGColor(gray: 0.22, alpha: 1), bottom: CGColor(gray: 0.08, alpha: 1),
                     shield: CGColor(gray: 1, alpha: 1), half: CGColor(gray: 0.85, alpha: 1))

func makeContext(_ size: Int) -> CGContext {
    CGContext(data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0,
              space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
}

/// Draws in the 1024 y-down space of the paths.
func flipped(_ context: CGContext, _ body: () -> Void) {
    context.saveGState()
    context.translateBy(x: 0, y: canvas)
    context.scaleBy(x: 1, y: -1)
    body()
    context.restoreGState()
}

func drawShield(_ context: CGContext, color: CGColor, half halfColor: CGColor? = nil) {
    flipped(context) {
        context.setFillColor(halfColor ?? color)
        context.addPath(half)
        context.fillPath()
        context.setStrokeColor(color)
        context.setLineWidth(outlineWidth)
        context.setLineJoin(.round)
        context.addPath(outline)
        context.strokePath()
    }
}

/// The whole icon on a 1024 canvas. `tile` is the rounded square it sits in:
/// the full canvas for the system-masked images, the macOS grid's 824 square otherwise.
func icon(_ palette: Palette, tile: CGRect, shadow: Bool) -> CGImage {
    let context = makeContext(Int(canvas))
    let radius = tile.width * 0.225
    let shape = CGPath(roundedRect: tile, cornerWidth: radius, cornerHeight: radius, transform: nil)
    if shadow {
        context.saveGState()
        context.setShadow(offset: CGSize(width: 0, height: -10), blur: 28, color: CGColor(gray: 0, alpha: 0.35))
        context.addPath(shape)
        context.setFillColor(palette.bottom)
        context.fillPath()
        context.restoreGState()
    }
    context.saveGState()
    context.addPath(shape)
    context.clip()
    let gradient = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB), colors: [palette.top, palette.bottom] as CFArray, locations: [0, 1])!
    context.drawLinearGradient(gradient, start: CGPoint(x: tile.midX, y: tile.maxY), end: CGPoint(x: tile.midX, y: tile.minY), options: [])
    // The shield, scaled into the tile.
    context.translateBy(x: tile.minX, y: tile.minY)
    context.scaleBy(x: tile.width / canvas, y: tile.height / canvas)
    context.setShadow(offset: CGSize(width: 0, height: -12), blur: 30, color: CGColor(gray: 0, alpha: 0.25))
    drawShield(context, color: palette.shield, half: palette.half)
    context.restoreGState()
    return context.makeImage()!
}

func write(_ image: CGImage, size: Int, to url: URL) {
    let context = makeContext(size)
    context.interpolationQuality = .high
    context.draw(image, in: CGRect(x: 0, y: 0, width: size, height: size))
    let png = NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
    try! png.write(to: url)
}

let full = CGRect(x: 0, y: 0, width: canvas, height: canvas)
let grid = CGRect(x: 100, y: 100, width: 824, height: 824)

// MARK: App and extension icons

let appSet = URL(fileURLWithPath: "SafeGuard/Resources/Assets.xcassets/AppIcon.appiconset")
let extensionSet = URL(fileURLWithPath: "SafeGuard Extension/Resources/Assets.xcassets/AppIcon.appiconset")
for set in [appSet, extensionSet] {
    write(icon(light, tile: full, shadow: false), size: 1024, to: set.appendingPathComponent("1.png"))
    write(icon(dark, tile: full, shadow: false), size: 1024, to: set.appendingPathComponent("2.png"))
    write(icon(tinted, tile: full, shadow: false), size: 1024, to: set.appendingPathComponent("3.png"))
}
let mac = icon(light, tile: grid, shadow: true)
for (name, size) in [("AppIcon.png", 1024), ("AppIcon 1.png", 512), ("AppIcon 2.png", 512), ("AppIcon 3.png", 256),
                     ("AppIcon 4.png", 256), ("AppIcon 5.png", 128), ("AppIcon 6.png", 64), ("AppIcon 7.png", 32),
                     ("AppIcon 8.png", 32), ("AppIcon 9.png", 16)] {
    write(mac, size: size, to: appSet.appendingPathComponent(name))
}
let images = URL(fileURLWithPath: "SafeGuard Extension/Resources/assets/images")
for size in [48, 96, 128, 256, 512] {
    write(mac, size: size, to: images.appendingPathComponent("app-icon-\(size).png"))
}

// MARK: Icon Composer layers

let iconFolder = URL(fileURLWithPath: "SafeGuard/Resources/App Icons/AppIcon.icon")
let assets = iconFolder.appendingPathComponent("Assets")
for old in (try? FileManager.default.contentsOfDirectory(at: assets, includingPropertiesForKeys: nil)) ?? [] {
    try? FileManager.default.removeItem(at: old)
}
try! """
<svg width="1024" height="1024" viewBox="0 0 1024 1024" xmlns="http://www.w3.org/2000/svg">
  <title>Shield</title>
  <path d="\(outlinePath)" fill="none" stroke="#FFFFFF" stroke-width="\(Int(outlineWidth))" stroke-linejoin="round"/>
</svg>
""".write(to: assets.appendingPathComponent("Shield.svg"), atomically: true, encoding: .utf8)
try! """
<svg width="1024" height="1024" viewBox="0 0 1024 1024" xmlns="http://www.w3.org/2000/svg">
  <title>Half</title>
  <path d="\(halfPath)" fill="#FF3B30"/>
</svg>
""".write(to: assets.appendingPathComponent("Half.svg"), atomically: true, encoding: .utf8)
try! """
{
  "fill" : {
    "linear-gradient" : [
      "srgb:0.13000,0.80000,0.99000,1.00000",
      "srgb:0.07000,0.38000,0.93000,1.00000"
    ]
  },
  "groups" : [
    {
      "layers" : [
        { "image-name" : "Half.svg", "name" : "Half" },
        { "image-name" : "Shield.svg", "name" : "Shield" }
      ],
      "shadow" : { "kind" : "neutral", "opacity" : 0.5 },
      "specular" : true,
      "translucency" : { "enabled" : false, "value" : 0.5 }
    }
  ],
  "supported-platforms" : {
    "squares" : "shared"
  }
}

""".write(to: iconFolder.appendingPathComponent("icon.json"), atomically: true, encoding: .utf8)

// MARK: Safari toolbar icons

func toolbar(disabled: Bool) -> CGImage {
    let context = makeContext(Int(canvas))
    drawShield(context, color: CGColor(gray: 0, alpha: 1))
    if disabled {
        context.setBlendMode(.clear)
        context.setLineCap(.round)
        context.setLineWidth(150)
        context.move(to: CGPoint(x: 180, y: 900)); context.addLine(to: CGPoint(x: 844, y: 124)); context.strokePath()
        context.setBlendMode(.normal)
        context.setLineWidth(62)
        context.move(to: CGPoint(x: 180, y: 900)); context.addLine(to: CGPoint(x: 844, y: 124)); context.strokePath()
    }
    return context.makeImage()!
}

// Mac Safari crops a toolbar icon to its opaque bounds: the shield fills the square.
func writeToolbar(_ image: CGImage, size: Int, name: String) {
    let bounds = CGRect(x: 200, y: 136, width: 624, height: 760) // the shield with its outline, y up
    let side = max(bounds.width, bounds.height)
    let square = CGRect(x: bounds.midX - side / 2, y: bounds.midY - side / 2, width: side, height: side)
    let context = makeContext(size)
    context.interpolationQuality = .high
    let scale = CGFloat(size) / side
    context.draw(image, in: CGRect(x: -square.minX * scale, y: -square.minY * scale, width: canvas * scale, height: canvas * scale))
    let png = NSBitmapImageRep(cgImage: context.makeImage()!).representation(using: .png, properties: [:])!
    try! png.write(to: images.appendingPathComponent(name))
}

let on = toolbar(disabled: false)
let off = toolbar(disabled: true)
for size in [16, 19, 32, 38, 48, 64, 96, 128, 256, 512] {
    writeToolbar(on, size: size, name: "icon-\(size).png")
    if size != 64 { writeToolbar(off, size: size, name: "icon-disabled-\(size).png") }
}
print("Wrote the Safe Guard icons")
