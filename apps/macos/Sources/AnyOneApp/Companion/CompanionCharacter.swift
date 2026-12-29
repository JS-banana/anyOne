import Foundation

extension CompanionStyle.Coat {
  func palette(night: Bool) -> (body: UInt32, shadow: UInt32, light: UInt32, tip: UInt32) {
    switch (self, night) {
    case (.persimmon, true): (0xfc8655, 0xca5035, 0xffac6e, 0xfff0cb)
    case (.persimmon, false): (0xee692f, 0xbf4428, 0xfb9250, 0xfff0cb)
    case (.mint, true): (0x60ccad, 0x258785, 0x9be3bd, 0xfff5d8)
    case (.mint, false): (0x23ad90, 0x117673, 0x86dcac, 0xfff5d8)
    case (.iris, true): (0x9a98fc, 0x6c5bcb, 0xc1bcff, 0xfff4df)
    case (.iris, false): (0x887bf0, 0x6252c3, 0xbcb3ff, 0xfff4df)
    case (.butter, true): (0xffcd56, 0xd88935, 0xffe486, 0xfffae7)
    case (.butter, false): (0xebaf2c, 0xbf6922, 0xffd163, 0xfffae7)
    }
  }
}

extension CompanionArtwork {
  enum Eyes { case open, shut, wide, smile, wink, sleep }
  enum Paws { case rest, up, wave, reach, type }
  enum Tail { case curl, lift, sweep, wrap }
  enum Keepsake { case none, letter, opened, diamond, acorn }

  /// x is between the ears. The spine and all the end effectors share an
  /// integral origin so the eyes, paws and tail never shimmer independently.
  func character(
    _ x: Double, lift: Double = 0, facing: Double = 1, time: Double = 0,
    run: Bool = false, airborne: Bool = false, crouch: Double = 0,
    gaze: Double = 0, ears: Int = 0, eyes: Eyes = .open, paws: Paws = .rest,
    tail: Tail = .curl, holding: Keepsake = .none
  ) {
    let (body, shadow, light, tip) = style.coat.palette(night: night)
    let px = round(x)
    let foot = floorY(px)
    let py = foot - round(lift)
    let step = Int(time * 11) % 6
    let bob = run ? Double(step % 3) : 0
    let tucked = crouch.rounded()
    let bottom = -2 - bob + (tucked > 1 ? 1 : 0)
    let tall = holding == .none ? 10.0 : 12.0
    let height = tall - tucked - (run && step % 3 == 0 ? 1 : 0)
    let top = bottom - height
    let half = (tucked >= 3 ? 9.0 : 7.0) + (run ? 1 : 0)
    let flat = ears < 0 || tucked >= 3
    let moving = run || airborne || tail == .sweep
    let curl = tail == .lift ? -3 : round(sin(time * 5.3))

    func block(_ u: Double, _ v: Double, _ w: Double, _ h: Double, _ color: Ink) {
      rect(px + (facing > 0 ? u : 1 - u - w), py + v, w, h, color)
    }
    func spot(_ u: Double, _ v: Double, _ color: Ink) { block(u, v, 1, 1, color) }

    let rear = moving ? 18.0 : tail == .wrap ? 14 : 16
    let front = max(half, paws == .rest && !airborne ? half : 10)
    let brow = min(top - (flat ? 0 : 4), tail == .wrap || moving ? top : bottom - 13 + curl)
    register(
      at: px, feet: py, left: px - (facing > 0 ? rear : front),
      right: px + (facing > 0 ? front : rear) + 1, top: py + brow)
    if lift > 0 || run {
      let radius = max(3, 8 - round(lift * 0.4))
      rect(px - radius, foot - 1, 2 * radius + 1, 1, night ? 0x162537 : 0x659076)
    }

    if moving {
      for i in 0...12 {
        let v = Double(i) / 12
        let ripple = sin(time * 13 - v * 4.4) * 1.4
        let y = round(bottom - 3 + ripple - 2.5 * v - (airborne ? 1 : 0))
        let r = i < 2 || i == 12 ? 1.0 : 2.0
        block(-6 - Double(i), y - r, 1, 2 * r + 1, i > 8 ? tip : body)
        if i < 9 { spot(-6 - Double(i), y + r, shadow) }
      }
    } else if tail != .wrap {
      // Draw the cream hook over a solid, shaded root.
      block(-15, bottom - 5, 12, 4, shadow)
      block(-14, bottom - 6, 11, 4, body)
      block(-16, bottom - 10 + curl, 5, 6 - curl, body)
      block(-15, bottom - 13 + curl, 7, 1, body)
      block(-16, bottom - 12 + curl, 9, 2, body)
      block(-16, bottom - 10 + curl, 4, 3, body)
      block(-13, bottom - 12 + curl, 3, 1, light)
      block(-11, bottom - 11 + curl, 4, 2, tip)
      block(-10, bottom - 9 + curl, 3, 1, tip)
      block(-15, bottom - 4, 3, 2, shadow)
      block(-14, bottom - 3, 4, 2, shadow)
    }

    if run {
      let stride = [6.0, 4, 1, -6, -4, -1][step]
      for i in [-1.0, 1] {
        let paw = i * stride
        block(paw - 1, -2 - bob, 3, 2, i < 0 ? body : shadow)
      }
    } else if airborne {
      block(-6, bottom, 3, 2, shadow)
      block(3, bottom, 4, 2, body)
    } else if eyes != .sleep {
      for side in [-5.0, 2] {
        block(side, bottom - 1, 3, 1 - bottom, shadow)
        block(side, -1, 4, 1, body)
      }
    }
    block(-half + 2, top, 2 * half - 3, height + 1, body)
    block(-half + 1, top + 1, 2 * half - 1, height - 1, body)
    block(-half, top + 3, 2 * half + 1, max(1, height - 5), body)
    block(-half + 2, bottom, 2 * half - 3, 1, shadow)
    for side in [-1, 1] {
      if flat {
        block(side < 0 ? -half - 1 : half - 3, top, 4, 2, body)
        spot(Double(side) * half, top + 1, light)
      } else {
        let offset = ears == 3 || ears == (side < 0 ? 1 : 2) ? 1.0 : 0
        let u = side < 0 ? -half + 1 : half - 4
        block(u, top - 2 - offset, 4, 4 + offset, body)
        block(u + 1, top - 3 - offset, 2, 1, body)
        block(u + 1, top - 1 - offset, 2, 1 + offset, light)
      }
    }

    let look = round(gaze) + (run ? 1 : 0)
    let eyeY = top + round(height * 0.38)
    for side in [-4.0, 3] {
      let u = side + look
      switch eyes {
      case .shut, .sleep: block(u, eyeY + 1, 2, 1, ink)
      case .wink where side > 0: block(u, eyeY + 1, 2, 1, ink)
      case .smile:
        block(u, eyeY, 2, 1, ink)
        spot(u - 1, eyeY + 1, ink)
        spot(u + 2, eyeY + 1, ink)
      case .wide:
        block(u, eyeY - 1, 2, 3, ink)
        spot(u, eyeY - 1, cream)
      default: block(u, eyeY, 2, 2, ink)
      }
    }
    if height >= 7 {
      block(look - 2, eyeY + 2, 5, 2, tip)
      block(look - 1, eyeY + 3, 3, 1, tip)
      spot(look, eyeY + 2, ink)
    }
    if eyes == .smile || eyes == .wink {
      block(look - 5, eyeY + 2, 2, 1, 0xdc4432)
      block(look + 4, eyeY + 2, 2, 1, 0xdc4432)
    }
    if paws == .wave || paws == .up || airborne {
      for i in [-1.0, 1] where paws != .wave || i > 0 {
        let wave = paws == .wave ? round(sin(time * 19)) : 0
        let y = bottom - (airborne ? 4 : 6) - wave
        block(i * (half - 1), bottom - 3, 2, 2, body)
        block(i * half, min(y + 1, bottom - 3), 2, max(2, bottom - 2 - y), body)
        block(i * (half + 1), y, 2, 2, light)
      }
    } else if paws == .reach || paws == .type {
      for i in 0...1 {
        let y = bottom - 2 - Double(i) - (paws == .type && Int(time * 12) % 2 == i ? 2 : 0)
        block(6, y, 3 + Double(i), 2, i == 0 ? shadow : light)
        block(8 + Double(i), y, 2, 2, tip)
      }
    } else if !run && eyes != .sleep && height > 7 {
      block(-5, bottom - 2, 2, 2, light)
      block(4, bottom - 2, 2, 2, light)
    }
    if tail == .wrap {
      block(-11, bottom - 7, 5, 2, body)
      block(-13, bottom - 6, 6, 3, body)
      block(-14, bottom - 5, 4, 4, body)
      block(-14, bottom - 3, 6, 2, body)
      block(-12, bottom - 2, 12, 3, shadow)
      block(-13, bottom - 2, 11, 2, body)
      block(-2, bottom - 2, 4, 2, tip)
      block(-3, bottom - 1, 5, 1, tip)
    }
    switch holding {
    case .none: return
    case .letter, .opened: letter(px, py - 4, open: holding == .opened)
    case .diamond: diamond(px, py - 4)
    case .acorn: acorn(px, py - 4)
    }
    for i in [-1.0, 1] {
      block(i * 4 - 1, -5, 3, 2, light)
      spot(i * 4, -5, tip)
    }
  }

  func letter(_ x: Double, _ y: Double, open: Bool = false) {
    rect(x - 5, y - 3, 11, 7, 0x188b85)
    rect(x - 5, y - 3, 11, 6, mint)
    if open {
      rect(x - 4, y - 3, 9, 5, cream)
      rect(x - 3, y - 3, 6, 1, 0x659da3)
      rect(x - 3, y - 1, 4, 1, 0x659da3)
    } else {
      rect(x - 4, y - 3, 9, 1, cream)
      line(x - 4, y - 2, x, y, cream)
      line(x, y, x + 4, y - 2, cream)
    }
  }

  func diamond(_ x: Double, _ y: Double) {
    for i in -4...4 {
      let r = Double(4 - abs(i))
      rect(x - r, y + Double(i), 2 * r + 1, 1, 0x763321)
    }
    for i in -3...3 {
      let r = Double(3 - abs(i))
      rect(x - r, y + Double(i), 2 * r + 1, 1, i > 1 ? 0xd6782d : gold)
    }
    dot(x - 1, y - 1, cream)
    dot(x - 2, y, cream)
  }
}
extension CompanionArtwork {
  func resting(_ pose: Pose, x: Double, facing: Double = 1, gaze: Double = 0) {
    let y = floorY(x)
    switch pose {
    case .idle:
      character(x, facing: facing, gaze: gaze, ears: 2)
    case .waiting:
      character(x, facing: facing, gaze: gaze, ears: 3, holding: .diamond)
    case .finished:
      character(x, facing: facing, gaze: gaze, holding: .letter)
    case .working:
      character(x, facing: facing, gaze: gaze, ears: 2, paws: .reach)
      laptop(x + 17 * facing, y, facing: facing)
    case .sleeping:
      character(x, facing: facing, crouch: 4, eyes: .sleep, tail: .wrap)
      let u = x + 11 * facing
      rect(u - 2, y - 14, 5, 1, metal)
      line(u + 2, y - 14, u - 2, y - 10, metal)
      rect(u - 2, y - 10, 5, 1, metal)
    case .low:
      character(x, facing: facing, crouch: 2, gaze: gaze, paws: .reach)
      battery(x + 16 * facing, y - 5, facing: facing)
    }
  }

  func laptop(_ x: Double, _ y: Double, facing: Double, lines: Int = 3) {
    rect(x - (facing > 0 ? 12 : 6), y - 2, 19, 2, metal)
    rect(x - 5, y - 11, 13, 10, metal)
    rect(x - 4, y - 10, 11, 8, ink)
    for i in 0..<lines {
      rect(x - 3, y - 9 + Double(i * 2), [6, 8, 4, 7][i], 1, i % 2 == 0 ? gold : mint)
    }
  }

  func battery(_ x: Double, _ y: Double, facing: Double) {
    rect(x - 6, y - 3, 12, 7, metal)
    rect(x + (facing > 0 ? 6 : -8), y - 1, 2, 3, metal)
    rect(x - 5, y - 2, 10, 5, ink)
    rect(x + (facing > 0 ? -4 : 2), y - 1, 2, 3, gold)
  }
}
