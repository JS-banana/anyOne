import AppKit
import CAnyoneCore

struct TerminalMouseMode: Equatable, Sendable {
  var reporting = false
  var motion = false

  var cursorStyle: TerminalPointerStyle { reporting ? .arrow : .iBeam }
}

enum TerminalPointerStyle {
  case arrow, iBeam

  @MainActor var cursor: NSCursor { self == .arrow ? .arrow : .iBeam }
}

struct TerminalPointerGeometry {
  let bounds: CGRect
  let flipped: Bool
  let metrics: CellMetrics
  let scale: CGFloat

  func position(_ point: CGPoint) -> (x: Double, y: Double) {
    let y = flipped ? point.y - bounds.minY : bounds.maxY - point.y
    return (
      Double((point.x - bounds.minX) * scale) - Double(metrics.inset.x),
      Double(y * scale) - Double(metrics.inset.y)
    )
  }

  func mouse(
    at point: CGPoint, action: UInt32, button: UInt32, flags: NSEvent.ModifierFlags,
    clickCount: Int
  ) -> AnyoneMouseEvent {
    let p = position(point)
    return AnyoneMouseEvent(
      action: action, button: button, x_px: p.x, y_px: p.y,
      modifiers: TerminalKey.encodeModifiers(flags),
      click_count: UInt8(min(3, max(action == UInt32(ANYONE_MOUSE_PRESS) ? 1 : 0, clickCount))))
  }

  func wheel(
    at point: CGPoint, deltaY: CGFloat, precise: Bool, flags: NSEvent.ModifierFlags
  ) -> TerminalWheel {
    let p = position(point)
    let lines = precise ? deltaY * scale / CGFloat(metrics.height) : deltaY
    return TerminalWheel(
      lines: Double(lines), x: p.x, y: p.y, modifiers: TerminalKey.encodeModifiers(flags))
  }
}

struct TerminalWheel {
  let lines: Double
  let x: Double
  let y: Double
  let modifiers: UInt16
}

extension TerminalView {
  private var pointerGeometry: TerminalPointerGeometry? {
    guard let cursor else { return nil }
    return TerminalPointerGeometry(
      bounds: bounds, flipped: isFlipped, metrics: cursor.metrics, scale: cursor.scale)
  }

  func setMouseMode(_ mode: TerminalMouseMode) {
    guard mouseMode != mode else { return }
    mouseMode = mode
    refreshMotionTracking()
    window?.invalidateCursorRects(for: self)
  }

  private func refreshMotionTracking() {
    if mouseMode.motion && window != nil {
      guard motionTracking == nil else { return }
      let area = NSTrackingArea(
        rect: .zero, options: [.mouseMoved, .activeInKeyWindow, .inVisibleRect],
        owner: self, userInfo: nil)
      motionTracking = area
      addTrackingArea(area)
    } else if let motionTracking {
      removeTrackingArea(motionTracking)
      self.motionTracking = nil
    }
  }

  override func updateTrackingAreas() {
    super.updateTrackingAreas()
    refreshMotionTracking()
  }

  override func resetCursorRects() {
    super.resetCursorRects()
    addCursorRect(visibleRect, cursor: mouseMode.cursorStyle.cursor)
  }

  private func reportMouse(_ event: NSEvent, action: UInt32, button: UInt32) {
    if action == UInt32(ANYONE_MOUSE_PRESS) { window?.makeFirstResponder(self) }
    guard let geometry = pointerGeometry, let inputSession else { return }
    let point = convert(event.locationInWindow, from: nil)
    let mouse = geometry.mouse(
      at: point, action: action, button: button, flags: event.modifierFlags,
      clickCount: action == UInt32(ANYONE_MOUSE_PRESS) ? event.clickCount : 0)
    inputSession.mouse(mouse)
  }

  override func mouseDown(with event: NSEvent) {
    reportMouse(event, action: UInt32(ANYONE_MOUSE_PRESS), button: UInt32(ANYONE_MOUSE_LEFT))
  }

  override func mouseDragged(with event: NSEvent) {
    reportMouse(event, action: UInt32(ANYONE_MOUSE_MOTION), button: UInt32(ANYONE_MOUSE_LEFT))
  }

  override func mouseUp(with event: NSEvent) {
    reportMouse(event, action: UInt32(ANYONE_MOUSE_RELEASE), button: UInt32(ANYONE_MOUSE_LEFT))
  }

  override func rightMouseDown(with event: NSEvent) {
    reportMouse(event, action: UInt32(ANYONE_MOUSE_PRESS), button: UInt32(ANYONE_MOUSE_RIGHT))
  }

  override func rightMouseDragged(with event: NSEvent) {
    reportMouse(event, action: UInt32(ANYONE_MOUSE_MOTION), button: UInt32(ANYONE_MOUSE_RIGHT))
  }

  override func rightMouseUp(with event: NSEvent) {
    reportMouse(event, action: UInt32(ANYONE_MOUSE_RELEASE), button: UInt32(ANYONE_MOUSE_RIGHT))
  }

  override func otherMouseDown(with event: NSEvent) {
    guard event.buttonNumber == 2 else { return }
    reportMouse(event, action: UInt32(ANYONE_MOUSE_PRESS), button: UInt32(ANYONE_MOUSE_MIDDLE))
  }

  override func otherMouseDragged(with event: NSEvent) {
    guard event.buttonNumber == 2 else { return }
    reportMouse(event, action: UInt32(ANYONE_MOUSE_MOTION), button: UInt32(ANYONE_MOUSE_MIDDLE))
  }

  override func otherMouseUp(with event: NSEvent) {
    guard event.buttonNumber == 2 else { return }
    reportMouse(event, action: UInt32(ANYONE_MOUSE_RELEASE), button: UInt32(ANYONE_MOUSE_MIDDLE))
  }

  override func mouseMoved(with event: NSEvent) {
    guard mouseMode.motion else { return }
    reportMouse(event, action: UInt32(ANYONE_MOUSE_MOTION), button: UInt32(ANYONE_MOUSE_NONE))
  }

  override func scrollWheel(with event: NSEvent) {
    guard let geometry = pointerGeometry, let inputSession, event.scrollingDeltaY != 0 else {
      return
    }
    // Do not filter by phase: momentum scrolls exactly like direct input.
    inputSession.scroll(
      geometry.wheel(
        at: convert(event.locationInWindow, from: nil), deltaY: event.scrollingDeltaY,
        precise: event.hasPreciseScrollingDeltas, flags: event.modifierFlags))
  }
}
