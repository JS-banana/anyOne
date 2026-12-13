import Foundation

struct TerminalFontSize: Equatable, Sendable {
  static let range = 9...32
  static let standard = TerminalFontSize(14)

  let points: Int
  var value: CGFloat { CGFloat(points) }

  init(_ points: Int) {
    self.points = min(Self.range.upperBound, max(Self.range.lowerBound, points))
  }

  enum Change: Equatable, Sendable {
    case larger, smaller, reset
  }

  func applying(_ change: Change) -> Self {
    switch change {
    case .larger: Self(points + 1)
    case .smaller: Self(points - 1)
    case .reset: .standard
    }
  }

  private static let key = "workspaceTerminalFontSize"
  private static let writes = DispatchQueue(label: "anyone.terminal-font-size", qos: .utility)

  static func load(for instance: WorkspaceInstance) -> Self {
    guard instance == .standard else { return .standard }
    let saved = UserDefaults.standard.integer(forKey: key)
    return range.contains(saved) ? Self(saved) : .standard
  }

  func save(for instance: WorkspaceInstance) {
    guard instance == .standard else { return }
    Self.writes.async {
      if self == .standard {
        UserDefaults.standard.removeObject(forKey: Self.key)
      } else {
        UserDefaults.standard.set(points, forKey: Self.key)
      }
    }
  }
}
