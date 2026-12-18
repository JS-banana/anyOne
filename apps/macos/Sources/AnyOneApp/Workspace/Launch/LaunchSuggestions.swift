import CAnyoneCore
import Foundation

extension WorkspaceSnapshot.Profile {
  var displayName: String {
    name == agentKind ? AgentAppearance.name(agentKind) : name
  }

  var spokenName: String {
    let agent = AgentAppearance.name(agentKind)
    return displayName == agent ? agent : "\(displayName)，\(agent)"
  }

  static func ordered(_ profiles: [Self]) -> [Self] {
    let kinds = AgentAppearance.kinds
    return profiles.sorted {
      let a = kinds.firstIndex(of: $0.agentKind) ?? kinds.count
      let b = kinds.firstIndex(of: $1.agentKind) ?? kinds.count
      return (a, $0.sortOrder, $0.id) < (b, $1.sortOrder, $1.id)
    }
  }

  func hasAlternatives(in profiles: [Self]) -> Bool {
    profiles.contains { $0.agentKind == agentKind && $0.id != id }
  }
}

/// Local presets first, then the core's built-in suggestions. A model ID can
/// always be entered verbatim. See 03 §9 for the CLI versions.
struct LaunchSuggestions {
  struct Family {
    let prefix: String
    var levels: [String]
    var name: String { prefix.replacingOccurrences(of: "-", with: " ").capitalized }

    func model(_ level: String) -> String { prefix + "-" + level }

    func level(for model: String) -> String? {
      levels.first { self.model($0) == model }
    }
  }

  /// The core's list for an agent kind; empty for an unknown kind.
  static func builtins(kind: String, efforts: Bool) -> [String] {
    var values: [String] = []
    withTerminalText(kind) { kind in
      while let value = copy(anyone_profile_suggestion(kind, efforts, values.count)),
        !value.isEmpty
      {
        values.append(value)
      }
    }
    return values
  }

  /// agy model IDs end in their level, so each prefix is one family.
  static let families: [Family] = {
    var result: [Family] = []
    for id in builtins(kind: "agy", efforts: false) {
      guard let separator = id.lastIndex(of: "-") else { continue }
      let prefix = String(id[..<separator])
      let level = String(id[id.index(after: separator)...])
      if let existing = result.firstIndex(where: { $0.prefix == prefix }) {
        result[existing].levels.append(level)
      } else {
        result.append(Family(prefix: prefix, levels: [level]))
      }
    }
    return result
  }()

  static func family(kind: String, model: String) -> Family? {
    guard kind == "agy" else { return nil }
    return families.first { $0.level(for: model) != nil }
  }

  let models: [String]
  let efforts: [String]

  init(kind: String, profiles: [WorkspaceSnapshot.Profile]) {
    let custom = profiles.filter { $0.agentKind == kind }.compactMap(\.model)
    var seen = Set<String>()
    models = (custom + Self.builtins(kind: kind, efforts: false)).filter {
      !$0.isEmpty && seen.insert($0).inserted
    }
    efforts = Self.builtins(kind: kind, efforts: true)
  }

  static func effortTitle(_ value: String) -> String {
    switch value {
    case "": "默认"
    case "xhigh": "XHigh"
    case "medium": "Med"
    case "minimal": "Min"
    default: value.capitalized
    }
  }
}
