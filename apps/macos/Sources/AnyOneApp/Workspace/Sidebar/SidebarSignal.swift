import SwiftUI

/// Project order and identity are independent of which sessions need attention.
/// The same reason stays on the card when the project is collapsed.
struct BridgePoint: Equatable, Identifiable {
  enum Status {
    case quiet, working, waiting, completed, alert, error

    var color: Color {
      switch self {
      case .quiet: DesignTokens.Text.tertiary.color
      case .working: DesignTokens.Semantic.running.color
      case .waiting, .alert: DesignTokens.Semantic.waiting.color
      case .completed: DesignTokens.Semantic.success.color
      case .error: DesignTokens.Semantic.error.color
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
    let requests = sessions.lazy.filter { $0.reason == .request }
    let errors = sessions.lazy.filter { !$0.displaced && $0.status.failed && $0.unread }.count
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
  private let rise: CGFloat = 6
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

/// Calm luminous horizon curve drawn beneath the centered companion mark.
struct SidebarHorizon: View {
  var body: some View {
    GeometryReader { proxy in
      let arch = SidebarArch(width: proxy.size.width, height: proxy.size.height)
      Path(arch.path)
        .stroke(
          LinearGradient(
            colors: [
              .clear, DesignTokens.Stroke.tree.color.opacity(0.65),
              DesignTokens.Stroke.tree.color.opacity(0.65), .clear,
            ], startPoint: .leading, endPoint: .trailing),
          lineWidth: 0.75)
    }
    .allowsHitTesting(false)
    .accessibilityHidden(true)
  }
}

struct SidebarSignal: View {
  let points: [BridgePoint]
  let selected: Int64?
  let visit: (BridgePoint) -> Void

  var body: some View {
    GeometryReader { proxy in
      let arch = SidebarArch(width: proxy.size.width, height: proxy.size.height)
      let visible = arch.visibleCount(points.count)
      let hidden = points.dropFirst(visible)
      ZStack(alignment: .topLeading) {
        SidebarHorizon()
        ForEach(Array(points.prefix(visible).enumerated()), id: \.element.id) { index, point in
          let target = arch.target(index: index, count: points.count)
          let active = point.id == selected
          ArchMarkerButton(point: point, active: active, target: target) {
            visit(point)
          }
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
          .background(DesignTokens.Surface.elevated.color, in: Capsule())
          .overlay(
            Capsule().strokeBorder(
              active ? DesignTokens.Semantic.accent.color : DesignTokens.Stroke.hairline.color,
              lineWidth: 0.75)
          )
          .contentShape(Rectangle())
          .accessibilityHint("选择要定位的项目")
          .accessibilityAddTraits(active ? .isSelected : [])
          .position(x: target.midX, y: target.midY)
        }
      }
      .frame(width: proxy.size.width, height: proxy.size.height)
    }
  }
}

private struct ArchMarkerButton: View {
  let point: BridgePoint
  let active: Bool
  let target: CGRect
  let action: () -> Void
  @State private var hovering = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    Button(action: action) {
      marker(point.status)
        .frame(width: 12, height: 12)
        .background(DesignTokens.Surface.signalBase.color, in: Circle())
        .overlay {
          if active {
            Circle()
              .stroke(
                (point.status == .quiet
                  ? DesignTokens.Semantic.accent.color : point.status.color).opacity(0.85),
                lineWidth: 1
              )
              .padding(point.status == .quiet ? 1 : -1.5)
              .animation(
                MotionTokens.animation(.selection, reduceMotion: reduceMotion), value: active)
          } else if hovering {
            Circle()
              .stroke(point.status.color.opacity(0.38), lineWidth: 1)
              .padding(point.status == .quiet ? 0.5 : -1.5)
          }
        }
        .scaleEffect(hovering && !reduceMotion ? 1.16 : 1)
        .animation(MotionTokens.animation(.hover, reduceMotion: reduceMotion), value: hovering)
        .frame(width: target.width, height: target.height)
        .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .onHover { hovering = $0 }
    .accessibilityLabel(point.help)
    .accessibilityHint("展开并定位项目，保留当前会话")
    .help("定位项目 \(point.help)")
    .accessibilityAddTraits(active ? .isSelected : [])
  }

  @ViewBuilder private func marker(_ status: BridgePoint.Status) -> some View {
    let color = status.color
    switch status {
    case .working:
      Circle().fill(color).frame(width: 8, height: 8)
    case .waiting, .alert, .error:
      RoundedRectangle(cornerRadius: 2).fill(color)
        .frame(width: 8.5, height: 8.5).rotationEffect(.degrees(45))
    case .completed:
      Image(systemName: "checkmark.circle.fill")
        .font(.system(size: 11.5, weight: .medium))
        .foregroundStyle(DesignTokens.Surface.chrome.color, color)
    case .quiet:
      Circle().fill(DesignTokens.Text.secondary.color.opacity(0.75)).frame(width: 4.5, height: 4.5)
    }
  }
}
