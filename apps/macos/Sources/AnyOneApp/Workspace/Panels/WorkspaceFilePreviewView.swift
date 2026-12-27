import AppKit

@MainActor
final class WorkspaceFilePreviewView: ThemePane {
  struct Position: Equatable, Sendable {
    // Index in the displayed document, including hunk headings and notes.
    let line: Int
    let horizontalOffset: CGFloat
    var lineOffset: CGFloat = 0
  }

  var onClose: (() -> Void)?
  var onExpand: (() -> Void)?
  var onCopyPath: (() -> Void)?
  var onOpen: (() -> Void)?
  var onRefresh: (() -> Void)?
  var onMode: ((WorkspaceFileDocument.Mode) -> Void)?

  private let title = NSTextField(labelWithString: "")
  private let path = NSTextField(labelWithString: "")
  private let branch = NSTextField(labelWithString: "")
  private let previous = NSTextField(labelWithString: "")
  private let comparison = NSTextField(labelWithString: "")
  private var fullComparison = ""
  private var shortComparison = ""
  private let partial = NSTextField(labelWithString: "仅显示部分内容")
  private let feedback = NSTextField(labelWithString: "")
  private var feedbackTask: Task<Void, Never>?
  private let open = HoverIconButton(
    symbol: "arrow.up.right.square", accessibilityDescription: "在外部打开")
  private let copyPath = HoverIconButton(symbol: "doc.on.doc", accessibilityDescription: "拷贝完整路径")
  private let expand = HoverIconButton(
    symbol: "arrow.up.left.and.arrow.down.right", accessibilityDescription: "展开预览")
  private let close = HoverIconButton(
    symbol: "xmark", accessibilityDescription: "关闭预览", pointSize: 12, weight: .semibold)
  private let modes = NSSegmentedControl(
    labels: ["Diff", "文本"], trackingMode: .selectOne, target: nil, action: nil)
  private let divider = ThemePane(DesignTokens.Stroke.hairline)
  private let edge = ThemePane(DesignTokens.Stroke.hairline)
  private let body = WorkspaceFileTextView(usingTextLayoutManager: false)
  private let scroll = NSScrollView()
  private let notice = NSTextField(wrappingLabelWithString: "")
  private let refresh = NSButton(title: "刷新", target: nil, action: nil)
  private var canOpen: Bool
  private var mode: WorkspaceFileDocument.Mode?

  init(file: WorkspaceGitChanges.File, worktree: String, branch: String?, canOpen: Bool) {
    self.canOpen = canOpen
    super.init(DesignTokens.Surface.elevated, frame: NSRect(x: 0, y: 0, width: 400, height: 350))
    setAccessibilityRole(.group)
    setAccessibilityLabel("文件预览")
    let name = file.displayPath
    let root = WorkspaceDirectory.display(worktree)
    let directory = (name as NSString).deletingLastPathComponent
    title.font = .systemFont(ofSize: 14, weight: .semibold)
    title.textColor = DesignTokens.Text.primary.native
    title.stringValue = (name as NSString).lastPathComponent
    title.toolTip = name
    title.setAccessibilityLabel("\(name)，\(file.status.accessibility)")
    path.stringValue = directory.isEmpty ? root : "\(root)  ›  \(directory)"
    path.toolTip = "工作树 \(root)\n文件 \(name)"
    path.setAccessibilityLabel(path.toolTip)
    for label in [path, previous, comparison, partial, feedback] {
      label.font = .systemFont(ofSize: 11)
      label.textColor = DesignTokens.Text.secondary.native
    }
    for label in [title, path, previous, self.branch, comparison] {
      label.lineBreakMode = .byTruncatingMiddle
    }
    self.branch.font = .monospacedSystemFont(ofSize: 11, weight: .medium)
    self.branch.textColor = DesignTokens.Semantic.gitBranch.native
    self.branch.stringValue = branch.map(WorkspaceDirectory.display) ?? ""
    self.branch.toolTip = branch.map { "分支 \(WorkspaceDirectory.display($0))" }
    self.branch.setAccessibilityLabel(self.branch.toolTip)
    partial.textColor = DesignTokens.Semantic.warning.native
    feedback.textColor = DesignTokens.Text.accent.native
    feedback.lineBreakMode = .byTruncatingTail
    for (button, action, help) in [
      (copyPath, #selector(copyDocumentPath), "拷贝完整路径"),
      (open, #selector(openExternally), "使用默认应用打开文件"),
      (expand, #selector(toggleExpansion), "展开预览"),
      (close, #selector(closePreview), "关闭预览（Esc）"),
      (refresh, #selector(retry), "刷新改动并重新读取文件"),
    ] {
      button.target = self
      button.action = action
      button.toolTip = help
      button.setAccessibilityLabel(help)
      button.setAccessibilityHelp(help)
    }
    modes.segmentStyle = .rounded
    modes.controlSize = .small
    modes.setAccessibilityLabel("预览模式")
    modes.setToolTip("查看相对基准的统一差异", forSegment: 0)
    modes.setToolTip("查看当前工作树文本", forSegment: 1)
    modes.target = self
    modes.action = #selector(changePreviewMode)
    notice.font = .systemFont(ofSize: 12)
    notice.textColor = DesignTokens.Text.secondary.native
    notice.alignment = .center
    notice.maximumNumberOfLines = 4
    notice.lineBreakMode = .byTruncatingTail
    refresh.bezelStyle = .rounded
    refresh.controlSize = .small
    setOpenEnabled(canOpen)
    body.install(in: scroll)
    for view in [
      title, copyPath, open, expand, close, path, self.branch, previous, feedback, modes,
      comparison,
      partial, scroll, notice, refresh, divider, edge,
    ] {
      addSubview(view)
    }
    let controls: [NSView] = [body, modes, refresh, copyPath, open, expand, close, body]
    for (view, next) in zip(controls, controls.dropFirst()) { view.nextKeyView = next }
    showLoading()
  }

  required init?(coder: NSCoder) { nil }

  override var isFlipped: Bool { true }

  // The reader owns wheel gestures even at a scroll limit or over its toolbar.
  override func scrollWheel(with event: NSEvent) {}

  override func layout() {
    super.layout()
    let inset: CGFloat = 14
    let width = max(0, bounds.width - 2 * inset)
    var right = bounds.width - 10
    for button in [close, expand, open, copyPath] {
      button.frame = NSRect(x: right - 25, y: 8, width: 25, height: 25)
      right -= 27
    }
    title.frame = NSRect(x: inset, y: 11, width: max(0, right - inset - 4), height: 19)
    let branchWidth = min(branch.intrinsicContentSize.width, floor(width * 0.33))
    branch.frame = NSRect(x: inset + width - branchWidth, y: 36, width: branchWidth, height: 16)
    path.frame = NSRect(
      x: inset, y: 36, width: max(0, width - branchWidth - (branchWidth > 0 ? 10 : 0)),
      height: 16)
    feedback.frame = NSRect(x: inset, y: 36, width: width, height: 16)
    previous.frame = NSRect(x: inset, y: 54, width: width, height: 16)
    let y: CGFloat = previous.isHidden ? 57 : 75
    modes.frame = NSRect(x: inset - 2, y: y, width: 98, height: 23)
    let left = modes.isHidden ? inset : modes.frame.maxX + 10
    let warningWidth = partial.isHidden ? 0 : partial.intrinsicContentSize.width
    partial.frame = NSRect(
      x: inset + width - warningWidth, y: y + 4, width: warningWidth, height: 16)
    let space = max(0, partial.frame.minX - left - (partial.isHidden ? 0 : 6))
    comparison.frame = NSRect(x: left, y: y + 4, width: space, height: 16)
    let compact = mode == .diff && space < 140
    let label = compact ? shortComparison : fullComparison
    if label != comparison.stringValue { comparison.stringValue = label }
    divider.frame = NSRect(x: 0, y: y + 30, width: bounds.width, height: 0.5)
    edge.frame = NSRect(x: 0, y: 0, width: 0.5, height: bounds.height)
    let top = divider.frame.maxY
    scroll.frame = NSRect(x: 0, y: top, width: bounds.width, height: max(0, bounds.height - top))
    body.fitViewport()
    if !notice.isHidden {
      let size = notice.cell?.cellSize(forBounds: NSRect(x: 0, y: 0, width: width, height: 72))
      let height = ceil(size?.height ?? 18)
      let origin = floor(scroll.frame.midY - (height + (refresh.isHidden ? 0 : 35)) / 2)
      notice.frame = NSRect(x: inset, y: origin, width: width, height: height)
      refresh.frame = NSRect(
        x: floor(bounds.midX) - 36, y: notice.frame.maxY + 10, width: 72, height: 25)
    }
  }

  var position: Position { body.position }

  func show(_ document: WorkspaceFileDocument, at position: Position? = nil) {
    if window?.firstResponder === refresh { focusReading() }
    mode = document.mode
    setOpenEnabled(canOpen)
    modes.isHidden = !document.allowsDiff || mode == .base
    modes.selectedSegment = mode == .diff ? 0 : 1
    previous.isHidden = document.previousPath == nil
    previous.stringValue =
      document.previousPath.map {
        "原路径  " + WorkspaceDirectory.display(String(decoding: $0, as: UTF8.self))
      } ?? ""
    previous.toolTip = previous.stringValue
    partial.isHidden = !document.truncated
    let head = document.head.map { "HEAD \($0.prefix(7))" } ?? "空树"
    shortComparison = document.head == nil ? "空树 → 当前" : "HEAD → 当前"
    fullComparison =
      switch document.mode {
      case .diff: "\(head) → 工作树"
      case .source: "当前工作树"
      case .base: "已删除 · 旧版 \(head)"
      }
    comparison.toolTip = document.head.map { "基准提交 \($0)" } ?? "工作树尚无提交，基准为空树"
    comparison.setAccessibilityHelp(comparison.toolTip)
    let empty = document.mode == .diff ? "没有文本差异" : "空文件"
    display(document, notice: document.lines.isEmpty ? empty : nil, at: position)
  }

  func showLoading() { showIssue("正在读取文件…", canRefresh: false) }

  func showIssue(_ message: String, canRefresh: Bool) {
    if window?.firstResponder === modes || window?.firstResponder === refresh { focusReading() }
    mode = nil
    modes.isHidden = true
    previous.isHidden = true
    previous.stringValue = ""
    previous.toolTip = nil
    fullComparison = "文件预览"
    comparison.toolTip = nil
    comparison.setAccessibilityHelp(nil)
    partial.isHidden = true
    display(nil, notice: message, canRefresh: canRefresh)
  }

  private func display(
    _ document: WorkspaceFileDocument?, notice message: String?, canRefresh: Bool = false,
    at position: Position? = nil
  ) {
    clearFeedback()
    notice.stringValue = message ?? ""
    notice.toolTip = message
    notice.isHidden = message == nil
    refresh.isHidden = !canRefresh
    needsLayout = true
    layoutSubtreeIfNeeded()
    body.display(document, at: position)
    if let message { body.setAccessibilityLabel(message) }
  }

  func setExpanded(_ expanded: Bool) {
    let help = expanded ? "收起预览" : "展开预览"
    let symbol =
      expanded ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right"
    expand.image = NSImage(systemSymbolName: symbol, accessibilityDescription: help)?
      .withSymbolConfiguration(.init(pointSize: 13, weight: .medium))
    expand.toolTip = help
    expand.setAccessibilityLabel(help)
    expand.setAccessibilityHelp(help)
  }

  func setOpenEnabled(_ enabled: Bool) {
    canOpen = enabled
    open.isEnabled = enabled && mode != .base
    open.alphaValue = open.isEnabled ? 1 : 0.5
  }

  func focusReading() { window?.makeFirstResponder(body) }

  func showFeedback(_ message: String) {
    feedbackTask?.cancel()
    path.isHidden = true
    branch.isHidden = true
    feedback.isHidden = false
    feedback.stringValue = message
    feedback.toolTip = message
    if let window {
      NSAccessibility.post(
        element: window, notification: .announcementRequested,
        userInfo: [.announcement: message, .priority: NSAccessibilityPriorityLevel.medium.rawValue])
    }
    feedbackTask = Task { [weak self] in
      try? await Task.sleep(for: MotionTokens.confirmationDwell)
      guard !Task.isCancelled else { return }
      self?.clearFeedback()
    }
  }

  private func clearFeedback() {
    feedbackTask?.cancel()
    feedbackTask = nil
    feedback.isHidden = true
    feedback.stringValue = ""
    feedback.toolTip = nil
    path.isHidden = false
    branch.isHidden = false
  }

  @objc private func closePreview() { onClose?() }
  @objc private func toggleExpansion() { onExpand?() }
  @objc private func copyDocumentPath() { onCopyPath?() }
  @objc private func openExternally() { if open.isEnabled { onOpen?() } }
  @objc private func retry() {
    guard !refresh.isHidden else { return }
    focusReading()
    onRefresh?()
  }
  @objc private func changePreviewMode() {
    guard !modes.isHidden else { return }
    let selected: WorkspaceFileDocument.Mode = modes.selectedSegment == 0 ? .diff : .source
    guard selected != mode else { return }
    focusReading()
    onMode?(selected)
  }
}
