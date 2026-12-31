import AppKit

private class ExcerptSurface: ThemePane {
  override var isFlipped: Bool { true }
}

/// Each selectable paragraph has its own storage. Never put private text
/// in the window's shared field editor or retain it in the undo manager.
private final class ExcerptText: NSTextView {
  var canCopy: () -> Bool = { false }
  override func copy(_ sender: Any?) {
    guard canCopy() else { return }
    super.copy(sender)
  }
}

/// One open panel owns one request. Neither the title bar nor a hidden
/// document view retains the turns after dismissal.
@MainActor
final class WorkspaceExcerptPanel: NSObject, WorkspacePanel {
  typealias Run = WorkspaceSidebarContent.Run
  private struct Row {
    let text: ExcerptText
    let copy: HoverIconButton
    let note: NSTextField
  }

  let run: Run
  let host = WorkspaceOverlay()
  let tabs: NSView = ExcerptSurface(DesignTokens.Surface.elevated)
  private let content = ExcerptSurface(
    DesignTokens.Surface.elevated,
    border: DesignTokens.Stroke.hairline, borderWidth: 1)
  private let header = NSTextField(labelWithString: "")
  private let subtitle = NSTextField(labelWithString: "")
  private let dismissButton = HoverIconButton(symbol: "xmark", accessibilityDescription: "关闭最近消息")
  private let recent = NSButton(title: "最近消息", target: nil, action: nil)
  private let prompts = NSButton(title: "提示词", target: nil, action: nil)
  private let underline = ThemePane(DesignTokens.Text.accent)
  private let scroll = NSScrollView()
  private let document = ExcerptSurface(DesignTokens.Surface.elevated)
  private let agent: String
  private weak var owner: WorkspaceWindow?
  private weak var workspace: WorkspaceRuntime?
  private var request: UInt64?
  private var delivery: WorkspaceExcerpt?
  private var closed = false
  private var rows = [Row]()
  private var reset: Task<Void, Never>?
  private weak var acknowledged: NSButton?
  private(set) var promptsOnly = false
  var onDismiss: () -> Void = {}
  var write: (String) -> Bool = { text in
    let board = NSPasteboard.general
    board.prepareForNewContents(with: .currentHostOnly)
    return board.setString(text, forType: .string)
  }

  init(session: WorkspaceSnapshot.Session, project: String) {
    run = Run(session)
    agent = session.agentKind
    super.init()
    content.layer?.cornerRadius = 15
    content.layer?.masksToBounds = true
    content.setAccessibilityLabel("当前会话的最近摘录")
    let tile = ThemePane(DesignTokens.Fill.chip)
    tile.layer?.cornerRadius = 8
    tile.frame = NSRect(x: 18, y: 19, width: 29, height: 29)
    let icon = agentIcon(size: 17)
    icon.frame.origin = NSPoint(x: 6, y: 6)
    tile.addSubview(icon)
    header.stringValue = WorkspacePresentation.title(session)
    header.font = .systemFont(ofSize: 13.5, weight: .semibold)
    header.textColor = DesignTokens.Text.primary.native
    header.lineBreakMode = .byTruncatingTail
    header.toolTip = header.stringValue
    subtitle.stringValue = project + "　·　" + AgentAppearance.name(agent)
    subtitle.font = .systemFont(ofSize: 11.5)
    subtitle.textColor = DesignTokens.Text.secondary.native
    subtitle.lineBreakMode = .byTruncatingMiddle
    subtitle.toolTip = subtitle.stringValue
    dismissButton.target = self
    dismissButton.action = #selector(close)
    dismissButton.toolTip = "关闭最近消息（Esc）"
    dismissButton.setAccessibilityLabel("关闭最近消息")
    scroll.drawsBackground = false
    scroll.hasVerticalScroller = true
    scroll.autohidesScrollers = true
    scroll.documentView = document
    scroll.setAccessibilityLabel("会话摘录")
    for view in [tile, header, subtitle, dismissButton, tabs, scroll] as [NSView] {
      content.addSubview(view)
    }
    let divider = ThemePane(DesignTokens.Stroke.hairline)
    divider.frame = NSRect(x: 0, y: 34, width: 0, height: 1)
    divider.autoresizingMask = [.width]
    tabs.addSubview(divider)
    for button in [recent, prompts] {
      button.isBordered = false
      button.target = self
      button.action = #selector(changeTab(_:))
      button.setAccessibilityLabel(button.title)
      tabs.addSubview(button)
    }
    recent.frame = NSRect(x: 19, y: 0, width: 52, height: 34)
    prompts.frame = NSRect(x: 90, y: 0, width: 40, height: 34)
    tabs.addSubview(underline)
    host.onClose = { [weak self] in self?.close() }
    host.onKey = { [weak self] in self?.handle($0) == true }
    host.onReposition = { [weak self] in self?.position() }
  }

  func show(in window: WorkspaceWindow, trigger: NSView?) {
    guard !closed, window.contentView != nil else {
      close()
      return
    }
    owner = window
    host.trigger = trigger
    refresh()
    host.show(in: window, content: content)
  }

  func read(_ session: WorkspaceSnapshot.Session, from workspace: WorkspaceRuntime) {
    guard !closed, request == nil, Run(session) == run else { return }
    self.workspace = workspace
    request = workspace.readExcerpt(for: session) { [weak self] body in self?.receive(body) }
    if request == nil { receive(.unavailable) }
  }

  func receive(_ body: WorkspaceExcerpt) {
    guard !closed else { return }
    delivery = body
    refresh()
  }

  @objc func close() {
    guard !closed else { return }
    closed = true
    if let request { workspace?.withdrawExcerpt(request) }
    request = nil
    delivery = nil
    clear()
    host.dismiss()
    owner = nil
    onDismiss()
  }

  private func agentIcon(size: CGFloat) -> NSImageView {
    let icon = NSImageView(frame: .init(x: 0, y: 0, width: size, height: size))
    icon.image = AgentAppearance.menuImage(agent)
    icon.imageScaling = .scaleProportionallyUpOrDown
    icon.setAccessibilityElement(false)
    return icon
  }

  private func clear() {
    reset?.cancel()
    reset = nil
    acknowledged = nil
    if let owner, host.owns(owner.firstResponder), owner.firstResponder !== host {
      owner.makeFirstResponder(host)
    }
    for view in document.subviews {
      if let paragraph = view as? ExcerptText {
        paragraph.canCopy = { false }
        paragraph.string = ""
      }
      (view as? NSTextField)?.stringValue = ""
      if let button = view as? NSButton {
        button.isEnabled = false
        button.action = nil
        button.target = nil
      }
      view.removeFromSuperview()
    }
    rows.removeAll()
  }

  private func position() {
    guard let root = owner?.contentView else { return }
    let height = 96 + min(395, floor(root.bounds.height / 2), document.bounds.height)
    host.place(CGRect(x: root.bounds.width - 388, y: 50, width: 375, height: height), in: root)
    content.frame = host.bounds
    header.frame = NSRect(x: 55, y: 14, width: 272, height: 20)
    subtitle.frame = NSRect(x: 55, y: 35, width: 272, height: 17)
    dismissButton.frame = NSRect(x: 333, y: 19, width: 28, height: 28)
    tabs.frame = NSRect(x: 0, y: 61, width: 375, height: 35)
    scroll.frame = NSRect(x: 0, y: 96, width: 375, height: height - 96)
  }

  private func refresh() {
    clear()
    for button in [recent, prompts] {
      let selected = (button === prompts) == promptsOnly
      button.font = .systemFont(ofSize: 12.5, weight: selected ? .semibold : .regular)
      button.contentTintColor =
        selected ? DesignTokens.Text.primary.native : DesignTokens.Text.secondary.native
      button.setAccessibilityValue(selected ? "已选择" : "未选择")
    }
    let current = promptsOnly ? prompts : recent
    underline.frame = NSRect(x: current.frame.minX, y: 33, width: current.frame.width, height: 2)
    var y: CGFloat = 1
    switch delivery {
    case .ready(let turns) where !turns.isEmpty:
      for turn in turns {
        if !rows.isEmpty {
          let separator = ThemePane(DesignTokens.Stroke.hairline)
          separator.frame = .init(x: 18, y: y, width: 339, height: 1)
          document.addSubview(separator)
          y += 1
        }
        y = add(turn, at: y)
      }
      y += 4
    default:
      let message: String
      switch delivery {
      case nil: message = "正在读取当前会话…"
      case .ready: message = "暂无可回看的消息"
      case .missing: message = "原转录已移动或删除"
      case .denied: message = "没有读取权限，请恢复权限后重试"
      case .changed: message = "转录或访问权限已变化，请重新打开"
      case .invalid: message = "无法核实原转录的来源或格式"
      case .tooLong: message = "内容过长，无法完整读取"
      case .unavailable: message = "暂时无法读取当前会话"
      }
      y = 139
      let empty = label(message, size: 13)
      empty.alignment = .center
      empty.frame = .init(x: 16, y: 58, width: 343, height: 22)
    }
    document.frame = NSRect(x: 0, y: 0, width: 375, height: y)
    position()
    scroll.contentView.scroll(to: .zero)
    scroll.reflectScrolledClipView(scroll.contentView)
  }

  private func label(_ value: String, size: CGFloat, weight: NSFont.Weight = .regular)
    -> NSTextField
  {
    let label = NSTextField(labelWithString: value)
    label.font = .systemFont(ofSize: size, weight: weight)
    label.textColor = DesignTokens.Text.secondary.native
    document.addSubview(label)
    return label
  }

  private func paragraph(_ value: String, question: Bool, at y: CGFloat) -> ExcerptText {
    let style = NSMutableParagraphStyle()
    style.minimumLineHeight = 21
    style.lineBreakMode = .byWordWrapping
    let body = NSAttributedString(
      string: value,
      attributes: [
        .font: NSFont.systemFont(ofSize: question ? 13 : 12.5),
        .foregroundColor: question
          ? DesignTokens.Text.primary.native : DesignTokens.Text.secondary.native,
        .paragraphStyle: style,
      ])
    let box = body.boundingRect(
      with: .init(width: 339, height: CGFloat.greatestFiniteMagnitude),
      options: [.usesLineFragmentOrigin, .usesFontLeading])
    let text = ExcerptText(
      frame: NSRect(x: 18, y: y, width: 339, height: max(21, ceil(box.height))))
    text.drawsBackground = false
    text.isSelectable = true
    text.isEditable = false
    text.isRichText = false
    text.allowsUndo = false
    text.isVerticallyResizable = false
    text.textContainerInset = .zero
    text.textContainer?.lineFragmentPadding = 0
    text.textStorage?.setAttributedString(body)
    text.canCopy = { [weak self] in self?.permitted == true }
    document.addSubview(text)
    return text
  }

  private func add(_ turn: WorkspaceExcerpt.Turn, at origin: CGFloat) -> CGFloat {
    var y = origin + 10
    if !promptsOnly {
      let author = label("你", size: 12, weight: .semibold)
      author.textColor = DesignTokens.Text.accent.native
      author.frame = NSRect(x: 16, y: y + 5, width: 20, height: 17)
    }
    let time = label(turn.date.map(WorkspacePresentation.localTime) ?? "", size: 11.5)
    time.frame = NSRect(x: promptsOnly ? 16 : 39, y: y + 5, width: 70, height: 17)
    let note = label("", size: 11.5, weight: .medium)
    note.frame = .init(x: 108, y: y + 5, width: 215, height: 17)
    note.alignment = .right
    let button = HoverIconButton(
      symbol: "doc.on.doc", accessibilityDescription: "复制这条提示词",
      pointSize: 13, target: self, action: #selector(copyPrompt(_:)))
    button.frame = .init(x: 331, y: y, width: 26, height: 26)
    button.setAccessibilityLabel("复制这条提示词")
    button.toolTip = "复制这条提示词"
    document.addSubview(button)
    let text = paragraph(turn.prompt, question: true, at: y + 28)
    rows.append(Row(text: text, copy: button, note: note))
    y = text.frame.maxY
    if let reply = turn.reply, !promptsOnly {
      y += 13
      let icon = agentIcon(size: 13)
      icon.frame.origin = NSPoint(x: 18, y: y + 2)
      document.addSubview(icon)
      let tool = label(AgentAppearance.name(agent), size: 11.5, weight: .semibold)
      tool.frame = .init(x: 35, y: y, width: 310, height: 17)
      y = paragraph(reply, question: false, at: y + 21).frame.maxY
    }
    return y + 15
  }

  private var permitted: Bool {
    guard !closed, let owner, owner.overlay === host, owner.isKeyWindow else { return false }
    if let request { return workspace?.excerptIsCurrent(request) == true }
    return workspace == nil
  }

  @objc private func copyPrompt(_ sender: NSButton) {
    guard permitted, let row = rows.first(where: { $0.copy === sender }) else { return }
    resetNotice()
    let copied = write(row.text.string)
    guard permitted, rows.contains(where: { $0.copy === sender }) else { return }
    acknowledged = sender
    if copied {
      sender.image = NSImage(systemSymbolName: "checkmark", accessibilityDescription: "已复制")
      sender.contentTintColor = DesignTokens.Semantic.success.native
      sender.setAccessibilityLabel("已复制")
      row.note.textColor = DesignTokens.Semantic.success.native
      row.note.stringValue = "已复制"
      reset = Task { [weak self, weak sender] in
        do { try await Task.sleep(for: .milliseconds(1200)) } catch { return }
        guard let self, self.acknowledged === sender else { return }
        self.resetNotice()
      }
    } else {
      let focused = owner?.makeFirstResponder(row.text) == true
      if focused { row.text.selectAll(nil) }
      let selected = focused && row.text.selectedRange().length == row.text.string.utf16.count
      row.note.stringValue = selected ? "已选中，按 ⌘C 复制" : "复制失败，请选中原文复制"
      row.note.textColor = DesignTokens.Semantic.waiting.native
    }
  }

  private func resetNotice() {
    reset?.cancel()
    reset = nil
    guard let button = acknowledged else { return }
    button.image = NSImage(systemSymbolName: "doc.on.doc", accessibilityDescription: "复制这条提示词")
    button.contentTintColor = DesignTokens.Text.secondary.native
    button.setAccessibilityLabel("复制这条提示词")
    rows.first(where: { $0.copy === button })?.note.stringValue = ""
    acknowledged = nil
  }

  @objc private func changeTab(_ sender: NSButton) {
    selectPrompts(sender === prompts)
  }

  func selectPrompts(_ value: Bool) {
    guard !closed, promptsOnly != value else { return }
    if case .ready = delivery, request != nil, !permitted {
      receive(.changed)
      return
    }
    promptsOnly = value
    refresh()
    if !MotionTokens.reduceMotion && owner?.isVisible == true {
      let fade = CABasicAnimation(keyPath: "opacity")
      fade.fromValue = 0.55
      fade.toValue = 1
      fade.duration = 0.115
      fade.timingFunction = MotionTokens.timingFunction(.hover)
      document.layer?.add(fade, forKey: "anyone.excerpt.tab")
    }
  }

  func handle(_ event: NSEvent) -> Bool {
    guard !closed, let owner, event.type == .keyDown,
      event.modifierFlags.intersection([.command, .control, .option]).isEmpty,
      event.keyCode == 48 || !event.modifierFlags.contains(.shift)
    else { return false }
    switch event.keyCode {
    case 53: close()
    case 123, 124:
      selectPrompts(event.keyCode == 124)
    case 48:
      let buttons: [NSButton] = [dismissButton, recent, prompts] + rows.map(\.copy)
      let step = event.modifierFlags.contains(.shift) ? -1 : 1
      let current =
        buttons.firstIndex(where: { $0 === owner.firstResponder }) ?? (step > 0 ? -1 : 0)
      let button = buttons[(current + step + buttons.count) % buttons.count]
      button.scrollToVisible(button.bounds)
      owner.makeFirstResponder(button)
    case 36, 76, 49:
      if !event.isARepeat, let button = owner.firstResponder as? NSButton, host.owns(button) {
        if button.isEnabled { button.sendAction(button.action, to: button.target) }
      }
    case 125, 126, 116, 121:
      let direction: CGFloat = event.keyCode == 125 || event.keyCode == 121 ? 1 : -1
      let distance: CGFloat =
        event.keyCode == 125 || event.keyCode == 126 ? 42 : scroll.bounds.height * 0.85
      let limit = max(0, document.bounds.height - scroll.bounds.height)
      scroll.contentView.scroll(
        to: .init(
          x: 0, y: min(max(0, scroll.contentView.bounds.minY + direction * distance), limit)))
      scroll.reflectScrolledClipView(scroll.contentView)
    default: return false
    }
    return true
  }
}
