import SwiftUI

struct WorkspaceTitleBar: View, Equatable {
  var project: String?
  var agent: String?
  var model: String?
  var effort: String?

  var body: some View {
    GeometryReader { geometry in
      ZStack {
        Rectangle()
          .fill(.white.opacity(0.08))
          .frame(height: 1)
          .frame(maxHeight: .infinity, alignment: .bottom)
        if let project {
          Text(project)
            .font(.system(size: 12, weight: .semibold))
            .foregroundStyle(Color(red: 0.78, green: 0.85, blue: 0.94))
            .lineLimit(1)
            .frame(width: max(0, geometry.size.width * 0.32 - 116), alignment: .leading)
            .padding(.leading, 116)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        if let agent {
          HStack(spacing: 7) {
            Image(systemName: AgentAppearance.symbol(agent))
              .accessibilityLabel(AgentAppearance.name(agent))
            if let model, !model.isEmpty {
              Text(model).lineLimit(1)
            }
            if let effort, !effort.isEmpty {
              Text(effort.uppercased())
                .font(.system(size: 9, weight: .bold, design: .monospaced))
                .padding(.horizontal, 5)
                .padding(.vertical, 2)
                .background(.white.opacity(0.09), in: RoundedRectangle(cornerRadius: 4))
                .layoutPriority(1)
            }
          }
          .font(.system(size: 12, weight: .semibold))
          .foregroundStyle(Color(red: 0.67, green: 0.81, blue: 1))
          .padding(.horizontal, 12)
          .frame(height: 26)
          .background(.white.opacity(0.05), in: Capsule())
          .overlay(Capsule().strokeBorder(.white.opacity(0.14)))
          .frame(maxWidth: geometry.size.width * 0.35)
        }
      }
      .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
  }
}

enum AgentAppearance {
  static let kinds = ["claude", "codex", "agy", "pi", "shell"]

  static func symbol(_ kind: String) -> String {
    switch kind {
    case "claude": "asterisk"
    case "codex": "chevron.left.forwardslash.chevron.right"
    case "agy": "triangle"
    case "pi": "circle.hexagongrid"
    default: "terminal"
    }
  }

  static func name(_ kind: String) -> String { kind == "shell" ? "终端" : kind }
}
