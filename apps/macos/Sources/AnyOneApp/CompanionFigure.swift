import AppKit
import QuartzCore
import SwiftUI

enum CompanionMood: Equatable {
  case resting, working, waiting, finished

  var tint: UInt32 {
    switch self {
    case .resting: 0x98baff
    case .working: 0x5fe4ff
    case .waiting: 0xffc06a
    case .finished: 0x75efc9
    }
  }
}

/// An 80-point articulated figure. The visor, shell, hands and shoes move
/// independently. At rest there is no animation or display callback.
@MainActor
final class CompanionFigure {
  let root = CALayer()
  private let head = CALayer()
  private let hand = CALayer()
  private let shoes = [CALayer(), CALayer()]
  private let eyes = CAShapeLayer()
  private let pointer = CAShapeLayer()
  private let beacon = CAGradientLayer()
  private(set) var mood: CompanionMood?

  private static func color(_ rgb: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    NSColor(
      srgbRed: CGFloat(rgb >> 16 & 255) / 255, green: CGFloat(rgb >> 8 & 255) / 255,
      blue: CGFloat(rgb & 255) / 255, alpha: alpha
    ).cgColor
  }

  @discardableResult
  private static func shape(
    in parent: CALayer, _ rect: CGRect, _ radius: CGFloat, _ colors: [UInt32],
    rim: CGColor? = nil, vertical: Bool = false
  ) -> CAGradientLayer {
    let part = CAGradientLayer()
    part.frame = rect
    part.cornerRadius = radius
    part.cornerCurve = .continuous
    part.colors = colors.map { color($0) }
    part.startPoint = CGPoint(x: vertical ? 0.5 : 0.25, y: 0)
    part.endPoint = CGPoint(x: vertical ? 0.5 : 0.78, y: 1)
    if let rim {
      part.borderColor = rim
      part.borderWidth = 0.9
    }
    parent.addSublayer(part)
    return part
  }

  @discardableResult
  private static func stroke(
    _ path: CGPath, in parent: CALayer, color: CGColor, width: CGFloat
  ) -> CAShapeLayer {
    let line = CAShapeLayer()
    line.frame = parent.bounds
    line.path = path
    line.fillColor = nil
    line.strokeColor = color
    line.lineWidth = width
    line.lineCap = .round
    line.lineJoin = .round
    parent.addSublayer(line)
    return line
  }

  init() {
    let pearl: [UInt32] = [0xffffff, 0xeaf4ff, 0xaebbe2, 0x8195c7]
    let enamel: [UInt32] = [0xb9e9ff, 0x489fff, 0x5553dc]
    let rim = Self.color(0xffffff, 0.64)
    root.bounds = CGRect(x: 0, y: 0, width: 80, height: 80)
    let shadow = Self.shape(
      in: root, CGRect(x: 17, y: 73, width: 46, height: 5), 2.5, [0x090d28, 0x101633])
    shadow.opacity = 0.55
    shadow.shadowColor = Self.color(0x02071f)
    shadow.shadowRadius = 4
    shadow.shadowOpacity = 1
    shadow.shadowOffset = .zero

    for (i, shoe) in shoes.enumerated() {
      shoe.frame = CGRect(x: i == 0 ? 22 : 42, y: 65, width: 17, height: 10)
      root.addSublayer(shoe)
      Self.shape(in: shoe, shoe.bounds, 4.8, [0x758cb9, 0x475181])
      Self.shape(in: shoe, CGRect(x: 0, y: 0, width: 17, height: 8), 4, pearl)
    }
    let arm = Self.shape(in: root, CGRect(x: 14, y: 52, width: 11, height: 15), 5.5, pearl)
    arm.setAffineTransform(CGAffineTransform(rotationAngle: 0.36))
    Self.shape(in: root, CGRect(x: 23, y: 46, width: 34, height: 24), 11, pearl, rim: rim)
    Self.shape(in: root, CGRect(x: 26, y: 50, width: 28, height: 7), 3.5, [0x323f67, 0x8497cb])
    // The small loop on the breastplate echoes the app mark.
    let loop = CGMutablePath()
    loop.move(to: CGPoint(x: 43, y: 59))
    loop.addCurve(
      to: CGPoint(x: 36, y: 65), control1: CGPoint(x: 40, y: 57), control2: CGPoint(x: 32, y: 65))
    loop.addCurve(
      to: CGPoint(x: 43, y: 59), control1: CGPoint(x: 39, y: 65), control2: CGPoint(x: 41, y: 61))
    loop.addQuadCurve(to: CGPoint(x: 46, y: 64), control: CGPoint(x: 39, y: 69))
    Self.stroke(loop, in: root, color: Self.color(0x3b5cda), width: 2.7)

    head.frame = root.bounds
    root.addSublayer(head)
    let antenna = Self.shape(in: head, CGRect(x: 42, y: 6, width: 3.5, height: 14), 1.7, enamel)
    antenna.setAffineTransform(CGAffineTransform(rotationAngle: 0.36))
    beacon.frame = CGRect(x: 41.5, y: 1, width: 10, height: 10)
    beacon.cornerRadius = 5
    beacon.shadowRadius = 5
    beacon.shadowOpacity = 0.65
    beacon.shadowOffset = .zero
    head.addSublayer(beacon)
    for x in [4.0, 64.0] {
      Self.shape(in: head, CGRect(x: x, y: 27, width: 12, height: 19), 6, enamel)
    }
    let shell = Self.shape(
      in: head, CGRect(x: 9, y: 13, width: 62, height: 43), 18,
      [0xffffff, 0xf5faff, 0xc3d7fa, 0x889fd2], rim: rim)
    shell.shadowColor = Self.color(0x152240)
    shell.shadowOffset = CGSize(width: 0, height: 2)
    shell.shadowOpacity = 0.43
    shell.shadowRadius = 2
    Self.shape(
      in: head, CGRect(x: 15, y: 19, width: 51, height: 31), 14,
      [0x5b6fa0, 0x7c90b5, 0xf6fbff], vertical: true)
    let visor = Self.shape(
      in: head, CGRect(x: 16.2, y: 20.4, width: 48.6, height: 27.8), 13,
      [0x141c39, 0x152451, 0x254275], rim: Self.color(0x071936, 0.7), vertical: true)
    let gleam = CGMutablePath()
    gleam.move(to: CGPoint(x: 5, y: 10))
    gleam.addQuadCurve(to: CGPoint(x: 18, y: 3), control: CGPoint(x: 7, y: 3))
    Self.stroke(gleam, in: visor, color: Self.color(0xcdeeff, 0.23), width: 1.3)
    eyes.frame = head.bounds
    eyes.fillColor = nil
    eyes.lineCap = .round
    eyes.shadowOpacity = 0.68
    eyes.shadowOffset = .zero
    eyes.shadowRadius = 3.5
    head.addSublayer(eyes)

    hand.bounds = CGRect(x: 0, y: 0, width: 21, height: 14)
    hand.anchorPoint = CGPoint(x: 0.2, y: 0.5)
    hand.position = CGPoint(x: 56, y: 57)
    root.addSublayer(hand)
    Self.shape(in: hand, CGRect(x: 0, y: 4, width: 15, height: 7), 3.5, enamel)
    Self.shape(in: hand, CGRect(x: 7, y: 0, width: 14, height: 13), 6.5, pearl, rim: rim)
    hand.setAffineTransform(CGAffineTransform(rotationAngle: 0.97))

    // Offset the signal just beyond the fingertip, clear of the row's title.
    let tip = CGMutablePath()
    tip.move(to: CGPoint(x: 78, y: 35))
    tip.addLine(to: CGPoint(x: 86, y: 42))
    tip.addLine(to: CGPoint(x: 78, y: 49))
    pointer.frame = root.bounds
    pointer.path = tip
    pointer.lineCap = .round
    pointer.lineJoin = .round
    pointer.lineWidth = 4.5
    pointer.fillColor = nil
    pointer.shadowRadius = 5
    pointer.shadowOpacity = 1
    pointer.shadowOffset = .zero
    root.addSublayer(pointer)
  }

  func update(_ mood: CompanionMood, pointing: Bool = false) {
    self.mood = mood
    let tint = Self.color(mood.tint)
    beacon.colors = [Self.color(0xf5ffff), tint, Self.color(0x5261d7)]
    beacon.shadowColor = tint
    pointer.opacity = pointing ? 1 : 0
    pointer.strokeColor = tint
    pointer.shadowColor = tint
    eyes.strokeColor = tint
    eyes.shadowColor = tint
    eyes.lineWidth = mood == .finished ? 3.7 : 5
    let path = CGMutablePath()
    for x in [32.0, 50.0] {
      if mood == .finished {
        path.move(to: CGPoint(x: x - 4, y: 37))
        path.addQuadCurve(to: CGPoint(x: x + 4, y: 37), control: CGPoint(x: x, y: 29))
      } else {
        let y: CGFloat = mood == .waiting ? 30 : 32
        path.move(to: CGPoint(x: x, y: y))
        path.addLine(to: CGPoint(x: x, y: 39))
      }
    }
    eyes.path = path
    head.setAffineTransform(CGAffineTransform(rotationAngle: mood == .waiting ? -0.095 : 0.02))
    hand.setAffineTransform(CGAffineTransform(rotationAngle: pointing ? -0.64 : 0.97))
  }
}

@MainActor
final class CompanionView: NSView {
  let figure = CompanionFigure()
  private let mark = NSImageView()
  var away = false {
    didSet {
      figure.root.isHidden = away
      mark.isHidden = !away
    }
  }
  override var isFlipped: Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }
  override init(frame: NSRect) {
    super.init(frame: frame)
    wantsLayer = true
    setAccessibilityElement(false)
    layer?.addSublayer(figure.root)
    mark.image = Bundle.module.image(forResource: "AnyOneMark")
    mark.imageScaling = .scaleProportionallyUpOrDown
    mark.isHidden = true
    mark.setAccessibilityElement(false)
    addSubview(mark)
  }
  required init?(coder: NSCoder) { nil }

  override func layout() {
    super.layout()
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    let side = min(28, bounds.width, bounds.height)
    mark.frame = CGRect(
      x: bounds.midX - side / 2, y: bounds.midY - side / 2, width: side, height: side)
    let scale = min(bounds.width, bounds.height) / 80
    figure.root.position = CGPoint(x: bounds.midX, y: bounds.midY)
    figure.root.setAffineTransform(CGAffineTransform(scaleX: scale, y: scale))
    CATransaction.commit()
  }

  func display(_ mood: CompanionMood, pointing: Bool = false) {
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    figure.update(mood, pointing: pointing)
    CATransaction.commit()
  }
}

extension CompanionFigure {
  static let duration = 2.1

  func greet() {
    let wave = CAKeyframeAnimation(keyPath: "transform.rotation.z")
    wave.values = [0.97, -0.92, -0.33, -0.98, -0.45, 0.97]
    wave.duration = 0.84
    hand.add(wave, forKey: "wave")
  }

  /// Animate just the small rigid parts. The figure is back at its model
  /// position when the movement ends, even if the last frame is skipped.
  func run(from origin: CGPoint, via bend: CGPoint, to target: CGPoint) {
    animate(pointer, "opacity", [0, 0, 1, 0.62, 1, 0, 0], [0, 0.29, 0.35, 0.47, 0.55, 0.68, 1])
    let near = CGPoint(x: target.x - 2, y: target.y - 3)
    let positions = [origin, bend, target, near, target, target, bend, origin]
    let times: [NSNumber] = [0, 0.14, 0.30, 0.34, 0.40, 0.68, 0.86, 1]
    animate(root, "position", positions.map(NSValue.init(point:)), times)
    animate(root, "transform.scale", [0.575, 0.43, 0.39, 0.43, 0.41, 0.41, 0.43, 0.575], times)
    animate(head, "transform.rotation.z", [0, 0.16, -0.14, -0.24, -0.08, -0.10, 0.12, 0], times)
    animate(hand, "transform.rotation.z", [1.1, 0.6, -0.3, -0.84, -0.60, -0.64, 1.0, 0.97], times)
    animate(hand, "transform.scale.x", [1, 1, 1, 1.35, 1.14, 1.14, 1, 1], times)
    for (index, shoe) in shoes.enumerated() {
      let step: CGFloat = index == 0 ? -4 : 4
      animate(
        shoe, "transform.translation.y",
        [0, step, -step, step, -step, 0, 0, -step, step, -step, step, 0],
        [0, 0.06, 0.12, 0.18, 0.24, 0.3, 0.68, 0.75, 0.81, 0.87, 0.93, 1])
    }
  }

  private func animate(
    _ layer: CALayer, _ key: String, _ values: [Any], _ times: [NSNumber]
  ) {
    let animation = CAKeyframeAnimation(keyPath: key)
    animation.values = values
    animation.keyTimes = times
    animation.timingFunctions = Array(
      repeating: CAMediaTimingFunction(name: .easeInEaseOut), count: values.count - 1)
    animation.duration = Self.duration
    layer.add(animation, forKey: key)
  }
}

struct CompanionBadge: NSViewRepresentable {
  let mood: CompanionMood
  let register: (CompanionView) -> Void

  func makeNSView(context: Context) -> CompanionView { CompanionView(frame: .zero) }

  func updateNSView(_ view: CompanionView, context: Context) {
    register(view)
    if view.figure.mood != mood { view.display(mood) }
  }
}
