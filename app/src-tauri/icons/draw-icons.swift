// Draws the nogoji icons from simple geometry (concept A: a "correct" ring
// with a gap and a small square beside it).
// Usage: swift draw-icons.swift <out-dir>
// Writes app-icon-1024.png (source for `pnpm tauri icon`) and
// tray-template.png (44 px, black on transparent, used as a template image).
import AppKit

let indigoTop = NSColor(srgbRed: 0.14, green: 0.13, blue: 0.31, alpha: 1)
let indigoBottom = NSColor(srgbRed: 0.08, green: 0.07, blue: 0.19, alpha: 1)
let coral = NSColor(srgbRed: 1.0, green: 0.42, blue: 0.36, alpha: 1)

struct Mark {
    let center: CGPoint
    let radius: CGFloat  // centre line of the ring
    let width: CGFloat
    let square: CGFloat
    let gapDegrees: CGFloat
}

/// Ring with a gap facing up-right, and a square just outside the gap.
func drawMark(_ m: Mark, ring: NSColor, square: NSColor) {
    let gapCentre: CGFloat = 45  // degrees, y-up
    let path = NSBezierPath()
    path.appendArc(withCenter: m.center, radius: m.radius,
                   startAngle: gapCentre + m.gapDegrees / 2,
                   endAngle: gapCentre - m.gapDegrees / 2 + 360)
    path.lineWidth = m.width
    path.lineCapStyle = .butt
    ring.setStroke()
    path.stroke()

    let distance = m.radius + m.width / 2 + m.square * 0.55
    let angle = gapCentre * .pi / 180
    let c = CGPoint(x: m.center.x + distance * cos(angle), y: m.center.y + distance * sin(angle))
    square.setFill()
    NSBezierPath(rect: CGRect(x: c.x - m.square / 2, y: c.y - m.square / 2,
                              width: m.square, height: m.square)).fill()
}

func render(size: Int, draw: () -> Void) -> NSBitmapImageRep {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size,
                               bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSGraphicsContext.current?.imageInterpolation = .high
    draw()
    NSGraphicsContext.restoreGraphicsState()
    return rep
}

func save(_ rep: NSBitmapImageRep, to path: String) throws {
    guard let data = rep.representation(using: .png, properties: [:]) else {
        throw NSError(domain: "draw-icons", code: 1)
    }
    try data.write(to: URL(fileURLWithPath: path))
}

/// macOS icon grid: 824 px tile inside 1024, corner radius about 185.
func appIcon() -> NSBitmapImageRep {
    render(size: 1024) {
        let tile = NSBezierPath(roundedRect: CGRect(x: 100, y: 100, width: 824, height: 824),
                                xRadius: 185, yRadius: 185)
        NSGradient(starting: indigoTop, ending: indigoBottom)!.draw(in: tile, angle: -90)
        drawMark(Mark(center: CGPoint(x: 490, y: 490), radius: 200, width: 72,
                      square: 80, gapDegrees: 34),
                 ring: .white, square: coral)
    }
}

/// 22 pt menu-bar icon at 2x. Template images use only the alpha channel.
func trayIcon() -> NSBitmapImageRep {
    render(size: 44) {
        drawMark(Mark(center: CGPoint(x: 20, y: 20), radius: 13, width: 5,
                      square: 7, gapDegrees: 40),
                 ring: .black, square: .black)
    }
}

let outDir = CommandLine.arguments.dropFirst().first ?? "."
do {
    try save(appIcon(), to: "\(outDir)/app-icon-1024.png")
    try save(trayIcon(), to: "\(outDir)/tray-template.png")
} catch {
    FileHandle.standardError.write("failed: \(error)\n".data(using: .utf8)!)
    exit(1)
}
