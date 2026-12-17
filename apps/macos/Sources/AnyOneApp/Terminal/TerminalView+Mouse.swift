import AppKit
import CAnyoneCore
import os

struct TerminalMouseMode: Equatable, Sendable {
  var reporting = false
  var motion = false

  func cursorStyle(shiftHeld: Bool) -> TerminalPointerStyle {
    reporting && !shiftHeld ? .arrow : .iBeam
  }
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
    let limit = Double(ANYONE_SCROLL_LINE_LIMIT)
    return TerminalWheel(
      lines: min(limit, max(-limit, Double(lines))), x: p.x, y: p.y,
      modifiers: TerminalKey.encodeModifiers(flags))
  }
}

struct TerminalWheel: Sendable {
  let lines: Double
  let x: Double
  let y: Double
  let modifiers: UInt16
}

// Only allocated if a button press must wait behind copy/paste. Keep the
// latest dependent drag in place instead of queuing high-frequency closures.
final class QueuedMousePress: Sendable {
  private struct State {
    var waiting = true
    var drag: AnyoneMouseEvent?
  }
  private let state = OSAllocatedUnfairLock(initialState: State())

  func bufferDrag(_ event: AnyoneMouseEvent) -> Bool {
    state.withLock {
      guard $0.waiting else { return false }
      $0.drag = event
      return true
    }
  }

  func submit(_ press: AnyoneMouseEvent, to input: TerminalInputSession) {
    state.withLock {
      input.mouse(press)
      if let drag = $0.drag { input.mouse(drag) }
      $0 = State(waiting: false)
    }
  }
}

extension TerminalView {
  private var pointerGeometry: TerminalPointerGeometry? {
    guard let cursor else { return nil }
    return TerminalPointerGeometry(
      bounds: bounds, flipped: isFlipped, metrics: cursor.metrics, scale: cursor.scale)
  }

  var pointerStyle: TerminalPointerStyle { mouseMode.cursorStyle(shiftHeld: mouseShiftHeld) }

  func setMouseMode(_ mode: TerminalMouseMode) {
    guard mouseMode != mode else { return }
    let previous = pointerStyle
    mouseMode = mode
    refreshMotionTracking()
    if previous != pointerStyle { refreshPointerCursor() }
  }

  func setPointerShift(_ held: Bool) {
    let previous = pointerStyle
    mouseShiftHeld = held
    if previous != pointerStyle { refreshPointerCursor() }
  }

  private func refreshPointerCursor() {
    guard let window else { return }
    window.invalidateCursorRects(for: self)
    // Give feedback even if the pointer does not move after flagsChanged.
    let point = convert(window.mouseLocationOutsideOfEventStream, from: nil)
    if window.isKeyWindow && !isHiddenOrHasHiddenAncestor && visibleRect.contains(point) {
      pointerStyle.cursor.set()
    }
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
    addCursorRect(visibleRect, cursor: pointerStyle.cursor)
  }

  private func reportMouse(_ event: NSEvent, action: UInt32, button: UInt32) {
    if action == UInt32(ANYONE_MOUSE_PRESS) { window?.makeFirstResponder(self) }
    guard let geometry = pointerGeometry else { return }
    let point = convert(event.locationInWindow, from: nil)
    let mouse = geometry.mouse(
      at: point, action: action, button: button, flags: event.modifierFlags,
      clickCount: action == UInt32(ANYONE_MOUSE_PRESS) ? event.clickCount : 0)
    sendMouse(mouse)
  }

  func sendMouse(_ mouse: AnyoneMouseEvent) {
    if mouse.action != UInt32(ANYONE_MOUSE_MOTION) { noteInteraction() }
    // Keep the local selection path on retained screens. The core disables
    // terminal reports before notifying the view of the disconnection.
    guard let input = inputSession else { return }
    if mouse.action == UInt32(ANYONE_MOUSE_MOTION),
      queuedMousePresses[mouse.button]?.bufferDrag(mouse) == true
    {
      return
    }
    if mouse.action == UInt32(ANYONE_MOUSE_RELEASE) {
      queuedMousePresses[mouse.button] = nil
    }
    guard hasPendingInput else {
      input.mouse(mouse)
      return
    }
    if mouse.action == UInt32(ANYONE_MOUSE_PRESS) {
      let press = QueuedMousePress()
      queuedMousePresses[mouse.button] = press
      enqueueInput { [weak self] in
        press.submit(mouse, to: input)
        DispatchQueue.main.async {
          if self?.queuedMousePresses[mouse.button] === press {
            self?.queuedMousePresses[mouse.button] = nil
          }
        }
      }
    } else {
      enqueueInput { input.mouse(mouse) }
    }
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
    guard let geometry = pointerGeometry, event.scrollingDeltaY != 0 else { return }
    // Do not filter by phase: momentum scrolls exactly like direct input.
    sendWheel(
      geometry.wheel(
        at: convert(event.locationInWindow, from: nil), deltaY: event.scrollingDeltaY,
        precise: event.hasPreciseScrollingDeltas, flags: event.modifierFlags))
  }

  func sendWheel(_ wheel: TerminalWheel) {
    noteInteraction()
    guard let input = inputSession else { return }
    if hasPendingInput {
      enqueueInput { input.scroll(wheel) }
    } else {
      input.scroll(wheel)
    }
  }
}
