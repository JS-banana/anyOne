import Foundation

/// Local animation time, in seconds. A pose is always available independently
/// of these one-shot actions. No action generates a workspace event.
enum CompanionAction: String, CaseIterable {
  case mail, keys, team, ask, hear, power, find, nap
  case grow

  var timing: (duration: Double, poster: Double) {
    switch self {
    case .mail: (3.55, 2.68)
    case .keys: (3.70, 2.40)
    case .team: (3.60, 2.37)
    case .ask: (2.90, 2.16)
    case .hear: (3.60, 2.60)
    case .power: (3.48, 2.59)
    case .find: (2.32, 1.60)
    case .nap: (4.20, 3.30)
    case .grow: (5.35, 3.58)
    }
  }
}

extension WorkspaceSidebarContent {
  var companionPose: CompanionArtwork.Pose {
    if !activity.waiting.isEmpty { return .waiting }
    if !activity.completed.isEmpty { return .finished }
    if !activity.working.isEmpty { return .working }
    return bridge.allSatisfy { $0.status == .quiet }
      && groups.contains(where: { $0.sessions.contains { $0.status.hollow } }) ? .sleeping : .idle
  }

  /// Compare only attached rows that were present on both sides. In particular,
  /// discovering an existing call on a connection is not a new team departure.
  func action(since previous: Self) -> CompanionAction? {
    let pose = companionPose
    if pose == .sleeping && previous.companionPose != pose { return .nap }
    guard pose == .working else { return nil }
    for group in groups {
      guard let oldGroup = previous.groups.first(where: { $0.id == group.id }) else { continue }
      for row in group.sessions where row.runningSubcalls > 0 || row.status.running {
        guard row.run.coreID != nil, !row.displaced,
          let old = oldGroup.sessions.first(where: { $0.run == row.run }), !old.displaced
        else { continue }
        if row.subcalls.contains(where: { call in
          call.isRunning && !old.subcalls.contains { $0.id == call.id }
        }) {
          return .team
        }
        if previous.activity.working.isEmpty && row.status.running { return .keys }
      }
    }
    return nil
  }

  func lamp(_ project: Int64, width: CGFloat) -> CGFloat? {
    let arch = SidebarArch(width: width)
    guard let index = bridge.firstIndex(where: { $0.id == project }),
      index < arch.visibleCount(bridge.count)
    else { return nil }
    return arch.target(index: index, count: bridge.count).midX
  }
}

/// The bubble occupies the opposite side to the indicated project. The
/// character can still run in its lane without ever crossing the text.
struct CompanionLane: Equatable {
  let right: Bool
  var direction: Double { right ? 1 : -1 }

  init(_ notice: CompanionNotice, content: WorkspaceSidebarContent, width: CGFloat) {
    let x = notice.cue.flatMap { content.lamp($0.project, width: width) }
    right = (x ?? 0) > width / 2
  }

  static func inset(_ width: CGFloat) -> CGFloat { min(124, round(width * 0.4)) }

  func center(in art: CompanionArtwork) -> Double {
    let inset = Self.inset(art.width * 2) / 4
    return right ? art.width - inset : inset
  }
}

extension CompanionNotice {
  var action: CompanionAction {
    switch event {
    case .waiting: .ask
    case .finished, .recap: .mail
    case .stalled: .hear
    case .low: .power
    case .rest: .nap
    }
  }
}

extension CompanionArtwork {
  func phase(_ t: Double, _ start: Double, _ end: Double) -> Double {
    min(1, max(0, (t - start) / (end - start)))
  }

  func ease(_ t: Double) -> Double { t * t * (3 - 2 * t) }

  func move(_ t: Double, _ start: Double, _ end: Double, _ from: Double, _ to: Double) -> Double {
    from + (to - from) * ease(phase(t, start, end))
  }

  func arc(_ t: Double) -> Double { 4 * t * (1 - t) }

  func burst(
    _ x: Double, _ y: Double, _ phase: Double, _ color: Ink, count: Int = 9, radius: Double = 13
  ) {
    guard phase > 0 && phase < 1 else { return }
    for i in 0..<count {
      let angle = Double(i) * 2 * Double.pi / Double(count) + 0.3
      let r = radius * (0.5 + noise(i)) * (1 - pow(1 - phase, 3))
      let u = x + r * cos(angle)
      let v = y + r * sin(angle) * 0.85 + 8 * phase * phase - 3
      if v > floorY(u) - 2 { continue }
      if phase < 0.55 && i % 3 == 0 {
        glint(u, v, color)
      } else if phase < 0.65 + 0.35 * noise(i) {
        dot(u, v, i % 3 == 2 ? cream : color)
      }
    }
  }

  func sprint(_ x: Double, facing: Double = 1, time: Double) {
    for i in 0..<6 {
      let f = (time * 2.2 + Double(i) * 0.163).truncatingRemainder(dividingBy: 1)
      let u = x - facing * (5 + f * (10 + noise(i) * 11))
      rect(u, floorY(u) - 2 - arc(f) * noise(i) * 4, 2 - f, 1, night ? 0x8798ab : 0xa49277)
    }
    character(x, facing: facing, time: time, run: true)
  }

  func perform(
    _ act: CompanionAction, at t: Double, from: Double, target: Double? = nil,
    lane: CompanionLane? = nil
  ) {
    let end = lane?.center(in: self) ?? center + 4
    let d = lane?.direction ?? (end >= from ? 1.0 : -1)
    switch act {
    case .ask, .mail:
      let mail = act == .mail
      let destination = lane == nil ? width * 0.71 : end
      let facing = lane == nil ? 1.0 : d
      let clearance = CompanionLane.inset(width * 2) / 4 - 21
      let start = lane == nil ? from : destination - facing * max(0, clearance)
      let stop = mail ? 1.5 : 0.72
      let turn = mail ? 0.34 : 0.13
      let catchTime = mail ? 2.15 : 1.28
      let x =
        move(t, turn, stop, start, destination + 3 * facing)
        - move(t, stop, stop + 0.22, 0, 3 * facing)
      let y = floorY(destination)
      let reach = phase(t, stop + 0.18, catchTime + 0.22)
      if t < turn {
        character(x, facing: facing, time: t, gaze: 1, ears: 3, eyes: .wide)
      } else if t < stop {
        sprint(x, facing: facing, time: t)
      } else if t < stop + 0.18 {
        character(x, facing: facing, time: t, crouch: 3, eyes: .shut, tail: .lift)
      } else {
        let item: Keepsake =
          t < catchTime ? .none : mail ? (t > 2.62 ? .opened : .letter) : .diamond
        character(
          x, lift: arc(reach) * min(mail ? 9 : 6, ridge - 18), facing: facing, time: t,
          airborne: reach < 1, crouch: reach == 1 && t < catchTime + 0.37 ? 2 : 0,
          gaze: t < catchTime ? 1 : 0, ears: 3,
          eyes: reach < 1 ? .wide : mail && t > 2.6 && t < 3.23 ? .smile : .open, holding: item)
      }
      if mail {
        if t < catchTime {
          let f = phase(t, 0, catchTime)
          let px = destination + facing * (13 * (1 - f) - 8 * sin(2 * Double.pi * f))
          let py = move(t, 0, catchTime, 6, y - 10) - 3.5 * sin(f * 3 * Double.pi)
          letter(px, py)
          for i in 1...4 {
            dot(px + Double(i * 2) * facing, py + sin(t * 10 - Double(i)) * 1.5, leaf)
          }
        }
        if t > 2.68 && t < 3.3 { glint(x + 11 * facing, y - 16, leaf) }
      } else {
        let bell = destination + 15 * facing
        let shake = t < 1.1 ? round(sin(t * 28) * 2) : 0
        rect(bell, y - 12, 2, 12, metal)
        rect(bell - 4, y - 13, 9, 2, metal)
        rect(bell - 2 + shake, y - 11, 5, 4, gold)
        rect(bell - 3 + shake, y - 8, 7, 1, gold)
        dot(bell + shake, y - 7, cream)
        if t < catchTime {
          let f = phase(t, 0.74, catchTime)
          diamond(bell + (x - bell) * f, y - 5 - arc(f) * 11 - f * 6)
        }
      }
      burst(x, y - 11, phase(t, catchTime - 0.05, catchTime + 0.53), mail ? mint : gold)
    case .find:
      let spot = target ?? width * 0.2
      let facing = spot < from ? -1.0 : 1.0
      let finish = min(width - 20, max(20, spot - facing * 11))
      let x = move(t, 0.12, 0.74, from, finish + 3 * facing) - move(t, 0.76, 1, 0, 3 * facing)
      if t < 0.12 {
        character(from, facing: facing, gaze: 1)
      } else if t < 0.74 {
        sprint(x, facing: facing, time: t)
      } else if t < 0.97 {
        character(x, facing: facing, crouch: 3, eyes: .shut, tail: .lift)
      } else {
        character(x, facing: facing, time: t, crouch: 2, gaze: 1, ears: 2, paws: .reach)
        let y = floorY(spot) - 6 + sin(t * 10)
        line(spot - 2, y, spot, y + 2, water)
        line(spot, y + 2, spot + 2, y, water)
      }
    case .keys:
      let x = move(t, 0, 0.98, from, center - 4)
      let typing = t > 1.12 && t < 3.15
      if t < 0.98 && abs(from - center + 4) > 3 {
        sprint(x, facing: d, time: t)
      } else {
        character(
          x, time: t, crouch: typing && sin(t * 20) > 0.55 ? 1 : 0, gaze: 1, ears: typing ? 0 : 2,
          paws: typing ? .type : .reach)
      }
      laptop(center + 13, ridge, facing: 1, lines: Int(phase(t, 1.05, 2.87) * 4))
      burst(center + 13, ridge - 11, phase(t, 2.97, 3.65), mint)
    case .team: character(end, time: t, eyes: .smile, paws: .up)
    case .nap:
      let close = (0.8...1.25).contains(t) || t > 1.52
      character(
        end, time: t, crouch: move(t, 1.46, 2.27, 0, 4), eyes: close ? .sleep : .open,
        paws: t > 0.4 && t < 1.27 ? .up : .rest, tail: t < 2 ? .curl : .wrap)
    case .power: resting(.low, x: end)
    case .hear: character(end, time: t, crouch: 3, gaze: 1, tail: .lift)
    case .grow: garden(at: t)
    }
  }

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
