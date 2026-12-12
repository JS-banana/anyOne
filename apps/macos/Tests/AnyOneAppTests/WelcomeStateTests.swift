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
  }

  @MainActor
  @Test(arguments: [720.0, 1080.0])
  func emptyProjectActionsTrackTheCurrentDirectory(width: Double) throws {
    _ = NSApplication.shared
    let main = MainWindow(size: NSSize(width: width, height: 440))
    defer { main.window.close() }
    func snapshot(_ ids: [Int64]) -> WorkspaceSnapshot {
      .init(
        projects: ids.map { .init(id: $0, name: "项目 \($0)", root: "/tmp/\($0)") },
        profiles: [], sessions: [], runningCount: 0, preventSleep: false,
        focused: nil, appActive: false, environmentRefresh: nil)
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
