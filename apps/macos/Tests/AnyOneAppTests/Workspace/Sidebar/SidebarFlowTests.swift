import AppKit
import CAnyoneCore
import QuartzCore
import SwiftUI
import Testing

@testable import AnyOneApp

@MainActor
struct SidebarFlowTests {
  @Test func tracksRunOnlyWhileTheSidebarAndWindowAreVisible() {
    let state = SidebarState()
    state.lowPower = false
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

  @Test(arguments: [true, false], [(240.0, 9), (300, 12), (420, 16)])
  func bridgeTargetsStayBetweenTheCompanionAndActivityButtons(
    compact: Bool, dimensions: (CGFloat, Int)
  ) {
    let stage = WorkspaceSidebar.Stage(compact: compact)
    let (width, capacity) = dimensions
    let arch = SidebarArch(width: width, height: stage.height)
    #expect(arch.capacity == capacity)
    #expect(arch.point(at: 0).y - arch.point(at: 0.5).y == 12)
    #expect(arch.point(at: 0).y == arch.point(at: 1).y)
    for count in 1...(capacity + 1) {
      let visible = arch.visibleCount(count)
      #expect(visible == (count <= capacity ? count : capacity - 3))
      var edge: CGFloat = 0
      for index in 0..<(visible + (visible < count ? 1 : 0)) {
        let target = arch.target(index: index, count: count)
        #expect(target.width >= 22 && target.height >= 22)
        if index == visible { #expect(target.width >= 66) }
        #expect(target.minX >= edge - 0.001 && target.maxX <= width)
        #expect(target.minY >= stage.badgeInset + stage.badgeSize + 2)
        #expect(target.maxY <= stage.height)
        edge = target.maxX
      }
    }
  }

  @Test func bridgeRespectsLowPower() {
    let state = SidebarState()
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    state.lowPower = true
    #expect(!state.showsFlow(reduceMotion: false))
    state.lowPower = false
    #expect(state.showsFlow(reduceMotion: false))
  }

  @Test func activityWaveIsPassiveAndStopsWhenHiddenOrWaiting() throws {
    _ = NSApplication.shared
    let view = SidebarSignalView(frame: NSRect(x: 0, y: 0, width: 240, height: 88))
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

    view.update(running: [28, 184])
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

    // Re-rendering an unchanged list must not restart the flow.
    view.update(running: [28, 184])
    #expect(strokes().first === first)
    view.update(running: [])
    #expect(first.superlayer == nil)
    #expect(strokes().isEmpty)
  }

  @Test func onlyRunningRowsHaveFlowAndSelectionStillRevealsTheRow() {
    let state = SidebarState()
    let id = UUID()
    state.content = .init(selected: id)
    #expect(state.revealRequest == 1)
    state.viewedSubcallID = 3
    state.content = .init(collapsed: [1], selected: id)
    #expect(state.revealRequest == 1)
    state.revealSelection()
    #expect(state.revealRequest == 2)
    #expect(state.focusRequest == 0)
  }

  @Test(arguments: [
    (AnyoneStarting.rawValue, SidebarTrack.State.idle), (AnyoneReady.rawValue, .idle),
    (AnyoneDormant.rawValue, .idle), (AnyoneError.rawValue, .error),
    (AnyoneExited.rawValue, .idle), (AnyoneClosing.rawValue, .idle),
    (AnyoneWaitingPermission.rawValue, .waiting), (AnyoneWaitingQuestion.rawValue, .waiting),
    (AnyoneWaitingAuth.rawValue, .waiting), (AnyoneRunning.rawValue, .running),
  ])
  func flowStateTracksLifecycle(value: UInt32, expected: SidebarTrack.State) {
    #expect(SidebarTrack.State(.init(value)) == expected)
  }

  @Test func unreadResultHasAStaticCompletedBranch() {
    #expect(SidebarTrack.State(.init(AnyoneReady.rawValue, unread: true)) == .completed)
  }

  @Test func eachListRoutesItsOwnVisibleActivityAndHonorsReducedMotion() async throws {
    _ = NSApplication.shared
    let state = SidebarState()
    state.lowPower = false
    func content(reduced: Bool, visible: Bool) -> some View {
      state.updateTimeRefresh(windowVisible: true, sidebarVisible: visible, runningDrawer: false)
      let enabled = state.showsFlow(reduceMotion: reduced)
      return ScrollView {
        VStack(spacing: 0) {
          Color.clear.frame(height: 56).flowDestination(running: true)
          VStack(spacing: 0) {
            Color.clear.frame(height: 40).flowDestination(running: true)
          }
          .flowRail(.subcall, visible: enabled)
          Color.clear.frame(height: 40).flowDestination(running: false)
          Color.clear.frame(height: 160)
          Color.clear.frame(height: 56).flowDestination(running: true)
        }
        .flowRail(.session, visible: enabled)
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
      try await poll(
        until: {
          root.layoutSubtreeIfNeeded()
          return hosts(root).count == expected
        }, timeout: .seconds(3), interval: .milliseconds(15))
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
