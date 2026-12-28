import Foundation

struct QuotaPreferences: Codable, Equatable, Sendable {
  enum Window: String, Codable, CaseIterable, Sendable {
    case automatic = "自动"
    case fiveHours = "5h"
    case sevenDays = "7d"
    case both = "两者"
  }

  enum Value: String, Codable, CaseIterable, Sendable {
    case remaining = "剩余"
    case used = "已用"
  }

  enum Style: String, Codable, CaseIterable, Sendable {
    case ring = "圆环"
    case bar = "进度条"
    case text = "纯文字"
  }

  static let thresholds = [5, 10, 15, 20, 25, 30, 40, 50]
  var window = Window.both
  var value = Value.remaining
  var style = Style.bar
  var threshold = 30
  var colorsLowBalance = true
  var showsUsage = true

  private static let key = "workspaceQuotaPreferences"
  private static let writes = DispatchQueue(label: "anyone.quota-preferences", qos: .utility)

  static func load(for instance: WorkspaceInstance) -> Self {
    guard instance == .standard else { return Self() }
    return load(from: .standard, domain: Bundle.main.bundleIdentifier)
  }

  static func load(from defaults: UserDefaults, domain: String?) -> Self {
    if let data = defaults.data(forKey: key) { return decode(data) }
    // Sidebar preferences load before the workspace opens. Preserve the old
    // implicit ring when the app already has saved workspace settings.
    let existing = domain.flatMap { defaults.persistentDomain(forName: $0) }
    if existing?.keys.contains(where: { $0.hasPrefix("workspace") }) == true {
      return Self(style: .ring)
    }
    // Keep a new installation on bars after other settings are first saved.
    let value = Self()
    if let data = try? JSONEncoder().encode(value) { defaults.set(data, forKey: key) }
    return value
  }

  static func decode(_ data: Data) -> Self {
    guard let saved = try? JSONDecoder().decode(Self.self, from: data),
      thresholds.contains(saved.threshold)
    else { return Self() }
    return saved
  }

  func save(for instance: WorkspaceInstance) {
    guard instance == .standard else { return }
    Self.writes.async {
      if let data = try? JSONEncoder().encode(self) {
        UserDefaults.standard.set(data, forKey: Self.key)
      }
    }
  }

  // The provider overview always shows its tightest active limit across accounts.
  func selectedLimits(_ limits: [WorkspaceTitleBarContent.Quota]) -> [WorkspaceTitleBarContent
    .Quota]
  {
    let valid = limits.filter { $0.percent != nil }
    switch window {
    case .automatic: return WorkspaceTitleBarContent.Quota.tightest(in: valid).map { [$0] } ?? []
    case .fiveHours: return valid.filter { $0.window == .fiveHours }
    case .sevenDays: return valid.filter { $0.window == .sevenDays }
    case .both: return valid
    }
  }
}
