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
  let selected: Bool
  let running: Bool
  let contrast: ColorSchemeContrast
  private var elbow: CGFloat? { kind == .session ? SidebarAppearance.sessionHeight / 2 : nil }

  var body: some View {
    ZStack(alignment: .topLeading) {
      SidebarBranch(last: last, elbow: elbow)
        .stroke(
          SidebarAppearance.connector.opacity(contrast == .increased ? 1 : 0.58),
          lineWidth: contrast == .increased ? 1.5 : 1)
      if selected || running {
        let active = running ? SidebarAppearance.highlight : SidebarAppearance.color(0x86b5ec)
        SidebarBranch(last: true, elbow: elbow)
          .stroke(active.opacity(selected ? 1 : 0.82), lineWidth: selected ? 1.8 : 1.4)
          .shadow(color: active.opacity(0.48), radius: 3)
        GeometryReader { proxy in
          Circle()
            .fill(active)
            .frame(width: 4, height: 4)
            .shadow(color: active.opacity(0.8), radius: 3)
            .position(x: 0.5, y: (elbow ?? proxy.size.height / 2) - 7)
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
    let bounds: Anchor<CGRect>
    let running: Bool
  }

  static let defaultValue: [Target] = []
  static func reduce(value: inout [Target], nextValue: () -> [Target]) {
    value.append(contentsOf: nextValue())
  }
}

private struct FlowDestination: ViewModifier {
  let running: Bool
  let selected: Bool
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
        visible && (running || selected) ? [.init(bounds: $0, running: running)] : []
      }
  }
}

private struct FlowRail: ViewModifier {
  let kind: SidebarTrack.Kind
  let visible: Bool
  let selectedAt: CFTimeInterval?
  let origin: CGPoint

  func body(content: Content) -> some View {
    content.overlayPreferenceValue(FlowTargets.self) { targets in
      if visible && !targets.isEmpty {
        GeometryReader { proxy in
          let positions = targets.map { proxy[$0.bounds].midY - origin.y }
          let running = zip(positions, targets).compactMap { $1.running ? $0 : nil }
          let selected = zip(positions, targets).first { !$1.running }?.0
          let sweep = selected.flatMap { y in selectedAt.map { SidebarSweep(y: y, start: $0) } }
          FlowOverlay(positions: running, selected: sweep)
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
  func flowDestination(running: Bool, selected: Bool) -> some View {
    modifier(FlowDestination(running: running, selected: selected))
  }

  func flowRail(
    _ kind: SidebarTrack.Kind, visible: Bool, selectedAt: CFTimeInterval?, origin: CGPoint = .zero
  ) -> some View {
    modifier(FlowRail(kind: kind, visible: visible, selectedAt: selectedAt, origin: origin))
  }
}

/// Moving or remounting a row must not restart the selection animation.
struct SidebarSweep: Equatable {
  let y: CGFloat
  let start: CFTimeInterval
  static let duration: CFTimeInterval = 0.48
}

private struct FlowOverlay: NSViewRepresentable {
  let positions: [CGFloat]
  let selected: SidebarSweep?

  func makeNSView(context: Context) -> SidebarFlowView { SidebarFlowView() }

  func updateNSView(_ view: SidebarFlowView, context: Context) {
    view.update(running: positions, selected: selected)
  }

  static func dismantleNSView(_ view: SidebarFlowView, coordinator: ()) {
    view.update(running: [], selected: nil)
  }
}

/// Core Animation advances the light without a display link or a SwiftUI clock.
@MainActor
final class SidebarFlowView: NSView {
  static let period: CFTimeInterval = 1.8
  private var running: [CGFloat] = []
  private var selected: SidebarSweep?
  private let pulse = CALayer()
  private let sweep = CALayer()
  private var lastWidth: CGFloat = 0

  override var isFlipped: Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  override init(frame frameRect: NSRect) {
    super.init(frame: frameRect)
    wantsLayer = true
    setAccessibilityElement(false)
    layer?.addSublayer(pulse)
    layer?.addSublayer(sweep)
  }

  required init?(coder: NSCoder) { nil }

  override func layout() {
    super.layout()
    if lastWidth != bounds.width { redraw(runningChanged: true, selectionChanged: true) }
  }

  func update(running: [CGFloat], selected: SidebarSweep?) {
    let runningChanged = running != self.running
    let selectionChanged = selected != self.selected
    guard runningChanged || selectionChanged else { return }
    self.running = running
    self.selected = selected
    redraw(runningChanged: runningChanged, selectionChanged: selectionChanged)
  }

  private func redraw(runningChanged: Bool, selectionChanged: Bool) {
    lastWidth = bounds.width
    CATransaction.begin()
    defer { CATransaction.commit() }
    CATransaction.setDisableActions(true)
    if runningChanged { draw(pulse, to: running) }
    if selectionChanged {
      sweep.sublayers = nil
      if let selected, CACurrentMediaTime() < selected.start + SidebarSweep.duration {
        draw(sweep, to: [selected.y], start: selected.start)
      }
    }
  }

  private func draw(
    _ host: CALayer, to ends: [CGFloat], start selectionStart: CFTimeInterval? = nil
  ) {
    let repeating = selectionStart == nil
    host.sublayers = nil
    guard let bottom = ends.max(), bottom >= 7, bounds.width > 5 else { return }
    let track = CGRect(x: 4, y: 0, width: bounds.width - 5, height: bottom + 4)
    let path = CGMutablePath()
    for y in ends {
      path.addPath(SidebarBranch(last: true, elbow: y).path(in: track).cgPath)
    }
    host.frame = CGRect(x: 0, y: 0, width: bounds.width, height: track.height)
    let pitch: CGFloat = repeating ? 88 : bottom + bounds.width + 40
    let duration = repeating ? Self.period : SidebarSweep.duration
    let now = CACurrentMediaTime()
    let start = selectionStart ?? (now - now.truncatingRemainder(dividingBy: duration))

    // Align the tips of the soft trail and its bright leading edge.
    for (length, width, alpha) in [(18.0, 3.0, 0.24), (9.0, 2.0, 0.72), (1.0, 3.0, 1.0)] {
      let ink = CAShapeLayer()
      ink.frame = host.bounds
      ink.contentsScale = window?.backingScaleFactor ?? 2
      ink.path = path
      ink.fillColor = nil
      ink.strokeColor =
        NSColor(
          srgbRed: length == 1 ? 0.91 : 0.39, green: 1, blue: 0.98, alpha: alpha
        ).cgColor
      ink.lineWidth = width
      ink.lineCap = .round
      ink.lineDashPattern = [NSNumber(value: length), NSNumber(value: pitch - length)]
      ink.lineDashPhase = length + 3
      host.addSublayer(ink)
      let travel = CABasicAnimation(keyPath: "lineDashPhase")
      travel.fromValue = length + 3
      travel.toValue = length + 3 - pitch
      travel.duration = duration
      travel.repeatCount = repeating ? .infinity : 1
      travel.beginTime = ink.convertTime(start, from: nil)
      travel.timingFunction = CAMediaTimingFunction(name: repeating ? .linear : .easeOut)
      ink.add(travel, forKey: "flow")
    }
  }
}
