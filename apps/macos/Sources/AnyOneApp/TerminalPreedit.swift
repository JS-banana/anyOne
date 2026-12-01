import AppKit
import CoreText

@MainActor
final class TerminalPreedit: NSView {
  private lazy var font = TerminalFonts.regularFont()
  private let colorSpace = CGColorSpace(name: CGColorSpace.sRGB)!
  private var content: (line: CTLine, selection: NSRange, cursor: TerminalCursorGeometry)?

  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  func update(
    _ text: String, selection: NSRange, cursor: TerminalCursorGeometry, in outer: CGRect,
    flipped: Bool
  ) {
    let line = CTLineCreateWithAttributedString(
      NSAttributedString(
        string: text,
        attributes: [
          .font: font,
          NSAttributedString.Key(kCTForegroundColorFromContextAttributeName as String): true,
        ]))
    let scale = cursor.scale
    var rect = cursor.rect(in: outer, flipped: flipped)
    let inset = CGFloat(cursor.metrics.inset.x) / scale
    // Very narrow views may have no content area after insets; keep the
    // preview usable by falling back to their full width.
    let padding = outer.width > 2 * inset ? inset : 0
    let left = ceil((outer.minX + padding) * scale) / scale
    let right = floor((outer.maxX - padding) * scale) / scale
    let textWidth = ceil(CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil)) * scale) / scale
    rect.size.width = min(max(rect.width, textWidth), max(0, right - left))
    rect.origin.x = max(left, min(rect.minX, right - rect.width))
    frame = rect
    content = (line, selection, cursor)
    isHidden = false
    needsDisplay = true
  }

  override func draw(_ dirtyRect: NSRect) {
    guard let (line, selection, cursor) = content, let ctx = NSGraphicsContext.current?.cgContext
    else { return }
    let metrics = cursor.metrics
    let scale = cursor.scale
    let baseline = CGFloat(metrics.baseline) / scale
    let textWidth = CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
    ctx.saveGState()
    defer { ctx.restoreGState() }
    ctx.clip(to: bounds)
    ctx.setFillColor(color(cursor.background))
    ctx.fill(bounds)
    ctx.setFillColor(color(cursor.foreground))
    ctx.textMatrix = .identity

    func drawText(baseline: CGFloat) {
      ctx.textPosition = CGPoint(x: 0, y: baseline)
      CTLineDraw(line, ctx)
    }
    func underline(from x0: CGFloat, to x1: CGFloat, thickness: Int) {
      let top = min(metrics.underlineY, metrics.height - thickness)
      ctx.fill(
        CGRect(
          x: x0, y: CGFloat(metrics.height - top - thickness) / scale,
          width: x1 - x0, height: CGFloat(thickness) / scale))
    }

    ctx.beginTransparencyLayer(auxiliaryInfo: nil)
    underline(from: 0, to: textWidth, thickness: metrics.stroke)
    if selection.length > 0 {
      let first = CTLineGetOffsetForStringIndex(line, selection.location, nil)
      let last = CTLineGetOffsetForStringIndex(line, NSMaxRange(selection), nil)
      underline(
        from: min(first, last), to: max(first, last),
        thickness: min(metrics.height, 2 * metrics.stroke))
    }
    // As in the Metal underline pass, skip glyph ink and leave a backing
    // pixel below it. This also protects descenders when the thick band
    // has to move up a pixel to fit the row.
    ctx.setBlendMode(.destinationOut)
    drawText(baseline: baseline - 1 / scale)
    drawText(baseline: baseline)
    ctx.endTransparencyLayer()
    drawText(baseline: baseline)
  }

  private func color(_ rgba: UInt32) -> CGColor {
    CGColor(
      colorSpace: colorSpace,
      components: [
        CGFloat(rgba & 255) / 255, CGFloat(rgba >> 8 & 255) / 255,
        CGFloat(rgba >> 16 & 255) / 255, 1,
      ])!
  }
}
