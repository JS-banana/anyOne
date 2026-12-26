import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

struct WorkspacePresentationTests {
  private typealias Session = WorkspaceSnapshot.Session

  @Test(arguments: [(6, "06:24"), (18, "18:24")])
  func fixedActivityTimesKeepMorningAndAfternoonDistinct(hour: Int, expected: String) throws {
    let today = Calendar.current.startOfDay(for: Date())
    let date = try #require(
      Calendar.current.date(bySettingHour: hour, minute: 24, second: 0, of: today))
    #expect(WorkspacePresentation.localTime(date) == expected)
    #expect(
      WorkspacePresentation.title(nil, agent: "claude", createdAt: date) == "Claude · " + expected
    )
  }

  @Test func copiesDaemonUpdateFieldsFromCore() {
    var raw = AnyoneWorkspaceSnapshot()
    #expect(!WorkspaceSnapshot(raw).daemonOutdated)
    #expect(!WorkspaceSidebarContent(snapshot: WorkspaceSnapshot(raw)).daemonAliveSessionsValid)
    raw.daemon_outdated = true
    raw.daemon_updating = true
    raw.daemon_alive_sessions = 3
    raw.daemon_generation = 42
    raw.daemon_alive_sessions_valid = true
    let snapshot = WorkspaceSnapshot(raw)
    #expect(snapshot.daemonOutdated)
    #expect(snapshot.daemonUpdating)
    #expect(snapshot.daemonAliveSessions == 3)
    #expect(snapshot.daemonGeneration == 42)
    let sidebar = WorkspaceSidebarContent(snapshot: snapshot)
    #expect(sidebar.daemonOutdated)
    #expect(sidebar.daemonUpdating)
    #expect(sidebar.daemonAliveSessionsValid)
  }

  @Test @MainActor func daemonUpdateConfirmationDefaultsToCancel() {
    _ = NSApplication.shared
    let alert = MainWindow.daemonRestartAlert(aliveSessions: 3)
    #expect(alert.messageText == "更新守护进程？")
    #expect(alert.informativeText.contains("将结束 3 个运行中的会话"))
    #expect(alert.informativeText.contains("检查能否继续原对话"))
    #expect(alert.informativeText.contains("重新选择预设"))
    #expect(alert.buttons.map(\.title) == ["取消", "更新"])
    #expect(alert.buttons.first?.keyEquivalent == "\r")
    #expect(alert.buttons.last?.hasDestructiveAction == true)
  }

  @Test func daemonUpdateReportsStaleConfirmationAndReconciliationDetails() {
    #expect(
      WorkspaceError(status: AnyoneDaemonChanged.rawValue).message == "守护进程的状态有变化，请重新确认")
    #expect(
      WorkspaceError(status: AnyoneDaemonExecutableUnavailable.rawValue).message
        == "找不到新版守护进程，请重新打开 App")
    #expect(
      WorkspaceError(status: AnyoneDaemonAdoptionPending.rawValue).message
        == "正在接管运行中的会话，请稍后再试")
    #expect(
      WorkspaceError(status: AnyoneStoreError.rawValue, detail: "ConstraintViolation (1811)")
        .message
        == "会话对账失败（ConstraintViolation (1811)）")
  }

  @Test(arguments: [
    (AnyoneStarting.rawValue, "启动中", 0xa3b0c4 as UInt32, false),
    (AnyoneRunning.rawValue, "运行中", 0x78aaff as UInt32, false),
    (AnyoneWaitingPermission.rawValue, "等你确认权限", 0xf4ac65 as UInt32, false),
    (AnyoneWaitingQuestion.rawValue, "等你回答提问", 0xf4ac65 as UInt32, false),
    (AnyoneWaitingAuth.rawValue, "等你登录", 0xf4ac65 as UInt32, false),
    (AnyoneReady.rawValue, "就绪", 0x9acb84 as UInt32, false),
    (AnyoneError.rawValue, "错误", 0xf38b89 as UInt32, false),
    (AnyoneExited.rawValue, "已退出", 0x858c9c as UInt32, false),
    (AnyoneDormant.rawValue, "休眠", 0x858c9c as UInt32, true),
    (AnyoneClosing.rawValue, "关闭中", 0xa3b0c4 as UInt32, false),
  ])
  func lifecyclePresentation(lifecycle: UInt32, text: String, rgb: UInt32, hollow: Bool) {
    let status = WorkspaceSessionStatus(lifecycle)
    #expect(status.text == text)
    #expect(status.tone.dark == rgb)
    #expect(status.hollow == hollow)
  }

  @Test func numberingUsesRenderedProjectAndSessionOrder() {
    let first = (1...9).map { _ in Session.make(projectID: 1) }
    let collapsed = Session.make(projectID: 2)
    let front = Session.make(projectID: 3)
    let snapshot = WorkspaceSnapshot.make(
      projects: [3, 2, 1].map { .init(id: $0, name: "项目 \($0)", root: "/tmp") },
      sessions: first + [collapsed, front])
    let visible = WorkspaceSidebarContent(snapshot: snapshot, collapsed: [2]).visibleSessions
    #expect(visible == [front.id] + first.map(\.id))
    #expect(WorkspacePresentation.numberedSession(1, in: visible) == front.id)
    #expect(WorkspacePresentation.numberedSession(2, in: visible) == first[0].id)
    #expect(WorkspacePresentation.numberedSession(9, in: visible) == first[7].id)
    #expect(WorkspacePresentation.numberedSession(10, in: visible) == nil)
    #expect(WorkspacePresentation.numberedSession(2, in: [front.id]) == nil)
  }

  @Test func cyclingWrapsAndStartsAtTheNearestEndWithoutSelection() {
    let ids = [UUID(), UUID(), UUID()]
    #expect(WorkspacePresentation.cycle(ids, from: ids[2], by: 1) == ids[0])
    #expect(WorkspacePresentation.cycle(ids, from: ids[0], by: -1) == ids[2])
    #expect(WorkspacePresentation.cycle(ids, from: ids[1], by: 1) == ids[2])
    #expect(WorkspacePresentation.cycle(ids, from: nil, by: 1) == ids[0])
    #expect(WorkspacePresentation.cycle(ids, from: UUID(), by: -1) == ids[2])
    #expect(WorkspacePresentation.cycle([], from: nil, by: 1) == nil)
  }

  // The fallback column is what the core reports for the same presets; the
  // core test `a_missing_kind_default_falls_back_to_claude_then_the_first_default`
  // checks it against this table.
  @Test(arguments: [
    (nil as String?, [1, 2, 3, 4], 2 as Int64?, 2 as Int64?),
    ("codex", [1, 2, 3, 4], 2, 3),
    ("shell", [1, 2, 3, 4], 2, 4),
    ("pi", [1, 2, 3, 4], 2, 2),
    ("pi", [1, 3, 4], 4, 4),
    ("codex", [1], nil, nil),
    ("codex", [1, 2], 2, 2),
    (nil, [5, 4, 3], 4, 4),
    ("agy", [], nil, nil),
  ])
  func defaultProfileFollowsTheSelectedAgent(
    agent: String?, ids: [Int], fallback: Int64?, expected: Int64?
  ) {
    let profiles: [WorkspaceSnapshot.Profile] = [
      .init(
        id: 1, agentKind: "codex", name: "备用", model: nil, effort: nil, optionAsAlt: 0,
        isDefault: false),
      .init(
        id: 2, agentKind: "claude", name: "日常", model: nil, effort: nil, optionAsAlt: 0,
        isDefault: true, sortOrder: 10),
      .init(
        id: 3, agentKind: "codex", name: "日常", model: nil, effort: nil, optionAsAlt: 0,
        isDefault: true, sortOrder: 5),
      .init(
        id: 4, agentKind: "shell", name: "终端", model: nil, effort: nil, optionAsAlt: 0,
        isDefault: true, sortOrder: 3),
      .init(
        id: 5, agentKind: "agy", name: "同序", model: nil, effort: nil, optionAsAlt: 0,
        isDefault: true, sortOrder: 3),
    ]
    let available = ids.map { profiles[$0 - 1] }
    #expect(
      WorkspacePresentation.defaultProfile(for: agent, profiles: available, fallback: fallback)?.id
        == expected)
  }

  @Test(arguments: [
    (-60.0, "刚刚"), (59, "刚刚"), (60, "1 分钟"), (185, "3 分钟"),
    (3_599, "59 分钟"), (3_600, "1 小时"), (54_000, "15 小时"), (86_400, "1 天"),
    (178_000, "2 天"),
  ])
  func relativeTime(seconds: Double, text: String) {
    let now = Date(timeIntervalSince1970: 1_800_000_000)
    #expect(
      WorkspacePresentation.relativeTime(since: now.addingTimeInterval(-seconds), now: now)
        == text)
  }

  @Test func repeatsUseOnlyTheCurrentVisibleSessionOrder() {
    let other = Session.make(projectID: 2, agentKind: "shell")
    let label = Session.make(agentKind: "shell", title: "构建")
    let same = (1...8).map { _ in Session.make(agentKind: "shell") }
    let snapshot = WorkspaceSnapshot.make(
      projects: [2, 1].map { .init(id: $0, name: "项目 \($0)", root: "/tmp") },
      sessions: same + [label, other])
    let all = WorkspaceSidebarContent(snapshot: snapshot)
    #expect(all.visibleSessions == [other.id] + same.map(\.id) + [label.id])
    #expect(all.positionHint(for: other.id) == nil)
    #expect(all.positionHint(for: label.id) == nil)
    #expect(all.positionHint(for: same[0].id)?.label == "⌘2")
    #expect(all.positionHint(for: same[7].id)?.label == "⌘9")
    #expect(all.groups[1].sessions[0].title == "终端")
    let hidden = WorkspaceSidebarContent(snapshot: snapshot, collapsed: [2])
    #expect(hidden.positionHint(for: same[0].id)?.label == "⌘1")
    #expect(hidden.positionHint(for: same[7].id)?.label == "⌘8")
    #expect(hidden.positionHint(for: other.id) == nil)
    #expect(WorkspaceSidebarContent(snapshot: snapshot, collapsed: [1]).duplicatePositions.isEmpty)
  }

  @MainActor @Test func aRepeatedNameBeyondNineGetsNoInventedShortcut() throws {
    _ = NSApplication.shared
    let list = (1...10).map { _ in Session.make(agentKind: "shell", title: "构建") }
    let snapshot = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "项目", root: "/tmp")], sessions: list)
    let main = MainWindow(size: NSSize(width: 720, height: 440))
    defer { main.window.close() }
    main.updateWorkspace(snapshot)
    let item = list[9]
    let context = main.closeContext(for: item.id)
    #expect(context == "第 10 个会话")
    let hint = try #require(WorkspaceSidebarContent(snapshot: snapshot).positionHint(for: item.id))
    #expect(hint.label == "#10" && !hint.help.contains("⌘"))
    let alert = MainWindow.closeAlert(
      for: item, instance: .isolated(824), running: 0, context: context)
    #expect(alert.messageText == "测试实例 824 · 关闭第 10 个会话「构建」？")
    #expect(alert.buttons.first?.keyEquivalent == "\r")
    #expect(item.title == "构建")
    main.showSnapshot(snapshot, selected: item.id, collapsed: [1], now: Date(), preview: nil)
    #expect(main.visibleSessionIDs.isEmpty && main.selection == item.id)
    let collapsed = MainWindow.closeAlert(
      for: item, instance: .isolated(824), running: 0, context: main.closeContext(for: item.id))
    #expect(collapsed.messageText == "测试实例 824 · 关闭「项目」中的第 10 个会话「构建」？")
  }

  @Test func absentTitlesUseAgentAndTerminalDefaults() {
    let untitled = Session.make()
    #expect(WorkspacePresentation.title(untitled).hasPrefix("Claude · "))
    #expect(WorkspacePresentation.title(Session.make(agentKind: "codex")).hasPrefix("Codex · "))
    #expect(WorkspacePresentation.title(Session.make(agentKind: "shell", title: "")) == "终端")
    #expect(
      WorkspacePresentation.title(Session.make(title: "   "))
        == WorkspacePresentation.title(untitled))
    #expect(WorkspacePresentation.title(Session.make(title: "项目的会话")) == "项目的会话")
  }

  @Test(arguments: ["shell", "claude"])
  @MainActor func closingExplainsTheProcessAndKeepsCancelAsDefault(kind: String) {
    _ = NSApplication.shared
    let live = Session.make(agentKind: kind, title: "检查输入", lifecycle: AnyoneRunning.rawValue)
    #expect(WorkspacePresentation.closeAction(for: live, calls: []) == .confirm(running: 0))
    let alert = MainWindow.closeAlert(for: live, instance: .isolated(12345), running: 0)
    #expect(alert.messageText == "测试实例 12345 · 关闭「检查输入」？")
    #expect(alert.informativeText.contains(kind == "shell" ? "新终端" : "Claude 进程"))
    #expect(alert.buttons.map(\.title) == ["取消", "结束并关闭"])
    #expect(alert.buttons.first?.keyEquivalent == "\r")
    #expect(alert.buttons.last?.hasDestructiveAction == true)
  }

  @Test func closingAccountsForRemainingSubcallsAndInFlightCloses() {
    var ended = Session.make(lifecycle: AnyoneError.rawValue, exitCode: 1)
    #expect(WorkspacePresentation.closeAction(for: ended, calls: []) == .archive)
    ended.extraRunningSubcalls = 2
    #expect(WorkspacePresentation.closeAction(for: ended, calls: []) == .confirm(running: 2))
    #expect(WorkspacePresentation.banner(for: ended)?.closeAction == .confirm(running: 2))
    let dormant = Session.make(lifecycle: AnyoneDormant.rawValue)
    #expect(WorkspacePresentation.closeAction(for: dormant, calls: []) == .archive)
    var closing = Session.make(lifecycle: AnyoneClosing.rawValue)
    closing.extraRunningSubcalls = 1
    #expect(WorkspacePresentation.closeAction(for: closing, calls: []) == nil)
  }

  @MainActor @Test func closeWindowOnlyTargetsAnIndependentClosableWindow() {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: 720, height: 440))
    let panel = NSPanel(
      contentRect: NSRect(x: 0, y: 0, width: 250, height: 160),
      styleMask: [.titled, .closable], backing: .buffered, defer: false)
    panel.isReleasedWhenClosed = false
    defer {
      panel.close()
      main.window.close()
    }
    #expect(main.auxiliaryCloseTarget(nil) == nil)
    #expect(main.auxiliaryCloseTarget(main.window) == nil)
    #expect(main.auxiliaryCloseTarget(panel) === panel)
    panel.styleMask.remove(.closable)
    #expect(main.auxiliaryCloseTarget(panel) == nil)
  }

  @Test @MainActor func exitPageRequiresAnObservedDirectAgentExit() throws {
    let live = Session.make(lifecycle: AnyoneError.rawValue, lastError: "请求失败")
    let launchFailure = Session.make(lifecycle: AnyoneExited.rawValue, lastError: "启动失败")
    var shell = Session.make(agentKind: "shell", lifecycle: AnyoneExited.rawValue, exitCode: 0)
    shell.finishedRunUS = 1
    shell.exitScreenEmpty = true
    for value in [live, launchFailure, shell] {
      #expect(AgentEnd(value, calls: []) == nil)
    }
    var ended = Session.make(title: "重构 IO 线程", lifecycle: AnyoneError.rawValue, exitSignal: 15)
    ended.finishedRunUS = 99
    ended.usage.observedModel = "opus"
    let pending = try #require(AgentEnd(ended, calls: []))
    #expect(!pending.canResume && pending.recovery.action == "正在检查…")
    let retained = try #require(AgentEnd(ended, calls: [], recovery: .resume))
    #expect(!retained.showsPage && retained.canResume)
    #expect(retained.reason == "信号 15" && retained.model == "opus")
    ended.exitScreenEmpty = true
    ended.verifyingExit = true
    #expect(AgentEnd(ended, calls: []) == nil)
    #expect(WorkspacePresentation.closeAction(for: ended, calls: []) == nil)
    #expect(WorkspacePresentation.banner(for: ended) == nil)
    ended.verifyingExit = false
    ended.remainingProcesses = true
    let busy = try #require(AgentEnd(ended, calls: []))
    #expect(!busy.showsPage && !busy.canResume && busy.close == .confirm(running: 0))
    let warning = MainWindow.closeAlert(for: ended, instance: .isolated(4567), running: 0)
    #expect(warning.informativeText.contains("后台任务") && !warning.informativeText.contains("0 个"))
    ended.remainingProcesses = false
    ended.extraRunningSubcalls = 1
    let page = try #require(AgentEnd(ended, calls: []))
    #expect(page.showsPage && !page.canResume)
    #expect(page.close == .confirm(running: 1))
    let snap = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "Atlas", root: "/tmp")],
      sessions: [
        shell, live, ended, launchFailure, Session.make(lifecycle: AnyoneDormant.rawValue),
      ], appActive: true)
    let group = try #require(WorkspaceSidebarContent(snapshot: snap, collapsed: [1]).groups.first)
    #expect(group.finishedRuns.map(\.id) == [shell.id])
    #expect(group.sessions.filter(\.hasExited).map(\.id) == [shell.id, ended.id])
    let alert = MainWindow.archiveAlert("Atlas", count: 1, instance: .isolated(4567))
    #expect(alert.messageText.contains("测试实例 4567") && alert.messageText.contains("1 个已结束"))
    #expect(alert.buttons.first?.title == "取消" && alert.buttons.first?.keyEquivalent == "\r")
    #expect(alert.informativeText.contains("没有运行中子调用"))
  }

  @Test func closeConfirmationProtectsLiveAndStartingProcesses() {
    #expect(WorkspacePresentation.isLive(Session.make(lifecycle: AnyoneRunning.rawValue)))
    #expect(WorkspacePresentation.isLive(Session.make(lifecycle: AnyoneStarting.rawValue)))
    #expect(WorkspacePresentation.isLive(Session.make(lifecycle: AnyoneError.rawValue)))
    #expect(
      !WorkspacePresentation.isLive(Session.make(lifecycle: AnyoneError.rawValue, exitCode: 1)))
    #expect(!WorkspacePresentation.isLive(Session.make(lifecycle: AnyoneExited.rawValue)))
    #expect(!WorkspacePresentation.isLive(Session.make(lifecycle: AnyoneDormant.rawValue)))
  }

  @Test func adoptedSessionsDistinguishAttachmentFromChoosingANewPreset() {
    var original = Session.make(coreID: 22)
    original.replay = AnyoneReplayComplete.rawValue
    original.adopted = true
    let attached = WorkspacePresentation.banner(for: original)
    #expect(attached?.text.contains("已接回原进程") == true)
    #expect(attached?.recovery == nil)
    var dormant = Session.make(lifecycle: AnyoneDormant.rawValue)
    dormant.adopted = true
    let cold = WorkspacePresentation.banner(for: dormant)
    #expect(cold?.recovery == .choosePreset)
    #expect(cold?.text.contains("原启动参数无法核实") == true)
  }

  @Test func liveErrorsStillShowTransientDeliveryFailures() {
    let agent = Session.make(lifecycle: AnyoneError.rawValue, coreID: 41, lastError: "请求失败")
    let ended = Session.make(lifecycle: AnyoneExited.rawValue, lastError: "已退出")
    for notice in [TerminalNotice.inputFull, .inputRejected, .pasteUnavailable] {
      #expect(WorkspacePresentation.banner(for: agent, notice: notice)?.text == notice.rawValue)
      #expect(WorkspacePresentation.banner(for: ended, notice: notice)?.text == "已退出")
    }
    #expect(WorkspacePresentation.banner(for: agent)?.text == "请求失败")
  }

  @Test func bannersRetainExitDetailsAndReportUnavailableSessions() {
    let exited = Session.make(lifecycle: AnyoneExited.rawValue, exitCode: 7)
    let signalled = Session.make(lifecycle: AnyoneExited.rawValue, exitSignal: 15)
    let failure = Session.make(lifecycle: AnyoneExited.rawValue, lastError: "未找到 CLI")
    let dormant = Session.make(lifecycle: AnyoneDormant.rawValue)
    let displaced = Session.make(lifecycle: AnyoneReady.rawValue, displaced: true)
    let error = WorkspaceError(status: AnyoneDaemonIncompatible.rawValue)
    #expect(
      WorkspacePresentation.banner(for: exited) == .init(text: "已退出 · 退出码 7", closeAction: .archive)
    )
    #expect(WorkspacePresentation.banner(for: signalled)?.text == "已退出 · 信号 15")
    #expect(WorkspacePresentation.banner(for: failure)?.text == "未找到 CLI")
    #expect(WorkspacePresentation.banner(for: dormant)?.text == "守护进程重启过，这个会话需要恢复")
    let recoveryFailure = WorkspaceError(status: AnyoneOldProcessRunning.rawValue)
    #expect(
      WorkspacePresentation.banner(for: dormant, failure: recoveryFailure)
        == .init(text: "原进程正在收尾，稍后再试", recovery: .retry))
    let unverified = WorkspaceError(status: AnyoneLaunchError.rawValue)
    #expect(WorkspacePresentation.banner(for: dormant, failure: unverified)?.recovery == .inspect)
    #expect(WorkspacePresentation.banner(for: displaced)?.text == "此会话已在其他窗口打开")
    #expect(
      WorkspacePresentation.banner(for: Session.make(), failure: error)?.text == error.message)
    #expect(WorkspacePresentation.banner(for: Session.make())?.text == "正在连接，暂时无法输入")
    #expect(WorkspacePresentation.banner(for: Session.make(coreID: 42)) == nil)
  }

  @Test func replayNoticeBelongsToTheCompletedAttachmentAndYieldsToFailures() {
    var attached = Session.make(coreID: 31)
    #expect(WorkspacePresentation.banner(for: attached) == nil)
    attached.replay = AnyoneReplayComplete.rawValue
    #expect(WorkspacePresentation.banner(for: attached) == .init(text: "已接回原进程", replayCoreID: 31))
    attached.replay = AnyoneReplayTruncated.rawValue
    #expect(
      WorkspacePresentation.banner(for: attached) == .init(text: "已接回原进程，仅保留最近输出", replayCoreID: 31)
    )
    #expect(
      WorkspacePresentation.banner(for: attached, notice: .disconnected)?.text
        == TerminalNotice.disconnected.rawValue)
  }

  @Test func exitedSessionKeepsExitAndCloseWhenReadbackFails() {
    let exited = Session.make(lifecycle: AnyoneExited.rawValue, exitCode: 7)
    let error = WorkspaceError(status: AnyoneWorkspaceNotFound.rawValue)
    #expect(
      WorkspacePresentation.banner(for: exited, failure: error, notice: .detached)
        == .init(text: "已退出 · 退出码 7 · 无法回看：\(error.message)", closeAction: .archive))
  }

  @Test func terminalLifecycleSupersedesAStaleDetachedNotice() {
    let displaced = Session.make(displaced: true)
    let exited = Session.make(lifecycle: AnyoneExited.rawValue, exitCode: 7, displaced: true)
    let dormant = Session.make(lifecycle: AnyoneDormant.rawValue, displaced: true)
    #expect(WorkspacePresentation.banner(for: displaced)?.text == TerminalNotice.detached.rawValue)
    #expect(
      WorkspacePresentation.banner(for: exited, notice: .detached)
        == .init(text: "已退出 · 退出码 7", closeAction: .archive))
    #expect(
      WorkspacePresentation.banner(for: dormant, notice: .detached)
        == .init(text: "守护进程重启过，这个会话需要恢复", recovery: .resume))
  }

  @Test func dormantBannerOffersExplicitRecoveryWhenTheOldProcessCannotBeConfirmed() {
    let reason = "无法确认上次启动的进程已经退出"
    let dormant = Session.make(
      lifecycle: AnyoneDormant.rawValue, lastError: reason, recoveryConfirmation: true)
    #expect(
      WorkspacePresentation.banner(for: dormant)
        == .init(text: reason, recovery: .confirm))
  }

  @Test(arguments: ["=", "+"])
  func terminalZoomHandlesBothPlusSpellingsWithoutTakingOtherChords(key: String) {
    #expect(WorkspaceShortcut.action(key: key, modifiers: .command) == .fontSize(.larger))
    #expect(
      WorkspaceShortcut.action(key: key, modifiers: [.command, .shift]) == .fontSize(.larger))
    #expect(WorkspaceShortcut.action(key: key, modifiers: [.command, .control]) == nil)
  }

  @Test func terminalZoomRespectsOtherShortcutsAndFontLimits() {
    #expect(
      WorkspaceShortcut.action(key: "-", modifiers: [.command, .numericPad]) == .fontSize(.smaller))
    #expect(WorkspaceShortcut.action(key: "0", modifiers: .command) == .fontSize(.reset))
    #expect(WorkspaceShortcut.action(key: "0", modifiers: [.option, .command]) == nil)
    #expect(WorkspaceShortcut.action(key: "1", modifiers: .command) == .select(1))
    #expect(WorkspaceShortcut.action(key: "o", modifiers: .command) == .changes)
    #expect(TerminalFont(9).applying(.smaller).points == 9)
    #expect(TerminalFont(32).applying(.larger).points == 32)
    #expect(TerminalFont(22).applying(.reset) == .standard)
    #expect(TerminalFont.standard.points == 14)
  }

  @Test func guideUsesTheSameKeysAsTheApplicationMenus() {
    #expect(WorkspaceShortcut.action(key: "/", modifiers: .command) == .shortcuts)
    #expect(WorkspaceShortcut.action(key: "/", modifiers: [.control, .command]) == nil)
    #expect(WorkspaceShortcut.guide.keyLabel == "⌘/")
    #expect(WorkspaceShortcut.sessionMenu.first { $0.action == .activity }?.keyLabel == "⇧⌘J")
    #expect(WorkspaceShortcut.viewMenu.map(\.keyLabel) == ["⌘+ / ⌘=", "⌘-", "⌘0", "⌘F", "⌘↓"])
    let all =
      WorkspaceShortcut.projectMenu + WorkspaceShortcut.sessionMenu + WorkspaceShortcut.viewMenu + [
        .guide
      ]
    for item in all {
      #expect(WorkspaceShortcut.action(key: item.key, modifiers: item.modifiers) == item.action)
    }
    #expect(all.first { $0.action == .sidebar }?.keyLabel == "⌃⌘S")
    #expect(all.first { $0.action == .choosePreset }?.keyLabel == "⇧⌘N")
  }

  @Test func appShortcutsPreserveTerminalControlChords() {
    #expect(WorkspaceShortcut.action(key: "[", modifiers: .command) == .returnFromActivity)
    #expect(WorkspaceShortcut.action(key: "[", modifiers: .control) == nil)
    #expect(WorkspaceShortcut.action(key: "f", modifiers: .control) == nil)
    #expect(WorkspaceShortcut.action(key: "f", modifiers: .command) == .find)
    #expect(WorkspaceShortcut.action(key: "J", modifiers: [.command, .shift]) == .activity)
    #expect(WorkspaceShortcut.action(key: "j", modifiers: .control) == nil)
    #expect(WorkspaceShortcut.action(key: "j", modifiers: .command) == nil)
    #expect(WorkspaceShortcut.action(key: "t", modifiers: .command) == .newTerminal)
    #expect(WorkspaceShortcut.action(key: "T", modifiers: [.command, .shift]) == .reopenLatest)
    #expect(WorkspaceShortcut.action(key: "t", modifiers: .control) == nil)
    #expect(WorkspaceShortcut.action(key: "n", modifiers: .command) == .newSession)
    #expect(WorkspaceShortcut.action(key: "N", modifiers: [.command, .shift]) == .choosePreset)
    #expect(WorkspaceShortcut.action(key: "}", modifiers: [.command, .shift]) == .cycle(1))
    #expect(WorkspaceShortcut.action(key: "[", modifiers: [.command, .shift]) == .cycle(-1))
    #expect(WorkspaceShortcut.action(key: "S", modifiers: [.command, .control]) == .sidebar)
    #expect(WorkspaceShortcut.action(key: "s", modifiers: .control) == nil)
    #expect(WorkspaceShortcut.action(key: "\t", modifiers: .control) == nil)
    #expect(WorkspaceShortcut.action(key: "w", modifiers: [.command, .option]) == nil)
  }

  @Test @MainActor func missingTerminalRequiresAnExplicitRebuild() {
    _ = NSApplication.shared
    let alert = MainWindow.missingTerminalAlert()
    #expect(alert.messageText == "终端预设已删除")
    let isolated = MainWindow.missingTerminalAlert(instance: .isolated(12345))
    #expect(isolated.messageText == "测试实例 12345 · 终端预设已删除")
    #expect(alert.buttons.map(\.title) == ["取消", "重建并打开"])
    #expect(alert.buttons.first?.keyEquivalent == "\r")
    #expect(alert.buttons.last?.keyEquivalent != "\r")
  }

  @Test @MainActor func projectRemovalWarnsAboutHistoryAndDefaultsToCancel() {
    _ = NSApplication.shared
    let alert = MainWindow.projectRemovalAlert("项目")
    #expect(alert.messageText == "移除「项目」？")
    #expect(alert.informativeText.contains("会话记录"))
    #expect(alert.informativeText.contains("保留的终端画面"))
    #expect(alert.buttons.first?.title == "取消")
    #expect(alert.buttons.first?.keyEquivalent == "\r")
    #expect(alert.buttons.last?.hasDestructiveAction == true)
    #expect(alert.buttons.last?.keyEquivalent != "\r")
  }

  @Test func alternateDirectoryMustResolveInsideTheProject() throws {
    let base = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
    let root = base.appending(path: "project")
    let child = root.appending(path: "worktree")
    let sibling = base.appending(path: "project-other")
    let escape = root.appending(path: "outside")
    let file = root.appending(path: "file")
    let fm = FileManager.default
    defer { try? fm.removeItem(at: base) }
    try fm.createDirectory(at: child, withIntermediateDirectories: true)
    try fm.createDirectory(at: sibling, withIntermediateDirectories: true)
    try fm.createSymbolicLink(at: escape, withDestinationURL: sibling)
    try Data().write(to: file)
    #expect(MainWindow.subdirectory(child, of: root) == child.resolvingSymlinksInPath().path)
    #expect(MainWindow.subdirectory(root, of: root) == nil)
    #expect(MainWindow.subdirectory(sibling, of: root) == nil)
    #expect(MainWindow.subdirectory(escape, of: root) == nil)
    #expect(MainWindow.subdirectory(file, of: root) == nil)
  }

  @MainActor @Test func activityPrioritizesWaitingSessionsWithoutWakingOtherWindows() {
    _ = NSApplication.shared
    let working = Session.make(projectID: 1, lifecycle: AnyoneRunning.rawValue)
    let first = Session.make(projectID: 1, lifecycle: AnyoneWaitingPermission.rawValue)
    let second = Session.make(projectID: 2, lifecycle: AnyoneWaitingQuestion.rawValue)
    let displaced = Session.make(
      projectID: 1, lifecycle: AnyoneWaitingAuth.rawValue, displaced: true)
    var sleeping = Session.make(projectID: 2, lifecycle: AnyoneDormant.rawValue)
    sleeping.extraRunningSubcalls = 1
    let snapshot = WorkspaceSnapshot.make(
      projects: [1, 2].map { .init(id: $0, name: "项目 \($0)", root: "/tmp") },
      sessions: [working, displaced, first, sleeping, second], runningCount: 1, focused: working.id,
      appActive: true)
    let sidebar = WorkspaceSidebarContent(snapshot: snapshot, collapsed: [2], selected: first.id)
    #expect(sidebar.bridge.map(\.status) == [.waiting, .waiting])
    #expect(sidebar.bridge.map(\.detail) == ["1 项等你确认权限", "1 项等你回答提问"])
    #expect(sidebar.activity.working == [working.id])
    #expect(sidebar.activity.waiting == [first.id, second.id])
    #expect(sidebar.activity.badges.map(\.label) == ["2 待处理", "1 运行中"])
    #expect(sidebar.activity.next == second.id)
    let main = MainWindow(size: NSSize(width: 800, height: 540))
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: first.id, collapsed: [2], now: Date(), preview: nil)
    #expect(!main.visibleSessionIDs.contains(second.id))
    main.jumpToActivity()
    #expect(main.selection == second.id)
    #expect(main.visibleSessionIDs == [working.id, displaced.id, first.id, sleeping.id, second.id])
    main.jumpToActivity()
    #expect(main.selection == working.id)
    main.jumpToActivity()
    #expect(main.selection == first.id)
  }

  // UI snapshot decisions, not the core's process-ended or finished-run predicates.
  private struct Decision: Sendable {
    let state: UInt32
    var code: Int32?
    var signal: Int32?
    var error: String?
    var displaced = false
    var finished = false
    var verifying = false
    var remaining = false
    var extra = 0
    let live: Bool
    let exited: Bool
    let reattach: Bool
    let visit: Bool
    let close: WorkspacePresentation.CloseAction?
  }

  @Test(arguments: [
    Decision(
      state: AnyoneStarting.rawValue, live: true, exited: false, reattach: true, visit: true,
      close: .confirm(running: 0)),
    Decision(
      state: AnyoneRunning.rawValue, live: true, exited: false, reattach: true, visit: true,
      close: .confirm(running: 0)),
    Decision(
      state: AnyoneReady.rawValue, live: true, exited: false, reattach: true, visit: true,
      close: .confirm(running: 0)),
    Decision(
      state: AnyoneWaitingAuth.rawValue, live: true, exited: false, reattach: true, visit: true,
      close: .confirm(running: 0)),
    Decision(
      state: AnyoneWaitingQuestion.rawValue, live: true, exited: false, reattach: true, visit: true,
      close: .confirm(running: 0)),
    Decision(
      state: AnyoneWaitingPermission.rawValue, live: true, exited: false, reattach: true,
      visit: true, close: .confirm(running: 0)),
    Decision(
      state: AnyoneError.rawValue, error: "failed", live: true, exited: false, reattach: true,
      visit: true, close: .confirm(running: 0)),
    Decision(
      state: AnyoneError.rawValue, code: 0, error: "failed", live: false, exited: true,
      reattach: true, visit: true, close: .archive),
    Decision(
      state: AnyoneError.rawValue, signal: 9, live: false, exited: true, reattach: true,
      visit: true, close: .archive),
    Decision(
      state: AnyoneExited.rawValue, live: false, exited: true, reattach: true, visit: true,
      close: .archive),
    Decision(
      state: AnyoneExited.rawValue, error: "failed", live: false, exited: true, reattach: false,
      visit: true, close: .archive),
    Decision(
      state: AnyoneExited.rawValue, verifying: true, live: false, exited: true, reattach: true,
      visit: true, close: nil),
    Decision(
      state: AnyoneExited.rawValue, remaining: true, live: false, exited: true, reattach: true,
      visit: true, close: .confirm(running: 0)),
    Decision(
      state: AnyoneExited.rawValue, extra: 2, live: false, exited: true, reattach: true,
      visit: true, close: .confirm(running: 2)),
    Decision(
      state: AnyoneRunning.rawValue, displaced: true, live: true, exited: false, reattach: false,
      visit: false, close: .confirm(running: 0)),
    Decision(
      state: AnyoneExited.rawValue, code: 7, displaced: true, finished: true, live: false,
      exited: true, reattach: false, visit: false, close: nil),
    Decision(
      state: AnyoneDormant.rawValue, live: false, exited: false, reattach: false, visit: false,
      close: .archive),
    Decision(
      state: AnyoneDormant.rawValue, signal: 15, live: false, exited: false, reattach: true,
      visit: false, close: .archive),
    Decision(
      state: AnyoneClosing.rawValue, live: false, exited: false, reattach: false, visit: false,
      close: nil),
    Decision(
      state: UInt32.max, live: false, exited: false, reattach: false, visit: false, close: .archive),
  ])
  private func sessionDecisions(_ expected: Decision) {
    var row = Session.make(
      lifecycle: expected.state, exitCode: expected.code, exitSignal: expected.signal,
      lastError: expected.error, displaced: expected.displaced)
    row.finishedRunUS = expected.finished ? 1 : 0
    row.remainingProcesses = expected.remaining
    row.verifyingExit = expected.verifying
    row.extraRunningSubcalls = expected.extra
    #expect(WorkspacePresentation.isLive(row) == expected.live)
    #expect(WorkspacePresentation.isExited(row) == expected.exited)
    #expect(WorkspacePresentation.canReattach(row) == expected.reattach)
    #expect(WorkspacePresentation.canVisitActivity(row) == expected.visit)
    #expect(WorkspacePresentation.closeAction(for: row, calls: []) == expected.close)
  }

  @Test(arguments: [
    (AnyoneWaitingPermission.rawValue, false, 1, ["待处理", "运行中"]),
    (AnyoneWaitingQuestion.rawValue, true, 0, ["待处理"]),
    (AnyoneWaitingAuth.rawValue, true, 0, ["待处理"]),
    (AnyoneReady.rawValue, true, 2, ["未读", "运行中"]),
    (AnyoneReady.rawValue, true, 0, ["未读"]),
    (AnyoneReady.rawValue, false, 0, []),
    (AnyoneRunning.rawValue, true, 1, ["运行中"]),
    (AnyoneExited.rawValue, true, 1, ["运行中"]),
    (AnyoneDormant.rawValue, true, 1, []),
  ])
  func activityMembership(state: UInt32, unread: Bool, extra: Int, expected: [String]) {
    var row = Session.make(lifecycle: state, unread: unread)
    row.extraRunningSubcalls = extra
    let snapshot = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "Project", root: "/tmp")], sessions: [row], appActive: true)
    let sidebar = WorkspaceSidebarContent(snapshot: snapshot, collapsed: [1])
    #expect(sidebar.activity.badges.map { $0.kind.rawValue } == expected)
    #expect(sidebar.activityItems().map { $0.kind.rawValue } == Array(expected.prefix(1)))
  }

  @Test func foregroundAgentAndRunningChildrenContributeSeparateActivity() {
    var row = Session.make(agentKind: "shell", lifecycle: AnyoneReady.rawValue)
    row.shellAgent = .init(kind: "codex", status: AnyoneWaitingAuth.rawValue)
    let running = Session.make(lifecycle: AnyoneRunning.rawValue)
    let unread = Session.make(unread: true)
    var snapshot = WorkspaceSnapshot.make(
      projects: [.init(id: 1, name: "Project", root: "/tmp")], sessions: [running, unread, row],
      runningCount: 1, appActive: true)
    snapshot.subcallsBySession[row.id] = [
      .make(session: row.id, agentKind: "pi")
    ]
    let sidebar = WorkspaceSidebarContent(snapshot: snapshot)
    #expect(sidebar.activity.working == [running.id, row.id])
    #expect(sidebar.activity.waiting == [row.id])
    #expect(sidebar.activity.completed == [unread.id])
    #expect(sidebar.activity.next == row.id)
    #expect(sidebar.activityItems().map(\.id) == [row.id, unread.id, running.id])
  }

}
