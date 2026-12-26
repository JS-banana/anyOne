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

  static func tint(_ kind: String) -> Theme.Tone {
    switch kind {
    case "claude": Theme.claude
    case "codex": Theme.codex
    case "agy": Theme.agy
    case "pi": Theme.pi
    default: Theme.shell
    }
  }

  // Balance the solid cloud and pi against the more open ribbon and spokes.
  // Compact inline glyphs don't need the surrounding tile's breathing room.
  static func glyphSize(_ kind: String, in box: CGFloat) -> CGFloat {
    let solid = kind == "codex" || kind == "pi"
    return (box * (box < 22 ? (solid ? 0.86 : 0.94) : (solid ? 0.62 : 0.68))).rounded()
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
        let tile = RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
        tile.fill(Theme.iconTile.color)
          .overlay {
            tile.fill(
              LinearGradient(
                colors: [ink.opacity(0.075), .clear], startPoint: .topLeading,
                endPoint: .bottomTrailing))
          }
          .overlay {
            tile.strokeBorder(ink.opacity(increased ? 0.7 : 0.19), lineWidth: increased ? 1 : 0.75)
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
