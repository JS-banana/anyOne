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
