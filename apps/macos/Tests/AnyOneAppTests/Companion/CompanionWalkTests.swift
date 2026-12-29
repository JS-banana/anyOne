import AppKit
import Testing

@testable import AnyOneApp

struct CompanionWalkTests {
  private struct Random: RandomNumberGenerator {
    var state: UInt64
    mutating func next() -> UInt64 {
      state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
      return state
    }
  }

  @Test func aWalkCannotGenerateWorkOrRepeatAnyOfItsLastFiveStops() {
    let leisure = Set(CompanionAction.allCases.filter(\.isLeisure))
    #expect(leisure.count == 14)
    #expect(CompanionAction.allCases.count == 22)
    #expect(leisure.isDisjoint(with: [.ask, .mail, .hear, .team, .keys, .find, .power, .nap]))
    var first = CompanionWalk()
    var second = CompanionWalk()
    var seed = Random(state: 42)
    var copy = seed
    var visited = Set<CompanionAction>()
    for _ in 0..<512 {
      let old = first.recent
      let action = first.next(using: &seed)
      #expect(action == second.next(using: &copy))
      #expect(leisure.contains(action) && !old.contains(action))
      #expect(first.recent.count <= 5)
      #expect(old.isEmpty || old.last?.field == .meadow || action.field == .meadow)
      visited.insert(action)
    }
    #expect(visited == leisure)
  }

  @Test(arguments: [CGSize(width: 240, height: 76), CGSize(width: 420, height: 88)])
  func charactersStayInsideTheStageInEveryFrame(size: CGSize) {
    let art = CompanionArtwork(size: size, night: true)
    let fps = MotionTokens.companionFPS
    var total = 0
    for action in CompanionAction.allCases {
      let steps = Int(ceil(action.timing.duration * fps))
      total += steps
      for i in 0..<steps {
        let t = Double(i) / fps
        art.perform(action, at: t, from: action.origin(width: art.width))
        let rect = art.footprint
        let ground = art.floorY(art.position.x / 2) * 2
        if rect.minY < 1 || rect.minX < 0 || rect.maxX > size.width || rect.maxY > CGFloat(ground) {
          Issue.record("\(action.rawValue) frame \(i), rect \(rect), ground \(ground)")
          break
        }
      }
    }
    #expect(total == 2204)
  }

  @Test func transitionsMeetTheNextFirstFrameWithoutSliding() {
    let art = CompanionArtwork(size: CGSize(width: 240, height: 76), night: false)
    for action in CompanionAction.allCases where action.isLeisure {
      let to = action.origin(width: art.width)
      let path = CompanionCrossing(previous: .fish, from: 48, to: to, width: art.width)
      art.cross(path, toward: action.field, at: 0)
      #expect(art.position.x == 96)
      art.cross(path, toward: action.field, at: path.duration)
      let landing = art.position
      art.perform(action, at: 0, from: to)
      #expect(landing.x == art.position.x, "\(action.rawValue)")
      #expect(abs(landing.y - art.position.y) <= 4)
    }
  }

  @MainActor @Test func cancellationWorksDuringEntryMiddleAndExit() throws {
    _ = NSApplication.shared
    let dock = CompanionView(frame: NSRect(x: 0, y: 0, width: 300, height: 88))
    dock.display(.working)
    let steady = try #require(dock.artwork?.pixels)
    for action in CompanionAction.allCases {
      for progress in [0.02, 0.5, 0.97] {
        dock.play(action)
        dock.advance(to: dock.started + action.timing.duration * progress)
        #expect(dock.action == action && dock.isPlaying)
        dock.cancelPlayback()
        #expect(!dock.isPlaying && dock.action == nil)
        #expect(dock.artwork?.pixels == steady)
      }
    }
  }
}
