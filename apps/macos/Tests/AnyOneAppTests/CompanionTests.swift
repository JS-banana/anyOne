import AppKit
import CAnyoneCore
import QuartzCore
import Testing

@testable import AnyOneApp

@MainActor
struct CompanionTests {
  private let a = UUID()
  private let b = UUID()

  private func row(
    _ id: UUID, _ phase: UInt32, core: UInt64? = 10, unread: Bool = false, displaced: Bool = false,
    agent: String = "pi"
  ) -> WorkspaceSnapshot.Session {
    .init(
      id: id, projectID: 1, cwd: "/tmp", agentKind: agent, profileID: nil,
      model: nil, effort: nil, optionAsAlt: 0, title: nil, lifecycle: phase,
      unread: unread, coreID: core, exitCode: nil, exitSignal: nil, lastError: nil,
      visible: false, displaced: displaced, createdAt: .distantPast, lastActiveAt: .distantPast)
  }

  private func snapshot(
    _ sessions: [WorkspaceSnapshot.Session], focused: UUID? = nil, active: Bool = true
  ) -> WorkspaceSnapshot {
    .init(
      projects: [.init(id: 1, name: "Demo", root: "/tmp")], profiles: [], sessions: sessions,
      runningCount: 0, preventSleep: false, focused: focused, appActive: active,
      environmentRefresh: nil)
  }

  @Test func noticesShowOnlyAllowedLabelsAndAreBoundToTheOriginalAttachment() throws {
    let done = row(a, AnyoneReady.rawValue, unread: true)
    let waiting = row(b, AnyoneWaitingPermission.rawValue, core: 20)
    let batch = snapshot([done, waiting])
    let now = Date()
    let notice = try #require(CompanionNotice(.waiting(b), in: batch, now: now))
    #expect(notice.cue?.id == b && notice.pose == .waiting)
    #expect(notice.message == "pi 等你确认权限")
    let finished = try #require(CompanionNotice(.finished(a, 720), in: batch, now: now))
    #expect(finished.message == "pi 已完成 · 12 分钟" && finished.pose == .finished)
    #expect(CompanionNotice(.finished(a, 720), in: snapshot([done], focused: a), now: now) == nil)
    let replaced = row(b, AnyoneWaitingPermission.rawValue, core: 21)
    #expect(CompanionNotice(.waiting(b), in: snapshot([replaced]), now: now) != notice)
    let invalid = row(b, AnyoneWaitingAuth.rawValue, agent: "do not display /path")
    #expect(CompanionNotice(.waiting(b), in: snapshot([invalid]), now: now) == nil)
    let pending = WorkspaceSidebarContent(snapshot: snapshot([done]))
    #expect(pending.activity.next == a && pending.activity.label == "1 未读")
    let active = WorkspaceSidebarContent(snapshot: batch)
    #expect(active.activity.next == b)
  }

  @Test func manualLocationKeepsTheSelectedSessionEvenWhenAnotherNeedsInput() {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 800, height: 540), terminal: TerminalView(argv: []))
    defer { main.window.close() }
    let source = snapshot(
      [row(a, AnyoneReady.rawValue), row(b, AnyoneWaitingPermission.rawValue, core: 20)],
      focused: a)
    main.showSnapshot(source, selected: a, collapsed: [1], now: Date(), preview: nil)
    for enabled in [false, true] {
      main.setSidebarPreferences(
        .init(companionMotion: enabled, collapsed: [1]), persist: false)
      let revision = main.selectionRevision
      main.performCompanionAction(.locate)
      #expect(main.selection == a)
      #expect(main.selectionRevision == revision)
      #expect(main.visibleSessionIDs.contains(a))
    }
    main.jumpToActivity()
    #expect(main.selection == b)
  }

  @Test func jumpLeavesAnInProgressCompositionAndSelectionAlone() throws {
    _ = NSApplication.shared
    let input = TerminalView(argv: [])
    let main = MainWindow(size: NSSize(width: 800, height: 540), terminal: input)
    defer { main.window.close() }
    let source = snapshot(
      [row(a, AnyoneReady.rawValue), row(b, AnyoneWaitingQuestion.rawValue, core: 20)], focused: a)
    main.showSnapshot(source, selected: a, collapsed: [], now: Date(), preview: nil)
    #expect(main.nextActivity == b)
    input.setMarkedText(
      "zhong", selectedRange: .init(location: 5, length: 0), replacementRange: .init())
    try #require(input.hasMarkedText())
    let revision = main.selectionRevision
    let other = try #require(WorkspaceSidebarContent(snapshot: source).bridge.last)
    main.visitBridge(other)
    main.performCompanionAction(.waiting)
    main.performCompanionAction(.locate)
    #expect(main.selection == a && input.hasMarkedText())
    main.jumpToActivity()
    #expect(main.selection == a && main.selectionRevision == revision)
    #expect(input.hasMarkedText() && main.nextActivity == nil)
    input.unmarkText()
    main.jumpToActivity()
    #expect(main.selection == b)
  }

  @Test func aNewUnreadResultCanShareTheRailWithAnActiveChild() {
    var parent = row(a, AnyoneReady.rawValue, unread: true)
    parent.extraRunningSubcalls = 1
    let result = snapshot([parent])
    let activity = WorkspaceSidebarContent(snapshot: result).activity
    #expect(activity.working == [a])
    #expect(activity.completed == [a])
    #expect(activity.label == "1 未读" && activity.next == a)
    let cue = CompanionNotice(.finished(a, 130), in: result, now: Date())?.cue
    #expect(cue?.id == a && cue?.mood == .finished)
  }

  @Test func shellFeedbackFollowsItsForegroundAgentWithoutClaimingUnreadResults() {
    let base = row(a, AnyoneReady.rawValue, agent: "shell")
    var shell = base
    shell.shellAgent = .init(kind: "pi", status: AnyoneRunning.rawValue)
    let running = snapshot([shell])
    #expect(WorkspaceSidebarContent(snapshot: running).activity.working == [a])
    shell.shellAgent = .init(kind: "pi", status: AnyoneWaitingPermission.rawValue)
    let prompt = snapshot([shell])
    #expect(WorkspaceSidebarContent(snapshot: prompt).activity.waiting == [a])
    #expect(CompanionNotice(.waiting(a), in: prompt, now: Date())?.message == "pi 等你确认权限")
    let returned = snapshot([base])
    #expect(WorkspaceSidebarContent(snapshot: returned).activity.next == nil)
    #expect(CompanionNotice(.waiting(a), in: returned, now: Date()) == nil)
  }

  @Test func staleAndDisplacedTargetsCannotBeRevealed() {
    for session in [
      row(a, AnyoneWaitingQuestion.rawValue, core: nil),
      row(a, AnyoneWaitingQuestion.rawValue, displaced: true), row(a, AnyoneReady.rawValue),
      row(a, AnyoneDormant.rawValue, unread: true), row(b, AnyoneWaitingPermission.rawValue),
    ] {
      #expect(CompanionNotice(.waiting(a), in: snapshot([session]), now: Date()) == nil)
    }
  }

  @Test func quotaNoticeIsCopiedBeforeAnotherSnapshotAndNeverIdentifiesTheAccount() throws {
    let now = Date()
    var sample = snapshot([])
    let limit = WorkspaceSnapshot.Quota(
      agentKind: "agy", accountID: 9402, window: "3p-5h",
      usedPercent: 89, resetsAt: now.addingTimeInterval(7200), observedAt: now)
    sample.quotas = [limit]
    var raw = AnyoneCompanionSnapshot()
    raw.kind = AnyoneCompanionLowQuota.rawValue
    let event = try #require(CompanionEvent(raw, quotas: sample.quotas))
    let notice = try #require(CompanionNotice(event, in: sample, now: now))
    #expect(notice.headline == "agy 第三方 5h 剩 11%" && notice.pose == .low)
    #expect(notice.detail.contains("重置") && !notice.message.contains("9402"))
    raw.quota_index = 8
    #expect(CompanionEvent(raw, quotas: sample.quotas) == nil)
    #expect(CompanionNotice(event, in: sample, now: now.addingTimeInterval(7200)) == nil)
    sample.quotas = []
    #expect(CompanionNotice(event, in: sample, now: now) == nil)
  }

  @Test func overviewKeepsCountersIndependentOfCollapsedRows() {
    _ = NSApplication.shared
    var sample = snapshot([
      row(a, AnyoneRunning.rawValue), row(b, AnyoneWaitingQuestion.rawValue, core: 20),
    ])
    sample.completedToday = 7
    sample.completedYesterday = 4
    let sidebar = WorkspaceSidebarContent(snapshot: sample, collapsed: [1])
    let panel = CompanionOverview(
      activity: sidebar.activity, snapshot: sample, display: .init(), recap: false, now: Date())
    #expect(panel.today == 7 && panel.yesterday == nil && panel.pools.isEmpty)
    #expect(panel.activity.waiting == [b] && panel.activity.working == [a])
    let main = MainWindow(size: .init(width: 840, height: 580))
    defer { main.window.close() }
    main.showSnapshot(sample, selected: a, collapsed: [1], now: Date(), preview: nil)
    main.performCompanionAction(.waiting)
    #expect(main.selection == b && main.visibleSessionIDs.contains(b))
    main.performCompanionAction(.running)
    #expect(main.selection == a)
    main.setCompanionVisible(false)
    main.performCompanionAction(.waiting)
    #expect(main.selection == a)
  }

  @Test func bridgeKeepsProjectOrderAndExcludesUnavailableSessions() throws {
    let shell = row(UUID(), AnyoneReady.rawValue, agent: "shell")
    var temporary = row(UUID(), AnyoneReady.rawValue, agent: "shell")
    temporary.shellAgent = .init(kind: "pi", status: AnyoneRunning.rawValue)
    let rows = [
      row(a, AnyoneWaitingQuestion.rawValue), shell, row(UUID(), AnyoneExited.rawValue),
      row(UUID(), AnyoneDormant.rawValue), row(UUID(), AnyoneClosing.rawValue),
      row(UUID(), AnyoneRunning.rawValue, displaced: true), temporary,
      row(b, AnyoneReady.rawValue, unread: true),
    ]
    let content = WorkspaceSidebarContent(snapshot: snapshot(rows), collapsed: [1])
    #expect(content.visibleSessions.isEmpty)
    #expect(content.bridge.map(\.id) == [a, temporary.id, b])
    #expect(content.bridge.map(\.status) == [.waiting, .working, .completed])
    #expect(content.bridge.first?.help.contains("等你回答提问") == true)
    #expect(WorkspaceSidebarContent(snapshot: snapshot(rows), showCompanion: false).bridge.isEmpty)
  }

  @Test func crowdedBridgeCyclesWithinStatusAndRevealsFoldedRows() throws {
    _ = NSApplication.shared
    let ids = (0..<18).map { _ in UUID() }
    let rows = ids.enumerated().map { index, id in
      row(id, index.isMultiple(of: 3) ? AnyoneRunning.rawValue : AnyoneWaitingQuestion.rawValue)
    }
    let small = WorkspaceSidebarContent(snapshot: snapshot(Array(rows.prefix(16))))
    #expect(small.bridge.count == 16)
    let full = snapshot(rows)
    let groups = WorkspaceSidebarContent(snapshot: full, collapsed: [1]).bridge
    #expect(groups.map(\.status) == [.working, .waiting])
    #expect(groups.map { $0.members.count } == [6, 12])
    let group = try #require(groups.first)
    #expect(group.target(after: ids[15]) == ids[0])
    let main = MainWindow(size: NSSize(width: 760, height: 550), instance: .isolated(42))
    defer { main.window.close() }
    main.showSnapshot(full, selected: nil, collapsed: [1], now: Date(), preview: nil)
    main.visitBridge(group)
    #expect(main.selection == ids[0] && main.visibleSessionIDs == ids)
    main.visitBridge(group)
    #expect(main.selection == ids[3])
    main.setCompanionVisible(false)
    main.visitBridge(group)
    #expect(!main.showsCompanion && main.selection == ids[3])
    main.setCompanionVisible(true)
    main.updateWorkspace(snapshot([row(ids[0], AnyoneDormant.rawValue), rows[3]]))
    main.visitBridge(group)
    #expect(main.selection == ids[3])
  }

  @Test func collapsedGuideUsesTheProjectAndSkipsMotionDuringComposition() throws {
    _ = NSApplication.shared
    let window = WorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 800, height: 540), styleMask: .borderless,
      backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    defer { window.close() }
    let host = try #require(window.contentView)
    let dock = CompanionView(frame: NSRect(x: 132, y: 500, width: 36, height: 36))
    let project = NSView(frame: NSRect(x: 9, y: 388, width: 280, height: 38))
    let rowAnchor = NSView(frame: NSRect(x: 14, y: 220, width: 270, height: 52))
    for view in [dock, project, rowAnchor] { host.addSubview(view) }
    let sidebar = SidebarState()
    sidebar.lowPower = false
    sidebar.content = .init(
      snapshot: snapshot([row(a, AnyoneWaitingQuestion.rawValue)]), collapsed: [1])
    sidebar.companion = dock
    sidebar.sessionAnchors.setObject(rowAnchor, forKey: a as NSUUID)
    sidebar.projectAnchors.setObject(project, forKey: 1)
    let guide = CompanionGuide()
    let cue = CompanionCue(id: a, project: 1, mood: .waiting)
    #expect(
      guide.present(cue, in: window, sidebar: sidebar, terminal: nil, selected: nil, preview: true))
    #expect((host.subviews.last as? SidebarFlowView)?.destination == CGPoint(x: 10, y: 133))
    guide.cancel()
    sidebar.lowPower = true
    #expect(!guide.present(cue, in: window, sidebar: sidebar, terminal: nil, selected: nil))
    sidebar.lowPower = false
    let input = TerminalView(argv: [])
    input.setMarkedText(
      "ni", selectedRange: .init(location: 2, length: 0), replacementRange: .init())
    #expect(!guide.present(cue, in: window, sidebar: sidebar, terminal: input, selected: nil))
    #expect(guide.current == nil)
  }

  @Test func onlyAnExplicitClickCanPointIntoTheTerminal() throws {
    _ = NSApplication.shared
    let window = WorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 950, height: 500), styleMask: .borderless,
      backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    defer { window.close() }
    let host = try #require(window.contentView)
    let dock = CompanionView(frame: NSRect(x: 9, y: 410, width: 46, height: 46))
    let terminal = TerminalView(argv: [])
    terminal.frame = NSRect(x: 300, y: 0, width: 650, height: 460)
    host.addSubview(dock)
    host.addSubview(terminal)
    var frame = AnyoneFrame()
    frame.cursor.visible = true
    frame.cursor.x = 39
    frame.cursor.y = 8
    let metrics = CellMetrics(
      advance: 8.1, pointSize: 14, ascent: 10.5, descent: 2.2, leading: 1,
      underlinePosition: -1.5, underlineThickness: 0.7, xHeight: 7, scale: 2)
    let cursor = TerminalCursorGeometry(
      frame: frame, metrics: metrics, scale: 2, textFace: TerminalFonts(scale: 2).textFace)
    terminal.updateInputGeometry(cursor)
    let sidebar = SidebarState()
    sidebar.companion = dock
    let row = NSView(frame: NSRect(x: 14, y: 210, width: 270, height: 52))
    host.addSubview(row)
    sidebar.sessionAnchors.setObject(row, forKey: a as NSUUID)
    let guide = CompanionGuide()
    var cue = CompanionCue(id: a, project: 1, mood: .waiting)
    func point(drawer: NSView? = nil) throws -> CGPoint {
      guide.present(
        cue, in: window, sidebar: sidebar, terminal: terminal, selected: a, drawer: drawer,
        preview: true)
      let view = try #require(host.subviews.last as? SidebarFlowView)
      return try #require(view.destination)
    }
    let automatic = try point()
    #expect(automatic.x < terminal.frame.minX)
    cue.locateInput = true
    let manual = try point()
    #expect(manual.x > terminal.frame.minX)
    #expect(manual.x < terminal.frame.minX + CGFloat(metrics.inset.x) / 2)
    #expect(manual.y == host.bounds.height - terminal.frame.maxY + cursor.cellFromTop.midY)
    #expect(automatic.y == host.bounds.height - row.frame.midY)
    let drawer = NSView(frame: NSRect(x: 850, y: 0, width: 100, height: 460))
    host.addSubview(drawer)
    #expect(try point(drawer: drawer) == manual)
    drawer.frame = NSRect(x: 400, y: 0, width: 550, height: 460)
    #expect(try point(drawer: drawer) == automatic)
    #expect(drawer.superview === host && !drawer.isHidden)
    guide.cancel()
    #expect(guide.current == nil && !dock.isHidden)
  }

  @Test func theLastQueuedInputResumesTheBridgeOnceWithoutANewSnapshot() async throws {
    _ = NSApplication.shared
    let terminal = TerminalView(argv: [])
    terminal.enqueueInput {}
    terminal.enqueueInput {}
    #expect(terminal.hasPendingInput)
    var resumed = 0
    terminal.onInputDrained = {
      #expect(!terminal.hasPendingInput)
      resumed += 1
    }
    let deadline = ContinuousClock.now + .seconds(3)
    while terminal.hasPendingInput && .now < deadline {
      try await Task.sleep(for: .milliseconds(5))
    }
    #expect(resumed == 1 && terminal.onInputDrained == nil)
  }

  @Test func journeyStaysInTheRailAndDoesNotTakeFocusOrEvents() throws {
    _ = NSApplication.shared
    let window = WorkspaceWindow(
      contentRect: NSRect(x: 0, y: 0, width: 800, height: 560), styleMask: .borderless,
      backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    defer { window.close() }
    let host = try #require(window.contentView)
    let dock = CompanionView(frame: NSRect(x: 9, y: 494, width: 46, height: 46))
    dock.display(.waiting)
    let target = NSView(frame: NSRect(x: 14, y: 202, width: 270, height: 52))
    let text = NSTextView(frame: NSRect(x: 300, y: 0, width: 400, height: 400))
    for view in [dock, target, text] { host.addSubview(view) }
    try #require(window.makeFirstResponder(text))
    let sidebar = SidebarState()
    let source = snapshot([row(a, AnyoneWaitingQuestion.rawValue)])
    sidebar.content = WorkspaceSidebarContent(snapshot: source)
    sidebar.lowPower = false
    sidebar.companion = dock
    sidebar.sessionAnchors.setObject(target, forKey: a as NSUUID)
    let guide = CompanionGuide()
    let cue = CompanionCue(id: a, project: 1, mood: .waiting)
    guide.present(cue, in: window, sidebar: sidebar, terminal: nil, selected: nil)
    let light = try #require(host.subviews.last as? SidebarFlowView)
    #expect(window.firstResponder === text && !dock.isHidden && guide.current == cue)
    #expect(light.hitTest(NSPoint(x: 18, y: 228)) == nil)
    #expect(light.destination == CGPoint(x: 40, y: 332))
    let pulse = try #require(light.layer?.sublayers?.first)
    let animation = try #require(pulse.animation(forKey: "hint"))
    #expect(animation.repeatCount == 0 && animation.duration == SidebarFlowView.hintDuration)
    #expect(animation.preferredFrameRateRange.maximum <= 30)
    #expect(dock.artwork?.root.animationKeys()?.isEmpty != false)
    let start = try #require(dock.artwork?.face.animation(forKey: "look")?.beginTime)
    dock.display(.finished)
    #expect(dock.artwork?.face.animation(forKey: "look")?.beginTime == start)
    sidebar.companionMotion = false
    guide.cancel()
    #expect(!guide.present(cue, in: window, sidebar: sidebar, terminal: nil, selected: nil))
    #expect(light.superview == nil && guide.current == nil && !dock.isHidden)
    #expect(dock.artwork?.face.animationKeys()?.isEmpty != false)
    #expect(window.firstResponder === text && dock.hitTest(.zero) == nil)
    sidebar.companionMotion = true
    target.isHidden = true
    guide.present(cue, in: window, sidebar: sidebar, terminal: nil, selected: nil)
    #expect(guide.current == nil)
  }
}
