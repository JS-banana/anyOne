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

  @Test func aNewRequestWinsOverACompletionAndIsNotRepeated() {
    let previous = snapshot([
      row(a, AnyoneRunning.rawValue), row(b, AnyoneRunning.rawValue, core: 20),
    ])
    let done = row(a, AnyoneReady.rawValue, unread: true)
    let waiting = row(b, AnyoneWaitingPermission.rawValue, core: 20)
    let batch = snapshot([done, waiting])
    let cue = CompanionCue.next(in: batch, after: previous)
    #expect(cue?.id == b && cue?.mood == .waiting)
    #expect(CompanionCue.next(in: batch, after: batch) == nil)
    #expect(CompanionCue.next(in: batch, after: nil) == nil)
    #expect(CompanionCue.next(in: batch, after: snapshot(previous.sessions, active: false)) == nil)
    #expect(
      CompanionCue.next(in: snapshot([done, waiting], active: false), after: previous) == nil)
    #expect(CompanionCue.next(in: snapshot([done], focused: a), after: previous) == nil)
    #expect(CompanionCue.next(in: snapshot([done]), after: previous)?.mood == .finished)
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
      main.showCompanion()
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
    main.jumpToActivity()
    #expect(main.selection == a && main.selectionRevision == revision)
    #expect(input.hasMarkedText() && main.nextActivity == nil)
    input.unmarkText()
    main.jumpToActivity()
    #expect(main.selection == b)
  }

  @Test func aNewUnreadResultCanShareTheRailWithAnActiveChild() {
    let prior = snapshot([row(a, AnyoneReady.rawValue)])
    var parent = row(a, AnyoneReady.rawValue, unread: true)
    parent.extraRunningSubcalls = 1
    let result = snapshot([parent])
    let activity = WorkspaceSidebarContent(snapshot: result).activity
    #expect(activity.working == [a])
    #expect(activity.completed == [a])
    #expect(activity.label == "1 未读" && activity.next == a)
    // A short turn can start and finish between two sidebar snapshots.
    let cue = CompanionCue.next(in: result, after: prior)
    #expect(cue?.id == a && cue?.mood == .finished)
    #expect(CompanionCue.next(in: result, after: result) == nil)
    #expect(CompanionCue.next(in: result, after: nil) == nil)
    #expect(CompanionCue.next(in: snapshot([parent], focused: a), after: prior) == nil)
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
    #expect(CompanionCue.next(in: prompt, after: running)?.mood == .waiting)
    #expect(CompanionCue.next(in: prompt, after: prompt) == nil)
    let returned = snapshot([base])
    #expect(WorkspaceSidebarContent(snapshot: returned).activity.next == nil)
    #expect(CompanionCue.next(in: returned, after: running) == nil)
    #expect(CompanionCue.next(in: returned, after: prompt) == nil)
  }

  @Test func aDifferentAttachmentOrDisplacedSessionCannotSendTheCompanion() {
    let old = snapshot([row(a, AnyoneRunning.rawValue)])
    for session in [
      row(a, AnyoneWaitingQuestion.rawValue, core: nil),
      row(a, AnyoneWaitingAuth.rawValue, core: 19),
      row(a, AnyoneWaitingQuestion.rawValue, displaced: true), row(a, AnyoneReady.rawValue),
      row(a, AnyoneDormant.rawValue, unread: true), row(b, AnyoneWaitingPermission.rawValue),
    ] {
      #expect(CompanionCue.next(in: snapshot([session]), after: old) == nil)
    }
    let displaced = snapshot([row(a, AnyoneRunning.rawValue, displaced: true)])
    #expect(
      CompanionCue.next(in: snapshot([row(a, AnyoneWaitingQuestion.rawValue)]), after: displaced)
        == nil)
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
    let guide = CompanionGuide()
    var cue = CompanionCue(id: a, project: 1, mood: .waiting)
    func point() throws -> CGPoint {
      guide.present(
        cue, in: window, sidebar: sidebar, terminal: terminal, selected: a, preview: true)
      let view = try #require(host.subviews.last as? CompanionFlight)
      return try #require(view.layer?.sublayers?.first?.position)
    }
    let automatic = try point()
    #expect(automatic.x < terminal.frame.minX)
    cue.locateInput = true
    let manual = try point()
    #expect(manual.x > terminal.frame.minX)
    #expect(manual.x + 20 == terminal.frame.minX + cursor.cellFromTop.minX)
    #expect(manual.y == automatic.y)
    guide.cancel()
    #expect(guide.current == nil && !dock.away)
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
    sidebar.companion = dock
    sidebar.sessionAnchors.setObject(target, forKey: a as NSUUID)
    let guide = CompanionGuide()
    let cue = CompanionCue(id: a, project: 1, mood: .waiting)
    guide.present(cue, in: window, sidebar: sidebar, terminal: nil, selected: nil)
    let flight = try #require(host.subviews.last as? CompanionFlight)
    #expect(window.firstResponder === text && dock.away && guide.current == cue)
    #expect(flight.hitTest(NSPoint(x: 18, y: 228)) == nil)
    let actor = try #require(flight.layer?.sublayers?.first)
    let animation = try #require(actor.animation(forKey: "position") as? CAKeyframeAnimation)
    let points = try #require(animation.values as? [NSValue])
    #expect(points.first?.pointValue == points.last?.pointValue)
    #expect(points.contains { $0.pointValue == NSPoint(x: 22, y: 335) })
    #expect(animation.repeatCount == 0 && animation.duration == CompanionFigure.duration)
    sidebar.companionMotion = false
    guide.update(
      snapshot: source, previous: nil, window: window, sidebar: sidebar, terminal: nil,
      selected: nil, canPresent: true)
    #expect(flight.superview == nil && guide.current == nil && !dock.away)
    #expect(window.firstResponder === text && dock.hitTest(.zero) == nil)
    target.isHidden = true
    guide.present(cue, in: window, sidebar: sidebar, terminal: nil, selected: nil)
    #expect(guide.current == nil)
  }
}
