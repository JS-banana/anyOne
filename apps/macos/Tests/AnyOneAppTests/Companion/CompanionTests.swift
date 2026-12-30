import AppKit
import CAnyoneCore
import QuartzCore
import SwiftUI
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
    .make(
      id: id, agentKind: agent, lifecycle: phase, unread: unread, coreID: core, displaced: displaced
    )
  }

  private func snapshot(
    _ sessions: [WorkspaceSnapshot.Session], focused: UUID? = nil, active: Bool = true
  ) -> WorkspaceSnapshot {
    .make(
      projects: [.init(id: 1, name: "Demo", root: "/tmp")], sessions: sessions, focused: focused,
      appActive: active)
  }

  @Test func noticesShowOnlyAllowedLabelsAndAreBoundToTheOriginalAttachment() throws {
    let done = row(a, AnyoneReady.rawValue, unread: true)
    var waiting = row(b, AnyoneWaitingPermission.rawValue, core: 20)
    waiting.runUS = 101
    let batch = snapshot([done, waiting])
    let now = Date()
    let notice = try #require(CompanionNotice(.waiting(b), in: batch, now: now))
    #expect(notice.cue?.id == b && notice.pose == .waiting)
    #expect(notice.message == "pi 等你确认权限")
    let finished = try #require(CompanionNotice(.finished(a, 720), in: batch, now: now))
    #expect(finished.message == "pi 已完成 · 12 分钟" && finished.pose == .finished)
    #expect(CompanionNotice(.finished(a, 720), in: snapshot([done], focused: a), now: now) == nil)
    #expect(notice.target == .init(session: b, runUS: 101, subcall: nil))
    var stalled = batch
    stalled.subcallsBySession[b] = [
      .make(id: 7, session: b, warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    ]
    let child = try #require(CompanionNotice(.stalled(b, 7), in: stalled, now: now))
    #expect(child.target == .init(session: b, runUS: 101, subcall: 7))
    var replaced = row(b, AnyoneWaitingPermission.rawValue, core: 21)
    replaced.runUS = waiting.runUS
    #expect(CompanionNotice(.waiting(b), in: snapshot([replaced]), now: now) != notice)
    waiting.runUS += 1
    #expect(CompanionNotice(.waiting(b), in: snapshot([waiting]), now: now) != notice)
    let invalid = row(b, AnyoneWaitingAuth.rawValue, agent: "do not display /path")
    #expect(CompanionNotice(.waiting(b), in: snapshot([invalid]), now: now) == nil)
    let pending = WorkspaceSidebarContent(snapshot: snapshot([done]))
    #expect(pending.activity.next == a && pending.activity.badges.first?.label == "1 未读")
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

  @Test(arguments: [true, false])
  func projectPointExpandsWithoutChangingInputOrLaunchTarget(selected: Bool) throws {
    _ = NSApplication.shared
    let input = TerminalView(argv: [])
    let main = MainWindow(
      size: .init(width: 800, height: 560), terminal: input, instance: .isolated(42))
    defer { main.window.close() }
    let source = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "A", root: "/tmp/A"), .init(id: 2, name: "B", root: "/tmp/B")],
      sessions: [
        row(a, AnyoneRunning.rawValue),
        .make(
          id: b, projectID: 2, cwd: "/tmp/B", lifecycle: AnyoneReady.rawValue,
          unread: true, coreID: 20),
      ], focused: selected ? a : nil)
    main.showSnapshot(source, selected: source.focused, collapsed: [2], now: Date(), preview: nil)
    main.projectContext = 1
    try #require(main.window.makeFirstResponder(input))
    try #require(main.visibleSessionIDs == [a])
    let revision = main.selectionRevision
    let point = try #require(main.sidebarState.content.bridge.last)
    main.visitBridge(point)
    #expect(main.visibleSessionIDs == [a, b])
    #expect(main.window.firstResponder === input)
    #expect(main.selection == source.focused && main.selectionRevision == revision)
    #expect(main.currentProject?.id == 1 && main.projectContext == 1)
    #expect(main.sidebarState.content.activity.completed == [b])
    #expect(main.returnSession == nil)
  }

  @Test func jumpLeavesAnInProgressCompositionAndSelectionAlone() throws {
    _ = NSApplication.shared
    let input = TerminalView(argv: [])
    let main = MainWindow(size: NSSize(width: 800, height: 540), terminal: input)
    defer { main.window.close() }
    var waiting = row(b, AnyoneWaitingQuestion.rawValue, core: 20)
    waiting.runUS = 101
    let source = snapshot([row(a, AnyoneReady.rawValue), waiting], focused: a)
    main.showSnapshot(source, selected: a, collapsed: [], now: Date(), preview: nil)
    #expect(main.nextActivity == b)
    input.setMarkedText(
      "zhong", selectedRange: .init(location: 5, length: 0), replacementRange: .init())
    try #require(input.hasMarkedText())
    let revision = main.selectionRevision
    let members = WorkspaceSidebarContent(snapshot: source).bridge
    let other = try #require(members.last)
    main.visitBridge(other)
    main.jumpToActivity(.waiting)
    main.visitActivity(b)
    #expect(!main.revealNotification(.init(session: b, runUS: waiting.runUS, subcall: nil)))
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
    #expect(activity.badges.map(\.label) == ["1 未读", "1 运行中"] && activity.next == a)
    let sidebar = WorkspaceSidebarContent(snapshot: result, collapsed: [1])
    #expect(BridgePoint(sidebar.groups[0]).status == .completed)
    #expect(sidebar.activityItems().map(\.id) == [a])
    #expect(sidebar.activityItems().first?.detail == "本轮结束 · 1 个子调用运行中")
    #expect(sidebar.groups.first?.sessions.first?.status.text == "已完成 · 未读")
    #expect(sidebar.bridge.first?.detail == "1 个结果未读")
    let cue = CompanionNotice(.finished(a, 130), in: result, now: Date())?.cue
    #expect(cue?.id == a && cue?.mood == .finished)
  }

  @Test func chipsCycleIndependentlyAndDoNotFallBackWhenTheirTargetsDisappear() {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 900, height: 560), instance: .isolated(51))
    defer { main.window.close() }
    let unread = row(UUID(), AnyoneReady.rawValue, core: 30, unread: true)
    let other = row(UUID(), AnyoneRunning.rawValue, core: 40)
    let waiting = row(a, AnyoneWaitingAuth.rawValue)
    let working = row(b, AnyoneRunning.rawValue, core: 20)
    let source = snapshot([waiting, working, unread, other], focused: a)
    main.showSnapshot(source, selected: a, collapsed: [1], now: Date(), preview: nil)
    main.setCompanionVisible(false)
    main.jumpToActivity(.working)
    #expect(main.selection == b && main.visibleSessionIDs.count == 4)
    main.jumpToActivity(.working)
    #expect(main.selection == other.id)
    main.jumpToActivity(.working)
    #expect(main.selection == b)
    main.jumpToActivity(.completed)
    #expect(main.selection == unread.id)
    main.jumpToActivity()
    #expect(main.selection == b)
    main.jumpToActivity(.waiting)
    #expect(main.selection == a)
    main.updateWorkspace(snapshot([waiting, row(b, AnyoneReady.rawValue, core: 20)]))
    let revision = main.selectionRevision
    main.jumpToActivity(.working)
    main.visitActivity(b)
    #expect(main.selection == a && main.selectionRevision == revision)
  }

  @Test func activityCyclesAcrossKindsAndManualSidebarSelectionForgetsTheOrigin() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 900, height: 600), instance: .isolated(52))
    defer { main.window.close() }
    let log = row(a, AnyoneReady.rawValue, agent: "shell")
    let request = row(b, AnyoneWaitingPermission.rawValue, core: 11)
    let unread = row(UUID(), AnyoneReady.rawValue, core: 12, unread: true)
    let running = row(UUID(), AnyoneRunning.rawValue, core: 13)
    let source = snapshot([log, running, request, unread], focused: a)
    main.showSnapshot(source, selected: a, collapsed: [1], now: Date(), preview: nil)
    for expected in [request.id, unread.id, running.id, request.id] {
      main.jumpToActivity()
      #expect(main.selection == expected)
      #expect(main.returnSession?.id == a)
    }
    main.sidebarHost.rootView.selectSession(running.id)
    #expect(main.selection == running.id)
    #expect(main.returnSession == nil)
    main.updateWorkspace(snapshot([running]))
    let revision = main.selectionRevision
    main.jumpToActivity()
    #expect(main.selectionRevision == revision)
  }

  @Test func openActivityListPinsMembershipAndRejectsAnotherRunWithTheSameID() throws {
    _ = NSApplication.shared
    let first = row(a, AnyoneWaitingPermission.rawValue, core: 3)
    let second = row(b, AnyoneRunning.rawValue, core: 4)
    let incoming = row(UUID(), AnyoneWaitingQuestion.rawValue, core: 5)
    let initial = WorkspaceSidebarContent(snapshot: snapshot([first, second]))
    var view = WorkspaceActivityView(initial)
    let changed = WorkspaceSidebarContent(
      snapshot: snapshot([
        incoming, row(b, AnyoneWaitingAuth.rawValue, core: 4),
        row(a, AnyoneRunning.rawValue, core: 3),
      ]))
    view.receive(changed.activityItems(), selected: nil)
    #expect(view.items.map(\.id) == [a, b])
    #expect(view.items.first?.detail == "运行中")
    #expect(view.cursor == a)
    let replacement = WorkspaceSidebarContent(
      snapshot: snapshot([
        row(a, AnyoneWaitingPermission.rawValue, core: 33), second,
      ]))
    view.receive(replacement.activityItems(), selected: nil)
    #expect(view.cursor == nil)
    #expect(view.items.map(\.available) == [false, true])
    view.receive(initial.activityItems(), selected: nil)
    #expect(view.items.map(\.available) == [false, true])
    view.move(by: 1)
    #expect(view.cursor == b)
    let owner = WorkspaceWindow(
      contentRect: .zero, styleMask: .borderless, backing: .buffered, defer: false)
    owner.isReleasedWhenClosed = false
    defer { owner.close() }
    var pending = row(a, AnyoneWaitingPermission.rawValue, core: nil)
    pending.runUS = 101
    var reconnecting = WorkspaceActivityView(WorkspaceSidebarContent(snapshot: snapshot([pending])))
    pending.runUS += 1
    reconnecting.receive(
      WorkspaceSidebarContent(snapshot: snapshot([pending])).activityItems(), selected: nil)
    #expect(reconnecting.items.first?.available == false)

    let panel = WorkspaceActivityPopover(content: initial, owner: owner)
    var visited: [UUID] = []
    panel.onVisit = { visited.append($0) }
    panel.receive(replacement)
    #expect(try panel.handle(key(36)))
    #expect(visited.isEmpty)
  }

  @Test func activityCombinesExplicitErrorsWarningsAndOverlappingWorkOncePerParent() {
    let request = row(a, AnyoneWaitingQuestion.rawValue)
    let warning = row(b, AnyoneRunning.rawValue, core: 20)
    let running = row(UUID(), AnyoneRunning.rawValue, core: 30)
    let error = row(UUID(), AnyoneError.rawValue, core: 40, unread: true)
    var exited = WorkspaceSnapshot.Session.make(
      lifecycle: AnyoneError.rawValue, unread: true, exitCode: 7)
    exited.finishedRunUS = 123
    var unread = row(UUID(), AnyoneReady.rawValue, core: 50, unread: true)
    unread.extraRunningSubcalls = 1
    let anotherUnread = row(UUID(), AnyoneReady.rawValue, core: 60, unread: true)
    var source = snapshot([running, warning, exited, unread, error, request, anotherUnread])
    source.subcallsBySession[b] = (1...3).map { id in
      .make(id: UInt64(id), session: b, warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    }
    let content = WorkspaceSidebarContent(snapshot: source, collapsed: [1])
    #expect(content.activity.waiting == [a, exited.id, error.id, b])
    #expect(content.activity.completed == [unread.id, anotherUnread.id])
    #expect(content.activity.working == [running.id, b, unread.id])
    let items = content.activityItems()
    #expect(
      items.map(\.id) == [a, exited.id, error.id, b, unread.id, anotherUnread.id, running.id])
    #expect(items.first { $0.id == exited.id }?.detail.contains("已退出") == true)
    #expect(items.first { $0.id == error.id }?.detail.contains("运行中报错") == true)
    #expect(items.first { $0.id == b }?.detail.contains("3 条") == true)
    #expect(items.first { $0.id == unread.id }?.detail.contains("1 个子调用运行中") == true)
  }

  @Test func readErrorsKeepTheirReasonButOnlyCliSignalsCanClearARequest() throws {
    let viewed = WorkspaceSnapshot.Session.make(
      id: a, lifecycle: AnyoneError.rawValue, unread: false, exitCode: 7)
    let waiting = row(b, AnyoneWaitingPermission.rawValue, unread: false)
    let errors = WorkspaceSidebarContent(snapshot: snapshot([viewed]), collapsed: [1])
    #expect(errors.activity.waiting.isEmpty && errors.bridge.first?.status == .quiet)
    let detail = try #require(errors.groups.first?.sessions.first?.errorDetail)
    #expect(detail.contains("退出码 7"))
    let combined = WorkspaceSidebarContent(snapshot: snapshot([viewed, waiting]), collapsed: [1])
    #expect(combined.activity.waiting == [b] && combined.bridge.first?.status == .waiting)
  }

  @Test func staleWarningCannotRedirectTheListOrWelcomePageToANewChild() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 820, height: 560), instance: .isolated(51))
    defer { main.window.close() }
    main.projectContext = 1
    var source = snapshot([row(a, AnyoneRunning.rawValue)])
    source.subcallsBySession[a] = [
      .make(id: 1, session: a, warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    ]
    main.showSnapshot(source, selected: nil, collapsed: [1], now: Date(), preview: nil)
    let welcome = try #require(panel(NSHostingView<WorkspaceWelcome>.self, in: main))
    let old = try #require(welcome.rootView.project?.attention.first)
    let list = WorkspaceActivityPopover(content: main.sidebarState.content, owner: main.window)
    source.subcallsBySession[a] = [
      .make(id: 2, session: a, warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    ]
    main.updateWorkspace(source)
    list.receive(main.sidebarState.content)
    #expect(list.item(a) == nil)
    welcome.rootView.openSession(old)
    #expect(main.subcallDrawer == nil && main.selection == nil)
    let current = try #require(welcome.rootView.project?.attention.first)
    welcome.rootView.openSession(current)
    #expect(main.subcallDrawer?.call.id == 2 && main.selection == nil)
  }

  @Test func retainedExitIdentityCannotBeReplacedWhileReturnOrActivityListIsOpen() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 820, height: 560), instance: .isolated(51))
    defer { main.window.close() }
    var ended = WorkspaceSnapshot.Session.make(
      id: a, lifecycle: AnyoneError.rawValue, unread: true, exitCode: 7)
    ended.finishedRunUS = 1_000
    let request = row(b, AnyoneWaitingAuth.rawValue)
    let source = snapshot([ended, request])
    main.showSnapshot(source, selected: a, collapsed: [], now: Date(), preview: nil)
    main.visitActivity(b)
    #expect(main.returnSession?.finishedRunUS == 1_000)
    let panel = WorkspaceActivityPopover(content: main.sidebarState.content, owner: main.window)
    try #require(panel.item(a) != nil)
    ended.finishedRunUS = 2_000
    main.updateWorkspace(snapshot([ended, request]))
    panel.receive(main.sidebarState.content)
    #expect(panel.item(a) == nil)
    #expect(main.returnSession == nil && main.titleBarState.backIssue != nil)
    main.updateWorkspace(source)
    #expect(main.returnSession == nil)
    main.returnFromActivity()
    #expect(main.selection == b && main.titleBarState.backIssue == nil)
  }

  @Test func heldNavigationShortcutsAreConsumedOnce() throws {
    _ = NSApplication.shared
    let owner = WorkspaceWindow(
      contentRect: .zero, styleMask: .borderless, backing: .buffered, defer: false)
    owner.isReleasedWhenClosed = false
    defer { owner.close() }
    var actions: [WorkspaceShortcut.Action] = []
    owner.handleShortcut = {
      actions.append($0)
      return true
    }
    for (code, value, flags) in [
      (UInt16(38), "J", NSEvent.ModifierFlags([.command, .shift])), (33, "[", .command),
    ] {
      for repeated in [false, true, true] {
        let press = try key(
          code, value, modifiers: flags, repeatKey: repeated, windowNumber: owner.windowNumber)
        #expect(owner.performKeyEquivalent(with: press))
      }
      owner.sendEvent(
        try key(code, value, modifiers: flags, type: .keyUp, windowNumber: owner.windowNumber))
    }
    #expect(actions == [.activity, .returnFromActivity])
  }

  @Test func activityReturnKeepsTheOriginalAttachmentAcrossMultipleVisits() {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 900, height: 560), instance: .isolated(51))
    defer { main.window.close() }
    var log = row(a, AnyoneReady.rawValue, agent: "shell")
    log.runUS = 101
    var first = row(b, AnyoneWaitingPermission.rawValue, core: 20)
    first.runUS = 102
    let second = row(UUID(), AnyoneWaitingQuestion.rawValue, core: 30)
    let source = snapshot([log, first, second], focused: a)
    main.showSnapshot(source, selected: a, collapsed: [], now: Date(), preview: nil)
    #expect(!main.revealNotification(.init(session: second.id, runUS: 0, subcall: nil)))
    main.jumpToActivity()
    #expect(main.selection == b && main.returnSession?.id == a)
    main.jumpToActivity()
    #expect(main.selection == second.id && main.returnSession?.id == a)
    main.returnFromActivity()
    #expect(main.selection == a && main.returnSession == nil)
    main.revealNotification(.init(session: b, runUS: first.runUS, subcall: nil))
    #expect(main.returnSession?.id == a)
    main.selectSession(second.id)
    #expect(main.returnSession == nil)

    for var unavailable in [
      row(a, AnyoneDormant.rawValue, core: nil), row(a, AnyoneReady.rawValue, core: 40),
      row(a, AnyoneReady.rawValue, displaced: true), row(a, AnyoneClosing.rawValue),
    ] {
      unavailable.runUS = log.runUS
      main.showSnapshot(source, selected: a, collapsed: [], now: Date(), preview: nil)
      main.jumpToActivity()
      main.updateWorkspace(snapshot([unavailable, first, second]))
      #expect(main.returnSession == nil)
      #expect(main.titleBarState.backIssue != nil)
      if !WorkspacePresentation.canVisitActivity(unavailable) {
        #expect(!main.revealNotification(.init(session: a, runUS: log.runUS, subcall: nil)))
        #expect(main.selection == b)
      }
      main.updateWorkspace(source)
      main.returnFromActivity()
      #expect(main.selection == b && main.returnSession == nil)
      #expect(main.titleBarState.backIssue == nil)
    }
  }

  @Test func notificationRejectsThePreviousRunWhileRecoveryIsStarting() {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 820, height: 560), instance: .isolated(51))
    defer { main.window.close() }
    let input = row(a, AnyoneReady.rawValue)
    var pending = row(b, AnyoneStarting.rawValue, core: nil)
    // Recovery publishes Starting before dispatch_spawn records the new timestamp.
    pending.runUS = 101
    main.showSnapshot(
      snapshot([input, pending]), selected: a, collapsed: [], now: Date(), preview: nil)
    let old = WorkspaceNotificationTarget(session: b, runUS: pending.runUS, subcall: nil)
    let accepted = main.revealNotification(old)
    #expect(!accepted && main.selection == a && main.returnSession == nil)
  }

  @Test func activityPanelKeepsTheKeyboardTargetByIdentityWithoutSelectingOnPreview() throws {
    _ = NSApplication.shared
    var waiting = row(a, AnyoneWaitingPermission.rawValue)
    waiting.extraRunningSubcalls = 1
    let done = row(b, AnyoneReady.rawValue, core: 20, unread: true)
    var child = row(UUID(), AnyoneReady.rawValue, core: 30)
    child.extraRunningSubcalls = 1
    let unavailable = row(UUID(), AnyoneWaitingQuestion.rawValue, displaced: true)
    let source = snapshot([child, done, unavailable, waiting])
    let content = WorkspaceSidebarContent(snapshot: source, collapsed: [1], selected: child.id)
    let owner = WorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 720, height: 440),
      styleMask: .titled, backing: .buffered, defer: false)
    owner.isReleasedWhenClosed = false
    defer { owner.close() }
    let panel = WorkspaceActivityPopover(content: content, owner: owner)
    let items = content.activityItems()
    #expect(items.map(\.id) == [a, b, child.id])
    #expect(items.map(\.detail) == ["等你确认权限", "本轮结束 · 未读", "子调用运行中"])
    #expect(content.activity.working == [child.id, a])
    #expect(BridgePoint(content.groups[0]).detail == "1 项等你确认权限")
    var visited: [UUID] = []
    panel.onVisit = { visited.append($0) }
    #expect(try panel.handle(key(125)))
    #expect(visited.isEmpty)
    panel.receive(.init(snapshot: snapshot([child, done])))
    #expect(try panel.handle(key(36, repeatKey: true)))
    #expect(visited.isEmpty)
    #expect(try panel.handle(key(36)))
    #expect(visited == [b])
    panel.receive(.init(snapshot: snapshot([child])))
    #expect(try panel.handle(key(36)))
    #expect(visited == [b])
    #expect(try panel.handle(key(126)))
    #expect(try panel.handle(key(76)))
    #expect(visited == [b, child.id])
    panel.receive(.init())
    #expect(try panel.handle(key(36)))
    #expect(visited == [b, child.id])
    #expect(try panel.handle(key(53)))
    #expect(try !panel.handle(key(0)))
  }

  @Test func activityConfirmationKeepsHeldReturnOutOfTheTerminal() throws {
    _ = NSApplication.shared
    let owner = WorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 720, height: 440),
      styleMask: .titled, backing: .buffered, defer: false)
    owner.isReleasedWhenClosed = false
    defer { owner.close() }
    let terminal = TerminalView(argv: [])
    owner.contentView?.addSubview(terminal)
    try #require(owner.makeFirstResponder(terminal))
    let content = WorkspaceSidebarContent(snapshot: snapshot([row(a, AnyoneRunning.rawValue)]))
    let panel = WorkspaceActivityPopover(content: content, owner: owner)
    var received: [TerminalInputEvent] = []
    terminal.sendInput = { received.append($0) }
    var visits = 0
    panel.onVisit = { [weak owner] _ in
      visits += 1
      owner?.handlePopoverKey = nil
    }
    for code: UInt16 in [36, 76] {
      func enter(_ type: NSEvent.EventType, repeating: Bool = false) throws -> NSEvent {
        try key(code, "\r", type: type, repeatKey: repeating, windowNumber: owner.windowNumber)
      }
      received.removeAll()
      owner.handlePopoverKey = panel.handle
      owner.sendEvent(try enter(.keyDown))
      #expect(owner.handlePopoverKey == nil)
      owner.sendEvent(try enter(.keyDown, repeating: true))
      owner.sendEvent(try enter(.keyUp))
      #expect(received.isEmpty)
      owner.sendEvent(try enter(.keyDown))
      owner.sendEvent(try enter(.keyUp))
      #expect(received.count == 2)
    }
    #expect(visits == 2)
    for code: UInt16 in [125, 126] {
      received.removeAll()
      owner.handlePopoverKey = panel.handle
      owner.sendEvent(try key(code, "", windowNumber: owner.windowNumber))
      owner.handlePopoverKey = { _ in
        Issue.record("A held arrow reached a replacement panel")
        return false
      }
      owner.sendEvent(try key(code, "", repeatKey: true, windowNumber: owner.windowNumber))
      owner.sendEvent(try key(code, "", type: .keyUp, windowNumber: owner.windowNumber))
      #expect(received.isEmpty)
    }
  }

  @Test func collapsedTitleUsesTheHighestPriorityWithoutChangingSelectionOrUnreadState() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 720, height: 440), instance: .isolated(52))
    defer { main.window.close() }
    let waiting = row(a, AnyoneWaitingQuestion.rawValue)
    let unread = row(b, AnyoneReady.rawValue, core: 20, unread: true)
    let initial = snapshot([waiting, unread], focused: a)
    main.showSnapshot(initial, selected: a, collapsed: [1], now: Date(), preview: nil)
    let container = try #require(main.window.contentView)
    let bar = try #require(
      container.subviews.flatMap(\.subviews)
        .compactMap { $0 as? NSHostingView<WorkspaceTitleBar> }.first)
    let revision = main.selectionRevision
    #expect(bar.rootView.state.activity == nil)
    main.toggleSidebar(nil)
    #expect(bar.rootView.state.activity?.label == "1 待处理")
    main.updateWorkspace(snapshot([row(a, AnyoneReady.rawValue), unread], focused: a))
    #expect(bar.rootView.state.activity?.label == "1 未读")
    #expect(main.selectionRevision == revision && main.selection == a)
    #expect(main.snapshotValue?.sessions.last?.unread == true)
    main.jumpToActivity(.completed)
    #expect(main.selection == b && main.visibleSessionIDs.contains(b))
    #expect(bar.rootView.state.activity != nil)
    main.updateWorkspace(snapshot([row(b, AnyoneReady.rawValue, core: 20)], focused: b))
    #expect(bar.rootView.state.activity == nil)
    main.updateWorkspace(initial)
    #expect(bar.rootView.state.activity != nil)
    main.toggleSidebar(nil)
    #expect(bar.rootView.state.activity == nil)
  }

  @Test func filteredActivityListsKeepOverlappingParentsAndNeverVisitAnotherCategory() throws {
    _ = NSApplication.shared
    var waiting = row(a, AnyoneWaitingPermission.rawValue)
    waiting.extraRunningSubcalls = 1
    let onlyWorking = row(b, AnyoneRunning.rawValue)
    let source = snapshot([waiting, onlyWorking])
    let content = WorkspaceSidebarContent(snapshot: source, collapsed: [1])
    #expect(WorkspaceSidebarContent.Activity.counterOrder == [.waiting, .working, .completed])
    #expect(content.activityItems(in: .waiting).map(\.id) == [a])
    #expect(content.activityItems(in: .working).map(\.id) == [a, b])
    #expect(content.activityItems(in: .working).map(\.detail) == ["子调用运行中", "运行中"])
    #expect(content.activityItems(in: .completed).isEmpty)
    #expect(content.activityItems().map(\.id) == [a, b])

    let owner = WorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 720, height: 440),
      styleMask: .titled, backing: .buffered, defer: false)
    owner.isReleasedWhenClosed = false
    defer { owner.close() }
    let panel = WorkspaceActivityPopover(content: content, owner: owner, filter: .waiting)
    var visited: [UUID] = []
    panel.onVisit = { visited.append($0) }
    #expect(try panel.handle(key(36)))
    #expect(visited == [a])
    panel.receive(.init(snapshot: snapshot([onlyWorking])))
    #expect(try panel.handle(key(125)))
    #expect(try panel.handle(key(36)))
    #expect(visited == [a])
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
      usedPercent: 89, resetsAt: now.addingTimeInterval(7200), observedAt: now,
      validUntil: now.addingTimeInterval(7200))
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
    for (agent, account, window) in [("codex", UInt32(0), "7d"), ("claude", 7, "3p-5h")] {
      let wrong = WorkspaceSnapshot.Quota(
        agentKind: agent, accountID: account, window: window, usedPercent: 99,
        resetsAt: nil, observedAt: now, validUntil: now.addingTimeInterval(18000))
      sample.quotas = [wrong]
      #expect(CompanionNotice(.low(wrong), in: sample, now: now) == nil)
    }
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

  @Test func bridgeKeepsEachProjectInOrderEvenWhenItsRowsAreFoldedOrUnavailable() {
    let projects = (1...6).map {
      WorkspaceSnapshot.Project(id: Int64($0), name: "P\($0)", root: "/tmp/\($0)")
    }
    var shell = WorkspaceSnapshot.Session.make(projectID: 2, agentKind: "shell")
    shell.shellAgent = .init(kind: "pi", status: AnyoneRunning.rawValue)
    let source = WorkspaceSnapshot.make(
      projects: projects,
      sessions: [
        .make(projectID: 4, lifecycle: AnyoneDormant.rawValue, unread: true),
        .make(projectID: 4, lifecycle: AnyoneRunning.rawValue, displaced: true),
        .make(projectID: 3, unread: true), .make(projectID: 2, agentKind: "shell"), shell,
        row(a, AnyoneRunning.rawValue), row(b, AnyoneWaitingQuestion.rawValue),
        .make(projectID: 6, lifecycle: AnyoneError.rawValue, unread: true, exitCode: 1),
      ])
    let content = WorkspaceSidebarContent(snapshot: source, collapsed: [1, 2, 3, 4, 5, 6])
    #expect(content.visibleSessions.isEmpty)
    #expect(content.bridge.map(\.id) == projects.map(\.id))
    #expect(
      content.bridge.map(\.status) == [.waiting, .working, .completed, .quiet, .quiet, .error])
    #expect(content.bridge.first?.help.contains("等你回答提问") == true)
    #expect(content.bridge[4].detail == "暂无会话")
    #expect(WorkspaceSidebarContent(snapshot: source, showCompanion: false).bridge.isEmpty)
  }

  @Test func projectPointSurvivesStatusChangesButCannotTargetAReplacementOrHiddenBridge() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 760, height: 550), instance: .isolated(42))
    defer { main.window.close() }
    let item = row(a, AnyoneRunning.rawValue)
    let point = try #require(WorkspaceSidebarContent(snapshot: snapshot([item])).bridge.first)
    let changed = snapshot([row(a, AnyoneDormant.rawValue, core: nil)])
    main.showSnapshot(changed, selected: nil, collapsed: [1], now: Date(), preview: nil)
    main.setCompanionVisible(false)
    main.visitBridge(point)
    #expect(main.visibleSessionIDs.isEmpty)
    main.setCompanionVisible(true)
    main.visitBridge(point)
    #expect(main.visibleSessionIDs == [a] && main.selection == nil)
    #expect(main.sidebarState.projectToReveal == 1)
    let revision = main.sidebarState.revealRequest
    main.visitBridge(point)
    #expect(main.sidebarState.revealRequest == revision + 1)
    let replacement = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "Demo", root: "/tmp/B")], sessions: [item])
    main.showSnapshot(replacement, selected: nil, collapsed: [1], now: Date(), preview: nil)
    main.visitBridge(point)
    #expect(main.visibleSessionIDs.isEmpty && main.selection == nil)
  }

  @Test func overflowProjectScrollsIntoViewWithoutWakingIt() async throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 720, height: 440), instance: .isolated(42))
    defer { main.window.close() }
    let projects = (1...13).map {
      WorkspaceSnapshot.Project(id: Int64($0), name: "P\($0)", root: "/tmp/\($0)")
    }
    // Projects without sessions now appear under "其他项目". Keep the
    // intervening projects folded but occupied so P13 genuinely starts offscreen.
    let middle = (2...12).map { id in
      WorkspaceSnapshot.Session.make(
        projectID: Int64(id), cwd: "/tmp/\(id)", lifecycle: AnyoneDormant.rawValue)
    }
    let source = WorkspaceSnapshot.make(
      projects: projects,
      sessions: [row(a, AnyoneRunning.rawValue)] + middle + [
        .make(id: b, projectID: 13, cwd: "/tmp/13", lifecycle: AnyoneDormant.rawValue)
      ], focused: a)
    main.showSnapshot(source, selected: a, collapsed: Set(2...13), now: Date(), preview: nil)
    let host = try #require(main.window.contentView)
    host.layoutSubtreeIfNeeded()
    // Let the hosting view finish installing its initial scroll target
    // before simulating a second navigation request.
    await Task.yield()
    let bridge = main.sidebarState.content.bridge
    let arch = SidebarArch(width: main.sidebarHost.view.bounds.width)
    try #require(arch.visibleCount(bridge.count) < bridge.count)
    try #require(main.visibleProjectAnchor(1) != nil)
    try #require(main.visibleProjectAnchor(13) == nil)
    let revision = main.selectionRevision
    main.sidebarHost.rootView.visitBridge(try #require(bridge.last))
    try await poll(
      until: {
        host.layoutSubtreeIfNeeded()
        return main.visibleProjectAnchor(13) != nil
      }, timeout: .seconds(10))
    #expect(main.visibleSessionIDs == [a, b])
    #expect(main.selection == a && main.selectionRevision == revision)
    #expect(main.snapshotValue?.sessions.last?.lifecycle == AnyoneDormant.rawValue)
  }

  @Test func foldedProjectWarnsEvenWhenTheParentIsRunning() throws {
    let source = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "A", root: "/tmp/A")],
      sessions: [row(a, AnyoneRunning.rawValue)],
      subcallsBySession: [
        a: [.make(session: a, warning: AnyoneSubcallWarningWaitingStdin.rawValue)]
      ])
    let content = WorkspaceSidebarContent(snapshot: source, collapsed: [1])
    let group = try #require(content.groups.first)
    #expect(BridgePoint(group).status == .alert)
    #expect(BridgePoint(group).detail == "1 条子调用告警")
    #expect(group.alerts.first?.contains("可能在等输入") == true)
    #expect(group.runningSubcalls == 1 && content.activity.working == [a])
  }

  @Test(arguments: [true, false])
  func oneShotCueDoesNotMoveTheCompanionOrReplayOnRefresh(waiting: Bool) async throws {
    _ = NSApplication.shared
    let frame = NSRect(x: 0, y: 0, width: 720, height: 440)
    let native = VisibleWorkspaceWindow(
      contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let main = MainWindow(size: frame.size, instance: .isolated(45), nativeWindow: native)
    defer { native.close() }
    let working = row(a, AnyoneRunning.rawValue)
    let target = row(
      b, waiting ? AnyoneWaitingPermission.rawValue : AnyoneReady.rawValue,
      core: 11, unread: true)
    let other = row(UUID(), AnyoneWaitingQuestion.rawValue, core: 12)
    var source = snapshot(waiting ? [working, target, other] : [working, target], focused: a)
    main.sidebarState.lowPower = false
    main.showSnapshot(source, selected: a, collapsed: [1], now: Date(), preview: nil)
    main.setSidebarPreferences(.init(width: 240, collapsed: [1]), persist: false)
    let root = try #require(native.contentView)
    root.layoutSubtreeIfNeeded()
    await Task.yield()
    let dock = try #require(main.sidebarState.companion)
    let project = try #require(main.visibleProjectAnchor(1))
    let anchor = dock.convert(dock.bounds, to: root)
    let header = project.convert(project.bounds, to: root)
    let title = main.titleContent
    let revision = main.selectionRevision
    source.companionEvent = waiting ? .waiting(b) : .finished(b, 720)
    main.updateWorkspace(source)
    try await poll(until: { main.sidebarState.notice != nil }, timeout: .seconds(10))
    root.layoutSubtreeIfNeeded()
    #expect(main.sidebarState.notice?.event == source.companionEvent)
    #expect(dock.convert(dock.bounds, to: root) == anchor)
    #expect(project.convert(project.bounds, to: root) == header)
    #expect(main.titleContent == title && main.selectionRevision == revision)
    if !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
      let original = try #require(root.subviews.compactMap { $0 as? SidebarFlowView }.first)
      #expect(main.sidebarState.pointing && !main.sidebarState.showsFlow(reduceMotion: false))
      main.updateWorkspace(source)
      if waiting {
        source.companionEvent = .waiting(other.id)
        main.updateWorkspace(source)
        #expect(main.sidebarState.notice?.event == .waiting(b))
      }
      #expect(original.superview === root)
      try await poll { !main.sidebarState.pointing }
      #expect(original.superview == nil)
    }
    main.updateWorkspace(source)
    await Task.yield()
    #expect(!main.sidebarState.pointing)
    native.noteWorkspaceInteraction()
    #expect(main.sidebarState.notice == nil)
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
    let project = NSView(frame: NSRect(x: 9, y: 388, width: 280, height: 40))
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
    #expect((host.subviews.last as? SidebarFlowView)?.destination == CGPoint(x: 10, y: 132))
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
    try await poll(until: { !terminal.hasPendingInput }, timeout: .seconds(3))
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
    let dock = CompanionView(frame: NSRect(x: 0, y: 472, width: 300, height: 88))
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
    let destination = try #require(light.destination)
    #expect(destination == CGPoint(x: 41, y: 332))
    #expect(destination.x + 3 == target.frame.minX + SidebarAppearance.sessionIconInset)
    let pulse = try #require(light.layer?.sublayers?.first)
    let animation = try #require(pulse.animation(forKey: "hint"))
    #expect(animation.repeatCount == 0 && animation.duration == SidebarFlowView.hintDuration)
    #expect(animation.preferredFrameRateRange.maximum <= 30)
    let stage = dock.frame
    #expect(dock.lookingRight == false && dock.artwork != nil)
    dock.display(.finished)
    #expect(dock.frame == stage && dock.lookingRight == false && dock.pose == .finished)
    sidebar.companionMotion = false
    guide.cancel()
    #expect(!guide.present(cue, in: window, sidebar: sidebar, terminal: nil, selected: nil))
    #expect(light.superview == nil && guide.current == nil && !dock.isHidden)
    #expect(dock.frame == stage && dock.lookingRight == nil && dock.pose == .finished)
    #expect(window.firstResponder === text && dock.hitTest(.zero) == nil)
    sidebar.companionMotion = true
    target.isHidden = true
    guide.present(cue, in: window, sidebar: sidebar, terminal: nil, selected: nil)
    #expect(guide.current == nil)
  }
}
