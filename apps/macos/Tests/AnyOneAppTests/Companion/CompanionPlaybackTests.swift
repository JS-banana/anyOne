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
    let original = input.frame
    let revision = main.selectionRevision
    let mark = NSRange(location: 3, length: 1)
    input.setMarkedText("小卷zhu", selectedRange: mark, replacementRange: .init())
    try #require(input.hasMarkedText())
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
    let point = try #require(main.sidebarState.content.bridge.first { $0.id == 2 })
    main.visitBridge(point)
    #expect(main.selection == a && main.selectionRevision == revision)
    #expect(main.visibleSessionIDs.contains(b))
    main.updateWorkspace(
      workspace(AnyoneReady.rawValue, unread: true, version: 3, event: .finished(b, 180)))
    try await poll { main.sidebarState.notice?.event == .finished(b, 180) }
    #expect(main.sidebarState.content.activity.completed == [b])
    #expect(main.sidebarState.content.activity.working == [c])
    main.updateWorkspace(workspace(AnyoneReady.rawValue, version: 3))
    main.window.contentView?.layoutSubtreeIfNeeded()
    #expect(main.sidebarState.notice == nil && stage.pose == .working)
    #expect(input.frame == original && main.selection == a)
  }

  @Test func aWithdrawnButtonCannotOpenOrDismissTheNextIdenticallyNamedReminder() async throws {
    let main = window()
    defer { main.window.close() }
    main.setCompanionMotion(false)
    main.updateWorkspace(workspace(AnyoneWaitingPermission.rawValue, event: .waiting(b)))
    try await poll { main.sidebarState.notice != nil }
    let old = try #require(main.sidebarState.notice)
    let key = main.sidebarState.noticeID
    main.updateWorkspace(workspace(AnyoneReady.rawValue))
    main.updateWorkspace(
      workspace(AnyoneWaitingPermission.rawValue, version: 2, event: .waiting(b)))
    try await poll { main.sidebarState.notice != nil }
    let current = try #require(main.sidebarState.notice)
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
}
