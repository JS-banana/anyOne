import CoreGraphics
import Foundation

/// One discrete frame. Grid coordinates run down from the upper left. The camera
/// widens with the sidebar, while each character pixel stays two points square.
final class CompanionArtwork {
  typealias Ink = UInt32

  enum Pose: String, CaseIterable {
    case idle = "安静"
    case working = "运行中"
    case waiting = "待处理"
    case finished = "有未读结果"
    case sleeping = "打盹"
    case low = "额度偏低"
  }

  static let cell: CGFloat = 2
  let columns: Int
  let rows: Int
  var width: Double { Double(columns) }
  var center: Double { width / 2 }
  var ridge: Double { Double(rows) - 15 }
  let night: Bool
  let railIsDark: Bool
  let style: CompanionStyle
  let contrast: Bool
  var pixels: [Ink]
  private(set) var footprint = CGRect.zero
  private(set) var position = CGPoint.zero

  let cream: Ink = 0xfff1cf
  let ink: Ink = 0x271c2b
  let mint: Ink = 0x65eac2
  let gold: Ink = 0xffbd54
  let aqua: Ink = 0x64dce7
  let berry: Ink = 0xfc5975
  var metal: Ink { night ? 0xced6ed : 0x535e76 }
  var water: Ink { night ? aqua : 0x337dab }
  var leaf: Ink { night ? 0x7be2a4 : 0x28745a }

  init(size: CGSize, night: Bool, contrast: Bool = false, style: CompanionStyle = .init()) {
    columns = max(1, Int(ceil(size.width / Self.cell)))
    rows = max(1, Int(ceil(size.height / Self.cell)))
    self.style = style
    self.railIsDark = night
    self.night = style.light == .automatic ? night : style.light == .night
    self.contrast = contrast
    pixels = Array(repeating: 0, count: columns * rows)
  }

  func floorY(_ x: Double) -> Double {
    let d = (x - center) / max(1, center - 8)
    return ridge + round(3 * min(1, d * d))
  }

  // cacheDisplay uses Core Graphics, which can interpolate a CALayer's
  // magnified contents even with a nearest-neighbor layer filter.
  static func draw(_ image: CGImage, at origin: CGPoint, in context: CGContext) {
    let size = CGSize(width: CGFloat(image.width) * cell, height: CGFloat(image.height) * cell)
    context.saveGState()
    context.interpolationQuality = .none
    context.translateBy(x: origin.x, y: origin.y + size.height)
    context.scaleBy(x: 1, y: -1)
    context.draw(image, in: CGRect(origin: .zero, size: size))
    context.restoreGState()
  }

  func image() -> CGImage? {
    let data = pixels.withUnsafeBytes { Data($0) }
    guard let provider = CGDataProvider(data: data as CFData) else { return nil }
    return CGImage(
      width: columns, height: rows, bitsPerComponent: 8, bitsPerPixel: 32,
      bytesPerRow: columns * 4, space: CGColorSpaceCreateDeviceRGB(),
      bitmapInfo: [
        CGBitmapInfo.byteOrder32Little,
        CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue),
      ],
      provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
  }

  func dot(_ x: Double, _ y: Double, _ color: Ink) {
    let i = Int(x.rounded())
    let j = Int(y.rounded())
    if i >= 0, j >= 0, i < columns, j < rows { pixels[j * columns + i] = color }
  }

  func rect(_ x: Double, _ y: Double, _ w: Double, _ h: Double, _ color: Ink) {
    let left = Int(x.rounded())
    let top = Int(y.rounded())
    let right = min(columns, left + Int(w.rounded()))
    let bottom = min(rows, top + Int(h.rounded()))
    let start = max(0, left)
    let first = max(0, top)
    guard right > start, bottom > first else { return }
    for j in first..<bottom {
      for i in start..<right { pixels[j * columns + i] = color }
    }
  }

  func line(_ x: Double, _ y: Double, _ u: Double, _ v: Double, _ color: Ink, thickness: Double = 1)
  {
    let steps = max(1, Int(ceil(max(abs(x - u), abs(y - v)))))
    for i in 0...steps {
      let f = Double(i) / Double(steps)
      rect(x + (u - x) * f, y + (v - y) * f, thickness, thickness, color)
    }
  }

  func disc(_ x: Double, _ y: Double, _ radius: Int, _ color: Ink) {
    for dy in -radius...radius {
      let d = Double(dy) / (Double(radius) + 0.35)
      let span = round(Double(radius) * sqrt(1 - d * d))
      rect(x - span, y + Double(dy), span * 2 + 1, 1, color)
    }
  }

  func glint(_ x: Double, _ y: Double, _ color: Ink) {
    rect(x - 1, y, 3, 1, color)
    rect(x, y - 1, 1, 3, color)
    dot(x, y, cream)
  }

  func noise(_ i: Int) -> Double {
    let value = sin(Double(i) * 31.432 + 40.1) * 7326.8
    return value - floor(value)
  }

  func blend(_ a: Ink, _ b: Ink, _ fraction: Double) -> Ink {
    let t = Ink(min(1, max(0, fraction)) * 256)
    let rb: Ink = 0xff00ff
    let g: Ink = 0x00ff00
    let outer = ((a & rb) * (256 - t) + (b & rb) * t) >> 8
    let inner = ((a & g) * (256 - t) + (b & g) * t) >> 8
    return (outer & rb) | (inner & g)
  }

  func register(at x: Double, feet y: Double, left: Double, right: Double, top: Double) {
    position = CGPoint(x: x * Self.cell, y: y * Self.cell)
    footprint = CGRect(
      x: left * Self.cell, y: top * Self.cell, width: (right - left) * Self.cell,
      height: (y - top) * Self.cell)
  }
}
