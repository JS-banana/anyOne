import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

@MainActor
struct WorkspaceHistoryTests {
  @Test func keysHandledInTheHistoryWindowStayThereThroughRelease() throws {
    _ = NSApplication.shared
    let owner = WorkspaceWindow(
      contentRect: .zero, styleMask: .borderless, backing: .buffered, defer: false)
    owner.isReleasedWhenClosed = false
    defer { owner.close() }
    let history = WorkspaceHistoryPopover()
    history.state.owner = owner
    var forwarded = 0
    owner.handlePopoverKey = { _ in
      forwarded += 1
      return true
    }
    for code: UInt16 in [36, 76, 53] {
      // The search field and its hosting view can receive the press directly,
      // bypassing the workspace window until the popover closes.
      #expect(try history.handle(key(code)))
      owner.sendEvent(try key(code, "", repeatKey: true, windowNumber: owner.windowNumber))
      owner.sendEvent(try key(code, "", type: .keyUp, windowNumber: owner.windowNumber))
    }
    #expect(forwarded == 0)
    owner.sendEvent(try key(53, "\u{1b}", windowNumber: owner.windowNumber))
    #expect(forwarded == 1)
  }

  @Test(arguments: [false, true])
  func heldArrowCannotMoveAReplacementPopup(history: Bool) throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 900, height: 600))
    let window = main.window
    defer { window.close() }
    let first = row(1, title: "一")
    let second = row(1, title: "二")
    let third = row(1, title: "三")
    let original: any WorkspacePanel
    if history {
      let panel = WorkspaceHistoryPopover()
      panel.state.owner = window
      panel.state.receive([first, second, third])
      original = panel
    } else {
      original = WorkspaceChangesPopover(
        project: .init(id: 1, name: "Demo", root: "/tmp"), owner: window)
    }
    main.panels.present(original, as: history ? .history : .changes)
    let press = try key(125, "\u{F701}", windowNumber: window.windowNumber)
    let held = try key(125, "\u{F701}", repeatKey: true, windowNumber: window.windowNumber)
    let release = try key(125, "\u{F701}", type: .keyUp, windowNumber: window.windowNumber)
    window.sendEvent(press)
    original.onDismiss()
    let replacement = WorkspaceHistoryPopover()
    replacement.state.owner = window
    replacement.state.receive([first, second, third])
    main.panels.present(replacement, as: .history)
    window.sendEvent(held)
    window.sendEvent(release)
    #expect(replacement.state.selected == first.id)
    window.sendEvent(press)
    #expect(replacement.state.selected == second.id)
    window.sendEvent(held)
    window.sendEvent(release)
    #expect(replacement.state.selected == third.id)
  }

  @Test func historyRefreshCannotRedirectReturnToAnotherConversation() throws {
    _ = NSApplication.shared
    let state = WorkspaceHistoryState()
    let first = row(1, title: "先前选中")
    let next = row(1, title: "另一会话")
    var opened: [UUID] = []
    state.onOpen = { opened.append($0) }
    state.receive([first, next])
    try #require(state.selected == first.id)
    state.receive([next])
    #expect(state.selected == nil)
    #expect(try state.handle(key(36)))
    #expect(opened.isEmpty)
    state.receive([])
    state.receive([next])
    #expect(state.selected == nil)
    #expect(try state.handle(key(125)))
    #expect(state.selected == next.id)
    #expect(try state.handle(key(76, repeatKey: true)))
    #expect(opened.isEmpty)
    #expect(try state.handle(key(76)))
    #expect(opened == [next.id])
    state.search("先前")
    state.receive([first])
    #expect(state.selected == first.id)
  }

  @Test func presentsGroupedHistoryAndHandlesKeysAndReopenFailure() throws {
    _ = NSApplication.shared
    let state = WorkspaceHistoryState()
    let content = WorkspaceHistoryContent(state: state)
    content.layoutSubtreeIfNeeded()
    #expect(content.frame.size == content.contentSize)
    let first = row(1, title: "原来的会话")
    let second = row(1, title: nil, fresh: true)
    let third = row(2, title: "另一项目")
    state.receive([first, second, third])
    #expect(state.groups.map(\.id) == [1, 2])
    #expect(state.groups.map { $0.rows.map(\.id) } == [[first.id, second.id], [third.id]])
    #expect(second.displayTitle == "Codex · 13:07")
    #expect(second.recovery.action == "按原预设新建")
    #expect(first.recovery.action == "继续原对话")
    let shell = WorkspaceHistoryRow(
      id: UUID(), projectID: 1, projectName: "项目", agent: "shell", title: nil,
      model: nil, effort: nil, createdAt: state.now, archivedAt: state.now,
      cwd: "/tmp", recovery: .shell)
    #expect(shell.displayTitle == "终端" && shell.recovery.action == "在原目录打开新终端")
    #expect(second.modelAndEffort == "gpt-6.2-sol · high")
    #expect(WorkspacePresentation.relativeTime(since: second.archivedAt, now: state.now) == "6 分钟")
    #expect(state.selected == first.id)
    var reopened: [UUID] = []
    var closed = false
    state.onOpen = { reopened.append($0) }
    state.onClose = { closed = true }
    #expect(content.handle(try key(125)))
    #expect(content.handle(try key(125)))
    #expect(state.selected == third.id)
    #expect(content.handle(try key(126)))
    #expect(state.selected == second.id)
    #expect(content.handle(try key(36)))
    #expect(reopened == [second.id])
    let height = content.contentSize.height
    state.setReopenError(WorkspaceError(status: AnyoneDaemonUpdating.rawValue))
    #expect(state.reopenError == "正在更新守护进程")
    #expect(state.selected == second.id && content.contentSize.height == height)
    #expect(content.handle(try key(53)) && closed)
  }

  @Test func searchReplacementAndErrorsKeepTheOriginalPanelAndRejectStaleConfirmation() throws {
    let state = WorkspaceHistoryState()
    let content = WorkspaceHistoryContent(state: state)
    content.layoutSubtreeIfNeeded()
    let field = content.searchField.frame
    let rows = [row(1, title: "同名"), row(2, title: "同名")]
    state.receive(rows)
    var requests = [WorkspaceRuntime.Completion]()
    state.onQuery = { _, reply in requests.append(reply) }
    var opened = [UUID]()
    state.onOpen = { opened.append($0) }
    state.search("")
    #expect(!state.canConfirm)
    state.open(rows[0].id)
    #expect(try state.handle(key(36)) && opened.isEmpty)
    state.search("a")
    state.search("")
    requests[1](.success(.history([rows[1]])))
    requests[0](.success(.history(rows)))
    #expect(state.rows.isEmpty && !state.canConfirm && opened.isEmpty)
    requests[2](.success(.history(rows)))
    #expect(state.canConfirm)
    state.opening = true
    state.open(rows[0].id)
    #expect(opened.isEmpty && !state.canConfirm)
    state.opening = false
    let revision = state.filterRevision
    state.select(rows[1].id)
    state.select(rows[0].id)
    #expect(state.filterRevision != revision)
    state.setReopenError(.stopped)
    content.layoutSubtreeIfNeeded()
    #expect(
      content.searchField.frame == field && content.contentSize == NSSize(width: 540, height: 508))
    state.search("b")
    state.dismiss()
    requests[3](.success(.history(rows)))
    #expect(!state.canConfirm && state.rows.isEmpty)
  }

  @Test func anUntitledAgentKeepsItsDisplayedStartTimeAcrossTheHistoryBridge() {
    let archived = withTerminalText("claude") { agent in
      var raw = AnyoneArchivedSession()
      raw.agent_kind = agent
      raw.recovery = AnyoneRecoveryChoosePreset.rawValue
      raw.created_at = 1_800_000_000_000
      raw.archived_at = raw.created_at + 3_600_000
      return withTerminalText("/tmp/同名项目/worktree") { cwd in
        raw.cwd = cwd
        return WorkspaceHistoryRow(raw)
      }
    }
    let started = Date(timeIntervalSince1970: 1_800_000_000)
    #expect(archived.createdAt == started)
    #expect(archived.archivedAt == started.addingTimeInterval(3_600))
    #expect(
      archived.displayTitle == WorkspacePresentation.title(nil, agent: "claude", createdAt: started)
    )
    #expect(archived.title == nil)
    #expect(archived.recovery == .choosePreset && archived.recovery.detail.contains("选择预设"))
    #expect(archived.cwd == "/tmp/同名项目/worktree")
  }

  @Test func nativeSearchFieldForwardsTextAndIgnoresSupersededResults() async throws {
    _ = NSApplication.shared
    let state = WorkspaceHistoryState()
    let content = WorkspaceHistoryContent(state: state)
    let oldRow = row(1, title: "上次的结果")
    let matching = row(2, title: "中文匹配")
    var queries: [(String, WorkspaceRuntime.Completion)] = []
    state.onQuery = { queries.append(($0, $1)) }
    state.search("")
    #expect(state.emptyMessage == "正在读取历史会话…")
    let oldReply = try #require(queries.first?.1)
    content.searchField.stringValue = "中文"
    try await confirmation { submitted in
      state.onQuery = { filter, completion in
        #expect(filter == "中文")
        oldReply(.success(.history([oldRow])))
        #expect(state.rows.isEmpty)
        completion(.success(.history([matching])))
        submitted()
      }
      content.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification))
      // Other AppKit suites can hold the main actor through a wall-clock
      // deadline. Wait for the exact debounce that the delegate scheduled.
      let submittedQuery = try #require(state.searchTask)
      await submittedQuery.value
    }
    #expect(state.rows == [matching] && state.selected == matching.id)
    state.receive([])
    #expect(state.emptyMessage == "没有匹配的会话")
    state.onQuery = { _, completion in completion(.success(.history([]))) }
    state.search("")
    #expect(state.emptyMessage == "还没有关闭过的会话")
  }

  @Test func fieldEditorSearchWaitsForChineseCompositionToCommit() async throws {
    _ = NSApplication.shared
    let state = WorkspaceHistoryState()
    let content = WorkspaceHistoryContent(state: state)
    #expect(content.layer?.backgroundColor?.alpha == 1)
    let window = NSWindow(
      contentRect: content.frame, styleMask: .titled, backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    window.contentView = content
    defer { window.close() }
    content.searchField.stringValue = "原来"
    content.searchField.selectText(nil)
    let editor = try #require(content.searchField.currentEditor() as? NSTextView)
    let original = row(1, title: "原来的结果")
    let matching = row(2, title: "中文匹配")
    var filters: [String] = []
    state.onQuery = { filter, reply in
      filters.append(filter)
      reply(.success(.history(filter == "中文" ? [matching] : [original])))
    }
    state.search("原来")
    let height = content.contentSize.height
    let notFound = NSRange(location: NSNotFound, length: 0)
    editor.setMarkedText(
      "zhongwen", selectedRange: NSRange(location: 8, length: 0),
      replacementRange: editor.selectedRange())
    try #require(editor.hasMarkedText())
    var closed = false
    var opened: UUID?
    state.onClose = { closed = true }
    state.onOpen = { opened = $0 }
    for code: UInt16 in [53, 36, 76, 125, 126] {
      let event = try key(code)
      #expect(!content.handle(event))
    }
    #expect(!closed && opened == nil)
    // Some field-editor changes do not post a control notification during
    // composition. Exercise the delegate with the real marked editor too.
    content.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification))
    try await Task.sleep(for: .milliseconds(200))
    #expect(filters == ["原来"])
    #expect(state.filter == "原来" && state.rows == [original])
    #expect(content.contentSize.height == height)

    editor.insertText("中文", replacementRange: notFound)
    try #require(!editor.hasMarkedText())
    let committedQuery = try #require(state.searchTask)
    await committedQuery.value
    #expect(filters == ["原来", "中文"])
    #expect(state.filter == "中文" && state.rows == [matching])
    let enter = try key(36)
    let escape = try key(53)
    #expect(content.handle(enter))
    #expect(opened == matching.id)
    #expect(content.handle(escape))
    #expect(closed)
  }

  private func row(_ project: Int64, title: String?, fresh: Bool = false) -> WorkspaceHistoryRow {
    WorkspaceHistoryRow(
      id: UUID(), projectID: project, projectName: "项目 \(project)", agent: "codex",
      title: title, model: "gpt-6.2-sol", effort: "high",
      createdAt: Calendar.current.date(
        from: DateComponents(year: 2026, month: 4, day: 20, hour: 13, minute: 7))!,
      archivedAt: Date(timeIntervalSinceNow: -380), cwd: "/tmp/项目 \(project)",
      recovery: fresh ? .fresh : .resume)
  }

}
