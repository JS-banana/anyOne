import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

struct WorkspaceSubcallLogTests {
  @Test func followsInitialTailAppendsResetsAndStops() throws {
    var buffer = WorkspaceSubcallLogBuffer(id: 7)
    buffer.select(.stderr)
    #expect(buffer.receive(event("stale tail", reset: true)) == nil)
    buffer.begin()
    #expect(buffer.receive(event("initial\n", reset: true)) == .replace("initial\n"))
    #expect(buffer.receive(event("next\n")) == .append("next\n", droppingUTF16: 0))
    #expect(buffer.text == "initial\nnext\n")
    #expect(buffer.receive(.init(id: 8, stream: .stderr, reset: true, text: "other")) == nil)
    #expect(buffer.receive(.init(id: 7, stream: .stdout, reset: true, text: "other")) == nil)
    #expect(buffer.receive(event("rotated", reset: true)) == .replace("rotated"))
    #expect(buffer.receive(event("", reset: true)) == .replace(""))
    buffer.select(.stdout)
    buffer.begin()
    #expect(buffer.receive(event("old stream")) == nil)
    #expect(
      buffer.receive(.init(id: 7, stream: .stdout, reset: true, text: "stdout"))
        == .replace("stdout"))
    buffer.select(nil)
    #expect(buffer.text.isEmpty)
    #expect(buffer.receive(event("late", reset: true)) == nil)
    buffer.select(.stderr)
    #expect(buffer.receive(event("previous follow of the same stream", reset: true)) == nil)
    buffer.begin()
    #expect(buffer.receive(event("new follow", reset: true)) == .replace("new follow"))

    let copied = try #require(
      withTerminalText("copied from callback") {
        WorkspaceSubcallLog(
          AnyoneSubcallLog(
            id: 7, stream: AnyoneSubcallStderr.rawValue, reset: false, text: $0,
            stop_reason: AnyoneSubcallLogFollowing.rawValue))
      })
    #expect(buffer.receive(copied) == .append("copied from callback", droppingUTF16: 0))
  }

  @Test func stopEventPreservesTextAndRejectsLaterEventsUntilSelection() throws {
    let stopped = try #require(
      WorkspaceSubcallLog(
        AnyoneSubcallLog(
          id: 7, stream: AnyoneSubcallStderr.rawValue, reset: false,
          text: AnyoneText(ptr: nil, len: 0), stop_reason: AnyoneSubcallLogFileReplaced.rawValue)))
    var buffer = WorkspaceSubcallLogBuffer(id: 7)
    buffer.select(.stderr)
    #expect(buffer.receive(stopped) == nil)
    buffer.begin()
    #expect(buffer.receive(event("previous text", reset: true)) == .replace("previous text"))
    #expect(buffer.receive(stopped) == .stopped(.fileReplaced))
    #expect(buffer.receive(stopped) == nil)
    #expect(buffer.receive(event("late reset", reset: true)) == nil)
    buffer.begin()
    #expect(buffer.receive(event("late append")) == nil)
    #expect(buffer.text == "previous text")
    buffer.select(.stderr)
    buffer.begin()
    #expect(buffer.receive(event("new follow", reset: true)) == .replace("new follow"))
  }

  @Test func retainsOnlyACompleteUTF8SuffixWithinTheByteLimit() {
    let capacity = WorkspaceSubcallLogBuffer.capacity
    let body = String(repeating: "x", count: capacity - 4)
    var buffer = WorkspaceSubcallLogBuffer(id: 7)
    buffer.select(.stderr)
    buffer.begin()
    #expect(buffer.receive(event("🪵" + body, reset: true)) == .replace("🪵" + body))
    #expect(buffer.receive(event("!")) == .append("!", droppingUTF16: 2))
    #expect(buffer.text == body + "!")
    let oversized = "🪵" + body + "end"
    #expect(
      buffer.receive(event(oversized)) == .append(body + "end", droppingUTF16: body.count + 1))
    #expect(buffer.text == body + "end")
    #expect(buffer.text.utf8.count == capacity - 1)
    #expect(buffer.receive(event(oversized, reset: true)) == .replace(body + "end"))
  }

  @Test func repeatedSmallAppendsKeepTheFirstLineComplete() {
    let line = "[14:37:05] 日志\n"
    let limit = WorkspaceSubcallLogBuffer.capacity
    let full = String(repeating: line, count: limit / line.utf8.count)
    var buffer = WorkspaceSubcallLogBuffer(id: 7)
    buffer.select(.stderr)
    buffer.begin()
    _ = buffer.receive(event(full, reset: true))
    // Fragmented chunks and a full-line chunk move the byte cut through timestamps and Unicode.
    for _ in 0..<14 {
      for chunk in ["[14:", "37:05] ", "日志", "\n", line] {
        _ = buffer.receive(event(chunk))
        #expect(buffer.text.hasPrefix(line))
        #expect(buffer.text.utf8.count <= limit)
      }
    }
  }

  @Test @MainActor func drawerOverlaysTerminalFrameAndKeepsScrollPosition() throws {
    _ = NSApplication.shared
    let now = Date(timeIntervalSince1970: 1_800_000_000)
    let call = WorkspaceSnapshot.Subcall(
      id: 7, session: UUID(), pid: 42, agentKind: "codex", model: "sol", effort: "high",
      cwd: "/work/tree", startedAt: now, endedAt: nil, cpuNS: 0,
      stdinKind: AnyoneSubcallStdinOther.rawValue, stdoutPath: "/tmp/stdout",
      stderrPath: "/tmp/stderr",
      resultPath: nil, warning: AnyoneSubcallNoWarning.rawValue, warningLine: nil)
    let pane = WorkspaceTerminalPane()
    pane.frame = NSRect(x: 0, y: 0, width: 900, height: 430)
    let terminal = NSView()
    pane.install(terminal)
    pane.layoutSubtreeIfNeeded()
    let terminalFrame = terminal.frame
    #expect(terminalFrame.width == 900)
    let drawer = WorkspaceSubcallDrawer(call: call, now: now)
    #expect(drawer.streams == [.stderr, .stdout])
    pane.showDrawer(drawer)
    pane.layoutSubtreeIfNeeded()
    #expect(drawer.frame == NSRect(x: 495, y: 0, width: 405, height: 430))
    #expect(terminal.frame == terminalFrame)

    let scroll = try #require(drawer.subviews.compactMap { $0 as? NSScrollView }.first)
    let text = try #require(scroll.documentView as? NSTextView)
    #expect(!text.isEditable && text.isSelectable)
    drawer.select(.stderr)
    drawer.followCompleted(.success(.done))
    #expect(
      drawer.subviews.compactMap { $0 as? NSTextField }.contains {
        !$0.isHidden && $0.stringValue == "暂无输出"
      })
    drawer.receive(event(String(repeating: "stderr line\n", count: 100), reset: true))
    #expect(abs(scroll.contentView.bounds.maxY - text.bounds.maxY) <= 2)
    drawer.receive(event("at the bottom\n"))
    #expect(abs(scroll.contentView.bounds.maxY - text.bounds.maxY) <= 2)
    scroll.contentView.scroll(to: NSPoint(x: 0, y: 120))
    drawer.receive(event(String(repeating: "appended line\n", count: 20)))
    #expect(scroll.contentView.bounds.minY == 120)

    let stopped = WorkspaceSubcallLog(
      id: call.id, stream: .stderr, reset: false, text: "", stopReason: .fileReplaced)
    let clip = scroll.contentView
    let layout = try #require(text.layoutManager)
    let container = try #require(text.textContainer)
    func firstVisibleLine() -> NSRange {
      let top = NSPoint(x: 0, y: clip.bounds.minY - text.textContainerOrigin.y)
      let glyph = layout.glyphIndex(for: top, in: container)
      var range = NSRange()
      _ = layout.lineFragmentRect(forGlyphAt: glyph, effectiveRange: &range)
      return range
    }
    let reviewing = clip.bounds
    let firstLine = firstVisibleLine()
    drawer.receive(stopped)
    pane.layoutSubtreeIfNeeded()
    #expect(clip.bounds.height < reviewing.height)
    #expect(clip.bounds.origin == reviewing.origin)
    #expect(firstVisibleLine() == firstLine)

    drawer.select(.stderr)
    drawer.followCompleted(.success(.done))
    pane.layoutSubtreeIfNeeded()
    drawer.receive(event(String(repeating: "stderr line\n", count: 100) + "last line", reset: true))
    let following = clip.bounds
    #expect(abs(following.maxY - text.bounds.maxY) <= 2)
    drawer.receive(stopped)
    pane.layoutSubtreeIfNeeded()
    #expect(clip.bounds.height < following.height)
    let last = layout.lineFragmentRect(forGlyphAt: layout.numberOfGlyphs - 1, effectiveRange: nil)
    #expect(clip.bounds.maxY >= last.maxY + text.textContainerOrigin.y)
    #expect(abs(clip.bounds.maxY - text.bounds.maxY) <= 2)

    pane.show(.init(text: "会话已退出"))
    pane.layoutSubtreeIfNeeded()
    let content = pane.convert(terminal.bounds, from: terminal)
    #expect(drawer.frame.height == content.height)
    #expect(drawer.frame.minY == content.minY)
    pane.frame.size = NSSize(width: 300, height: 400)
    pane.layoutSubtreeIfNeeded()
    #expect(drawer.frame == terminal.frame)
    #expect(drawer.frame.width == 300 && drawer.frame.height < pane.bounds.height)
    pane.frame.size = terminalFrame.size
    pane.show(nil)
    pane.layoutSubtreeIfNeeded()

    pane.showDrawer(nil)
    #expect(terminal.frame == terminalFrame)
    #expect(drawer.superview == nil)
  }

  private func event(_ text: String, reset: Bool = false) -> WorkspaceSubcallLog {
    .init(id: 7, stream: .stderr, reset: reset, text: text)
  }
}
