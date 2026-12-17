import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

struct WorkspacePresentationTests {
  @Test func fixedActivityTimesKeepMorningAndAfternoonDistinct() throws {
    let today = Calendar.current.startOfDay(for: Date())
    for (hour, expected) in [(6, "06:24"), (18, "18:24")] {
      let date = try #require(
        Calendar.current.date(bySettingHour: hour, minute: 24, second: 0, of: today))
      #expect(WorkspacePresentation.localTime(date) == expected)
      #expect(
        WorkspacePresentation.title(nil, agent: "claude", createdAt: date) == "Claude · " + expected
      )
    }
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
    #expect(alert.informativeText == "将结束 3 个运行中的会话（Agent 进程会退出）。点开会话时会按原对话恢复。")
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
    let first = (1...9).map { _ in session(project: 1) }
    let collapsed = session(project: 2)
    let front = session(project: 3)
    let snapshot = WorkspaceSnapshot(
      projects: [3, 2, 1].map { .init(id: $0, name: "项目 \($0)", root: "/tmp") },
      profiles: [], sessions: first + [collapsed, front], runningCount: 0, preventSleep: false,
      focused: nil, appActive: false, environmentRefresh: nil)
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

  @Test func defaultProfileFollowsTheSelectedAgent() {
    let profiles: [WorkspaceSnapshot.Profile] = [
      .init(
        id: 1, agentKind: "codex", name: "备用", model: nil, effort: nil, optionAsAlt: 0,
        isDefault: false),
      .init(
        id: 2, agentKind: "claude", name: "日常", model: nil, effort: nil, optionAsAlt: 0,
        isDefault: true),
      .init(
        id: 3, agentKind: "codex", name: "日常", model: nil, effort: nil, optionAsAlt: 0,
        isDefault: true, sortOrder: 5),
      .init(
        id: 4, agentKind: "shell", name: "终端", model: nil, effort: nil, optionAsAlt: 0,
        isDefault: true, sortOrder: 3),
    ]
    #expect(WorkspacePresentation.defaultProfile(for: nil, profiles: profiles)?.id == 2)
    #expect(WorkspacePresentation.defaultProfile(for: "codex", profiles: profiles)?.id == 3)
    #expect(WorkspacePresentation.defaultProfile(for: "shell", profiles: profiles)?.id == 4)
    #expect(WorkspacePresentation.defaultProfile(for: "pi", profiles: profiles)?.id == 2)
    #expect(
      WorkspacePresentation.defaultProfile(
        for: "pi", profiles: profiles.filter { $0.agentKind != "claude" }
      )?.id == 4)
    #expect(WorkspacePresentation.defaultProfile(for: "codex", profiles: [profiles[0]]) == nil)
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
    let other = session(project: 2, kind: "shell")
    let label = session(kind: "shell", title: "构建")
    let same = (1...8).map { _ in session(kind: "shell") }
    let snapshot = WorkspaceSnapshot(
      projects: [2, 1].map { .init(id: $0, name: "项目 \($0)", root: "/tmp") },
      profiles: [], sessions: same + [label, other], runningCount: 0, preventSleep: false,
      focused: nil, appActive: false, environmentRefresh: nil)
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
    let list = (1...10).map { _ in session(kind: "shell", title: "构建") }
    let snapshot = WorkspaceSnapshot(
      projects: [.init(id: 1, name: "项目", root: "/tmp")], profiles: [], sessions: list,
      runningCount: 0, preventSleep: false, focused: nil, appActive: false, environmentRefresh: nil)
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
    let untitled = session()
    #expect(WorkspacePresentation.title(untitled).hasPrefix("Claude · "))
    #expect(WorkspacePresentation.title(session(kind: "codex")).hasPrefix("Codex · "))
    #expect(WorkspacePresentation.title(session(kind: "shell", title: "")) == "终端")
    #expect(
      WorkspacePresentation.title(session(title: "   ")) == WorkspacePresentation.title(untitled))
    #expect(WorkspacePresentation.title(session(title: "项目的会话")) == "项目的会话")
  }

  @MainActor @Test func closingExplainsTheProcessAndKeepsCancelAsDefault() {
    _ = NSApplication.shared
    for kind in ["shell", "claude"] {
      let live = session(kind: kind, title: "检查输入", lifecycle: AnyoneRunning.rawValue)
      #expect(WorkspacePresentation.closeAction(for: live, calls: []) == .confirm(running: 0))
      let alert = MainWindow.closeAlert(for: live, instance: .isolated(12345), running: 0)
      #expect(alert.messageText == "测试实例 12345 · 关闭「检查输入」？")
      #expect(alert.informativeText.contains(kind == "shell" ? "新终端" : "Claude 进程"))
      #expect(alert.buttons.map(\.title) == ["取消", "结束并关闭"])
      #expect(alert.buttons.first?.keyEquivalent == "\r")
      #expect(alert.buttons.last?.hasDestructiveAction == true)
    }
    var ended = session(lifecycle: AnyoneError.rawValue, exitCode: 1)
    #expect(WorkspacePresentation.closeAction(for: ended, calls: []) == .archive)
    ended.extraRunningSubcalls = 2
    #expect(WorkspacePresentation.closeAction(for: ended, calls: []) == .confirm(running: 2))
    #expect(WorkspacePresentation.banner(for: ended)?.closeAction == .confirm(running: 2))
    let dormant = session(lifecycle: AnyoneDormant.rawValue)
    #expect(WorkspacePresentation.closeAction(for: dormant, calls: []) == .archive)
    var closing = session(lifecycle: AnyoneClosing.rawValue)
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
    let live = session(lifecycle: AnyoneError.rawValue, error: "请求失败")
    let launchFailure = session(lifecycle: AnyoneExited.rawValue, error: "启动失败")
    var shell = session(kind: "shell", lifecycle: AnyoneExited.rawValue, exitCode: 0)
    shell.finishedRunUS = 1
    shell.exitScreenEmpty = true
    for value in [live, launchFailure, shell] {
      #expect(AgentEnd(value, calls: []) == nil)
    }
    var ended = session(title: "重构 IO 线程", lifecycle: AnyoneError.rawValue, signal: 15)
    ended.finishedRunUS = 99
    ended.usage.observedModel = "opus"
    let retained = try #require(AgentEnd(ended, calls: []))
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
    let snap = WorkspaceSnapshot(
      projects: [.init(id: 1, name: "Atlas", root: "/tmp")], profiles: [],
      sessions: [shell, live, ended, launchFailure, session(lifecycle: AnyoneDormant.rawValue)],
      runningCount: 0, preventSleep: false, focused: nil, appActive: true, environmentRefresh: nil)
    let group = try #require(WorkspaceSidebarContent(snapshot: snap, collapsed: [1]).groups.first)
    #expect(group.finishedRuns.map(\.id) == [shell.id])
    #expect(group.sessions.filter(\.hasExited).map(\.id) == [shell.id, ended.id])
    let alert = MainWindow.archiveAlert("Atlas", count: 1, instance: .isolated(4567))
    #expect(alert.messageText.contains("测试实例 4567") && alert.messageText.contains("1 个已结束"))
    #expect(alert.buttons.first?.title == "取消" && alert.buttons.first?.keyEquivalent == "\r")
    #expect(alert.informativeText.contains("没有运行中子调用"))
  }

  @Test func closeConfirmationProtectsLiveAndStartingProcesses() {
    #expect(WorkspacePresentation.isLive(session(lifecycle: AnyoneRunning.rawValue)))
    #expect(WorkspacePresentation.isLive(session(lifecycle: AnyoneStarting.rawValue)))
    #expect(WorkspacePresentation.isLive(session(lifecycle: AnyoneError.rawValue)))
    #expect(!WorkspacePresentation.isLive(session(lifecycle: AnyoneError.rawValue, exitCode: 1)))
    #expect(!WorkspacePresentation.isLive(session(lifecycle: AnyoneExited.rawValue)))
    #expect(!WorkspacePresentation.isLive(session(lifecycle: AnyoneDormant.rawValue)))
  }

  @Test func bannersRetainExitDetailsAndReportUnavailableSessions() {
    let exited = session(lifecycle: AnyoneExited.rawValue, exitCode: 7)
    let signalled = session(lifecycle: AnyoneExited.rawValue, signal: 15)
    let failure = session(lifecycle: AnyoneExited.rawValue, error: "未找到 CLI")
    let dormant = session(lifecycle: AnyoneDormant.rawValue)
    let displaced = session(lifecycle: AnyoneReady.rawValue, displaced: true)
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
        == .init(text: "原进程正在收尾，稍后再试", canRecover: true))
    #expect(WorkspacePresentation.banner(for: displaced)?.text == "此会话已在其他窗口打开")
    #expect(WorkspacePresentation.banner(for: session(), failure: error)?.text == error.message)
    #expect(WorkspacePresentation.banner(for: session()) == nil)
  }

  @Test func exitedSessionKeepsExitAndCloseWhenReadbackFails() {
    let exited = session(lifecycle: AnyoneExited.rawValue, exitCode: 7)
    let error = WorkspaceError(status: AnyoneWorkspaceNotFound.rawValue)
    #expect(
      WorkspacePresentation.banner(for: exited, failure: error, notice: .detached)
        == .init(text: "已退出 · 退出码 7 · 无法回看：\(error.message)", closeAction: .archive))
  }

  @Test func terminalLifecycleSupersedesAStaleDetachedNotice() {
    let displaced = session(displaced: true)
    let exited = session(lifecycle: AnyoneExited.rawValue, exitCode: 7, displaced: true)
    let dormant = session(lifecycle: AnyoneDormant.rawValue, displaced: true)
    #expect(WorkspacePresentation.banner(for: displaced)?.text == TerminalNotice.detached.rawValue)
    #expect(
      WorkspacePresentation.banner(for: exited, notice: .detached)
        == .init(text: "已退出 · 退出码 7", closeAction: .archive))
    #expect(
      WorkspacePresentation.banner(for: dormant, notice: .detached)
        == .init(text: "守护进程重启过，这个会话需要恢复", canRecover: true))
  }

  @Test func dormantBannerOffersExplicitRecoveryWhenTheOldProcessCannotBeConfirmed() {
    let reason = "无法确认上次启动的进程已经退出"
    let dormant = session(
      lifecycle: AnyoneDormant.rawValue, error: reason, recoveryConfirmation: true)
    #expect(
      WorkspacePresentation.banner(for: dormant)
        == .init(text: reason, canRecover: true, recoveryConfirmation: true))
  }

  @Test func terminalZoomHandlesBothPlusSpellingsWithoutTakingOtherChords() {
    for key in ["=", "+"] {
      #expect(WorkspaceShortcut.action(key: key, modifiers: .command) == .fontSize(.larger))
      #expect(
        WorkspaceShortcut.action(key: key, modifiers: [.command, .shift]) == .fontSize(.larger))
      #expect(WorkspaceShortcut.action(key: key, modifiers: [.command, .control]) == nil)
    }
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
    let working = session(project: 1, lifecycle: AnyoneRunning.rawValue)
    let first = session(project: 1, lifecycle: AnyoneWaitingPermission.rawValue)
    let second = session(project: 2, lifecycle: AnyoneWaitingQuestion.rawValue)
    let displaced = session(project: 1, lifecycle: AnyoneWaitingAuth.rawValue, displaced: true)
    var sleeping = session(project: 2, lifecycle: AnyoneDormant.rawValue)
    sleeping.extraRunningSubcalls = 1
    let snapshot = WorkspaceSnapshot(
      projects: [1, 2].map { .init(id: $0, name: "项目 \($0)", root: "/tmp") },
      profiles: [], sessions: [working, displaced, first, sleeping, second], runningCount: 1,
      preventSleep: false, focused: working.id, appActive: true, environmentRefresh: nil)
    let sidebar = WorkspaceSidebarContent(snapshot: snapshot, collapsed: [2], selected: first.id)
    #expect(SidebarTrack.State.trunk(sidebar.groups[0].sessions) == .running)
    #expect(SidebarTrack.State.trunk(sidebar.groups[1].sessions) == .waiting)
    #expect(SidebarTrack.State.trunk([]) == .idle)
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
    #expect(main.selection == first.id)
  }

  private func session(
    project: Int64 = 1, kind: String = "claude", title: String? = nil,
    lifecycle: UInt32 = AnyoneReady.rawValue, exitCode: Int32? = nil, signal: Int32? = nil,
    error: String? = nil, displaced: Bool = false, recoveryConfirmation: Bool = false
  ) -> WorkspaceSnapshot.Session {
    WorkspaceSnapshot.Session(
      id: UUID(), projectID: project, cwd: "/tmp", agentKind: kind, profileID: nil,
      model: nil, effort: nil, optionAsAlt: 0, title: title, lifecycle: lifecycle,
      unread: false, coreID: nil, exitCode: exitCode, exitSignal: signal, lastError: error,
      recoveryConfirmation: recoveryConfirmation, visible: false,
      displaced: displaced, createdAt: .distantPast, lastActiveAt: .distantPast)
  }
}
