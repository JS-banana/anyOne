import AppKit
import CAnyoneCore
import QuartzCore
import SwiftUI

/// Apply the same ordering as the project list, including collapsed projects.
/// A grouped point cycles through its members in that order.
struct BridgePoint: Equatable, Identifiable {
  enum Status: Hashable {
    case quiet, working, waiting, completed, error

    var color: Color {
      switch self {
      case .quiet: Theme.muted.color
      case .working: Theme.highlight.color
      case .waiting: Theme.amber.color
      case .completed: Theme.success.color
      case .error: Theme.error.color
      }
    }
  }

  struct Member: Equatable {
    let id: UUID
    let name: String
    let status: Status
  }

  let status: Status
  let members: [Member]
  var id: UUID { members[0].id }
  var help: String { members.map(\.name).joined(separator: "\n") }

  private init(_ members: [Member]) {
    status = members[0].status
    self.members = members
  }

  static func group(_ members: [Member], capacity: Int) -> [Self] {
    if members.count <= capacity { return members.map { Self([$0]) } }
    let groups = Dictionary(grouping: members, by: \.status)
    var seen = Set<Status>()
    return members.compactMap { member in
      guard seen.insert(member.status).inserted, let matches = groups[member.status] else {
        return nil
      }
      return Self(matches)
    }
  }

  func target(after selected: UUID?) -> UUID? {
    WorkspacePresentation.cycle(members.map(\.id), from: selected, by: 1)
  }
}

extension BridgePoint.Member {
  init?(
    session: WorkspaceSnapshot.Session, project: String, index: Int, title: String,
    status: WorkspaceSessionStatus
  ) {
    guard session.displayedAgent != "shell", !session.displaced,
      WorkspacePresentation.isLive(session)
    else { return nil }
    id = session.id
    name = [project, title, status.text, "项目内第 \(index + 1) 项"].joined(separator: " · ")
    if status.needsInput {
      self.status = .waiting
    } else if status.running {
      self.status = .working
    } else if session.displayedStatus == AnyoneError.rawValue {
      self.status = .error
    } else if status.unreadResult {
      self.status = .completed
    } else {
      self.status = .quiet
    }
  }
}

struct SidebarArch {
  static let targetSize: CGFloat = 22
  let width: CGFloat
  var height: CGFloat = 129
  private let rise: CGFloat = 24
  private var apex: CGFloat { height - rise - 12 }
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

  func target(index: Int, count: Int) -> CGRect {
    let center = point(at: (CGFloat(index) + 0.5) / CGFloat(count))
    let width = min(34, span / CGFloat(count))
    return CGRect(
      x: center.x - width / 2, y: center.y - Self.targetSize / 2,
      width: width, height: Self.targetSize)
  }
}

struct SidebarSignal: View {
  let members: [BridgePoint.Member]
  let selected: UUID?
  let animate: Bool
  let visit: (BridgePoint) -> Void

  var body: some View {
    GeometryReader { proxy in
      let arch = SidebarArch(width: proxy.size.width, height: proxy.size.height)
      let points = BridgePoint.group(members, capacity: arch.capacity)
      let count = points.count
      ZStack(alignment: .topLeading) {
        ArchView(
          working: points.contains { $0.status == .working },
          waiting: points.contains { $0.status == .waiting }, animate: animate
        )
        .allowsHitTesting(false).accessibilityHidden(true)
        ForEach(Array(points.enumerated()), id: \.element.id) { index, point in
          let target = arch.target(index: index, count: count)
          let active = point.members.contains { $0.id == selected }
          let amount = point.members.count
          let color = point.status.color
          Button {
            visit(point)
          } label: {
            Group {
              if amount == 1 {
                Circle().fill(color)
                  .frame(width: 7, height: 7)
                  .overlay { if active { Circle().stroke(color, lineWidth: 1).padding(-2) } }
                  .shadow(color: point.status == .working ? color.opacity(0.7) : .clear, radius: 3)
              } else {
                Text(amount > 99 ? "99+" : String(amount))
                  .font(.system(size: 11, weight: .semibold).monospacedDigit())
                  .foregroundStyle(color)
                  .padding(.horizontal, 4).frame(minWidth: 19, minHeight: 17)
                  .background(Theme.panel.color, in: Capsule())
                  .overlay(Capsule().strokeBorder(color.opacity(active ? 1 : 0.6)))
              }
            }
            .frame(width: target.width, height: target.height)
            .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel(point.help)
          .accessibilityHint(amount == 1 ? "定位会话" : "点按可循环定位这 \(amount) 个会话")
          .help(amount == 1 ? point.help : "点按依次定位 \(amount) 个会话\n\(point.help)")
          .accessibilityAddTraits(active ? .isSelected : [])
          .position(x: target.midX, y: target.midY)
        }
      }
      .frame(width: proxy.size.width, height: proxy.size.height)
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
    rail.lineWidth = 1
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
    let tint = working ? Theme.highlight : waiting ? Theme.amber : Theme.connector
    rail.strokeColor = tint.native.withAlphaComponent(working || waiting ? 0.72 : 0.6).cgColor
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
