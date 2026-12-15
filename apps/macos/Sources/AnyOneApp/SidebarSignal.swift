import AppKit
import QuartzCore
import SwiftUI

/// A quiet baseline when idle, with a pulse driven by the same clock as the branches.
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
  private let stops = CAShapeLayer()
  private var working = false
  private var waiting = false

  override var isFlipped: Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  override init(frame frameRect: NSRect) {
    super.init(frame: frameRect)
    wantsLayer = true
    setAccessibilityElement(false)
    for stroke in [rail, stops, light] {
      stroke.contentsScale = 2
      stroke.fillColor = nil
      stroke.lineCap = .round
      layer?.addSublayer(stroke)
    }
    rail.lineWidth = 1
    stops.fillColor = NSColor.labelColor.withAlphaComponent(0.46).cgColor
    light.lineWidth = 2
    light.shadowRadius = 4
    light.shadowOpacity = 0.75
    light.shadowOffset = .zero
    light.isHidden = true
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    effectiveAppearance.performAsCurrentDrawingAppearance {
      stops.fillColor = NSColor.labelColor.withAlphaComponent(0.46).cgColor
      update(working: working, waiting: waiting, animate: !light.isHidden)
    }
  }

  func update(working: Bool, waiting: Bool, animate: Bool) {
    CATransaction.begin()
    defer { CATransaction.commit() }
    CATransaction.setDisableActions(true)
    let tint = NSColor(working ? SidebarAppearance.highlight : SidebarAppearance.amber)
    if self.working != working || self.waiting != waiting {
      self.working = working
      self.waiting = waiting
      needsLayout = true
    }
    rail.strokeColor =
      (working || waiting ? tint : NSColor(SidebarAppearance.connector))
      .withAlphaComponent(working || waiting ? 0.60 : 0.53).cgColor
    light.strokeColor = tint.cgColor
    light.shadowColor = tint.cgColor
    guard working && animate else {
      light.removeAnimation(forKey: "flow")
      light.isHidden = true
      return
    }
    guard light.isHidden else { return }
    light.isHidden = false
    let flow = CABasicAnimation(keyPath: "lineDashPhase")
    flow.fromValue = 14
    flow.toValue = -480
    flow.duration = SidebarFlowView.period
    flow.repeatCount = .infinity
    let now = CACurrentMediaTime()
    flow.beginTime = light.convertTime(
      now - now.truncatingRemainder(dividingBy: flow.duration), from: nil)
    flow.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
    light.add(flow, forKey: "flow")
  }

  override func layout() {
    super.layout()
    let width = bounds.width
    guard width > 0 else { return }
    let path = CGMutablePath()
    let dots = CGMutablePath()
    let center = bounds.midY
    for sample in 0...120 {
      let t = CGFloat(sample) / 120
      let x = t * width
      let wave = (working || waiting) ? 5.5 * sin(t * .pi * 12) * exp(-pow((t - 0.5) * 9, 2)) : 0
      let y = center - 3.6 * sin(t * .pi) + wave
      let vertex = CGPoint(x: x, y: y)
      if sample == 0 { path.move(to: vertex) } else { path.addLine(to: vertex) }
      if sample % 10 == 0 && sample > 0 && sample < 120 {
        let r: CGFloat = sample == 60 ? 2.1 : 1
        dots.addEllipse(in: CGRect(x: x - r, y: y - r, width: 2 * r, height: 2 * r))
      }
    }
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    for shape in [rail, stops, light] { shape.frame = bounds }
    rail.path = path
    stops.path = dots
    light.path = path
    light.lineDashPattern = [14, 480]
    CATransaction.commit()
  }
}
