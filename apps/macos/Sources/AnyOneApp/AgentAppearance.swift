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

  static func sidebarSize(_ kind: String, compact: Bool) -> CGFloat {
    // Solid marks fill more of the same square than the thin ribbon and spokes.
    let solid = kind == "codex" || kind == "pi"
    return compact ? (solid ? 13 : 14) : (solid ? 18 : 20)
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
    guard kind == "pi" || kind == "shell" else { return icon }
    let ink = kind == "pi" ? Theme.pi.native : Theme.shell.native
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

  var body: some View {
    Image(AgentAppearance.asset(agent), bundle: .module)
      .renderingMode(agent == "shell" || agent == "pi" ? .template : .original)
      .resizable()
      .scaledToFit()
      .foregroundStyle(SidebarAppearance.tint(agent))
      .frame(width: size, height: size)
      .accessibilityLabel(AgentAppearance.name(agent))
  }
}
