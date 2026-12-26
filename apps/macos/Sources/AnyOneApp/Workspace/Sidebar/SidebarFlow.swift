import AppKit
import QuartzCore
import SwiftUI

/// A track belongs to one sibling list. The same curve drives the static
/// connector and the moving highlight, even when a row expands underneath.
struct SidebarTrack: View {
  enum Kind {
    case session, subcall
    var inset: CGFloat {
      self == .session
        ? 11.5
        : SidebarAppearance.sessionIconInset + SidebarAppearance.sessionIconSize / 2 - 0.5
    }
    var width: CGFloat { 13 }
  }
  let kind: Kind
  let last: Bool
  enum State {
    case idle, waiting, running, completed, error

    init(_ status: WorkspaceSessionStatus) {
      if status.needsInput {
        self = .waiting
      } else if status.running {
        self = .running
      } else if status.unreadResult {
        self = .completed
      } else if status.failed {
        self = .error
      } else {
        self = .idle
      }
    }

    var tint: Color? {
      switch self {
      case .idle: nil
      case .waiting: SidebarAppearance.amber
      case .running: SidebarAppearance.highlight
      case .completed: Theme.success.color
      case .error: Theme.error.color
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
          .stroke(tint.opacity(0.75), lineWidth: 1.1)
        GeometryReader { proxy in
          Circle()
            .fill(tint)
            .frame(width: 3.5, height: 3.5)
            .position(x: kind.width - 1, y: elbow ?? proxy.size.height / 2)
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
  struct Target {
    let middle: Anchor<CGPoint>
    let session: UUID?
    var rail: Anchor<CGPoint>?
    var project: Int64?
  }
  static let defaultValue: [Target] = []
  static func reduce(value: inout [Target], nextValue: () -> [Target]) {
    value.append(contentsOf: nextValue())
  }

  // Preference order is tree order. Only the visible part of the winning
  // connector animates, even when its parent has scrolled out of view.
  static func frame(
    _ targets: [Target], in viewport: GeometryProxy, selected: UUID?, project: Int64?
  ) -> CGRect? {
    var first: CGRect?
    var current: CGRect?
    for target in targets {
      guard let rail = target.rail else { continue }
      let end = viewport[target.middle].y
      let origin = viewport[rail]
      let top = max(0, origin.y)
      guard end >= top + 7, end <= viewport.size.height else { continue }
      let kind: SidebarTrack.Kind = target.session == nil ? .subcall : .session
      let frame = CGRect(
        x: origin.x + kind.inset - 4, y: top, width: kind.width + 5, height: end - top + 4)
      if let selected, target.session == selected { return frame }
      if let project, target.project == project, current == nil { current = frame }
      if first == nil { first = frame }
    }
    return current ?? first
  }
}

extension View {
  func flowDestination(running: Bool, session: UUID? = nil) -> some View {
    anchorPreference(key: FlowTargets.self, value: .leading) {
      running ? [.init(middle: $0, session: session)] : []
    }
  }

  // A nested list owns its own origin, but inherits the project from the card.
  func flowRail(project: Int64? = nil) -> some View {
    transformAnchorPreference(key: FlowTargets.self, value: .topLeading) { targets, origin in
      for index in targets.indices {
        if targets[index].rail == nil { targets[index].rail = origin }
        if let project { targets[index].project = project }
      }
    }
  }

  func sidebarFlow(enabled: Bool, selected: UUID?, project: Int64?) -> some View {
    overlayPreferenceValue(FlowTargets.self) { targets in
      if enabled && !targets.isEmpty {
        GeometryReader { viewport in
          if let frame = FlowTargets.frame(
            targets, in: viewport, selected: selected, project: project)
          {
            FlowOverlay(end: frame.height - 4)
              .frame(width: frame.width, height: frame.height)
              .offset(x: frame.minX, y: frame.minY)
          }
        }
        .clipped()
        .transaction { $0.animation = nil }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
      }
    }
  }
}

private struct FlowOverlay: NSViewRepresentable {
  let end: CGFloat

  func makeNSView(context: Context) -> SidebarFlowView { SidebarFlowView() }

  func updateNSView(_ view: SidebarFlowView, context: Context) {
    view.update(running: end)
  }

  static func dismantleNSView(_ view: SidebarFlowView, coordinator: ()) {
    view.update(running: nil)
  }
}

/// Core Animation advances the light without a display link or a SwiftUI clock.
@MainActor
final class SidebarFlowView: NSView {
  static let period: CFTimeInterval = 3.6
  static let hintDuration: CFTimeInterval = 1.05
  static let ambientRate = CAFrameRateRange(minimum: 12, maximum: 30, preferred: 24)
  private(set) var destination: CGPoint?
  private var running: CGFloat?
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

  func update(running: CGFloat?) {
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
    guard let bottom = running, bounds.width > 5 else { return }
    let track = CGRect(x: 4, y: 0, width: bounds.width - 5, height: bottom + 4)
    let path = SidebarBranch(last: true, elbow: bottom).path(in: track).cgPath
    pulse.frame = CGRect(x: 0, y: 0, width: bounds.width, height: track.height)
    // A single short trail crosses the full branch, then rests for the rest of the cycle.
    let pitch = 2 * (track.height + track.width)
    let start = CACurrentMediaTime()

    // Align the tips of the soft trail and its bright leading edge.
    for (length, width, alpha) in [(14.0, 3.0, 0.14), (7.0, 2.0, 0.48), (1.0, 2.5, 0.92)] {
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
