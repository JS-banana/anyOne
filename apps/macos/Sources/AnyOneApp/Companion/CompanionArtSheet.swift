import AppKit

/// True-size side-by-side proof. Use the same renderer and nearest-neighbor
/// sampling as the sidebar at its default width.
@MainActor
final class CompanionArtSheet: NSView {
  static let size = NSSize(width: 768, height: 856)
  override var isFlipped: Bool { true }
  override var isOpaque: Bool { true }

  override func draw(_ dirtyRect: NSRect) {
    guard let context = NSGraphicsContext.current?.cgContext else { return }
    Theme.solid(0x151827).setFill()
    bounds.fill()
    let size = CGSize(width: 300, height: 88)
    let style: [NSAttributedString.Key: Any] = [
      .font: NSFont.systemFont(ofSize: 13, weight: .medium),
      .foregroundColor: Theme.solid(0xe3e9f8),
    ]
    let poses = CompanionArtwork.Pose.allCases
    for (column, title) in ["夜间", "日间"].enumerated() {
      let x = 120 + column * 316
      title.draw(at: CGPoint(x: x, y: 26), withAttributes: style)
      for (row, label) in (poses.map(\.rawValue) + ["小跑", "急停"]).enumerated() {
        let y = 60 + row * 98
        if column == 0 { label.draw(at: CGPoint(x: 18, y: y + 36), withAttributes: style) }
        let art = CompanionArtwork(size: size, night: column == 0)
        art.landscape()
        if row < poses.count {
          art.resting(poses[row], x: art.center + 4)
        } else if row == poses.count {
          art.character(art.width * 0.27, time: 0.47, run: true)
        } else {
          art.character(art.width * 0.8, crouch: 3, eyes: .shut, tail: .lift)
        }
        if let image = art.image() {
          CompanionArtwork.draw(image, at: CGPoint(x: x, y: y), in: context)
        }
      }
    }
    "小卷".draw(at: CGPoint(x: 18, y: 26), withAttributes: style)
  }
}
