import SwiftUI

enum SidebarAppearance {
  static let card = RoundedRectangle(cornerRadius: 10, style: .continuous)
  static let row = RoundedRectangle(cornerRadius: 8, style: .continuous)
  static let sessionHeight: CGFloat = 56
  static let connector = Color(red: 0.40, green: 0.54, blue: 0.71)
  static let highlight = Color(red: 0.43, green: 0.86, blue: 0.87)
  private static let accents: [UInt32] = [0x9bdcc5, 0x88c8fa, 0xe9aecf, 0xbca7fb, 0xf2bd92]

  static func color(_ rgb: UInt32) -> Color {
    Color(
      red: Double((rgb >> 16) & 0xff) / 255,
      green: Double((rgb >> 8) & 0xff) / 255,
      blue: Double(rgb & 0xff) / 255)
  }

  static func accent(_ project: Int64) -> Color {
    color(accents[Int(project.magnitude % UInt64(accents.count))])
  }

  static func tint(_ agent: String) -> Color {
    switch agent {
    case "claude": color(0xf69b76)
    case "codex": color(0x8bddc6)
    case "agy": color(0x8abaff)
    case "pi": color(0xc6aaff)
    default: color(0xbac6d9)
    }
  }
}

struct SidebarAgentMark: View {
  let agent: String
  var compact = false

  var body: some View {
    let tint = SidebarAppearance.tint(agent)
    let shape = RoundedRectangle(cornerRadius: compact ? 5 : 7, style: .continuous)
    let size: CGFloat = compact ? 19 : 26
    Group {
      switch agent {
      case "agy":
        let width: CGFloat = compact ? 12 : 16
        Path { path in
          path.move(to: CGPoint(x: 0, y: width * 0.72))
          path.addCurve(
            to: CGPoint(x: width, y: width * 0.72),
            control1: CGPoint(x: width * 0.45, y: width * 0.68),
            control2: CGPoint(x: width * 0.34, y: -width * 0.98))
        }
        .stroke(
          LinearGradient(
            colors: [SidebarAppearance.highlight, tint, .pink, .orange, tint],
            startPoint: .leading, endPoint: .trailing),
          style: StrokeStyle(lineWidth: compact ? 2.3 : 3, lineCap: .round)
        )
        .frame(width: width, height: width * 0.8)
      case "pi":
        Text("π").font(.system(size: compact ? 14 : 18, weight: .semibold, design: .rounded))
      default:
        Image(systemName: AgentAppearance.symbol(agent))
          .font(.system(size: compact ? 10 : 13, weight: .semibold))
      }
    }
    .foregroundStyle(tint)
    .frame(width: size, height: size)
    .background(tint.opacity(0.08), in: shape)
    .overlay(shape.strokeBorder(tint.opacity(0.18)))
    .accessibilityHidden(true)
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
