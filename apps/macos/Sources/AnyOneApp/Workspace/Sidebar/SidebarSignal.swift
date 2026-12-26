import AppKit
import QuartzCore
import SwiftUI

/// Project order and identity are independent of which sessions need attention.
/// The same reason stays on the card when the project is collapsed.
struct BridgePoint: Equatable, Identifiable {
  enum Status {
    case quiet, working, waiting, completed, alert, error

    var color: Color {
      switch self {
      case .quiet: Theme.muted.color
      case .working: Theme.highlight.color
      case .waiting, .alert: Theme.amber.color
      case .completed: Theme.success.color
      case .error: Theme.error.color
      }
    }
  }

  let id: Int64
  let name: String
  let root: String
  let status: Status
  let detail: String
  var help: String { "\(name) · \(detail)\n\(WorkspaceDirectory.display(root))" }

  init(_ group: WorkspaceSidebarContent.Group) {
    id = group.id
    name = group.name
    root = group.root
    let sessions = group.sessions
    let requests = sessions.lazy.filter { $0.activity == .waiting }
    let errors = sessions.lazy.filter { !$0.displaced && $0.status.failed }.count
    let unread = sessions.lazy.filter { $0.activity == .completed }.count
    let working = sessions.lazy.filter { $0.activity == .working }.count
    if let request = requests.first {
      status = .waiting
      detail =
        requests.allSatisfy { $0.status == request.status }
        ? "\(requests.count) 项\(request.status.text)"
        : "\(request.status.text)等 \(requests.count) 项"
    } else if errors > 0 {
      status = .error
      detail = "\(errors) 个会话出错"
    } else if group.warning != nil {
      status = .alert
      detail = "\(group.sessions.reduce(0) { $0 + $1.warningCount }) 条子调用告警"
    } else if unread > 0 {
      status = .completed
      detail = "\(unread) 个结果未读"
    } else if working > 0 {
      status = .working
      detail = "\(working) 个会话运行中"
    } else {
      status = .quiet
      detail = sessions.isEmpty ? "暂无会话" : "\(sessions.count) 个会话"
    }
  }
}

struct SidebarArch {
  static let targetSize: CGFloat = 22
  let width: CGFloat
  var height: CGFloat = 96
  private let rise: CGFloat = 12
  private var apex: CGFloat { height - rise - Self.targetSize / 2 }
  private let margin: CGFloat = 16
  private var span: CGFloat { max(0, width - margin * 2) }
  var capacity: Int { min(16, Int(span / Self.targetSize)) }

  func point(at t: CGFloat) -> CGPoint {
    let distance = 2 * t - 1
    return CGPoint(x: margin + span * t, y: apex + rise * distance * distance)
  }

  var path: CGPath {
    let path = CGMutablePath()
    path.move(to: point(at: 0))
    path.addQuadCurve(to: point(at: 1), control: CGPoint(x: width / 2, y: apex - rise))
    return path
  }

  // Reserve the last three slots for a single menu. The prefix never
  // reorders when a state or the number of hidden projects changes.
  func visibleCount(_ count: Int) -> Int {
    count <= capacity ? count : max(0, capacity - 3)
  }

  func target(index: Int, count: Int) -> CGRect {
    let visible = visibleCount(count)
    let overflow = count > visible
    let slots = overflow ? visible + 3 : visible
    let step = max(Self.targetSize, span / (CGFloat(slots) + 1.4))
    let isMenu = overflow && index == visible
    let centerX =
      self.width / 2 + (CGFloat(index) + (isMenu ? 1.5 : 0.5) - CGFloat(slots) / 2) * step
    let center = point(at: (centerX - margin) / max(1, span))
    let width = isMenu ? step * 3 : min(34, step)
    return CGRect(
      x: center.x - width / 2, y: center.y - Self.targetSize / 2,
      width: width, height: Self.targetSize)
  }
}

struct SidebarSignal: View {
  let points: [BridgePoint]
  let selected: Int64?
  let animate: Bool
  let visit: (BridgePoint) -> Void

  var body: some View {
    GeometryReader { proxy in
      let arch = SidebarArch(width: proxy.size.width, height: proxy.size.height)
      let visible = arch.visibleCount(points.count)
      let hidden = points.dropFirst(visible)
      ZStack(alignment: .topLeading) {
        ArchView(
          working: points.contains { $0.status == .working },
          waiting: points.contains { $0.status == .waiting }, animate: animate
        )
        .allowsHitTesting(false).accessibilityHidden(true)
        ForEach(Array(points.prefix(visible).enumerated()), id: \.element.id) { index, point in
          let target = arch.target(index: index, count: points.count)
          let active = point.id == selected
          Button {
            visit(point)
          } label: {
            marker(point.status)
              .frame(width: 12, height: 12)
              .background(Theme.flatSidebar.color, in: Circle())
              .overlay {
                if active { Circle().stroke(point.status.color, lineWidth: 1).padding(-2.5) }
              }
              .frame(width: target.width, height: target.height)
              .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel(point.help)
          .accessibilityHint("展开并定位项目，保留当前会话")
          .help("定位项目 \(point.help)")
          .accessibilityAddTraits(active ? .isSelected : [])
          .position(x: target.midX, y: target.midY)
        }
        if !hidden.isEmpty {
          let target = arch.target(index: visible, count: points.count)
          let active = hidden.contains { $0.id == selected }
          Menu {
            ForEach(hidden) { point in
              Button {
                visit(point)
              } label: {
                if point.id == selected {
                  Label("\(point.name) · \(point.detail)", systemImage: "checkmark")
                } else {
                  Text(verbatim: "\(point.name) · \(point.detail)")
                }
              }
              .help(point.help)
            }
          } label: {
            Text("其余 \(hidden.count) 项")
              .font(.system(size: 11, weight: .medium).monospacedDigit())
          }
          .menuStyle(.borderlessButton)
          .menuIndicator(.hidden)
          .fixedSize()
          .frame(width: target.width, height: target.height)
          .background(Theme.panel.color, in: Capsule())
          .overlay(Capsule().strokeBorder(active ? Theme.link.color : Theme.separator.color))
          .contentShape(Rectangle())
          .accessibilityHint("选择要定位的项目")
          .accessibilityAddTraits(active ? .isSelected : [])
          .position(x: target.midX, y: target.midY)
        }
      }
      .frame(width: proxy.size.width, height: proxy.size.height)
    }
  }

  @ViewBuilder private func marker(_ status: BridgePoint.Status) -> some View {
    let color = status.color
    switch status {
    case .working:
      Circle().fill(color).frame(width: 9, height: 9)
    case .waiting, .alert, .error:
      RoundedRectangle(cornerRadius: 2).fill(color)
        .frame(width: 10, height: 10).rotationEffect(.degrees(45))
    case .completed:
      Image(systemName: "checkmark.circle.fill")
        .font(.system(size: 12, weight: .medium))
        .foregroundStyle(Theme.panel.color, color)
    case .quiet:
      Circle().fill(Theme.panel.color).strokeBorder(color, lineWidth: 1.5)
        .frame(width: 8, height: 8)
    }
  }
}

private struct ArchView: NSViewRepresentable {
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
  private var working = false
  private var waiting = false

  override var isFlipped: Bool { true }
  override func hitTest(_ point: NSPoint) -> NSView? { nil }

  override init(frame frameRect: NSRect) {
    super.init(frame: frameRect)
    wantsLayer = true
    setAccessibilityElement(false)
    for stroke in [rail, light] {
      stroke.contentsScale = 2
      stroke.fillColor = nil
      stroke.lineCap = .round
      layer?.addSublayer(stroke)
    }
    rail.lineWidth = 0.8
    light.lineWidth = 1.5
    light.shadowRadius = 2
    light.shadowOpacity = 0.6
    light.shadowOffset = .zero
    light.lineDashPattern = [12, 120]
    light.isHidden = true
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidChangeEffectiveAppearance() {
    super.viewDidChangeEffectiveAppearance()
    effectiveAppearance.performAsCurrentDrawingAppearance {
      update(working: working, waiting: waiting, animate: !light.isHidden)
    }
  }

  func update(working: Bool, waiting: Bool, animate: Bool) {
    CATransaction.begin()
    defer { CATransaction.commit() }
    CATransaction.setDisableActions(true)
    self.working = working
    self.waiting = waiting
    rail.strokeColor =
      Theme.connector.native.withAlphaComponent(working || waiting ? 0.68 : 0.48).cgColor
    light.strokeColor = Theme.highlight.native.cgColor
    light.shadowColor = light.strokeColor
    guard working && animate else {
      light.removeAnimation(forKey: "flow")
      light.isHidden = true
      return
    }
    guard light.isHidden else { return }
    light.isHidden = false
    let flow = CABasicAnimation(keyPath: "lineDashPhase")
    flow.fromValue = 0
    flow.toValue = -132
    flow.duration = SidebarFlowView.period
    flow.preferredFrameRateRange = SidebarFlowView.ambientRate
    flow.repeatCount = .infinity
    flow.timingFunction = CAMediaTimingFunction(name: .linear)
    light.add(flow, forKey: "flow")
  }

  override func layout() {
    super.layout()
    CATransaction.begin()
    defer { CATransaction.commit() }
    CATransaction.setDisableActions(true)
    let path = SidebarArch(width: bounds.width, height: bounds.height).path
    for stroke in [rail, light] {
      stroke.frame = bounds
      stroke.path = path
    }
  }
}
