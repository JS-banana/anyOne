import Foundation

/// Local animation time, in seconds. A pose is always available independently
/// of these one-shot actions. No action generates a workspace event.
enum CompanionAction: String, CaseIterable {
  case mail, keys, team, ask, hear, power, find, nap
  case hello, nut, coffee, grow, balls, bubble, music, paper
  case kite, snow, rain, fish, orbit, wish

  enum Field { case meadow, snow, city, harbor, space, simple }

  var isLeisure: Bool {
    switch self {
    case .mail, .keys, .team, .ask, .hear, .power, .find, .nap: false
    default: true
    }
  }

  var field: Field {
    switch self {
    case .snow: .snow
    case .rain: .city
    case .fish: .harbor
    case .orbit: .space
    default: .meadow
    }
  }

  var timing: (title: String, duration: Double, poster: Double) {
    switch self {
    case .mail: ("接住回信", 3.55, 2.68)
    case .keys: ("敲键开工", 3.70, 2.40)
    case .team: ("分头跑", 3.60, 2.37)
    case .ask: ("等你处理", 2.90, 2.16)
    case .hear: ("侧耳听", 3.60, 2.60)
    case .power: ("一格电", 3.48, 2.59)
    case .find: ("带个路", 2.32, 1.60)
    case .nap: ("尾巴被", 4.20, 3.30)
    case .hello: ("初次见面", 3.50, 2.63)
    case .nut: ("橡果逃跑", 4.32, 3.66)
    case .coffee: ("吹吹热气", 4.10, 1.45)
    case .grow: ("浇出一朵花", 5.35, 3.58)
    case .balls: ("三球杂耍", 4.14, 2.12)
    case .bubble: ("吹泡泡", 4.08, 2.38)
    case .music: ("踩着拍子", 4.12, 1.65)
    case .paper: ("折纸飞机", 4.40, 2.48)
    case .kite: ("风筝起飞", 5.32, 3.27)
    case .snow: ("飞越雪坡", 4.88, 2.19)
    case .rain: ("伞被吹走了", 4.80, 2.49)
    case .fish: ("钓到什么", 5.16, 3.15)
    case .orbit: ("追上卫星", 5.28, 2.91)
    case .wish: ("追一颗星", 4.65, 2.86)
    }
  }

  func origin(width: Double) -> Double {
    switch self {
    case .mail, .keys, .ask, .grow, .kite, .wish: width * 0.21
    case .hear: width * 0.73
    case .find, .hello: width * 0.82
    case .nut: width * 0.19
    case .coffee: width / 2 - 3
    case .music: width / 2
    case .bubble, .rain, .orbit: width * 0.25
    case .paper: width * 0.34
    case .snow: max(20, width * 0.14)
    case .fish: width * 0.39
    case .power: width / 2 - 24
    default: width / 2 + 3
    }
  }

  func drift(at time: Double) -> Double {
    switch self {
    case .snow: 45 * min(1, time / 4.4)
    case .orbit: 33 * min(1, time / 4.8)
    case .kite: 10 * min(1, time / 4.7)
    default: 0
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
    landscape(
      act.field, at: t, drift: act.drift(at: t), behindNotice: lane != nil || !act.isLeisure)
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
    case .keys: typeKeys(at: t, from: from)
    case .team: team(at: t)
    case .nap: nap(at: t, x: end, stretch: lane != nil)
    case .power: shakeBattery(at: t, from: from, lane: lane)
    case .hear: listen(at: t, from: from, lane: lane)
    case .hello: greet(at: t)
    case .nut: chaseNut(at: t)
    case .coffee: coffee(at: t)
    case .grow: garden(at: t)
    case .balls: juggle(at: t)
    case .bubble: chaseBubble(at: t)
    case .music: dance(at: t)
    case .paper: plane(at: t)
    case .kite: kite(at: t)
    case .snow: snowSlide(at: t)
    case .rain: umbrella(at: t)
    case .fish: fish(at: t)
    case .orbit: orbit(at: t)
    case .wish: wish(at: t)
    }
  }

}
