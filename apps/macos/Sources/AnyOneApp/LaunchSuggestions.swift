import Foundation

extension WorkspaceSnapshot.Profile {
  var displayName: String {
    name == agentKind ? AgentAppearance.name(agentKind) : name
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

/// Local suggestions only. A model ID can always be entered verbatim.
/// See 03 §9 for the CLI versions and agy's model/effort combinations.
struct LaunchSuggestions {
  struct Family {
    let name: String
    let prefix: String
    let levels: [String]

    func model(_ level: String) -> String { prefix + "-" + level }

    func level(for model: String) -> String? {
      levels.first { self.model($0) == model }
    }
  }

  static let families = [
    Family(
      name: "Gemini 4 Neon", prefix: "gemini-4-neon", levels: ["low", "medium", "high", "xhigh"]),
    Family(name: "Gemini 4 Carbon", prefix: "gemini-4-carbon", levels: ["low", "medium", "high"]),
    Family(
      name: "Gemini 4 Hydrogen", prefix: "gemini-4-hydrogen",
      levels: ["low", "medium", "high", "xhigh"]),
  ]

  let models: [String]
  let efforts: [String]

  init(kind: String, profiles: [WorkspaceSnapshot.Profile]) {
    let builtins: [String]
    switch kind {
    case "claude": builtins = ["opus", "sonnet", "fable", "haiku"]
    case "codex": builtins = ["gpt-6.2-sol", "gpt-6.2-astra"]
    case "agy": builtins = Self.families.flatMap { family in family.levels.map(family.model) }
    case "pi": builtins = ["openai-codex/gpt-6.2-sol", "openai-codex/gpt-6.2-astra"]
    default: builtins = []
    }
    let custom = profiles.filter { $0.agentKind == kind }.compactMap(\.model)
    var seen = Set<String>()
    models = (custom + builtins).filter { !$0.isEmpty && seen.insert($0).inserted }
    switch kind {
    case "shell": efforts = []
    case "pi": efforts = ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
    case "codex": efforts = ["low", "medium", "high", "xhigh", "max", "ultra"]
    case "agy": efforts = ["none", "low", "medium", "high", "xhigh", "max"]
    default: efforts = ["low", "medium", "high", "xhigh", "max"]
    }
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
