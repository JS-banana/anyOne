import Foundation

extension CompanionArtwork {
  func garden(at t: Double) {
    let x = move(t, 0, 1.27, width * 0.21, width * 0.505) - move(t, 4.26, 4.76, 0, 9)
    let plant = width * 0.69
    let h = round(move(t, 2.02, 3.14, 1, 13))
    let y = floorY(plant) - h
    rect(plant, y, 2, h, leaf)
    if h > 4 {
      rect(plant - 4, y + 3, 4, 2, leaf)
      rect(plant + 2, y + 5, 4, 2, leaf)
    }
    if h > 7 {
      let radius = move(t, 2.89, 3.38, 1, 4)
      for i in 0..<5 {
        let angle = Double(i) * 2 * Double.pi / 5 - 1.5
        disc(plant + radius * cos(angle), y + radius * sin(angle), Int(round(radius / 2)), berry)
      }
      disc(plant, y, 2, gold)
    }
    if t < 1.2 {
      sprint(x, time: t)
    } else {
      character(
        x, lift: 5 * arc(phase(t, 4.18, 4.73)), time: t, crouch: t > 3.8 && t < 4.21 ? 3 : 0,
        gaze: 1, ears: 2, eyes: t > 4 && t < 4.65 ? .shut : t > 4.72 ? .smile : .open,
        paws: t < 2.63 ? .reach : .rest)
    }
    if t > 0.98 && t < 2.72 {
      let pour = arc(phase(t, 1.16, 2.62))
      let u = x + 12
      let v = ridge - 6 - pour * 3
      rect(u - 3, v - 2, 8, 6, 0x298979)
      rect(u - 3, v - 3, 8, 4, mint)
      line(u + 4, v - 1, u + 8, v - 4 + 5 * pour, 0x34af93, thickness: 2)
      line(u - 5, v - 4, u + 3, v - 4, leaf)
      if t > 1.29 && t < 2.6 {
        for j in 0..<5 {
          let f = (Double(j) * 0.21 + t * 2).truncatingRemainder(dividingBy: 1)
          rect(u + 9 + (plant - u - 9) * f, v + (y - v) * f - 3 * arc(f), 1, 2, water)
        }
      }
    }
    if t > 3.16 && t < 4.36 {
      for j in 0..<6 {
        let i = Double(j)
        let f = phase(t, 3.17 + i * 0.06, 4.07 + i * 0.05)
        dot(plant - 3 + (x + 6 - plant) * f, y + (ridge - 7 - y) * f + sin(i * 3 + f * 6) * 3, gold)
      }
    }
    burst(x + 5, ridge - 7, phase(t, 4.19, 4.78), cream, count: 6)
  }
}
extension CompanionArtwork {
  func acorn(_ x: Double, _ y: Double) {
    let cap: Ink = 0x84452e
    rect(x - 2, y - 1, 5, 4, 0xf89d39)
    rect(x - 1, y + 3, 3, 1, 0xe97b32)
    rect(x - 3, y - 2, 7, 2, cap)
    rect(x - 2, y - 3, 5, 1, cap)
    line(x, y - 3, x + 1, y - 5, cap)
    rect(x - 2, y - 2, 2, 1, 0xbf6a3b)
    dot(x - 1, y, cream)
  }

  func heart(_ x: Double, _ y: Double) {
    rect(x - 2, y - 2, 2, 1, berry)
    rect(x + 1, y - 2, 2, 1, berry)
    rect(x - 3, y - 1, 7, 2, berry)
    rect(x - 2, y + 1, 5, 1, berry)
    rect(x - 1, y + 2, 3, 1, berry)
    dot(x, y + 3, berry)
    dot(x - 2, y - 1, cream)
  }

  func ring(_ x: Double, _ y: Double, radius: Double, _ color: Ink) {
    for i in 0..<72 {
      let a = Double(i) * Double.pi / 36
      dot(x + radius * cos(a), y + radius * sin(a), color)
    }
  }

  func greet(at t: Double) {
    let x = move(t, 0.9, 2.2, CompanionAction.hello.origin(width: width), center + 5)
    let drop = phase(t, 0, 0.8)
    if t < 0.8 {
      let lift = min(14, ridge - 16) * arc(drop)
      character(x, lift: lift, facing: -1, time: t, airborne: true, eyes: .wide)
    } else if t < 1.01 {
      character(x, facing: -1, time: t, crouch: 4, eyes: .shut)
    } else if t < 2.2 {
      sprint(x, facing: -1, time: t)
    } else {
      character(
        x, lift: arc(phase(t, 2.25, 2.86)) * 4, time: t, ears: 2, eyes: t < 3.24 ? .wink : .open,
        paws: t < 3.14 ? .wave : .rest)
    }
    burst(x, ridge - 2, phase(t, 0.74, 1.12), night ? 0xe5bc8f : 0x805c4e)
    if t > 2.32 && t < 3.35 {
      let y = max(3, ridge - 16 - (t - 2.3) * 6)
      if t > 3.14 { glint(x + 13, y, berry) } else { heart(x + 13, y) }
    }
  }

  func chaseNut(at t: Double) {
    let x =
      move(t, 0.57, 1.68, width * 0.19, width * 0.478) + move(t, 1.83, 3, 0, width * 0.286)
      - move(t, 3.3, 3.8, 0, 8)
    let u = phase(t, 1.46, 2.9)
    if t < 3.1 {
      let nut = width * (0.53 + u * 0.248)
      let bounce = abs(sin(u * 2 * Double.pi)) * 11 * (1.2 - u)
      acorn(nut, floorY(nut) - 4 - bounce)
    }
    if t < 0.57 {
      character(x, time: t, gaze: 1, ears: 3, eyes: .wide)
    } else if t < 1.46 || t > 1.91 && t < 2.52 {
      sprint(x, time: t)
    } else if t < 1.91 {
      character(x, time: t, crouch: 3, gaze: 1, paws: .reach)
    } else if t < 3.14 {
      character(
        x, lift: arc(phase(t, 2.52, 3.14)) * min(8, ridge - 16), time: t, airborne: true,
        eyes: .wide)
    } else if t < 3.56 {
      character(x, time: t, crouch: 4, eyes: .shut, tail: .lift)
    } else {
      character(x, time: t, eyes: .smile, holding: .acorn)
    }
    burst(x, ridge - 2, phase(t, 3.05, 3.64), gold)
  }

  func coffee(at t: Double) {
    let x = center - 3
    let sip = phase(t, 0.3, 1.25) - phase(t, 2.48, 2.96)
    let y = ridge - 6 - sip
    let cup = x + 12 - sip * 4
    character(
      x, lift: arc(phase(t, 2.47, 3.08)) * 5, time: t, gaze: 1, ears: t > 2.4 && t < 3.2 ? 3 : 0,
      eyes: t > 2.49 && t < 3.12 ? .wide : t > 1.8 && t < 2.49 ? .shut : .open, paws: .reach)
    rect(cup + 2, y - 1, 5, 4, metal)
    rect(cup + 3, y, 3, 2, ink)
    rect(cup - 4, y - 2, 9, 6, metal)
    rect(cup - 3, y - 2, 7, 7, cream)
    rect(cup - 3, y - 2, 7, 1, 0x733f35)
    dot(cup, y + 1, berry)
    for i in 0..<3 {
      let f = (t * 0.84 + Double(i) / 3).truncatingRemainder(dividingBy: 1)
      for row in 0..<Int(ceil((1 - f) * 4)) {
        let dx = sin(f * 8 + Double(row) * 0.7) * 2 + f * (sip > 0.8 ? 6 : 2)
        dot(cup + dx, y - 3 - round(9 * f) - Double(row), metal)
      }
    }
    burst(x, ridge - 13, phase(t, 2.41, 3.2), gold, count: 6)
  }

  func juggle(at t: Double) {
    let x = center + 3 + 4 * sin(t * 4)
    let q = phase(t, 0.17, 3.33)
    character(
      x, time: t, crouch: t > 3.32 && t < 3.6 ? 2 : 0, gaze: round(cos(t * 5)),
      eyes: t > 3.44 ? .wide : .open,
      paws: q > 0.04 && q < 1 ? .up : .rest)
    for (i, color) in [aqua, berry, gold].enumerated() where t < 3.33 || i == 2 {
      let f = q * 4.3 + Double(i) * 2 / 3
      let u = f - floor(f)
      let direction = Int(f) % 2 == 0 ? -1.0 : 1
      let b = phase(t, 3.33, 3.7)
      let bx = x + (20 * u - 10) * direction * (1 - b)
      let ceiling = min(19, ridge - 12)
      let by = ridge - 9 - ceiling * arc(u)
      let y = max(3, by + (ridge - 17 - by) * b - arc(b) * 3)
      disc(bx, y, 2, color)
      dot(bx - 1, y - 1, cream)
    }
    burst(x, ridge - 15, phase(t, 3.59, 4.13), gold, count: 6)
  }

  func chaseBubble(at t: Double) {
    let start = width * 0.25
    let x = move(t, 1.8, 3.47, start, width * 0.734)
    let bx = move(t, 0.8, 3.18, start + 14, width * 0.772)
    let by = max(8, ridge - 10 - move(t, 0.68, 3.48, 0, 8) - sin(t * 6) * 1.6)
    if t < 1.84 {
      character(x, time: t, gaze: 1, paws: .reach)
      line(x + 9, ridge - 3, x + 10, ridge - 10, metal)
      ring(x + 10, ridge - 12, radius: 2, metal)
    } else if t < 2.98 {
      sprint(x, time: t)
    } else {
      let lift = min(9, ridge - 16) * arc(phase(t, 2.98, 3.75))
      character(x, lift: lift, time: t, airborne: t < 3.75, eyes: t > 3.37 ? .smile : .wide)
    }
    if t < 3.41 {
      let r = round(move(t, 0.3, 1.16, 1, 7))
      ring(bx, by, radius: r, water)
      rect(bx - r * 0.5, by - r * 0.78, 3, 1, cream)
      dot(bx, by + r, berry)
    }
    burst(bx, by, phase(t, 3.4, 4.08), water, count: 13, radius: 17)
  }

  func dance(at t: Double) {
    let d = t - floor(t) < 0.5 ? 1.0 : -1
    let x = center + sin(t * 5) * width * 0.12
    let lift = round(3 * arc(t * 2 - floor(t * 2)))
    let y = floorY(round(x)) - lift
    character(x, lift: lift, time: t, gaze: d, ears: -1, eyes: .shut, paws: d > 0 ? .wave : .up)
    for side in [-1.0, 1] {
      rect(x + side * 7 - 1, y - 11, 3, 6, 0x5574d9)
      rect(x + side * 7 - 1, y - 10, 2, 3, mint)
    }
    for k in -7...7 {
      let n = Double(k) / 7
      dot(x + Double(k), y - 10 - 5 * sqrt(1 - n * n), metal)
    }
    for i in 0..<5 {
      let u = (t * 0.68 + Double(i) * 0.2).truncatingRemainder(dividingBy: 1)
      let px = center + (i % 2 == 1 ? 1 : -1) * (22 + u * 28)
      let py = max(1, ridge - 8 - u * 19)
      let color = [gold, berry, water][i % 3]
      rect(px, py, 1, 5, color)
      rect(px + 1, py, 2, 1, color)
      dot(px + 2, py + 1, color)
      rect(px - 2, py + 4, 3, 2, color)
    }
  }

  func plane(at t: Double) {
    let x = width * 0.34 + move(t, 1.2, 2.7, 0, width * 0.22)
    let p = phase(t, 0.95, 3.64)
    if t < 1.24 {
      character(x, time: t, gaze: 1, paws: .type)
    } else if t < 2.55 {
      sprint(x, time: t)
    } else {
      character(
        x, facing: p > 0.55 ? -1 : 1, time: t, crouch: t > 3.49 && t < 3.8 ? 3 : 0,
        eyes: t > 3.45 && t < 3.95 ? .shut : .wide)
    }
    if t < 0.95 {
      rect(x + 7, ridge - 4, 10, 3, metal)
      rect(x + 8, ridge - 6, 7, 3, cream)
      dot(x + 9 + round(t * 5), ridge - 5, water)
    } else {
      let u = move(p, 0, 0.51, width * 0.34 + 8, width * 0.86) - move(p, 0.51, 1, 0, width * 0.30)
      let v = max(3, ridge - 10 - arc(p) * 14 - 6 * p)
      let d = p < 0.51 ? 1.0 : -1
      for (row, length) in [2, 5, 8, 9, 5, 3].enumerated() {
        for i in 0..<length {
          let dx = Double(i) - 5 + (row > 2 ? 2 : 0)
          let fold: Ink = night ? 0x6ba6d7 : 0x427aa3
          let paper: Ink = night ? cream : 0xc0d8ee
          dot(u + dx * d, v + Double(row) - 2, row < 3 || (i > 1 && row == 4) ? paper : fold)
        }
      }
    }
    burst(x, ridge - 15, phase(t, 3.57, 4.15), gold, count: 5)
  }
}
