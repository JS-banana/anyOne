import AppKit
import QuartzCore
import SwiftUI

/// The wave belongs to the activity button. Its highlight uses the same clock
/// as the running branches, without asking the terminal for another frame.
struct SidebarSignal: NSViewRepresentable {
  let working: Bool
  let waiting: Bool
  let animate: Bool

  func makeNSView(context: Context) -> SidebarSignalView { SidebarSignalView() }

  func updateNSView(_ view: SidebarSignalView, context: Context) {
    view.update(working: working, waiting: waiting, animate: animate)
  }

  static func dismantleNSView(_ view: SidebarSignalView, coordinator: ()) {
    view.update(working: false, waiting: false, animate: false)
  }
}

@MainActor
final class SidebarSignalView: NSView {
  private let rail = CAShapeLayer()
  private let light = CAShapeLayer()

  override var isFlipped: Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  override init(frame frameRect: NSRect) {
    super.init(frame: frameRect)
    wantsLayer = true
    setAccessibilityElement(false)
    let path = CGMutablePath()
    path.move(to: CGPoint(x: 1, y: 8))
    path.addLine(to: CGPoint(x: 8, y: 8))
    path.addCurve(
      to: CGPoint(x: 16, y: 2), control1: CGPoint(x: 13, y: 8), control2: CGPoint(x: 13, y: 2))
    path.addCurve(
      to: CGPoint(x: 24, y: 14), control1: CGPoint(x: 19, y: 2), control2: CGPoint(x: 20, y: 14))
    path.addCurve(
      to: CGPoint(x: 33, y: 8), control1: CGPoint(x: 28, y: 14), control2: CGPoint(x: 28, y: 8))
    path.addLine(to: CGPoint(x: 41, y: 8))
    for stroke in [rail, light] {
      stroke.frame = CGRect(x: 0, y: 0, width: 42, height: 16)
      stroke.path = path
      stroke.contentsScale = 2
      stroke.fillColor = nil
      stroke.lineCap = .round
      layer?.addSublayer(stroke)
    }
    rail.lineWidth = 1.5
    light.lineWidth = 2
    light.lineDashPattern = [8, 56]
    light.strokeColor = NSColor.white.cgColor
    light.isHidden = true
  }

  required init?(coder: NSCoder) { nil }

  func update(working: Bool, waiting: Bool, animate: Bool) {
    CATransaction.begin()
    defer { CATransaction.commit() }
    CATransaction.setDisableActions(true)
    rail.strokeColor =
      waiting ? NSColor.systemOrange.cgColor : NSColor(SidebarAppearance.highlight).cgColor
    guard working && animate else {
      light.removeAnimation(forKey: "flow")
      light.isHidden = true
      return
    }
    guard light.isHidden else { return }
    light.isHidden = false
    let flow = CABasicAnimation(keyPath: "lineDashPhase")
    flow.fromValue = 10
    flow.toValue = -54
    flow.duration = SidebarFlowView.period
    flow.repeatCount = .infinity
    let now = CACurrentMediaTime()
    flow.beginTime = light.convertTime(
      now - now.truncatingRemainder(dividingBy: flow.duration), from: nil)
    flow.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
    light.add(flow, forKey: "flow")
  }
}
