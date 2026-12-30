import AppKit

/// A transient layer in the owner window. The frame is only the visible
/// panel. Outside clicks normally continue to their original destination.
@MainActor
final class WorkspaceOverlay: NSView {
  weak var trigger: NSView?
  private weak var previous: NSResponder?
  var onClose: () -> Void = {}
  var onReposition: () -> Void = {}
  var onPointer: ((CGPoint) -> Void)?
  var onKey: (NSEvent) -> Bool = { _ in false }
  private var interactive = true
  private let pointer = CAShapeLayer()

  func pointLeft(at y: CGFloat?) {
    guard let y, y >= 15, y <= bounds.height - 15 else {
      pointer.removeFromSuperlayer()
      return
    }
    wantsLayer = true
    clipsToBounds = false
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    let path = CGMutablePath()
    path.move(to: CGPoint(x: 1, y: y - 8))
    path.addLine(to: CGPoint(x: -7, y: y))
    path.addLine(to: CGPoint(x: 1, y: y + 8))
    pointer.path = path
    pointer.lineWidth = 0.75
    if pointer.superlayer == nil { layer?.addSublayer(pointer) }
    refreshPointer()
    CATransaction.commit()
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    refreshPointer()
  }

  private func refreshPointer() {
    effectiveAppearance.performAsCurrentDrawingAppearance {
      pointer.fillColor = DesignTokens.Surface.elevated.native.cgColor
      pointer.strokeColor = DesignTokens.Stroke.hairline.native.cgColor
    }
  }

  override var acceptsFirstResponder: Bool { true }
  override var isFlipped: Bool { true }

  override func keyDown(with event: NSEvent) {
    if onKey(event) { (window as? WorkspaceWindow)?.holdPopoverKey(event.keyCode) }
  }

  /// The layout is specified in points from the upper left, including
  /// when AppKit supplies a non-flipped content view.
  func place(_ rect: CGRect, in root: NSView) {
    frame = CGRect(
      x: root.bounds.minX + rect.minX,
      y: root.isFlipped ? root.bounds.minY + rect.minY : root.bounds.maxY - rect.maxY,
      width: rect.width, height: rect.height)
    layer?.shadowPath = CGPath(
      roundedRect: bounds, cornerWidth: 16, cornerHeight: 16, transform: nil)
  }

  static func rect(_ rect: CGRect, from view: NSView, in root: NSView) -> CGRect {
    let frame = view.convert(rect, to: root)
    return CGRect(
      x: frame.minX - root.bounds.minX,
      y: root.isFlipped ? frame.minY - root.bounds.minY : root.bounds.maxY - frame.maxY,
      width: frame.width, height: frame.height)
  }

  func show(in owner: WorkspaceWindow, content: NSView, focus: Bool = true) {
    guard let root = owner.contentView else { return }
    owner.overlay?.onClose()
    // A SwiftUI click may already have moved focus to a button proxy.
    // Preserve the input owner that was current when the gesture began.
    previous = owner.responderBeforeClick ?? owner.firstResponder
    owner.overlay = self
    wantsLayer = true
    layer?.masksToBounds = false
    layer?.shadowOpacity = 0.31
    layer?.shadowRadius = 21
    layer?.shadowOffset = CGSize(width: 0, height: -10)
    content.frame = bounds
    content.autoresizingMask = [.width, .height]
    addSubview(content)
    root.addSubview(self, positioned: .above, relativeTo: nil)
    if focus { owner.makeFirstResponder(self) }
    let center = NotificationCenter.default
    for name in [
      NSWindow.didResignKeyNotification, NSWindow.willCloseNotification,
      NSWindow.willBeginSheetNotification, NSWindow.didMiniaturizeNotification,
    ] {
      center.addObserver(self, selector: #selector(resigned), name: name, object: owner)
    }
    for name in [
      NSWindow.didResizeNotification, NSWindow.didMoveNotification,
      NSWindow.didChangeScreenNotification,
    ] {
      center.addObserver(self, selector: #selector(reposition), name: name, object: owner)
    }
    MotionTokens.animatePopoverEntry(self, edge: .maxX)
  }

  @objc private func resigned() { onClose() }
  @objc private func reposition() { onReposition() }

  func owns(_ responder: NSResponder?) -> Bool {
    guard let view = responder as? NSView else { return false }
    if view === self || view.isDescendant(of: self) { return true }
    guard let text = view as? NSTextView, text.isFieldEditor else { return false }
    return (text.delegate as? NSView)?.isDescendant(of: self) == true
  }

  func dismiss(animated: Bool = false) {
    guard interactive else { return }
    interactive = false
    NotificationCenter.default.removeObserver(self)
    if let owner = window as? WorkspaceWindow, owner.overlay === self {
      owner.overlay = nil
      if owns(owner.firstResponder) {
        if let prior = previous as? NSView, prior.window === owner,
          !prior.isHiddenOrHasHiddenAncestor
        {
          owner.makeFirstResponder(prior)
        } else {
          owner.makeFirstResponder(nil)
        }
      }
    }
    onClose = {}
    onReposition = {}
    onKey = { _ in false }
    onPointer = nil
    previous = nil
    guard animated, !MotionTokens.reduceMotion, window?.isVisible == true, let layer else {
      removeFromSuperview()
      return
    }
    let fade = CABasicAnimation(keyPath: "opacity")
    fade.fromValue = layer.presentation()?.opacity ?? layer.opacity
    fade.toValue = 0
    fade.duration = MotionTokens.pickerExitDuration
    fade.timingFunction = MotionTokens.timingFunction(.hover)
    layer.opacity = 0
    layer.add(fade, forKey: "anyone.overlay.exit")
    DispatchQueue.main.asyncAfter(deadline: .now() + fade.duration) { [weak self] in
      self?.removeFromSuperview()
    }
  }

  override func hitTest(_ point: NSPoint) -> NSView? { interactive ? super.hitTest(point) : nil }

  /// Return true only when the click toggles the *same* opener. A click
  /// in another project closes this panel and opens that project immediately.
  func outside(_ event: NSEvent) -> Bool {
    guard interactive, !bounds.contains(convert(event.locationInWindow, from: nil)) else {
      return false
    }
    let toggled =
      event.type == .leftMouseDown
      && trigger.map { view in
        view.window === window
          && view.visibleRect.contains(view.convert(event.locationInWindow, from: nil))
      } == true
    onClose()
    return toggled
  }
}
