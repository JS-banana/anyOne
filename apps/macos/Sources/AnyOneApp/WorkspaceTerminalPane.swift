import AppKit

@MainActor
final class WorkspaceTerminalPane: NSView {
  private let content = NSView()
  private let message = NSTextField(wrappingLabelWithString: "")
  private let close = NSButton(title: "移入历史", target: nil, action: nil)
  private let recover = NSButton(title: "恢复", target: nil, action: nil)
  private let banner = NSStackView()
  private var currentNotice: WorkspacePresentation.Banner?
  private var drawer: WorkspaceSubcallDrawer?

  init() {
    super.init(frame: .zero)
    wantsLayer = true
    layer?.backgroundColor = NSColor(srgbRed: 0.09, green: 0.10, blue: 0.13, alpha: 1).cgColor

    let icon = NSImageView(
      image: NSImage(systemSymbolName: "info.circle", accessibilityDescription: nil)!)
    icon.contentTintColor = .secondaryLabelColor
    icon.setAccessibilityElement(false)
    message.font = .systemFont(ofSize: 12)
    message.maximumNumberOfLines = 2
    message.lineBreakMode = .byTruncatingTail
    message.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
    close.bezelStyle = .rounded
    close.toolTip = "移入历史后，按 ⌘Y 可重新打开"
    close.controlSize = .small
    recover.bezelStyle = .rounded
    recover.controlSize = .small
    banner.orientation = .horizontal
    banner.spacing = 8
    banner.alignment = .centerY
    banner.edgeInsets = NSEdgeInsets(top: 4, left: 12, bottom: 4, right: 12)
    banner.wantsLayer = true
    banner.layer?.backgroundColor =
      NSColor(srgbRed: 0.15, green: 0.17, blue: 0.22, alpha: 1).cgColor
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

  func install(_ view: NSView) {
    view.translatesAutoresizingMaskIntoConstraints = false
    content.addSubview(view)
    NSLayoutConstraint.activate([
      view.leadingAnchor.constraint(equalTo: content.leadingAnchor),
      view.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      view.topAnchor.constraint(equalTo: content.topAnchor),
      view.bottomAnchor.constraint(equalTo: content.bottomAnchor),
    ])
  }

  func showDrawer(_ drawer: WorkspaceSubcallDrawer?) {
    self.drawer?.removeFromSuperview()
    self.drawer = drawer
    if let drawer { addSubview(drawer, positioned: .above, relativeTo: nil) }
    needsLayout = true
    layoutSubtreeIfNeeded()
  }

  override func layout() {
    super.layout()
    guard let drawer else { return }
    // The drawer is outside the stack that sizes the terminal and its banner.
    let area = convert(content.bounds, from: content)
    drawer.isHidden = area.isEmpty
    guard !area.isEmpty else { return }
    let width = min(
      area.width, max(WorkspaceSubcallDrawer.minimumWidth, (area.width * 0.45).rounded()))
    drawer.frame = NSRect(x: area.maxX - width, y: area.minY, width: width, height: area.height)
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
    close.isHidden = notice?.canClose != true
    recover.isHidden = notice?.canRecover != true
    recover.title = notice?.recoveryConfirmation == true ? "仍然恢复" : "恢复"
    banner.isHidden = notice == nil
    if drawer != nil { needsLayout = true }
  }
}
