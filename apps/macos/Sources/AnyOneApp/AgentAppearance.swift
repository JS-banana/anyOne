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
    return icon
  }
}

struct AgentIcon: View {
  let agent: String
  let size: CGFloat

  var body: some View {
    Image(AgentAppearance.asset(agent), bundle: .module)
      .renderingMode(.original)
      .resizable()
      .scaledToFit()
      .frame(width: size, height: size)
      .accessibilityLabel(AgentAppearance.name(agent))
  }
}
