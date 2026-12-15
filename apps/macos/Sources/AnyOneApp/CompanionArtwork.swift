import AppKit
import QuartzCore

/// Static, independently drawable parts of the companion. Coordinates are
/// in a 128 pt design square with the origin at its top left.
@MainActor
final class CompanionArtwork {
  enum Pose: String, CaseIterable {
    case idle = "待机"
    case working = "工作中"
    case waiting = "等你处理"
    case finished = "完成"
    case sleeping = "打盹"
    case low = "额度偏低"
  }

  let root = CALayer()
  private let figure = CALayer()
  private let pose: Pose
  private let dark: Bool
  private let small: Bool
  private static let canvas = CGRect(x: 0, y: 0, width: 128, height: 128)

  init(_ pose: Pose, dark: Bool, size: CGFloat) {
    self.pose = pose
    self.dark = dark
    small = size <= 32
    root.bounds = Self.canvas
    figure.frame = root.bounds
    figure.name = "figure"

    let color: UInt32 = dark ? 0x7794ff : 0x4252a8
    let ground = gradient(
      "ground", ellipse(62, 115, 84, 12), [color, color],
      start: CGPoint(x: 0.5, y: 0.5), end: CGPoint(x: 1, y: 1),
      in: root, radial: true, fade: true)
    ground.opacity = pose == .finished ? 0.24 : 0.32
    root.addSublayer(figure)
    switch pose {
    case .finished:
      figure.setAffineTransform(CGAffineTransform(scaleX: 0.89, y: 0.89))
      figure.position = CGPoint(x: 62, y: 57)
    case .sleeping:
      figure.setAffineTransform(CGAffineTransform(scaleX: 0.98, y: 0.82))
      figure.position = CGPoint(x: 64, y: 73)
    default: break
    }
    drawBody()
    drawFace()
    switch pose {
    case .idle: break
    case .working: drawWorkRing()
    case .waiting: drawSign()
    case .finished: drawCelebration()
    case .sleeping: drawSleep()
    case .low: drawDrop()
    }
  }

  private func ellipse(_ x: CGFloat, _ y: CGFloat, _ width: CGFloat, _ height: CGFloat) -> CGPath {
    CGPath(
      ellipseIn: CGRect(x: x - width / 2, y: y - height / 2, width: width, height: height),
      transform: nil)
  }

  @discardableResult
  private func shape(
    _ name: String, _ path: CGPath, _ color: UInt32, width: CGFloat = 0, in parent: CALayer
  ) -> CAShapeLayer {
    let layer = CAShapeLayer()
    layer.name = name
    layer.frame = parent.bounds
    layer.contentsScale = 2
    layer.path = path
    let tint = Theme.solid(color).cgColor
    layer.fillColor = width == 0 ? tint : nil
    if width > 0 {
      layer.strokeColor = tint
      layer.lineCap = .round
      layer.lineJoin = .round
      layer.lineWidth = width
    }
    parent.addSublayer(layer)
    return layer
  }

  @discardableResult
  private func gradient(
    _ name: String, _ path: CGPath, _ colors: [UInt32], start: CGPoint, end: CGPoint,
    in parent: CALayer, radial: Bool = false, fade: Bool = false
  ) -> CAGradientLayer {
    let bounds = path.boundingBoxOfPath
    let layer = CAGradientLayer()
    layer.name = name
    layer.frame = bounds
    layer.contentsScale = 2
    layer.colors = colors.enumerated().map { index, rgb in
      Theme.solid(rgb).withAlphaComponent(fade && index == colors.count - 1 ? 0 : 1).cgColor
    }
    layer.startPoint = start
    layer.endPoint = end
    layer.type = radial ? .radial : .axial
    let mask = CAShapeLayer()
    mask.frame = layer.bounds
    mask.contentsScale = 2
    var local = CGAffineTransform(translationX: -bounds.minX, y: -bounds.minY)
    mask.path = path.copy(using: &local)
    layer.mask = mask
    parent.addSublayer(layer)
    return layer
  }

  private func glow(_ layer: CALayer, tint: UInt32, radius: CGFloat, opacity: Float) {
    layer.shadowColor = Theme.solid(tint).cgColor
    layer.shadowOpacity = opacity
    layer.shadowRadius = radius
    layer.shadowOffset = .zero
  }

  private func drawBody() {
    // The loop and the rising stroke meet under the face, leaving a notch
    // above the upturned tip of the handwritten a.
    let loop = CGMutablePath()
    loop.move(to: CGPoint(x: 87, y: 22))
    loop.addCurve(
      to: CGPoint(x: 16, y: 54), control1: CGPoint(x: 64, y: 12), control2: CGPoint(x: 32, y: 30))
    loop.addCurve(
      to: CGPoint(x: 23, y: 112), control1: CGPoint(x: -1, y: 80), control2: CGPoint(x: 2, y: 107))
    loop.addCurve(
      to: CGPoint(x: 78, y: 88), control1: CGPoint(x: 39, y: 116), control2: CGPoint(x: 60, y: 110))
    loop.addCurve(
      to: CGPoint(x: 87, y: 22), control1: CGPoint(x: 89, y: 72), control2: CGPoint(x: 104, y: 33))
    loop.closeSubpath()
    let sleep = pose == .sleeping
    gradient(
      "loop", loop,
      sleep
        ? [0x22cee7, 0x197fd9, 0x2444bb, 0x202193]
        : [0x4bfaff, 0x00b9ff, 0x226bff, 0x3036fa, 0x5a4dff],
      start: CGPoint(x: 0.28, y: 0.03), end: CGPoint(x: 0.62, y: 1.02), in: figure)
    gradient(
      "bounce", loop, [0xa1b2ff, 0x637bff],
      start: CGPoint(x: 0.08, y: 0.86), end: CGPoint(x: 0.55, y: 1.26),
      in: figure, radial: true, fade: true
    ).opacity = sleep ? 0.24 : 0.54
    let crest = CGMutablePath()
    crest.move(to: CGPoint(x: 10, y: 70))
    crest.addCurve(
      to: CGPoint(x: 85, y: 23), control1: CGPoint(x: 17, y: 43), control2: CGPoint(x: 55, y: 11))
    crest.addCurve(
      to: CGPoint(x: 10, y: 70), control1: CGPoint(x: 59, y: 16), control2: CGPoint(x: 27, y: 40))
    shape("rim", crest, 0xc4ffff, in: figure).opacity = sleep ? 0.12 : 0.32

    let tail = CGMutablePath()
    tail.move(to: CGPoint(x: 86, y: 20))
    tail.addCurve(
      to: CGPoint(x: 104, y: 17), control1: CGPoint(x: 90, y: 10), control2: CGPoint(x: 100, y: 9))
    tail.addCurve(
      to: CGPoint(x: 97, y: 69), control1: CGPoint(x: 111, y: 29), control2: CGPoint(x: 99, y: 52))
    tail.addCurve(
      to: CGPoint(x: 111, y: 73), control1: CGPoint(x: 95, y: 81), control2: CGPoint(x: 101, y: 81))
    tail.addCurve(
      to: CGPoint(x: 121, y: 83), control1: CGPoint(x: 119, y: 66), control2: CGPoint(x: 124, y: 72)
    )
    tail.addCurve(
      to: CGPoint(x: 81, y: 111), control1: CGPoint(x: 117, y: 101),
      control2: CGPoint(x: 97, y: 115))
    tail.addCurve(
      to: CGPoint(x: 72, y: 59), control1: CGPoint(x: 65, y: 108), control2: CGPoint(x: 66, y: 89))
    tail.addCurve(
      to: CGPoint(x: 86, y: 20), control1: CGPoint(x: 76, y: 42), control2: CGPoint(x: 80, y: 30))
    tail.closeSubpath()
    let rise = gradient(
      "tail", tail,
      sleep
        ? [0x39a0e9, 0x234bc5, 0x26299d, 0x5245bd]
        : [0x7edcff, 0x3672ff, 0x2446fe, 0x4133fa, 0x7748fd, 0xcb98ff],
      start: CGPoint(x: 0.32, y: 0.02), end: CGPoint(x: 0.99, y: 0.86), in: figure)
    if !sleep { rise.locations = [0, 0.14, 0.40, 0.6, 0.80, 1] }
    gradient(
      "reflected light", tail, [0xe1bfff, 0xb793ff],
      start: CGPoint(x: 0.94, y: 0.64), end: CGPoint(x: 1.63, y: 1.01),
      in: figure, radial: true, fade: true
    ).opacity = sleep ? 0.22 : 0.77
    let lip = CGMutablePath()
    lip.move(to: CGPoint(x: 96, y: 71))
    lip.addCurve(
      to: CGPoint(x: 121, y: 76), control1: CGPoint(x: 97, y: 95), control2: CGPoint(x: 115, y: 56))
    lip.addCurve(
      to: CGPoint(x: 96, y: 71), control1: CGPoint(x: 113, y: 62), control2: CGPoint(x: 99, y: 98))
    shape("tail gleam", lip, 0xeae0ff, in: figure).opacity = 0.28
  }

  private func drawFace() {
    let face = CALayer()
    face.name = "face"
    face.frame = figure.bounds
    if pose == .waiting { face.position.y -= 6 }
    if small { face.setAffineTransform(CGAffineTransform(scaleX: 1.06, y: 1.06)) }
    figure.addSublayer(face)
    let pane = CGMutablePath()
    pane.move(to: CGPoint(x: 29, y: 76))
    pane.addCurve(
      to: CGPoint(x: 60, y: 39), control1: CGPoint(x: 21, y: 62), control2: CGPoint(x: 42, y: 40))
    pane.addCurve(
      to: CGPoint(x: 73, y: 62), control1: CGPoint(x: 76, y: 36), control2: CGPoint(x: 79, y: 49))
    pane.addCurve(
      to: CGPoint(x: 29, y: 76), control1: CGPoint(x: 66, y: 81), control2: CGPoint(x: 37, y: 89))
    pane.closeSubpath()
    let socket = shape("face inset", pane, 0x102b9c, in: face)
    socket.position.y -= 1
    glow(socket, tint: 0x1828a1, radius: 3, opacity: 0.72)
    gradient(
      "face window", pane,
      pose == .sleeping ? [0xf5f8ff, 0xe0e8ff, 0xaebdf0] : [0xffffff, 0xf1f7ff, 0xc3d2ff],
      start: CGPoint(x: 0.48, y: 0.45), end: CGPoint(x: 1.05, y: 1.06), in: face, radial: true)
    let ink: UInt32 = 0x15244e
    let weight: CGFloat = small ? 4.8 : 3.4
    for (index, x) in [CGFloat(43), 61].enumerated() {
      let eye = CGMutablePath()
      let label = index == 0 ? "left eye" : "right eye"
      switch pose {
      case .finished, .sleeping:
        let awake = pose == .finished
        eye.move(to: CGPoint(x: x - 5, y: 60))
        eye.addQuadCurve(to: CGPoint(x: x + 5, y: 60), control: CGPoint(x: x, y: awake ? 50 : 69))
        shape(label, eye, ink, width: weight, in: face)
      default:
        let y: CGFloat = pose == .working || pose == .low ? 61 : 59
        let height: CGFloat = pose == .working ? 9 : 14
        let width: CGFloat = small ? 8 : 6.6
        let pupil = CGPath(
          roundedRect: CGRect(x: x - width / 2, y: y - height / 2, width: width, height: height),
          cornerWidth: width / 2, cornerHeight: width / 2, transform: nil)
        gradient(
          label, pupil, [0x2d407a, ink, 0x1a2f6b], start: .zero, end: CGPoint(x: 0.55, y: 1),
          in: face)
        if !small {
          shape("catchlight", ellipse(x - 0.8, y - height / 2 + 2.8, 2.1, 2.1), 0x94beff, in: face)
            .opacity = 0.78
        }
        if pose == .working || pose == .low {
          let sign: CGFloat = index == 0 ? 1 : -1
          let inner: CGFloat = pose == .working ? 58 : 49
          eye.move(to: CGPoint(x: x - 5 * sign, y: pose == .working ? 53 : 51))
          eye.addQuadCurve(
            to: CGPoint(x: x + 4 * sign, y: inner),
            control: CGPoint(x: x, y: pose == .working ? 56 : 52))
          shape("brow", eye, ink, width: weight, in: face)
        }
      }
    }
    let mouth = CGMutablePath()
    if pose == .finished {
      mouth.move(to: CGPoint(x: 47, y: 66))
      mouth.addLine(to: CGPoint(x: 58, y: 66))
      mouth.addCurve(
        to: CGPoint(x: 47, y: 66), control1: CGPoint(x: 58, y: 76), control2: CGPoint(x: 47, y: 76))
      shape("smile", mouth, 0x35377e, in: face)
      shape("tongue", ellipse(52.5, 71.6, 6, 2.5), 0xaa93ff, in: face)
    } else {
      let sad = pose == .low
      mouth.move(to: CGPoint(x: 49, y: sad ? 72 : 69))
      mouth.addQuadCurve(
        to: CGPoint(x: 55, y: sad ? 72 : 69),
        control: CGPoint(x: 52, y: sad ? 67 : pose == .sleeping ? 69 : 72))
      shape("mouth", mouth, ink, width: small ? 2.7 : 2.2, in: face)
    }
  }

  private func hand(_ centerX: CGFloat, _ centerY: CGFloat) {
    let path = ellipse(centerX, centerY, 20, 21)
    let shadow = shape("hand shade", path, 0x15245d, in: figure)
    shadow.position.y += 1.3
    shadow.opacity = 0.38
    glow(shadow, tint: 0x121a62, radius: 2, opacity: 0.55)
    gradient(
      "hand", path, [0xffffff, 0xf3f8ff, 0xb4c2ff],
      start: CGPoint(x: 0.33, y: 0.2), end: CGPoint(x: 1.08, y: 1.05), in: figure, radial: true)
  }

  private func drawWorkRing() {
    hand(26, 95)
    hand(79, 95)
    let path = ellipse(52, 106, 72, 13)
    let halo = shape(
      "work ring", path, dark ? 0x61ffff : 0x009bb7, width: small ? 5.8 : 4, in: figure)
    glow(halo, tint: 0x0cf4ff, radius: 4, opacity: dark ? 0.92 : 0.4)
    shape("work glint", path, 0xe6ffff, width: small ? 1 : 1.6, in: figure)
  }

  private func drawSign() {
    let card = CGPath(
      roundedRect: CGRect(x: 27, y: 76, width: 59, height: 37), cornerWidth: 8, cornerHeight: 8,
      transform: nil)
    let shadow = shape("sign shade", card, 0x49236e, in: figure)
    shadow.position.y += 1.4
    glow(shadow, tint: 0x322974, radius: 3, opacity: 0.6)
    gradient(
      "amber sign", card, [0xffdb87, 0xffbc4f, 0xf29226], start: CGPoint(x: 0.4, y: 0),
      end: CGPoint(x: 0.6, y: 1.0), in: figure)
    shape("rim", card, 0xffe5a6, width: 1.25, in: figure)
    let mark = CGMutablePath()
    mark.move(to: CGPoint(x: 58, y: 84))
    mark.addLine(to: CGPoint(x: 56.5, y: 96))
    shape("attention", mark, 0x201737, width: small ? 7.5 : 6.5, in: figure)
    shape("point", ellipse(56, 105, 6.8, 6.8), 0x201737, in: figure)
    hand(27, 96)
    hand(85, 96)
  }

  private func drawCelebration() {
    hand(10, 82)
    hand(110, 67)
    let mint: UInt32 = dark ? 0x85ffe0 : 0x00866d
    for (x, y, r) in [(CGFloat(27), CGFloat(26), CGFloat(10)), (12, 42, 5.5)] {
      let star = CGMutablePath()
      star.move(to: CGPoint(x: x, y: y - r))
      for (dx, dy) in [(r, CGFloat(0)), (0, r), (-r, 0), (0, -r)] {
        star.addQuadCurve(to: CGPoint(x: x + dx, y: y + dy), control: CGPoint(x: x, y: y))
      }
      let sparkle = shape("sparkle", star, mint, in: root)
      if dark { glow(sparkle, tint: mint, radius: 3, opacity: 0.42) }
    }
    let check = CGMutablePath()
    check.move(to: CGPoint(x: 103, y: 16))
    check.addLine(to: CGPoint(x: 110, y: 23))
    check.addLine(to: CGPoint(x: 121, y: 9))
    let tick = shape("check", check, mint, width: small ? 6.5 : 5, in: root)
    if dark { glow(tick, tint: mint, radius: 4, opacity: 0.4) }
  }

  private func drawSleep() {
    for (x, y, w) in [(CGFloat(86), CGFloat(19), CGFloat(9)), (103, 9, 12)] {
      let z = CGMutablePath()
      z.move(to: CGPoint(x: x, y: y))
      z.addLine(to: CGPoint(x: x + w, y: y))
      z.addLine(to: CGPoint(x: x, y: y + w))
      z.addLine(to: CGPoint(x: x + w, y: y + w))
      shape("sleep", z, dark ? 0xb4c0eb : 0x515f90, width: small ? 4.5 : 3.6, in: root)
    }
  }

  private func drawDrop() {
    let drop = CGMutablePath()
    drop.move(to: CGPoint(x: 89, y: 33))
    drop.addCurve(
      to: CGPoint(x: 95, y: 46), control1: CGPoint(x: 90, y: 37), control2: CGPoint(x: 95, y: 41))
    drop.addCurve(
      to: CGPoint(x: 83, y: 46), control1: CGPoint(x: 95, y: 55), control2: CGPoint(x: 83, y: 55))
    drop.addCurve(
      to: CGPoint(x: 89, y: 33), control1: CGPoint(x: 83, y: 41), control2: CGPoint(x: 88, y: 37))
    gradient(
      "drop", drop, [0xffffff, 0x91ffff, 0x14c6ff], start: .zero, end: CGPoint(x: 0.6, y: 1),
      in: figure)
  }
}
