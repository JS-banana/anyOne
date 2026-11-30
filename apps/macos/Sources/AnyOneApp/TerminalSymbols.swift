import Darwin

// U+2500...U+257F: two bits per arm (up, right, down, left) in Unicode order.
// 0 = absent, 1 = light/single, 2 = heavy, 3 = double. Dash, arc and diagonal
// geometry is selected separately. All straight arms meet the cell edge.
enum TerminalSymbols {
  private static let arms: [UInt8] = [
    0x44, 0x88, 0x11, 0x22, 0x44, 0x88, 0x11, 0x22, 0x44, 0x88, 0x11, 0x22, 0x14, 0x18, 0x24, 0x28,
    0x50, 0x90, 0x60, 0xa0, 0x05, 0x09, 0x06, 0x0a, 0x41, 0x81, 0x42, 0x82, 0x15, 0x19, 0x16, 0x25,
    0x26, 0x1a, 0x29, 0x2a, 0x51, 0x91, 0x52, 0x61, 0x62, 0x92, 0xa1, 0xa2, 0x54, 0x94, 0x58, 0x98,
    0x64, 0xa4, 0x68, 0xa8, 0x45, 0x85, 0x49, 0x89, 0x46, 0x86, 0x4a, 0x8a, 0x55, 0x95, 0x59, 0x99,
    0x56, 0x65, 0x66, 0x96, 0x5a, 0xa5, 0x69, 0x9a, 0xa9, 0xa6, 0x6a, 0xaa, 0x44, 0x88, 0x11, 0x22,
    0xcc, 0x33, 0x1c, 0x34, 0x3c, 0xd0, 0x70, 0xf0, 0x0d, 0x07, 0x0f, 0xc1, 0x43, 0xc3, 0x1d, 0x37,
    0x3f, 0xd1, 0x73, 0xf3, 0xdc, 0x74, 0xfc, 0xcd, 0x47, 0xcf, 0xdd, 0x77, 0xff, 0x14, 0x50, 0x41,
    0x05, 0x00, 0x00, 0x00, 0x40, 0x01, 0x04, 0x10, 0x80, 0x02, 0x08, 0x20, 0x48, 0x21, 0x84, 0x12,
  ]
  private static let bayer = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5]
  private static let quadrants = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14]

  static func draw(
    _ scalar: UInt32, width w: Int, height h: Int, into pixels: UnsafeMutableBufferPointer<UInt8>
  ) -> Bool {
    let c = Int(scalar)
    guard (0x2500...0x259f).contains(c) || (0xe0b0...0xe0b3).contains(c) else { return false }
    let t = max(1, w / 8)
    let cx = w / 2
    let cy = h / 2
    func pixel(_ x: Int, _ y: Int) {
      let i = (y * w + x) * 4
      pixels[i] = 255
      pixels[i + 1] = 255
      pixels[i + 2] = 255
      pixels[i + 3] = 255
    }
    func rect(_ x: Int, _ y: Int, _ width: Int, _ height: Int) {
      let x0 = max(0, x)
      let x1 = min(w, x + width)
      let y0 = max(0, y)
      let y1 = min(h, y + height)
      guard x0 < x1 && y0 < y1 else { return }
      for row in y0..<y1 { for col in x0..<x1 { pixel(col, row) } }
    }
    func eighths(_ size: Int, _ count: Int) -> Int { (size * count + 4) / 8 }

    switch c {
    case 0x2580: rect(0, 0, w, eighths(h, 4))
    case 0x2581...0x2588:
      let depth = eighths(h, c - 0x2580)
      rect(0, h - depth, w, depth)
    case 0x2589...0x258f: rect(0, 0, eighths(w, 0x2590 - c), h)
    case 0x2590: rect(eighths(w, 4), 0, w, h)
    case 0x2591...0x2593:
      for y in 0..<h {
        for x in 0..<w where bayer[(y % 4) * 4 + x % 4] < (c - 0x2590) * 4 { pixel(x, y) }
      }
    case 0x2594: rect(0, 0, w, eighths(h, 1))
    case 0x2595: rect(w - eighths(w, 1), 0, w, h)
    case 0x2596...0x259f:
      for i in 0..<4 where quadrants[c - 0x2596] & (1 << i) != 0 {
        let left = i % 2 == 0
        let top = i < 2
        rect(left ? 0 : cx, top ? 0 : cy, left ? cx : w - cx, top ? cy : h - cy)
      }
    case 0xe0b0...0xe0b3:
      let mirrored = c >= 0xe0b2
      let outline = c % 2 != 0
      for y in 0..<h {
        let edge = max(1, w - abs(2 * y - (h - 1)) * w / max(1, h - 1))
        let x = mirrored ? w - edge : 0
        rect(x + (!mirrored && outline ? max(0, edge - t) : 0), y, outline ? min(t, edge) : edge, 1)
      }
    case 0x2571...0x2573:
      for y in 0..<h {
        let x = y * (w - 1) / max(1, h - 1)
        if c != 0x2571 { rect(x - t / 2, y, t, 1) }
        if c != 0x2572 { rect(w - 1 - x - t / 2, y, t, 1) }
      }
    case 0x2504...0x250b, 0x254c...0x254f:
      let vertical = c & 2 != 0
      let length = vertical ? h : w
      let count = c >= 0x254c ? 2 : c >= 0x2508 ? 4 : 3
      let stroke = c % 2 == 0 ? t : 2 * t
      for i in 0..<count {
        let start = i * length / count
        let end = (i + 1) * length / count
        let dash = max(1, end - start - max(1, length / (3 * count)))
        if vertical {
          rect(cx - stroke / 2, start, stroke, dash)
        } else {
          rect(start, cy - stroke / 2, dash, stroke)
        }
      }
    case 0x256d...0x2570:
      let sx = (c == 0x256d || c == 0x2570) ? 1 : -1
      let sy = (c == 0x256d || c == 0x256e) ? 1 : -1
      let radius = max(1, min(w, h) / 3)
      for y in 0..<h {
        for x in 0..<w {
          let u = (x - cx) * sx
          let v = (y - cy) * sy
          if u >= radius {
            if (cy - t / 2..<cy - t / 2 + t).contains(y) { pixel(x, y) }
          } else if v >= radius {
            if (cx - t / 2..<cx - t / 2 + t).contains(x) { pixel(x, y) }
          } else if abs(hypot(Double(u - radius), Double(v - radius)) - Double(radius))
            <= Double(t) / 2
          {
            pixel(x, y)
          }
        }
      }
    default:
      let packed = arms[c - 0x2500]
      func weight(_ i: Int) -> Int { Int(packed >> ((i % 4) * 2) & 3) }
      for d in 0..<4 where weight(d) != 0 {
        let vertical = d % 2 == 0
        let towardPositive = d == 1 || d == 2
        let mid = vertical ? cy : cx
        let cross = vertical ? cx : cy
        let before = weight(vertical ? 3 : 0)
        let after = weight(vertical ? 1 : 2)
        let sign = towardPositive ? 1 : -1
        func arm(_ offset: Int, _ stop: Int, _ stroke: Int) {
          let start = towardPositive ? mid + stop - stroke / 2 : 0
          let end = towardPositive ? (vertical ? h : w) : mid + stop - stroke / 2 + stroke
          let j = cross + offset - stroke / 2
          if vertical {
            rect(j, start, stroke, end - start)
          } else {
            rect(start, j, end - start, stroke)
          }
        }
        if weight(d) == 3 {
          for side in [-1, 1] {
            let near = side < 0 ? before : after
            let far = side < 0 ? after : before
            let stop: Int
            if weight(d + 2) == 3 {
              stop = 0
            } else if near == 3 {
              stop = sign * t
            } else if far == 3 {
              stop = -sign * t
            } else {
              stop = 0
            }
            arm(side * t, stop, t)
          }
        } else {
          let stop = before == 3 || after == 3 ? -sign * t : 0
          arm(0, stop, weight(d) == 2 ? 2 * t : t)
        }
      }
    }
    return true
  }
}
