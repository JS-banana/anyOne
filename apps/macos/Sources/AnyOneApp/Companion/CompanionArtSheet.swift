import AppKit

/// Twenty-two representative frames and two resting poses, each shown at
/// the sidebar's real 300 × 88 pt size. No simulated project lights.
@MainActor
final class CompanionArtSheet: NSView {
  static let size = NSSize(width: 980, height: 1040)
  override var isFlipped: Bool { true }
  override var isOpaque: Bool { true }

  override func draw(_ dirtyRect: NSRect) {
    guard let context = NSGraphicsContext.current?.cgContext else { return }
    let night = Theme.isDark(effectiveAppearance)
    Theme.solid(night ? 0x10121a : 0xf8f7f4).setFill()
    bounds.fill()
    let text = Theme.solid(night ? 0xf1f3fa : 0x202334)
    let secondary = Theme.solid(night ? 0xb6c0d9 : 0x586177)
    func label(_ title: String, x: Int, y: Int, color: NSColor, font: NSFont) {
      title.draw(at: CGPoint(x: x, y: y), withAttributes: [.font: font, .foregroundColor: color])
    }
    label("小卷", x: 20, y: 16, color: text, font: .systemFont(ofSize: 22, weight: .semibold))
    label(
      "300 × 88 pt", x: 872, y: 25, color: secondary,
      font: .monospacedSystemFont(ofSize: 12, weight: .medium))
    let actions = CompanionAction.allCases
    for index in 0..<(actions.count + 2) {
      let x = 20 + 320 * (index % 3)
      let y = 60 + 122 * (index / 3)
      let preview = index >= actions.count
      let dark = preview ? index == actions.count : night
      let art = CompanionArtwork(size: CGSize(width: 300, height: 88), night: dark)
      let name: String
      if preview {
        art.landscape()
        art.resting(.idle, x: art.center + 4)
        name = dark ? "夜间" : "日间"
      } else {
        let action = actions[index]
        name = action.timing.title
        art.perform(action, at: action.timing.poster, from: action.origin(width: art.width))
        label(
          String(format: "%02d", index + 1), x: x, y: y + 1, color: secondary,
          font: .monospacedDigitSystemFont(ofSize: 11, weight: .medium))
      }
      label(
        name, x: preview ? x : x + 22, y: y, color: text,
        font: .systemFont(ofSize: 13, weight: .medium))
      if let image = art.image() {
        CompanionArtwork.draw(image, at: CGPoint(x: x, y: y + 22), in: context)
      }
    }
  }
}
