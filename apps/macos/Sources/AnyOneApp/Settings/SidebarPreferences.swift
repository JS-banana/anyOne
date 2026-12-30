import Foundation

struct SubcallPreferences: Equatable, Sendable {
  var autoOpen = false
  var alerts = false
}

struct CompanionReminders: Equatable, Sendable {
  var breaks = false
  var recap = false
}

struct CompanionStyle: Equatable, Sendable {
  enum Coat: String, CaseIterable, Sendable {
    case persimmon, mint, iris, butter

    var title: String {
      switch self {
      case .persimmon: "柿橙"
      case .mint: "薄荷"
      case .iris: "鸢尾"
      case .butter: "奶黄"
      }
    }
  }

  enum Light: String, CaseIterable, Sendable {
    case automatic, day, night

    var title: String {
      switch self {
      case .automatic: "跟随外观"
      case .day: "日间"
      case .night: "夜间"
      }
    }
  }

  var coat: Coat = .persimmon
  var light: Light = .automatic
  var simple = false

  init() {}

  init(saved: [String: Any]?) {
    guard let saved else { return }
    if let raw = saved["coat"] as? String, let value = Coat(rawValue: raw) { coat = value }
    if let raw = saved["light"] as? String, let value = Light(rawValue: raw) { light = value }
    simple = saved["simple"] as? Bool ?? false
  }

  var saved: [String: Any] { ["coat": coat.rawValue, "light": light.rawValue, "simple": simple] }
}

struct SidebarPreferences: Sendable {
  private static let autoArchiveKey = "workspaceAutoArchiveAgents"
  private static let metricsKey = "workspaceSystemMetrics"
  private static let companionKey = "workspaceShowsCompanion"
  private static let breaksKey = "workspaceCompanionBreaks"
  private static let recapKey = "workspaceCompanionRecap"
  private static let motionKey = "workspaceCompanionMotion"
  private static let styleKey = "workspaceCompanionStyle"
  private static let autoOpenKey = "workspaceSubcallAutoOpen"
  private static let alertsKey = "workspaceSubcallAlerts"
  private static let widthKey = "workspaceSidebarWidth"
  private static let collapsedKey = "workspaceCollapsedProjects"
  private static let queue = DispatchQueue(label: "anyone.sidebar-preferences", qos: .utility)

  var width: CGFloat = 300
  var autoArchive = false
  var systemMetrics = false
  var quotas = QuotaPreferences()
  var showsCompanion = true
  var companionMotion = true
  var companionStyle = CompanionStyle()
  var reminders = CompanionReminders()
  var collapsed: Set<Int64> = []
  var subcalls = SubcallPreferences()

  static func load(for instance: WorkspaceInstance) -> Self {
    guard instance == .standard else { return Self() }
    let defaults = UserDefaults.standard
    let savedWidth = defaults.double(forKey: widthKey)
    let ids = defaults.stringArray(forKey: collapsedKey) ?? []
    return Self(
      width: (240...420).contains(savedWidth) ? savedWidth : 300,
      autoArchive: defaults.bool(forKey: autoArchiveKey),
      systemMetrics: defaults.bool(forKey: metricsKey),
      quotas: QuotaPreferences.load(for: instance),
      showsCompanion: defaults.object(forKey: companionKey) as? Bool ?? true,
      companionMotion: defaults.object(forKey: motionKey) as? Bool ?? true,
      companionStyle: .init(saved: defaults.dictionary(forKey: styleKey)),
      reminders: .init(
        breaks: defaults.bool(forKey: breaksKey), recap: defaults.bool(forKey: recapKey)),
      collapsed: Set(ids.compactMap { Int64($0) }),
      subcalls: .init(
        autoOpen: defaults.bool(forKey: autoOpenKey), alerts: defaults.bool(forKey: alertsKey)))
  }

  static func save(subcalls: SubcallPreferences, for instance: WorkspaceInstance) {
    guard instance == .standard else { return }
    queue.async {
      UserDefaults.standard.set(subcalls.autoOpen, forKey: autoOpenKey)
      UserDefaults.standard.set(subcalls.alerts, forKey: alertsKey)
    }
  }

  static func save(autoArchive: Bool, for instance: WorkspaceInstance) {
    guard instance == .standard else { return }
    queue.async { UserDefaults.standard.set(autoArchive, forKey: autoArchiveKey) }
  }

  static func save(systemMetrics: Bool, for instance: WorkspaceInstance) {
    guard instance == .standard else { return }
    queue.async { UserDefaults.standard.set(systemMetrics, forKey: metricsKey) }
  }

  static func save(reminders: CompanionReminders, for instance: WorkspaceInstance) {
    guard instance == .standard else { return }
    queue.async {
      UserDefaults.standard.set(reminders.breaks, forKey: breaksKey)
      UserDefaults.standard.set(reminders.recap, forKey: recapKey)
    }
  }

  static func save(showsCompanion: Bool) {
    queue.async { UserDefaults.standard.set(showsCompanion, forKey: companionKey) }
  }

  static func save(companionStyle: CompanionStyle, for instance: WorkspaceInstance) {
    guard instance == .standard else { return }
    queue.async { UserDefaults.standard.set(companionStyle.saved, forKey: styleKey) }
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
