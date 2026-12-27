import AppKit
import CAnyoneCore
import Testing

@testable import AnyOneApp

@MainActor
struct WorkspaceFilePreviewTests {
  private typealias Document = WorkspaceFileDocument

  private func preview() -> WorkspaceFilePreviewView {
    _ = NSApplication.shared
    return WorkspaceFilePreviewView(
      file: .init(
        path: Array("src/file.swift".utf8), kind: AnyoneGitModified.rawValue, added: 1, removed: 1),
      worktree: "/work/tree", branch: "main", canOpen: true)
  }

  private func document(_ lines: [Document.Line], mode: Document.Mode = .source) -> Document {
    .init(
      token: 42, mode: mode, head: "0123456789", previousPath: nil, allowsDiff: true,
      truncated: false, lines: lines)
  }

  @Test func selectingAcrossRowsDoesNotCopyTheGutter() throws {
    let view = preview()
    view.show(
      document(
        [
          .init(kind: .hunk, old: 0, new: 0, text: "@@ -1 +1 @@"),
          .init(kind: .removed, old: 1, new: 0, text: "原内容"),
          .init(kind: .added, old: 0, new: 1, text: "新内容 🎈"),
        ], mode: .diff))
    let scroll = try #require(view.subviews.compactMap { $0 as? NSScrollView }.first)
    let text = try #require(scroll.documentView as? NSTextView)
    #expect(!text.isEditable && text.isSelectable && !text.isRichText)
    #expect(scroll.rulersVisible)
    #expect(scroll.contentView.bounds.minX + scroll.contentView.contentInsets.left == 0)
    #expect(text.string == "@@ -1 +1 @@\n原内容\n新内容 🎈")
    #expect(text.accessibilityHelp() == "差异区块")
    let emoji = (text.string as NSString).range(of: "🎈")
    text.setSelectedRange(emoji)
    #expect(text.selectedRange().length == 2)
    #expect(text.accessibilityHelp() == "新增，第 1 行")
    text.selectAll(nil)
    #expect(text.selectedRange().length == text.string.utf16.count)
    view.showLoading()
    #expect(text.string.isEmpty)
    #expect(text.selectedRange().length == 0)
    #expect(!scroll.rulersVisible)
  }

  @Test func longDocumentRestoresBothAxes() throws {
    let view = preview()
    let line = String(repeating: "a", count: 200)
    let document = document(
      (1...5000).map {
        .init(kind: .text, old: 0, new: $0, text: line)
      })
    let expected = WorkspaceFilePreviewView.Position(
      line: 4200, horizontalOffset: 52, lineOffset: 13)
    view.show(document, at: expected)
    #expect(view.position == expected)
    let scroll = try #require(view.subviews.compactMap { $0 as? NSScrollView }.first)
    let text = try #require(scroll.documentView as? NSTextView)
    let layout = try #require(text.layoutManager)
    let glyph = layout.glyphIndexForCharacter(at: 4200 * 201)
    #expect(text.accessibilityHelp() == "第 4201 行")
    let fragment = layout.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil)
    #expect(fragment.minY + text.textContainerOrigin.y + 13 == scroll.contentView.bounds.minY)
    text.keyDown(with: try key(125))
    #expect(view.position.line == 4201)
    #expect(text.accessibilityHelp() == "第 4202 行")
    text.keyDown(with: try key(124))
    #expect(view.position.horizontalOffset > 52)
    let prior = view.position
    view.setFrameSize(NSSize(width: 820, height: 640))
    view.layoutSubtreeIfNeeded()
    #expect(view.position == prior)
    text.keyDown(with: try key(121))
    #expect(view.position.line > prior.line)
    text.keyDown(with: try key(115))
    #expect(view.position.line == 0)
    #expect(text.accessibilityHelp() == "第 1 行")
    view.showLoading()
    #expect(view.position.line == 0 && view.position.horizontalOffset == 0)
  }

  @Test func aPartialRowAndHorizontalOffsetSurviveARealDocumentSwitch() throws {
    let view = preview()
    let lines: [Document.Line] = (1...100).map {
      .init(kind: .text, old: 0, new: $0, text: String(repeating: "→🍏\t", count: 32))
    }
    let content = document(lines)
    view.show(content)
    let scroll = try #require(view.subviews.compactMap { $0 as? NSScrollView }.first)
    let clip = scroll.contentView
    clip.scroll(to: .init(x: 90, y: 311))
    let origin = clip.bounds.origin
    let position = view.position
    #expect(position.horizontalOffset > 90 && position.lineOffset > 0)
    view.showLoading()
    view.show(document([.init(kind: .hunk, old: 0, new: 0, text: "@@ -2 +2 @@")], mode: .diff))
    #expect(view.position.line == 0 && view.position.horizontalOffset == 0)
    view.show(content, at: position)
    #expect(clip.bounds.origin == origin)
    #expect(view.position == position)
  }

  @Test func veryLongLineIsNotWrappedOrShortened() throws {
    let view = preview()
    let line = String(repeating: "a", count: 1_048_576)
    let expected = WorkspaceFilePreviewView.Position(line: 0, horizontalOffset: 7_000_000)
    view.show(document([.init(kind: .text, old: 0, new: 1, text: line)]), at: expected)
    let scroll = try #require(view.subviews.compactMap { $0 as? NSScrollView }.first)
    let text = try #require(scroll.documentView as? NSTextView)
    #expect(text.string.utf8.count == line.utf8.count)
    #expect(view.position == expected)
    #expect(text.bounds.height <= scroll.contentSize.height)
    let manager = try #require(text.layoutManager)
    let last = manager.glyphIndexForCharacter(at: line.utf16.count - 1)
    let row = manager.lineFragmentRect(forGlyphAt: last, effectiveRange: nil)
    #expect(row.minY == 0 && row.height > 0)
  }

  @Test func narrowDrawerKeepsBaseAndRenameAccessibleWhileShowingPartialContent() throws {
    let view = preview()
    view.setFrameSize(.init(width: 300, height: 350))
    let head = String(repeating: "0123456789", count: 4)
    view.show(
      .init(
        token: 77, mode: .diff, head: head, previousPath: Array("src/old\nname.rs".utf8),
        allowsDiff: true, truncated: true,
        lines: [
          .init(kind: .context, old: 1, new: 1, text: "🌗"),
          .init(kind: .note, old: 0, new: 0, text: "文件末尾无换行"),
        ]))
    let labels = view.subviews.compactMap { $0 as? NSTextField }.filter { !$0.isHidden }
    let compare = try #require(labels.first { $0.toolTip?.contains(head) == true })
    let warning = try #require(labels.first { $0.stringValue == "仅显示部分内容" })
    #expect(compare.stringValue == "HEAD → 当前")
    #expect(compare.frame.width >= compare.intrinsicContentSize.width)
    #expect(compare.frame.maxX < warning.frame.minX)
    #expect(labels.contains { $0.stringValue.contains("src/old\\nname.rs") })
    let picker = try #require(view.subviews.compactMap { $0 as? NSSegmentedControl }.first)
    #expect(!picker.isHidden && picker.selectedSegment == 0)
    var mode: Document.Mode?
    view.onMode = { mode = $0 }
    picker.selectedSegment = 1
    try #require(picker.sendAction(picker.action, to: picker.target))
    #expect(mode == .source)
    view.showFeedback("已拷贝完整路径")
    let feedback = try #require(
      view.subviews.compactMap { $0 as? NSTextField }.first {
        $0.stringValue == "已拷贝完整路径" && !$0.isHidden
      })
    #expect(feedback.frame.maxY < picker.frame.minY)
    view.showLoading()
    #expect(feedback.isHidden && picker.isHidden && warning.isHidden)
  }

  @Test func deletionAndIssuesNeverOfferAStaleDocumentOrOpenAction() throws {
    let view = preview()
    let window = NSWindow(
      contentRect: view.bounds, styleMask: .borderless, backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    defer { window.close() }
    window.contentView = view
    let scroll = try #require(view.subviews.compactMap { $0 as? NSScrollView }.first)
    let text = try #require(scroll.documentView as? NSTextView)
    view.focusReading()
    #expect(window.firstResponder === text)
    let buttons = view.subviews.compactMap { $0 as? NSButton }
    let open = try #require(buttons.first { $0.toolTip == "使用默认应用打开文件" })
    let expand = try #require(buttons.first { $0.toolTip == "展开预览" })
    let refresh = try #require(buttons.first { $0.title == "刷新" })
    let picker = try #require(view.subviews.compactMap { $0 as? NSSegmentedControl }.first)
    var opened = false
    var refreshed = false
    view.onOpen = { opened = true }
    view.onRefresh = { refreshed = true }
    view.show(document([.init(kind: .text, old: 1, new: 0, text: "旧版")], mode: .base))
    view.setOpenEnabled(true)
    #expect(!open.isEnabled && picker.isHidden)
    #expect(text.string == "旧版" && text.accessibilityHelp() == "第 1 行")
    #expect(text.isAccessibilityElement())
    #expect(
      scroll.accessibilityChildren()?.contains(where: { ($0 as? NSTextView) === text }) == true)
    #expect(
      scroll.accessibilityContents()?.contains(where: { ($0 as? NSTextView) === text }) == true)
    try #require(open.sendAction(open.action, to: open.target))
    #expect(!opened)
    view.setExpanded(true)
    #expect(expand.image != nil && expand.toolTip == "收起预览")
    view.setExpanded(false)
    #expect(expand.image != nil && expand.toolTip == "展开预览")
    view.setOpenEnabled(false)
    view.showIssue("工作树已变化", canRefresh: true)
    #expect(text.string.isEmpty && !refresh.isHidden && !open.isEnabled)
    try #require(refresh.sendAction(refresh.action, to: refresh.target))
    #expect(refreshed)
    view.showIssue("无法预览此文件", canRefresh: false)
    #expect(refresh.isHidden)
    view.show(
      .init(
        token: 8, mode: .source, head: nil, previousPath: nil, allowsDiff: false, truncated: false,
        lines: []))
    #expect(picker.isHidden && text.accessibilityLabel() == "空文件")
    view.setOpenEnabled(true)
    try #require(open.sendAction(open.action, to: open.target))
    #expect(opened)
  }
}
