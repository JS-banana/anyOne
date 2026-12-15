import AppKit
import QuartzCore
import SwiftUI

/// A track belongs to one sibling list. The same curve drives the static
/// connector and the moving highlight, even when a row expands underneath.
struct SidebarTrack: View {
  enum Kind {
    case session, subcall
    var inset: CGFloat { self == .session ? 11 : 42 }
    var width: CGFloat { self == .session ? 18 : 15 }
  }
  let kind: Kind
  let last: Bool
  enum State {
    case idle, waiting, running

    init(_ status: WorkspaceSessionStatus) {
      self = status.needsInput ? .waiting : status.running ? .running : .idle
    }

    static func trunk(_ rows: [WorkspaceSidebarContent.Row]) -> Self {
      if rows.contains(where: { $0.status.running }) { return .running }
      return rows.contains(where: { $0.status.needsInput }) ? .waiting : .idle
    }

    var tint: Color? {
      switch self {
      case .idle: nil
      case .waiting: SidebarAppearance.amber
      case .running: SidebarAppearance.highlight
      }
    }
  }
  let state: State
  let contrast: ColorSchemeContrast
  private var elbow: CGFloat? { kind == .session ? SidebarAppearance.sessionHeight / 2 : nil }

  var body: some View {
    ZStack(alignment: .topLeading) {
      SidebarBranch(last: last, elbow: elbow)
        .stroke(
          SidebarAppearance.connector.opacity(contrast == .increased ? 1 : 0.58),
          lineWidth: contrast == .increased ? 1.5 : 1)
      if let tint = state.tint {
        SidebarBranch(last: true, elbow: elbow)
          .stroke(tint.opacity(0.9), lineWidth: 1.5)
          .shadow(color: tint.opacity(state == .running ? 0.38 : 0), radius: 3)
        if state == .running {
          GeometryReader { proxy in
            Circle()
              .fill(tint)
              .frame(width: 4, height: 4)
              .shadow(color: tint.opacity(0.7), radius: 3)
              .position(x: kind.width - 1, y: elbow ?? proxy.size.height / 2)
          }
        }
      }
    }
    .frame(width: kind.width)
    .padding(.leading, kind.inset)
    .allowsHitTesting(false)
    .accessibilityHidden(true)
  }
}

private struct FlowTargets: PreferenceKey {
  typealias Target = Anchor<CGRect>
  static let defaultValue: [Target] = []
  static func reduce(value: inout [Target], nextValue: () -> [Target]) {
    value.append(contentsOf: nextValue())
  }
}

private struct FlowDestination: ViewModifier {
  let running: Bool
  @State private var visible = false

  func body(content: Content) -> some View {
    content
      .onGeometryChange(for: Bool.self) { proxy in
        guard let bounds = proxy.bounds(of: .scrollView) else { return false }
        return proxy.frame(in: .local).intersects(bounds)
      } action: {
        visible = $0
      }
      .anchorPreference(key: FlowTargets.self, value: .bounds) {
        visible && running ? [$0] : []
      }
  }
}

private struct FlowRail: ViewModifier {
  let kind: SidebarTrack.Kind
  let visible: Bool
  let origin: CGPoint

  func body(content: Content) -> some View {
    content.overlayPreferenceValue(FlowTargets.self) { targets in
      if visible && !targets.isEmpty {
        GeometryReader { proxy in
          FlowOverlay(positions: targets.map { proxy[$0].midY - origin.y })
            .frame(width: kind.width + 5, height: max(0, proxy.size.height - origin.y))
            .offset(x: origin.x + kind.inset - 4, y: origin.y)
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
      }
    }
    // Child calls use their own indented rail.
    .transformPreference(FlowTargets.self) { $0.removeAll() }
  }
}

extension View {
  func flowDestination(running: Bool) -> some View {
    modifier(FlowDestination(running: running))
  }

  func flowRail(
    _ kind: SidebarTrack.Kind, visible: Bool, origin: CGPoint = .zero
  ) -> some View {
    modifier(FlowRail(kind: kind, visible: visible, origin: origin))
  }
}

private struct FlowOverlay: NSViewRepresentable {
  let positions: [CGFloat]

  func makeNSView(context: Context) -> SidebarFlowView { SidebarFlowView() }

  func updateNSView(_ view: SidebarFlowView, context: Context) {
    view.update(running: positions)
  }

  static func dismantleNSView(_ view: SidebarFlowView, coordinator: ()) {
    view.update(running: [])
  }
}

/// Core Animation advances the light without a display link or a SwiftUI clock.
@MainActor
final class SidebarFlowView: NSView {
  static let period: CFTimeInterval = 1.8
  static let hintDuration: CFTimeInterval = 1.05
  static let ambientRate = CAFrameRateRange(minimum: 12, maximum: 30, preferred: 24)
  private(set) var destination: CGPoint?
  private var running: [CGFloat] = []
  private let pulse = CALayer()
  private var lastWidth: CGFloat = 0

  override var isFlipped: Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  override init(frame frameRect: NSRect) {
    super.init(frame: frameRect)
    wantsLayer = true
    setAccessibilityElement(false)
    layer?.addSublayer(pulse)
  }

  required init?(coder: NSCoder) { nil }

  override func layout() {
    super.layout()
    if destination == nil && lastWidth != bounds.width { redraw() }
  }

  func update(running: [CGFloat]) {
    guard running != self.running else { return }
    self.running = running
    redraw()
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    if destination == nil {
      effectiveAppearance.performAsCurrentDrawingAppearance { redraw() }
    }
  }

  // One pass along a connector or the empty margin beside the terminal.
  // This view never changes the underlying track or receives events.
  func point(along path: CGPath, color: NSColor, preview: Bool) {
    CATransaction.begin()
    defer { CATransaction.commit() }
    CATransaction.setDisableActions(true)
    destination = path.currentPoint
    pulse.frame = bounds
    let ink = CAShapeLayer()
    ink.path = path
    ink.strokeColor = color.cgColor
    ink.fillColor = nil
    ink.lineCap = .round
    ink.lineWidth = 2.5
    let extent = max(1, path.boundingBox.height)
    ink.strokeStart = max(0, 1 - 24 / extent)
    let head = CAShapeLayer()
    head.bounds = CGRect(x: 0, y: 0, width: 6, height: 6)
    head.path = CGPath(ellipseIn: head.bounds, transform: nil)
    head.position = path.currentPoint
    head.fillColor = color.cgColor
    head.strokeColor = NSColor.textBackgroundColor.cgColor
    head.lineWidth = 0.8
    for part in [ink, head] {
      part.contentsScale = window?.backingScaleFactor ?? 2
      part.shadowOffset = .zero
      part.shadowOpacity = 0.8
      part.shadowRadius = 3
      part.shadowColor = color.cgColor
      pulse.addSublayer(part)
    }
    guard !preview else { return }
    let motion = CAKeyframeAnimation(keyPath: "position")
    motion.path = path
    motion.calculationMode = .paced
    let start = CAKeyframeAnimation(keyPath: "strokeStart")
    start.values = [0, 0, ink.strokeStart]
    start.keyTimes = [0, NSNumber(value: min(0.8, 1 - Double(ink.strokeStart))), 1]
    let end = CABasicAnimation(keyPath: "strokeEnd")
    end.fromValue = 0
    end.toValue = 1
    for (layer, animation) in [(head, motion), (ink, start), (ink, end)]
      as [(CALayer, CAPropertyAnimation)]
    {
      animation.duration = Self.hintDuration * 0.69
      animation.preferredFrameRateRange = Self.ambientRate
      animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
      layer.add(animation, forKey: animation.keyPath)
    }
    let fade = CAKeyframeAnimation(keyPath: "opacity")
    fade.values = [0, 1, 1, 0]
    fade.keyTimes = [0, 0.11, 0.79, 1]
    fade.duration = Self.hintDuration
    fade.preferredFrameRateRange = Self.ambientRate
    pulse.opacity = 0
    pulse.add(fade, forKey: "hint")
  }

  private func redraw() {
    lastWidth = bounds.width
    CATransaction.begin()
    defer { CATransaction.commit() }
    CATransaction.setDisableActions(true)
    pulse.sublayers = nil
    guard let bottom = running.max(), bottom >= 7, bounds.width > 5 else { return }
    let track = CGRect(x: 4, y: 0, width: bounds.width - 5, height: bottom + 4)
    let path = CGMutablePath()
    for y in running {
      path.addPath(SidebarBranch(last: true, elbow: y).path(in: track).cgPath)
    }
    pulse.frame = CGRect(x: 0, y: 0, width: bounds.width, height: track.height)
    let pitch: CGFloat = 88
    let now = CACurrentMediaTime()
    let start = now - now.truncatingRemainder(dividingBy: Self.period)

    // Align the tips of the soft trail and its bright leading edge.
    for (length, width, alpha) in [(18.0, 3.0, 0.24), (9.0, 2.0, 0.72), (1.0, 3.0, 1.0)] {
      let ink = CAShapeLayer()
      ink.frame = pulse.bounds
      ink.contentsScale = window?.backingScaleFactor ?? 2
      ink.path = path
      ink.fillColor = nil
      ink.strokeColor =
        (length == 1 ? Theme.tip : Theme.trail).native
        .withAlphaComponent(alpha).cgColor
      ink.lineWidth = width
      ink.lineCap = .round
      ink.lineDashPattern = [NSNumber(value: length), NSNumber(value: pitch - length)]
      ink.lineDashPhase = length + 3
      pulse.addSublayer(ink)
      let travel = CABasicAnimation(keyPath: "lineDashPhase")
      travel.fromValue = length + 3
      travel.toValue = length + 3 - pitch
      travel.duration = Self.period
      travel.preferredFrameRateRange = Self.ambientRate
      travel.repeatCount = .infinity
      travel.beginTime = ink.convertTime(start, from: nil)
      travel.timingFunction = CAMediaTimingFunction(name: .linear)
      ink.add(travel, forKey: "flow")
    }
  }
}
