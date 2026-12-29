import Foundation

struct CompanionWalk {
  private(set) var recent: [CompanionAction] = []

  /// Never invent a business event. Leave a meadow scene between trips
  /// with very different skies, and remember the last five choices.
  mutating func next(using random: inout some RandomNumberGenerator) -> CompanionAction {
    let choices = CompanionAction.allCases.filter {
      $0.isLeisure && !recent.contains($0)
        && (recent.last?.field == .meadow || recent.isEmpty || $0.field == .meadow)
    }
    let action = choices[Int.random(in: choices.indices, using: &random)]
    recent.append(action)
    if recent.count > 5 { recent.removeFirst() }
    return action
  }
}

struct CompanionCrossing {
  let previous: CompanionAction?
  let from: Double
  let to: Double
  let duration: Double

  init(previous: CompanionAction?, from: Double, to: Double, width: Double) {
    self.previous = previous
    self.from = from
    self.to = to
    duration = 0.56 + abs(from - to) / max(width, 1) * 1.08
  }
}

extension CompanionArtwork {
  /// Sweep the new background across the sky, keeping one character on
  /// the same ridge. Only the two small grids of this transition are needed.
  func cross(_ path: CompanionCrossing, toward next: CompanionAction, at time: Double) {
    let p = phase(time, 0, path.duration)
    let facing = path.to > path.from ? 1.0 : -1
    let old = path.previous?.field ?? .meadow
    let priorTime = path.previous?.timing.duration ?? 0
    let drift = path.previous?.drift(at: priorTime) ?? 0
    if p >= 0.93 {
      landscape(next.field)
    } else if old == next.field && drift == 0 {
      landscape(old, at: move(p, 0, 0.93, priorTime, 0))
    } else {
      landscape(old, at: priorTime + time, drift: drift)
      if p > 0.18 {
        let before = pixels
        landscape(next.field)
        let edge = move(p, 0.18, 0.93, -7, width + 7)
        for i in 0..<columns {
          let x = facing > 0 ? Double(i) : Double(columns - 1 - i)
          let tint = phase(edge, x - 7, x + 7)
          if tint >= 1 { continue }
          for row in 0..<rows {
            let index = row * columns + i
            pixels[index] = tint == 0 ? before[index] : blend(before[index], pixels[index], tint)
          }
        }
      }
    }
    let x = move(p, 0.15, 0.87, path.from, path.to)
    if p < 0.16 {
      character(x, facing: facing, time: time, crouch: round(2 * arc(p / 0.16)), gaze: 1, ears: 2)
    } else if p < 0.84 && abs(path.from - path.to) > 3 {
      sprint(x, facing: facing, time: time)
    } else {
      character(
        x, facing: facing, time: time, crouch: p < 0.91 ? 2 : 0, ears: 2,
        tail: p < 0.91 ? .lift : .curl)
    }
  }
}
