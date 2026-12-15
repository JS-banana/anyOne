import AppKit

/// Render the same layer tree at the three target sizes, on both sidebar backgrounds.
@MainActor
final class CompanionArtSheet: NSView {
  static let size = NSSize(width: 1120, height: 828)
  override var isFlipped: Bool { true }
  override var isOpaque: Bool { true }

  override func draw(_ dirtyRect: NSRect) {
    guard let context = NSGraphicsContext.current?.cgContext else { return }
    let night = Theme.solid(0x151827)
    let day = Theme.solid(0xf0f2f8)
    night.setFill()
    bounds.fill()
    day.setFill()
    NSRect(x: 0, y: 452, width: bounds.width, height: 376).fill()

    func label(
      _ text: String, x: CGFloat, y: CGFloat, size: CGFloat,
      ink: NSColor, weight: NSFont.Weight, center: Bool = false
    ) {
      let style: [NSAttributedString.Key: Any] = [
        .font: NSFont.systemFont(ofSize: size, weight: weight),
        .foregroundColor: ink,
      ]
      let value = text as NSString
      let box = value.size(withAttributes: style)
      value.draw(
        at: CGPoint(
          x: (x - (center ? box.width / 2 : 0)).rounded(),
          y: (y - box.height / 2).rounded()), withAttributes: style)
    }
    func rule(_ y: CGFloat, _ ink: NSColor) {
      ink.withAlphaComponent(0.13).setFill()
      NSRect(x: 34, y: y, width: bounds.width - 68, height: 0.5).fill()
    }

    let ivory = Theme.solid(0xf5f7ff)
    Bundle.module.image(forResource: "AnyOneMark")?.draw(
      in: CGRect(x: 29, y: 13, width: 49, height: 49), from: .zero, operation: .sourceOver,
      fraction: 1, respectFlipped: true, hints: nil)
    label("a 精灵", x: 87, y: 37, size: 25, ink: ivory, weight: .semibold)
    label("anyOne  /  侧栏伙伴", x: 929, y: 37, size: 15, ink: Theme.solid(0xb4bdd8), weight: .medium)
    rule(75, ivory)

    for dark in [true, false] {
      let top: CGFloat = dark ? 76 : 452
      let title = dark ? ivory : Theme.solid(0x171c30)
      let secondary = Theme.solid(dark ? 0xa8b3d0 : 0x58657b)
      label(dark ? "深色" : "浅色", x: 40, y: top + 32, size: 16, ink: title, weight: .semibold)
      rule(top + 180, title)
      let rows: [(String, CGFloat, CGFloat)] = [
        ("放大", 112, 108), ("48 pt", 48, 220), ("32 pt", 32, 283), ("24 pt", 24, 337),
      ]
      for (text, _, center) in rows {
        label(text, x: 40, y: top + center, size: 14, ink: secondary, weight: .medium)
      }
      for (index, pose) in CompanionArtwork.Pose.allCases.enumerated() {
        let x = CGFloat(198 + index * 162)
        label(pose.rawValue, x: x, y: top + 32, size: 16, ink: title, weight: .medium, center: true)
        for (_, size, center) in rows {
          let art = CompanionArtwork(pose, dark: dark, size: size)
          context.saveGState()
          context.translateBy(x: x - size / 2, y: top + center - size / 2)
          context.scaleBy(x: size / 128, y: size / 128)
          art.root.render(in: context)
          context.restoreGState()
        }
      }
    }
  }
}
