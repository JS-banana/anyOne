import Foundation

/// User gestures are local to the stage. Distances in this input type are
/// points, including the threshold. Drawing only ever receives grid units.
struct CompanionPress {
  let start: CGPoint
  let body: Bool
  let offset: CGPoint
  private var last: CGPoint
  private var timestamp: TimeInterval
  private(set) var dragged = false
  private(set) var velocity = 0.0

  init(point: CGPoint, timestamp: TimeInterval, art: CompanionArtwork) {
    start = point
    last = point
    self.timestamp = timestamp
    offset = CGPoint(x: art.position.x - point.x, y: art.position.y - point.y)
    body = art.hitRect.contains(point)
  }

  mutating func move(to point: CGPoint, time: TimeInterval) {
    if hypot(point.x - start.x, point.y - start.y) > 4 { dragged = true }
    let dt = time - timestamp
    if dt > 0.1 {
      velocity = 0
    } else if dt > 0 && abs(point.x - last.x) > 0.2 {
      velocity = (point.x - last.x) / max(dt, 0.01)
    }
    last = point
    timestamp = time
  }

  func held(in art: CompanionArtwork) -> (x: Double, lift: Double, heading: Double) {
    let x = art.safeX((last.x + offset.x) / 2)
    let y = max(17, (last.y + offset.y) / 2)
    return (x, max(0, art.floorY(x) - y), last.x >= start.x ? 1 : -1)
  }
}

enum CompanionTouch: Equatable {
  case wave
  case pat(Int)
  case fetch(x: Double, y: Double)
  case carry(lift: Double, facing: Double)
  case drop(lift: Double, to: Double, facing: Double)

  var duration: Double {
    switch self {
    case .wave: 1.14
    case .pat: 1.48
    case .fetch: 2.04
    case .carry: 0
    case .drop: 1.36
    }
  }

  var landing: Double? {
    switch self {
    case .fetch(let x, _), .drop(_, let x, _): x
    default: nil
    }
  }
}

extension CompanionArtwork {
  var hitRect: CGRect {
    // Allow a little slop for the moving tail and the flattened sleeping pose.
    footprint.insetBy(dx: -3, dy: -max(2, (24 - footprint.height) / 2))
  }

  func safeX(_ value: Double) -> Double { min(width - 20, max(20, value)) }

  func react(_ touch: CompanionTouch, at t: Double, from: Double) {
    landscape(at: t)
    switch touch {
    case .wave, .pat:
      let pat: Int? = if case .pat(let i) = touch { i } else { nil }
      let u = phase(t, 0.15, 0.81)
      let height = pat == 2 ? min(7, ridge - 17) : 3.0
      character(
        from, lift: arc(u) * height, time: t, crouch: t < 0.15 ? 3 : 0, ears: 3,
        eyes: t < 0.87 ? (pat == 1 ? .wink : .smile) : .open,
        paws: t > 0.14 && t < 0.91 ? (pat == nil || pat == 1 ? .wave : .up) : .rest)
      if let pat {
        for i in 0..<(pat == 2 ? 3 : 1) {
          let k = Double(i)
          let b = phase(t, 0.14 + k * 0.12, 1.25 + k * 0.1)
          if b <= 0 || b >= 1 { continue }
          let x = from + (i == 2 ? -1 : 1) * (7 * sin(b * 4 + k) + 8)
          let y = max(3, floorY(from) - 16 - b * 11)
          if b > 0.79 { glint(x, y, berry) } else { heart(x, y) }
        }
      }
    case .carry(let lift, let facing):
      character(from, lift: lift, facing: facing, airborne: true, ears: 3, eyes: .wide)
    case .drop(let lift, let to, let facing):
      let fall = phase(t, 0, 0.55)
      let x = from + (to - from) * (1 - pow(1 - phase(t, 0, 0.82), 3))
      let z = min(
        floorY(x) - 17, lift * (1 - fall * fall) + 4 * arc(fall) + 3 * arc(phase(t, 0.59, 0.89)))
      character(
        x, lift: z, facing: facing, time: t, airborne: z > 0.5,
        crouch: t > 0.53 && t < 0.64 ? 3 : 0,
        eyes: t > 0.8 ? .smile : z > 1 ? .wide : .shut)
      burst(x, floorY(x) - 2, phase(t, 0.55, 1.05), gold, count: 10)
    case .fetch(let to, let y):
      let d = to >= from ? 1.0 : -1
      let x = move(t, 0.13, 1.1, from, to)
      let edge = floorY(to) - 4
      let bounce = 5 * arc(phase(t, 0.52, 0.84)) + 2 * arc(phase(t, 0.84, 1.04))
      let nutY = y + (edge - y) * pow(phase(t, 0, 0.52), 2) - bounce
      if t < 1.13 { acorn(to, nutY) }
      if t < 0.17 {
        character(x, facing: d, time: t, ears: 3, eyes: .wide)
      } else if t < 0.76 {
        sprint(x, facing: d, time: t)
      } else if t < 1.23 {
        character(
          x, lift: arc(phase(t, 0.76, 1.23)) * min(7, ridge - 16), facing: d, time: t,
          airborne: true)
      } else {
        character(
          x, facing: d, time: t, crouch: t < 1.34 ? 2 : 0, eyes: t > 1.48 ? .smile : .shut,
          holding: .acorn)
      }
      burst(x, floorY(x) - 6, phase(t, 1.15, 1.76), gold)
    }
  }
}
