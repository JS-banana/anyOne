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
        ? DesignTokens.SidebarGeometry.trunkInList
        : DesignTokens.SidebarGeometry.subcallTrunkInList
    }
    var width: CGFloat {
      self == .session
        ? DesignTokens.SidebarGeometry.elbowWidth
        : DesignTokens.SidebarGeometry.subcallElbowWidth
    }
    var curveRadius: CGFloat {
      self == .session ? DesignTokens.SidebarGeometry.elbowRadius : 5
    }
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
      case .waiting: DesignTokens.Semantic.waiting.color
      case .running: DesignTokens.Semantic.running.color
      case .completed: DesignTokens.Semantic.success.color
      case .error: DesignTokens.Semantic.error.color
      }
    }
  }
  let state: State
  let contrast: ColorSchemeContrast
  private var elbow: CGFloat? { kind == .session ? SidebarAppearance.sessionHeight / 2 : nil }

  var body: some View {
    ZStack(alignment: .topLeading) {
      SidebarBranch(last: last, elbow: elbow, curveRadius: kind.curveRadius)
        .stroke(
          DesignTokens.Stroke.tree.color,
          lineWidth: contrast == .increased ? 1.4 : 1)
      if let tint = state.tint {
        SidebarBranch(last: true, elbow: elbow, curveRadius: kind.curveRadius)
          .stroke(tint.opacity(contrast == .increased ? 0.95 : 0.72), lineWidth: 1.1)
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

  struct Placement {
    let frame: CGRect
    let curveRadius: CGFloat
  }

  // Preference order is tree order. Only the visible part of the winning
  // connector animates, even when its parent has scrolled out of view.
  static func placement(
    _ targets: [Target], in viewport: GeometryProxy, selected: UUID?, project: Int64?
  ) -> Placement? {
    var first: Placement?
    var current: Placement?
    for target in targets {
      guard let rail = target.rail else { continue }
      let end = viewport[target.middle].y
      let origin = viewport[rail]
      let top = max(0, origin.y)
      guard end >= top + 7, end <= viewport.size.height else { continue }
      let kind: SidebarTrack.Kind = target.session == nil ? .subcall : .session
      let placement = Placement(
        frame: CGRect(
          x: origin.x + kind.inset - 4, y: top, width: kind.width + 5, height: end - top + 4),
        curveRadius: kind.curveRadius)
      if let selected, target.session == selected { return placement }
      if let project, target.project == project, current == nil { current = placement }
      if first == nil { first = placement }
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
          if let placement = FlowTargets.placement(
            targets, in: viewport, selected: selected, project: project)
          {
            FlowOverlay(end: placement.frame.height - 4, curveRadius: placement.curveRadius)
              .frame(width: placement.frame.width, height: placement.frame.height)
              .offset(x: placement.frame.minX, y: placement.frame.minY)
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
  let curveRadius: CGFloat

  func makeNSView(context: Context) -> SidebarFlowView { SidebarFlowView() }

  func updateNSView(_ view: SidebarFlowView, context: Context) {
    view.update(running: end, curveRadius: curveRadius)
  }

  static func dismantleNSView(_ view: SidebarFlowView, coordinator: ()) {
    view.update(running: nil)
  }
}

/// Core Animation advances the optical filament without a display link or SwiftUI clock.
@MainActor
final class SidebarFlowView: NSView {
  static let period: CFTimeInterval = MotionTokens.filamentPeriod
  static let hintDuration: CFTimeInterval = MotionTokens.guideDuration
  static let ambientRate = MotionTokens.ambientFrameRate
  private(set) var destination: CGPoint?
  private var running: CGFloat?
  private var curveRadius: CGFloat = DesignTokens.SidebarGeometry.elbowRadius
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

  func update(running: CGFloat?, curveRadius: CGFloat = DesignTokens.SidebarGeometry.elbowRadius) {
    guard running != self.running || curveRadius != self.curveRadius else { return }
    self.running = running
    self.curveRadius = curveRadius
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
    pulse.removeAllAnimations()
    let isDark = Theme.isDark(effectiveAppearance)
    let ink = CAShapeLayer()
    ink.path = path
    ink.strokeColor = color.cgColor
    ink.fillColor = nil
    ink.lineCap = .round
    ink.lineWidth = 1.6
    let extent = max(1, path.boundingBox.height)
    ink.strokeStart = max(0, 1 - 28 / extent)
    let head = CAShapeLayer()
    head.bounds = CGRect(x: 0, y: 0, width: 4.5, height: 4.5)
    head.path = CGPath(ellipseIn: head.bounds, transform: nil)
    head.position = path.currentPoint
    head.fillColor = color.cgColor
    head.strokeColor = NSColor.textBackgroundColor.cgColor
    head.lineWidth = 0.75
    for part in [ink, head] {
      part.contentsScale = window?.backingScaleFactor ?? 2
      part.shadowOffset = .zero
      part.shadowOpacity = isDark ? 0.35 : 0
      part.shadowRadius = 1.5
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
      animation.timingFunction = MotionTokens.guideCurve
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
    pulse.removeAllAnimations()
    pulse.opacity = 1
    guard let bottom = running, bounds.width > 5 else { return }
    let track = CGRect(x: 4, y: 0, width: bounds.width - 5, height: bottom + 4)
    let path = SidebarBranch(last: true, elbow: bottom, curveRadius: curveRadius)
      .path(in: track).cgPath
    pulse.frame = CGRect(x: 0, y: 0, width: bounds.width, height: track.height)
    let pitch = 2 * (track.height + track.width)
    let start = CACurrentMediaTime()
    let isDark = Theme.isDark(effectiveAppearance)

    // Four-layer tapered optical filament aligned strictly to the 1pt tree rail.
    let layers: [(length: Double, width: CGFloat, alpha: CGFloat, tip: Bool)] = [
      (20.0, 2.0, isDark ? 0.08 : 0.06, false),
      (11.0, 1.5, isDark ? 0.24 : 0.20, false),
      (5.0, 1.25, isDark ? 0.52 : 0.44, false),
      (1.2, 1.5, isDark ? 0.86 : 0.76, true),
    ]
    for spec in layers {
      let ink = CAShapeLayer()
      ink.frame = pulse.bounds
      ink.contentsScale = window?.backingScaleFactor ?? 2
      ink.path = path
      ink.fillColor = nil
      ink.strokeColor =
        (spec.tip ? Theme.tip : Theme.trail).native
        .withAlphaComponent(spec.alpha).cgColor
      ink.lineWidth = spec.width
      ink.lineCap = .round
      ink.lineDashPattern = [NSNumber(value: spec.length), NSNumber(value: pitch - spec.length)]
      ink.lineDashPhase = spec.length + 3
      pulse.addSublayer(ink)
      let travel = CABasicAnimation(keyPath: "lineDashPhase")
      travel.fromValue = spec.length + 3
      travel.toValue = spec.length + 3 - pitch
      travel.duration = Self.period
      travel.preferredFrameRateRange = Self.ambientRate
      travel.repeatCount = .infinity
      travel.beginTime = ink.convertTime(start, from: nil)
      travel.timingFunction = MotionTokens.filamentCurve
      ink.add(travel, forKey: "flow")
    }

    // Soft envelope avoids abrupt clipping at the elbow and rests cleanly on the quiet half-cycle.
    let envelope = CAKeyframeAnimation(keyPath: "opacity")
    envelope.values = [0.0, 1.0, 1.0, 0.0, 0.0]
    envelope.keyTimes = [0.0, 0.06, 0.42, 0.52, 1.0]
    envelope.duration = Self.period
    envelope.repeatCount = .infinity
    envelope.beginTime = pulse.convertTime(start, from: nil)
    envelope.preferredFrameRateRange = Self.ambientRate
    pulse.add(envelope, forKey: "envelope")
  }
}

/// GPU-composited running status indicator with an ambient halo ring strictly
/// gated on the same pause contract (`showsFlow`) as `SidebarFlowView`.
struct StatusPulseDot: NSViewRepresentable {
  let color: NSColor
  let animated: Bool

  func makeNSView(context: Context) -> StatusPulseDotView { StatusPulseDotView() }

  func updateNSView(_ view: StatusPulseDotView, context: Context) {
    view.configure(color: color, animated: animated)
  }

  static func dismantleNSView(_ view: StatusPulseDotView, coordinator: ()) {
    view.stop()
  }
}

@MainActor
final class StatusPulseDotView: NSView {
  private let core = CAShapeLayer()
  private let halo = CAShapeLayer()
  private var currentColor: NSColor?
  private var requestedAnimated = false
  private var isAnimating = false
  private weak var observedClipView: NSClipView?

  override var intrinsicContentSize: NSSize { NSSize(width: 10, height: 10) }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  override init(frame frameRect: NSRect) {
    super.init(frame: frameRect)
    wantsLayer = true
    setAccessibilityElement(false)
    let dotRect = CGRect(x: 1.75, y: 1.75, width: 6.5, height: 6.5)
    core.frame = CGRect(x: 0, y: 0, width: 10, height: 10)
    core.path = CGPath(ellipseIn: dotRect, transform: nil)
    halo.frame = CGRect(x: 0, y: 0, width: 10, height: 10)
    halo.path = CGPath(ellipseIn: dotRect, transform: nil)
    halo.fillColor = nil
    halo.lineWidth = 1
    halo.isHidden = true
    layer?.addSublayer(halo)
    layer?.addSublayer(core)
  }

  required init?(coder: NSCoder) { nil }

  override func viewWillMove(toWindow newWindow: NSWindow?) {
    if newWindow == nil { clearClipObservation() }
    super.viewWillMove(toWindow: newWindow)
  }

  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    updateClipObservation()
    syncAnimation()
  }

  override func viewDidMoveToSuperview() {
    super.viewDidMoveToSuperview()
    updateClipObservation()
    syncAnimation()
  }

  override func layout() {
    super.layout()
    syncAnimation()
  }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    if let currentColor {
      applyColors(currentColor)
    }
  }

  func configure(color: NSColor, animated: Bool) {
    currentColor = color
    requestedAnimated = animated
    applyColors(color)
    updateClipObservation()
    syncAnimation()
  }

  func stop() {
    requestedAnimated = false
    clearClipObservation()
    stopPulse()
  }

  @objc private func clipBoundsDidChange() {
    syncAnimation()
  }

  private func updateClipObservation() {
    let clip = window != nil ? enclosingScrollView?.contentView : nil
    guard clip !== observedClipView else { return }
    clearClipObservation()
    guard let clip else { return }
    clip.postsBoundsChangedNotifications = true
    observedClipView = clip
    NotificationCenter.default.addObserver(
      self, selector: #selector(clipBoundsDidChange),
      name: NSView.boundsDidChangeNotification, object: clip)
  }

  private func clearClipObservation() {
    if let observedClipView {
      NotificationCenter.default.removeObserver(
        self, name: NSView.boundsDidChangeNotification, object: observedClipView)
      self.observedClipView = nil
    }
  }

  private func syncAnimation() {
    let visible = window != nil && !isHiddenOrHasHiddenAncestor && !visibleRect.isEmpty
    let shouldAnimate = requestedAnimated && visible
    if shouldAnimate && !isAnimating {
      startPulse()
    } else if !shouldAnimate && isAnimating {
      stopPulse()
    }
  }

  private func stopPulse() {
    isAnimating = false
    halo.removeAllAnimations()
    halo.isHidden = true
  }

  private func applyColors(_ color: NSColor) {
    effectiveAppearance.performAsCurrentDrawingAppearance {
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      let scale = window?.backingScaleFactor ?? 2
      core.contentsScale = scale
      halo.contentsScale = scale
      core.fillColor = color.cgColor
      halo.strokeColor = color.cgColor
      CATransaction.commit()
    }
  }

  private func startPulse() {
    isAnimating = true
    halo.isHidden = false
    halo.removeAllAnimations()
    let scale = CABasicAnimation(keyPath: "transform.scale")
    scale.fromValue = 1.0
    scale.toValue = 1.7
    scale.timingFunction = CAMediaTimingFunction(controlPoints: 0.15, 0.80, 0.30, 1.0)
    let opacity = CAKeyframeAnimation(keyPath: "opacity")
    opacity.values = [0.0, 0.48, 0.0, 0.0]
    opacity.keyTimes = [0.0, 0.12, 0.72, 1.0]
    let group = CAAnimationGroup()
    group.animations = [scale, opacity]
    group.duration = MotionTokens.statusPulsePeriod
    group.repeatCount = .infinity
    group.preferredFrameRateRange = MotionTokens.ambientFrameRate
    halo.add(group, forKey: "pulse")
  }
}
