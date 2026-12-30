import AppKit
import Testing

@testable import AnyOneApp

@MainActor
struct CompanionTouchTests {
  @MainActor private final class Stage {
    let dock = CompanionView(frame: NSRect(x: 0, y: 200, width: 300, height: 88))
    let host: WorkspaceWindow
    var opened = 0
    var enabled = true
    var time = 1.0
    var head: CGPoint {
      let p = dock.artwork?.position ?? .zero
      return .init(x: p.x, y: p.y - 14)
    }

    init() {
      _ = NSApplication.shared
      host = WorkspaceWindow(
        contentRect: NSRect(x: 0, y: 0, width: 600, height: 320),
        styleMask: .borderless, backing: .buffered, defer: false)
      host.instance = .isolated(getpid())
      host.isReleasedWhenClosed = false
      host.contentView?.addSubview(dock)
      dock.open = { [weak self] in self?.opened += 1 }
      dock.canInteract = { [weak self] in self?.enabled == true }
      dock.display(.idle)
      dock.layoutSubtreeIfNeeded()
    }

    func send(_ type: NSEvent.EventType, at point: CGPoint) throws {
      time += 0.03
      let event = try #require(
        NSEvent.mouseEvent(
          with: type, location: dock.convert(point, to: nil),
          modifierFlags: [], timestamp: time, windowNumber: host.windowNumber, context: nil,
          eventNumber: 0,
          clickCount: 1, pressure: 1))
      switch type {
      case .leftMouseDown: dock.mouseDown(with: event)
      case .leftMouseUp: dock.mouseUp(with: event)
      case .leftMouseDragged: dock.mouseDragged(with: event)
      case .mouseMoved: dock.mouseMoved(with: event)
      default: Issue.record("Unexpected event")
      }
    }
  }

  @Test func pressingFreezesTheExactFrameAndClickOpensOnlyOnce() throws {
    let f = Stage()
    defer { f.host.close() }
    f.dock.play(.kite)
    f.dock.advance(to: f.dock.started + 3.25)
    let p = f.head
    let frame = try #require(f.dock.artwork)
    try f.send(.leftMouseDown, at: p)
    #expect(f.host.companionPress === f.dock && !f.dock.isPlaying)
    f.dock.advance(to: f.dock.started + 4.25)
    #expect(frame === f.dock.artwork && p == f.head)
    try f.send(.leftMouseUp, at: .init(x: p.x + 4, y: p.y))
    #expect(f.opened == 1 && f.host.companionPress == nil)
    #expect(f.dock.accessibilityPerformPress() && f.opened == 2)
  }

  @Test func crossingTheThresholdCannotTurnBackIntoAClick() throws {
    let f = Stage()
    defer { f.host.close() }
    let origin = f.head
    try f.send(.leftMouseDown, at: origin)
    try f.send(.leftMouseDragged, at: .init(x: 250, y: 12))
    try f.send(.leftMouseDragged, at: .init(x: 12, y: 16))
    try f.send(.leftMouseDragged, at: origin)
    #expect(!f.host.draggingSelection)
    try f.send(.leftMouseUp, at: origin)
    #expect(f.opened == 0 && f.dock.isPlaying && f.host.companionPress == nil)
    guard case .drop = f.dock.touch else {
      Issue.record("Expected a drop")
      return
    }
    f.dock.advance(to: f.dock.started + 2.5)
    f.dock.advance(to: f.dock.started + 2.5)
    #expect(!f.dock.isPlaying && f.head == origin)
  }

  @Test func throwingAndPettingAreLocalAndTheLampStripNeverBelongsToTheStage() throws {
    let f = Stage()
    defer { f.host.close() }
    let original = f.head
    for i in 0..<12 {
      let target = SidebarArch(width: 300, height: 88).target(index: i, count: 12)
      let p = f.dock.convert(CGPoint(x: target.midX, y: target.minY + 1), to: f.dock.superview)
      #expect(f.dock.hitTest(p) == nil)
    }
    try f.send(.mouseMoved, at: original)
    #expect(f.dock.touch == .wave)
    for dx in [10.0, -10, 10] {
      try f.send(.mouseMoved, at: .init(x: original.x + dx, y: original.y))
    }
    guard case .pat = f.dock.touch else {
      Issue.record("Expected head rub")
      return
    }
    f.dock.advance(to: f.dock.started + 2)
    let blank = CGPoint(x: 290, y: 13)
    try f.send(.leftMouseDown, at: blank)
    try f.send(.leftMouseUp, at: blank)
    guard case .fetch(let x, _) = f.dock.touch else {
      Issue.record("Expected an acorn")
      return
    }
    #expect(x == 130 && f.opened == 0)
    f.dock.advance(to: f.dock.started + 1.52)
    #expect(f.head.x == 260)
    f.dock.advance(to: f.dock.started + 2.2)
    f.dock.advance(to: f.dock.started + 2)
    #expect(f.head == original && !f.dock.isPlaying)
  }

  @Test func escapeOutsideReleaseAndReducedMotionAreSafe() throws {
    let f = Stage()
    defer { f.host.close() }
    for cancel in [true, false] {
      try f.send(.leftMouseDown, at: f.head)
      try f.send(.leftMouseDragged, at: .init(x: 99, y: 12))
      if cancel { f.host.sendEvent(try key(53)) }
      try f.send(.leftMouseUp, at: .init(x: 30, y: 87))
      #expect(f.host.companionPress == nil && f.dock.touch == nil && !f.dock.isPlaying)
    }
    f.enabled = false
    let empty = CGPoint(x: 22, y: 10)
    try f.send(.leftMouseDown, at: empty)
    try f.send(.leftMouseUp, at: empty)
    try f.send(.mouseMoved, at: f.head)
    #expect(!f.dock.isPlaying && f.opened == 0)
    try f.send(.leftMouseDown, at: f.head)
    try f.send(.leftMouseUp, at: f.head)
    #expect(f.opened == 1 && !f.dock.isPlaying)
  }

  @Test(arguments: [true, false])
  func escapeBelongsToACapturedPressEvenBeforeTheFirstDrag(motion: Bool) throws {
    let f = Stage()
    defer { f.host.close() }
    f.enabled = motion
    let terminal = TerminalView(argv: [])
    terminal.frame = NSRect(x: 300, y: 0, width: 290, height: 300)
    f.host.contentView?.addSubview(terminal)
    try #require(f.host.makeFirstResponder(terminal))
    var forwarded = 0
    var interactions = 0
    f.host.onWorkspaceInteraction = { interactions += 1 }
    f.host.handlePopoverKey = { _ in
      forwarded += 1
      return true
    }
    let p = f.head
    try f.send(.leftMouseDown, at: p)
    try f.send(.leftMouseDragged, at: CGPoint(x: p.x + (motion ? 2 : 14), y: p.y))
    try #require(f.host.companionPress === f.dock && f.dock.touch == nil)
    f.host.sendEvent(try key(53, "\u{1b}", windowNumber: f.host.windowNumber))
    f.host.sendEvent(try key(53, "\u{1b}", repeatKey: true, windowNumber: f.host.windowNumber))
    f.host.sendEvent(try key(53, "\u{1b}", type: .keyUp, windowNumber: f.host.windowNumber))
    try f.send(.leftMouseUp, at: p)
    #expect(forwarded == 0 && interactions == 0)
    #expect(f.opened == 0 && f.host.companionPress == nil && !f.dock.isPlaying)
    #expect(f.host.firstResponder === terminal)
  }

  @Test func aLateWorkspaceBindingInstallsOneLocalTrackingAreaAndRemovesItOnDetach() throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 300, height: 88)
    let host = WorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    host.instance = .isolated(getpid())
    host.isReleasedWhenClosed = false
    defer { host.close() }
    let dock = CompanionView(frame: frame)
    host.contentView?.addSubview(dock)
    dock.updateTrackingAreas()
    func areas() -> [NSTrackingArea] {
      dock.trackingAreas.filter { $0.owner as? CompanionView === dock }
    }
    #expect(areas().isEmpty)
    dock.open = {}
    let first = try #require(areas().first)
    #expect(
      first.options.contains([
        .mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect,
      ]))
    for width in [240, 420, 300] {
      dock.setFrameSize(.init(width: width, height: 88))
      dock.open = {}
      dock.updateTrackingAreas()
      #expect(areas().count == 1 && areas().first === first)
    }
    dock.open = nil
    #expect(areas().isEmpty)
    dock.open = {}
    dock.display(.idle)
    let parked = try #require(dock.artwork?.pixels)
    dock.play(.grow)
    dock.advance(to: dock.started + 2)
    dock.removeFromSuperview()
    #expect(areas().isEmpty && !dock.isPlaying)
    host.contentView?.addSubview(dock)
    dock.layoutSubtreeIfNeeded()
    #expect(dock.artwork?.pixels == parked)
    #expect(areas().count == 1 && !dock.isPlaying)
  }
}
