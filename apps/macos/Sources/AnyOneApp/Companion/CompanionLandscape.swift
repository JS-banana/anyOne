import Foundation

extension CompanionArtwork {
  /// Paint beyond the edges of the arch. The crest is always two points
  /// above the largest lamp hit target, even in the compact sidebar.
  func landscape() {
    let sky: Ink = night ? 0x141f32 : 0xfff2d7
    let haze: Ink = night ? 0x394966 : 0xffe5c8
    let far: Ink = night ? 0x435269 : 0xd7dabb
    let near: Ink = night ? 0x2d3e55 : 0xa0bdab
    let trees: Ink = night ? 0x213348 : 0x508b7a
    let turf: Ink = night ? 0x78a59a : 0x638963
    let base: Ink = night ? (contrast ? 0x12141c : 0x191d2a) : (contrast ? 0xeceef2 : 0xf3f4f7)
    for row in 0..<rows {
      let v = max(0, Double(row) - 3) / max(1, ridge)
      rect(0, Double(row), width, 1, blend(sky, haze, v * v))
    }

    if night {
      for i in 0..<(columns / 3) {
        let x = round(noise(i + 328) * width)
        let y = 2 + noise(i + 80) * max(1, ridge - 10)
        if i % 11 == 0 {
          glint(x, y, 0xb2ab9b)
        } else {
          dot(x, y, blend(sky, 0xf1f4ff, 0.25 + 0.54 * noise(i)))
        }
      }
    }
    let sun = round(width * 0.79)
    let high = round(ridge * 0.31)
    disc(sun, high, 4, night ? 0xfff0c8 : 0xffb760)
    if night { disc(sun - 2, high - 1, 4, sky) }
    for j in 0..<3 {
      let x = round(width * (0.08 + 0.4 * Double(j)))
      let y = high + (j == 1 ? 3 : -1)
      let cloud: Ink = night ? 0x2c394e : 0xfffbf3
      rect(x - 10, y, 19, 1, cloud)
      rect(x - 6, y - 1, 10, 1, cloud)
      rect(x - 4, y - 2, 6, 1, cloud)
      rect(x - 2, y - 3, 3, 1, cloud)
      rect(x + 5, y - 1, 2, 1, cloud)
    }
    for i in 0..<columns {
      let x = Double(i)
      for layer in [0.0, 1] {
        let a = x * (layer == 0 ? 0.107 : 0.093)
        let detail = sin(a + 2 * layer) * 3 + cos(a * 0.58 + 1.5) * 2 + cos(a * 2.4) * 1.1
        let y = ridge - 6 + 3 * layer + round(detail)
        rect(x, y, 1, Double(rows) - y, layer == 0 ? far : near)
        if layer == 0 && i % 2 == 0 {
          dot(x, y - 2, far)
          if i % 4 == 0 { dot(x, y - 4, far) }
        }
      }
    }
    for i in 0..<(columns / 12 + 1) {
      let x = Double(i * 12) + floor(noise(i + 27) * 7)
      let h =
        (0.25...0.75).contains(x / width)
        ? 4 + floor(4 * noise(i + 7)) : 7 + floor(9 * noise(i + 7))
      pine(x, floorY(x), h, trees)
    }
    for i in 0..<columns {
      let x = Double(i)
      let y = floorY(x)
      rect(x, y + 1, 1, Double(rows) - y, base)
      dot(x, y, turf)
      if i % 4 == 0 { dot(x, y + 2, blend(near, base, 0.55)) }
    }
    for (i, fraction) in [0.07, 0.16, 0.84, 0.97].enumerated() {
      let x = round(fraction * width)
      let y = floorY(x) - 1
      let petal: Ink = i == 0 || i == 3 ? berry : gold
      rect(x, y - 3, 1, 4, 0x5c9074)
      dot(x + 1, y - 1, 0x8ebe76)
      rect(x - 1, y - 3, 3, 1, petal)
      dot(x, y - 4, petal)
      dot(x, y - 3, cream)
    }
  }

  func pine(_ x: Double, _ y: Double, _ height: Double, _ color: Ink) {
    rect(x, y - height, 1, height, color)
    for level in 0..<3 {
      let top = y - height + Double(level) * round(height * 0.23)
      for row in 0..<Int(ceil(height / 3)) {
        let w = round(Double((level + 2) * row) * 0.27)
        rect(x - w, top + Double(row), w * 2 + 1, 1, color)
      }
    }
  }
}
