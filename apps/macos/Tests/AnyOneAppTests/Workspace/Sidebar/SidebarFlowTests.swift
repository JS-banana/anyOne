import AppKit
import CAnyoneCore
import QuartzCore
import SwiftUI
import Testing

@testable import AnyOneApp

@MainActor
private func tracks(_ view: NSView) -> [SidebarFlowView] {
  if let flow = view as? SidebarFlowView { return [flow] }
  return view.subviews.flatMap(tracks)
}

@MainActor
struct SidebarFlowTests {
  @Test(arguments: [240.0, 300, 308, 390, 420])
  func theSessionHitAreaIncludesTheRailAndStaysInsideTheCard(width: CGFloat) throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 1080, height: 720))
    defer { main.window.close() }
    let project = WorkspaceSnapshot.Project(id: 1, name: "alpha", root: "/alpha")
    let now = Date()
    let title = "检查工作目录切换后的中文输入焦点和历史记录"
    let row = WorkspaceSnapshot.Session.make(cwd: project.root, agentKind: "codex", title: title)
    var low = WorkspaceSnapshot.Session.make(cwd: project.root, agentKind: "codex", title: title)
    low.usage.quotaAccountID = 7
    low.usage.quotaPartner = false
    let limit = WorkspaceSnapshot.Quota(
      agentKind: "codex", accountID: 7, window: "7d", usedPercent: 99.5, resetsAt: nil,
      observedAt: now, validUntil: now.addingTimeInterval(604800))
    main.showSnapshot(
      .make(projects: [project], sessions: [row, low], quotas: [limit]),
      selected: row.id, collapsed: [], now: now, preview: nil)
    #expect(main.sidebarState.lowBalances[low.id]?.displayText == "<1%")
    #expect(main.titleContent.positionLabel == "⌘1")
    _ = try #require(main.snapshotSidebarPNG(width: width))
    let card = try #require(
      main.sidebarState.projectAnchors.object(forKey: NSNumber(value: project.id)))
    let launch = try #require(main.sidebarState.launchAnchors.object(forKey: 1))
    let key = launch.convert(launch.bounds, to: main.sidebarHost.view)
    #expect(key.size == CGSize(width: 28, height: 28))
    #expect(key.midX == width - 32)
    #expect(card.bounds.height == 40)
    #expect(launch.convert(launch.bounds, to: card).midY == card.bounds.midY)
    for session in [row, low] {
      let anchor = try #require(
        main.sidebarState.sessionAnchors.object(forKey: session.id as NSUUID))
      let frame = anchor.convert(anchor.bounds, to: card)
      #expect(abs(frame.minX - 5) <= 0.5)
      #expect(abs(card.bounds.maxX - frame.maxX - 5) <= 0.5)
      #expect(frame.height == 52)
      #expect(anchor.convert(anchor.bounds, to: main.sidebarHost.view).minX == 15)
    }
  }

  @Test(arguments: [240.0, 300, 308, 390, 420])
  func activityAndOverflowDoNotMoveTheLaunchColumnOrFirstProject(width: CGFloat) throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 1353, height: 853))
    defer { main.window.close() }
    let root = try #require(main.window.contentView)
    for busy in [false, true, false] {
      let sample = WorkspaceScenes.snapshot(busy: busy)
      let folded: Set<Int64> = [busy ? 3 : 2]
      main.showSnapshot(
        sample, selected: sample.focused, collapsed: folded, now: WorkspaceScenes.now, preview: nil)
      main.setSidebarPreferences(.init(width: width, collapsed: folded), persist: false)
      root.layoutSubtreeIfNeeded()
      _ = try #require(main.snapshotPNG())
      let state = main.sidebarState
      let first = try #require(state.projectAnchors.object(forKey: 1))
      let pet = try #require(state.companion)
      let area = try #require(first.enclosingScrollView)
      #expect(pet.bounds.height == 88)
      #expect(first.convert(first.bounds, to: pet).minY == 95)
      #expect(area.bounds.height == (busy ? 639 : 673))
      for group in state.content.groups {
        let key = NSNumber(value: group.id)
        let card = try #require(state.projectAnchors.object(forKey: key))
        let button = try #require(state.launchAnchors.object(forKey: key))
        #expect(card.bounds.height == (group.sessions.isEmpty ? 36 : 40))
        let frame = button.convert(button.bounds, to: root)
        #expect(frame.width == 28 && frame.height == 28)
        #expect(abs(frame.midX - (width - 32)) <= 0.5)
      }
      let selected = try #require(sample.focused)
      let target = try #require(state.sessionAnchors.object(forKey: selected as NSUUID))
      let row = target.convert(target.bounds, to: pet)
      #expect(row == CGRect(x: 15, y: 140, width: width - 31, height: 52))
      #expect(main.selection == selected)
    }
  }

  @Test(arguments: [240.0, 280, 281, 308])
  func compactRowsGiveTheTitleSpaceInsteadOfDrawingTheClock(width: CGFloat) throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 1080, height: 720))
    defer { main.window.close() }
    let project = WorkspaceSnapshot.Project(id: 1, name: "Demo", root: "/Demo")
    let id = UUID()
    let now = WorkspaceScenes.now
    func sidebar(_ age: TimeInterval) throws -> Data {
      let row = WorkspaceSnapshot.Session.make(
        id: id, cwd: project.root, agentKind: "codex", title: "检查文件访问权限",
        now: now.addingTimeInterval(-age))
      main.showSnapshot(
        .make(projects: [project], sessions: [row]), selected: id, collapsed: [], now: now,
        preview: nil)
      main.setSidebarPreferences(.init(width: width, showsCompanion: false), persist: false)
      return try #require(main.snapshotSidebarPNG(width: width))
    }
    let first = try sidebar(120)
    let second = try sidebar(3_720)
    let unchanged = first == second
    #expect(unchanged == (width <= 280))
  }

  @Test(arguments: [499, 500])
  func hidingCompanionReclaimsOnlyItsOwnStage(height: Int) throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 960, height: height + 44))
    defer { main.window.close() }
    let sample = WorkspaceScenes.snapshot(busy: true)
    main.showSnapshot(
      sample, selected: sample.focused, collapsed: [3], now: WorkspaceScenes.now, preview: nil)
    let state = main.sidebarState
    for shown in [true, false, true] {
      main.setSidebarPreferences(
        .init(width: 308, showsCompanion: shown, collapsed: [3]), persist: false)
      _ = try #require(main.snapshotPNG())
      let header = try #require(state.projectAnchors.object(forKey: 1))
      let host = main.sidebarHost.view
      let f = header.convert(header.bounds, to: host)
      let top = host.isFlipped ? f.minY : host.bounds.height - f.maxY
      #expect(top == (shown ? (height == 499 ? 83 : 95) : 9))
      #expect(main.selection == sample.focused)
      #expect(state.content.bridge.count == (shown ? sample.projects.count : 0))
      if shown {
        let stage = try #require(state.companion)
        #expect(stage.bounds.height == (height == 499 ? 76 : 88))
      }
    }
  }

  @Test func duplicateProjectsAndWorktreeLeavesKeepTheirParents() throws {
    let a = WorkspaceSnapshot.Project(id: 1, name: "App", root: "/A/App")
    let b = WorkspaceSnapshot.Project(id: 2, name: "App", root: "/B/App")
    let rows = ["/A/App", "/A/wt/ui", "/B/wt2/ui", "/C/wt/docs"].map {
      WorkspaceSnapshot.Session.make(projectID: 1, cwd: $0, agentKind: "shell", title: "服务")
    }
    let content = WorkspaceSidebarContent(snapshot: .make(projects: [a, b], sessions: rows))
    #expect(content.groups.map(\.parentHint) == ["A", "B"])
    let group = try #require(content.groups.first)
    #expect(group.sessions.map(\.checkoutLabel) == [nil, "wt/ui", "wt2/ui", "docs"])
    #expect(group.sessions.map(\.directory?.path) == rows.map(\.cwd))
    #expect(content.visibleSessions == rows.map(\.id))
  }

  @Test func onlyAnExplicitSelectionHighlightsItsProjectAndRing() {
    let a = WorkspaceSnapshot.Project(id: 1, name: "alpha", root: "/alpha")
    let b = WorkspaceSnapshot.Project(id: 2, name: "beta", root: "/beta")
    let session = WorkspaceSnapshot.Session.make(projectID: b.id)
    let snapshot = WorkspaceSnapshot.make(
      projects: [a, b], sessions: [session],
      focused: session.id)
    let main = MainWindow(size: NSSize(width: 900, height: 600))
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: nil, collapsed: [], now: Date(), preview: nil)
    #expect(main.currentProject?.id == a.id)
    #expect(main.sidebarState.content.selectedProjectID == nil)
    main.projectContext = b.id
    #expect(main.sidebarState.content.selectedProjectID == nil)
    main.selectSession(session.id)
    #expect(main.sidebarState.content.selectedProjectID == b.id)
    main.updateWorkspace(.make(projects: [a, b]))
    #expect(main.sidebarState.content.selectedProjectID == nil)
  }

  @Test func tracksRunOnlyWhileTheSidebarAndWindowAreVisible() {
    let state = SidebarState()
    state.animateFlow = true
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

  @Test(arguments: [true, false], [(240.0, 9), (300, 12), (308, 12), (390, 16), (420, 16)])
  func bridgeTargetsStayBetweenTheCompanionAndActivityButtons(
    compact: Bool, dimensions: (CGFloat, Int)
  ) {
    let stage = WorkspaceSidebar.Stage(compact: compact)
    let (width, capacity) = dimensions
    let arch = SidebarArch(width: width, height: stage.height)
    #expect(arch.capacity == capacity)
    #expect(arch.point(at: 0).y - arch.point(at: 0.5).y == 6)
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
        #expect(target.minY >= stage.sky)
        #expect(target.maxY <= stage.height)
        edge = target.maxX
      }
    }
  }

  @Test func trackRespectsLowPowerAndYieldsToOneShotGuides() {
    let state = SidebarState()
    state.animateFlow = true
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    state.lowPower = true
    #expect(!state.showsFlow(reduceMotion: false))
    state.lowPower = false
    #expect(state.showsFlow(reduceMotion: false))
    state.pointing = true
    #expect(!state.showsFlow(reduceMotion: false))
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

    view.update(running: 184)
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
      #expect(pitch >= 2 * (path.boundingBox.height + path.boundingBox.width))
      #expect(movement.duration == 3.6)
    }

    // Re-rendering an unchanged list must not restart the flow.
    view.update(running: 184)
    #expect(strokes().first === first)
    view.update(running: nil)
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

extension WorkspaceIntegrationTests {
  // Each selection change waits for a SwiftUI layout pass. Run these transitions
  // in sequence with the other window integration tests.
  @Test(arguments: [CGFloat(1), 2])
  @MainActor func singleFlowFollowsVisibleSelectionThenProjectThenTreeOrder(scale: CGFloat)
    async throws
  {
    _ = NSApplication.shared
    let first = UUID()
    let owner = UUID()
    let hidden = UUID()
    func content(
      enabled: Bool = true, visibleJobs: Bool = true, selected: UUID? = nil, project: Int64? = nil,
      revealEnd: Bool = false
    ) -> some View {
      ScrollViewReader { scroll in
        ScrollView {
          VStack(spacing: 0) {
            Color.clear.frame(height: 48).flowDestination(running: visibleJobs, session: first)
              .flowRail(project: 1)
            VStack(spacing: 0) {
              Color.clear.frame(height: 40).flowDestination(running: false)
              Color.clear.frame(height: 30).flowDestination(running: visibleJobs).flowRail()
              Color.clear.frame(height: 54).flowDestination(running: visibleJobs, session: owner)
            }
            .flowRail(project: 2)
            Color.clear.frame(height: 140).flowDestination(running: true, session: hidden)
              .flowRail(project: 3).id(hidden)
          }
        }
        .sidebarFlow(enabled: enabled, selected: selected, project: project)
        .frame(width: 300, height: 188)
        .environment(\.displayScale, scale)
        .onChange(of: revealEnd) { if revealEnd { scroll.scrollTo(hidden, anchor: .bottom) } }
      }
    }
    let window = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: 300, height: 188), styleMask: .borderless,
      backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    defer { window.close() }
    let root = NSHostingView(rootView: content(selected: owner, project: 2))
    window.contentView = root
    await Task.yield()
    func expectBranch(top: CGFloat, end: CGFloat, kind: SidebarTrack.Kind = .session) async throws {
      // SwiftUI aligns the overlay to pixels. The 25 pt icon puts the subcall
      // rail on a half point, which is representable at 2× but rounds up at 1×.
      let expectedX = ((kind.inset - 4) * scale).rounded() / scale
      try await poll(
        until: {
          root.layoutSubtreeIfNeeded()
          let found = tracks(root)
          guard found.count == 1, let flow = found.first else { return false }
          let box = flow.convert(flow.bounds, to: root)
          return abs(box.minX - expectedX) < 0.1 && abs(box.minY - top) < 0.1
            && abs(box.maxY - 4 - end) < 0.1
        }, timeout: .seconds(10), interval: .milliseconds(15))
    }
    try await expectBranch(top: 48, end: 145)
    root.rootView = content(project: 2)
    try await expectBranch(top: 88, end: 103, kind: .subcall)
    // A partially visible row whose elbow lies below the viewport cannot win.
    root.rootView = content(selected: hidden, project: 3)
    try await expectBranch(top: 0, end: 24)
    root.rootView = content(visibleJobs: false, selected: hidden, project: 3)
    try await poll {
      root.layoutSubtreeIfNeeded()
      return tracks(root).isEmpty
    }
    root.rootView = content(visibleJobs: false, selected: hidden, project: 3, revealEnd: true)
    try await expectBranch(top: 48, end: 118)
    root.rootView = content(enabled: false)
    try await poll {
      root.layoutSubtreeIfNeeded()
      return tracks(root).isEmpty
    }
  }

  @Test @MainActor func oneVisibleBranchPulsesUntilInputEvenWhenItsProjectNeedsAttention()
    async throws
  {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 1080, height: 900)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let main = MainWindow(size: frame.size, instance: .isolated(43), nativeWindow: native)
    defer { native.close() }
    let owner = WorkspaceSnapshot.Session.make(
      projectID: 2, lifecycle: AnyoneRunning.rawValue, coreID: 5)
    let source = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "A", root: "/tmp/A"), .init(id: 2, name: "B", root: "/tmp/B")],
      sessions: [
        .make(lifecycle: AnyoneRunning.rawValue, coreID: 1),
        .make(projectID: 2, lifecycle: AnyoneWaitingPermission.rawValue, coreID: 2),
        owner,
      ], runningCount: 2, focused: owner.id, appActive: true,
      subcallsBySession: [owner.id: [.make(session: owner.id)]])
    main.sidebarState.lowPower = false
    main.showSnapshot(
      source, selected: owner.id, collapsed: [], now: Date(), expandedSubcalls: [owner.id],
      preview: nil)
    let host = main.sidebarHost.view
    let root = try #require(native.contentView)
    root.layoutSubtreeIfNeeded()
    await Task.yield()
    if NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
      #expect(tracks(host).isEmpty)
      return
    }
    try await poll(
      until: {
        root.layoutSubtreeIfNeeded()
        return !tracks(host).isEmpty
      }, timeout: .seconds(10))
    #expect(tracks(host).count == 1)
    #expect(SidebarFlowView.period == 3.6)
    let route = try #require(tracks(host).first)
    func loopsOutsideRoute(_ layer: CALayer) -> [String] {
      if layer === route.layer { return [] }
      let local = (layer.animationKeys() ?? []).filter {
        layer.animation(forKey: $0)?.repeatCount == .infinity
      }
      return local + (layer.sublayers ?? []).flatMap(loopsOutsideRoute)
    }
    let sidebar = try #require(host.layer)
    #expect(loopsOutsideRoute(sidebar).isEmpty)
    let anchor = try #require(main.sidebarState.sessionAnchors.object(forKey: owner.id as NSUUID))
    let point = route.convert(CGPoint(x: 4, y: route.bounds.maxY - 4), to: anchor)
    #expect(abs(point.y - anchor.bounds.midY) <= 1)
    let child = try #require(source.subcallsBySession[owner.id]?.first)
    main.openSubcall(child)
    try #require(main.subcallDrawer != nil)
    #expect(!main.sidebarState.showsFlow(reduceMotion: false))
    main.subcallDrawer?.onClose?()
    #expect(!main.sidebarState.showsFlow(reduceMotion: false))
    try await poll(
      until: { main.sidebarState.showsFlow(reduceMotion: false) }, timeout: .seconds(10))
    native.noteWorkspaceInteraction()
    #expect(!main.sidebarState.showsFlow(reduceMotion: false))
    main.setCompanionMotion(false)
    #expect(!main.sidebarState.showsFlow(reduceMotion: false))
  }

  @Test @MainActor func flowWaitsForPreeditAndQueuedInputAndStopsDuringDragAndScrolling()
    async throws
  {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 840, height: 580)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let fixture = #"""
      #!/bin/sh
      printf '\033]7501;state=working:app=claude\007'
      exec /bin/cat
      """#
    try await withWorkspaceWindow(claude: fixture, nativeWindow: native) {
      main, workspace, project, _, _ in
      let terminal = try #require(main.terminal)
      let state = main.sidebarState
      state.lowPower = false
      _ = try await submit(.setAppActive(true), to: workspace)
      let agent = try #require(workspace.snapshot?.profiles.first { $0.agentKind == "claude" })
      let created = try await submit(
        .createSession(projectID: project.id, profileID: agent.id), to: workspace)
      guard case .session(let id) = created else { throw WorkspaceTestError.unexpectedOutcome }
      main.selectSession(id)
      native.contentView?.layoutSubtreeIfNeeded()
      _ = try await waitForBinding(id, view: terminal, workspace: workspace)
      try await poll { state.content.activity.working == [id] }
      let snapshot = try #require(main.snapshotValue)
      guard !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else {
        #expect(!state.showsFlow(reduceMotion: false))
        return
      }
      try await poll { state.showsFlow(reduceMotion: false) }
      terminal.setMarkedText("zhong", selectedRange: .init(), replacementRange: .init())
      try #require(terminal.hasMarkedText())
      #expect(!state.showsFlow(reduceMotion: false))
      try await Task.sleep(for: .milliseconds(1100))
      #expect(!state.showsFlow(reduceMotion: false))
      terminal.unmarkText()
      let gate = DispatchSemaphore(value: 0)
      defer { gate.signal() }
      terminal.enqueueInput { _ = gate.wait(timeout: .now() + 20) }
      try await poll(until: { terminal.onInputDrained != nil }, timeout: .seconds(10))
      #expect(!state.showsFlow(reduceMotion: false))
      gate.signal()
      try await poll { state.showsFlow(reduceMotion: false) }
      #expect(terminal.onInputDrained == nil && !terminal.hasPendingInput)

      @MainActor func send(_ type: NSEvent.EventType) throws {
        let event = try #require(
          NSEvent.mouseEvent(
            with: type, location: .zero, modifierFlags: [],
            timestamp: 1, windowNumber: native.windowNumber, context: nil, eventNumber: 0,
            clickCount: 1, pressure: 1))
        native.sendEvent(event)
      }
      try send(.leftMouseDragged)
      try #require(native.draggingSelection)
      #expect(!state.showsFlow(reduceMotion: false))
      try await Task.sleep(for: .milliseconds(1100))
      main.updateWorkspace(snapshot)
      #expect(!state.showsFlow(reduceMotion: false))
      try send(.leftMouseUp)
      #expect(!native.draggingSelection && !state.showsFlow(reduceMotion: false))
      try await poll { state.showsFlow(reduceMotion: false) }
      let source = try #require(CGEventSource(stateID: .privateState))
      let wheel = try #require(
        CGEvent(
          scrollWheelEvent2Source: source, units: .line, wheelCount: 1, wheel1: 1, wheel2: 0,
          wheel3: 0))
      native.sendEvent(try #require(NSEvent(cgEvent: wheel)))
      #expect(!state.showsFlow(reduceMotion: false))
      try await poll { state.showsFlow(reduceMotion: false) }
      main.openFind()
      try #require(!main.findBar.isHidden)
      #expect(!state.showsFlow(reduceMotion: false))
      main.findBar.dismiss(restoreFocus: true)
      #expect(!state.showsFlow(reduceMotion: false))
      try await poll { state.showsFlow(reduceMotion: false) }
      main.sidebarHost.rootView.openActivity(.working)
      try #require(main.panels.open[.activity] != nil)
      #expect(!state.showsFlow(reduceMotion: false))
      main.panels.close(.activity)
      #expect(!state.showsFlow(reduceMotion: false))
      try await poll { state.showsFlow(reduceMotion: false) }
      main.setCompanionMotion(false)
      #expect(!state.showsFlow(reduceMotion: false))
      main.setCompanionMotion(true)
      #expect(state.showsFlow(reduceMotion: false))
      native.key = false
      main.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification))
      #expect(!state.showsFlow(reduceMotion: false))
      main.updateWorkspace(snapshot)
      #expect(!state.showsFlow(reduceMotion: false))
    }
  }
}
