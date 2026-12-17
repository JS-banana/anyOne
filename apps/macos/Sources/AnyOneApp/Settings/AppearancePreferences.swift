import AppKit
import Foundation

struct AppearancePreferences: Codable, Equatable, Sendable {
  enum Mode: String, CaseIterable, Codable, Sendable {
    case system = "跟随系统"
    case light = "浅色"
    case dark = "深色"

    var native: NSAppearance? {
      switch self {
      case .system: nil
      case .light: NSAppearance(named: .aqua)
      case .dark: NSAppearance(named: .darkAqua)
      }
    }
  }

  enum Terminal: String, CaseIterable, Codable, Sendable {
    case matching = "跟随外观"
    case dark = "始终深色"
  }

  // Preserve the existing midnight look until a preference is chosen.
  var mode: Mode = .dark
  var terminal: Terminal = .matching
  var darkPalette: TerminalPalette = .midnight

  func style(dark: Bool, contrast: Bool) -> TerminalStyle {
    let useDark = terminal == .dark || mode == .dark || (mode == .system && dark)
    return TerminalStyle(palette: useDark ? darkPalette : .paper, increasedContrast: contrast)
  }

  @MainActor func style(for appearance: NSAppearance) -> TerminalStyle {
    let contrast = NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast
    return style(dark: Theme.isDark(appearance), contrast: contrast)
  }

  private static let key = "workspaceAppearance"
  private static let writes = DispatchQueue(label: "anyone.appearance", qos: .utility)

  static func load(for instance: WorkspaceInstance) -> Self {
    guard instance == .standard, let data = UserDefaults.standard.data(forKey: key),
      let value = try? JSONDecoder().decode(Self.self, from: data), value.darkPalette != .paper
    else { return Self() }
    return value
  }

  func save(for instance: WorkspaceInstance) {
    guard instance == .standard else { return }
    Self.writes.async {
      if let data = try? JSONEncoder().encode(self) {
        UserDefaults.standard.set(data, forKey: Self.key)
      }
    }
  }
}
