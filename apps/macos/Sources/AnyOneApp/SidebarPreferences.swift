import Foundation

struct SidebarPreferences: Sendable {
  private static let motionKey = "workspaceCompanionMotion"
  private static let widthKey = "workspaceSidebarWidth"
  private static let collapsedKey = "workspaceCollapsedProjects"
  private static let queue = DispatchQueue(label: "anyone.sidebar-preferences", qos: .utility)

  var width: CGFloat = 300
  var companionMotion = true
  var collapsed: Set<Int64> = []

  static func load(for instance: WorkspaceInstance) -> Self {
    guard instance == .standard else { return Self() }
    let defaults = UserDefaults.standard
    let savedWidth = defaults.double(forKey: widthKey)
    let ids = defaults.stringArray(forKey: collapsedKey) ?? []
    return Self(
      width: (240...420).contains(savedWidth) ? savedWidth : 300,
      companionMotion: defaults.object(forKey: motionKey) as? Bool ?? true,
      collapsed: Set(ids.compactMap { Int64($0) }))
  }

  static func save(companionMotion: Bool) {
    queue.async { UserDefaults.standard.set(companionMotion, forKey: motionKey) }
  }

  static func save(width: CGFloat) {
    queue.async { UserDefaults.standard.set(Double(width), forKey: widthKey) }
  }

  static func save(collapsed: Set<Int64>) {
    queue.async {
      UserDefaults.standard.set(collapsed.sorted().map(String.init), forKey: collapsedKey)
    }
  }
}
