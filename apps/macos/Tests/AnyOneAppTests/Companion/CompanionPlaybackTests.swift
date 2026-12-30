import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

@MainActor
struct CompanionPlaybackTests {
  private let a = UUID(), b = UUID(), c = UUID()

  private func workspace(
    _ status: UInt32, unread: Bool = false, version: UInt64 = 1,
    event: CompanionEvent? = nil
  ) -> WorkspaceSnapshot {
    var target = WorkspaceSnapshot.Session.make(
      id: b, projectID: 2, agentKind: "pi", lifecycle: status, unread: unread, coreID: 22)
    target.runUS = 42
    target.readVersion = version
    var source = WorkspaceSnapshot.make(
      projects: [
        .init(id: 1, name: "Alpha", root: "/tmp/A"), .init(id: 2, name: "Beta", root: "/tmp/B"),
        .init(id: 3, name: "Gamma", root: "/tmp/C"),
      ],
      sessions: [.make(id: a, coreID: 11), target, .make(id: c, projectID: 3, coreID: 33)],
      focused: a, appActive: true, subcallsBySession: [c: [.make(session: c)]])
    source.companionEvent = event
    return source
  }

  private func window(_ terminal: TerminalView? = nil) -> MainWindow {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 1024, height: 780)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let main = MainWindow(
      size: frame.size, terminal: terminal, instance: .isolated(getpid()), nativeWindow: native)
    main.sidebarState.lowPower = false
    main.showSnapshot(
      workspace(AnyoneReady.rawValue), selected: a, collapsed: [2], now: Date(), preview: nil)
    native.contentView?.layoutSubtreeIfNeeded()
    return main
  }

  @Test func staleReadAndSubcallVersionsInvalidateTheBubble() throws {
    let now = Date()
    var source = workspace(AnyoneWaitingQuestion.rawValue)
    let wait = try #require(CompanionNotice(.waiting(b), in: source, now: now))
    #expect(wait.message == "pi 等你回答提问")
    source = workspace(AnyoneWaitingQuestion.rawValue, version: 2)
    #expect(CompanionNotice(.waiting(b), in: source, now: now) != wait)
    source.subcallsBySession[c] = [
      .make(session: c, warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    ]
    let hear = try #require(CompanionNotice(.stalled(c, 1), in: source, now: now))
    #expect(hear.detail == "可能在等输入")
    source.subcallsBySession[c]?[0].pendingWarning &+= 1
    #expect(CompanionNotice(.stalled(c, 1), in: source, now: now) != hear)
  }

  @Test func aWaitingEdgeMissedDuringPreeditCannotBeReplayedByTheSameSnapshot() async throws {
    _ = NSApplication.shared
    let input = TerminalView(argv: [])
    let main = window(input)
    defer { main.window.close() }
    let stage = try #require(main.sidebarState.companion)
    if !MotionTokens.reduceMotion {
      stage.play(.grow)
      try #require(stage.action == .grow)
      stage.advance(to: stage.started + 2.2)
      #expect(stage.isPlaying)
    }
    let original = input.frame
    let revision = main.selectionRevision
    let mark = NSRange(location: 3, length: 1)
    input.setMarkedText("小卷zhu", selectedRange: mark, replacementRange: .init())
    try #require(input.hasMarkedText())
    #expect(!stage.isPlaying)
    let request = workspace(AnyoneWaitingPermission.rawValue, event: .waiting(b))
    main.updateWorkspace(request)
    main.window.contentView?.layoutSubtreeIfNeeded()
    #expect(main.sidebarState.content.activity.waiting == [b])
    #expect(main.sidebarState.content.activity.working == [c])
    #expect(main.sidebarState.notice == nil && stage.pose == .waiting)
    #expect(input.hasMarkedText() && input.selectedRange() == mark)
    #expect(main.selection == a && main.selectionRevision == revision && input.frame == original)
    input.unmarkText()
    main.updateWorkspace(request)
    try await Task.sleep(for: .milliseconds(1150))
    #expect(main.sidebarState.notice == nil)
    main.updateWorkspace(workspace(AnyoneReady.rawValue))
    main.updateWorkspace(
      workspace(AnyoneWaitingPermission.rawValue, version: 2, event: .waiting(b)))
    try await poll { main.sidebarState.notice?.event == .waiting(b) }
    if !MotionTokens.reduceMotion {
      #expect(stage.action == .ask)
      let start = stage.started
      main.updateWorkspace(
        workspace(AnyoneWaitingPermission.rawValue, version: 2, event: .waiting(b)))
      #expect(stage.started == start)
    }
    let point = try #require(main.sidebarState.content.bridge.first { $0.id == 2 })
    main.visitBridge(point)
    #expect(main.selection == a && main.selectionRevision == revision)
    #expect(main.visibleSessionIDs.contains(b))
    if !MotionTokens.reduceMotion { #expect(stage.action == .find) }
    main.updateWorkspace(
      workspace(AnyoneReady.rawValue, unread: true, version: 3, event: .finished(b, 180)))
    try await poll { main.sidebarState.notice?.event == .finished(b, 180) }
    if !MotionTokens.reduceMotion { #expect(stage.action == .mail) }
    #expect(main.sidebarState.content.activity.completed == [b])
    #expect(main.sidebarState.content.activity.working == [c])
    main.updateWorkspace(workspace(AnyoneReady.rawValue, version: 3))
    main.window.contentView?.layoutSubtreeIfNeeded()
    #expect(main.sidebarState.notice == nil && stage.pose == .working)
    #expect(!stage.isPlaying)
    #expect(input.frame == original && main.selection == a)
  }

  @Test func aWithdrawnButtonCannotOpenOrDismissTheNextIdenticallyNamedReminder() throws {
    let main = window()
    defer { main.window.close() }
    main.setCompanionMotion(false)
    let companion = try #require(panel(CompanionController.self, in: main))
    // Keep both clicks on the same main-actor turn. Under load a poll can
    // miss the entire five-second lifetime of a correctly presented notice.
    func present(version: UInt64) throws -> CompanionNotice {
      let snapshot = workspace(AnyoneWaitingPermission.rawValue, version: version)
      main.updateWorkspace(snapshot)
      let notice = try #require(CompanionNotice(.waiting(b), in: snapshot, now: main.clock()))
      companion.present(notice)
      return try #require(main.sidebarState.notice)
    }

    let old = try present(version: 1)
    let key = main.sidebarState.noticeID
    main.updateWorkspace(workspace(AnyoneReady.rawValue))
    try #require(main.sidebarState.notice == nil)
    let current = try present(version: 2)
    #expect(old.message == current.message && old != current)
    #expect(main.sidebarState.noticeID != key)
    main.sidebarHost.rootView.openNotice(old)
    #expect(main.selection == a && main.sidebarState.notice == current)
    main.sidebarHost.rootView.openNotice(current)
    #expect(main.selection == b && main.sidebarState.notice == nil)
  }

  @Test func aHiddenOrInactiveWindowDoesNotSaveAnEventForLater() async throws {
    let main = window()
    defer { main.window.close() }
    let source = workspace(AnyoneWaitingAuth.rawValue, event: .waiting(b))
    let window = try #require(main.window as? VisibleWorkspaceWindow)
    window.key = false
    main.updateWorkspace(source)
    window.key = true
    main.updateWorkspace(source)
    await Task.yield()
    #expect(main.sidebarState.notice == nil)
    main.setCompanionVisible(false)
    let next = workspace(AnyoneWaitingQuestion.rawValue, version: 2, event: .waiting(b))
    main.updateWorkspace(next)
    main.setCompanionVisible(true)
    main.updateWorkspace(next)
    try await Task.sleep(for: .milliseconds(40))
    #expect(main.sidebarState.notice == nil)
    #expect(main.sidebarState.content.activity.waiting == [b])
  }

  @Test func workStartsOnlyAtObservedEdgesAndReattachmentIsSilent() {
    let id = a
    func content(_ phase: UInt32, core: UInt64 = 22, calls: [UInt64] = [], unread: Bool = false)
      -> WorkspaceSidebarContent
    {
      let session = WorkspaceSnapshot.Session.make(
        id: id, lifecycle: phase, unread: unread, coreID: core)
      return WorkspaceSidebarContent(
        snapshot: .make(
          projects: [.init(id: 1, name: "One", root: "/tmp/one")], sessions: [session],
          subcallsBySession: [id: calls.map { .make(id: $0, session: id) }]))
    }
    let ready = content(AnyoneReady.rawValue)
    let active = content(AnyoneRunning.rawValue)
    let team = content(AnyoneRunning.rawValue, calls: [1, 2])
    #expect(active.action(since: ready) == .keys)
    #expect(team.action(since: active) == .team)
    #expect(active.action(since: team) == nil)
    #expect(team.action(since: team) == nil)
    #expect(content(AnyoneRunning.rawValue, core: 45, calls: [3]).action(since: team) == nil)
    #expect(content(AnyoneReady.rawValue, calls: [1], unread: true).companionPose == .finished)
    #expect(content(AnyoneReady.rawValue, calls: [1]).companionPose == .working)
    #expect(content(AnyoneDormant.rawValue).action(since: ready) == .nap)
    #expect(ready.companionPose == .idle)
  }

  @Test func onlyOneFrameClockAndNoRepaintOnceStill() async throws {
    let main = window()
    defer { main.window.close() }
    let dock = try #require(main.sidebarState.companion)
    dock.play(.grow)
    let first = try #require(dock.artwork)
    dock.advance(to: dock.started + 0.001)
    #expect(first === dock.artwork)
    let tick = 1 / MotionTokens.companionFPS
    dock.advance(to: dock.started + tick - 0.001)
    let second = try #require(dock.artwork)
    #expect(first !== second)
    dock.advance(to: dock.started + tick + 0.001)
    #expect(dock.artwork === second)
    dock.advance(to: dock.started + 1.5)
    #expect(first !== dock.artwork)
    dock.play(.find, targetX: 42)
    dock.advance(to: dock.started + 3)
    #expect(!dock.isPlaying && dock.action == nil)
    let still = try #require(dock.artwork)
    dock.display(dock.pose)
    dock.advance(to: dock.started + 10)
    try await Task.sleep(for: .milliseconds(115))
    #expect(still === dock.artwork)
    dock.play(.grow)
    main.setCompanionMotion(false)
    #expect(!dock.isPlaying && dock.action == nil)
    main.setCompanionMotion(true)
    #expect(!dock.isPlaying)
    dock.play(.grow)
    main.setCompanionVisible(false)
    #expect(!dock.isPlaying)
  }

  @Test func aLiveReminderInterruptsAnExplicitWalkAndDoesNotResumeIt() async throws {
    let main = window()
    defer { main.window.close() }
    let state = main.sidebarState
    let stage = try #require(state.companion)
    guard !MotionTokens.reduceMotion else { return }
    main.sidebarHost.rootView.stroll()
    try #require(stage.isWandering && state.wandering)
    let anchor = stage.frame
    for _ in 0..<12 {
      let action = try #require(stage.action)
      #expect(action.isLeisure && stage.isWandering && state.notice == nil)
      stage.advance(to: stage.started + 2)
      stage.advance(to: stage.started + action.timing.duration + 0.01)
    }
    main.updateWorkspace(workspace(AnyoneWaitingPermission.rawValue, event: .waiting(b)))
    try await poll { state.notice != nil }
    #expect(!state.wandering && !stage.isWandering && stage.action == .ask)
    #expect(stage.frame == anchor && main.selection == a)
    main.window.noteWorkspaceInteraction()
    #expect(!stage.isPlaying && state.notice == nil)
    main.updateWorkspace(workspace(AnyoneReady.rawValue))
    #expect(!stage.isWandering && !stage.isPlaying)
  }

  @Test func theKeyboardAndAccessibilityMenuRespectTheSameVisibilityAndInputGuards() throws {
    _ = NSApplication.shared
    let terminal = TerminalView(argv: [])
    let main = window(terminal)
    defer { main.window.close() }
    let stage = try #require(main.sidebarState.companion)
    #expect(stage.accessibilityRole() == .button)
    #expect(stage.accessibilityLabel() == "小卷，查看此刻")
    let menu = try #require(stage.menuProvider())
    let overview = try #require(menu.item(withTitle: "查看此刻"))
    let locate = try #require(menu.item(withTitle: "定位当前会话"))
    let motion = try #require(menu.item(withTitle: "伙伴动效"))
    #expect(
      overview.keyEquivalent == "j" && overview.keyEquivalentModifierMask == [.option, .command])
    #expect(main.validateMenuItem(overview) && main.validateMenuItem(locate))
    #expect(main.validateMenuItem(motion) && motion.state == .on)
    main.setCompanionMotion(false)
    #expect(main.validateMenuItem(motion) && motion.state == .off)
    #expect(main.validateMenuItem(overview))
    terminal.setMarkedText(
      "zhong", selectedRange: NSRange(location: 5, length: 0), replacementRange: .init())
    #expect(!main.validateMenuItem(overview) && !main.validateMenuItem(locate))
    #expect(!main.perform(.companion))
    #expect(main.panels.open.isEmpty && terminal.hasMarkedText())
    terminal.unmarkText()
    main.setCompanionVisible(false)
    #expect(!main.validateMenuItem(overview) && !main.validateMenuItem(locate))
    #expect(!main.validateMenuItem(motion))
  }

  @Test func resumingTheDisplayAloneDoesNotResumeAnInactiveSession() async throws {
    let main = window()
    defer { main.window.close() }
    let stage = try #require(main.sidebarState.companion)
    let controller = CompanionController(main: main)
    let initial = controller.allowsMotion
    let notice = try #require(
      CompanionNotice(
        .waiting(b),
        in: workspace(AnyoneWaitingQuestion.rawValue), now: Date()))
    controller.present(notice)
    controller.availabilityChanged(NSWorkspace.willSleepNotification)
    controller.availabilityChanged(NSWorkspace.sessionDidResignActiveNotification)
    controller.availabilityChanged(NSWorkspace.screensDidSleepNotification)
    #expect(!controller.allowsMotion && !stage.isPlaying && main.sidebarState.notice == nil)
    controller.availabilityChanged(NSWorkspace.didWakeNotification)
    controller.availabilityChanged(NSWorkspace.screensDidWakeNotification)
    #expect(!controller.allowsMotion && !main.sidebarState.animateFlow)
    controller.availabilityChanged(NSWorkspace.screensDidWakeNotification)
    #expect(!controller.allowsMotion)
    controller.availabilityChanged(NSWorkspace.sessionDidBecomeActiveNotification)
    #expect(controller.allowsMotion == initial && !stage.isPlaying)
    #expect(main.sidebarState.notice == nil)
    main.sidebarState.lowPower = true
    stage.play(.kite)
    controller.updateFlow()
    #expect(!controller.allowsMotion && !stage.isPlaying && !main.sidebarState.animateFlow)
    main.sidebarState.lowPower = false
    controller.updateFlow()
    #expect(!stage.isPlaying && main.sidebarState.notice == nil)
  }
}
