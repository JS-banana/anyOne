import Foundation

extension CompanionArtwork {
  func typeKeys(at t: Double, from: Double) {
    let x = move(t, 0, 0.98, from, center - 4)
    let typing = t > 1.12 && t < 3.15
    if t < 0.98 && abs(from - center + 4) > 3 {
      sprint(x, facing: from > center - 4 ? -1 : 1, time: t)
    } else {
      let press = typing && sin(t * 20) > 0.55
      character(
        x, time: t, crouch: t > 2.95 && t < 3.10 ? 2 : press ? 1 : 0,
        gaze: 1, ears: typing ? 0 : 2, eyes: t > 2.95 && t < 3.10 ? .shut : .open,
        paws: typing ? .type : .reach)
    }
    let screen = center + 13
    if t < 1.1 {
      let open = phase(t, 0.78, 1.1)
      rect(screen - 12, ridge - 2, 19, 2, metal)
      line(screen + 6, ridge - 3, screen - 6 + 12 * open, ridge - 3 - 9 * open, metal, thickness: 2)
    } else {
      laptop(screen, ridge, facing: 1, lines: Int(phase(t, 1.05, 2.87) * 4))
    }
    if typing {
      for i in 0...3 {
        let v = (t * 1.33 + Double(i) * 0.25).truncatingRemainder(dividingBy: 1)
        let u = screen + 9 + v * width * 0.24
        let y = max(1, ridge - 10 - v * 13 + sin(v * 7 + Double(i)) * 2)
        if v < 0.85 {
          line(u, y, u + 2, y + 2, metal)
          line(u + 2, y + 2, u, y + 4, metal)
          rect(u + 4, y + 4, 3, 1, leaf)
        }
      }
    }
    burst(screen, ridge - 11, phase(t, 2.97, 3.65), mint)
  }

  func team(at t: Double) {
    let x = center + 2
    for d in [-1.0, 1] {
      let p = d > 0 ? phase(t, 0.62, 2.29) : phase(t, 0.98, 2.56)
      guard p > 0 else { continue }
      let distance = width * 0.314 * (1 - pow(1 - p, 3))
      let cx = x + d * distance
      let hop = arc(p * 2 - floor(p * 2)) * 7
      let y = floorY(cx) - hop - move(t, 2.97, 3.48, 0, -7)
      let color = d > 0 ? aqua : mint
      for i in stride(from: 2, to: Int(distance), by: 3)
      where Double(i) >= phase(t, 2.77, 3.46) * distance {
        let u = x + Double(i) * d
        dot(u, floorY(u) - 2, metal)
      }
      let hide = round(phase(t, 2.97, 3.48) * 7)
      guard hide < 7 else { continue }
      // They duck below the horizon at the end. Clip at their feet, not at
      // the bottom of the stage, so they never enter the lamps.
      rect(cx - 4, y - 5, 9, min(4, 5 - hide), color)
      rect(cx - 3, y - 6, 7, 6 - hide, color)
      rect(cx - 3, y - 7, 2, min(2, 7 - hide), color)
      rect(cx + 2, y - 7, 2, min(2, 7 - hide), color)
      if hide < 4 {
        dot(cx - 2, y - 4, ink)
        dot(cx + 2, y - 4, ink)
      }
      if p > 0.81 && t < 2.98 { glint(cx + d * 7, y - 9, night ? cream : water) }
    }
    character(
      x, lift: arc(phase(t, 0.2, 0.74)) * 5, time: t, crouch: t < 0.2 ? 2 : 0,
      gaze: t < 1.2 ? 1 : t < 2.8 ? -1 : 0, eyes: t > 1.9 && t < 3.2 ? .smile : .open,
      paws: t > 0.53 && t < 2.43 ? .up : .rest)
  }

  func nap(at t: Double, x: Double, stretch: Bool) {
    if stretch {
      let p = arc(phase(t, 0.18, 2.9))
      character(
        x, lift: p * 2, time: t, crouch: t < 0.3 || t > 2.8 && t < 3 ? 2 : 0,
        eyes: p > 0.25 ? .shut : .open, paws: p > 0.2 ? .up : .rest, tail: p > 0.2 ? .lift : .curl)
      return
    }
    let close = (0.8...1.25).contains(t) || t > 1.52
    character(
      x, time: t, crouch: move(t, 1.46, 2.27, 0, 4), ears: t > 1.6 ? -1 : 0,
      eyes: close ? .sleep : .open, paws: t > 0.4 && t < 1.27 ? .up : .rest,
      tail: t < 2 ? .curl : .wrap)
    for delay in [0.0, 0.55] {
      let f = phase(t, 2.23 + delay, 3.98 + delay)
      if f <= 0 || f >= 1 { continue }
      let u = x + 13 + f * 11
      let y = max(1, ridge - 11 - f * 11)
      let color = blend(night ? 0x344059 : 0xb7c9be, metal, sin(Double.pi * f))
      rect(u, y, 4, 1, color)
      line(u + 3, y, u, y + 4, color)
      rect(u, y + 4, 4, 1, color)
    }
  }

  func shakeBattery(at t: Double, from: Double, lane: CompanionLane?) {
    let dest = lane.map { $0.center(in: self) - 2 } ?? center - 5
    let x = move(t, 0, 0.51, lane == nil ? from : dest - 4, dest)
    let k = t > 0.5 && t < 2.4 ? sqrt(abs(sin(t * 11))) * 3 : 0
    if t < 0.5 {
      sprint(x, time: t)
    } else {
      character(
        x, lift: k, time: t, crouch: t > 2.42 ? 2 : 0, gaze: 1, eyes: k > 1 ? .shut : .open,
        paws: .reach)
    }
    let u = dest + 16
    let v = floorY(dest) - 5 - k * 1.5
    battery(u, v, facing: 1)
    if k > 1 {
      line(u - 4, v - 5, u - 6, v - 7, metal)
      line(u + 2, v - 5, u + 4, v - 7, metal)
    }
    if t > 2.35 && t < 3.4 {
      let f = phase(t, 2.35, 3.4)
      glint(u + 2 + f * 3, v - arc(f) * 8 + f * 2, gold)
    }
  }

  func listen(at t: Double, from: Double, lane: CompanionLane?) {
    let direction = lane?.right == true ? -1.0 : 1
    let dest = lane.map { $0.center(in: self) - 4 * direction } ?? width * 0.31
    let x = move(t, 0.16, 1.38, lane == nil ? from : dest + direction * 7, dest)
    let socket = lane == nil ? width * 0.8 : dest + direction * 21
    let y = floorY(dest)
    rect(socket - 4, y - 9, 9, 9, metal)
    rect(socket - 3, y - 8, 7, 6, ink)
    rect(socket - 2, y - 4, 4, 1, gold)
    let phone = dest + direction * 10
    var lastX = socket - 4 * direction
    var lastY = y - 6
    for j in 0...40 {
      let f = Double(j) / 40
      let u = socket - 4 * direction + (phone - socket + 4 * direction) * f
      let v = y - 5 + (t < 2.45 ? sin(f * 16 - t * 14) * arc(f) * sin(t * 23) * 3 : 0)
      line(lastX, lastY, u, v, metal)
      lastX = u
      lastY = v
    }
    if t < 1.35 {
      sprint(x, facing: -direction, time: t)
    } else {
      character(
        x, facing: direction, time: t, crouch: 3, gaze: 1, ears: -1,
        eyes: t > 2 && t < 2.26 ? .shut : .open, tail: .lift)
    }
    rect(phone - 2, y - 10, 4, 8, metal)
    rect(phone - 2 * direction - 1, y - 10, 2, 8, 0x5574d9)
    if t > 2.4 {
      let c: Ink = night ? gold : 0x985124
      rect(x - 1, y - 22, 3, 1, c)
      line(x + 2, y - 21, x, y - 19, c)
      dot(x, y - 17, c)
    }
  }
}
