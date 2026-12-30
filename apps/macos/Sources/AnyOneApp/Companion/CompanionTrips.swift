import Foundation

extension CompanionArtwork {
  private func wind(_ x: Double, _ y: Double, _ t: Double, _ color: Ink) {
    for i in 0..<4 {
      let f = (t * 2 + Double(i) * 0.27).truncatingRemainder(dividingBy: 1)
      rect(x - 13 - 19 * f, y + Double(4 * i), 7 - 5 * f, 1, color)
    }
  }

  private func scarf(_ x: Double, _ y: Double, _ t: Double, _ color: Ink) {
    rect(x - 7, y - 4, 14, 2, color)
    for i in 0...10 {
      let lift = sin(Double(i) * 0.48 + t * 13) * 1.5
      rect(x - 7 - Double(i), y - 4 + lift, 1, 2, i > 8 ? cream : color)
    }
  }

  func kite(at t: Double) {
    let x = move(t, 0.22, 4.6, width * 0.21, width * 0.815)
    let z = round(arc(phase(t, 2.56, 4.42)) * min(7, ridge - 17))
    let y = floorY(round(x)) - z
    let rise = phase(t, 0.42, 2.75)
    let kx = move(t, 0.28, 3.9, width * 0.08, width * 0.47) + sin(t * 4) * 2
    let ky = max(6, ridge - 7 - (ridge - 15) * rise + sin(t * 4) * 1.75)
    for j in 0...50 {
      let f = Double(j) / 50
      dot(
        x + 6 + (kx - x - 6) * f, y - 5 + (ky - y + 5) * f + arc(f) * 4, night ? 0xa0c0cf : 0x997158
      )
    }
    for j in 0...10 {
      let step = Double(j)
      let tip = kx - 1 - step * 0.56 + sin(t * 10 - step * 0.42)
      let end = min(floorY(tip) - 1, ky + 4 + step)
      dot(tip, end, j % 3 == 0 ? gold : berry)
    }
    for j in -5...6 {
      let span = Double(j > 0 ? 6 - j : j + 5)
      rect(kx - span, ky + Double(j), span + 1, 1, j < 0 ? gold : berry)
      rect(kx, ky + Double(j), span + 1, 1, j < 0 ? berry : gold)
    }
    line(kx, ky - 5, kx, ky + 6, cream)
    line(kx - 4, ky, kx + 5, ky, cream)
    if z > 0 {
      character(x, lift: z, time: t, airborne: true, gaze: -1, eyes: .wide)
    } else if t < 4.4 {
      sprint(x, time: t)
    } else {
      character(x, time: t, crouch: t < 4.55 ? 3 : 0, gaze: -1, eyes: .smile, paws: .reach)
    }
    scarf(x, y, t, 0x28796b)
  }

  func snowSlide(at t: Double) {
    let x = round(
      move(t, 0.02, 3.64, CompanionAction.snow.origin(width: width), width * 0.844)
        - move(t, 3.67, 4.38, 0, 8))
    let r = phase(t, 1.44, 2.91)
    let z = round(arc(r) * min(10, ridge - 20))
    let y = floorY(x) - z - 2
    if t < 3.85 { wind(x, y - 11, t, 0xfffdf8) }
    if t < 1.48 || t > 2.8 && t < 4 {
      for i in 0..<7 {
        let f = (t * 2.5 + Double(i) / 7).truncatingRemainder(dividingBy: 1)
        dot(x - 11 - 15 * f, y - 5 * arc(f) * noise(i), 0xfffdf8)
      }
    }
    let tucked = (1.15...1.49).contains(t) || (2.87...3.2).contains(t)
    character(
      x, lift: z + 2, time: t, crouch: tucked ? 3 : 1, gaze: 1,
      eyes: t > 3.8 ? .wink : z > 4 ? .smile : .open,
      paws: z > 2 ? .up : .rest, tail: .sweep)
    let hat = y - (tucked ? 8 : 11)
    rect(x - 6, hat - 3, 12, 4, 0x4295b4)
    rect(x - 4, hat - 5, 7, 2, 0x4295b4)
    rect(x - 7, hat, 15, 2, cream)
    rect(x - 5, hat - 6, 3, 2, cream)
    for i in [-5.0, -2, 1, 4] { rect(x + i, hat - 3, 1, 3, aqua) }
    scarf(x, y, t, berry)
    for i in -12...12 {
      let offset = Double(i)
      let turn = -sin(r * Double.pi * 2) * offset * 0.25
      let tip = max(0, abs(i) - 9)
      let edge = min(floorY(x + offset) - 2, y + turn - Double(tip) * 0.7)
      rect(x + offset, edge, 1, 2, 0x243f63)
      dot(x + offset, edge, berry)
    }
    burst(x, ridge - 1, phase(t, 2.88, 3.47), 0xfffdf8, count: 14, radius: 16)
  }

  func umbrella(at t: Double) {
    let f = phase(t, 0.56, 3.7)
    let breeze = arc(f)
    let x = move(t, 0.22, 3.97, width * 0.25, width * 0.735) + sin(t * 4) * breeze * 4
    let z = round(breeze * min(8, ridge - 20))
    let y = floorY(round(x)) - z
    if z > 0 { wind(x, y - 12, t, metal) }
    character(
      x, lift: z, time: t, crouch: t > 3.7 && t < 4 ? 3 : 0, ears: -1,
      eyes: z > 2 ? .wide : t > 3.71 && t < 4.12 ? .shut : .open, paws: .reach,
      tail: z > 2 ? .sweep : .curl)
    let u = x + 7 - round(4 * breeze)
    let v = max(6, y - 18)
    line(x + 8, y - 4, u, v, night ? 0xe5bc8f : 0x805c4e)
    for i in -14...14 {
      let j = Double(i)
      let dy = round(j * j / 38) + round(j * 0.17 * sin(t * 5))
      let length = abs(i) > 12 ? 2.0 : ((i + 16) % 6 < 3 ? 5 : 4)
      rect(u + j, v - 4 + dy, 1, length, abs(i) < 4 || abs(i) > 10 ? 0xf3a939 : 0xf9cf57)
    }
    dot(u, v - 5, metal)
    if t > 3.68 {
      for i in 0..<15 {
        let b = phase(t, 3.68, 4.39 + noise(i) * 0.12)
        let side = i % 2 == 1 ? 1.0 : -1
        let dx = side * (6 + 13 * b * noise(i * 17))
        if b < 1 { rect(x + dx, floorY(x + dx) - 1 - arc(b) * noise(i) * 9, 2, 1, water) }
      }
    }
  }

  func fish(at t: Double) {
    let x = width * 0.39
    let reel = phase(t, 2.61, 3.71)
    let jump = arc(reel)
    let jerk = t < 2.6 ? sin(t * 12) * phase(t, 1, 2) : 0
    let u = move(t, 2.61, 3.71, width * 0.73, x)
    let fishY = max(3, ridge - 4 + jerk * 1.4 - reel * 13 - 11 * jump)
    let tipX = x + 21 + 3 * jerk - 25 * reel
    let tipY = max(1, ridge - 18 - 8 * jump + jerk * 2)
    line(x + 5, ridge - 3, tipX, tipY, night ? 0xe5bc8f : 0x805c4e)
    for j in 0...40 {
      let a = Double(j) / 40
      dot(tipX + (u - tipX) * a, tipY + (fishY - tipY) * a + arc(a) * 2, metal)
    }
    if reel == 0 {
      rect(u - 1, fishY - 3, 3, 3, berry)
      rect(u - 1, fishY, 3, 1, cream)
      rect(u - 5, fishY + 1, 12, 1, 0x91cde5)
    }
    character(
      x, time: t, crouch: reel > 0.91 && t < 3.9 ? 2 : 0, gaze: 1,
      eyes: reel > 0.93 ? .wide : jerk < -0.1 ? .shut : .open, paws: .reach)
    if reel > 0 {
      let green: Ink = 0x42caa7
      for j in -2...2 {
        let w = Double(3 - abs(j))
        rect(u - w, fishY + Double(j), w * 2 + 3, 1, green)
        rect(u - 6, fishY + Double(j), w, 1, green)
      }
      rect(u - 2, fishY - 1, 1, 3, 0x277b82)
      rect(u - 4, fishY, 2, 1, mint)
      dot(u + 3, fishY, ink)
      dot(u + 4, fishY - 1, cream)
    }
    burst(width * 0.73, ridge - 4, phase(t, 2.61, 3.18), aqua)
    if t > 3.74 {
      let c: Ink = night ? cream : 0x82452f
      rect(x + 10, ridge - 22, 2, 4, c)
      rect(x + 10, ridge - 17, 2, 1, c)
    }
  }

  func orbit(at t: Double) {
    let p = phase(t, 0.48, 4.74)
    let x = move(t, 0.48, 4.74, width * 0.25, width * 0.81)
    let z = round(arc(p) * min(10 + sin(t * 4) * 2.7, ridge - 19))
    let y = floorY(round(x)) - z
    let sx = min(width - 10, width * (0.93 - p * 0.76))
    let sy = max(6, 8 + 3 * cos(t * 2))
    for side in [-1.0, 1] {
      let start = side > 0 ? 2.0 : -9
      rect(sx + start, sy - 2, 7, 4, 0x5574d9)
      rect(sx + side * 5, sy - 2, 1, 4, aqua)
      rect(sx + start, sy, 7, 1, 0x7c9ce7)
    }
    rect(sx - 2, sy - 2, 5, 5, cream)
    rect(sx - 1, sy - 4, 2, 2, metal)
    dot(sx, sy - 5, berry)
    if t > 0.39 && t < 2 {
      for i in 0..<10 {
        let a = (t * 2 + Double(i) * 0.13).truncatingRemainder(dividingBy: 1)
        rect(
          x - 8 - a * 18, y - 4 + sin(Double(i) * 4.6 + a) * 3, round(4 * (1 - a)), 1,
          i % 2 == 0 ? gold : 0xfa8150)
      }
    }
    if p > 0 && p < 1 {
      for j in 0..<12 {
        let v = (t * 0.71 + Double(j) / 12).truncatingRemainder(dividingBy: 1)
        dot(x - 8 - v * 32, min(y - 1, y - 4 + sin(Double(j) + v) * 5), night ? cream : water)
      }
    }
    character(
      x, lift: z, time: t, airborne: z > 0, crouch: t < 0.45 ? 2 : 0, gaze: sx > x ? 1 : -1,
      eyes: t > 3.5 && t < 4.7 ? .wink : .open, paws: .wave)
    ring(x, y - 9, radius: 9, night ? 0x83c0d9 : 0x4c63ae)
    rect(x - 6, y - 16, 4, 1, cream)
    rect(x - 7, y - 15, 2, 1, cream)
    rect(x - 6, y - 3, 13, 2, 0xd7dcff)
    rect(x - 7, y - 4, 3, 3, 0x7fa4d8)
    burst(x, ridge - 2, phase(t, 4.68, 5.24), metal, count: 7)
  }

  func wish(at t: Double) {
    let x = move(t, 0.35, 2.48, width * 0.21, width * 0.69)
    let z = round(arc(phase(t, 1.96, 2.88)) * min(10, ridge - 16))
    for i in 0..<22 {
      let a = t * 1.7 + Double(i)
      if sin(a) > 0 {
        let u = (noise(i + 7) * width + t * 2).truncatingRemainder(dividingBy: width)
        let v = 9 + max(1, ridge - 14) * noise(i + 97) + sin(a) * 3
        dot(u, v, night ? gold : 0x5d894c)
      }
    }
    let u = phase(t, 0.04, 2.43)
    let b = phase(t, 3.28, 4.47)
    let starX = width * (0.93 - 0.24 * u - b * 0.48)
    let hold = floorY(round(x)) - 17 - z
    let approach = max(3, 4 + (ridge - 25) * u - 4 * sin(u * Double.pi))
    let starY = move(t, 2.32, 2.86, approach, hold) - 18 * b
    if t < 2.48 || b > 0 {
      for i in 1...12 {
        let v = Double(i)
        dot(starX + v * 1.6, starY - v * (b > 0 ? -1 : 0.76), gold)
      }
    }
    if t < 0.38 {
      character(x, time: t, gaze: 1, ears: 3)
    } else if t < 1.96 {
      sprint(x, time: t)
    } else {
      character(
        x, lift: z, time: t, airborne: z > 0, gaze: t > 3.5 ? -1 : 0,
        eyes: t > 2.6 && t < 3.5 ? .smile : .open, paws: .up)
    }
    if t < 4.4 {
      rect(starX - 3, starY - 1, 7, 1, gold)
      rect(starX - 2, starY, 5, 1, gold)
      rect(starX - 1, starY - 2, 3, 4, gold)
      dot(starX, starY - 3, gold)
      dot(starX, starY - 1, cream)
      dot(starX - 2, starY + 2, gold)
      dot(starX + 2, starY + 2, gold)
    }
    burst(x, ridge - 17, phase(t, 2.38, 3.03), gold, count: 12, radius: 17)
  }
}
