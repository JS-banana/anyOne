import AppKit
import QuartzCore
import SwiftUI

enum MotionRole {
  case hover, press, selection, disclosure, panel, confirmation
}

/// Shared motion timing, curves, frame-rate ceilings, and Reduce Motion degradation.
/// Zero timers, zero SwiftUI clocks; ambient layers stop completely when idle or paused.
enum MotionTokens {
  static let companionFPS = 24.0
  static let ambientFrameRate = CAFrameRateRange(
    minimum: 12, maximum: 30, preferred: Float(companionFPS))
  static let interactiveFrameRate = CAFrameRateRange(minimum: 30, maximum: 120, preferred: 60)

  static let rowPressScale: CGFloat = 0.992
  static let buttonPressScale: CGFloat = 0.985
  static let filamentPeriod: CFTimeInterval = 3.6
  static let guideDuration: CFTimeInterval = 1.05
  static let connectorDuration: CFTimeInterval = 0.24
  static let markDuration: CFTimeInterval = 0.25
  static let markDelay: CFTimeInterval = 0.04
  static let pickerExitDuration: CFTimeInterval = 0.104
  static let pickerOptionsDuration: CFTimeInterval = 0.128
  static let popoverEntryDuration: CFTimeInterval = 0.14
  static let confirmationDwell: Duration = .milliseconds(1350)

  static func duration(_ role: MotionRole) -> CFTimeInterval {
    switch role {
    case .hover: 0.11
    case .press: 0.08
    case .selection: 0.17
    case .disclosure, .panel: 0.21
    case .confirmation: 0.16
    }
  }

  static func timingFunction(_ role: MotionRole) -> CAMediaTimingFunction {
    switch role {
    case .hover: CAMediaTimingFunction(controlPoints: 0.20, 0.80, 0.30, 1.0)
    case .press: CAMediaTimingFunction(controlPoints: 0.25, 0.90, 0.35, 1.0)
    case .selection: CAMediaTimingFunction(controlPoints: 0.22, 0.78, 0.28, 1.0)
    case .disclosure, .panel: CAMediaTimingFunction(controlPoints: 0.22, 0.74, 0.27, 1.0)
    case .confirmation: CAMediaTimingFunction(controlPoints: 0.18, 0.85, 0.30, 1.0)
    }
  }

  static var filamentCurve: CAMediaTimingFunction {
    CAMediaTimingFunction(controlPoints: 0.35, 0.0, 0.25, 1.0)
  }
  static var guideCurve: CAMediaTimingFunction {
    CAMediaTimingFunction(controlPoints: 0.16, 1.0, 0.30, 1.0)
  }

  static func animation(_ role: MotionRole, reduceMotion: Bool) -> Animation? {
    if reduceMotion {
      switch role {
      case .selection, .confirmation: return .easeOut(duration: 0.10)
      case .hover, .press, .disclosure, .panel: return nil
      }
    }
    let seconds = duration(role)
    switch role {
    case .hover, .press, .confirmation: return .easeOut(duration: seconds)
    case .selection, .disclosure: return .snappy(duration: seconds, extraBounce: 0)
    case .panel: return .timingCurve(0.22, 0.74, 0.27, 1.0, duration: seconds)
    }
  }

  @MainActor static var reduceMotion: Bool {
    NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
  }

  /// Subtle GPU-only entry polish for fast keyboard popovers (`popover.animates = false`).
  /// Preserves synchronous dismissal and deterministic keyboard routing.
  @MainActor static func animatePopoverEntry(_ view: NSView, edge: NSRectEdge) {
    guard !reduceMotion, view.window?.isVisible == true else { return }
    view.wantsLayer = true
    guard let layer = view.layer else { return }
    let fade = CABasicAnimation(keyPath: "opacity")
    fade.fromValue = 0.0
    fade.toValue = 1.0
    let shift: (keyPath: String, delta: CGFloat) =
      switch edge {
      case .maxX: ("transform.translation.x", -4)
      case .minX: ("transform.translation.x", 4)
      case .minY: ("transform.translation.y", 4)
      case .maxY: ("transform.translation.y", -4)
      @unknown default: ("transform.translation.y", 3)
      }
    let move = CABasicAnimation(keyPath: shift.keyPath)
    move.fromValue = shift.delta
    move.toValue = 0
    let group = CAAnimationGroup()
    group.animations = [fade, move]
    group.duration = popoverEntryDuration
    group.timingFunction = timingFunction(.panel)
    group.preferredFrameRateRange = interactiveFrameRate
    layer.add(group, forKey: "anyone.popover.entry")
  }
}
