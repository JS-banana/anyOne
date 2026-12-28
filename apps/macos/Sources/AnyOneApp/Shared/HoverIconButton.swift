import AppKit
import QuartzCore

/// Borderless AppKit icon button whose hover plate, press fill, and symbol
/// weight match SwiftUI's `SidebarRowStyle` with strict 0 FPS idle cost.
@MainActor
final class HoverIconButton: NSButton {
  private var trackingArea: NSTrackingArea?
  private var hovering = false

  convenience init(
    symbol: String, accessibilityDescription: String,
    pointSize: CGFloat = 13, weight: NSFont.Weight = .medium,
    target: AnyObject? = nil, action: Selector? = nil
  ) {
    self.init(frame: .zero)
    let config = NSImage.SymbolConfiguration(pointSize: pointSize, weight: weight)
    image = NSImage(systemSymbolName: symbol, accessibilityDescription: accessibilityDescription)?
      .withSymbolConfiguration(config)
    self.target = target
    self.action = action
    isBordered = false
    bezelStyle = .regularSquare
    imagePosition = .imageOnly
    wantsLayer = true
    layer?.cornerRadius = DesignTokens.Radius.compact
    layer?.cornerCurve = .continuous
    updateVisualState(animated: false)
  }

  override var isHighlighted: Bool {
    didSet {
      if oldValue != isHighlighted { updateVisualState(animated: true) }
    }
  }

  override var isEnabled: Bool {
    didSet {
      if oldValue != isEnabled {
        if !isEnabled { hovering = false }
        updateVisualState(animated: false)
      }
    }
  }

  override func updateTrackingAreas() {
    super.updateTrackingAreas()
    if let trackingArea { removeTrackingArea(trackingArea) }
    let area = NSTrackingArea(
      rect: bounds, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
      owner: self, userInfo: nil)
    addTrackingArea(area)
    trackingArea = area
  }

  override func mouseEntered(with event: NSEvent) {
    super.mouseEntered(with: event)
    guard isEnabled else { return }
    hovering = true
    updateVisualState(animated: true)
  }

  override func mouseExited(with event: NSEvent) {
    super.mouseExited(with: event)
    hovering = false
    updateVisualState(animated: true)
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    updateVisualState(animated: false)
  }

  private func updateVisualState(animated: Bool) {
    let active = isEnabled && (hovering || isHighlighted)
    effectiveAppearance.performAsCurrentDrawingAppearance {
      contentTintColor =
        isEnabled
        ? (active ? DesignTokens.Text.primary.native : DesignTokens.Text.secondary.native)
        : DesignTokens.Text.tertiary.native
      let fill: CGColor =
        !isEnabled
        ? NSColor.clear.cgColor
        : isHighlighted
          ? DesignTokens.Fill.rowPressed.native.cgColor
          : hovering ? DesignTokens.Fill.rowHover.native.cgColor : NSColor.clear.cgColor
      CATransaction.begin()
      CATransaction.setDisableActions(!animated || MotionTokens.reduceMotion)
      CATransaction.setAnimationDuration(
        isHighlighted ? MotionTokens.duration(.press) : MotionTokens.duration(.hover))
      CATransaction.setAnimationTimingFunction(
        MotionTokens.timingFunction(isHighlighted ? .press : .hover))
      layer?.backgroundColor = fill
      CATransaction.commit()
    }
  }
}
