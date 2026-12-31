import SwiftUI

enum SidebarAppearance {
  static let row = RoundedRectangle(cornerRadius: DesignTokens.Radius.row, style: .continuous)
  static let projectCard = RoundedRectangle(
    cornerRadius: DesignTokens.Radius.card, style: .continuous)
  static let sessionHeight: CGFloat = DesignTokens.SidebarGeometry.sessionSlotHeight
  static let projectHeader: CGFloat = DesignTokens.SidebarGeometry.cardHeaderHeight
  static let sessionInset: CGFloat = DesignTokens.SidebarGeometry.sessionInset
  static let sessionIconInset = DesignTokens.SidebarGeometry.iconLeading

  static let inset: CGFloat = 9
  static let compactWidth: CGFloat = 280

  private static let folderColors = [
    DesignTokens.Semantic.action, DesignTokens.Semantic.project, DesignTokens.Semantic.pi,
    DesignTokens.Semantic.waiting, DesignTokens.Semantic.success,
  ]
  static func folderColor(_ id: Int64) -> Color {
    folderColors[Int(id.magnitude % UInt64(folderColors.count))].color
  }
}

struct SidebarAgentMark: View {
  let agent: String
  var compact = false

  var body: some View {
    let box: CGFloat =
      compact
      ? DesignTokens.SidebarGeometry.subcallIconSize
      : DesignTokens.SidebarGeometry.iconSize
    AgentIcon(agent: agent, size: box)
      .accessibilityHidden(true)
  }
}

/// Tactile hover & press plate without foreground opacity washout.
struct SidebarRowStyle: ButtonStyle {
  let radius: CGFloat
  var leadingInset: CGFloat = 0
  @State private var hovering = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(\.isEnabled) private var isEnabled

  func makeBody(configuration: Configuration) -> some View {
    let pressed = configuration.isPressed && isEnabled
    let hovered = hovering && isEnabled
    configuration.label
      .overlay {
        RoundedRectangle(cornerRadius: radius, style: .continuous)
          .fill(
            pressed
              ? DesignTokens.Fill.rowPressed.color
              : hovered ? DesignTokens.Fill.rowHover.color : .clear
          )
          .padding(.leading, leadingInset)
          .allowsHitTesting(false)
          .animation(
            MotionTokens.animation(pressed ? .press : .hover, reduceMotion: reduceMotion),
            value: pressed ? 2 : (hovered ? 1 : 0))
      }
      .scaleEffect(pressed && !reduceMotion ? MotionTokens.rowPressScale : 1)
      .animation(MotionTokens.animation(.press, reduceMotion: reduceMotion), value: pressed)
      .onHover { hovering = $0 }
  }
}

/// Solid primary action button harmonized with `DesignTokens.Semantic.accent`.
struct ProminentActionStyle: ButtonStyle {
  var radius: CGFloat = DesignTokens.Radius.control
  @State private var hovering = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(\.isEnabled) private var isEnabled

  func makeBody(configuration: Configuration) -> some View {
    let pressed = configuration.isPressed && isEnabled
    let hovered = hovering && isEnabled
    let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
    configuration.label
      .foregroundStyle(DesignTokens.Text.onAccent.color)
      .background {
        shape.fill(DesignTokens.Semantic.accent.color)
          .overlay {
            if pressed {
              shape.fill(Color.black.opacity(0.14))
            } else if hovered {
              shape.fill(Color.white.opacity(0.10))
            }
          }
          .animation(
            MotionTokens.animation(pressed ? .press : .hover, reduceMotion: reduceMotion),
            value: pressed ? 2 : (hovered ? 1 : 0))
      }
      .opacity(isEnabled ? 1 : 0.45)
      .scaleEffect(pressed && !reduceMotion ? MotionTokens.buttonPressScale : 1)
      .animation(MotionTokens.animation(.press, reduceMotion: reduceMotion), value: pressed)
      .onHover { hovering = $0 }
  }
}

/// The spine spans the whole group, including any expanded child rows.
/// Its elbow meets the center of the parent, independent of the group height.
struct SidebarBranch: Shape {
  let last: Bool
  var elbow: CGFloat?
  var curveRadius: CGFloat = DesignTokens.SidebarGeometry.elbowRadius

  func path(in rect: CGRect) -> Path {
    let y = elbow ?? rect.midY
    let x = rect.minX + 0.5
    let curve = min(curveRadius, y - rect.minY, rect.width)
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

/// Animate only the first presentation of an actual new session. The
/// keyboard binding never waits for either the branch or the mark.
struct SessionArrival: ViewModifier {
  let enabled: Bool
  let mark: Bool
  @State private var settled = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  func body(content: Content) -> some View {
    let entering = enabled && !settled && !reduceMotion
    return
      content
      .opacity(entering ? 0.15 : 1)
      .scaleEffect(
        x: entering && mark ? 0.86 : 1, y: entering ? (mark ? 0.86 : 0.12) : 1,
        anchor: mark ? .center : .top
      )
      .offset(x: entering && mark ? -4 : 0)
      .onAppear {
        guard entering else { return }
        let duration = mark ? MotionTokens.markDuration : MotionTokens.connectorDuration
        withAnimation(.easeOut(duration: duration).delay(mark ? MotionTokens.markDelay : 0)) {
          settled = true
        }
      }
  }
}
