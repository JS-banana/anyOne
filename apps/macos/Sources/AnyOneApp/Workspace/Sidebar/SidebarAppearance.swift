import SwiftUI

enum SidebarAppearance {
  static let row = RoundedRectangle(cornerRadius: 8, style: .continuous)
  static let projectCard = RoundedRectangle(cornerRadius: 13, style: .continuous)
  static let sessionHeight: CGFloat = 53
  static let projectHeader: CGFloat = 38
  static let sessionInset: CGFloat = 8
  static let ease = Animation.easeInOut(duration: 0.19)
  static let connector = Theme.connector.color
  static let amber = Theme.amber.color
  static let highlight = Theme.highlight.color

  static func inset(for width: CGFloat) -> CGFloat { width < 300 ? 8 : 12 }

  private static let folderColors = [
    Theme.success, Theme.highlight, Theme.link, Theme.pi, Theme.amber,
  ]
  static func folderColor(_ id: Int64) -> Color {
    folderColors[Int(id.magnitude % UInt64(folderColors.count))].color
  }

  static func accent(_ project: Int64) -> Color {
    Theme.projectAccents[Int(project.magnitude % UInt64(Theme.projectAccents.count))]
  }

  static func tint(_ agent: String) -> Color {
    switch agent {
    case "claude": Theme.claude.color
    case "codex": Theme.codex.color
    case "agy": Theme.agy.color
    case "pi": Theme.pi.color
    default: Theme.shell.color
    }
  }
}

struct SidebarAgentMark: View {
  let agent: String
  var compact = false

  var body: some View {
    let box: CGFloat = compact ? 18 : 26
    AgentIcon(agent: agent, size: AgentAppearance.sidebarSize(agent, compact: compact))
      .frame(width: box, height: box)
      .accessibilityHidden(true)
  }
}

struct SidebarRowStyle: ButtonStyle {
  let radius: CGFloat
  @State private var hovering = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .background {
        RoundedRectangle(cornerRadius: radius, style: .continuous)
          .fill(.primary.opacity(configuration.isPressed ? 0.11 : hovering ? 0.055 : 0))
          .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: hovering)
      }
      .opacity(configuration.isPressed ? 0.82 : 1)
      .onHover { hovering = $0 }
  }
}

/// The spine spans the whole group, including any expanded child rows.
/// Its elbow meets the center of the parent, independent of the group height.
struct SidebarBranch: Shape {
  let last: Bool
  var elbow: CGFloat?

  func path(in rect: CGRect) -> Path {
    let y = elbow ?? rect.midY
    let x = rect.minX + 0.5
    let curve = min(7, y - rect.minY, rect.width)
    var path = Path()
    path.move(to: CGPoint(x: x, y: rect.minY))
    path.addLine(to: CGPoint(x: x, y: y - curve))
    path.addQuadCurve(
      to: CGPoint(x: x + curve, y: y), control: CGPoint(x: x, y: y))
    path.addLine(to: CGPoint(x: rect.maxX, y: y))
    if !last {
      path.move(to: CGPoint(x: x, y: y - curve))
      path.addLine(to: CGPoint(x: x, y: rect.maxY))
    }
    return path
  }
}
