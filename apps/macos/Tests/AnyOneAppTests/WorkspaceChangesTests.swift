import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

@MainActor
struct WorkspaceChangesTests {
  @Test func copiesSummaryAndFilePathsOutOfBorrowedBuffers() throws {
    var branch = Array("feature/sidebar".utf8)
    var path = Array("new folder/line\nbreak.swift".utf8)
    var raw = AnyoneWorkspaceSnapshot()
    let snapshot = branch.withUnsafeBufferPointer { branch in
      var project = AnyoneProjectSnapshot()
      project.id = 4
      project.branch = AnyoneText(ptr: branch.baseAddress, len: branch.count)
      project.git_state = AnyoneGitReady.rawValue
      project.changed_files = 12
      project.lines_added = 1887
      project.lines_removed = 909
      return withUnsafePointer(to: project) {
        raw.projects = $0
        raw.project_count = 1
        return WorkspaceSnapshot(raw)
      }
    }
    let list = path.withUnsafeBufferPointer { path in
      let file = AnyoneGitChange(
        path: path.baseAddress, path_len: path.count, kind: AnyoneGitRenamed.rawValue,
        lines_added: 2, lines_removed: 1, binary: false, available: true)
      return withUnsafePointer(to: file) {
        WorkspaceGitChanges(AnyoneGitChangeList(files: $0, file_count: 1, total_count: 502))
      }
    }
    branch.removeAll()
    path.removeAll()
    let git = try #require(WorkspaceSidebarContent(snapshot: snapshot).groups.first?.git)
    #expect(git.isReady)
    #expect(git.branch == "feature/sidebar")
    #expect(git.accessibilityValue == "12 个文件改动，增加 1887 行，删除 909 行")
    let file = try #require(list.files.first)
    #expect(list.omitted == 501)
    #expect(file.status.letter == "R")
    #expect(file.displayPath == "new folder/line\\nbreak.swift")
    #expect(
      file.url(in: "/tmp/test repository").path
        == "/tmp/test repository/new folder/line\nbreak.swift")
    #expect(file.added == 2 && file.removed == 1)
  }

  @Test func popoverKeyboardUsesDisplayedOrderSkipsUnavailableAndPreservesSelection() throws {
    _ = NSApplication.shared
    let added = file(
      String(repeating: "long segment/", count: 20) + "one.swift", AnyoneGitAdded.rawValue)
    let deleted = file("deleted.swift", AnyoneGitDeleted.rawValue, available: false)
    let modified = file("last.swift", AnyoneGitModified.rawValue)
    let state = WorkspaceChangesState(project: .init(id: 5, name: "项目", root: "/tmp/项目"))
    let hosting = WorkspaceChangesHostingView(state: state)
    #expect(hosting.layer?.backgroundColor?.alpha == 1)
    state.receive(.init(files: [added, deleted, modified], total: 3), finished: false)
    #expect(state.loading)
    #expect(state.list?.files.map(\.status.letter) == ["A", "D", "M"])
    #expect(hosting.fittingSize.width == WorkspaceChangesView.width)
    #expect(state.selected == added.id)
    var opened: [WorkspaceGitChanges.File.ID] = []
    var closed = false
    state.onOpen = { opened.append($0.id) }
    state.onClose = { closed = true }
    hosting.keyDown(with: try key(125))
    #expect(state.selected == modified.id)
    state.receive(.init(files: [deleted, modified], total: 2), finished: true)
    #expect(!state.loading && state.selected == modified.id)
    hosting.keyDown(with: try key(126))
    state.open(deleted)
    hosting.keyDown(with: try key(36))
    #expect(opened == [modified.id])
    hosting.keyDown(with: try key(53))
    #expect(closed)
  }

  @Test func copiesTheClickedPathRelativeToTheProjectOrInFullWithoutEscapingIt() {
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let state = WorkspaceChangesState(project: .init(id: 1, name: "demo", root: "/repo with space"))
    let first = file("first.swift", AnyoneGitAdded.rawValue)
    let path = "目录/# 100%\\file\nname.swift"
    let clicked = file(path, AnyoneGitModified.rawValue)
    let deleted = file("gone", AnyoneGitDeleted.rawValue, available: false)
    let invalid = WorkspaceGitChanges.File(
      path: [0xFF], kind: AnyoneGitModified.rawValue, added: 1, removed: 0)
    state.receive(.init(files: [first, clicked, deleted, invalid], total: 4), finished: false)
    state.copyPath(of: clicked, relative: true, to: board)
    #expect(state.selected == first.id)
    #expect(board.string(forType: .string) == path)
    state.copyPath(of: clicked, relative: false, to: board)
    #expect(board.string(forType: .string) == "/repo with space/" + path)
    let marker = board.changeCount
    state.copyPath(of: deleted, relative: true, to: board)
    state.copyPath(of: invalid, relative: false, to: board)
    state.receive(.init(files: [first], total: 1), finished: true)
    state.copyPath(of: clicked, relative: false, to: board)
    #expect(board.changeCount == marker)
  }

  @Test func refreshingChangesDoesNotRedirectReturnOrOpenStaleRows() throws {
    let old = file("old.swift", AnyoneGitModified.rawValue)
    let other = file("other.swift", AnyoneGitAdded.rawValue)
    let state = WorkspaceChangesState(project: .init(id: 1, name: "demo", root: "/repo"))
    var opened: [String] = []
    state.onOpen = { opened.append($0.displayPath) }
    let cached = WorkspaceGitChanges(files: [old, other], total: 2)
    state.receive(cached, finished: false)
    #expect(state.selected == old.id)
    state.receive(.init(files: [other], total: 1), finished: true)
    state.receive(cached, finished: false)
    #expect(state.selected == nil)
    state.open(old)
    #expect(try state.handle(key(36)))
    #expect(opened.isEmpty)
    #expect(try state.handle(key(125)))
    #expect(state.selected == other.id)
    #expect(try state.handle(key(36, repeating: true)))
    #expect(opened.isEmpty)
    #expect(try state.handle(key(76)))
    #expect(opened == ["other.swift"])
  }

  @Test(arguments: [false, true])
  func closingDirectoryPanelsKeepsTheWholeKeyPressOutOfTheTerminal(picker: Bool) throws {
    _ = NSApplication.shared
    let owner = WorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: 720, height: 440),
      styleMask: .titled, backing: .buffered, defer: false)
    owner.isReleasedWhenClosed = false
    defer { owner.close() }
    let terminal = TerminalView(argv: [])
    owner.contentView?.addSubview(terminal)
    try #require(owner.makeFirstResponder(terminal))
    var received: [TerminalInputEvent] = []
    terminal.sendInput = { received.append($0) }
    for code: UInt16 in [53, 36, 76] {
      if picker {
        let state = LaunchPickerState(
          profiles: [], preferred: nil, directory: "/repo", fromSubcall: false)
        let panel = LaunchPopover(state, owner: owner)
        owner.handlePopoverKey = { [weak owner] event in
          defer { owner?.handlePopoverKey = nil }
          if code == 53 { return panel.handle(event) }
          // Simulate SwiftUI submitting the focused preset on Return.
          panel.close(trigger: event)
          return true
        }
      } else {
        let panel = WorkspaceChangesPopover(
          project: .init(id: 1, name: "demo", root: "/repo"), owner: owner)
        let changed = file("changed.swift", AnyoneGitModified.rawValue)
        panel.receive(.init(files: [changed], total: 1), finished: true)
        panel.state.onClose = { [weak owner] in owner?.handlePopoverKey = nil }
        panel.state.onOpen = { [weak owner] _ in owner?.handlePopoverKey = nil }
        owner.handlePopoverKey = panel.state.handle
      }
      func send(_ type: NSEvent.EventType, repeatKey: Bool = false) throws {
        let text = code == 53 ? "\u{1b}" : "\r"
        let event = try #require(
          NSEvent.keyEvent(
            with: type, location: .zero, modifierFlags: [], timestamp: 1,
            windowNumber: owner.windowNumber, context: nil, characters: text,
            charactersIgnoringModifiers: text, isARepeat: repeatKey, keyCode: code))
        owner.sendEvent(event)
      }
      received.removeAll()
      try send(.keyDown)
      #expect(owner.handlePopoverKey == nil)
      try send(.keyDown, repeatKey: true)
      try send(.keyUp)
      #expect(received.isEmpty)
      try send(.keyDown)
      try send(.keyUp)
      #expect(received.count == 2)
    }
  }

  @Test func commandOUsesSessionProjectEvenWhenAnotherProjectHasContext() throws {
    _ = NSApplication.shared
    let first = session(project: 1)
    let second = session(project: 2)
    let snapshot = WorkspaceSnapshot(
      projects: [
        .init(id: 1, name: "first", root: "/tmp/first"),
        .init(id: 2, name: "second", root: "/tmp/second"),
      ],
      profiles: [], sessions: [first, second], runningCount: 0, preventSleep: false,
      focused: nil, appActive: false, environmentRefresh: nil)
    let main = MainWindow(size: NSSize(width: 900, height: 640))
    defer { main.window.close() }
    main.showSnapshot(snapshot, selected: second.id, collapsed: [2], now: Date(), preview: nil)
    main.projectContext = first.projectID
    #expect(WorkspaceShortcut.action(key: "o", modifiers: .command) == .changes)
    #expect(WorkspaceShortcut.action(key: "o", modifiers: [.command, .shift]) == .addProject)
    #expect(main.selectedGitProject?.id == second.projectID)
    main.showSnapshot(snapshot, selected: nil, collapsed: [], now: Date(), preview: nil)
    #expect(main.selectedGitProject == nil)
  }

  @Test func summaryNeedsAnActualChangeAndDoesNotRequireLineCounts() {
    var summary = WorkspaceGitSummary(state: AnyoneGitReady.rawValue, branch: "main")
    #expect(!summary.showsChanges)
    summary.changedFiles = 1
    #expect(summary.showsChanges)
    #expect(summary.accessibilityValue == "1 个文件改动")
    summary.added = 1
    #expect(summary.accessibilityValue == "1 个文件改动，增加 1 行")
    let deleted = WorkspaceGitChanges.File(
      path: [65], kind: AnyoneGitDeleted.rawValue, added: 0, removed: 2)
    #expect(deleted.accessibilityLineCounts == "删除 2 行")
    summary.state = AnyoneGitUnknown.rawValue
    #expect(!summary.showsChanges)
  }

  @Test func lineCountsUseGreenForAddsAndRedForRemovals() throws {
    let added = try #require(NSColor(GitLineCounts.addedColor).usingColorSpace(.sRGB))
    let removed = try #require(NSColor(GitLineCounts.removedColor).usingColorSpace(.sRGB))
    #expect(added.greenComponent > added.redComponent)
    #expect(removed.redComponent > removed.greenComponent)
  }

  @Test func untrackedAndBinaryFilesHaveDistinctLineCountPlaceholdersAndSpeech() {
    let untracked = file("untracked.swift", AnyoneGitUntracked.rawValue)
    let binary = WorkspaceGitChanges.File(
      path: Array("tracked.png".utf8), kind: AnyoneGitModified.rawValue, added: 0, removed: 0,
      binary: true)
    let tracked = file("tracked.swift", AnyoneGitModified.rawValue)

    #expect(untracked.lineCountPlaceholder == "—")
    #expect("\(untracked.status.accessibility)，\(untracked.accessibilityLineCounts)" == "未跟踪，未统计行数")
    #expect(binary.lineCountPlaceholder == "–" && binary.accessibilityLineCounts == "二进制文件")
    #expect(
      tracked.lineCountPlaceholder == nil && tracked.accessibilityLineCounts == "增加 1 行，删除 2 行")
  }

  private func file(_ path: String, _ kind: UInt32, available: Bool = true)
    -> WorkspaceGitChanges.File
  {
    WorkspaceGitChanges.File(
      path: Array(path.utf8), kind: kind, added: 1, removed: 2, available: available)
  }

  private func key(_ code: UInt16, repeating: Bool = false) throws -> NSEvent {
    try #require(
      NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: 0,
        context: nil, characters: "", charactersIgnoringModifiers: "", isARepeat: repeating,
        keyCode: code))
  }

  private func session(project: Int64) -> WorkspaceSnapshot.Session {
    let now = Date()
    return WorkspaceSnapshot.Session(
      id: UUID(), projectID: project, cwd: "/tmp", agentKind: "shell", profileID: nil,
      model: nil, effort: nil, optionAsAlt: 0, title: nil, lifecycle: AnyoneReady.rawValue,
      unread: false, coreID: nil, exitCode: nil, exitSignal: nil, lastError: nil,
      visible: false, displaced: false, createdAt: now, lastActiveAt: now)
  }
}
