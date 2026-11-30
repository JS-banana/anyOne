import CAnyoneCore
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

  @Test func swiftAndGhosttyConnectThroughTheCModule() {
    let check = anyone_selfcheck()
    #expect(check.version.len > 0)
    #expect(check.vt_created)
    #expect(check.vt_written)
    #expect(check.vt_readback_ok)
  }
}
