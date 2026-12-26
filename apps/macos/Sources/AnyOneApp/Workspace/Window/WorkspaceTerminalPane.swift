import AppKit
import QuartzCore
import SwiftUI

@MainActor
final class WorkspaceTerminalPane: ThemePane {
  private let content = TerminalContent()
  private let stack = NSStackView()
  private var endHost: NSHostingView<AgentEndView>?
  var onEndAction: ((WorkspaceSnapshot.FinishedRun, AgentEnd.Action) -> Void)?
  var agentEnd: AgentEnd? { endHost?.rootView.end }

  var exitMessageVisible: Bool {
    // An exited shell whose screen is no longer retained shows its reason
    // in the banner. Only agent sessions have a dedicated end page.
    let message: NSView = endHost ?? banner
    return message.window != nil && !message.isHiddenOrHasHiddenAncestor
      && !message.visibleRect.isEmpty
  }

  func containsEndControl(_ responder: NSResponder?) -> Bool {
    guard let endHost, let view = responder as? NSView else { return false }
    return view === endHost || view.isDescendant(of: endHost)
  }

  private let message = NSTextField(wrappingLabelWithString: "")
  private let close = NSButton(title: "", target: nil, action: nil)
  private let recover = NSButton(title: "恢复", target: nil, action: nil)
  private let dismiss = NSButton(title: "知道了", target: nil, action: nil)
  private var dismissedReplays: [UInt64: String] = [:]
  private let banner = NSStackView()
  private let bannerLine = ThemePane(DesignTokens.Stroke.hairline)
  private var currentNotice: WorkspacePresentation.Banner?
  private weak var drawerGhost: CALayer?

  init() {
    super.init(DesignTokens.Surface.canvas)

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
    dismiss.controlSize = .small
    dismiss.bezelStyle = .rounded
    dismiss.target = self
    dismiss.action = #selector(dismissReplay)
    banner.orientation = .horizontal
    banner.spacing = 8
    banner.alignment = .centerY
    banner.edgeInsets = NSEdgeInsets(top: 4, left: 12, bottom: 4, right: 12)
    banner.wantsLayer = true
    refreshBanner()
    for view in [icon, message, close, recover, dismiss] { banner.addArrangedSubview(view) }
    bannerLine.translatesAutoresizingMaskIntoConstraints = false
    banner.addSubview(bannerLine)
    NSLayoutConstraint.activate([
      bannerLine.leadingAnchor.constraint(equalTo: banner.leadingAnchor),
      bannerLine.trailingAnchor.constraint(equalTo: banner.trailingAnchor),
      bannerLine.bottomAnchor.constraint(equalTo: banner.bottomAnchor),
      bannerLine.heightAnchor.constraint(equalToConstant: 0.5),
    ])
    banner.isHidden = true

    stack.addArrangedSubview(banner)
    stack.addArrangedSubview(content)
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

  func clearDrawerGhost() {
    drawerGhost?.removeFromSuperlayer()
    drawerGhost = nil
  }

  func install(_ view: NSView) {
    clearDrawerGhost()
    view.translatesAutoresizingMaskIntoConstraints = false
    if let cover = (agentEnd?.showsPage == true ? endHost : nil) ?? content.drawer {
      content.addSubview(view, positioned: .below, relativeTo: cover)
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

  func showEnd(_ end: AgentEnd?) {
    guard agentEnd != end else { return }
    clearDrawerGhost()
    if let host = endHost {
      if host.superview === stack { stack.removeArrangedSubview(host) }
      host.removeFromSuperview()
      endHost = nil
    }
    guard let end else { return }
    let host = NSHostingView(
      rootView: AgentEndView(end: end) { [weak self] action in
        self?.onEndAction?(end.run, action)
      })
    endHost = host
    host.translatesAutoresizingMaskIntoConstraints = false
    if end.showsPage {
      host.sizingOptions = []
      content.addSubview(
        host, positioned: content.drawer == nil ? .above : .below, relativeTo: content.drawer)
      NSLayoutConstraint.activate([
        host.topAnchor.constraint(equalTo: content.topAnchor),
        host.bottomAnchor.constraint(equalTo: content.bottomAnchor),
        host.leadingAnchor.constraint(equalTo: content.leadingAnchor),
        host.trailingAnchor.constraint(equalTo: content.trailingAnchor),
      ])
    } else {
      host.sizingOptions = [.intrinsicContentSize]
      stack.insertArrangedSubview(host, at: 1)
      host.widthAnchor.constraint(equalTo: stack.widthAnchor).isActive = true
      host.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
      host.setContentHuggingPriority(.required, for: .vertical)
    }
  }

  func showDrawer(_ drawer: WorkspaceSubcallDrawer?, animated: Bool = false) {
    drawerGhost?.removeFromSuperlayer()
    drawerGhost = nil
    let outgoing = content.drawer
    let opening = outgoing == nil
    let shouldAnimateExit =
      animated && drawer == nil && outgoing != nil && window?.isVisible == true
      && !MotionTokens.reduceMotion
    let ghost = shouldAnimateExit ? outgoing.flatMap(makeDrawerGhost) : nil

    // Detach the view synchronously so responder/layout invariants and tests
    // observe `drawer.superview == nil` immediately on close.
    outgoing?.removeFromSuperview()
    content.drawer = drawer
    if let drawer { content.addSubview(drawer, positioned: .above, relativeTo: nil) }
    content.needsLayout = true
    layoutSubtreeIfNeeded()

    if let ghost {
      content.wantsLayer = true
      content.layer?.addSublayer(ghost)
      drawerGhost = ghost
      CATransaction.begin()
      CATransaction.setCompletionBlock { [weak ghost] in
        ghost?.removeFromSuperlayer()
      }
      let slide = CABasicAnimation(keyPath: "transform.translation.x")
      slide.fromValue = 0
      slide.toValue = 14
      let fade = CABasicAnimation(keyPath: "opacity")
      fade.fromValue = 1.0
      fade.toValue = 0.0
      let exit = CAAnimationGroup()
      exit.animations = [slide, fade]
      exit.duration = MotionTokens.panelExitDuration
      exit.timingFunction = MotionTokens.timingFunction(.hover)
      exit.preferredFrameRateRange = MotionTokens.interactiveFrameRate
      exit.fillMode = .forwards
      exit.isRemovedOnCompletion = false
      ghost.add(exit, forKey: "subcall.exit")
      CATransaction.commit()
      return
    }

    guard animated, opening, let layer = drawer?.layer, window?.isVisible == true,
      !MotionTokens.reduceMotion
    else { return }
    // Only animate the overlay. Leave the terminal surface and PTY size alone.
    let slide = CABasicAnimation(keyPath: "transform.translation.x")
    slide.fromValue = 16
    slide.toValue = 0
    let fade = CABasicAnimation(keyPath: "opacity")
    fade.fromValue = 0.0
    fade.toValue = 1.0
    let arrival = CAAnimationGroup()
    arrival.animations = [slide, fade]
    arrival.duration = MotionTokens.duration(.panel)
    arrival.timingFunction = MotionTokens.timingFunction(.panel)
    arrival.preferredFrameRateRange = MotionTokens.interactiveFrameRate
    layer.add(arrival, forKey: "subcall.arrival")
  }

  private func makeDrawerGhost(_ view: NSView) -> CALayer? {
    guard !view.isHidden, view.bounds.width > 0, view.bounds.height > 0,
      let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds)
    else { return nil }
    view.cacheDisplay(in: view.bounds, to: rep)
    guard let image = rep.cgImage else { return nil }
    let ghost = CALayer()
    ghost.frame = view.frame
    ghost.contents = image
    ghost.contentsScale = window?.backingScaleFactor ?? 2
    return ghost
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

  @objc private func dismissReplay() {
    guard let notice = currentNotice, let id = notice.replayCoreID else { return }
    dismissedReplays[id] = notice.text
    show(nil)
  }

  func retainReplayDismissals(in sessions: [WorkspaceSnapshot.Session]) {
    guard !dismissedReplays.isEmpty else { return }
    dismissedReplays = dismissedReplays.filter { id, _ in sessions.contains { $0.coreID == id } }
  }

  func show(_ bannerNotice: WorkspacePresentation.Banner?) {
    var notice = bannerNotice
    if let id = notice?.replayCoreID, dismissedReplays[id] == notice?.text { notice = nil }
    guard currentNotice != notice else { return }
    currentNotice = notice
    message.stringValue = notice?.text ?? ""
    message.toolTip = notice?.text
    close.isHidden = notice?.closeAction == nil
    if let action = notice?.closeAction {
      close.title = action.title
      switch action {
      case .archive: close.toolTip = "移入历史后，按 ⌘Y 可重新打开"
      case .confirm(0): close.toolTip = "仍有后台任务，关闭前需要确认"
      case .confirm(let running): close.toolTip = "仍有 \(running) 个子调用在运行，关闭前需要确认"
      }
    }
    recover.isHidden = notice?.recovery == nil
    dismiss.isHidden = notice?.replayCoreID == nil
    recover.title = notice?.recovery?.rawValue ?? ""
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
      if let autoClose = drawer.onAutoClose {
        autoClose()
      } else {
        drawer.onClose?()
      }
    }
  }
}
