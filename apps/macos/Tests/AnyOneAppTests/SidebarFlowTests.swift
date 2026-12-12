import AppKit
import Observation
import QuartzCore
import SwiftUI
import Testing

@testable import AnyOneApp

@MainActor
struct SidebarFlowTests {
  @Test func tracksRunOnlyWhileTheSidebarAndWindowAreVisible() {
    let state = SidebarState()
    defer { state.stopTimeRefresh() }
    #expect(!state.showsFlow(reduceMotion: false))
    for (window, sidebar) in [(true, true), (true, false), (false, true), (false, false)] {
      state.updateTimeRefresh(windowVisible: window, sidebarVisible: sidebar, runningDrawer: false)
      #expect(state.showsFlow(reduceMotion: false) == (window && sidebar))
      #expect(!state.showsFlow(reduceMotion: true))
    }
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    state.stopTimeRefresh()
    #expect(!state.showsFlow(reduceMotion: false))
  }

  @Test func activityWaveIsPassiveAndStopsWhenHiddenOrWaiting() throws {
    _ = NSApplication.shared
    let view = SidebarSignalView(frame: NSRect(x: 0, y: 0, width: 42, height: 16))
    let light = try #require(view.layer?.sublayers?.last as? CAShapeLayer)
    #expect(view.hitTest(.zero) == nil)
    view.update(working: true, waiting: true, animate: true)
    #expect(light.animation(forKey: "flow")?.duration == SidebarFlowView.period)
    view.update(working: true, waiting: false, animate: false)
    #expect(light.isHidden && light.animationKeys()?.isEmpty != false)
    view.update(working: false, waiting: true, animate: true)
    #expect(light.isHidden && light.animationKeys()?.isEmpty != false)
  }

  @Test func highlightsMoveTowardsTheRowAndStopWithTheLastJob() throws {
    _ = NSApplication.shared
    let view = SidebarFlowView(frame: NSRect(x: 0, y: 0, width: 23, height: 300))
    let layer = try #require(view.layer)
    func strokes() -> [CAShapeLayer] {
      (layer.sublayers ?? []).flatMap { $0.sublayers ?? [] }.compactMap { $0 as? CAShapeLayer }
    }
    #expect(view.hitTest(NSPoint(x: 4, y: 16)) == nil)
    #expect(strokes().isEmpty)

    view.update(running: [28, 184], selected: nil)
    let first = try #require(strokes().first)
    let path = try #require(first.path)
    #expect(path.currentPoint == CGPoint(x: 22, y: 184))
    #expect(path.boundingBox.minY == 0)
    for stroke in strokes() {
      let movement = try #require(stroke.animation(forKey: "flow") as? CABasicAnimation)
      #expect(movement.repeatCount == .infinity)
      #expect(movement.keyPath == "lineDashPhase")
      let from = try #require(movement.fromValue as? NSNumber)
      let to = try #require(movement.toValue as? NSNumber)
      let pitch = try #require(stroke.lineDashPattern).reduce(0.0) { $0 + $1.doubleValue }
      #expect(from.doubleValue - to.doubleValue == pitch)
    }

    // A heartbeat or a change of selection must not restart a live branch.
    let event = SidebarSweep(y: 84, start: CACurrentMediaTime())
    view.update(running: [28, 184], selected: event)
    #expect(strokes().first === first)
    let sweep = try #require(strokes().last)
    #expect(sweep.animation(forKey: "flow")?.repeatCount == 1)
    #expect(sweep.path?.currentPoint.y == 84)
    view.update(running: [], selected: event)
    #expect(first.superlayer == nil)
    #expect(strokes().last === sweep)
    view.update(running: [], selected: nil)
    #expect(strokes().isEmpty)
  }

  @Test func sameSelectionDoesNotReplayWhenRowsMoveOrReturnOnScreen() throws {
    _ = NSApplication.shared
    let view = SidebarFlowView(frame: NSRect(x: 0, y: 0, width: 23, height: 310))
    let host = try #require(view.layer?.sublayers?.last)
    let state = SidebarState()
    let id = UUID()
    state.content = .init(selected: id)
    let selection = try #require(state.sessionSelectedAt)
    #expect(state.revealRequest == 1)
    state.viewedSubcallID = 3
    let call = try #require(state.callSelectedAt)
    state.content = .init(collapsed: [1], selected: id)
    state.viewedSubcallID = 3
    #expect(state.sessionSelectedAt == selection)
    #expect(state.callSelectedAt == call)
    #expect(state.revealRequest == 1)
    state.revealSelection()
    #expect(state.revealRequest == 2)
    #expect(state.focusRequest == 0)
    state.viewedSubcallID = nil
    #expect(state.callSelectedAt == nil)
    #expect(state.sessionSelectedAt == selection)

    let past = CACurrentMediaTime() - SidebarSweep.duration - 1
    view.update(running: [], selected: SidebarSweep(y: 84, start: past))
    view.update(running: [], selected: SidebarSweep(y: 193, start: past))
    #expect(host.sublayers?.isEmpty != false)
    view.update(running: [], selected: nil)
    view.update(running: [], selected: SidebarSweep(y: 193, start: past))
    #expect(host.sublayers?.isEmpty != false)
    view.update(running: [], selected: SidebarSweep(y: 193, start: CACurrentMediaTime()))
    #expect(host.sublayers?.first?.animation(forKey: "flow") != nil)
  }

  @Test func finishedCallSelectionNotifiesItsRailWithoutAHeartbeat() {
    let state = SidebarState()
    #expect(state.subcallTimeRefresh == nil)
    for id: UInt64? in [1, 2, nil] {
      var notified = false
      withObservationTracking {
        _ = state.callSelectedAt
      } onChange: {
        MainActor.assumeIsolated { notified = true }
      }
      state.viewedSubcallID = id
      #expect(notified)
    }
  }

  @Test func eachListRoutesItsOwnVisibleActivityAndHonorsReducedMotion() async throws {
    _ = NSApplication.shared
    let state = SidebarState()
    func content(reduced: Bool, visible: Bool) -> some View {
      state.updateTimeRefresh(windowVisible: true, sidebarVisible: visible, runningDrawer: false)
      let enabled = state.showsFlow(reduceMotion: reduced)
      return ScrollView {
        VStack(spacing: 0) {
          Color.clear.frame(height: 56).flowDestination(running: true, selected: true)
          VStack(spacing: 0) {
            Color.clear.frame(height: 40).flowDestination(running: true, selected: false)
          }
          .flowRail(.subcall, visible: enabled, selectedAt: nil)
          Color.clear.frame(height: 200)
          Color.clear.frame(height: 56).flowDestination(running: true, selected: false)
        }
        .flowRail(.session, visible: enabled, selectedAt: nil)
      }
      .frame(width: 300, height: 168)
    }
    func hosts(_ view: NSView) -> [SidebarFlowView] {
      if let flow = view as? SidebarFlowView { return [flow] }
      return view.subviews.flatMap(hosts)
    }
    let window = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 300, height: 168), styleMask: .borderless,
      backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    defer { window.close() }
    let root = NSHostingView(rootView: content(reduced: false, visible: true))
    window.contentView = root
    func waitForTrackCount(_ expected: Int) async throws {
      let deadline = ContinuousClock.now + .seconds(3)
      while true {
        root.layoutSubtreeIfNeeded()
        if hosts(root).count == expected || ContinuousClock.now >= deadline { return }
        try await Task.sleep(for: .milliseconds(15))
      }
    }
    try await waitForTrackCount(2)
    let active = hosts(root)
    let ends = active.compactMap { host -> CGFloat? in
      let stroke = host.layer?.sublayers?.first?.sublayers?.first as? CAShapeLayer
      return stroke?.path?.currentPoint.y
    }
    #expect(ends.sorted() == [20, 28])
    root.rootView = content(reduced: true, visible: true)
    try await waitForTrackCount(0)
    #expect(hosts(root).isEmpty)
    root.rootView = content(reduced: false, visible: true)
    try await waitForTrackCount(2)
    #expect(hosts(root).count == 2)
    root.rootView = content(reduced: false, visible: false)
    try await waitForTrackCount(0)
    #expect(hosts(root).isEmpty)
  }

  @Test func anExpandedParentKeepsTheSameElbowAndTheSpineReachesTheNextRow() {
    let rect = CGRect(x: 0, y: 0, width: 18, height: 242)
    let end = SidebarBranch(last: true, elbow: 28).path(in: rect).cgPath
    let branch = SidebarBranch(last: false, elbow: 28).path(in: rect).cgPath
    #expect(end.currentPoint == CGPoint(x: 18, y: 28))
    #expect(branch.currentPoint == CGPoint(x: 0.5, y: rect.maxY))
    let subcall = SidebarBranch(last: true).path(in: CGRect(x: 0, y: 0, width: 15, height: 40))
    #expect(subcall.cgPath.currentPoint == CGPoint(x: 15, y: 20))
  }
}
