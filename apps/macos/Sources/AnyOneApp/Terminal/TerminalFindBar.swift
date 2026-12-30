import AppKit
import CAnyoneCore

/// The editor floats over the viewport. Opening it never resizes the PTY.
@MainActor
final class TerminalFindBar: NSStackView, NSSearchFieldDelegate {
  let field = WorkspaceSearchField()
  let count = NSTextField(labelWithString: "")
  var onDismiss: () -> Void = {}
  var onPlacement: (Bool) -> Void = { _ in }
  private(set) var atBottom = false
  private var match: (row: Int, column: Int)?

  private weak var terminal: TerminalView?
  private var pending: Task<Void, Never>?
  private var refresh: Task<Void, Never>?
  private var revision: UInt64 = 0
  private var query = TerminalFindQuery()
  private var needle = ""
  private var searching = false
  private var outputPending = false

  var composing: Bool { (field.currentEditor() as? NSTextView)?.hasMarkedText() == true }

  init() {
    super.init(frame: .zero)
    orientation = .horizontal
    alignment = .centerY
    spacing = 4
    edgeInsets = .init(top: 6, left: 10, bottom: 6, right: 8)
    field.placeholderString = "查找当前终端"
    field.setAccessibilityLabel("在当前终端中查找")
    field.delegate = self
    field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    field.setContentHuggingPriority(.defaultLow, for: .horizontal)
    field.maximumNumberOfLines = 1
    field.heightAnchor.constraint(equalToConstant: 30).isActive = true
    count.font = .monospacedDigitSystemFont(ofSize: 11.5, weight: .regular)
    count.textColor = DesignTokens.Text.secondary.native
    count.alignment = .center
    count.lineBreakMode = .byTruncatingMiddle
    count.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    count.widthAnchor.constraint(equalToConstant: 54).isActive = true
    addArrangedSubview(field)
    addArrangedSubview(count)
    for (icon, label, action) in [
      ("chevron.up", "向上查找（↩）", #selector(older)),
      ("chevron.down", "向下查找（⇧↩）", #selector(newer)),
      ("arrow.down.to.line", "回到底部（⌘↓）", #selector(bottom)),
      ("xmark", "结束查找（Esc）", #selector(close)),
    ] {
      let button = HoverIconButton(
        symbol: icon, accessibilityDescription: label, pointSize: 12, weight: .medium,
        target: self, action: action)
      button.toolTip = label
      button.setAccessibilityLabel(label)
      button.widthAnchor.constraint(equalToConstant: 24).isActive = true
      button.heightAnchor.constraint(equalToConstant: 24).isActive = true
      addArrangedSubview(button)
    }
    wantsLayer = true
    layer?.cornerRadius = 12
    layer?.cornerCurve = .continuous
    layer?.borderWidth = 1
    layer?.shadowOpacity = 0.22
    layer?.shadowRadius = 11
    layer?.shadowOffset = CGSize(width: 0, height: -4)
    refreshColors()
    isHidden = true
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    refreshColors()
  }

  private func refreshColors() {
    effectiveAppearance.performAsCurrentDrawingAppearance {
      layer?.backgroundColor = DesignTokens.Surface.elevated.native.cgColor
      layer?.borderColor = DesignTokens.Stroke.control.native.cgColor
    }
  }

  func show(for terminal: TerminalView) {
    let wasHidden = isHidden
    self.terminal = terminal
    terminal.findBar = self
    isHidden = false
    window?.makeFirstResponder(field)
    field.selectText(nil)
    if wasHidden, !MotionTokens.reduceMotion, window?.isVisible == true, let layer {
      let fade = CABasicAnimation(keyPath: "opacity")
      fade.fromValue = 0.0
      fade.toValue = 1.0
      let slide = CABasicAnimation(keyPath: "transform.translation.y")
      slide.fromValue = -4
      slide.toValue = 0
      let group = CAAnimationGroup()
      group.animations = [fade, slide]
      group.duration = MotionTokens.duration(.confirmation)
      group.timingFunction = MotionTokens.timingFunction(.panel)
      group.preferredFrameRateRange = MotionTokens.interactiveFrameRate
      layer.add(group, forKey: "anyone.findbar.show")
    }
  }

  // Geometry comes from the same VT search as the counter. Only the
  // floating control moves: no extra selection, resize, scroll or PTY input.
  private func position() {
    let below: Bool
    if let terminal, let hit = match, hit.row > 0, hit.column > 0 {
      if let cursor = terminal.cursor {
        let metrics = cursor.metrics
        let top = CGFloat(metrics.inset.y + (hit.row - 1) * metrics.height) / cursor.scale
        // Leave one cell for a wide glyph ending at the reported column.
        let right = CGFloat(metrics.inset.x + (hit.column + 1) * metrics.width) / cursor.scale
        let origin = convert(NSPoint.zero, from: terminal)
        below = top < bounds.height + 6 && origin.x + right > 0
      } else {
        below = hit.row <= 4
      }
    } else {
      below = false
    }
    guard atBottom != below else { return }
    atBottom = below
    onPlacement(below)
  }

  @objc private func close() { dismiss(restoreFocus: true) }

  @objc private func bottom() {
    guard !composing, let terminal else { return }
    dismiss(restoreFocus: true)
    terminal.scrollToBottom()
  }

  func dismiss(restoreFocus: Bool) {
    guard !isHidden else { return }
    query.cancel()
    query = TerminalFindQuery()
    outputPending = false
    pending?.cancel()
    pending = nil
    refresh?.cancel()
    refresh = nil
    revision &+= 1
    if let terminal, let input = terminal.inputSession {
      terminal.enqueueInput { _ = input.find("", action: UInt32(ANYONE_FIND_FIRST)) }
    }
    terminal?.findBar = nil
    if restoreFocus, let terminal { window?.makeFirstResponder(terminal) }
    self.terminal = nil
    match = nil
    position()
    needle = ""
    searching = false
    count.stringValue = ""
    count.toolTip = nil
    field.stringValue = ""
    isHidden = true
    onDismiss()
  }

  func controlTextDidChange(_ notification: Notification) {
    query.cancel()
    query = TerminalFindQuery()
    revision &+= 1
    searching = false
    pending?.cancel()
    pending = nil
    guard !isHidden, !composing else { return }
    count.stringValue = ""
    pending = Task { [weak self] in
      do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
      self?.run(UInt32(ANYONE_FIND_FIRST))
    }
  }

  func handle(_ event: NSEvent) -> Bool {
    guard !isHidden, let editor = field.currentEditor(), window?.firstResponder === editor,
      !composing, event.type == .keyDown,
      event.modifierFlags.intersection([.option, .control, .command]).isEmpty
    else { return false }
    switch event.keyCode {
    case 36, 76:
      (window as? WorkspaceWindow)?.holdPopoverKey(event.keyCode)
      if !event.isARepeat {
        if event.modifierFlags.contains(.shift) { newer() } else { older() }
      }
    case 53:
      (window as? WorkspaceWindow)?.holdPopoverKey(event.keyCode)
      close()
    default: return false
    }
    return true
  }

  @objc private func older() { run(UInt32(ANYONE_FIND_OLDER)) }
  @objc private func newer() { run(UInt32(ANYONE_FIND_NEWER)) }

  // No polling. Coalesce bursts of visible output and only update counts.
  func outputChanged() {
    guard !needle.isEmpty else { return }
    outputPending = true
    guard refresh == nil, !searching, pending == nil, !composing else { return }
    refresh = Task { [weak self] in
      do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
      guard let self else { return }
      refresh = nil
      if outputPending && !searching && pending == nil && !composing {
        run(UInt32(ANYONE_FIND_REFRESH))
      }
    }
  }

  private func run(_ requested: UInt32) {
    guard let terminal, let input = terminal.inputSession, !composing else { return }
    pending?.cancel()
    pending = nil
    let text = field.stringValue
    let action = text.utf8.elementsEqual(needle.utf8) ? requested : UInt32(ANYONE_FIND_FIRST)
    needle = text
    revision &+= 1
    let token = revision
    let query = self.query
    outputPending = false
    searching = true
    terminal.enqueueInput { [weak self, weak terminal] in
      let result = input.find(text, action: action, query: query)
      DispatchQueue.main.async {
        guard let self, token == self.revision, let terminal, self.terminal === terminal else {
          return
        }
        self.searching = false
        if self.outputPending { self.outputChanged() }
        let label = result.map { "\($0.index)/\($0.total)" } ?? "—"
        self.count.stringValue = text.isEmpty ? "" : label
        self.count.toolTip = result == nil ? "无法查找" : result?.total == 0 ? "没有匹配结果" : label
        self.count.setAccessibilityLabel(self.count.toolTip)
        self.count.textColor =
          result?.total == 0 ? DesignTokens.Semantic.waiting.native : .secondaryLabelColor
        self.match = result.map { ($0.row, $0.column) }
        self.position()
        if action != UInt32(ANYONE_FIND_REFRESH) { terminal.wake(force: true) }
      }
    }
  }
}
