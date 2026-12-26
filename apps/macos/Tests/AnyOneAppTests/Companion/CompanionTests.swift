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
    let source = snapshot(
      [row(a, AnyoneReady.rawValue), row(b, AnyoneWaitingQuestion.rawValue, core: 20)], focused: a)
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
    #expect(sidebar.activityItems().first?.detail == "已完成 · 未读")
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
    #expect(main.selection == a)
    main.updateWorkspace(snapshot([waiting, row(b, AnyoneReady.rawValue, core: 20)]))
    let revision = main.selectionRevision
    main.jumpToActivity(.working)
    main.visitActivity(b)
    #expect(main.selection == a && main.selectionRevision == revision)
  }

  @Test func activityReturnKeepsTheOriginalAttachmentAcrossMultipleVisits() {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 900, height: 560), instance: .isolated(51))
    defer { main.window.close() }
    let log = row(a, AnyoneReady.rawValue, agent: "shell")
    let first = row(b, AnyoneWaitingPermission.rawValue, core: 20)
    let second = row(UUID(), AnyoneWaitingQuestion.rawValue, core: 30)
    let source = snapshot([log, first, second], focused: a)
    main.showSnapshot(source, selected: a, collapsed: [], now: Date(), preview: nil)
    main.jumpToActivity()
    #expect(main.selection == b && main.returnSession?.id == a)
    main.jumpToActivity()
    #expect(main.selection == second.id && main.returnSession?.id == a)
    main.returnFromActivity()
    #expect(main.selection == a && main.returnSession == nil)
    main.revealNotification(.init(session: b, subcall: nil))
    #expect(main.returnSession?.id == a)
    main.selectSession(second.id)
    #expect(main.returnSession == nil)

    for unavailable in [
      row(a, AnyoneDormant.rawValue, core: nil), row(a, AnyoneReady.rawValue, core: 40),
      row(a, AnyoneReady.rawValue, displaced: true),
    ] {
      main.showSnapshot(source, selected: a, collapsed: [], now: Date(), preview: nil)
      main.jumpToActivity()
      main.updateWorkspace(snapshot([unavailable, first, second]))
      #expect(main.returnSession == nil)
      if !WorkspacePresentation.canVisitActivity(unavailable) {
        main.revealNotification(.init(session: a, subcall: nil))
        #expect(main.selection == b)
      }
      main.updateWorkspace(source)
      main.returnFromActivity()
      #expect(main.selection == b && main.returnSession == nil)
    }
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
    #expect(items.map(\.detail) == ["等你确认权限", "已完成 · 未读", "子调用运行中"])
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
        .make(projectID: 6, lifecycle: AnyoneError.rawValue, exitCode: 1),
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
    let source = WorkspaceSnapshot.make(
      projects: projects,
      sessions: [
        row(a, AnyoneRunning.rawValue),
        .make(id: b, projectID: 13, cwd: "/tmp/13", lifecycle: AnyoneDormant.rawValue),
      ], focused: a)
    main.showSnapshot(source, selected: a, collapsed: [13], now: Date(), preview: nil)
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
    #expect(light.destination == CGPoint(x: 50.5, y: 332))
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
