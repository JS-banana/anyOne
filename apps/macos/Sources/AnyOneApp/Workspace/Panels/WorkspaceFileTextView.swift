import AppKit

/// One native selection across the document. Keep numbers and change marks
/// outside the text storage so copying a range only copies its contents.
@MainActor
final class WorkspaceFileTextView: NSTextView {
  private typealias Line = WorkspaceFileDocument.Line
  private static let rowHeight: CGFloat = 20
  private static let inset: CGFloat = 8
  private let numberFont = NSFont.monospacedSystemFont(ofSize: 10.5, weight: .regular)
  private let codeFont = NSFont.monospacedSystemFont(ofSize: 12, weight: .regular)
  private var lines: [Line] = []
  private var diff = false
  private var contentSize = NSSize.zero
  private weak var gutter: Gutter?

  func install(in scroll: NSScrollView) {
    isEditable = false
    isSelectable = true
    isRichText = false
    allowsUndo = false
    usesRuler = false
    drawsBackground = true
    backgroundColor = DesignTokens.Surface.canvas.native
    textContainerInset = NSSize(width: 10, height: Self.inset)
    textContainer?.lineFragmentPadding = 0
    isHorizontallyResizable = false
    isVerticallyResizable = false
    // Even a 1 MiB row of four-column tabs must fit without soft wraps.
    maxSize = NSSize(width: 40_000_000, height: 1_000_000)
    textContainer?.widthTracksTextView = false
    textContainer?.heightTracksTextView = false
    textContainer?.size = maxSize
    layoutManager?.backgroundLayoutEnabled = false
    scroll.hasHorizontalScroller = true
    scroll.hasVerticalScroller = true
    scroll.autohidesScrollers = true
    scroll.backgroundColor = DesignTokens.Surface.canvas.native
    scroll.documentView = self
    let ruler = Gutter(scrollView: scroll, orientation: .verticalRuler)
    ruler.clientView = self
    ruler.clipsToBounds = true
    ruler.setAccessibilityElement(false)
    scroll.verticalRulerView = ruler
    scroll.hasVerticalRuler = true
    scroll.hasHorizontalRuler = false
    // With a visible ruler AppKit can report the document as AXContents
    // but omit it from AXChildren. Keep the selectable text navigable.
    scroll.setAccessibilityChildren([self])
    gutter = ruler
    setAccessibilityLabel("文件正文")
  }

  var position: WorkspaceFilePreviewView.Position {
    let clip = enclosingScrollView?.contentView
    let origin = clip?.bounds.origin ?? .zero
    let line = max(0, Int((origin.y - Self.inset) / Self.rowHeight))
    return .init(
      line: line, horizontalOffset: max(0, origin.x + (clip?.contentInsets.left ?? 0)),
      lineOffset: max(0, origin.y - Self.top(of: line)))
  }

  private static func top(of line: Int) -> CGFloat {
    line == 0 ? 0 : inset + CGFloat(line) * rowHeight
  }

  func fitViewport() {
    guard let clip = enclosingScrollView?.contentView else { return }
    let size = NSSize(
      width: max(contentSize.width, clip.bounds.width - clip.contentInsets.left),
      height: max(contentSize.height, clip.bounds.height))
    if size != bounds.size { setFrameSize(size) }
  }

  func display(_ document: WorkspaceFileDocument?, at position: WorkspaceFilePreviewView.Position?)
  {
    guard let scroll = enclosingScrollView, let storage = textStorage,
      let layout = layoutManager, let container = textContainer
    else { return }
    lines = document?.lines ?? []
    diff = document?.mode == .diff
    setAccessibilityLabel(diff ? "统一差异，左列是旧行号，右列是新行号" : "文件正文")
    let last = lines.reduce(0) { max($0, $1.old, $1.new) }
    let digits = CGFloat(max(2, String(last).count))
    gutter?.ruleThickness = diff ? digits * 14 + 37 : digits * 7 + 18
    scroll.rulersVisible = !lines.isEmpty
    let paragraph = NSMutableParagraphStyle()
    paragraph.minimumLineHeight = Self.rowHeight
    paragraph.maximumLineHeight = Self.rowHeight
    paragraph.lineBreakMode = .byClipping
    paragraph.tabStops = []
    paragraph.defaultTabInterval =
      4 * (" " as NSString).size(withAttributes: [.font: codeFont]).width
    let text = lines.lazy.map(\.text).joined(separator: "\n")
    let content = NSMutableAttributedString(
      string: text,
      attributes: [
        .font: codeFont, .foregroundColor: DesignTokens.Text.primary.native,
        .paragraphStyle: paragraph, .ligature: 0, .baselineOffset: 2,
      ])
    var offset = 0
    for line in lines {
      let length = line.text.utf16.count
      if line.kind == .hunk || line.kind == .note {
        content.addAttribute(
          .foregroundColor,
          value: line.kind == .hunk
            ? DesignTokens.Text.accent.native : DesignTokens.Text.secondary.native,
          range: NSRange(location: offset, length: length))
      }
      offset += length + 1
    }
    storage.setAttributedString(content)
    setSelectedRange(.init(location: 0, length: 0))
    // A fixed, unwrapped text container keeps the same glyph layout across
    // drawer resizes. Only a new payload needs a full measurement.
    layout.ensureLayout(for: container)
    contentSize = NSSize(
      width: ceil(layout.usedRect(for: container).width) + 2 * textContainerInset.width,
      height: CGFloat(lines.count) * Self.rowHeight + 2 * Self.inset)
    fitViewport()
    // AppKit includes the vertical ruler in the clip view's left inset.
    let clip = scroll.contentView
    let line = min(max(0, position?.line ?? 0), max(0, lines.count - 1))
    scrollTo(
      x: (position?.horizontalOffset ?? 0) - clip.contentInsets.left,
      y: Self.top(of: line) + (position?.lineOffset ?? 0))
    gutter?.needsDisplay = true
    needsDisplay = true
  }

  private func scrollTo(x: CGFloat, y: CGFloat) {
    guard let scroll = enclosingScrollView else { return }
    let clip = scroll.contentView
    var proposed = clip.bounds
    proposed.origin = NSPoint(x: x, y: y)
    clip.scroll(to: clip.constrainBoundsRect(proposed).origin)
    scroll.reflectScrolledClipView(clip)
  }

  override func keyDown(with event: NSEvent) {
    let modifiers = event.modifierFlags.intersection([.command, .option, .shift, .control])
    if event.keyCode == 48 && (modifiers.isEmpty || modifiers == .shift) {
      if modifiers.isEmpty {
        window?.selectNextKeyView(self)
      } else {
        window?.selectPreviousKeyView(self)
      }
      return
    }
    guard modifiers.isEmpty || (event.keyCode == 49 && modifiers == .shift),
      let visible = enclosingScrollView?.contentView.bounds
    else { return super.keyDown(with: event) }
    var point = visible.origin
    let page = max(Self.rowHeight, visible.height - Self.rowHeight)
    switch event.keyCode {
    case 123: point.x -= 36
    case 124: point.x += 36
    case 125: point.y += Self.rowHeight
    case 126: point.y -= Self.rowHeight
    case 115: point.y = 0
    case 119: point.y = bounds.maxY
    case 116: point.y -= page
    case 121: point.y += page
    case 49: point.y += modifiers == .shift ? -page : page
    default: return super.keyDown(with: event)
    }
    scrollTo(x: point.x, y: point.y)
  }

  override func accessibilityHelp() -> String? {
    guard let layout = layoutManager, let storage = textStorage, !lines.isEmpty else { return nil }
    let selection = selectedRange()
    // Scrolling a read-only document does not move its insertion point.
    // Describe the viewport unless the user selected a specific range.
    var index = position.line
    if selection.length > 0, selection.location < storage.length {
      let glyph = layout.glyphIndexForCharacter(at: selection.location)
      let row = layout.lineFragmentRect(forGlyphAt: glyph, effectiveRange: nil)
      index = Int(row.minY / Self.rowHeight)
    }
    guard lines.indices.contains(index) else { return nil }
    let line = lines[index]
    return switch line.kind {
    case .text: "第 \(max(line.old, line.new)) 行"
    case .context: "原第 \(line.old) 行，现第 \(line.new) 行"
    case .added: "新增，第 \(line.new) 行"
    case .removed: "删除，原第 \(line.old) 行"
    case .hunk: "差异区块"
    case .note: "说明"
    }
  }

  override func drawBackground(in rect: NSRect) {
    super.drawBackground(in: rect)
    if diff { drawRows(in: rect.intersection(visibleRect), origin: 0, gutter: false) }
  }

  private func drawRows(in rect: NSRect, origin: CGFloat, gutter: Bool) {
    guard !rect.isEmpty else { return }
    let start = max(0, Int((rect.minY + origin - Self.inset) / Self.rowHeight))
    let end = min(lines.count, Int(ceil((rect.maxY + origin - Self.inset) / Self.rowHeight)))
    guard end > start else { return }
    for index in start..<end {
      let line = lines[index]
      let y = Self.inset + CGFloat(index) * Self.rowHeight - origin
      let row = NSRect(x: rect.minX, y: y, width: rect.width, height: Self.rowHeight)
      switch line.kind {
      case .added, .removed:
        let ink =
          line.kind == .added ? DesignTokens.Semantic.gitAdded : DesignTokens.Semantic.gitRemoved
        ink.native.withAlphaComponent(gutter ? 0.14 : 0.09).setFill()
        row.fill()
        if gutter {
          let sign = (line.kind == .added ? "+" : "−") as NSString
          sign.draw(
            at: NSPoint(x: rect.maxX - 13, y: y + 3),
            withAttributes: [.font: codeFont, .foregroundColor: ink.native])
        }
      case .hunk:
        DesignTokens.Surface.banner.native.setFill()
        row.fill()
      default: break
      }
      guard gutter else { continue }
      func number(_ value: Int, right: CGFloat) {
        guard value > 0 else { return }
        let string = String(value) as NSString
        let attributes: [NSAttributedString.Key: Any] = [
          .font: numberFont, .foregroundColor: DesignTokens.Text.tertiary.native,
        ]
        let width = string.size(withAttributes: attributes).width
        string.draw(at: NSPoint(x: right - width, y: y + 4), withAttributes: attributes)
      }
      if diff {
        number(line.old, right: (rect.maxX - 27) / 2)
        number(line.new, right: rect.maxX - 19)
      } else {
        number(max(line.old, line.new), right: rect.maxX - 9)
      }
    }
  }

  private final class Gutter: NSRulerView {
    override var isFlipped: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
      guard let text = clientView as? WorkspaceFileTextView, let scrollView else { return }
      DesignTokens.Surface.canvas.native.setFill()
      bounds.fill()
      text.drawRows(in: bounds, origin: scrollView.contentView.bounds.minY, gutter: true)
      DesignTokens.Stroke.hairline.native.setFill()
      NSRect(x: bounds.maxX - 0.5, y: 0, width: 0.5, height: bounds.height).fill()
    }
  }
}
