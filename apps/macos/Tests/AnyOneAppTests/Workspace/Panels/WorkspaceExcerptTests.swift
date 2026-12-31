import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

@MainActor
struct WorkspaceExcerptTests {
  private func owner(_ width: CGFloat = 1353, _ height: CGFloat = 853) -> VisibleWorkspaceWindow {
    _ = NSApplication.shared
    let native = VisibleWorkspaceWindow(
      contentRect: .init(x: 0, y: 0, width: width, height: height),
      styleMask: [.titled, .fullSizeContentView], backing: .buffered, defer: false)
    native.isReleasedWhenClosed = false
    native.instance = .isolated(90)
    return native
  }

  private func open(_ window: VisibleWorkspaceWindow, _ body: WorkspaceExcerpt)
    -> WorkspaceExcerptPanel
  {
    let scene = WorkspaceScenes.snapshot(busy: true)
    let panel = WorkspaceExcerptPanel(session: scene.sessions[0], project: "anyOne")
    panel.write = { _ in
      Issue.record("An explicit copy is required")
      return false
    }
    panel.show(in: window, trigger: nil)
    panel.receive(body)
    return panel
  }

  private func views<T: NSView>(_ root: NSView, _ type: T.Type) -> [T] {
    root.subviews.flatMap { child in
      (child as? T).map { [$0] } ?? views(child, type)
    }
  }

  @Test func onlyExplicitCopiesUseTheExactPromptAndNoOldControlSurvives() throws {
    let window = owner()
    defer { window.close() }
    let board = NSPasteboard.withUniqueName()
    defer { board.releaseGlobally() }
    let turns: [WorkspaceExcerpt.Turn] = [
      .init(date: nil, prompt: "  first\n中文 😀  ", reply: "private response"),
      .init(date: nil, prompt: "only a question", reply: nil),
    ]
    let panel = open(window, .ready(turns))
    var writes = 0
    panel.write = { value in
      writes += 1
      board.clearContents()
      return board.setString(value, forType: .string)
    }
    let labels = views(panel.host, NSTextField.self)
    let buttons = views(panel.host, NSButton.self).filter { $0.accessibilityLabel() == "复制这条提示词" }
    try #require(buttons.count == 2 && writes == 0)
    let paragraphs = views(panel.host, NSTextView.self)
    #expect(paragraphs.filter { $0.string == "private response" }.count == 1)
    #expect(paragraphs.allSatisfy { !$0.isEditable && !$0.isFieldEditor && !$0.allowsUndo })
    #expect(labels.filter { $0.stringValue == "你" }.count == 2)
    #expect(buttons[0].sendAction(buttons[0].action, to: buttons[0].target))
    #expect(writes == 1 && board.string(forType: .string) == turns.first?.prompt)
    #expect(buttons[0].accessibilityLabel() == "已复制")
    #expect(try panel.handle(key(124)))
    #expect(
      panel.promptsOnly
        && labels.filter { $0.superview == nil }.allSatisfy { $0.stringValue.isEmpty })
    #expect(paragraphs.allSatisfy { $0.string.isEmpty && $0.superview == nil })
    #expect(!views(panel.host, NSTextView.self).contains { $0.string == "private response" })
    #expect(buttons[1].target == nil && buttons[1].action == nil)
    #expect(writes == 1)
    let new = views(panel.host, NSButton.self).filter { $0.accessibilityLabel() == "复制这条提示词" }
    try #require(new.count == 2)
    #expect(new[1].sendAction(new[1].action, to: new[1].target))
    #expect(writes == 2 && board.string(forType: .string) == turns.last?.prompt)
    let last = views(panel.host, NSTextView.self)
    try #require(last.count == 2)
    panel.receive(.changed)
    #expect(last.allSatisfy { $0.string.isEmpty && $0.superview == nil })
    #expect(new[0].target == nil && new[0].action == nil)
    #expect(writes == 2 && !panel.host.subviews.isEmpty)
    panel.close()
    panel.receive(.ready(turns))
    #expect(window.overlay == nil && panel.host.window == nil)
    #expect(views(panel.host, NSTextView.self).isEmpty)
  }

  @Test func aRejectedClipboardWriteSelectsOnlyTheUserTextWithoutSuccessFeedback() throws {
    let window = owner()
    defer { window.close() }
    let original = "  输入\n保留空格 🧪  "
    let panel = open(window, .ready([.init(date: nil, prompt: original, reply: "not for copying")]))
    defer { panel.close() }
    panel.write = { _ in false }
    let button = try #require(
      views(panel.host, NSButton.self).first { $0.accessibilityLabel() == "复制这条提示词" })
    #expect(button.sendAction(button.action, to: button.target))
    let editor = try #require(window.firstResponder as? NSTextView)
    #expect(
      editor.string == original
        && editor.selectedRange() == NSRange(location: 0, length: original.utf16.count))
    #expect(button.accessibilityLabel() != "已复制")
    panel.close()
    #expect(window.firstResponder !== editor && window.overlay == nil)
    #expect(editor.string.isEmpty && editor.superview == nil)
  }

  @Test func topEdgeAndTabKeysRemainStableAtTheMinimumWindowSize() throws {
    let window = owner(720, 440)
    defer { window.close() }
    let panel = open(window, .ready(WorkspaceScenes.excerpt))
    defer { panel.close() }
    let root = try #require(window.contentView)
    let initial = WorkspaceOverlay.rect(panel.host.bounds, from: panel.host, in: root)
    #expect(initial.minY == 50 && initial.maxX == 707 && initial.maxY <= 430)
    #expect(try panel.handle(key(124)))
    #expect(panel.promptsOnly)
    #expect(try panel.handle(key(123)))
    #expect(!panel.promptsOnly)
    #expect(try panel.handle(key(48)))
    #expect((window.firstResponder as? NSButton)?.accessibilityLabel() == "关闭最近消息")
    #expect(try panel.handle(key(48, "", modifiers: .shift)))
    #expect((window.firstResponder as? NSButton)?.accessibilityLabel() == "复制这条提示词")
    #expect(try panel.handle(key(53)))
    #expect(window.overlay == nil && panel.host.superview == nil)
  }

  @Test func allNonBodyStatesAreReadOnlyAndHaveNoCopyTarget() throws {
    let window = owner()
    defer { window.close() }
    for body in [
      WorkspaceExcerpt.ready([]), .changed, .missing, .denied, .invalid, .unavailable, .tooLong,
    ] {
      let panel = open(window, body)
      let fields = views(panel.host, NSTextField.self)
      #expect(!fields.isEmpty && !fields.contains { $0.isEditable || $0.isSelectable })
      #expect(!views(panel.host, NSButton.self).contains { $0.accessibilityLabel() == "复制这条提示词" })
      panel.close()
    }
  }

  @Test func shellNeverOffersMessagesAndATargetChangeRevokesThePanel() throws {
    let native = owner()
    let main = MainWindow(size: native.frame.size, nativeWindow: native)
    defer { native.close() }
    let scene = WorkspaceScenes.snapshot(busy: true)
    let first = scene.sessions[0]
    let shell = try #require(scene.sessions.firstIndex { $0.agentKind == "shell" })
    var plain = scene.sessions[shell]
    plain.canExcerpt = true
    plain.shellAgent = .init(kind: "codex", status: AnyoneReady.rawValue)
    main.showSnapshot(
      .make(projects: scene.projects, sessions: [plain]), selected: plain.id, collapsed: [],
      now: WorkspaceScenes.now,
      preview: nil)
    #expect(!main.titleBarState.hasExcerpt)
    main.showSnapshot(
      scene, selected: first.id, collapsed: [], now: WorkspaceScenes.now, preview: nil)
    #expect(main.titleBarState.hasExcerpt)
    let panel = open(native, .ready(WorkspaceScenes.excerpt))
    main.panels.present(panel, as: .excerpt)
    main.selectSession(scene.sessions[1].id)
    #expect(native.overlay == nil && main.panels.open[.excerpt] == nil)
  }
}
