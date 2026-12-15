import AppKit

@MainActor
final class WorkspaceTerminalPane: ThemePane {
  private let content = TerminalContent()
  private let message = NSTextField(wrappingLabelWithString: "")
  private let close = NSButton(title: "", target: nil, action: nil)
  private let recover = NSButton(title: "恢复", target: nil, action: nil)
  private let banner = NSStackView()
  private var currentNotice: WorkspacePresentation.Banner?

  init() {
    super.init(Theme.surface)

    let icon = NSImageView(
      image: NSImage(systemSymbolName: "info.circle", accessibilityDescription: nil)!)
    icon.contentTintColor = .secondaryLabelColor
    icon.setAccessibilityElement(false)
    message.font = .systemFont(ofSize: 12)
    message.maximumNumberOfLines = 2
    message.lineBreakMode = .byTruncatingTail
    message.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    close.bezelStyle = .rounded
    close.controlSize = .small
    recover.bezelStyle = .rounded
    recover.controlSize = .small
    banner.orientation = .horizontal
    banner.spacing = 8
    banner.alignment = .centerY
    banner.edgeInsets = NSEdgeInsets(top: 4, left: 12, bottom: 4, right: 12)
    banner.wantsLayer = true
    refreshBanner()
    for view in [icon, message, close, recover] { banner.addArrangedSubview(view) }
    banner.isHidden = true

    let stack = NSStackView(views: [banner, content])
    stack.orientation = .vertical
    stack.alignment = .leading
    stack.spacing = 0
    addSubview(stack)
    stack.translatesAutoresizingMaskIntoConstraints = false
    NSLayoutConstraint.activate([
      stack.topAnchor.constraint(equalTo: topAnchor),
      stack.leadingAnchor.constraint(equalTo: leadingAnchor),
      stack.trailingAnchor.constraint(equalTo: trailingAnchor),
      stack.bottomAnchor.constraint(equalTo: bottomAnchor),
      banner.widthAnchor.constraint(equalTo: stack.widthAnchor),
      content.widthAnchor.constraint(equalTo: stack.widthAnchor),
    ])
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    refreshBanner()
  }

  private func refreshBanner() {
    effectiveAppearance.performAsCurrentDrawingAppearance {
      banner.layer?.backgroundColor = Theme.banner.native.cgColor
    }
  }

  func install(_ view: NSView) {
    view.translatesAutoresizingMaskIntoConstraints = false
    if let drawer = content.drawer {
      content.addSubview(view, positioned: .below, relativeTo: drawer)
    } else {
      content.addSubview(view)
    }
    if let terminal = view as? TerminalView {
      content.terminal = terminal
      terminal.onBecomeFirstResponder = { [weak content] in content?.revealCoveredInput() }
    }
    NSLayoutConstraint.activate([
      view.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      view.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      view.topAnchor.constraint(equalTo: content.topAnchor),
      view.bottomAnchor.constraint(equalTo: content.bottomAnchor),
    ])
  }

  func showDrawer(_ drawer: WorkspaceSubcallDrawer?) {
    let opening = content.drawer == nil
    content.drawer?.removeFromSuperview()
    content.drawer = drawer
    if let drawer { content.addSubview(drawer, positioned: .above, relativeTo: nil) }
    content.needsLayout = true
    layoutSubtreeIfNeeded()
    guard opening, let layer = drawer?.layer, window?.isVisible == true,
      !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
    else { return }
    // Only animate the overlay. Leave the terminal surface and PTY size alone.
    let arrival = CABasicAnimation(keyPath: "transform.translation.x")
    arrival.fromValue = 12
    arrival.toValue = 0
    arrival.duration = 0.18
    arrival.timingFunction = CAMediaTimingFunction(name: .easeOut)
    layer.add(arrival, forKey: "subcall.arrival")
  }

  func canShowAutomatically(cursor: CGRect?) -> Bool {
    let remaining = content.bounds.width - content.drawerWidth
    guard remaining >= WorkspaceSubcallDrawer.minimumWidth else { return false }
    return cursor.map { $0.maxX + 8 <= remaining } ?? true
  }

  func setCloseAction(target: AnyObject, action: Selector) {
    close.target = target
    close.action = action
  }

  func setRecoverAction(target: AnyObject, action: Selector) {
    recover.target = target
    recover.action = action
  }

  func show(_ notice: WorkspacePresentation.Banner?) {
    guard currentNotice != notice else { return }
    currentNotice = notice
    message.stringValue = notice?.text ?? ""
    message.toolTip = notice?.text
    close.isHidden = notice?.closeAction == nil
    if let action = notice?.closeAction {
      close.title = action.title
      switch action {
      case .archive: close.toolTip = "移入历史后，按 ⌘Y 可重新打开"
      case .confirm(let running): close.toolTip = "仍有 \(running) 个子调用在运行，关闭前需要确认"
      }
    }
    recover.isHidden = notice?.canRecover != true
    recover.title = notice?.recoveryConfirmation == true ? "仍然恢复" : "恢复"
    banner.isHidden = notice == nil
  }
}

// The split pane lays out before its stack has resized the terminal.
// Position the overlay in the content view, using its current bounds.
private final class TerminalContent: NSView {
  var drawer: WorkspaceSubcallDrawer?
  weak var terminal: TerminalView?

  var drawerWidth: CGFloat {
    // A thin strip of clipped lines isn't useful beside the details.
    let regular = max(WorkspaceSubcallDrawer.minimumWidth, (bounds.width * 0.45).rounded())
    return bounds.width - regular < 180 ? bounds.width : regular
  }

  override func layout() {
    super.layout()
    guard let drawer, !bounds.isEmpty else {
      drawer?.isHidden = true
      terminal?.coveredByDetails = false
      return
    }
    drawer.isHidden = false
    let width = drawerWidth
    drawer.frame = NSRect(
      x: bounds.maxX - width, y: bounds.minY, width: width, height: bounds.height)
    terminal?.coveredByDetails = width == bounds.width
    if window?.firstResponder is TerminalView { revealCoveredInput() }
  }

  func revealCoveredInput() {
    guard let drawer, drawer.frame.width == bounds.width else { return }
    // Layout precedes the focus handoff on open. Recheck both the reader
    // and the responder after it finishes, including during a live resize.
    DispatchQueue.main.async { [weak self, weak drawer] in
      guard let self, let drawer, self.drawer === drawer,
        drawer.frame.width == self.bounds.width,
        let terminal = self.window?.firstResponder as? TerminalView,
        terminal.isDescendant(of: self)
      else { return }
      drawer.onClose?()
    }
  }
}
