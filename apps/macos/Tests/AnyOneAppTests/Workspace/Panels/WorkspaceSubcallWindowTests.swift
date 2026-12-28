import AppKit
import CAnyoneCore
import Observation
import Testing

@testable import AnyOneApp

@MainActor
struct WorkspaceSubcallWindowTests {
  @Test func warningReceiptNeedsTheVisibleFocusedDrawerAndFollowsNewEvidence() throws {
    _ = NSApplication.shared
    let window = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 1060, height: 600),
      styleMask: .titled, backing: .buffered, defer: false)
    let log = WorkspaceSnapshot.Session.make(agentKind: "shell", coreID: 7)
    var owner = WorkspaceSnapshot.Session.make(
      projectID: 2, lifecycle: AnyoneRunning.rawValue, coreID: 8)
    owner.runUS = 81
    var call = WorkspaceSnapshot.Subcall.make(
      id: 24, session: owner.id, warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    var snapshot = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "A", root: "/a"), .init(id: 2, name: "B", root: "/b")],
      sessions: [log, owner], focused: log.id, appActive: true,
      subcallsBySession: [owner.id: [call]])
    var received: [UInt64] = []
    let main = MainWindow(
      size: window.frame.size,
      submitSubcallCommand: { command, _ in
        if case .readSubcallWarning(let parent, let run, let id, let version) = command {
          #expect(parent == owner.id && run == 81 && id == 24)
          received.append(version)
        }
      }, nativeWindow: window)
    defer { window.close() }
    main.showSnapshot(snapshot, selected: log.id, collapsed: [2], now: Date(), preview: nil)
    window.contentView?.layoutSubtreeIfNeeded()
    main.openSubcall(call)
    let drawer = try #require(main.subcallDrawer)
    drawer.layer?.removeAnimation(forKey: "subcall.arrival")
    window.contentView?.layoutSubtreeIfNeeded()
    #expect(drawer.showsWarning)
    window.key = false
    main.readVisibleSubcallWarning()
    window.key = true
    drawer.isHidden = true
    main.readVisibleSubcallWarning()
    drawer.isHidden = false
    window.makeFirstResponder(window)
    main.readVisibleSubcallWarning()
    #expect(received.isEmpty)
    drawer.focus()
    try #require(main.subcallDrawerHasFocus)
    main.readVisibleSubcallWarning()
    main.readVisibleSubcallWarning()
    #expect(received == [1] && main.selection == log.id)
    call.pendingWarning = 3
    snapshot.subcallsBySession[owner.id] = [call]
    main.updateWorkspace(snapshot)
    main.readVisibleSubcallWarning()
    #expect(received == [1, 3] && main.selection == log.id)
    call.pendingWarning = 0
    snapshot.subcallsBySession[owner.id] = [call]
    main.updateWorkspace(snapshot)
    main.readVisibleSubcallWarning()
    #expect(received == [1, 3] && !drawer.showsWarning)
    #expect(WorkspacePresentation.subcallWarning(drawer.call) == .waitingStdin)
  }

  @Test func seeingOneWarningLeavesSiblingEvidenceAndParentActivityIntact() throws {
    let parent = WorkspaceSnapshot.Session.make(
      lifecycle: AnyoneReady.rawValue, unread: true, coreID: 41)
    let request = WorkspaceSnapshot.Session.make(
      lifecycle: AnyoneWaitingPermission.rawValue, coreID: 42)
    let other = WorkspaceSnapshot.Session.make(
      lifecycle: AnyoneReady.rawValue, unread: true, coreID: 43)
    var first = WorkspaceSnapshot.Subcall.make(
      id: 51, session: parent.id, warning: AnyoneSubcallWarningLog.rawValue, warningLine: "private")
    var second = WorkspaceSnapshot.Subcall.make(
      id: 52, session: parent.id, warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    func sidebar() -> WorkspaceSidebarContent {
      let snapshot = WorkspaceSnapshot.make(
        projects: [.init(id: 1, name: "A", root: "/alpha")],
        sessions: [parent, request, other], focused: request.id, appActive: true,
        subcallsBySession: [parent.id: [first, second]])
      return .init(snapshot: snapshot, collapsed: [1], selected: request.id)
    }
    let initial = sidebar()
    #expect(initial.activity.waiting == [request.id, parent.id])
    #expect(initial.groups[0].sessions[0].warningCount == 2)
    first.pendingWarning = 0
    let row = sidebar().groups[0].sessions[0]
    #expect(row.warningCount == 1 && row.warning == .waitingStdin)
    #expect(row.activityTarget().subcall == second.id)
    #expect(WorkspacePresentation.subcallWarning(first) == .log)
    #expect(first.warningLine == "private" && !row.alerts.joined().contains("private"))
    second.pendingWarning = 0
    let read = sidebar()
    #expect(read.activity.waiting == [request.id])
    #expect(read.activity.completed == [parent.id, other.id])
    #expect(read.activity.working == [parent.id])
    #expect(read.groups[0].alerts.isEmpty && read.groups[0].warning == nil)
    #expect(read.groups[0].sessions[0].activityDetail(.completed) == "本轮结束 · 2 个子调用运行中")
    second.pendingWarning = 3
    #expect(sidebar().activity.waiting == [request.id, parent.id])
  }

  @Test func escapeThatClosesAPopoverCannotAlsoDismissTheFocusedDrawer() throws {
    _ = NSApplication.shared
    let (snapshot, call) = fixture(activeCore: 1)
    let window = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 1080, height: 620),
      styleMask: .titled, backing: .buffered, defer: false)
    let main = MainWindow(
      size: window.frame.size, terminal: TerminalView(argv: []), nativeWindow: window)
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: call.session, collapsed: [], now: Date(), preview: nil)
    let overview = CompanionOverview(
      activity: main.sidebarState.content.activity, snapshot: snapshot, display: .init(),
      recap: false, now: Date())
    let overlays: [(WorkspacePanels.Kind, any WorkspacePanel)] = [
      (.quota, WorkspaceQuotaPopover(.init(session: nil, quotas: [], now: Date()))),
      (.companion, CompanionPopover(.init(content: overview))),
      (.shortcuts, WorkspaceShortcutPopover()),
      (.history, WorkspaceHistoryPopover()),
    ]
    let press = try key(53, "\u{1b}", windowNumber: window.windowNumber)
    let held = try key(53, "\u{1b}", repeatKey: true, windowNumber: window.windowNumber)
    let release = try key(53, "\u{1b}", type: .keyUp, windowNumber: window.windowNumber)
    for (kind, overlay) in overlays {
      main.openSubcall(call)
      window.contentView?.layoutSubtreeIfNeeded()
      let drawer = try #require(main.subcallDrawer)
      try #require(main.subcallDrawerHasFocus)
      main.panels.present(overlay, as: kind)
      window.sendEvent(press)
      overlay.onDismiss()
      try #require(main.subcallDrawer === drawer)
      window.sendEvent(held)
      window.sendEvent(release)
      #expect(main.subcallDrawer === drawer, "Held Escape reached the drawer under \(kind)")
      window.sendEvent(press)
      window.sendEvent(release)
      #expect(main.subcallDrawer == nil)
    }
  }

  @Test func activityWarningOpensAcrossProjectsWithoutChangingTheInputTarget() throws {
    _ = NSApplication.shared
    let log = WorkspaceSnapshot.Session.make(projectID: 1, agentKind: "shell", coreID: 11)
    var parent = WorkspaceSnapshot.Session.make(
      projectID: 2, title: "审查", lifecycle: AnyoneRunning.rawValue, coreID: 12)
    parent.runUS = 101
    var next = WorkspaceSnapshot.Session.make(
      projectID: 2, lifecycle: AnyoneRunning.rawValue, coreID: 13)
    next.runUS = 102
    let call = WorkspaceSnapshot.Subcall.make(
      session: parent.id, agentKind: "pi",
      warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    let source = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "A", root: "/tmp/A"), .init(id: 2, name: "B", root: "/tmp/B")],
      sessions: [log, parent, next], focused: log.id, appActive: true,
      subcallsBySession: [parent.id: [call]])
    let main = MainWindow(size: .init(width: 1080, height: 630), instance: .isolated(42))
    defer { main.window.close() }
    main.showSnapshot(source, selected: log.id, collapsed: [2], now: Date(), preview: nil)
    let revision = main.selectionRevision
    main.jumpToActivity()
    let drawer = try #require(main.subcallDrawer)
    #expect(main.selection == log.id && main.selectionRevision == revision)
    #expect(main.returnSession?.id == log.id)
    #expect(drawer.call.id == call.id && !main.visibleSessionIDs.contains(parent.id))
    let header = drawer.subviews.compactMap { $0 as? NSStackView }.first?.arrangedSubviews
      .compactMap { $0 as? NSStackView }.first
    let heading = header?.arrangedSubviews.compactMap { $0 as? NSTextField }.first
    #expect(heading?.stringValue.contains("B › 审查 › pi") == true)
    #expect(main.nextActivity == next.id)
    main.jumpToActivity()
    #expect(main.selection == next.id && main.returnSession?.id == log.id)
    #expect(main.subcallDrawer == nil)
    main.returnFromActivity()
    #expect(main.selection == log.id && main.returnSession == nil)

    let launch = UUID()
    let child = WorkspaceNotificationTarget(
      session: parent.id, runUS: parent.runUS, subcall: call.id)
    let opened = try #require(
      WorkspaceNotificationTarget(userInfo: child.userInfo(launch: launch), launch: launch))
    let before = main.selectionRevision
    #expect(main.revealNotification(opened))
    #expect(
      main.selection == log.id && main.selectionRevision == before
        && main.subcallDrawer?.call.id == call.id)
    let earlier = WorkspaceNotificationTarget(session: next.id, runUS: next.runUS, subcall: nil)
    let completed = try #require(
      WorkspaceNotificationTarget(userInfo: earlier.userInfo(launch: UUID()), launch: launch))
    #expect(main.revealNotification(completed))
    #expect(
      main.selection == next.id && main.returnSession?.id == log.id && main.subcallDrawer == nil)
    #expect(main.canReturnFromActivity)
    main.returnFromActivity()
    #expect(main.selection == log.id && main.returnSession == nil)
    #expect(main.revealNotification(opened))
    main.returnFromActivity()
    #expect(main.selection == log.id && main.subcallDrawer == nil)
    main.jumpToActivity()
    let current = try #require(main.subcallDrawer)
    drawer.onLocateParent?()
    #expect(main.selection == log.id)
    current.onLocateParent?()
    #expect(main.selection == parent.id && main.visibleSessionIDs.contains(parent.id))
    #expect(main.returnSession?.id == log.id && main.subcallDrawer == nil)
    main.returnFromActivity()
    main.jumpToActivity()
    let previous = try #require(main.subcallDrawer)
    let restarted = WorkspaceSnapshot.Session.make(
      id: parent.id, projectID: 2, title: "重启", lifecycle: AnyoneRunning.rawValue, coreID: 22)
    main.updateWorkspace(
      .make(
        projects: source.projects, sessions: [log, restarted, next], focused: log.id,
        appActive: true, subcallsBySession: source.subcallsBySession))
    previous.onLocateParent?()
    #expect(main.subcallDrawer == nil && main.selection == log.id)
    #expect(main.returnSession == nil)
  }

  @Test func turnCompletionAndProcessExitHaveSeparateLabels() {
    let done = WorkspaceSubcallTimeline(id: 1, subscription: 1, status: .complete)
    let ongoing = SubcallTimelineView(timeline: done, hasLog: true, processRunning: true)
    let exited = SubcallTimelineView(timeline: done, hasLog: true, processRunning: false)
    #expect(ongoing.statusText == "本轮已结束，进程仍在运行")
    #expect(exited.statusText == "本轮已结束")
    let unbound = WorkspaceSubcallTimeline(id: 2, subscription: 4, status: .conflict)
    #expect(
      SubcallTimelineView(timeline: unbound, hasLog: false, processRunning: true).statusText
        == unbound.status.label)
  }

  @Test func closingAnExitedParentTracksItsLastRunningChild() throws {
    _ = NSApplication.shared
    let (source, child) = fixture(parentStatus: AnyoneExited.rawValue)
    let main = MainWindow(size: NSSize(width: 900, height: 600))
    defer { main.window.close() }
    main.showSnapshot(source, selected: child.session, collapsed: [1], now: Date(), preview: nil)
    let menu = try #require(
      main.workspaceMenus().first?.submenu?.items.first { $0.keyEquivalent == "w" })
    func findCloseButton(in view: NSView) -> NSButton? {
      if let button = view as? NSButton,
        button.action == #selector(MainWindow.closeSelectedSession(_:))
      {
        return button
      }
      return view.subviews.lazy.compactMap { findCloseButton(in: $0) }.first
    }
    let content = try #require(main.window.contentView)
    let button = try #require(findCloseButton(in: content))
    func check(_ snapshot: WorkspaceSnapshot, title: String) {
      main.updateWorkspace(snapshot)
      let sidebar = WorkspaceSidebarContent(snapshot: snapshot, collapsed: [1])
      #expect(sidebar.groups[0].sessions[0].closeTitle == title)
      _ = main.validateMenuItem(menu)
      #expect(menu.title == title)
      #expect(!button.isHidden && button.title == title)
    }
    check(source, title: "关闭会话…")
    #expect(main.nextActivity == nil)
    main.selectSession(source.sessions[1].id)
    main.jumpToActivity()
    try #require(main.selection == child.session && main.visibleSessionIDs.contains(child.session))
    #expect(button.toolTip?.contains("1 个子调用") == true)
    let session = source.sessions[0]
    guard case .confirm(let running) = main.closeAction(for: session) else {
      Issue.record("An exited parent still has a running child")
      return
    }
    let alert = MainWindow.closeAlert(for: session, instance: .standard, running: running)
    #expect(alert.informativeText.contains("1 个子调用在运行"))
    #expect(!alert.informativeText.contains("终端和其中的任务将结束"))
    #expect(alert.buttons.first?.keyEquivalent == "\r")
    var finished = source
    finished.subcallsBySession = [:]
    check(finished, title: "移入历史")
    #expect(main.closeAction(for: session) == .archive)
    #expect(main.nextActivity == nil)
    #expect(button.toolTip?.contains("⌘Y") == true)
  }

  @Test func closeNamesOnlyLiveCallsIncludingThoseNotListed() {
    _ = NSApplication.shared
    let (snapshot, running) = fixture()
    var session = snapshot.sessions[0]
    let ended = WorkspaceSnapshot.Subcall.make(
      id: 2, session: session.id, pid: 8, agentKind: "pi", startedAt: running.startedAt,
      endedAt: running.startedAt)
    #expect(WorkspacePresentation.closeAction(for: session, calls: [ended]) == .confirm(running: 0))
    let idle = MainWindow.closeAlert(for: session, instance: .standard, running: 0)
    #expect(!idle.informativeText.contains("子调用"))
    session.extraRunningSubcalls = 2
    guard
      case .confirm(let count) = WorkspacePresentation.closeAction(
        for: session, calls: [running, ended])
    else {
      Issue.record("Expected a confirmation")
      return
    }
    let live = MainWindow.closeAlert(for: session, instance: .isolated(12345), running: count)
    #expect(live.informativeText.contains("3 个子调用"))
    #expect(live.informativeText.contains("中断"))
    #expect(live.buttons.first?.keyEquivalent == "\r")
  }

  @Test func codexTimelineAndLogReplaceEachOtherAndIgnoreOldSubscriptions() throws {
    _ = NSApplication.shared
    let (snapshot, call) = fixture(agent: "codex")
    var follows: [UInt64] = []
    var streams: [WorkspaceSubcallStream] = []
    var stopped = 0
    let main = MainWindow(
      size: NSSize(width: 900, height: 600),
      submitSubcallCommand: { command, completed in
        switch command {
        case .followSubcallTimeline(let id, let revision):
          #expect(id == call.id)
          follows.append(revision)
        case .followSubcallLog(let id, let stream):
          #expect(id == call.id)
          streams.append(stream)
        case .stopSubcallLog: stopped += 1
        default: Issue.record("Unexpected command")
        }
        completed?(.success(.done))
      })
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: call.session, collapsed: [], now: Date(), preview: nil)
    main.openSubcall(call)
    let drawer = try #require(main.subcallDrawer)
    let details = try #require(drawer.subviews.compactMap { $0 as? NSStackView }.first)
    let pages = try #require(
      details.arrangedSubviews.compactMap { $0 as? NSStackView }
        .flatMap(\.arrangedSubviews).compactMap { $0 as? NSSegmentedControl }.first)
    let first = try #require(follows.first)
    #expect(pages.selectedSegment == 0 && drawer.timeline?.status == .waiting)
    let view = WorkspaceSubcallTimeline(
      id: call.id, subscription: first, status: .reading, tokens: 12,
      items: [.init(id: 1, kind: .task, text: "本轮")])
    drawer.receive(view)
    #expect(drawer.timeline == view && streams.isEmpty)
    pages.selectedSegment = 1
    try #require(pages.sendAction(pages.action, to: pages.target))
    #expect(main.window.firstResponder is NSTextView)
    drawer.receive(view)
    #expect(drawer.timeline == nil && streams == [.stderr])
    pages.selectedSegment = 0
    try #require(pages.sendAction(pages.action, to: pages.target))
    #expect(follows.count == 2 && follows.last != first)
    drawer.receive(view)
    #expect(drawer.timeline?.items.isEmpty == true)
    let latest = try #require(follows.last)
    drawer.receive(WorkspaceSubcallTimeline(id: 2, subscription: latest, status: .conflict))
    #expect(drawer.timeline?.status == .waiting)
    drawer.receive(
      WorkspaceSubcallTimeline(id: call.id, subscription: latest, status: .unavailable))
    #expect(drawer.timeline?.status == .unavailable && drawer.stream == nil)
    main.selectSession(snapshot.sessions[1].id)
    #expect(stopped == 1 && main.subcallDrawer == nil)
  }

  @Test func piLogKeepsItsWarningAndCannotBePromotedByALateTimeline() throws {
    _ = NSApplication.shared
    let now = Date()
    let call = WorkspaceSnapshot.Subcall.make(
      id: 4, pid: 17, agentKind: "pi", startedAt: now, endedAt: now,
      stdoutPath: "/tmp/events.jsonl", stderrPath: "/tmp/warning",
      warning: AnyoneSubcallWarningLog.rawValue, warningLine: "usage limit – fixture")
    let drawer = WorkspaceSubcallDrawer(call: call, now: now)
    drawer.select(.stdout)
    drawer.receive(
      WorkspaceSubcallTimeline(
        id: call.id, subscription: 1, status: .complete,
        items: [.init(id: 1, kind: .reply, text: "different run")]))
    #expect(drawer.timeline == nil && drawer.stream == .stdout)
    let details = try #require(drawer.subviews.compactMap { $0 as? NSStackView }.first)
    let warning = details.arrangedSubviews.compactMap { $0 as? NSTextField }
      .first { $0.stringValue.contains("usage limit – fixture") }
    #expect(warning?.isHidden == false)
    let pages = try #require(
      details.arrangedSubviews.compactMap { $0 as? NSStackView }
        .flatMap(\.arrangedSubviews).compactMap { $0 as? NSSegmentedControl }.first)
    #expect(pages.isHidden)
  }

  @Test func agyOnlyOffersVerifiedEventsAndKeepsRawWarningsOnTheLogPage() throws {
    _ = NSApplication.shared
    var (_, pi) = fixture(agent: "pi")
    pi.eventLog = true
    #expect(!pi.hasTimeline)
    let now = Date()
    var call = WorkspaceSnapshot.Subcall.make(
      id: 3, pid: 32, agentKind: "agy", startedAt: now, endedAt: now, stdoutPath: "/tmp/log",
      warning: AnyoneSubcallWarningLog.rawValue, warningLine: "usage limit – private",
      eventLog: true)
    call.warningKeyword = "usage limit"
    let drawer = WorkspaceSubcallDrawer(call: call, now: now)
    drawer.select(.stdout)
    let details = try #require(drawer.subviews.compactMap { $0 as? NSStackView }.first)
    let warning = try #require(
      details.arrangedSubviews.compactMap { $0 as? NSTextField }.first {
        $0.stringValue.contains("usage limit – private")
      })
    drawer.selectTimeline(subscription: 5)
    #expect(warning.stringValue.contains("日志命中「usage limit」"))
    #expect(!warning.stringValue.contains("private"))
    #expect(warning.toolTip?.contains("private") == false)
    drawer.select(.stdout)
    #expect(warning.stringValue.contains("usage limit – private"))
  }

  @Test func anAttributedAgyLogAddsEventsWithoutSwitchingTheCurrentReader() throws {
    _ = NSApplication.shared
    var (snapshot, call) = fixture(agent: "agy", stdoutPath: "/tmp/output.json")
    var subscriptions = 0
    let main = MainWindow(
      size: NSSize(width: 900, height: 600),
      submitSubcallCommand: {
        command, completed in
        if case .followSubcallTimeline = command { subscriptions += 1 }
        completed?(.success(.done))
      })
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: call.session, collapsed: [], now: Date(), preview: nil)
    main.openSubcall(call)
    let drawer = try #require(main.subcallDrawer)
    #expect(drawer.timeline == nil && subscriptions == 0)
    let oldStream = drawer.stream
    call.eventLog = true
    snapshot.subcallsBySession[call.session] = [call]
    main.updateWorkspace(snapshot)
    #expect(drawer.stream == oldStream && subscriptions == 0)
    drawer.onTimeline?()
    #expect(subscriptions == 1 && drawer.timeline?.id == call.id)
    call.eventLog = false
    snapshot.subcallsBySession[call.session] = [call]
    main.updateWorkspace(snapshot)
    #expect(drawer.timeline?.status == .conflict && drawer.stream == nil)
    drawer.receive(
      .init(
        id: call.id, subscription: try #require(drawer.timeline?.subscription),
        status: .complete, items: [.init(id: 1, kind: .reply, text: "stale")]))
    #expect(drawer.timeline?.items.isEmpty == true)
    drawer.onStream?(oldStream)
    #expect(drawer.stream == oldStream && drawer.timeline == nil)
  }

  @Test func timelinePreviewMarksTruncationAndPreservesTheFullText() {
    let prefix = String(repeating: "甲", count: 95) + "👩🏽‍💻"
    let exact = WorkspaceSubcallTimeline.Entry(id: 1, kind: .task, text: prefix)
    let longer = WorkspaceSubcallTimeline.Entry(id: 2, kind: .message, text: prefix + "尾")
    #expect(exact.preview == prefix)
    #expect(longer.preview == prefix + "…")
    #expect(longer.text == prefix + "尾")
  }

  @Test func timelineCopiesTheBorrowedRowsAndPreservesMissingAndZeroValues() throws {
    let raw = withTerminalText("echo 你好") { text in
      var row = AnyoneTimelineItem()
      row.sequence = 12
      row.kind = AnyoneTimelineCommand.rawValue
      row.text = text
      row.has_exit_code = true
      row.has_result = true
      row.succeeded = true
      return withUnsafePointer(to: &row) { ptr in
        var snapshot = AnyoneSubcallTimeline()
        snapshot.id = 7
        snapshot.subscription = 17
        snapshot.status = AnyoneTimelineComplete.rawValue
        snapshot.has_tokens = true
        snapshot.items = ptr
        snapshot.item_count = 1
        let copied = WorkspaceSubcallTimeline(snapshot)
        snapshot.items = nil
        #expect(WorkspaceSubcallTimeline(snapshot) == nil)
        return copied
      }
    }
    let view = try #require(raw)
    #expect(view.id == 7 && view.subscription == 17 && view.status == .complete)
    #expect(view.model == nil && view.effort == nil && view.tokens == 0)
    #expect(
      view.items == [.init(id: 12, kind: .command, text: "echo 你好", exitCode: 0, succeeded: true)])
  }

  @Test func compactDetailsCoverThePaneAndYieldToTheTerminalWithoutResizingIt() async throws {
    _ = NSApplication.shared
    let (snapshot, call) = fixture()
    let terminal = TerminalView(argv: [])
    var stops = 0
    let main = MainWindow(
      size: NSSize(width: 720, height: 440), terminal: terminal,
      submitSubcallCommand: { command, completed in
        if case .stopSubcallLog = command { stops += 1 }
        completed?(.success(.done))
      })
    defer { main.window.close() }
    func settle() async {
      main.window.contentView?.layoutSubtreeIfNeeded()
      await withCheckedContinuation { done in
        DispatchQueue.main.async { done.resume() }
      }
    }
    main.showSnapshot(snapshot, selected: call.session, collapsed: [], now: Date(), preview: nil)
    await settle()
    let size = terminal.frame.size
    try #require(size.width > WorkspaceSubcallDrawer.minimumWidth && size.width < 500)
    try #require(main.window.makeFirstResponder(terminal))
    main.openSubcall(call)
    await settle()
    let drawer = try #require(main.subcallDrawer)
    #expect(drawer.frame.width == size.width)
    #expect(terminal.frame.size == size)
    #expect(main.window.firstResponder is NSTextView)

    main.window.setContentSize(NSSize(width: 1100, height: 600))
    await settle()
    #expect(main.subcallDrawer === drawer)
    #expect(drawer.frame.width < terminal.frame.width)
    #expect(drawer.frame.maxX == terminal.frame.maxX)
    #expect(drawer.frame.height == terminal.frame.height)
    try #require(main.window.makeFirstResponder(terminal))
    await settle()
    #expect(main.subcallDrawer === drawer)
    main.window.setContentSize(NSSize(width: 720, height: 440))
    await settle()
    #expect(main.subcallDrawer == nil)
    #expect(terminal.frame.size == size)
    #expect(main.window.firstResponder === terminal)
    #expect(stops == 1)

    main.openSubcall(call)
    await settle()
    let reopened = try #require(main.subcallDrawer)
    try #require(main.window.makeFirstResponder(terminal))
    main.openSubcall(call)
    await settle()
    #expect(main.subcallDrawer === reopened)
    #expect(stops == 1)
    try #require(main.window.makeFirstResponder(terminal))
    await settle()
    #expect(main.subcallDrawer == nil)
    #expect(main.window.firstResponder === terminal)
    #expect(stops == 2)
  }

  @Test(arguments: [720.0, 1100.0])
  func closingDetailsRevealsInputBeforeTheNextKey(width: CGFloat) throws {
    _ = NSApplication.shared
    let (snapshot, call) = fixture(activeCore: 1)
    let window = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: width, height: 500),
      styleMask: .titled, backing: .buffered, defer: false)
    let terminal = TerminalView(argv: [])
    let main = MainWindow(size: window.frame.size, terminal: terminal, nativeWindow: window)
    defer { window.close() }
    main.showSnapshot(snapshot, selected: call.session, collapsed: [], now: Date(), preview: nil)
    window.contentView?.layoutSubtreeIfNeeded()
    let frame = terminal.frame
    main.openSubcall(call)
    let drawer = try #require(main.subcallDrawer)
    let content = try #require(drawer.superview)
    try #require(main.subcallDrawerHasFocus && !drawer.frame.isEmpty)
    #expect(terminal.coveredByDetails == (width == 720))
    #expect(terminal.frame == frame)
    let arriving = drawer.layer?.animation(forKey: "subcall.arrival") != nil
    #expect(arriving == !MotionTokens.reduceMotion)
    var input: [TerminalInputEvent] = []
    terminal.sendInput = { event in
      if case .focus = event { return }
      input.append(event)
    }
    let escape = try key(53, "\u{1b}", windowNumber: window.windowNumber)
    window.sendEvent(escape)
    #expect(drawer.superview == nil && main.subcallDrawer == nil)
    #expect(window.firstResponder === terminal && !terminal.coveredByDetails)
    #expect(terminal.frame == frame)
    // No snapshot may remain above the live terminal, even for one animation frame.
    let snapshotRemains = content.layer?.sublayers?.contains { layer in
      layer.contents != nil && !content.subviews.contains { $0.layer === layer }
    }
    #expect(snapshotRemains != true)
    #expect(drawer.layer?.animation(forKey: "subcall.arrival") == nil)
    window.sendEvent(try key(53, "\u{1b}", repeatKey: true, windowNumber: window.windowNumber))
    window.sendEvent(try key(53, "\u{1b}", type: .keyUp, windowNumber: window.windowNumber))
    #expect(input.isEmpty)
    window.sendEvent(escape)
    #expect(input == [.key(.init(escape, action: UInt32(ANYONE_KEY_PRESS)))])
  }

  @Test func switchingSessionsClosesDrawerStopsFollowAndReturnsEscapeToTerminal() throws {
    _ = NSApplication.shared
    let (snapshot, call) = fixture()
    let second = snapshot.sessions[1].id
    let terminal = TerminalView(argv: [])
    var commands: [String] = []
    let main = MainWindow(
      size: NSSize(width: 900, height: 600), terminal: terminal,
      submitSubcallCommand: { command, completed in
        switch command {
        case .followSubcallLog(let id, let stream):
          #expect(id == call.id && stream == .stderr)
          commands.append("follow")
        case .stopSubcallLog: commands.append("stop")
        default: Issue.record("Unexpected subcall command")
        }
        completed?(.success(.done))
      })
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: call.session, collapsed: [], now: Date(), preview: nil)
    main.openSubcall(call)
    let root = try #require(main.window.contentView)
    let drawer = try #require(subcallDrawer(in: root))
    #expect(drawer.window === main.window)
    #expect(main.window.firstResponder is NSTextView)
    #expect(commands == ["follow"])
    #expect(main.window.handleLogEscape?() == false)

    main.selectSession(second)
    #expect(main.selection == second)
    #expect(drawer.superview == nil)
    #expect(commands == ["follow", "stop"])
    #expect(main.window.firstResponder === terminal)

    var input: [TerminalInputEvent] = []
    terminal.sendInput = { input.append($0) }
    let escape = try key(53, "\u{1b}", timestamp: 0, windowNumber: main.window.windowNumber)
    main.window.sendEvent(escape)
    #expect(input.last == .key(.init(escape, action: UInt32(ANYONE_KEY_PRESS))))
    #expect(commands == ["follow", "stop"])
  }

  @Test(arguments: [true, false]) func replacedLogShowsNoticeUntilAnotherStreamOrCall(
    hasText: Bool
  ) throws {
    _ = NSApplication.shared
    var (snapshot, call) = fixture(stdoutPath: "/tmp/stdout")
    let other = WorkspaceSnapshot.Subcall.make(
      id: 2, session: call.session, pid: 43, startedAt: call.startedAt, stderrPath: "/tmp/other")
    snapshot.subcallsBySession[call.session] = [call, other]
    var commands: [WorkspaceSubcallStream] = []
    let main = MainWindow(
      size: NSSize(width: 900, height: 600),
      submitSubcallCommand: { command, completed in
        if case .followSubcallLog(_, let stream) = command { commands.append(stream) }
        completed?(.success(.done))
      })
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: call.session, collapsed: [], now: Date(), preview: nil)
    main.openSubcall(call)
    let root = try #require(main.window.contentView)
    let drawer = try #require(subcallDrawer(in: root))
    let details = try #require(drawer.subviews.compactMap { $0 as? NSStackView }.first)
    let picker = try #require(
      details.arrangedSubviews.compactMap { $0 as? NSSegmentedControl }.first)
    let placeholder = try #require(drawer.subviews.compactMap { $0 as? NSTextField }.first)
    let scroll = try #require(drawer.subviews.compactMap { $0 as? NSScrollView }.first)
    let log = try #require(scroll.documentView as? NSTextView)
    let previous = hasText ? "previous log\n" : ""
    drawer.receive(.init(id: call.id, stream: .stderr, reset: true, text: previous))
    drawer.receive(
      .init(id: call.id, stream: .stderr, reset: false, text: "", stopReason: .fileReplaced))
    drawer.receive(.init(id: call.id, stream: .stderr, reset: true, text: "late"))

    let message = "已停止跟随：日志文件已被替换，这个路径现在是另一个文件"
    let notice = try #require(
      details.arrangedSubviews.compactMap { $0 as? NSTextField }.first { $0.stringValue == message }
    )
    #expect(!notice.isHidden && notice.textColor == .secondaryLabelColor)
    #expect(log.string == previous)
    #expect(placeholder.isHidden == hasText)
    if !hasText { #expect(placeholder.stringValue == message) }

    #expect(picker.selectedSegment == 0)
    try #require(picker.sendAction(picker.action, to: picker.target))
    #expect(commands == [.stderr])
    #expect(!notice.isHidden && notice.stringValue == message)

    picker.selectedSegment = 1
    try #require(picker.sendAction(picker.action, to: picker.target))
    #expect(commands == [.stderr, .stdout])
    #expect(notice.isHidden && notice.stringValue.isEmpty)
    #expect(!placeholder.isHidden && placeholder.stringValue == "暂无输出")

    drawer.receive(
      .init(id: call.id, stream: .stdout, reset: false, text: "", stopReason: .fileReplaced))
    #expect(!notice.isHidden)
    #expect(!placeholder.isHidden && placeholder.stringValue == message)
    main.openSubcall(other)
    let newDrawer = try #require(subcallDrawer(in: root))
    #expect(newDrawer.call.id == other.id && drawer.superview == nil)
    let newDetails = try #require(newDrawer.subviews.compactMap { $0 as? NSStackView }.first)
    #expect(
      !newDetails.arrangedSubviews.compactMap { $0 as? NSTextField }.contains {
        !$0.isHidden && $0.stringValue == message
      })
    #expect(commands == [.stderr, .stdout, .stderr])
  }

  @Test(arguments: [true, false]) func removalOnlyReturnsFocusFromTheDrawer(drawerFocused: Bool)
    throws
  {
    _ = NSApplication.shared
    let (snapshot, call) = fixture()
    let terminal = TerminalView(argv: [])
    let main = MainWindow(size: NSSize(width: 900, height: 600), terminal: terminal)
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: call.session, collapsed: [], now: Date(), preview: nil)
    main.openSubcall(call)
    let root = try #require(main.window.contentView)
    let drawer = try #require(subcallDrawer(in: root))
    try #require(main.window.firstResponder is NSTextView)
    let other = NSTextView(frame: NSRect(x: 0, y: 0, width: 100, height: 32))
    if !drawerFocused {
      root.addSubview(other)
      try #require(main.window.makeFirstResponder(other))
    }

    var removed = snapshot
    removed.subcallsBySession = [:]
    main.updateWorkspace(removed)
    #expect(drawer.superview == nil)
    #expect(main.window.firstResponder === (drawerFocused ? terminal : other))
  }

  @Test func staleNotificationsPreserveInputDrawerFocusAndReturnPoint() throws {
    _ = NSApplication.shared
    let launch = UUID()
    var input = WorkspaceSnapshot.Session.make(projectID: 1, coreID: 1)
    input.runUS = 100
    var parent = WorkspaceSnapshot.Session.make(projectID: 2, coreID: 2)
    parent.runUS = 202
    let current = WorkspaceSnapshot.Subcall.make(
      id: 7, session: parent.id, warning: AnyoneSubcallWarningWaitingStdin.rawValue)
    let snapshot = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "A", root: "/tmp/A"), .init(id: 2, name: "B", root: "/tmp/B")],
      sessions: [input, parent], focused: input.id, appActive: true,
      subcallsBySession: [parent.id: [current]])
    let main = MainWindow(size: .init(width: 940, height: 598), instance: .isolated(42))
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: input.id, collapsed: [2], now: Date(), preview: nil)
    main.visitActivity(parent.id)
    let drawer = try #require(main.subcallDrawer)
    let responder = try #require(main.window.firstResponder)
    let revision = main.selectionRevision
    try #require(main.returnSession?.id == input.id)
    for info in [
      [
        "session": parent.id.uuidString, "runUS": "202", "subcall": "99",
        "launch": launch.uuidString,
      ],
      ["session": parent.id.uuidString, "runUS": "101"],
      [
        "session": parent.id.uuidString, "runUS": "101", "subcall": "7",
        "launch": launch.uuidString,
      ],
      [
        "session": input.id.uuidString, "runUS": "100", "subcall": "7", "launch": launch.uuidString,
      ],
    ] {
      let stale = try #require(WorkspaceNotificationTarget(userInfo: info, launch: launch))
      #expect(!main.revealNotification(stale))
      #expect(main.selection == input.id && main.selectionRevision == revision)
      #expect(main.subcallDrawer === drawer && main.window.firstResponder === responder)
      #expect(main.returnSession?.id == input.id && !main.visibleSessionIDs.contains(parent.id))
    }
  }

  @Test func notificationPayloadRejectsLegacyDamagedAndPreviousLaunchSubcallTargets() {
    let launch = UUID()
    let session = UUID().uuidString
    let main: [String: Any] = ["session": session, "runUS": "101"]
    let child = main.merging(["subcall": "7", "launch": launch.uuidString]) { _, new in new }
    #expect(WorkspaceNotificationTarget(userInfo: child, launch: UUID()) == nil)
    for payload in [main, child] {
      for key in payload.keys {
        var broken = payload
        broken.removeValue(forKey: key)
        #expect(WorkspaceNotificationTarget(userInfo: broken, launch: launch) == nil)
        broken[key] = "bad"
        #expect(WorkspaceNotificationTarget(userInfo: broken, launch: launch) == nil)
      }
    }
    for invalid: Any in [0, 7, "", "-1", "0", "01", "+1", "1.0", " 1", "18446744073709551616"] {
      var broken = child
      broken["subcall"] = invalid
      #expect(WorkspaceNotificationTarget(userInfo: broken, launch: launch) == nil)
      broken = main
      broken["runUS"] = invalid
      #expect(WorkspaceNotificationTarget(userInfo: broken, launch: launch) == nil)
    }
  }

  @Test func automaticDrawerReservesRoomForBothTheTerminalAndItsCursor() {
    _ = NSApplication.shared
    let pane = WorkspaceTerminalPane()
    pane.frame = NSRect(x: 0, y: 0, width: 520, height: 400)
    pane.layoutSubtreeIfNeeded()
    #expect(!pane.canShowAutomatically(cursor: nil))
    pane.frame.size.width = 780
    pane.layoutSubtreeIfNeeded()
    #expect(pane.canShowAutomatically(cursor: CGRect(x: 15, y: 300, width: 7, height: 14)))
    #expect(!pane.canShowAutomatically(cursor: CGRect(x: 600, y: 300, width: 7, height: 14)))
  }

  @Test func autoOfferOnlyOccursOnceInAContinuouslyActiveAttachment() {
    let (snapshot, call) = fixture(activeCore: 5)
    var empty = snapshot
    empty.subcallsBySession = [:]
    let state = SidebarState()
    state.watchSubcalls(of: snapshot.sessions[0], now: call.startedAt.addingTimeInterval(-1))
    #expect(state.observeSubcalls(in: snapshot, after: nil) == nil)
    #expect(state.observeSubcalls(in: snapshot, after: empty)?.id == call.id)
    state.viewedSubcallID = nil
    #expect(state.observeSubcalls(in: snapshot, after: snapshot) == nil)
    let hidden = SidebarState()
    hidden.watchSubcalls(
      of: snapshot.sessions[0], listed: false, now: call.startedAt.addingTimeInterval(-1))
    #expect(hidden.observeSubcalls(in: snapshot, after: empty)?.id == call.id)
    #expect(hidden.expandedSubcalls.isEmpty)
    hidden.watchSubcalls(
      of: snapshot.sessions[0], listed: true, now: call.startedAt.addingTimeInterval(1))
    hidden.observeSubcalls(in: snapshot, after: empty)
    #expect(hidden.expandedSubcalls.isEmpty)
    let background = WorkspaceSnapshot.make(
      projects: empty.projects, sessions: empty.sessions, focused: call.session)
    #expect(state.observeSubcalls(in: snapshot, after: background) == nil)
    state.watchSubcalls(of: nil)
    state.watchSubcalls(of: snapshot.sessions[0], now: call.startedAt.addingTimeInterval(1))
    #expect(state.observeSubcalls(in: snapshot, after: empty) == nil)
  }

  @Test func onlyANewLiveCallInTheContinuouslyFocusedAttachmentExpandsItsParent() {
    let (snapshot, call) = fixture(activeCore: 5)
    let parent = snapshot.sessions[0]
    var empty = snapshot
    empty.subcallsBySession = [:]
    let before = call.startedAt.addingTimeInterval(-1)
    let after = call.startedAt.addingTimeInterval(1)
    let state = SidebarState()
    state.viewedSubcallID = 73
    state.watchSubcalls(of: parent, now: before)
    state.observeSubcalls(in: empty, after: nil)
    state.watchSubcalls(of: parent, now: after)
    state.observeSubcalls(in: snapshot, after: empty)
    #expect(state.expandedSubcalls == [parent.id])
    #expect(state.viewedSubcallID == 73)
    #expect(state.focusRequest == 0)
    state.expandedSubcalls.remove(parent.id)
    state.observeSubcalls(in: snapshot, after: snapshot)
    #expect(state.expandedSubcalls.isEmpty)

    var more = snapshot
    let second = WorkspaceSnapshot.Subcall.make(
      id: 2, session: parent.id, pid: 99, agentKind: "pi", startedAt: after)
    more.subcallsBySession[parent.id]?.append(second)
    state.observeSubcalls(in: more, after: snapshot)
    #expect(state.expandedSubcalls == [parent.id])
    state.observeSubcalls(in: empty, after: more)
    #expect(state.expandedSubcalls.isEmpty)
  }

  @Test func visibilityChangesBetweenScansStartANewObservationInterval() {
    let (snapshot, call) = fixture(activeCore: 8)
    let parent = snapshot.sessions[0]
    var empty = snapshot
    empty.subcallsBySession = [:]
    let before = call.startedAt.addingTimeInterval(-1)
    let after = call.startedAt.addingTimeInterval(1)
    let state = SidebarState()
    state.watchSubcalls(of: parent, now: before)
    state.observeSubcalls(in: snapshot, after: nil)
    #expect(state.expandedSubcalls.isEmpty)

    // Hide and reveal the sidebar (or switch away and back) before the
    // first scan containing a process that started while hidden.
    for other in [nil, snapshot.sessions[1]] {
      state.watchSubcalls(of: other, now: before)
      state.watchSubcalls(of: parent, now: after)
      state.observeSubcalls(in: snapshot, after: empty)
      #expect(state.expandedSubcalls.isEmpty)
    }

    // No snapshot is needed between becoming visible and a new call.
    state.watchSubcalls(of: nil, now: before)
    state.observeSubcalls(in: empty, after: empty)
    state.watchSubcalls(of: parent, now: before)
    state.observeSubcalls(in: snapshot, after: empty)
    #expect(state.expandedSubcalls == [parent.id])
  }

  @Test func automaticDetailsPreferTheFirstUsableCallInTheBatch() {
    let (base, usable) = fixture(activeCore: 7)
    let noFiles = WorkspaceSnapshot.Subcall.make(
      id: 2, session: usable.session, pid: 80, agentKind: "codex", startedAt: usable.startedAt)
    var empty = base
    empty.subcallsBySession = [:]
    let state = SidebarState()
    state.watchSubcalls(of: base.sessions[0], now: usable.startedAt.addingTimeInterval(-1))
    var batch = base
    batch.subcallsBySession[usable.session] = [noFiles]
    #expect(state.observeSubcalls(in: batch, after: empty) == nil)
    batch.subcallsBySession[usable.session] = [noFiles, usable]
    #expect(state.observeSubcalls(in: batch, after: empty)?.id == usable.id)
    let pathOnly = WorkspaceSnapshot.Subcall.make(
      id: 3, session: usable.session, pid: 81, agentKind: "codex", startedAt: usable.startedAt,
      resultPath: "/tmp/pending")
    #expect(WorkspaceSubcallStream.result.path(in: pathOnly) == "/tmp/pending")
    batch.subcallsBySession[usable.session] = [pathOnly, usable]
    #expect(state.observeSubcalls(in: batch, after: empty)?.id == usable.id)
    let firstSeen = batch
    var regular = pathOnly
    regular.automaticLog = .result
    batch.subcallsBySession[usable.session] = [regular, usable]
    #expect(state.observeSubcalls(in: batch, after: empty)?.id == regular.id)
    #expect(state.observeSubcalls(in: batch, after: firstSeen) == nil)
    var seeking = noFiles
    seeking.timelineCandidate = true
    batch.subcallsBySession[usable.session] = [seeking, usable]
    #expect(state.observeSubcalls(in: batch, after: empty)?.id == seeking.id)
  }

  @Test func anEndedCallOrAnInactiveWindowNeverExpands() {
    let (active, call) = fixture(activeCore: 7)
    let parent = active.sessions[0]
    var empty = active
    empty.subcallsBySession = [:]
    let state = SidebarState()
    state.watchSubcalls(of: parent, now: call.startedAt.addingTimeInterval(-1))
    var ended = empty
    ended.subcallsBySession[call.session] = [
      .make(
        id: 12, session: call.session, pid: 7, agentKind: "pi", startedAt: call.startedAt,
        endedAt: call.startedAt)
    ]
    state.observeSubcalls(in: ended, after: empty)
    #expect(state.expandedSubcalls.isEmpty)
    let background = WorkspaceSnapshot.make(
      projects: active.projects, profiles: active.profiles, sessions: active.sessions,
      focused: parent.id, subcallsBySession: active.subcallsBySession)
    state.observeSubcalls(in: background, after: ended)
    #expect(state.expandedSubcalls.isEmpty)
    state.observeSubcalls(in: active, after: background)
    #expect(state.expandedSubcalls.isEmpty)
  }

  @Test func nestedCallsPreserveSiblingOrderCountsAndSelectionWhenAParentArrivesLate() throws {
    let (original, first) = fixture(agent: "claude")
    func call(_ id: UInt64, _ parent: UInt64?) -> WorkspaceSnapshot.Subcall {
      .make(
        id: id, session: first.session, pid: Int32(id) + 41, agentKind: "codex", model: "sol",
        effort: "high", cwd: first.cwd, startedAt: first.startedAt,
        warning: AnyoneSubcallNoWarning.rawValue, parentID: parent)
    }
    var snapshot = original
    let calls = [call(3, 2), first, call(2, 1), call(4, 1), call(5, nil)]
    snapshot.subcallsBySession[first.session] = calls
    let tree = SubcallBranch.forest(calls)
    #expect(tree.map(\.id) == [1, 5])
    let branch = try #require(tree.first)
    #expect(branch.children.map(\.id) == [2, 4])
    #expect(branch.children.first?.children.map(\.id) == [3])
    let sidebar = WorkspaceSidebarContent(snapshot: snapshot, selected: first.session)
    #expect(sidebar.visibleSessions == original.sessions.map(\.id))
    #expect(sidebar.groups[0].runningSubcalls == 5)
    #expect(sidebar.activity.working == [first.session])
    let row = try #require(sidebar.groups.first?.sessions.first)
    #expect(row.callDetails(calls[0], now: Date()).contains("来自 Codex · PID 43"))
    let state = SidebarState()
    state.viewedSubcallID = 3
    state.content = sidebar
    snapshot.subcallsBySession[first.session] = [call(3, nil), call(5, nil)]
    state.content = .init(snapshot: snapshot, selected: first.session)
    #expect(state.viewedSubcallID == 3)
    #expect(SubcallBranch.forest([call(3, 2)]).map(\.id) == [3])
  }

  @Test func concurrentCallsKeepTheirIdentityWithoutDisclosingLogTextInTheSidebar() {
    let (original, first) = fixture(agent: "codex")
    var snapshot = original
    let other = WorkspaceSnapshot.Subcall.make(
      id: 2, session: first.session, pid: 47, agentKind: first.agentKind, model: first.model,
      effort: first.effort, cwd: first.cwd, startedAt: first.startedAt,
      warning: AnyoneSubcallWarningLog.rawValue, warningLine: "usage limit · PRIVATE")
    snapshot.subcallsBySession[first.session]?.append(other)
    let sidebar = WorkspaceSidebarContent(snapshot: snapshot, collapsed: [1])
    let row = sidebar.groups[0].sessions[0]
    #expect(row.callName(first) == "codex · PID 42")
    #expect(row.callName(other) == "codex · PID 47")
    #expect(sidebar.groups[0].alerts == ["原会话 · codex · PID 47 · 运行中 · 日志告警"])
    let details = row.callDetails(other, now: Date()).joined()
    #expect(details.contains("PID 47") && details.contains("日志含告警关键词"))
    #expect(!details.contains("PRIVATE"))
  }

  @Test func collapsedProjectsKeepAlertAttributionAndOverflowOutsideSessionNumbering() {
    let (snapshot, call) = fixture()
    var sessions = snapshot.sessions
    sessions[0].extraRunningSubcalls = 2
    let warning = WorkspaceSnapshot.Subcall.make(
      id: 3, session: call.session, pid: 99, agentKind: "pi", startedAt: call.startedAt,
      endedAt: call.startedAt, warning: AnyoneSubcallWarningLog.rawValue, warningLine: "usage limit"
    )
    let mixed = WorkspaceSnapshot.make(
      projects: snapshot.projects, sessions: sessions, focused: call.session,
      subcallsBySession: [call.session: [call, warning]])
    let visible = WorkspaceSidebarContent(snapshot: mixed, selected: call.session)
    #expect(visible.visibleSessions == sessions.map(\.id))
    #expect(WorkspacePresentation.numberedSession(2, in: visible.visibleSessions) == sessions[1].id)
    #expect(visible.groups[0].sessions[0].endedSubcalls == 1)
    let hidden = WorkspaceSidebarContent(snapshot: mixed, collapsed: [1], selected: call.session)
    #expect(hidden.groups[0].runningSubcalls == 3)
    #expect(hidden.groups[0].alerts == ["原会话 · pi · 已结束 · 日志告警"])
    #expect(hidden.groups[0].warning == .log)
    #expect(hidden.visibleSessions.isEmpty && !hidden.hasVisibleRunningSubcalls)
  }

  @Test func sidebarClockRunsOnlyForActiveSubcallsAndRefreshesOnReveal() throws {
    let (snapshot, _) = fixture()
    var withoutCalls = snapshot
    withoutCalls.subcallsBySession = [:]
    let state = SidebarState()
    defer { state.stopTimeRefresh() }
    state.content = WorkspaceSidebarContent(snapshot: withoutCalls)
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    #expect(state.subcallTimeRefresh == nil)

    state.content = WorkspaceSidebarContent(snapshot: snapshot)
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    let subcallTimer = try #require(state.subcallTimeRefresh)
    #expect(subcallTimer.timeInterval == 1)

    let observation = ClockObservation()
    withObservationTracking {
      _ = state.content.visibleSessions
    } onChange: {
      MainActor.assumeIsolated { observation.sessionChanged = true }
    }
    withObservationTracking {
      _ = state.subcallNow
    } onChange: {
      MainActor.assumeIsolated { observation.subcallChanged = true }
    }
    subcallTimer.fire()
    #expect(observation.subcallChanged && !observation.sessionChanged)

    state.content = WorkspaceSidebarContent(snapshot: snapshot, collapsed: [1])
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    #expect(state.subcallTimeRefresh == nil && !subcallTimer.isValid)
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: false, runningDrawer: true)
    #expect(state.subcallTimeRefresh?.isValid == true)

    state.content = WorkspaceSidebarContent(snapshot: snapshot)
    state.updateTimeRefresh(windowVisible: false, sidebarVisible: true, runningDrawer: true)
    #expect(state.subcallTimeRefresh == nil)
    state.subcallNow = .distantPast
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: true)
    let refreshed = state.subcallNow
    #expect(refreshed != .distantPast)
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: true)
    #expect(state.subcallNow == refreshed)

    state.content = WorkspaceSidebarContent(snapshot: withoutCalls)
    state.updateTimeRefresh(windowVisible: true, sidebarVisible: true, runningDrawer: false)
    #expect(state.subcallTimeRefresh == nil)
  }

  @MainActor private final class ClockObservation {
    var sessionChanged = false
    var subcallChanged = false
  }

  private func subcallDrawer(in view: NSView) -> WorkspaceSubcallDrawer? {
    if let drawer = view as? WorkspaceSubcallDrawer { return drawer }
    return view.subviews.lazy.compactMap { subcallDrawer(in: $0) }.first
  }

  private func fixture(
    agent: String = "claude", stdoutPath: String? = nil, activeCore: UInt64? = nil,
    parentStatus: UInt32 = AnyoneReady.rawValue
  ) -> (WorkspaceSnapshot, WorkspaceSnapshot.Subcall) {
    let now = Date()
    let sessions = [("原会话", parentStatus), ("目标会话", AnyoneReady.rawValue)].map { title, status in
      WorkspaceSnapshot.Session.make(
        agentKind: "shell", title: title, lifecycle: status, coreID: activeCore, now: now)
    }
    let parent = sessions[0].id
    let call = WorkspaceSnapshot.Subcall.make(
      session: parent, agentKind: agent, model: "sol", effort: "high", startedAt: now,
      stdoutPath: stdoutPath, stderrPath: "/tmp/sample", automaticLog: .stderr)
    return (
      WorkspaceSnapshot.make(
        projects: [.init(id: 1, name: "样例", root: "/tmp")], sessions: sessions, focused: parent,
        appActive: activeCore != nil, subcallsBySession: [parent: [call]]),
      call
    )
  }
}
