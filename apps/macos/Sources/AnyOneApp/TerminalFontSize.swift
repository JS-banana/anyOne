import Foundation

struct TerminalFontSize: Equatable, Sendable {
  static let range = 9...32
  static let standard = TerminalFontSize(14)

  let points: Int
  let family: String?
  var value: CGFloat { CGFloat(points) }

  init(_ points: Int, family: String? = nil) {
    self.family = family
    self.points = min(Self.range.upperBound, max(Self.range.lowerBound, points))
  }

  enum Change: Equatable, Sendable {
    case larger, smaller, reset
  }

  func applying(_ change: Change) -> Self {
    switch change {
    case .larger: Self(points + 1, family: family)
    case .smaller: Self(points - 1, family: family)
    case .reset: Self(Self.standard.points, family: family)
    }
  }

  private static let key = "workspaceTerminalFontSize"
  private static let familyKey = "workspaceTerminalFontFamily"
  private static let writes = DispatchQueue(label: "anyone.terminal-font-size", qos: .utility)

  static func load(for instance: WorkspaceInstance) -> Self {
    guard instance == .standard else { return .standard }
    let saved = UserDefaults.standard.integer(forKey: key)
    let savedFamily = UserDefaults.standard.string(forKey: familyKey)
    let family = savedFamily.flatMap { TerminalFonts.installedFamily($0) }
    return Self(range.contains(saved) ? saved : standard.points, family: family)
  }

  func save(for instance: WorkspaceInstance) {
    guard instance == .standard else { return }
    Self.writes.async {
      UserDefaults.standard.set(family, forKey: Self.familyKey)
      if points == Self.standard.points {
        UserDefaults.standard.removeObject(forKey: Self.key)
      } else {
        UserDefaults.standard.set(points, forKey: Self.key)
      }
    }
  }
}
