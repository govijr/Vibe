// Builds a 1024px macOS app icon: the logo on a white rounded tile.
// usage: swift make_icon.swift logo.webp out.png
import AppKit

let args = CommandLine.arguments
guard let src = NSImage(contentsOfFile: args[1]),
      let cg = src.cgImage(forProposedRect: nil, context: nil, hints: nil) else { fatalError("can't read logo") }

// Find the logo's bounding box (dark pixels), ignoring the bottom strip with the watermark.
let w = cg.width, h = cg.height
let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
                    space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
ctx.draw(cg, in: CGRect(x: 0, y: 0, width: w, height: h))
let px = ctx.data!.bindMemory(to: UInt8.self, capacity: w * h * 4)
var minX = w, minY = h, maxX = 0, maxY = 0
let cutoff = Int(Double(h) * 0.9)   // rows below this (from top) hold the watermark
for y in 0..<cutoff {
    for x in 0..<w {
        let i = (y * w + x) * 4
        if Int(px[i]) + Int(px[i + 1]) + Int(px[i + 2]) < 200 {
            minX = min(minX, x); maxX = max(maxX, x); minY = min(minY, y); maxY = max(maxY, y)
        }
    }
}
// Re-draw the logo as black ink with alpha from darkness, so the photo's
// off-white background disappears.
let pad = 6
minX = max(0, minX - pad); minY = max(0, minY - pad)
maxX = min(w - 1, maxX + pad); maxY = min(cutoff, maxY + pad)
let cw0 = maxX - minX + 1, ch0 = maxY - minY + 1
var ink = [UInt8](repeating: 0, count: cw0 * ch0 * 4)
for y in 0..<ch0 {
    for x in 0..<cw0 {
        let i = ((minY + y) * w + (minX + x)) * 4
        let lum = (Int(px[i]) + Int(px[i + 1]) + Int(px[i + 2])) / 3
        // Levels: 40 or darker is solid ink, 215 or lighter is paper.
        let a = max(0, min(255, (215 - lum) * 255 / 175))
        ink[(y * cw0 + x) * 4 + 3] = UInt8(a)   // premultiplied black: rgb stay 0
    }
}
let inkCtx = CGContext(data: &ink, width: cw0, height: ch0, bitsPerComponent: 8, bytesPerRow: cw0 * 4,
                       space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
let crop = inkCtx.makeImage()!

let size = 1024.0
let out = NSImage(size: NSSize(width: size, height: size))
out.lockFocus()
let tile = NSRect(x: 100, y: 100, width: 824, height: 824)
let shadow = NSShadow()
shadow.shadowColor = NSColor.black.withAlphaComponent(0.22)
shadow.shadowBlurRadius = 28
shadow.shadowOffset = NSSize(width: 0, height: -10)
NSGraphicsContext.saveGraphicsState()
shadow.set()
let path = NSBezierPath(roundedRect: tile, xRadius: 185, yRadius: 185)
NSColor.white.setFill()
path.fill()
NSGraphicsContext.restoreGraphicsState()
NSColor.black.withAlphaComponent(0.06).setStroke()
path.lineWidth = 2
path.stroke()

let cw = Double(crop.width), ch = Double(crop.height)
let scale = min(560 / cw, 460 / ch)
let dw = cw * scale, dh = ch * scale
let rect = NSRect(x: (size - dw) / 2, y: (size - dh) / 2, width: dw, height: dh)
NSGraphicsContext.current?.imageInterpolation = .high
NSImage(cgImage: crop, size: NSSize(width: cw, height: ch)).draw(in: rect)
out.unlockFocus()

let rep = NSBitmapImageRep(data: out.tiffRepresentation!)!
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: args[2]))
print("icon written")
