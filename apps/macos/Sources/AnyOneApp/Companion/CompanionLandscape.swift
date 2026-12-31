import Foundation

extension CompanionArtwork {
  private struct Horizon {
    let sky, haze, far, near, trees, ground: Ink

    init(_ field: CompanionAction.Field, night: Bool) {
      (sky, haze, far, near, trees, ground) =
        switch (field, night) {
        case (.meadow, true): (0x141f32, 0x394966, 0x435269, 0x2d3e55, 0x213348, 0x78a59a)
        case (.meadow, false): (0xfff2d7, 0xffe5c8, 0xd7dabb, 0xa0bdab, 0x508b7a, 0x638963)
        case (.snow, true): (0x192a46, 0x474f70, 0x536487, 0x344968, 0x203b56, 0xa7d4e2)
        case (.snow, false): (0xa8d5ef, 0xf7eddb, 0xa3c1d4, 0x82a8c4, 0x417093, 0xfff8f2)
        case (.city, true): (0x1b263a, 0x374659, 0x394c61, 0x29394e, 0x182334, 0x64819a)
        case (.city, false): (0xd3dbe8, 0xf1eae2, 0xbccad5, 0x839db4, 0x70869c, 0x95acb9)
        case (.harbor, true): (0x211f3b, 0x91425d, 0x875a67, 0x373353, 0x343458, 0x587c99)
        case (.harbor, false): (0xffcb99, 0xffefbd, 0xe4b381, 0xbc8590, 0x9f7981, 0x72aeb0)
        case (.space, true): (0x191934, 0x342c55, 0x625996, 0x403568, 0xa2a2d9, 0x7163a3)
        case (.space, false): (0xd9ddff, 0xe7e5fc, 0xa79ddc, 0x9384c3, 0xada4ce, 0x8075af)
        case (.simple, true): (0x191b27, 0x222637, 0x282e41, 0x232a3c, 0x3a4659, 0x586178)
        case (.simple, false): (0xf3f4f8, 0xeeeef5, 0xe1e4ed, 0xdbdfeb, 0xbac4d6, 0xacb5c8)
        }
    }
  }

  /// Scenery uses separate depths. Neither the lights nor the ground move
  /// with the camera. A notice keeps its side of the sky clear of props.
  func landscape(
    _ field: CompanionAction.Field = .meadow, at t: Double = 0, drift: Double = 0,
    behindNotice: Bool = false
  ) {
    let field: CompanionAction.Field = style.simple ? .simple : field
    let colors = Horizon(field, night: night)
    let edge = DesignTokens.Surface.stageEdge
    let base: Ink =
      railIsDark ? (contrast ? edge.darkHC : edge.dark) : (contrast ? edge.lightHC : edge.light)
    for row in 0..<rows {
      let v = max(0, Double(row) - 3) / max(1, ridge)
      rect(0, Double(row), width, 1, blend(colors.sky, colors.haze, v * v))
    }
    if (night || field == .space) && field != .city {
      for i in 0..<(columns / (field == .simple ? 7 : 3)) {
        let x = round(
          (noise(i + 328) * width + width - drift * 0.24).truncatingRemainder(dividingBy: width))
        let y = 2 + noise(i + 80) * max(1, ridge - 10)
        let sparkle = 0.37 + 0.25 * cos(t * 2 + Double(i))
        if i % 11 == 0 && field != .simple && (x < width * 0.4 || x > width * 0.6) {
          glint(x, y, blend(colors.sky, night ? cream : 0x6a5e9f, sparkle + 0.25))
        } else {
          dot(x, y, blend(colors.sky, night ? 0xf1f4ff : 0x7d76cf, sparkle))
        }
      }
    }
    switch field {
    case .space: planets(drift: drift)
    case .city: rooftops(colors)
    case .simple: hills(field, colors, drift: 0)
    case .meadow, .harbor, .snow:
      if !behindNotice {
        let sun = round(width * (field == .snow ? 0.72 : 0.78) - drift * 0.08)
        let high = round(ridge * (field == .harbor ? 0.52 : 0.31))
        if field == .harbor {
          disc(sun, high, 7, night ? 0xf7ae79 : 0xfff4d8)
          for i in [3.0, 5, 7] { rect(sun - 8, high + i, 17, 1, colors.haze) }
        } else {
          disc(sun, high, 4, night ? 0xfff0c8 : 0xffb760)
          if night { disc(sun - 2, high - 1, 4, colors.sky) }
        }
        for j in 0..<3 {
          let x = round(width * (0.07 + 0.425 * Double(j)) - drift * 0.35)
          let y = round(ridge * 0.26) + (j == 1 ? 2 : -1)
          cloud(x, y, night ? 0x2c394e : 0xfffbf3)
        }
      }
      hills(field, colors, drift: drift)
      if field == .harbor { harbor(colors, at: t) }
    }

    for i in 0..<columns {
      let x = Double(i)
      let y = floorY(x)
      rect(x, y + 1, 1, Double(rows) - y, base)
      rect(x, y, 1, field == .snow ? 2 : 1, colors.ground)
      if i % 4 == 0 { dot(x, y + 2, blend(colors.near, base, 0.55)) }
    }
    switch field {
    case .meadow where !behindNotice:
      for (i, fraction) in [0.07, 0.16, 0.84, 0.97].enumerated() {
        let x = round(fraction * width - drift)
        let y = floorY(x) - 1
        let petal: Ink = i == 0 || i == 3 ? berry : gold
        rect(x, y - 3, 1, 4, 0x5c9074)
        dot(x + 1, y - 1, 0x8ebe76)
        rect(x - 1, y - 3, 3, 1, petal)
        dot(x, y - 4, petal)
        dot(x, y - 3, cream)
      }
    case .city:
      for i in 0..<(columns / 3) {
        let y = (t * 42 + noise(i + 124) * 48).truncatingRemainder(dividingBy: ridge + 7)
        let x = (noise(i + 92) * width - y * 0.36 + width).truncatingRemainder(dividingBy: width)
        if y < floorY(x) - 2 {
          line(x, y, x - 1, y + 2, night ? 0x7392ac : 0x628caa)
        } else if y < floorY(x) + 1 {
          rect(x, floorY(x) - 1, 3, 1, water)
        }
      }
    case .snow:
      for i in 0..<(columns / 3 + 5) {
        let y = (t * (3 + noise(i + 22) * 4) + noise(180 + i) * 43).truncatingRemainder(
          dividingBy: ridge + 6)
        let x = (width + width * noise(i + 198) + sin(t + Double(i)) - drift * 0.56)
          .truncatingRemainder(dividingBy: width)
        if y >= floorY(x) - 2 { continue }
        if i % 21 == 0 { glint(x, y, 0xfffef0) } else { dot(x, y, 0xfffef0) }
      }
    default: break
    }
  }

  private func cloud(_ x: Double, _ y: Double, _ color: Ink) {
    rect(x - 10, y, 19, 1, color)
    rect(x - 6, y - 1, 10, 1, color)
    rect(x - 4, y - 2, 6, 1, color)
    rect(x - 2, y - 3, 3, 1, color)
    rect(x + 5, y - 1, 2, 1, color)
  }

  private func hills(_ field: CompanionAction.Field, _ colors: Horizon, drift: Double) {
    for layer in [0.0, 1] {
      for i in 0..<columns {
        let x = Double(i)
        let moving = x + drift * (layer == 0 ? 0.28 : 0.7)
        let a = moving * (layer == 0 ? 0.107 : 0.093)
        let detail = sin(a + 2 * layer) * 3 + cos(a * 0.58 + 1.5) * 2 + cos(a * 2.4) * 1.1
        let height = field == .simple || field == .harbor ? 3.0 : 6
        var y = ridge - height + 3 * layer + round(detail * (field == .simple ? 0.45 : 1))
        if layer == 0 && field == .snow { y -= round(7 * abs(cos(a * 1.4))) }
        rect(x, y, 1, Double(rows) - y, layer == 0 ? colors.far : colors.near)
        if layer == 0 && field == .snow {
          rect(x, y, 1, 2 + noise(Int(moving)) * 2, night ? 0x91aac4 : 0xfffefa)
        } else if layer == 0 && i % 2 == 0 {
          dot(x, y - 2, colors.far)
          if i % 4 == 0 { dot(x, y - 4, colors.far) }
        }
      }
    }
    guard field != .harbor else { return }
    for i in 0..<(columns / 12 + 2) {
      let moving = Double(i * 12) + floor(noise(i + 27) * 7) - drift
      let x = moving < -8 ? moving + width + 16 : moving
      if field == .simple && x > 14 && x < width - 14 { continue }
      let h =
        (0.25...0.75).contains(x / width) || field == .simple
        ? 4 + floor(4 * noise(i + 7)) : 7 + floor(9 * noise(i + 7))
      let y = floorY(x)
      rect(x, y - h, 1, h, colors.trees)
      for level in 0..<3 {
        let top = y - h + Double(level) * round(h * 0.23)
        for row in 0..<Int(ceil(h / 3)) {
          let w = round(Double((level + 2) * row) * 0.27)
          let snow = field == .snow && row < 2
          rect(
            x - w, top + Double(row), w * 2 + 1, 1,
            snow ? (night ? 0x7798b3 : 0xe6f6ff) : colors.trees)
        }
      }
    }
  }

  private func rooftops(_ colors: Horizon) {
    for level in 0...1 {
      for i in 0..<(columns / 7 + 2) {
        let x = Double(i * 7 - 5)
        let y = ridge - 6 - floor(11 * noise(i + level * 30)) + Double(level * 5)
        rect(x, y, 7, 20, level == 0 ? colors.far : colors.near)
        if i % 3 == 1 { rect(x + 2, y - 2, 1, 3, colors.near) }
        for j in 0..<6 where noise(i * 12 + j) > 0.62 {
          dot(x + 2 + Double(j % 2 * 2), y + 2 + Double(j / 2 * 3), night ? 0xeaae79 : 0xffefd4)
        }
      }
    }
  }

  private func harbor(_ colors: Horizon, at time: Double) {
    let y = ridge - 7
    rect(0, y, width, 18, night ? 0x4a526e : 0x81c3c2)
    for i in 0..<(columns / 3) {
      let x = noise(i + 300) * width + sin(time * 3 + Double(i)) * 2
      let sun = abs(x - width * 0.78) < 10
      rect(
        x, y + 1 + noise(i + 444) * 9, noise(i + 23) * 5, 1,
        sun ? 0xffe4a0 : (night ? 0x88819a : 0xc9e7d4))
    }
    let x = round(width * 0.092)
    rect(x, y - 11, 4, 11, cream)
    rect(x, y - 6, 4, 3, 0xc46650)
    rect(x - 1, y - 10, 6, 1, colors.near)
    rect(x, y - 12, 4, 2, gold)
    rect(x - 1, y - 13, 6, 1, colors.trees)
    rect(x, y - 14, 4, 1, colors.trees)
    rect(x + 1, y - 2, 1, 2, colors.trees)
    rect(x - 6, y - 1, 15, 2, colors.near)
  }

  private func planets(drift: Double) {
    let x = width * 0.155 - drift * 0.08
    let y = ridge * 0.45
    disc(x, y, 7, night ? 0xdba27b : 0xcc8064)
    rect(x - 6, y - 3, 11, 2, 0xefa77a)
    rect(x - 5, y + 3, 11, 1, 0xf9cfa0)
    for i in 0..<32 {
      let angle = Double(i) / 16 * Double.pi
      let u = cos(angle) * 12
      let v = sin(angle) * 1.9 - u * 0.34
      if v >= 0 || abs(u) > 6 { rect(x + u, y + v, 2, 1, night ? 0xe8d5d3 : 0x796aae) }
    }
    disc(width * 0.85, 10, 3, 0x978ccc)
    rect(width * 0.85 - 1, 8, 3, 1, 0xc9bfea)
    dot(width * 0.85 + 1, 11, 0x574c88)
  }
}
