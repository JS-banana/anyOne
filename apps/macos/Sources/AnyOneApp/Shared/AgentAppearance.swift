import AppKit
import SwiftUI

enum AgentAppearance {
  static let kinds = ["claude", "codex", "agy", "pi", "shell"]

  static func name(_ kind: String) -> String {
    switch kind {
    case "codex": "Codex"
    case "claude": "Claude"
    case "shell": "终端"
    default: kind
    }
  }

  static func effortBadge(kind: String, model: String?, effort: String?) -> String? {
    // Some agy IDs already carry the selected effort as a suffix.
    if kind == "agy", let effort,
      model?.lowercased().hasSuffix("-" + effort.lowercased()) == true
    {
      return nil
    }
    return effort
  }

  static func displayedModel(_ model: String?, showing effort: String?) -> String? {
    guard let model, let effort else { return model }
    let suffix = " (\(effort))"
    guard model.count > suffix.count,
      model.suffix(suffix.count).caseInsensitiveCompare(suffix) == .orderedSame
    else { return model }
    return String(model.dropLast(suffix.count))
  }

  // Only shorten names with a known structure. Arbitrary custom IDs are displayable verbatim.
  static func modelName(_ value: String, agent: String) -> String {
    if let family = LaunchSuggestions.family(kind: agent, model: value) { return family.name }
    if value.hasPrefix("gpt-"), agent == "codex" || agent == "pi" {
      let parts = value.dropFirst(4).split(separator: "-")
      if let version = parts.first, version.first?.isNumber == true {
        return (["GPT-\(version)"] + parts.dropFirst().map { $0.capitalized }).joined(
          separator: " ")
      }
    }
    if agent == "claude", ["opus", "sonnet", "haiku"].contains(value) { return value.capitalized }
    return value
  }

  static func tint(_ kind: String) -> Theme.Tone {
    switch kind {
    case "claude": Theme.claude
    case "codex": Theme.codex
    case "agy": Theme.agy
    case "pi": Theme.pi
    default: Theme.shell
    }
  }

  // Balance solid glyphs (Codex cloud, Pi) against open strokes while ensuring
  // parent session marks (25pt tiled) clearly outweigh subcall marks (16pt untiled).
  static func glyphSize(_ kind: String, in box: CGFloat) -> CGFloat {
    let solid = kind == "codex" || kind == "pi"
    if box >= 22 {
      return (box * (solid ? 0.625 : 0.67)).rounded()
    }
    return (box * (solid ? 0.75 : 0.82)).rounded()
  }

  static func asset(_ kind: String) -> String {
    switch kind {
    case "claude": "AgentClaude"
    case "codex": "AgentCodex"
    case "agy": "AgentAgy"
    case "pi": "AgentPi"
    default: "AgentShell"
    }
  }

  @MainActor
  static func menuImage(_ kind: String) -> NSImage? {
    // Keep the original asset's size for other menus and window scale factors.
    guard let icon = Bundle.module.image(forResource: asset(kind))?.copy() as? NSImage else {
      return nil
    }
    icon.size = NSSize(width: 16, height: 16)
    guard kind != "codex" && kind != "agy" else { return icon }
    let ink = tint(kind).native
    let colored = NSImage(size: icon.size, flipped: false) { rect in
      icon.draw(in: rect)
      ink.setFill()
      rect.fill(using: .sourceIn)
      return true
    }
    colored.cacheMode = .never
    return colored
  }
}

struct AgentIcon: View {
  let agent: String
  let size: CGFloat
  @Environment(\.colorSchemeContrast) private var contrast

  var body: some View {
    let ink = AgentAppearance.tint(agent).color
    let glyph = AgentAppearance.glyphSize(agent, in: size)
    let increased = Theme.contrast(contrast) == .increased
    return ZStack {
      if size >= 22 {
        let tile = RoundedRectangle(cornerRadius: (size * 0.25).rounded(), style: .continuous)
        tile.fill(DesignTokens.Surface.iconTile.color)
          .overlay {
            if increased {
              tile.strokeBorder(DesignTokens.Stroke.control.color, lineWidth: 0.75)
            }
          }
      }
      Image(AgentAppearance.asset(agent), bundle: .module)
        .renderingMode(agent == "codex" || agent == "agy" ? .original : .template)
        .resizable()
        .scaledToFit()
        .foregroundStyle(ink)
        .frame(width: glyph, height: glyph)
    }
    .frame(width: size, height: size)
    .accessibilityElement(children: .ignore)
    .accessibilityLabel(AgentAppearance.name(agent))
  }
}

/// Crisp vector git-branch mark matching One's refined 1.35pt node-and-arc geometry.
struct GitBranchIcon: View {
  var size: CGFloat = 11

  var body: some View {
    Image("GitBranchMark", bundle: .module)
      .renderingMode(.template)
      .resizable()
      .scaledToFit()
      .frame(width: size, height: size)
      .accessibilityHidden(true)
  }
}

/// Open `>_` terminal mark matching the optical stroke weight of `plus` and `ellipsis`.
struct ShellActionIcon: View {
  var size: CGFloat = 11.5

  var body: some View {
    Image("AgentShell", bundle: .module)
      .renderingMode(.template)
      .resizable()
      .scaledToFit()
      .frame(width: size, height: size)
      .accessibilityHidden(true)
  }
}
