import AppKit
import CAnyoneCore
import SwiftUI
import Testing

@testable import AnyOneApp

struct WelcomeStateTests {
  @Test func initialCacheRefreshAndAgentText() {
    var state = WelcomeState()
    #expect(state.phase.text == "读取缓存中…")
    #expect(state.rows == ["待识别", "待识别", "待识别", "待识别"])
    #expect(state.availability(of: "pi") == .checking)
    #expect(state.availability(of: "shell") == nil)

    let cache = Detection(
      mode: "-lc",
      agents: [
        Agent(kind: "claude", path: "/tmp/bin/claude", nodeOK: false),
        Agent(kind: "codex", path: "/tmp/bin/codex", nodeOK: false),
        Agent(kind: "agy", path: nil, nodeOK: false),
        Agent(kind: "pi", path: "/tmp/bin/pi", nodeOK: false),
      ])
    state.read(cache)
    #expect(state.phase.text == "来自缓存")
    #expect(state.availability(of: "codex") == .missingNode)
    #expect(state.availability(of: "agy") == .missing)
    #expect(state.availability(of: "pi") == .available)
    #expect(
      state.rows == [
        "✓  /tmp/bin/claude", "✓  /tmp/bin/codex  ·  node 未找到", "未找到", "✓  /tmp/bin/pi",
      ])
    state.beginRefresh()
    #expect(state.phase.text == "来自缓存 · 刷新中…")

    let refreshed = Detection(
      mode: "-ilc",
      agents: [
        Agent(kind: "claude", path: nil, nodeOK: false),
        Agent(kind: "codex", path: "/tmp/nvm/codex", nodeOK: true),
        Agent(kind: "agy", path: "/tmp/bin/agy", nodeOK: false),
        Agent(kind: "pi", path: nil, nodeOK: false),
      ])
    state.finish(refreshed, ms: 4_200)
    #expect(state.availability(of: "codex") == .available)
    #expect(state.unavailableReason(for: "codex") == nil)
    #expect(state.availability(of: "pi") == .missing)
    #expect(state.phase.text == "已刷新（4.2 秒，-ilc）")
    #expect(state.rows == ["未找到", "✓  /tmp/nvm/codex  ·  node 可用", "✓  /tmp/bin/agy", "未找到"])
  }

  @Test func cacheMissThenFailure() {
    var state = WelcomeState()
    state.read(nil)
    state.beginRefresh()
    #expect(state.phase.text == "刷新中…")
    state.finish(nil, ms: 10)
    #expect(state.phase.text == "环境刷新失败")
    #expect(state.rows.allSatisfy { $0 == "待识别" })
    #expect(state.availability(of: "claude") == .unknown)
    #expect(state.unavailableReason(for: "claude") == nil)
  }

  @MainActor @Test func remindersAndRecentRowsFollowTheDisplayedProjectAndRun() throws {
    _ = NSApplication.shared
    let main = MainWindow(size: .init(width: 720, height: 440), instance: .isolated(101))
    defer { main.window.close() }
    let now = Date()
    let unread = WorkspaceSnapshot.Session.make(unread: true, coreID: 1, now: now)
    let waiting = WorkspaceSnapshot.Session.make(
      lifecycle: AnyoneWaitingQuestion.rawValue, coreID: 2)
    let older = WorkspaceSnapshot.Session.make(coreID: 3, now: now.addingTimeInterval(-90))
    let newest = WorkspaceSnapshot.Session.make(lifecycle: AnyoneDormant.rawValue, now: now)
    let other = WorkspaceSnapshot.Session.make(projectID: 2, unread: true, coreID: 4)
    let snapshot = WorkspaceSnapshot.make(
      projects: [
        .init(id: 1, name: "Test", root: "/tmp"), .init(id: 2, name: "Test", root: "/else"),
      ],
      sessions: [
        unread, older, waiting, other, newest,
        .make(displaced: true, now: now), .make(lifecycle: AnyoneClosing.rawValue, now: now),
      ])
    main.showSnapshot(snapshot, selected: nil, collapsed: [1, 2], now: now, preview: nil)
    let welcome = try #require(panel(NSHostingView<WorkspaceWelcome>.self, in: main))
    let first = try #require(welcome.rootView.project)
    #expect(first.attention.map(\.id) == [waiting.id, unread.id])
    #expect(first.recent.map(\.id) == [newest.id, older.id])
    #expect(main.selection == nil && main.visibleSessionIDs.isEmpty)
    let previous = try #require(first.recent.last)
    #expect(!previous.matches(.make(id: older.id, coreID: 5)))
    main.projectContext = 2
    let second = try #require(welcome.rootView.project)
    #expect(second.attention.map(\.id) == [other.id] && second.recent.isEmpty)
    welcome.rootView.openSession(previous)
    #expect(main.selection == nil)
    welcome.rootView.openSession(try #require(second.attention.first))
    #expect(main.selection == other.id && main.visibleSessionIDs == [other.id])
  }

  @MainActor
  @Test(arguments: [720.0, 1080.0])
  func emptyProjectActionsTrackTheCurrentDirectory(width: Double) throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: width, height: 440))
    defer { main.window.close() }
    func snapshot(_ ids: [Int64]) -> WorkspaceSnapshot {
      .make(projects: ids.map { .init(id: $0, name: "项目 \($0)", root: "/tmp/\($0)") })
    }
    func find(in view: NSView) -> NSHostingView<WorkspaceWelcome>? {
      if let welcome = view as? NSHostingView<WorkspaceWelcome> { return welcome }
      for child in view.subviews {
        if let match = find(in: child) { return match }
      }
      return nil
    }
    main.showSnapshot(snapshot([1, 2]), selected: nil, collapsed: [], now: Date(), preview: nil)
    let root = try #require(main.window.contentView)
    let welcome = try #require(find(in: root))
    #expect(welcome.rootView.project?.id == 1)
    try #require(main.snapshotPNG() != nil)
    let anchor = try #require(main.welcomePresetButton)
    #expect(anchor.isDescendant(of: welcome))
    #expect(anchor.visibleRect == anchor.bounds)
    let local = welcome.convert(anchor.visibleRect, from: anchor)
    #expect(local.width > 180 && local.width <= 339)
    #expect(abs(local.height - 45) < 1)
    #expect(abs(local.midX - welcome.bounds.midX) < 1)
    #expect(local.maxY < welcome.bounds.maxY)
    main.projectContext = 2
    #expect(welcome.rootView.project?.name == "项目 2")
    main.updateWorkspace(snapshot([1]))
    #expect(welcome.rootView.project?.id == 1)
    main.updateWorkspace(snapshot([]))
    #expect(welcome.rootView.project == nil && welcome.rootView.canAdd)
  }

  @Test func swiftAndGhosttyConnectThroughTheCModule() {
    let check = anyone_selfcheck()
    #expect(check.version.len > 0)
    #expect(check.vt_created)
    #expect(check.vt_written)
    #expect(check.vt_readback_ok)
  }
}
